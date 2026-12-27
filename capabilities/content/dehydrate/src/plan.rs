//! Reviewing, tombstoning, purging and restoring. A dehydrate is a tombstone of reason
//! [`DEHYDRATED`] carrying the evidence digest: the blob's bytes stay in the space's bucket,
//! the index row and its sightings stay, and a separate purge, after the grace and on fresh
//! evidence equal to the tombstone's, removes only the bytes. A restore before the purge
//! reopens the tombstone; after it, `buckets.hydrate` reads the blob back from its B2
//! location ([`Restore::hydrate`]).

use std::collections::{BTreeMap, BTreeSet};

use pigeon_content::{State, Tombstone, blob_key, valid_sha256};
use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::judge::{Blob, DEHYDRATED, Evidence, Policy, Reason, Verdict, judge};
use crate::map::{Location, SourceMap};

/// Blobs in one plan, at most.
pub const MAX_ITEMS: usize = 1000;
/// Kept blobs a review lists, at most (all are counted).
pub const KEPT_MAX: usize = 200;

/// One blob, and what was found at its copy's location (none: nothing there).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub blob: Blob,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<Evidence>,
}

/// One blob of a plan: what the person approves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub sha256: String,
    pub size: u64,
    pub location: Location,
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

/// A blob that may be dehydrated, with its evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Eligible {
    pub item: Item,
    pub evidence: Evidence,
}

/// A blob kept, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub sha256: String,
    pub reason: Reason,
    pub detail: String,
}

/// What a review found: the eligible blobs, the first [`KEPT_MAX`] kept, and the kept counted
/// by reason.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub eligible: Vec<Eligible>,
    pub kept: Vec<Kept>,
    pub counts: BTreeMap<Reason, u64>,
}

/// The rules on each row, at `now_ms`.
pub fn review(
    rows: &[Row],
    map: &SourceMap,
    mail_refs: &BTreeSet<String>,
    policy: &Policy,
    now_ms: i64,
) -> Result<Review, Problems> {
    let mut problems = map.check().under("sources");
    problems.extend(policy.check().under("policy"));
    problems.into_result(())?;
    let mut rows: Vec<&Row> = rows.iter().collect();
    rows.sort_by(|a, b| a.blob.sha256.cmp(&b.blob.sha256));
    rows.dedup_by(|a, b| a.blob.sha256 == b.blob.sha256);
    let mut out = Review::default();
    for r in rows {
        match judge(&r.blob, map, mail_refs, r.facts.as_ref(), policy, now_ms) {
            Verdict::Dehydratable {
                location,
                evidence,
                digest,
            } => out.eligible.push(Eligible {
                item: Item {
                    sha256: r.blob.sha256.clone(),
                    size: r.blob.size,
                    location,
                    evidence_digest: digest,
                },
                evidence,
            }),
            Verdict::Kept { reason, detail } => {
                *out.counts.entry(reason).or_default() += 1;
                if out.kept.len() < KEPT_MAX {
                    out.kept.push(Kept {
                        sha256: r.blob.sha256.clone(),
                        reason,
                        detail,
                    });
                }
            }
        }
    }
    Ok(out)
}

/// Why a tombstone is not written with a grace under a day (0.1.2).
pub const NO_GRACE: &str = "a tombstone is written with a grace of at least a day: a grace of 0 \
                            only shortens tombstones already written";

/// The change a tombstone write carries: the exact blobs and the grace before a purge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TombstoneChange {
    pub items: Vec<Item>,
    pub grace_ms: u64,
}

/// The change of `review`'s eligible blobs (the first [`MAX_ITEMS`]): `content.dehydrate.none`
/// when there are none.
pub fn tombstone_change(review: &Review, policy: &Policy) -> Result<TombstoneChange, Problems> {
    policy.check().into_result(())?;
    if policy.grace_days < crate::judge::MIN_TOMBSTONE_GRACE_DAYS {
        return Err(Problems::one(
            Problem::error(codes::POLICY, NO_GRACE).at_path("policy.grace_days"),
        ));
    }
    let items: Vec<Item> = review
        .eligible
        .iter()
        .take(MAX_ITEMS)
        .map(|e| e.item.clone())
        .collect();
    if items.is_empty() {
        return Err(Problems::one(Problem::error(
            codes::NONE,
            "no blob may be dehydrated",
        )));
    }
    Ok(TombstoneChange {
        items,
        grace_ms: policy.grace_ms(),
    })
}

fn items_problem() -> Problems {
    Problems::one(
        Problem::error(
            codes::ITEMS,
            "1 to 1000 blobs, sorted by SHA-256, each once, with evidence digests",
        )
        .at_path("items"),
    )
}

/// Whether `fresh` holds `item` eligible as approved: the same location and digest.
fn still(fresh: &Review, item: &Item) -> bool {
    fresh.eligible.iter().any(|e| {
        e.item.sha256 == item.sha256
            && e.item.location == item.location
            && e.item.evidence_digest == item.evidence_digest
    })
}

/// The tombstones an approved tombstone write makes, at `env`'s time: reason [`DEHYDRATED`],
/// the evidence digest, the grace. With a fresh review, each item must be as approved
/// (`content.dehydrate.stale`).
pub fn tombstones(
    env: &Env,
    change: &TombstoneChange,
    approval: &str,
    fresh: Option<&Review>,
) -> Result<Vec<Tombstone>, Problems> {
    if !valid_items(&change.items) {
        return Err(items_problem());
    }
    if change.grace_ms < u64::from(crate::judge::MIN_TOMBSTONE_GRACE_DAYS) * 24 * 3_600_000 {
        return Err(Problems::one(
            Problem::error(codes::POLICY, NO_GRACE).at_path("grace_ms"),
        ));
    }
    let mut problems = Problems::new();
    if let Some(fresh) = fresh {
        for (n, item) in change.items.iter().enumerate() {
            if !still(fresh, item) {
                problems.push(
                    Problem::error(
                        codes::STALE,
                        format!("{} is no longer dehydratable as approved", item.sha256),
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
            let mut t = Tombstone::new(env, &i.sha256, DEHYDRATED, approval, change.grace_ms)?;
            t.evidence = i.evidence_digest.clone();
            Ok(t)
        })
        .collect()
}

/// One blob a purge removes from the space's bucket: the object at its blob key. Its index
/// row, sightings and catalogue stay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PurgeItem {
    pub sha256: String,
    /// Under `blobs/sha256/`, always.
    pub key: String,
    /// Where its bytes stay, for a restore.
    pub location: Location,
    /// The tombstone's approval, so the purge names the dehydrate it finishes.
    pub deleted_by: String,
}

/// The change a purge carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PurgeChange {
    pub items: Vec<PurgeItem>,
}

/// The purge of `tombstones` at `now_ms`, on a `fresh` review: each must be a dehydrate's
/// (`content.dehydrate.not_dehydrated`), open and past its grace (`content.tombstone`,
/// `content.not_yet`), and its blob still eligible on fresh evidence whose digest is the
/// tombstone's, no mail referencing it (`content.dehydrate.stale`).
pub fn purge_change(
    tombstones: &[Tombstone],
    fresh: &Review,
    now_ms: i64,
) -> Result<PurgeChange, Problems> {
    if tombstones.is_empty() || tombstones.len() > MAX_ITEMS {
        return Err(Problems::one(
            Problem::error(codes::ITEMS, "1 to 1000 tombstones").at_path("tombstones"),
        ));
    }
    let mut problems = Problems::new();
    let mut items = Vec::new();
    for (n, t) in tombstones.iter().enumerate() {
        let at = format!("tombstones.{n}");
        if t.reason != DEHYDRATED {
            problems.push(
                Problem::error(
                    codes::NOT_DEHYDRATED,
                    format!("the tombstone of {} is not a dehydrate's", t.sha256),
                )
                .at_path(at),
            );
            continue;
        }
        if let Err(p) = t.purgeable(now_ms) {
            problems.extend(p.under(&at));
            continue;
        }
        let Some(e) = fresh.eligible.iter().find(|e| e.item.sha256 == t.sha256) else {
            let why = fresh
                .kept
                .iter()
                .find(|k| k.sha256 == t.sha256)
                .map_or("it was not reviewed".to_owned(), |k| k.detail.clone());
            problems.push(
                Problem::error(
                    codes::STALE,
                    format!("{} is no longer dehydratable: {why}", t.sha256),
                )
                .at_path(at),
            );
            continue;
        };
        if e.item.evidence_digest != t.evidence {
            problems.push(
                Problem::error(
                    codes::STALE,
                    format!(
                        "{}'s copy is not as it was when it was tombstoned",
                        t.sha256
                    ),
                )
                .at_path(at),
            );
            continue;
        }
        match blob_key(&t.sha256) {
            Ok(key) => items.push(PurgeItem {
                sha256: t.sha256.clone(),
                key,
                location: e.item.location.clone(),
                deleted_by: t.approval.clone(),
            }),
            Err(p) => problems.extend(p.under(&at)),
        }
    }
    problems.into_result(())?;
    items.sort_by(|a, b| a.sha256.cmp(&b.sha256));
    items.dedup_by(|a, b| a.sha256 == b.sha256);
    Ok(PurgeChange { items })
}

/// The tombstones once an approved purge removed the bytes, at `now_ms`.
pub fn purged(
    change: &PurgeChange,
    tombstones: &[Tombstone],
    now_ms: i64,
) -> Result<Vec<Tombstone>, Problems> {
    let mut out = Vec::new();
    let mut problems = Problems::new();
    for item in &change.items {
        match tombstones.iter().find(|t| {
            t.sha256 == item.sha256 && t.approval == item.deleted_by && t.reason == DEHYDRATED
        }) {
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
                format!(
                    "no dehydrate's tombstone of {} by that approval",
                    item.sha256
                ),
            )),
        }
    }
    problems.into_result(out)
}

/// A dehydrated blob: its tombstone, and where its bytes are in B2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dehydrated {
    pub sha256: String,
    pub location: Location,
    pub tombstone: Tombstone,
}

/// The change a restore carries: the blobs to bring back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreChange {
    pub sha256s: Vec<String>,
}

/// The keys of one B2 bucket a `buckets.hydrate` run reads back (its job's `keys`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HydrateKeys {
    pub account: String,
    pub bucket: String,
    /// Sorted, each once.
    pub keys: Vec<String>,
}

/// What a restore does: reopen the tombstones not purged yet, and read back the bytes of
/// those purged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restore {
    /// The tombstones restored (their bytes never left).
    pub restored: Vec<Tombstone>,
    /// The blobs purged, by B2 bucket: hydrate these keys.
    pub hydrate: Vec<HydrateKeys>,
}

/// Groups purged blobs' locations by account and bucket.
pub fn hydrate_keys<'a>(locations: impl IntoIterator<Item = &'a Location>) -> Vec<HydrateKeys> {
    let mut by: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    for l in locations {
        by.entry((l.account.clone(), l.bucket.clone()))
            .or_default()
            .insert(l.key.clone());
    }
    by.into_iter()
        .map(|((account, bucket), keys)| HydrateKeys {
            account,
            bucket,
            keys: keys.into_iter().collect(),
        })
        .collect()
}

/// The restore of `change` at `now_ms`: `content.dehydrate.not_dehydrated` for a blob no
/// dehydrate tombstoned.
pub fn restore(
    change: &RestoreChange,
    dehydrated: &[Dehydrated],
    now_ms: i64,
) -> Result<Restore, Problems> {
    let mut out = Restore::default();
    let mut purged = Vec::new();
    let mut problems = Problems::new();
    for sha in &change.sha256s {
        let mine: Vec<&Dehydrated> = dehydrated
            .iter()
            .filter(|d| &d.sha256 == sha && d.tombstone.reason == DEHYDRATED)
            .collect();
        if let Some(d) = mine.iter().find(|d| d.tombstone.state == State::Purged) {
            purged.push(d.location.clone());
            continue;
        }
        let open: Vec<&&Dehydrated> = mine
            .iter()
            .filter(|d| d.tombstone.state == State::Open)
            .collect();
        if open.is_empty() {
            problems.push(Problem::error(
                codes::NOT_DEHYDRATED,
                format!("{sha} is not dehydrated"),
            ));
            continue;
        }
        for d in open {
            let mut t = d.tombstone.clone();
            match t.restore(now_ms) {
                Ok(()) => out.restored.push(t),
                Err(p) => problems.extend(p),
            }
        }
    }
    problems.into_result(())?;
    out.hydrate = hydrate_keys(&purged);
    Ok(out)
}
