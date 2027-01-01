//! The content index as a dehydrate reads and writes it: the space's `Importer` object's
//! `sightings` grouped by SHA-256, and two tables of its own beside them, made when a dehydrate
//! first asks (`CREATE TABLE IF NOT EXISTS`, no class or migration change):
//!
//! - `dehydrate_marks (sha256 PRIMARY KEY, mark, at_ms)`: each blob's last
//!   `content.dehydrate::Mark`, as JSON;
//! - `dehydrate_tombstones (sha256, approval, tombstone, PRIMARY KEY (sha256, approval))`: each
//!   `content::Tombstone` a dehydrate wrote, as JSON.
//!
//! An index on `sightings (sha256)` is made with them, so a page is read in SHA-256 order. A
//! machine stepped in another object asks the space's object ([`answer_index`], its
//! `/dehydrate-index`), as a hydrate shard asks its `/lookup`.

use std::collections::BTreeMap;

use pigeon_buckets_dehydrate::Indexed;
use pigeon_content::Tombstone;
use pigeon_content_dehydrate::{Blob, Mark, Sighting};
use pigeon_content_renditions::links_prefix;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// One sighting row of the index: SHA-256, account, bucket, key, size.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub sha256: String,
    pub account: String,
    pub bucket: String,
    pub key: String,
    pub size: u64,
}

/// The index's tables, as a dehydrate needs them.
pub trait DehydrateDb {
    /// Makes the dehydrate's tables and the SHA-256 index, if not made.
    fn dehydrate_tables(&self) -> Result<(), String>;
    /// The distinct SHA-256 of the sightings `>= from`, `> after`, `< below`, in order, at most
    /// `limit`; only those in `only` (at most [`ONLY_BATCH`]) when given.
    fn blob_shas(
        &self,
        from: &str,
        after: Option<&str>,
        below: Option<&str>,
        limit: u32,
        only: Option<&[String]>,
    ) -> Result<Vec<String>, String>;
    /// Every sighting of these blobs.
    fn sightings_of(&self, shas: &[String]) -> Result<Vec<Row>, String>;
    /// The marks of these blobs, as JSON.
    fn marks_of(&self, shas: &[String]) -> Result<Vec<(String, String)>, String>;
    /// The tombstones of these blobs, as JSON.
    fn tombstones_of(&self, shas: &[String]) -> Result<Vec<(String, String)>, String>;
    /// The records of these blobs' lighter copies (the transcode's table `renditions`, made if
    /// not made): source SHA-256, recipe and version, only of those that have a copy.
    fn renditions_of(&self, shas: &[String]) -> Result<Vec<(String, String, u32)>, String>;
    fn put_mark(&self, sha256: &str, mark: &str, at_ms: i64) -> Result<(), String>;
    fn put_tombstone(&self, sha256: &str, approval: &str, tombstone: &str) -> Result<(), String>;
}

/// What a page asks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageAsk {
    pub from: String,
    #[serde(default)]
    pub after: Option<String>,
    #[serde(default)]
    pub below: Option<String>,
    pub limit: u32,
    #[serde(default)]
    pub only: Option<Vec<String>>,
}

/// Most SHA-256s one query names: a statement in an object's SQLite binds at most about a
/// thousand values.
pub const ONLY_BATCH: usize = crate::import::LOOKUP_BATCH;

/// The first `limit` SHA-256s the index holds of the sorted `only` after the page's start, a
/// batch at a time.
fn named<D: DehydrateDb>(
    db: &D,
    ask: &PageAsk,
    only: &[String],
    limit: u32,
) -> Result<Vec<String>, String> {
    let mut shas = Vec::new();
    let from = only.partition_point(|s| {
        s.as_str() < ask.from.as_str() || ask.after.as_ref().is_some_and(|a| s <= a)
    });
    for batch in only[from..].chunks(ONLY_BATCH) {
        let left = limit - shas.len() as u32;
        if left == 0 {
            break;
        }
        shas.extend(db.blob_shas(
            &ask.from,
            ask.after.as_deref(),
            ask.below.as_deref(),
            left,
            Some(batch),
        )?);
    }
    Ok(shas)
}

/// A page of the index: each blob with its sightings, tombstones and mark (`stored` is the
/// host's to fill, from the space's bucket), and whether more follow.
pub fn page<D: DehydrateDb>(db: &D, ask: &PageAsk) -> Result<(Vec<Indexed>, bool), String> {
    db.dehydrate_tables()?;
    let limit = ask.limit.clamp(1, 1000);
    let mut shas = match &ask.only {
        Some(only) => named(db, ask, only, limit + 1)?,
        None => db.blob_shas(
            &ask.from,
            ask.after.as_deref(),
            ask.below.as_deref(),
            limit + 1,
            None,
        )?,
    };
    let more = shas.len() > limit as usize;
    shas.truncate(limit as usize);
    let mut sightings: BTreeMap<String, (u64, Vec<Sighting>)> = BTreeMap::new();
    for r in db.sightings_of(&shas)? {
        let e = sightings.entry(r.sha256.clone()).or_default();
        e.0 = e.0.max(r.size);
        e.1.push(Sighting {
            account: r.account,
            bucket: r.bucket,
            key: r.key,
            member: None,
        });
    }
    let mut marks: BTreeMap<String, Mark> = BTreeMap::new();
    for (sha, m) in db.marks_of(&shas)? {
        let m: Mark = serde_json::from_str(&m).map_err(|e| format!("a mark of {sha}: {e}"))?;
        marks.insert(sha, m);
    }
    let mut tombs: BTreeMap<String, Vec<Tombstone>> = BTreeMap::new();
    for (sha, t) in db.tombstones_of(&shas)? {
        let t: Tombstone =
            serde_json::from_str(&t).map_err(|e| format!("a tombstone of {sha}: {e}"))?;
        tombs.entry(sha).or_default().push(t);
    }
    let mut records: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (sha, recipe, version) in db.renditions_of(&shas)? {
        let prefix = links_prefix(&sha).map_err(|p| p.to_string())?;
        records
            .entry(sha)
            .or_default()
            .push(format!("{prefix}{recipe}.v{version}.json"));
    }
    let blobs = shas
        .into_iter()
        .map(|sha| {
            let (size, mut s) = sightings.remove(&sha).unwrap_or_default();
            s.sort_by(|a, b| (&a.account, &a.bucket, &a.key).cmp(&(&b.account, &b.bucket, &b.key)));
            Indexed {
                blob: Blob {
                    sha256: sha.clone(),
                    size,
                    sightings: s,
                    quarantined: false,
                    tombstones: tombs.remove(&sha).unwrap_or_default(),
                    rendition: None,
                },
                renditions: records.remove(&sha).unwrap_or_default(),
                mark: marks.remove(&sha),
                stored: None,
            }
        })
        .collect();
    Ok((blobs, more))
}

/// The space's object's answer to a machine stepped elsewhere (`/dehydrate-index`):
/// `{"page": PageAsk}`, `{"mark": Mark}` or `{"tombstone": Tombstone}`.
pub fn answer_index<D: DehydrateDb>(db: &D, body: &Value) -> Result<Value, String> {
    db.dehydrate_tables()?;
    if let Some(p) = body.get("page") {
        let ask: PageAsk = serde_json::from_value(p.clone()).map_err(|e| e.to_string())?;
        let (blobs, more) = page(db, &ask)?;
        return Ok(json!({ "blobs": blobs, "more": more }));
    }
    if let Some(m) = body.get("mark") {
        let mark: Mark = serde_json::from_value(m.clone()).map_err(|e| e.to_string())?;
        put_mark(db, &mark)?;
        return Ok(json!({ "ok": true }));
    }
    if let Some(t) = body.get("tombstone") {
        let t: Tombstone = serde_json::from_value(t.clone()).map_err(|e| e.to_string())?;
        put_tombstone(db, &t)?;
        return Ok(json!({ "ok": true }));
    }
    Err("the space's object answers a page, a mark or a tombstone".into())
}

pub fn put_mark<D: DehydrateDb>(db: &D, mark: &Mark) -> Result<(), String> {
    if !pigeon_content::valid_sha256(&mark.sha256) {
        return Err("a mark's SHA-256 is 64 lowercase hex digits".into());
    }
    let text = serde_json::to_string(mark).map_err(|e| e.to_string())?;
    db.put_mark(&mark.sha256, &text, mark.at_ms)
}

pub fn put_tombstone<D: DehydrateDb>(db: &D, t: &Tombstone) -> Result<(), String> {
    if !pigeon_content::valid_sha256(&t.sha256) {
        return Err("a tombstone's SHA-256 is 64 lowercase hex digits".into());
    }
    let text = serde_json::to_string(t).map_err(|e| e.to_string())?;
    db.put_tombstone(&t.sha256, &t.approval, &text)
}

/// The index in memory, for tests.
#[cfg(test)]
pub mod memory {
    use std::cell::RefCell;

    use super::*;

    #[derive(Default)]
    pub struct MemIndex {
        pub rows: RefCell<Vec<Row>>,
        pub marks: RefCell<BTreeMap<String, String>>,
        pub tombstones: RefCell<BTreeMap<(String, String), String>>,
        /// Source SHA-256, recipe, version.
        pub renditions: RefCell<Vec<(String, String, u32)>>,
    }

    impl DehydrateDb for MemIndex {
        fn dehydrate_tables(&self) -> Result<(), String> {
            Ok(())
        }

        fn blob_shas(
            &self,
            from: &str,
            after: Option<&str>,
            below: Option<&str>,
            limit: u32,
            only: Option<&[String]>,
        ) -> Result<Vec<String>, String> {
            if only.is_some_and(|o| o.len() > ONLY_BATCH) {
                return Err("too many parameter bindings".into());
            }
            let mut s: Vec<String> = self
                .rows
                .borrow()
                .iter()
                .map(|r| r.sha256.clone())
                .filter(|s| s.as_str() >= from)
                .filter(|s| after.is_none_or(|a| s.as_str() > a))
                .filter(|s| below.is_none_or(|b| s.as_str() < b))
                .filter(|s| only.is_none_or(|o| o.contains(s)))
                .collect();
            s.sort();
            s.dedup();
            s.truncate(limit as usize);
            Ok(s)
        }

        fn sightings_of(&self, shas: &[String]) -> Result<Vec<Row>, String> {
            Ok(self
                .rows
                .borrow()
                .iter()
                .filter(|r| shas.contains(&r.sha256))
                .cloned()
                .collect())
        }

        fn marks_of(&self, shas: &[String]) -> Result<Vec<(String, String)>, String> {
            Ok(self
                .marks
                .borrow()
                .iter()
                .filter(|(s, _)| shas.contains(s))
                .map(|(s, m)| (s.clone(), m.clone()))
                .collect())
        }

        fn tombstones_of(&self, shas: &[String]) -> Result<Vec<(String, String)>, String> {
            Ok(self
                .tombstones
                .borrow()
                .iter()
                .filter(|((s, _), _)| shas.contains(s))
                .map(|((s, _), t)| (s.clone(), t.clone()))
                .collect())
        }

        fn renditions_of(&self, shas: &[String]) -> Result<Vec<(String, String, u32)>, String> {
            Ok(self
                .renditions
                .borrow()
                .iter()
                .filter(|(s, _, _)| shas.contains(s))
                .cloned()
                .collect())
        }

        fn put_mark(&self, sha256: &str, mark: &str, _: i64) -> Result<(), String> {
            self.marks
                .borrow_mut()
                .insert(sha256.to_owned(), mark.to_owned());
            Ok(())
        }

        fn put_tombstone(&self, sha256: &str, approval: &str, t: &str) -> Result<(), String> {
            self.tombstones
                .borrow_mut()
                .insert((sha256.to_owned(), approval.to_owned()), t.to_owned());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::memory::MemIndex;
    use super::*;

    #[test]
    fn a_long_list_of_named_blobs_is_paged_in_batches() {
        let db = MemIndex::default();
        let sha = |i: usize| format!("4{i:063x}");
        for i in 0..2_500 {
            db.rows.borrow_mut().push(Row {
                sha256: sha(i),
                account: "a".into(),
                bucket: "b".into(),
                key: format!("k{i}"),
                size: 1,
            });
        }
        // Every second blob, and some the index does not hold.
        let only: Vec<String> = (0..3_000).step_by(2).map(sha).collect();
        let mut ask = PageAsk {
            from: "00000000".into(),
            limit: 200,
            only: Some(only.clone()),
            ..PageAsk::default()
        };
        let mut seen = Vec::new();
        loop {
            let (blobs, more) = page(&db, &ask).expect("a page");
            assert!(blobs.len() <= 200);
            seen.extend(blobs.into_iter().map(|b| b.blob.sha256));
            if !more {
                break;
            }
            ask.after = seen.last().cloned();
        }
        assert_eq!(seen, only[..1_250]);
    }
}
