//! The dedupe index: the rows one manifest part adds. A blob row is proof that the space holds
//! the blob; only a live run's `upload` and `duplicate` lines make one. Ported from the
//! platform's `ingest/index.rs` (`apply_part`) as typed rows: the host's storage (SQLite, D1)
//! writes them, each insert idempotent (`ON CONFLICT DO NOTHING`), after marking the part
//! applied.

use pigeon_content::{Verdict, blob_key};
use pigeon_content_manifest::{ManifestLine, Strength};
use serde::{Deserialize, Serialize};

/// Whether a line of a live run proves the space holds its blob: `upload` or `duplicate`,
/// with a digest. Never true of a dry run's lines, whose first sightings stored nothing.
pub fn proves_stored(l: &ManifestLine) -> bool {
    matches!(l.verdict, Verdict::Upload | Verdict::Duplicate) && !l.sha256.is_empty()
}

/// An `index_blobs` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobRow {
    pub sha256: String,
    pub blake3: String,
    pub size: u64,
    pub mime: String,
    pub kind: String,
    /// The wire name predates other destinations.
    pub r2_key: String,
    pub simhash: Option<String>,
    pub first_run: String,
    pub first_seen_ms: i64,
}

/// An `index_sightings` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SightingRow {
    pub id: String,
    pub sha256: String,
    pub account: String,
    pub bucket: String,
    pub key: String,
    pub parent_sha256: Option<String>,
    pub member_path: Option<String>,
    pub member_index: Option<u64>,
    pub depth: u32,
    pub norm_name: String,
    pub etag: Option<String>,
    pub size: u64,
    pub modified: Option<String>,
    pub decision: String,
    pub reason: String,
    /// Comma-separated.
    pub flags: String,
    pub run: String,
    pub seen_ms: i64,
}

/// An `index_hints` row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HintRow {
    pub a: String,
    pub b: String,
    pub kind: String,
    pub score: Option<f64>,
    pub run: String,
}

/// What one part adds to the index.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IndexRows {
    pub blobs: Vec<BlobRow>,
    pub sightings: Vec<SightingRow>,
    pub hints: Vec<HintRow>,
}

fn name<T: Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::String(s)) => s,
        _ => String::new(),
    }
}

/// The rows manifest part `lines` of run `run` adds. A dry run's part adds none. An
/// `unchanged` line adds nothing (it was decided from the sighting it would make); a message
/// line that stored nothing adds nothing, so it never occupies the sighting id a later
/// successful attempt needs.
pub fn index_rows(run: &str, lines: &[ManifestLine], dry_run: bool) -> IndexRows {
    let mut out = IndexRows::default();
    if dry_run {
        return out;
    }
    for l in lines {
        let stored = proves_stored(l);
        if l.verdict == Verdict::Unchanged || l.origin.mail.is_some() && !stored {
            continue;
        }
        if stored {
            let key = l
                .r2_key
                .clone()
                .or_else(|| blob_key(&l.sha256).ok())
                .unwrap_or_default();
            out.blobs.push(BlobRow {
                sha256: l.sha256.clone(),
                blake3: l.blake3.clone(),
                size: l.size,
                mime: l.mime.clone(),
                kind: name(&l.kind),
                r2_key: key,
                simhash: l.simhash.clone(),
                first_run: run.to_string(),
                first_seen_ms: l.at_ms,
            });
        }
        let m = l.member.as_ref();
        out.sightings.push(SightingRow {
            id: l.id.clone(),
            sha256: l.sha256.clone(),
            account: l.origin.account.clone(),
            bucket: l.origin.bucket.clone(),
            key: l.origin.key.clone(),
            parent_sha256: m.map(|m| m.parent_sha256.clone()),
            member_path: m.map(|m| m.path.clone()),
            member_index: m.map(|m| m.index),
            depth: m.map_or(0, |m| m.depth),
            norm_name: l.norm_name.clone(),
            etag: l.origin.etag.clone(),
            size: l.size,
            modified: l.origin.modified.clone(),
            decision: name(&l.verdict),
            reason: name(&l.reason),
            flags: l.flags.iter().map(name).collect::<Vec<_>>().join(","),
            run: run.to_string(),
            seen_ms: l.at_ms,
        });
        // Links to transform outputs: from the original's blob when it was read, else from
        // its sighting.
        for t in &l.transform {
            let a = if l.sha256.is_empty() {
                format!("sighting:{}", l.id)
            } else {
                l.sha256.clone()
            };
            let (kind, score) = match t.strength {
                Strength::Exact => ("transform_exact", 1.0),
                Strength::Ambiguous => ("transform_ambiguous", 0.5),
            };
            out.hints.push(HintRow {
                a,
                b: t.sha256.clone(),
                kind: kind.into(),
                score: Some(score),
                run: run.to_string(),
            });
        }
        if !l.sha256.is_empty() {
            for h in &l.hints {
                out.hints.push(HintRow {
                    a: l.sha256.clone(),
                    b: h.other.clone(),
                    kind: h.kind.clone(),
                    score: h.score,
                    run: run.to_string(),
                });
            }
        }
    }
    out
}
