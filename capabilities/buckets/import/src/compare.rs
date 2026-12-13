//! The source and the temporary bucket compared by key and size ([`compare`], and [`Merge`]
//! for listings read a page at a time). ETags are not compared: Super Slurper does not keep
//! them ("ETags are not guaranteed to be equal", Cloudflare's docs).

use std::collections::{BTreeMap, VecDeque};

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// Keys a comparison lists of each kind (missing, extra, of another size); past it, only
/// counted. About 1 MB of report each.
pub const KEYS_MAX: usize = 10_000;

/// One listed object: its key and size. A host may answer with whole listing entries
/// (`buckets::Object`): other fields are ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    pub key: String,
    pub size: u64,
}

/// A key in both, of two sizes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SizeDiffers {
    pub key: String,
    pub source: u64,
    pub target: u64,
}

/// The two listings compared. The counts are complete; the lists hold the first
/// [`KEYS_MAX`] of each, in key order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comparison {
    pub source_objects: u64,
    pub source_bytes: u64,
    pub target_objects: u64,
    pub target_bytes: u64,
    /// Objects of the same key and size in both.
    pub same: u64,
    /// In the source, not in the target.
    pub missing: u64,
    /// In the target, not in the source.
    pub extra: u64,
    /// In both, of another size.
    pub size_differs: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_keys: Vec<Listed>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_keys: Vec<Listed>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub size_keys: Vec<SizeDiffers>,
    /// Keys a listing answered again at a page's start (already read: not counted twice).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub repeated: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Comparison {
    /// Whether every source object is in the target, of its size, and nothing else is.
    pub fn same(&self) -> bool {
        self.missing == 0 && self.extra == 0 && self.size_differs == 0
    }

    fn source(&mut self, o: &Listed) {
        self.source_objects += 1;
        self.source_bytes = self.source_bytes.saturating_add(o.size);
    }

    fn target(&mut self, o: &Listed) {
        self.target_objects += 1;
        self.target_bytes = self.target_bytes.saturating_add(o.size);
    }

    fn missing(&mut self, o: Listed) {
        self.source(&o);
        self.missing += 1;
        if self.missing_keys.len() < KEYS_MAX {
            self.missing_keys.push(o);
        }
    }

    fn extra(&mut self, o: Listed) {
        self.target(&o);
        self.extra += 1;
        if self.extra_keys.len() < KEYS_MAX {
            self.extra_keys.push(o);
        }
    }

    fn both(&mut self, s: Listed, t: Listed) {
        self.source(&s);
        self.target(&t);
        if s.size == t.size {
            self.same += 1;
        } else {
            self.size_differs += 1;
            if self.size_keys.len() < KEYS_MAX {
                self.size_keys.push(SizeDiffers {
                    key: s.key,
                    source: s.size,
                    target: t.size,
                });
            }
        }
    }
}

/// Which listing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// The source bucket, under the job's prefix.
    Source,
    /// The temporary bucket, whole.
    Target,
}

/// One listing read page by page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    /// Read, not yet compared.
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub held: VecDeque<Listed>,
    /// The continuation token of the next page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// Whether its last page is read.
    #[serde(default)]
    pub done: bool,
    /// The last key read: a page must go on after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
}

/// The two listings merged in key order as their pages come (S3 and R2 both list in UTF-8
/// byte order, which is `String`'s), so a comparison holds at most a page of each.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Merge {
    pub source: Reading,
    pub target: Reading,
    pub found: Comparison,
}

impl Merge {
    /// The listing whose next page is needed, or `None` once both are read and compared.
    pub fn wants(&self) -> Option<Side> {
        if self.source.held.is_empty() && !self.source.done {
            Some(Side::Source)
        } else if self.target.held.is_empty() && !self.target.done {
            Some(Side::Target)
        } else {
            None
        }
    }

    /// Takes a page of `side` (`next`: its continuation, none on the last page) and compares
    /// all it can. Keys at the page's start that do not go on after the last key read are
    /// repeats (a listing that starts its next page at or before the last key it answered):
    /// skipped and counted (`repeated`). Refused (`buckets.import.list`): a key that goes back
    /// after a new one in the same page, naming both; and a page of repeats only, answered
    /// with the continuation it was asked with (the listing would never go on).
    pub fn page(
        &mut self,
        side: Side,
        objects: Vec<Listed>,
        next: Option<String>,
    ) -> Result<(), Problems> {
        let r = match side {
            Side::Source => &mut self.source,
            Side::Target => &mut self.target,
        };
        let (asked_with, any) = (r.next.clone(), !objects.is_empty());
        let mut went_on = false;
        for o in objects {
            if let Some(l) = r.last.as_ref().filter(|l| o.key <= **l) {
                if !went_on {
                    self.found.repeated += 1;
                    continue;
                }
                return Err(Problems::one(
                    Problem::error(
                        codes::LIST,
                        format!(
                            "the {side:?} listing is out of order at `{}`, after `{l}`",
                            o.key
                        ),
                    )
                    .with("key", o.key.as_str())
                    .with("after", l.as_str()),
                ));
            }
            went_on = true;
            r.last = Some(o.key.clone());
            r.held.push_back(o);
        }
        if any && !went_on && next.is_some() && next == asked_with {
            return Err(Problems::one(Problem::error(
                codes::LIST,
                format!(
                    "the {side:?} listing answered the same page again, with the same \
                     continuation: it would never go on"
                ),
            )));
        }
        r.done = next.is_none();
        r.next = next;
        self.advance();
        Ok(())
    }

    /// Compares while both have objects held, or one is done.
    fn advance(&mut self) {
        loop {
            let s_front = self.source.held.front();
            let t_front = self.target.held.front();
            match (s_front, t_front) {
                (Some(s), Some(t)) => {
                    if s.key < t.key {
                        if let Some(s) = self.source.held.pop_front() {
                            self.found.missing(s);
                        }
                    } else if s.key > t.key {
                        if let Some(t) = self.target.held.pop_front() {
                            self.found.extra(t);
                        }
                    } else if let (Some(s), Some(t)) =
                        (self.source.held.pop_front(), self.target.held.pop_front())
                    {
                        self.found.both(s, t);
                    }
                }
                (Some(_), None) if self.target.done => {
                    if let Some(s) = self.source.held.pop_front() {
                        self.found.missing(s);
                    }
                }
                (None, Some(_)) if self.source.done => {
                    if let Some(t) = self.target.held.pop_front() {
                        self.found.extra(t);
                    }
                }
                _ => return,
            }
        }
    }
}

/// Two whole listings, key to size, compared.
pub fn compare(source: &BTreeMap<String, u64>, target: &BTreeMap<String, u64>) -> Comparison {
    let list = |m: &BTreeMap<String, u64>| -> Vec<Listed> {
        m.iter()
            .map(|(key, size)| Listed {
                key: key.clone(),
                size: *size,
            })
            .collect()
    };
    let mut m = Merge::default();
    // A map's keys ascend, so neither page is refused.
    let _ = m.page(Side::Source, list(source), None);
    let _ = m.page(Side::Target, list(target), None);
    m.found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(items: &[(&str, u64)]) -> BTreeMap<String, u64> {
        items.iter().map(|(k, s)| ((*k).to_owned(), *s)).collect()
    }

    fn l(key: &str, size: u64) -> Listed {
        Listed {
            key: key.into(),
            size,
        }
    }

    #[test]
    fn missing_extra_and_of_another_size() {
        let c = compare(
            &map(&[("a", 1), ("b", 2), ("c", 3), ("e", 5)]),
            &map(&[("a", 1), ("c", 4), ("d", 9), ("e", 5)]),
        );
        assert_eq!((c.same, c.missing, c.extra, c.size_differs), (2, 1, 1, 1));
        assert_eq!(c.missing_keys, [l("b", 2)]);
        assert_eq!(c.extra_keys, [l("d", 9)]);
        assert_eq!(
            c.size_keys,
            [SizeDiffers {
                key: "c".into(),
                source: 3,
                target: 4
            }]
        );
        assert_eq!((c.source_objects, c.source_bytes), (4, 11));
        assert_eq!((c.target_objects, c.target_bytes), (4, 19));
        assert!(!c.same());
    }

    #[test]
    fn the_same_and_the_empty() {
        let m = map(&[("a/1.jpg", 10), ("a/2.jpg", 0), ("b", 7)]);
        let c = compare(&m, &m);
        assert!(c.same());
        assert_eq!(c.same, 3);
        let none = compare(&BTreeMap::new(), &BTreeMap::new());
        assert!(none.same());
        assert_eq!(none, Comparison::default());
        let all_missing = compare(&m, &BTreeMap::new());
        assert_eq!(all_missing.missing, 3);
        let all_extra = compare(&BTreeMap::new(), &m);
        assert_eq!(all_extra.extra, 3);
    }

    #[test]
    fn utf8_byte_order() {
        // `Z` (0x5a) before `a` (0x61) before `é` (0xc3 …).
        let c = compare(
            &map(&[("Z", 1), ("a", 1), ("é", 1)]),
            &map(&[("Z", 1), ("a", 1), ("é", 1)]),
        );
        assert!(c.same());
    }

    #[test]
    fn pages_merge_as_they_come_and_agree_with_whole_listings() {
        let source = map(&[("a", 1), ("b", 2), ("c", 3), ("d", 4), ("f", 6), ("g", 7)]);
        let target = map(&[("a", 1), ("c", 30), ("d", 4), ("e", 5), ("g", 7), ("h", 8)]);
        let whole = compare(&source, &target);
        for size in 1..=7 {
            let pages = |m: &BTreeMap<String, u64>| -> Vec<Vec<Listed>> {
                m.iter()
                    .map(|(k, s)| l(k, *s))
                    .collect::<Vec<_>>()
                    .chunks(size)
                    .map(<[Listed]>::to_vec)
                    .collect()
            };
            let (mut sp, mut tp) = (pages(&source).into_iter(), pages(&target).into_iter());
            let (sn, tn) = (sp.len(), tp.len());
            let (mut si, mut ti) = (0, 0);
            let mut m = Merge::default();
            let mut held_most = 0;
            while let Some(side) = m.wants() {
                let (page, i, n) = match side {
                    Side::Source => (sp.next().unwrap_or_default(), &mut si, sn),
                    Side::Target => (tp.next().unwrap_or_default(), &mut ti, tn),
                };
                *i += 1;
                let next = (*i < n).then(|| format!("t{i}"));
                m.page(side, page, next).expect("in order");
                held_most = held_most.max(m.source.held.len() + m.target.held.len());
            }
            assert_eq!(m.found, whole, "pages of {size}");
            assert!(
                held_most <= 2 * size,
                "{held_most} held for pages of {size}"
            );
        }
    }

    #[test]
    fn a_key_that_goes_back_within_a_page_is_refused_naming_both() {
        let mut m = Merge::default();
        m.page(Side::Source, vec![l("b", 1)], Some("t".into()))
            .expect("first");
        let e = m
            .page(Side::Source, vec![l("c", 1), l("a", 1)], None)
            .expect_err("refused");
        assert_eq!(e.codes(), ["buckets.import.list"]);
        let said = &e.iter().next().expect("one").message;
        assert_eq!(said, "the Source listing is out of order at `a`, after `c`");
        let mut m = Merge::default();
        let e = m
            .page(Side::Target, vec![l("a", 1), l("a", 1)], None)
            .expect_err("a key twice");
        assert_eq!(e.codes(), ["buckets.import.list"]);
    }

    /// Seen live (damp-jazz's comparison, December 2026, R2): a page that starts at or before
    /// the last key the previous page answered. Its repeats are read once and counted.
    #[test]
    fn keys_a_page_answers_again_at_its_start_are_read_once() {
        let keys = map(&[("a", 1), ("b", 2), ("c", 3), ("d", 4)]);
        let mut m = Merge::default();
        m.page(
            Side::Source,
            vec![l("a", 1), l("b", 2), l("c", 3), l("d", 4)],
            None,
        )
        .expect("source");
        m.page(Side::Target, vec![l("a", 1), l("b", 2)], Some("t1".into()))
            .expect("first");
        m.page(Side::Target, vec![l("b", 2), l("c", 3)], Some("t2".into()))
            .expect("again from b");
        m.page(
            Side::Target,
            vec![l("a", 1), l("b", 2), l("c", 3), l("d", 4)],
            None,
        )
        .expect("again from the start");
        let mut want = compare(&keys, &keys);
        want.repeated = 4;
        assert_eq!(m.found, want);
        assert!(m.found.same());
        assert_eq!(m.wants(), None);
    }

    #[test]
    fn a_page_of_repeats_with_the_continuation_it_was_asked_with_is_refused() {
        let mut m = Merge::default();
        m.page(Side::Target, vec![l("a", 1), l("b", 1)], Some("t1".into()))
            .expect("first");
        let e = m
            .page(Side::Target, vec![l("a", 1), l("b", 1)], Some("t1".into()))
            .expect_err("never goes on");
        assert_eq!(e.codes(), ["buckets.import.list"]);
        // Repeats only, but a new continuation: it goes on.
        let mut m = Merge::default();
        m.page(Side::Target, vec![l("a", 1)], Some("t1".into()))
            .expect("first");
        m.page(Side::Target, vec![l("a", 1)], Some("t2".into()))
            .expect("goes on");
        assert_eq!(m.found.repeated, 1);
    }

    #[test]
    fn lists_are_capped_and_counts_are_not() {
        let source: BTreeMap<String, u64> =
            (0..KEYS_MAX + 5).map(|i| (format!("k{i:06}"), 1)).collect();
        let c = compare(&source, &BTreeMap::new());
        assert_eq!(c.missing, (KEYS_MAX + 5) as u64);
        assert_eq!(c.missing_keys.len(), KEYS_MAX);
        assert_eq!(c.missing_keys[0].key, "k000000");
    }
}
