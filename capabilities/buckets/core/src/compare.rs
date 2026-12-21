//! Two buckets compared by key and size, a copy's source and its target, whichever way it
//! went ([`compare`], and [`Merge`] for listings read a page at a time). ETags are not
//! compared: a copy need not keep them (Cloudflare's Super Slurper does not, "ETags are not
//! guaranteed to be equal"; multipart uploads make others).
//!
//! Moved from `buckets.import` (0.1.6), which re-exports it, so that a copy either way
//! compares the same: the import (B2 → R2) and the export (R2 → B2). The serialized shapes
//! are unchanged; a job's own problem code is passed to [`Merge::page`].

use std::collections::{BTreeMap, VecDeque};

use pigeon_kit::problem::Code;
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// Keys a comparison lists of each kind (missing, extra, of another size); past it, only
/// counted. About 1 MB of report each.
pub const KEYS_MAX: usize = 10_000;

/// One listed object: its key and size. A host may answer with whole listing entries
/// ([`Object`](crate::Object)): other fields are ignored.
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
    /// Keys a listing answered again while still held (read once: not counted twice).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub repeated: u64,
    /// Keys a listing answered after a later key (R2 may list `a.docx-1.docx` before `a.docx`):
    /// put in their place, or, once the comparison had gone past them, taken from the other
    /// side's missing or extra keys and compared there.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reordered: u64,
    /// Keys answered after a later key that could not be placed: the comparison had gone past
    /// them and the other side's keys did not name them (a key read twice, or past the lists'
    /// [`KEYS_MAX`]). Counted, never compared: the two are not called the same while any is.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unplaced: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unplaced_keys: Vec<Listed>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Comparison {
    /// Whether every source object is in the target, of its size, and nothing else is.
    pub fn same(&self) -> bool {
        self.missing == 0 && self.extra == 0 && self.size_differs == 0 && self.unplaced == 0
    }

    /// A target key the comparison had counted missing, answered late: compared now. False
    /// when the missing keys do not name it.
    fn found_target(&mut self, t: &Listed) -> bool {
        let Some(i) = self.missing_keys.iter().position(|m| m.key == t.key) else {
            return false;
        };
        let s = self.missing_keys.remove(i);
        self.missing -= 1;
        self.source_objects -= 1;
        self.source_bytes = self.source_bytes.saturating_sub(s.size);
        self.both(s, t.clone());
        true
    }

    /// A source key the comparison had counted extra in the target, answered late.
    fn found_source(&mut self, s: &Listed) -> bool {
        let Some(i) = self.extra_keys.iter().position(|e| e.key == s.key) else {
            return false;
        };
        let t = self.extra_keys.remove(i);
        self.extra -= 1;
        self.target_objects -= 1;
        self.target_bytes = self.target_bytes.saturating_sub(t.size);
        self.both(s.clone(), t);
        true
    }

    fn unplaced(&mut self, o: Listed) {
        self.unplaced += 1;
        if self.unplaced_keys.len() < KEYS_MAX {
            self.unplaced_keys.push(o);
        }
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
    /// The bucket copied from (under the job's prefix, when it has one).
    Source,
    /// The bucket copied to.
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

/// The two listings merged in key order as their pages come (S3 lists in UTF-8 byte order,
/// which is `String`'s; R2 nearly: it may answer a key after a longer one it begins), so a
/// comparison holds at most a page of each.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Merge {
    pub source: Reading,
    pub target: Reading,
    pub found: Comparison,
    /// The last key compared (missing, extra or in both): keys at or before it are decided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compared: Option<String>,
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
    /// all it can. A key that does not go on after the last key read on its side is late: read
    /// once if still held (`repeated`); put in its place if the comparison has not reached it;
    /// else compared against the other side's missing or extra keys that name it
    /// (`reordered`), or counted `unplaced`. Refused, under `code` (the job's own, such as
    /// `buckets.import.list`): a page with no key past the last read, answered with the
    /// continuation it was asked with (the listing would never go on).
    pub fn page(
        &mut self,
        side: Side,
        objects: Vec<Listed>,
        next: Option<String>,
        code: Code,
    ) -> Result<(), Problems> {
        let (asked_with, any) = (self.reading(side).next.clone(), !objects.is_empty());
        let mut went_on = false;
        for o in objects {
            let late = self
                .reading(side)
                .last
                .as_ref()
                .is_some_and(|l| o.key <= *l);
            if !late {
                went_on = true;
                let r = self.reading(side);
                r.last = Some(o.key.clone());
                r.held.push_back(o);
                continue;
            }
            self.late(side, o);
        }
        if any && !went_on && next.is_some() && next == asked_with {
            return Err(Problems::one(Problem::error(
                code,
                format!(
                    "the {side:?} listing answered the same page again, with the same \
                     continuation: it would never go on"
                ),
            )));
        }
        let r = self.reading(side);
        r.done = next.is_none();
        r.next = next;
        self.advance();
        Ok(())
    }

    fn reading(&mut self, side: Side) -> &mut Reading {
        match side {
            Side::Source => &mut self.source,
            Side::Target => &mut self.target,
        }
    }

    /// A key answered after a later one on its side.
    fn late(&mut self, side: Side, o: Listed) {
        let decided = self.compared.as_ref().is_some_and(|c| o.key <= *c);
        let r = self.reading(side);
        let at = r.held.partition_point(|h| h.key < o.key);
        if r.held.get(at).is_some_and(|h| h.key == o.key) {
            self.found.repeated += 1;
            return;
        }
        if !decided {
            r.held.insert(at, o);
            self.found.reordered += 1;
            return;
        }
        let placed = match side {
            Side::Target => self.found.found_target(&o),
            Side::Source => self.found.found_source(&o),
        };
        if placed {
            self.found.reordered += 1;
        } else {
            self.found.unplaced(o);
        }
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
                            self.compared = Some(s.key.clone());
                            self.found.missing(s);
                        }
                    } else if s.key > t.key {
                        if let Some(t) = self.target.held.pop_front() {
                            self.compared = Some(t.key.clone());
                            self.found.extra(t);
                        }
                    } else if let (Some(s), Some(t)) =
                        (self.source.held.pop_front(), self.target.held.pop_front())
                    {
                        self.compared = Some(s.key.clone());
                        self.found.both(s, t);
                    }
                }
                (Some(_), None) if self.target.done => {
                    if let Some(s) = self.source.held.pop_front() {
                        self.compared = Some(s.key.clone());
                        self.found.missing(s);
                    }
                }
                (None, Some(_)) if self.source.done => {
                    if let Some(t) = self.target.held.pop_front() {
                        self.compared = Some(t.key.clone());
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
    // A map's keys ascend, so neither page is refused (`codes::LIST` is never used).
    let _ = m.page(Side::Source, list(source), None, codes::LIST);
    let _ = m.page(Side::Target, list(target), None, codes::LIST);
    m.found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page under `buckets`' own code.
    trait Paged {
        fn p(
            &mut self,
            side: Side,
            objects: Vec<Listed>,
            next: Option<String>,
        ) -> Result<(), Problems>;
    }

    impl Paged for Merge {
        fn p(
            &mut self,
            side: Side,
            objects: Vec<Listed>,
            next: Option<String>,
        ) -> Result<(), Problems> {
            self.page(side, objects, next, codes::LIST)
        }
    }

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
                m.p(side, page, next).expect("in order");
                held_most = held_most.max(m.source.held.len() + m.target.held.len());
            }
            assert_eq!(m.found, whole, "pages of {size}");
            assert!(
                held_most <= 2 * size,
                "{held_most} held for pages of {size}"
            );
        }
    }

    /// Seen live (damp-jazz's comparison, December 2026): R2 listed
    /// `docx/._WRITE UP  IQ Balance Wellness.docx-DJ-F.docx` before
    /// `docx/._WRITE UP  IQ Balance Wellness.docx`, which byte order puts first, as B2 does.
    #[test]
    fn a_key_r2_lists_after_a_longer_one_it_begins_is_put_in_its_place() {
        let (short, long) = ("d/a.docx", "d/a.docx-DJ-F.docx");
        let keys = map(&[("c", 1), (short, 2), (long, 3), ("e", 4)]);
        let mut m = Merge::default();
        m.p(
            Side::Source,
            vec![l("c", 1), l(short, 2), l(long, 3), l("e", 4)],
            None,
        )
        .expect("source");
        m.p(
            Side::Target,
            vec![l("c", 1), l(long, 3), l(short, 2)],
            Some("t1".into()),
        )
        .expect("target, out of order");
        m.p(Side::Target, vec![l("e", 4)], None).expect("its end");
        let mut want = compare(&keys, &keys);
        want.reordered = 1;
        assert_eq!(m.found, want);
        assert!(m.found.same());
    }

    /// The same at a page's end and the next page's start, once the comparison has gone past
    /// the key: it is taken from the missing keys and compared there.
    #[test]
    fn a_key_answered_after_the_comparison_went_past_it_is_taken_from_the_missing() {
        let (short, long) = ("d/a.docx", "d/a.docx-DJ-F.docx");
        let mut m = Merge::default();
        m.p(
            Side::Source,
            vec![l(short, 2), l(long, 3)],
            Some("s1".into()),
        )
        .expect("source");
        m.p(Side::Target, vec![l(long, 3)], Some("t1".into()))
            .expect("target, the long first");
        // `short` is counted missing, `long` compared: the comparison went past both.
        assert_eq!((m.found.missing, m.found.same), (1, 1));
        m.p(Side::Source, vec![], None).expect("source done");
        m.p(Side::Target, vec![l(short, 5)], None)
            .expect("the short one, late");
        assert_eq!(m.found.missing, 0);
        assert_eq!(m.found.size_differs, 1, "compared, of another size");
        assert_eq!(m.found.size_keys[0].key, short);
        assert_eq!(m.found.reordered, 1);
        assert_eq!((m.found.source_objects, m.found.target_objects), (2, 2));
        assert_eq!(m.found.source_bytes, 5);
        assert_eq!(m.found.target_bytes, 8);
    }

    /// A key answered again: read once while held; once compared, it cannot be told from a
    /// key never placed, and keeps the two from being called the same.
    #[test]
    fn a_key_answered_again_is_read_once_or_counted_unplaced() {
        let mut m = Merge::default();
        m.p(Side::Target, vec![l("a", 1), l("b", 2)], Some("t1".into()))
            .expect("first");
        m.p(Side::Target, vec![l("b", 2), l("c", 3)], Some("t2".into()))
            .expect("b again, held");
        assert_eq!(m.found.repeated, 1);
        assert_eq!(m.target.held.len(), 3);
        m.p(Side::Source, vec![l("a", 1), l("b", 2), l("c", 3)], None)
            .expect("source");
        m.p(Side::Target, vec![l("a", 1)], None)
            .expect("a again, compared");
        assert_eq!(m.found.same, 3);
        assert_eq!(m.found.unplaced, 1);
        assert_eq!(m.found.unplaced_keys, [l("a", 1)]);
        assert!(!m.found.same());
    }

    #[test]
    fn a_page_of_repeats_with_the_continuation_it_was_asked_with_is_refused() {
        let mut m = Merge::default();
        m.p(Side::Target, vec![l("a", 1), l("b", 1)], Some("t1".into()))
            .expect("first");
        let e = m
            .p(Side::Target, vec![l("a", 1), l("b", 1)], Some("t1".into()))
            .expect_err("never goes on");
        assert_eq!(e.codes(), ["buckets.list"]);
        // Under the code it is given: a job's own.
        let e = m
            .page(
                Side::Target,
                vec![l("a", 1), l("b", 1)],
                Some("t1".into()),
                Code::new("buckets.import.list"),
            )
            .expect_err("never goes on");
        assert_eq!(e.codes(), ["buckets.import.list"]);
        // Repeats only, but a new continuation: it goes on.
        let mut m = Merge::default();
        m.p(Side::Target, vec![l("a", 1)], Some("t1".into()))
            .expect("first");
        m.p(Side::Target, vec![l("a", 1)], Some("t2".into()))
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

    /// The serialized shapes, pinned as `buckets.import` 0.1.6 wrote them before the move: a
    /// run's state holds a `Merge`, its report a `Comparison`.
    #[test]
    fn the_serialized_shapes_are_those_import_wrote() {
        const MERGE: &str = r#"{"source":{"next":"s1","done":false,"last":"e"},"target":{"held":[{"key":"f","size":6}],"next":"t2","done":false,"last":"f"},"found":{"source_objects":5,"source_bytes":15,"target_objects":4,"target_bytes":42,"same":2,"missing":2,"extra":1,"size_differs":1,"missing_keys":[{"key":"b","size":2},{"key":"e","size":5}],"extra_keys":[{"key":"d/a.docx-x","size":7}],"size_keys":[{"key":"c","source":3,"target":30}],"repeated":1,"reordered":1,"unplaced":1,"unplaced_keys":[{"key":"a","size":1}]},"compared":"e"}"#;
        const EMPTY: &str = r#"{"source":{"done":false},"target":{"done":false},"found":{"source_objects":0,"source_bytes":0,"target_objects":0,"target_bytes":0,"same":0,"missing":0,"extra":0,"size_differs":0}}"#;
        let mut m = Merge::default();
        m.p(
            Side::Source,
            vec![l("a", 1), l("b", 2), l("c", 3), l("d/a.docx", 4), l("e", 5)],
            Some("s1".into()),
        )
        .expect("source");
        m.p(
            Side::Target,
            vec![
                l("a", 1),
                l("a", 1),
                l("c", 30),
                l("d/a.docx-x", 7),
                l("d/a.docx", 4),
            ],
            Some("t1".into()),
        )
        .expect("target");
        m.p(Side::Target, vec![l("a", 1), l("f", 6)], Some("t2".into()))
            .expect("target again");
        assert_eq!(serde_json::to_string(&m).expect("json"), MERGE);
        let read: Merge = serde_json::from_str(MERGE).expect("read");
        assert_eq!(read, m);
        assert_eq!(serde_json::to_string(&read).expect("json"), MERGE);
        assert_eq!(
            serde_json::to_string(&Merge::default()).expect("json"),
            EMPTY
        );
        let empty: Merge = serde_json::from_str(EMPTY).expect("read");
        assert_eq!(empty, Merge::default());
        assert_eq!(
            serde_json::to_string(&[Side::Source, Side::Target]).expect("json"),
            r#"["source","target"]"#
        );
    }
}
