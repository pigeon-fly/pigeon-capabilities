//! Deleting, purging and restoring. A delete is a tombstone: the blob is hidden and its bytes
//! kept, undoable by a restore, until a separate purge, after the grace, removes the bytes for
//! good. Each is a write the person approves; this module makes the changes they approve and
//! what the host does once they have.

use pigeon_content::{DEFAULT_GRACE_MS, State, Tombstone, blob_key, valid_sha256};
use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::evidence::{BlobFacts, Evidence, Refusal, RunFacts, evidence_digest, judge, judge_run};

/// Blobs in one plan, at most.
pub const MAX_ITEMS: usize = 25;
/// The shortest grace a delete may give before a purge (a day).
pub const MIN_GRACE_MS: u64 = 24 * 60 * 60 * 1000;
/// The longest (a year).
pub const MAX_GRACE_MS: u64 = 365 * 24 * 60 * 60 * 1000;

/// One blob of a delete: what the person approves.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub sha256: String,
    pub size: u64,
    pub evidence_digest: String,
}

/// Whether `items` is a plan's list: 1 to [`MAX_ITEMS`] blobs, sorted by SHA-256, each once.
pub fn valid_items(items: &[Item]) -> bool {
    (1..=MAX_ITEMS).contains(&items.len())
        && items
            .iter()
            .all(|i| valid_sha256(&i.sha256) && valid_sha256(&i.evidence_digest))
        && items.windows(2).all(|w| w[0].sha256 < w[1].sha256)
}

/// A blob refused, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    pub sha256: String,
    #[serde(flatten)]
    pub refusal: Refusal,
}

/// A blob that may be deleted, with its evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Eligible {
    pub item: Item,
    pub evidence: Evidence,
}

/// What a review found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub run: String,
    pub eligible: Vec<Eligible>,
    pub refused: Vec<Refused>,
}

/// Reviews `blobs` of a run: the run rule, then the blob rule for each. A refused run is
/// `content.retention.run`, its reason in the problem's data.
pub fn review(run: &RunFacts, blobs: &[BlobFacts]) -> Result<Review, Problems> {
    let evidence = judge_run(run).map_err(|r| {
        Problems::one(
            Problem::error(codes::RUN, r.detail)
                .with("reason", r.reason)
                .at_path("run"),
        )
    })?;
    let mut out = Review {
        run: run.run.clone(),
        eligible: Vec::new(),
        refused: Vec::new(),
    };
    let mut blobs: Vec<&BlobFacts> = blobs.iter().collect();
    blobs.sort_by(|a, b| a.sha256.cmp(&b.sha256));
    blobs.dedup_by(|a, b| a.sha256 == b.sha256);
    for b in blobs {
        match judge(&evidence, b) {
            Ok(e) => out.eligible.push(Eligible {
                item: Item {
                    sha256: e.sha256.clone(),
                    size: e.size,
                    evidence_digest: evidence_digest(&e),
                },
                evidence: e,
            }),
            Err(refusal) => out.refused.push(Refused {
                sha256: b.sha256.clone(),
                refusal,
            }),
        }
    }
    Ok(out)
}

/// The change a delete carries: the run whose evidence it is, the exact blobs, and the grace
/// before a purge may remove their bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteChange {
    pub run: String,
    pub items: Vec<Item>,
    pub grace_ms: u64,
}

/// The change of `review`'s eligible blobs (the first [`MAX_ITEMS`]), or none if there are
/// none. `grace_ms` defaults to [`DEFAULT_GRACE_MS`].
pub fn delete_change(review: &Review, grace_ms: Option<u64>) -> Result<DeleteChange, Problems> {
    let grace_ms = grace_ms.unwrap_or(DEFAULT_GRACE_MS);
    check_grace(grace_ms)?;
    let items: Vec<Item> = review
        .eligible
        .iter()
        .take(MAX_ITEMS)
        .map(|e| e.item.clone())
        .collect();
    if items.is_empty() {
        return Err(Problems::one(Problem::error(
            codes::NONE,
            "no blob of the run may be deleted",
        )));
    }
    Ok(DeleteChange {
        run: review.run.clone(),
        items,
        grace_ms,
    })
}

fn check_grace(grace_ms: u64) -> Result<(), Problems> {
    if (MIN_GRACE_MS..=MAX_GRACE_MS).contains(&grace_ms) {
        Ok(())
    } else {
        Err(Problems::one(
            Problem::error(codes::GRACE, "the grace is a day to a year").at_path("grace_ms"),
        ))
    }
}

/// The tombstones an approved delete writes, at `env`'s time. When `now` (a fresh review) is
/// given, each item's evidence must be as approved, else `content.retention.stale`: the host
/// reviews again just before it writes.
pub fn tombstones(
    env: &Env,
    change: &DeleteChange,
    approval: &str,
    now: Option<&Review>,
) -> Result<Vec<Tombstone>, Problems> {
    if !valid_items(&change.items) {
        return Err(Problems::one(
            Problem::error(
                codes::ITEMS,
                "1 to 25 blobs, sorted by SHA-256, each once, with evidence digests",
            )
            .at_path("items"),
        ));
    }
    check_grace(change.grace_ms)?;
    let mut problems = Problems::new();
    if let Some(now) = now {
        for (n, item) in change.items.iter().enumerate() {
            let same = now.run == change.run && now.eligible.iter().any(|e| e.item == *item);
            if !same {
                problems.push(
                    Problem::error(
                        codes::STALE,
                        format!("{} is no longer eligible as approved", item.sha256),
                    )
                    .at_path(format!("items.{n}")),
                );
            }
        }
    }
    problems.into_result(())?;
    change
        .items
        .iter()
        .map(|i| {
            let mut t = Tombstone::new(
                env,
                &i.sha256,
                "redundant archive",
                approval,
                change.grace_ms,
            )?;
            t.evidence = i.evidence_digest.clone();
            Ok(t)
        })
        .collect()
}

/// One blob a purge removes for good: the object at its key, and its index row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PurgeItem {
    pub sha256: String,
    pub key: String,
    /// The tombstone's approval, so the purge names the delete it finishes.
    pub deleted_by: String,
}

/// The change a purge carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PurgeChange {
    pub items: Vec<PurgeItem>,
}

/// The purge of `tombstones` at `now_ms`: every one must be open and past its grace
/// (`content.tombstone`, `content.not_yet`).
pub fn purge_change(tombstones: &[Tombstone], now_ms: i64) -> Result<PurgeChange, Problems> {
    if tombstones.is_empty() || tombstones.len() > MAX_ITEMS {
        return Err(Problems::one(
            Problem::error(codes::ITEMS, "1 to 25 tombstones").at_path("tombstones"),
        ));
    }
    let mut problems = Problems::new();
    let mut items = Vec::new();
    for (n, t) in tombstones.iter().enumerate() {
        match t.purgeable(now_ms).and_then(|()| blob_key(&t.sha256)) {
            Ok(key) => items.push(PurgeItem {
                sha256: t.sha256.clone(),
                key,
                deleted_by: t.approval.clone(),
            }),
            Err(p) => problems.extend(p.under(&format!("tombstones.{n}"))),
        }
    }
    problems.into_result(())?;
    items.sort_by(|a, b| a.sha256.cmp(&b.sha256));
    items.dedup_by(|a, b| a.sha256 == b.sha256);
    Ok(PurgeChange { items })
}

/// The tombstones after an approved purge ran, at `now_ms`: each of the change's, purged.
pub fn purged(
    change: &PurgeChange,
    tombstones: &[Tombstone],
    now_ms: i64,
) -> Result<Vec<Tombstone>, Problems> {
    let mut out = Vec::new();
    let mut problems = Problems::new();
    for item in &change.items {
        match tombstones
            .iter()
            .find(|t| t.sha256 == item.sha256 && t.approval == item.deleted_by)
        {
            Some(t) if t.state == State::Purged => out.push(t.clone()),
            Some(t) => {
                let mut t = t.clone();
                match t.purged(now_ms) {
                    Ok(()) => out.push(t),
                    Err(p) => problems.extend(p),
                }
            }
            None => problems.push(Problem::error(
                pigeon_content::codes::TOMBSTONE,
                format!("no tombstone of {} by that delete", item.sha256),
            )),
        }
    }
    problems.into_result(out)
}

/// The change a restore carries: the blobs to show again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreChange {
    pub sha256s: Vec<String>,
}

/// The tombstones after a restore of `change` at `now_ms`: `content.tombstone` for a blob
/// purged already or with no open tombstone.
pub fn restored(
    change: &RestoreChange,
    tombstones: &[Tombstone],
    now_ms: i64,
) -> Result<Vec<Tombstone>, Problems> {
    let mut out = Vec::new();
    let mut problems = Problems::new();
    for sha in &change.sha256s {
        let mine: Vec<&Tombstone> = tombstones.iter().filter(|t| &t.sha256 == sha).collect();
        if !mine.iter().any(|t| t.state != State::Restored) {
            problems.push(Problem::error(
                pigeon_content::codes::TOMBSTONE,
                format!("{sha} is not deleted"),
            ));
            continue;
        }
        for t in mine {
            let mut t = t.clone();
            match t.restore(now_ms) {
                Ok(()) => out.push(t),
                Err(p) => problems.extend(p),
            }
        }
    }
    problems.into_result(out)
}
