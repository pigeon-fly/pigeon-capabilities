//! A scan of a source (plan.md V0): what listing the whole source says of it, without reading
//! an object. The count and bytes in all, a histogram by size ([`SCAN_SIZES`]), the objects
//! over one part (the run's "large" ones, read in ranges), and the bytes and count under each
//! top-level prefix (the first path segment below the listed prefix), at most
//! [`SCAN_PREFIXES`] of them: the first in key order, the rest counted together in `other`.
//!
//! A prefix's name is a path: it stays in the space's own record and report. What may cross to
//! another platform is [`Scan::shared`], counts only (plan.md F3).
//!
//! [`Scan::eta_s`] estimates the time a run of the same source has left, from the scan and the
//! run's own pace ([`Timings`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::run::Timings;

/// The size histogram's buckets, by their upper bound (exclusive), the last unbounded: under
/// 1 MiB, 1 to 16 MiB, 16 to 256 MiB, 256 MiB to 2 GiB, 2 to 6 GiB, over 6 GiB.
pub const SCAN_SIZES: [(&str, u64); 6] = [
    ("under 1 MiB", 1 << 20),
    ("1–16 MiB", 16 << 20),
    ("16–256 MiB", 256 << 20),
    ("256 MiB–2 GiB", 2 << 30),
    ("2–6 GiB", 6 << 30),
    ("over 6 GiB", u64::MAX),
];

/// Top-level prefixes a scan keeps by name; past them, `other`.
pub const SCAN_PREFIXES: usize = 200;

/// How many objects and how many bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Count {
    pub objects: u64,
    pub bytes: u64,
}

impl Count {
    /// One more object of `size` bytes.
    pub fn add(&mut self, size: u64) {
        self.objects = self.objects.saturating_add(1);
        self.bytes = self.bytes.saturating_add(size);
    }
}

/// What a scan found (`report.json`'s `scan`, and the run's record's). A field left out
/// reads as 0 or empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scan {
    /// Every object listed, and its bytes.
    pub objects: u64,
    pub bytes: u64,
    /// By size, one for each of [`SCAN_SIZES`], in its order.
    pub sizes: Vec<Count>,
    /// Of them, the objects over one part (`buckets.hydrate::SINGLE_MAX`, 16 MiB), as a run's
    /// timings count `large_objects`.
    pub large: Count,
    /// By top-level prefix (the first path segment below the listed prefix, with its `/`; an
    /// object directly under the listed prefix is under `""`): at most [`SCAN_PREFIXES`].
    /// Paths: never shared.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub prefixes: BTreeMap<String, Count>,
    /// The objects under the top-level prefixes past [`SCAN_PREFIXES`], together.
    #[serde(skip_serializing_if = "is_zero")]
    pub other: Count,
}

fn is_zero(c: &Count) -> bool {
    *c == Count::default()
}

/// The top-level prefix of `key` listed under `prefix`: the first path segment below it, with
/// its `/`; `""` for a key directly under it.
pub fn top_prefix<'k>(key: &'k str, prefix: &str) -> &'k str {
    let rest = key.strip_prefix(prefix).unwrap_or(key);
    match rest.find('/') {
        Some(i) => &rest[..=i],
        None => "",
    }
}

impl Scan {
    /// One listed object of `size` bytes at `key`, listed under `prefix`; `large` when it is
    /// over one part.
    pub fn add(&mut self, key: &str, prefix: &str, size: u64, large: bool) {
        self.objects = self.objects.saturating_add(1);
        self.bytes = self.bytes.saturating_add(size);
        if self.sizes.len() != SCAN_SIZES.len() {
            self.sizes.resize(SCAN_SIZES.len(), Count::default());
        }
        let bucket = SCAN_SIZES
            .iter()
            .position(|(_, under)| size < *under)
            .unwrap_or(SCAN_SIZES.len() - 1);
        self.sizes[bucket].add(size);
        if large {
            self.large.add(size);
        }
        let top = top_prefix(key, prefix);
        if let Some(c) = self.prefixes.get_mut(top) {
            c.add(size);
        } else if self.prefixes.len() < SCAN_PREFIXES {
            self.prefixes.entry(top.to_owned()).or_default().add(size);
        } else {
            self.other.add(size);
        }
    }

    /// What may cross to another platform: the counts, without the prefixes' names (they are
    /// paths) or the count past them.
    pub fn shared(&self) -> Scan {
        Scan {
            prefixes: BTreeMap::new(),
            other: Count::default(),
            ..self.clone()
        }
    }

    /// The seconds a run of the scanned source has left, by its `timings` (its figures so
    /// far): the small objects remaining at its objects a second, plus the large bytes
    /// remaining at its large objects' bytes a second (their `stage_large` bytes over the
    /// time of `stage_large` and `put_large` together; summed over shards, so one object in
    /// flight's pace, and the estimate errs long when several move at once). None when the run
    /// has no pace yet for what is left.
    pub fn eta_s(&self, timings: &Timings) -> Option<u64> {
        let small_total = self.objects.saturating_sub(self.large.objects);
        let small_done = timings.objects.saturating_sub(timings.large_objects);
        let small_left = small_total.saturating_sub(small_done);
        let large_left = self.large.bytes.saturating_sub(timings.large_bytes);
        let mut secs = 0.0;
        if small_left > 0 {
            if !(timings.objects_per_s.is_finite() && timings.objects_per_s > 0.0) {
                return None;
            }
            secs += small_left as f64 / timings.objects_per_s;
        }
        if large_left > 0 {
            let read = timings.effects.get("stage_large");
            let bytes = read.map_or(0, |t| t.bytes);
            let ms = read
                .map_or(0, |t| t.ms)
                .saturating_add(timings.effects.get("put_large").map_or(0, |t| t.ms));
            if bytes == 0 || ms == 0 {
                return None;
            }
            secs += large_left as f64 * ms as f64 / 1000.0 / bytes as f64;
        }
        Some(secs.ceil() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_scan_counts_by_size_and_top_prefix_and_shares_only_counts() {
        let mut s = Scan::default();
        s.add("data/a/x.jpg", "data/", 25_000, false);
        s.add("data/a/y.bin", "data/", 20 << 20, true);
        s.add("data/b.txt", "data/", 1 << 20, false);
        s.add("data/c/z.mov", "data/", 7 << 30, true);
        assert_eq!((s.objects, s.bytes), (4, 25_000 + (21 << 20) + (7 << 30)));
        let counts: Vec<u64> = s.sizes.iter().map(|c| c.objects).collect();
        assert_eq!(counts, [1, 1, 1, 0, 0, 1]);
        assert_eq!(s.large.objects, 2);
        assert_eq!(s.prefixes["a/"].objects, 2);
        assert_eq!(s.prefixes[""].bytes, 1 << 20);
        assert_eq!(s.prefixes["c/"].objects, 1);
        let shared = s.shared();
        assert!(shared.prefixes.is_empty());
        assert!(!json!(shared).to_string().contains("a/"));
        assert_eq!(shared.sizes, s.sizes);
        // It reads back, and an empty one from nothing.
        assert_eq!(serde_json::from_value::<Scan>(json!(s)).unwrap(), s);
        assert_eq!(
            serde_json::from_value::<Scan>(json!({})).unwrap(),
            Scan::default()
        );
    }

    #[test]
    fn past_the_cap_prefixes_are_other() {
        let mut s = Scan::default();
        for i in 0..SCAN_PREFIXES + 3 {
            s.add(&format!("p{i:04}/k"), "", 10, false);
        }
        s.add("p0000/again", "", 10, false);
        assert_eq!(s.prefixes.len(), SCAN_PREFIXES);
        assert_eq!(s.other.objects, 3);
        assert_eq!(s.prefixes["p0000/"].objects, 2);
    }

    #[test]
    fn time_left_is_small_objects_at_the_pace_and_large_bytes_at_theirs() {
        let mut s = Scan::default();
        for _ in 0..100 {
            s.add("k", "", 1_000, false);
        }
        for _ in 0..10 {
            s.add("big", "", 100_000_000, true);
        }
        let mut t = Timings {
            objects: 55,
            large_objects: 5,
            large_bytes: 500_000_000,
            objects_per_s: 2.0,
            ..Timings::default()
        };
        // No large pace yet: no estimate.
        assert_eq!(s.eta_s(&t), None);
        t.add("stage_large", 60_000, 500_000_000);
        t.add("put_large", 40_000, 500_000_000);
        // 50 small at 2/s, 500 MB at 5 MB/s.
        assert_eq!(s.eta_s(&t), Some(25 + 100));
        // Everything done: none left.
        t.objects = 110;
        t.large_objects = 10;
        t.large_bytes = 1_000_000_000;
        assert_eq!(s.eta_s(&t), Some(0));
    }
}
