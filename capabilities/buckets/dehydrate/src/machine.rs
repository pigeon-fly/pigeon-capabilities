//! The run as a [`Machine`]: read the blobs mail references, walk the space's content index a
//! page at a time in SHA-256 order (its shard's part), and for each blob do what the job's
//! [`Mode`] says, by `content.dehydrate`'s rules; then end with a [`Report`].
//!
//! ```text
//! MailRefs → Walking (page → each blob: head → record? → read? → lock? → writes)* → Done
//! any of them → Failed;  Walking → Stopped (the time, the budget, or a stop)
//! ```
//!
//! For each blob, in order: a blob whose bytes a dehydrate already purged is passed over
//! (`gone`); the rules that need no B2 request (another tombstone, mail, quarantine, a sighting
//! the map takes) keep it or not; then its copy is HEADed and, by mode:
//!
//! - **inventory**: the HEAD (and, when it claims no SHA-256, the export's record): a `sized`
//!   evidence, judged; `candidates` counts what would pass once read back and locked;
//! - **verify**: the copy read back and hashed ([`Ask::Read`]): its [`Mark`] `verified` (every
//!   rule passes, or all but the lock) or `kept` with the reason;
//! - **lock**: a verified copy, the same as verified, locked ([`Ask::Lock`], governance) until
//!   [`Policy::lock_until`] unless already locked to [`Policy::locked_from`] at least; never
//!   shortened;
//! - **tombstone**: a verified copy, the same as verified and locked: a tombstone of reason
//!   `dehydrated` with the evidence digest, approved by the run;
//! - **purge**: an open dehydrate tombstone past its grace (else `not_yet`): the copy read back
//!   again, judged afresh with the mail references now; only on a digest equal to the
//!   tombstone's is the blob's key deleted ([`Ask::Delete`], always under `blobs/sha256/`),
//!   the tombstone closed `purged` and the mark `purged`. A blob mail now references has its
//!   tombstone restored instead;
//! - **restore**: no B2 request: an open dehydrate tombstone is restored; a purged one's B2
//!   location goes to [`Report::hydrate`] for a `buckets.hydrate` run of those keys, and once
//!   the index says the bytes are back (`stored`), its tombstone is closed `restored`.
//! - **shorten** (0.1.2): no B2 request: an open dehydrate tombstone is made purgeable from
//!   the policy's grace after it was written, when that is sooner than it was (never later);
//!   its mark is left as it is.
//!
//! With the policy's `require_rendition` (0.1.4), every mode but a restore and a shorten first
//! asks whether the space's bucket holds the blob's checked lighter copy ([`Ask::Rendition`]),
//! before any B2 request; the index naming no record of one ([`Indexed::renditions`]), it is
//! not asked. Without one the blob is kept (`no_rendition`), and a purge restores its
//! tombstone, as for one mail references.
//!
//! A dry run reads and judges and writes nothing (no lock, mark, tombstone or delete).
//!
//! **Failures and throttles** as `buckets.export`'s (0.1.3): each effect is tried
//! [`ATTEMPTS`] times ([`BACKOFF_MS`] apart); a throttle (`buckets.s3.slow_down`) is waited
//! out ([`pigeon_buckets_s3::throttle_wait`], [`THROTTLE_TRIES`] in a row before it counts as
//! a try) and slows the run ([`Pace`]); a read that came further since its last failure
//! ([`Answer::Reading`]) has its tries anew; a blob whose effect keeps failing is counted `failed`
//! with its reason and the walk goes on, [`FAILS_MAX`] in a row failing the run. A page or the
//! mail references that cannot be read fail the run: nothing is judged without them.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use pigeon_content::{State, Tombstone, blob_key, valid_sha256};
use pigeon_content_dehydrate::{
    DEHYDRATED, Evidence, HydrateKeys, Level, Location, Mark, MarkState, NO_RENDITION, Policy,
    Reason, Rendition, Target, Verdict, evidence_digest, hydrate_keys, judge, target,
};
use pigeon_kit::machine::{Common, Machine, Progress, Reply, SchemaRange, Step};
use pigeon_kit::{Code, Declaration, Env, Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codes;
use crate::job::{JobSpec, Mode, Resume, Shard};

/// Tries of one effect before it counts as failed.
pub const ATTEMPTS: u32 = 3;
/// The pause before each retry, by retry.
pub const BACKOFF_MS: [u64; 2] = [1_000, 10_000];
/// Throttled tries of one effect in a row waited out before they count as one of its
/// [`ATTEMPTS`].
pub const THROTTLE_TRIES: u32 = 12;
/// The pace a run first keeps between blobs once throttled; doubled by each throttle, to
/// [`PACE_MAX_MS`].
pub const PACE_FIRST_MS: u64 = 250;
///
/// 2 s since 0.1.7 (10 s before). Every refusal is already waited out by itself
/// (`throttle_wait`); the pace only keeps a run from coming straight back. At 10 s, eased by a
/// tenth each 50 answers, a run refused now and then sat at the longest pace for good: 16
/// shards went at 1.6 blobs a second whatever B2 would have answered.
pub const PACE_MAX_MS: u64 = 2_000;
/// B2 answers in a row after which the pace eases by a third.
pub const PACE_EASE_AFTER: u32 = 10;
/// Blobs a page asks for.
pub const PAGE_BLOBS: u32 = 100;
/// Failures and kept blobs the report lists, each; past it, only counted.
pub const LIST_MAX: usize = 1_000;
/// B2 locations a restore's report names; past it, counted, and a later run names the rest.
pub const KEYS_MAX: usize = 10_000;
/// Notes the report keeps.
pub const NOTES_MAX: usize = 100;
/// Blobs that fail in a row before the run fails.
pub const FAILS_MAX: u32 = 5;

fn is_zero(n: &u32) -> bool {
    *n == 0
}
fn is_zero64(n: &u64) -> bool {
    *n == 0
}

/// How a run slows itself while B2 throttles it (per machine, so per shard): `ms` between one
/// blob's first B2 request and the next's, raised on each throttle and eased after
/// [`PACE_EASE_AFTER`] answers in a row. Left out of the snapshot while idle.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pace {
    #[serde(skip_serializing_if = "is_zero64")]
    pub ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "is_zero")]
    pub calm: u32,
}

impl Pace {
    pub fn is_idle(&self) -> bool {
        *self == Pace::default()
    }

    pub fn throttled(&mut self) {
        self.ms = self.ms.saturating_mul(2).clamp(PACE_FIRST_MS, PACE_MAX_MS);
        self.calm = 0;
    }

    pub fn succeeded(&mut self) {
        if self.ms == 0 {
            return;
        }
        self.calm = self.calm.saturating_add(1);
        if self.calm >= PACE_EASE_AFTER {
            self.calm = 0;
            self.ms = self.ms.saturating_mul(2) / 3;
            if self.ms < PACE_FIRST_MS / 2 {
                *self = Pace::default();
            }
        }
    }

    fn holds(&self, now_ms: i64) -> Option<i64> {
        self.next_at_ms.filter(|at| self.ms > 0 && *at > now_ms)
    }

    fn went(&mut self, now_ms: i64) {
        // A snapshot from before 0.1.7 may hold a longer one.
        self.ms = self.ms.min(PACE_MAX_MS);
        self.next_at_ms = (self.ms > 0)
            .then(|| now_ms.saturating_add(i64::try_from(self.ms).unwrap_or(i64::MAX)));
    }
}

/// What the index holds of one blob, as a page answers it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Indexed {
    pub blob: pigeon_content_dehydrate::Blob,
    /// Its dehydrate row, if a run wrote one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<Mark>,
    /// Whether the space's bucket holds the blob's key now (a restore asks it of purged
    /// blobs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored: Option<bool>,
    /// The keys of its lighter copies' records, as the index names them (0.1.4): where to look,
    /// never proof of one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub renditions: Vec<String>,
}

/// What a HEAD found at a B2 location.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub size: u64,
    /// The `x-amz-meta-sha256` metadata (or the provider's own), when there is one: a claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Object Lock: `x-amz-object-lock-retain-until-date` and `-mode`, when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retain_until_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

/// What the run asks its host. On the wire: `{"effect": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum Ask {
    /// The SHA-256 of every blob a mail line (`index/lines/…`, `index/records/…`,
    /// `index/deliveries/…`) references, within `from` (inclusive) and `below` (exclusive).
    /// Answered [`Answer::MailRefs`]. Once per run.
    MailRefs {
        from: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        below: Option<String>,
    },
    /// A page of the content index in SHA-256 order: blobs `>= from`, `> after`, `< below`,
    /// at most `limit`, only those named in `only` if set. Answered [`Answer::Page`].
    Page {
        from: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        below: Option<String>,
        limit: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        only: Option<Vec<String>>,
    },
    /// Whether the space's bucket holds a lighter copy of the blob `sha256` now, whole and by
    /// its SHA-256, by one of the `records` (`content.renditions::replaced`). Answered
    /// [`Answer::Rendition`] (0.1.4).
    Rendition {
        sha256: String,
        records: Vec<String>,
    },
    /// HEAD the copy at `location`. Answered [`Answer::Head`].
    Head { location: Location },
    /// What an earlier `buckets.export` run recorded of `location` (its multipart lines'
    /// SHA-256). Answered [`Answer::ExportRecord`].
    ExportRecord { location: Location },
    /// Read the copy at `location` (`size` bytes, by ranges) and hash it. Answered
    /// [`Answer::Read`].
    Read { location: Location, size: u64 },
    /// Lock the copy at `location` (Object Lock, governance) until `until_ms`, never
    /// shortening a lock. Answered [`Answer::Locked`].
    Lock { location: Location, until_ms: i64 },
    /// Upsert the blob's dehydrate row. Answered `done`.
    Mark { mark: Mark },
    /// Upsert a tombstone (by SHA-256 and approval). Answered `done`.
    Tombstone { tombstone: Tombstone },
    /// Delete the space's bucket's object at `key`: always under `blobs/sha256/`, and the host
    /// refuses any other. Absent is done. The index row stays. Answered `done`.
    Delete { key: String },
}

impl Ask {
    /// Its kind, as the declaration's `machine.effects` lists it.
    pub fn name(&self) -> &'static str {
        match self {
            Ask::MailRefs { .. } => "mail_refs",
            Ask::Page { .. } => "page",
            Ask::Rendition { .. } => "rendition",
            Ask::Head { .. } => "head",
            Ask::ExportRecord { .. } => "export_record",
            Ask::Read { .. } => "read",
            Ask::Lock { .. } => "lock",
            Ask::Mark { .. } => "mark",
            Ask::Tombstone { .. } => "tombstone",
            Ask::Delete { .. } => "delete",
        }
    }

    /// Whether it asks B2.
    pub fn b2(&self) -> bool {
        matches!(
            self,
            Ask::Head { .. } | Ask::ExportRecord { .. } | Ask::Read { .. } | Ask::Lock { .. }
        )
    }

    /// Whether it writes (a dry run asks none of these).
    pub fn writes(&self) -> bool {
        matches!(
            self,
            Ask::Lock { .. } | Ask::Mark { .. } | Ask::Tombstone { .. } | Ask::Delete { .. }
        )
    }
}

/// Every effect: the kit's common ones and the run's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Effect {
    Common(Common),
    Ask(Ask),
}

/// What the host answers. On the wire: `{"answer": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Answer {
    MailRefs {
        #[serde(default)]
        sha256s: Vec<String>,
    },
    Page {
        #[serde(default)]
        blobs: Vec<Indexed>,
        /// Whether more blobs follow the last.
        more: bool,
    },
    /// The lighter copy that stands in for the blob; none, and why not.
    Rendition {
        #[serde(default)]
        rendition: Option<Rendition>,
        #[serde(default)]
        why: Option<String>,
    },
    /// The HEAD: none when B2 holds nothing there (`404`).
    Head {
        #[serde(default)]
        object: Option<Found>,
    },
    ExportRecord {
        #[serde(default)]
        size: Option<u64>,
        #[serde(default)]
        sha256: Option<String>,
    },
    /// The bytes read: how many, and their SHA-256.
    Read { size: u64, sha256: String },
    /// A read that failed part way (0.1.6): the bytes read and hashed so far, which the host
    /// keeps and goes on from when asked again, and why it failed.
    Reading { read: u64, problems: Problems },
    /// The lock as it now is.
    Locked { retain_until_ms: i64, mode: String },
}

/// Every outcome.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Outcome {
    Reply(Reply),
    Answer(Answer),
}

/// Where the run is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    MailRefs,
    Walking,
    Done,
    Stopped,
    Failed,
}

impl Phase {
    pub fn ended(self) -> bool {
        matches!(self, Phase::Done | Phase::Stopped | Phase::Failed)
    }
}

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ending {
    Done,
    Stopped,
    Failed,
}

/// Why a run stops.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopWhy {
    Asked,
    Time,
    Budget(String),
}

/// The run's counts. Each left out while 0, and 0 in a record from before.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Counts {
    /// Blobs this run took, and their bytes.
    pub blobs: u64,
    pub bytes: u64,
    /// Passed over: a dehydrate already purged their bytes.
    #[serde(skip_serializing_if = "is_zero64")]
    pub gone: u64,
    /// Every rule passes.
    #[serde(skip_serializing_if = "is_zero64")]
    pub dehydratable: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub dehydratable_bytes: u64,
    /// An inventory's: would pass once read back and locked.
    #[serde(skip_serializing_if = "is_zero64")]
    pub candidates: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub candidate_bytes: u64,
    /// Kept by a rule ([`Report::kept`] by reason).
    #[serde(skip_serializing_if = "is_zero64")]
    pub kept: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub kept_bytes: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub heads: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub reads: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub bytes_read: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub verified: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub verified_bytes: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub locked: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub already_locked: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub tombstoned: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub tombstoned_bytes: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub already_tombstoned: u64,
    /// A purge's: tombstones still in their grace.
    #[serde(skip_serializing_if = "is_zero64")]
    pub not_yet: u64,
    /// A purge's: blobs with no open dehydrate tombstone.
    #[serde(skip_serializing_if = "is_zero64")]
    pub not_tombstoned: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub purged: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub purged_bytes: u64,
    /// A purge's or tombstone's: tombstoned blobs whose evidence is no longer the tombstone's.
    #[serde(skip_serializing_if = "is_zero64")]
    pub stale: u64,
    /// Tombstones restored (by a restore, or a purge for mail now referencing the blob).
    #[serde(skip_serializing_if = "is_zero64")]
    pub restored: u64,
    /// A restore's: purged blobs to read back, by [`Report::hydrate`].
    #[serde(skip_serializing_if = "is_zero64")]
    pub to_hydrate: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub to_hydrate_bytes: u64,
    /// A restore's: blobs no dehydrate tombstoned.
    #[serde(skip_serializing_if = "is_zero64")]
    pub not_dehydrated: u64,
    /// A shorten's (0.1.2): open dehydrate tombstones made purgeable sooner, and their bytes;
    /// those already purgeable within the grace, left as they were.
    #[serde(skip_serializing_if = "is_zero64")]
    pub shortened: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub shortened_bytes: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub already_short: u64,
    /// A dry run's: what a run would do.
    #[serde(skip_serializing_if = "is_zero64")]
    pub would_lock: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub would_tombstone: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub would_purge: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub would_restore: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub would_shorten: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub failed: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub throttled: u64,
    #[serde(skip_serializing_if = "is_zero64")]
    pub throttle_ms: u64,
}

/// A source map rule's totals (an inventory's chiefly).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleTotals {
    pub rule: usize,
    pub blobs: u64,
    pub bytes: u64,
    /// Copies B2 holds, and those it does not.
    pub found: u64,
    pub missing: u64,
    pub candidates: u64,
    pub candidate_bytes: u64,
    pub dehydratable: u64,
    pub dehydratable_bytes: u64,
}

/// A blob kept, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptLine {
    pub sha256: String,
    pub reason: Reason,
    pub detail: String,
}

/// A blob not judged or not acted on, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub sha256: String,
    pub reason: String,
}

/// What a run ends with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub space: String,
    pub run: String,
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard: Option<Shard>,
    pub ending: Ending,
    pub counts: Counts,
    /// Kept blobs by reason.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kept: BTreeMap<Reason, u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<RuleTotals>,
    /// The first [`LIST_MAX`] kept blobs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_list: Vec<KeptLine>,
    /// The first [`LIST_MAX`] failures.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<Failure>,
    /// A restore's: the B2 keys a `buckets.hydrate` run reads back, by bucket.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hydrate: Vec<HydrateKeys>,
    /// The last SHA-256 decided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub problems: Problems,
    pub started_ms: i64,
    pub ended_ms: i64,
}

impl Report {
    /// Where a run that continues this stopped one starts.
    pub fn resume(&self) -> Option<Resume> {
        (self.ending == Ending::Stopped).then(|| Resume {
            run: self.run.clone(),
            after: self.after.clone(),
        })
    }
}

/// What the blob in hand waits for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Its lighter copy, looked for in the space's bucket (0.1.4).
    Rendition,
    Head,
    Record,
    Read,
    Lock,
    /// Its writes, one at a time.
    Write,
}

/// What a blob counts as once its writes are done.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tally {
    Kept {
        reason: Reason,
        detail: String,
    },
    Dehydratable,
    /// Verified (every rule but perhaps the lock: `dehydratable` says whether all).
    Verified {
        dehydratable: bool,
    },
    Locked,
    AlreadyLocked,
    Tombstoned,
    Purged,
    Stale {
        detail: String,
    },
    Restored,
    /// A tombstone's grace shortened (0.1.2).
    Shortened,
    /// Nothing more to count (an inventory's, counted when judged).
    Counted,
}

/// The blob in hand.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    pub row: Indexed,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    pub stage: Stage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found: Option<Found>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub writes: VecDeque<Ask>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tally: Option<Tally>,
    /// Whether its first B2 request went (past the pace).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paced: bool,
}

/// The run's state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dehydrate {
    pub job: JobSpec,
    #[serde(default)]
    pub phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    /// The blobs mail references, in this run's part.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub mail: BTreeSet<String>,
    /// The last SHA-256 a page answered (the next page starts after it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Whether the last page was read.
    #[serde(default)]
    pub listed: bool,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub queue: VecDeque<Indexed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<Work>,
    /// The last SHA-256 decided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default)]
    pub counts: Counts,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kept: BTreeMap<Reason, u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<RuleTotals>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_list: Vec<KeptLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<Failure>,
    /// A restore's B2 locations to read back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to_hydrate: Vec<Location>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub problems: Problems,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attempt: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub throttles: u32,
    /// How far the read asked has come over its failures ([`Answer::Reading`]): one that comes
    /// further has its tries anew, so a large copy is not failed for throttles far apart.
    #[serde(default, skip_serializing_if = "is_zero64")]
    pub read_to: u64,
    /// Blobs that failed in a row ([`FAILS_MAX`]), those kept without asking B2 not counted.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fails: u32,
    #[serde(default, skip_serializing_if = "Pace::is_idle")]
    pub pace: Pace,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopping: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<Effect>,
}

type Next = Step<Effect, Report>;

/// The mark of a blob once its copy is locked: still `tombstoned` if it is.
fn locked_state(w: &Work) -> MarkState {
    if w.row.blob.dehydrated().is_some() {
        MarkState::Tombstoned
    } else {
        MarkState::Locked
    }
}

fn said(problems: &Problems) -> String {
    problems
        .iter()
        .map(|p| p.message.as_str())
        .collect::<Vec<_>>()
        .join("; ")
}

impl Dehydrate {
    /// A run of `job`, not yet started. The host checks the job first ([`JobSpec::check`]).
    pub fn new(job: JobSpec) -> Self {
        let phase = if matches!(job.mode, Mode::Restore | Mode::Shorten) {
            Phase::Walking
        } else {
            Phase::MailRefs
        };
        let rules = (0..job.sources.rules.len())
            .map(|rule| RuleTotals {
                rule,
                ..RuleTotals::default()
            })
            .collect();
        Dehydrate {
            job,
            phase,
            started_ms: None,
            ended_ms: None,
            mail: BTreeSet::new(),
            cursor: None,
            listed: false,
            queue: VecDeque::new(),
            work: None,
            after: None,
            counts: Counts::default(),
            kept: BTreeMap::new(),
            rules,
            kept_list: Vec::new(),
            failures: Vec::new(),
            to_hydrate: Vec::new(),
            notes: Vec::new(),
            problems: Problems::new(),
            attempt: 0,
            throttles: 0,
            read_to: 0,
            fails: 0,
            pace: Pace::default(),
            stopping: false,
            asked: Vec::new(),
        }
    }

    /// Stop: after the blob in hand, the run ends `stopped`, checkpointed.
    pub fn stop(&mut self) {
        if !self.phase.ended() {
            self.stopping = true;
        }
    }

    /// The approval the run's tombstones name: the approved (parent) run.
    pub fn approval(&self) -> String {
        self.job
            .shard
            .as_ref()
            .map_or_else(|| self.job.run.clone(), |s| s.parent.clone())
    }

    /// The report, as it stands.
    pub fn report(&self) -> Report {
        Report {
            space: self.job.space.clone(),
            run: self.job.run.clone(),
            mode: self.job.mode,
            dry_run: self.job.dry_run,
            shard: self.job.shard.clone(),
            ending: match self.phase {
                Phase::Done => Ending::Done,
                Phase::Stopped => Ending::Stopped,
                _ => Ending::Failed,
            },
            counts: self.counts.clone(),
            kept: self.kept.clone(),
            rules: self.rules.clone(),
            kept_list: self.kept_list.clone(),
            failures: self.failures.clone(),
            hydrate: hydrate_keys(&self.to_hydrate),
            after: self.after.clone(),
            notes: self.notes.clone(),
            problems: self.problems.clone(),
            started_ms: self.started_ms.unwrap_or_default(),
            ended_ms: self.ended_ms.or(self.started_ms).unwrap_or_default(),
        }
    }

    /// Its progress: blobs decided.
    pub fn progress_now(&self) -> Progress {
        let c = &self.counts;
        let mut label = format!(
            "{} blobs: {} dehydratable, {} kept",
            c.blobs, c.dehydratable, c.kept
        );
        for (n, what) in [
            (c.verified, "verified"),
            (c.locked, "locked"),
            (c.tombstoned, "tombstoned"),
            (c.purged, "purged"),
            (c.restored, "restored"),
            (c.failed, "failed"),
        ] {
            if n > 0 {
                label.push_str(&format!(", {n} {what}"));
            }
        }
        if c.throttled > 0 {
            label.push_str(&format!(
                ", throttled {} times ({} s waited)",
                c.throttled,
                c.throttle_ms / 1000
            ));
        }
        Progress {
            unit: "blobs".into(),
            done: c.blobs,
            total: None,
            label,
        }
    }

    fn started(&self) -> i64 {
        self.started_ms.unwrap_or_default()
    }

    fn note(&mut self, note: String) {
        if self.notes.len() >= NOTES_MAX {
            self.notes.remove(0);
        }
        self.notes.push(note);
    }

    fn ask(&mut self, effects: Vec<Effect>) -> Next {
        self.asked = effects.clone();
        Step::Do(effects)
    }

    fn one(&mut self, ask: Ask) -> Next {
        self.ask(vec![Effect::Ask(ask)])
    }

    fn fail_with(&mut self, env: &Env, code: Code, message: String) -> Next {
        self.problems.push(Problem::error(code, message));
        self.phase = Phase::Failed;
        self.end(env)
    }

    fn end(&mut self, env: &Env) -> Next {
        self.queue.clear();
        self.work = None;
        self.asked.clear();
        if self.phase == Phase::Done && self.counts.failed > 0 {
            self.problems.push(Problem::warning(
                codes::FAILED,
                format!(
                    "{} blobs could not be judged or acted on: see each one's reason",
                    self.counts.failed
                ),
            ));
        }
        if self.to_hydrate.len() >= KEYS_MAX {
            self.note(format!(
                "the report names the first {KEYS_MAX} keys to read back: run the restore again \
                 after hydrating them"
            ));
        }
        self.ended_ms = Some(env.now_ms);
        Step::Done(self.report())
    }

    fn stop_now(&mut self, env: &Env, why: StopWhy) -> Next {
        match why {
            StopWhy::Asked => self.note("stopped".into()),
            StopWhy::Time => self.problems.push(Problem::warning(
                codes::TIME,
                format!(
                    "the approved {} minutes ran out: stopped, to continue",
                    self.job.max_minutes
                ),
            )),
            StopWhy::Budget(what) => self.problems.push(Problem::warning(
                codes::BUDGET,
                format!("{what}: stopped, to continue"),
            )),
        }
        self.stopping = false;
        self.phase = Phase::Stopped;
        self.end(env)
    }

    /// What the state needs next.
    pub fn next(&mut self, env: &Env) -> Next {
        match self.phase {
            Phase::Done | Phase::Stopped | Phase::Failed => {
                if self.ended_ms.is_none() {
                    self.ended_ms = Some(env.now_ms);
                }
                Step::Done(self.report())
            }
            Phase::MailRefs if self.stopping => self.stop_now(env, StopWhy::Asked),
            Phase::MailRefs => {
                let (from, below) = self.job.range();
                self.one(Ask::MailRefs { from, below })
            }
            Phase::Walking => self.walk(env),
        }
    }

    fn walk(&mut self, env: &Env) -> Next {
        loop {
            if let Some(w) = self.work.clone() {
                return self.work_next(env, w);
            }
            if self.stopping {
                return self.stop_now(env, StopWhy::Asked);
            }
            if env.now_ms >= self.job.stop_at_ms(self.started()) {
                return self.stop_now(env, StopWhy::Time);
            }
            if let Some(row) = self.queue.pop_front() {
                self.begin(env, row);
                continue;
            }
            if !self.listed {
                let (from, below) = self.job.range();
                let after = self
                    .cursor
                    .clone()
                    .or_else(|| self.job.resume.as_ref().and_then(|r| r.after.clone()));
                let p = self.progress_now();
                return self.ask(vec![
                    Effect::Common(Common::Checkpoint),
                    Effect::Common(Common::Progress(p)),
                    Effect::Ask(Ask::Page {
                        from,
                        after,
                        below,
                        limit: PAGE_BLOBS,
                        only: self.job.only_here(),
                    }),
                ]);
            }
            self.phase = Phase::Done;
            return self.end(env);
        }
    }

    fn rule(&mut self, t: &Target) -> &mut RuleTotals {
        while self.rules.len() <= t.rule {
            let rule = self.rules.len();
            self.rules.push(RuleTotals {
                rule,
                ..RuleTotals::default()
            });
        }
        &mut self.rules[t.rule]
    }

    fn mark(&self, row: &Indexed, state: MarkState, now_ms: i64) -> Mark {
        let mut m = row.mark.clone().unwrap_or(Mark {
            sha256: row.blob.sha256.clone(),
            state,
            reason: None,
            location: None,
            evidence: None,
            digest: None,
            run: String::new(),
            at_ms: now_ms,
        });
        m.state = state;
        m.run = self.job.run.clone();
        m.at_ms = now_ms;
        m
    }

    /// Takes one blob: passes it over, decides it without B2, or puts it in hand.
    fn begin(&mut self, env: &Env, row: Indexed) {
        let now = env.now_ms;
        self.counts.blobs += 1;
        self.counts.bytes = self.counts.bytes.saturating_add(row.blob.size);
        let mode = self.job.mode;
        if mode == Mode::Restore {
            return self.restore_row(env, row);
        }
        if mode == Mode::Shorten {
            return self.shorten_row(row);
        }
        if row.blob.purged() {
            self.counts.gone += 1;
            return self.decided(&row.blob.sha256);
        }
        match mode {
            Mode::Purge => match row.blob.dehydrated() {
                None => {
                    self.counts.not_tombstoned += 1;
                    return self.decided(&row.blob.sha256);
                }
                Some(t) if t.purgeable(now).is_err() => {
                    self.counts.not_yet += 1;
                    return self.decided(&row.blob.sha256);
                }
                Some(_) => {}
            },
            Mode::Verify | Mode::Tombstone if row.blob.dehydrated().is_some() => {
                self.counts.already_tombstoned += 1;
                return self.decided(&row.blob.sha256);
            }
            _ => {}
        }
        // The rules that need no request; the lighter copy is looked for after them.
        let wants = self.job.policy.require_rendition;
        let free = Policy {
            require_rendition: false,
            ..self.job.policy.clone()
        };
        let mut pre = judge(&row.blob, &self.job.sources, &self.mail, None, &free, now);
        if wants && row.renditions.is_empty() && matches!(pre.reason(), None | Some(Reason::NoCopy))
        {
            pre = Verdict::Kept {
                reason: Reason::NoRendition,
                detail: NO_RENDITION.into(),
            };
        }
        let t = target(&row.blob, &self.job.sources);
        if let Verdict::Kept { reason, detail } = &pre
            && (*reason != Reason::NoCopy || t.is_none())
        {
            let (reason, detail) = (*reason, detail.clone());
            let mut writes = VecDeque::new();
            if !self.job.dry_run {
                if mode == Mode::Verify {
                    let mut m = self.mark(&row, MarkState::Kept, now);
                    m.reason = Some(reason);
                    writes.push_back(Ask::Mark { mark: m });
                }
                if mode == Mode::Purge && matches!(reason, Reason::Mail | Reason::NoRendition) {
                    // Mail references it now, or nothing stands in for it: its bytes stay.
                    writes.extend(self.shown_again(&row, reason, now));
                }
            }
            return self.put_in_hand(Work {
                row,
                target: None,
                stage: Stage::Write,
                found: None,
                evidence: None,
                writes,
                tally: Some(Tally::Kept { reason, detail }),
                paced: false,
            });
        }
        let Some(t) = t else {
            return self.decided(&row.blob.sha256);
        };
        let size = row.blob.size;
        let r = self.rule(&t);
        r.blobs += 1;
        r.bytes = r.bytes.saturating_add(size);
        if matches!(mode, Mode::Lock | Mode::Tombstone) {
            let verified = row.mark.as_ref().is_some_and(|m| {
                matches!(
                    m.state,
                    MarkState::Verified | MarkState::Locked | MarkState::Tombstoned
                ) && m.evidence.is_some()
                    && m.digest.is_some()
            });
            if !verified {
                return self.put_in_hand(Work {
                    row,
                    target: Some(t),
                    stage: Stage::Write,
                    found: None,
                    evidence: None,
                    writes: VecDeque::new(),
                    tally: Some(Tally::Kept {
                        reason: Reason::Unverified,
                        detail: "not verified: run a verify first".into(),
                    }),
                    paced: false,
                });
            }
        }
        self.work = Some(Work {
            row,
            target: Some(t),
            stage: if wants { Stage::Rendition } else { Stage::Head },
            found: None,
            evidence: None,
            writes: VecDeque::new(),
            tally: None,
            paced: false,
        });
    }

    /// A purge's blob whose bytes stay after all, for `reason`: its open tombstone restored, so
    /// it is shown again, and counted.
    fn shown_again(&mut self, row: &Indexed, reason: Reason, now_ms: i64) -> Vec<Ask> {
        let Some(mut t) = row.blob.dehydrated().cloned() else {
            return Vec::new();
        };
        if t.restore(now_ms).is_err() {
            return Vec::new();
        }
        self.counts.restored += 1;
        let mut m = self.mark(row, MarkState::Restored, now_ms);
        m.reason = Some(reason);
        vec![Ask::Tombstone { tombstone: t }, Ask::Mark { mark: m }]
    }

    fn put_in_hand(&mut self, w: Work) {
        self.work = Some(w);
    }

    /// A restore's blob.
    fn restore_row(&mut self, env: &Env, row: Indexed) {
        let now = env.now_ms;
        let mine: Vec<&Tombstone> = row
            .blob
            .tombstones
            .iter()
            .filter(|t| t.reason == DEHYDRATED)
            .collect();
        let open = mine.iter().find(|t| t.state == State::Open).cloned();
        let purged = mine.iter().find(|t| t.state == State::Purged).cloned();
        let mut writes = VecDeque::new();
        let tally;
        if let Some(t) = open {
            let mut t = t.clone();
            if t.restore(now).is_ok() {
                writes.push_back(Ask::Tombstone { tombstone: t });
                writes.push_back(Ask::Mark {
                    mark: self.mark(&row, MarkState::Restored, now),
                });
            }
            tally = Tally::Restored;
        } else if let Some(t) = purged {
            if row.stored == Some(true) {
                // A hydrate put the bytes back: the dehydrate is undone.
                let mut t = t.clone();
                t.state = State::Restored;
                t.closed_ms = Some(now);
                writes.push_back(Ask::Tombstone { tombstone: t });
                writes.push_back(Ask::Mark {
                    mark: self.mark(&row, MarkState::Restored, now),
                });
                tally = Tally::Restored;
            } else {
                let location = row
                    .mark
                    .as_ref()
                    .and_then(|m| m.location.clone())
                    .or_else(|| target(&row.blob, &self.job.sources).map(|t| t.location));
                match location {
                    Some(l) => {
                        self.counts.to_hydrate += 1;
                        self.counts.to_hydrate_bytes =
                            self.counts.to_hydrate_bytes.saturating_add(row.blob.size);
                        if self.to_hydrate.len() < KEYS_MAX && !self.to_hydrate.contains(&l) {
                            self.to_hydrate.push(l);
                        }
                    }
                    None => self.keep_failure(
                        &row.blob.sha256,
                        "purged, and no B2 location is recorded or mapped".into(),
                    ),
                }
                return self.decided(&row.blob.sha256);
            }
        } else {
            self.counts.not_dehydrated += 1;
            return self.decided(&row.blob.sha256);
        }
        if self.job.dry_run {
            writes.clear();
        }
        self.put_in_hand(Work {
            row,
            target: None,
            stage: Stage::Write,
            found: None,
            evidence: None,
            writes,
            tally: Some(tally),
            paced: false,
        });
    }

    /// A shorten's blob (0.1.2): its open dehydrate tombstone purgeable from the policy's grace
    /// after it was written, when that is sooner than it was; never later. No B2 request.
    fn shorten_row(&mut self, row: Indexed) {
        let open = row
            .blob
            .tombstones
            .iter()
            .find(|t| t.reason == DEHYDRATED && t.state == State::Open)
            .cloned();
        let Some(mut t) = open else {
            self.counts.not_tombstoned += 1;
            return self.decided(&row.blob.sha256);
        };
        let grace = i64::try_from(self.job.policy.grace_ms()).unwrap_or(i64::MAX);
        let after = t.at_ms.saturating_add(grace);
        if after >= t.purge_after_ms {
            self.counts.already_short += 1;
            return self.decided(&row.blob.sha256);
        }
        t.purge_after_ms = after;
        let mut writes = VecDeque::new();
        if !self.job.dry_run {
            writes.push_back(Ask::Tombstone { tombstone: t });
        }
        self.put_in_hand(Work {
            row,
            target: None,
            stage: Stage::Write,
            found: None,
            evidence: None,
            writes,
            tally: Some(Tally::Shortened),
            paced: false,
        });
    }

    fn decided(&mut self, sha256: &str) {
        self.after = Some(sha256.to_owned());
    }

    fn keep_failure(&mut self, sha256: &str, reason: String) {
        self.counts.failed += 1;
        if self.failures.len() < LIST_MAX {
            self.failures.push(Failure {
                sha256: sha256.to_owned(),
                reason,
            });
        }
        self.decided(sha256);
    }

    fn count_kept(&mut self, row: &Indexed, reason: Reason, detail: String) {
        self.counts.kept += 1;
        self.counts.kept_bytes = self.counts.kept_bytes.saturating_add(row.blob.size);
        *self.kept.entry(reason).or_default() += 1;
        if self.kept_list.len() < LIST_MAX {
            self.kept_list.push(KeptLine {
                sha256: row.blob.sha256.clone(),
                reason,
                detail,
            });
        }
    }

    fn count_dehydratable(&mut self, w: &Work) {
        let size = w.row.blob.size;
        self.counts.dehydratable += 1;
        self.counts.dehydratable_bytes = self.counts.dehydratable_bytes.saturating_add(size);
        if let Some(t) = &w.target {
            let r = self.rule(t);
            r.dehydratable += 1;
            r.dehydratable_bytes = r.dehydratable_bytes.saturating_add(size);
        }
    }

    /// The blob in hand is done: counted as its tally says.
    fn finish(&mut self, env: &Env, w: Work) -> Next {
        let size = w.row.blob.size;
        let c = &mut self.counts;
        let dry = self.job.dry_run;
        match w.tally.clone().unwrap_or(Tally::Counted) {
            Tally::Kept { reason, detail } => self.count_kept(&w.row, reason, detail),
            Tally::Dehydratable => self.count_dehydratable(&w),
            Tally::Verified { dehydratable } => {
                c.verified += 1;
                c.verified_bytes = c.verified_bytes.saturating_add(size);
                if dehydratable {
                    self.count_dehydratable(&w);
                }
            }
            Tally::Locked => {
                if dry {
                    c.would_lock += 1;
                } else {
                    c.locked += 1;
                }
                self.count_dehydratable(&w);
            }
            Tally::AlreadyLocked => {
                c.already_locked += 1;
                self.count_dehydratable(&w);
            }
            Tally::Tombstoned => {
                if dry {
                    c.would_tombstone += 1;
                } else {
                    c.tombstoned += 1;
                    c.tombstoned_bytes = c.tombstoned_bytes.saturating_add(size);
                }
                self.count_dehydratable(&w);
            }
            Tally::Purged => {
                if dry {
                    c.would_purge += 1;
                } else {
                    c.purged += 1;
                    c.purged_bytes = c.purged_bytes.saturating_add(size);
                }
                self.count_dehydratable(&w);
            }
            Tally::Stale { detail } => {
                c.stale += 1;
                if self.kept_list.len() < LIST_MAX {
                    self.kept_list.push(KeptLine {
                        sha256: w.row.blob.sha256.clone(),
                        reason: Reason::HashDiffers,
                        detail,
                    });
                }
            }
            Tally::Restored => {
                if dry {
                    c.would_restore += 1;
                } else {
                    c.restored += 1;
                }
            }
            Tally::Shortened => {
                if dry {
                    c.would_shorten += 1;
                } else {
                    c.shortened += 1;
                    c.shortened_bytes = c.shortened_bytes.saturating_add(size);
                }
            }
            Tally::Counted => {}
        }
        // A blob passed over without a request to B2 says nothing of whether the next can be done.
        if w.found.is_some() || !matches!(w.tally, Some(Tally::Kept { .. })) {
            self.fails = 0;
        }
        self.decided(&w.row.blob.sha256);
        self.work = None;
        self.walk(env)
    }

    /// The blob in hand failed for `reason`: counted, and the walk goes on, unless
    /// [`FAILS_MAX`] blobs in a row have failed (those kept without asking B2 left aside).
    fn fail_blob(&mut self, env: &Env, reason: String) -> Next {
        if let Some(w) = self.work.take() {
            self.keep_failure(&w.row.blob.sha256, reason.clone());
        }
        self.fails += 1;
        if self.fails >= FAILS_MAX {
            return self.fail_with(
                env,
                codes::FAILED,
                format!("{} blobs in a row failed: {reason}", self.fails),
            );
        }
        self.walk(env)
    }

    fn work_next(&mut self, env: &Env, mut w: Work) -> Next {
        let Some(t) = w.target.clone() else {
            // Only writes are left.
            return self.write_next(env, w);
        };
        let ask = match w.stage {
            Stage::Rendition => {
                // The space's own bucket: no pace of B2's.
                return self.one(Ask::Rendition {
                    sha256: w.row.blob.sha256.clone(),
                    records: w.row.renditions.clone(),
                });
            }
            Stage::Head => Ask::Head {
                location: t.location,
            },
            Stage::Record => Ask::ExportRecord {
                location: t.location,
            },
            Stage::Read => Ask::Read {
                location: t.location,
                size: t.size,
            },
            Stage::Lock => Ask::Lock {
                location: t.location,
                until_ms: self.job.policy.lock_until(env.now_ms).max(
                    w.found
                        .as_ref()
                        .and_then(|f| f.retain_until_ms)
                        .unwrap_or_default(),
                ),
            },
            Stage::Write => return self.write_next(env, w),
        };
        if !w.paced {
            if let Some(at) = self.pace.holds(env.now_ms) {
                let ms = u64::try_from(at - env.now_ms).unwrap_or(0);
                return self.ask(vec![Effect::Common(Common::Sleep { ms })]);
            }
            self.pace.went(env.now_ms);
            w.paced = true;
            self.work = Some(w);
        }
        self.one(ask)
    }

    fn write_next(&mut self, env: &Env, w: Work) -> Next {
        match w.writes.front().cloned() {
            Some(ask) => self.one(ask),
            None => self.finish(env, w),
        }
    }

    /// Evidence from a verified mark, with what a fresh HEAD found: its size, its lock, and
    /// a claimed SHA-256 that contradicts the one read.
    fn fresh_against_mark(&self, w: &Work, f: &Found, now_ms: i64) -> Option<Evidence> {
        let m = w.row.mark.as_ref()?.evidence.as_ref()?;
        let sha256 = match (&f.sha256, &m.sha256) {
            (Some(claim), Some(read)) if claim != read => Some(claim.clone()),
            _ => m.sha256.clone(),
        };
        Some(Evidence {
            level: m.level,
            size: f.size,
            sha256,
            retain_until_ms: f.retain_until_ms,
            mode: f.mode.clone(),
            at_ms: now_ms,
            by_run: m.by_run.clone(),
        })
    }

    fn judged(&self, w: &Work, e: &Evidence, policy: &Policy, now_ms: i64) -> Verdict {
        judge(
            &w.row.blob,
            &self.job.sources,
            &self.mail,
            Some(e),
            policy,
            now_ms,
        )
    }

    fn then_write(&mut self, env: &Env, mut w: Work, writes: Vec<Ask>, tally: Tally) -> Next {
        w.stage = Stage::Write;
        w.writes = if self.job.dry_run {
            VecDeque::new()
        } else {
            writes.into()
        };
        w.tally = Some(tally);
        self.work = Some(w);
        self.walk(env)
    }

    fn kept_now(&mut self, env: &Env, w: Work, reason: Reason, detail: String) -> Next {
        let mut writes = Vec::new();
        if self.job.mode == Mode::Verify {
            let mut m = self.mark(&w.row, MarkState::Kept, env.now_ms);
            m.reason = Some(reason);
            m.location = w.target.as_ref().map(|t| t.location.clone());
            writes.push(Ask::Mark { mark: m });
        }
        self.then_write(env, w, writes, Tally::Kept { reason, detail })
    }

    /// Whether a lighter copy stands in for the blob in hand: on to its copy in B2, or kept.
    fn looked(
        &mut self,
        env: &Env,
        mut w: Work,
        rendition: Option<Rendition>,
        why: Option<String>,
    ) -> Next {
        if let Some(r) = rendition {
            if !valid_sha256(&r.sha256) || r.sha256 == w.row.blob.sha256 {
                return self.fail_blob(env, "the host answered no lighter copy's SHA-256".into());
            }
            w.row.blob.rendition = Some(r);
            w.stage = Stage::Head;
            self.work = Some(w);
            return self.walk(env);
        }
        let detail = why.map_or_else(
            || NO_RENDITION.to_owned(),
            |y| format!("{NO_RENDITION}: {y}"),
        );
        if self.job.mode == Mode::Purge && !self.job.dry_run {
            let writes = self.shown_again(&w.row, Reason::NoRendition, env.now_ms);
            let reason = Reason::NoRendition;
            return self.then_write(env, w, writes, Tally::Kept { reason, detail });
        }
        self.kept_now(env, w, Reason::NoRendition, detail)
    }

    fn headed(&mut self, env: &Env, mut w: Work, found: Option<Found>) -> Next {
        let now = env.now_ms;
        self.counts.heads += 1;
        let Some(t) = w.target.clone() else {
            return self.fail_blob(env, "a HEAD with no location".into());
        };
        let Some(f) = found else {
            self.rule(&t).missing += 1;
            let detail = format!(
                "B2 holds nothing at {}/{}",
                t.location.bucket, t.location.key
            );
            return self.kept_now(env, w, Reason::NoCopy, detail);
        };
        self.rule(&t).found += 1;
        if f.size != t.size {
            let detail = format!(
                "B2 holds {} bytes at {}/{}, not {}",
                f.size, t.location.bucket, t.location.key, t.size
            );
            return self.kept_now(env, w, Reason::SizeDiffers, detail);
        }
        w.found = Some(f.clone());
        match self.job.mode {
            Mode::Inventory => {
                if f.sha256.is_none() {
                    w.stage = Stage::Record;
                    self.work = Some(w);
                    return self.walk(env);
                }
                let e = self.sized(&f, f.sha256.clone(), now);
                self.inventoried(env, w, e)
            }
            Mode::Verify | Mode::Purge => {
                if let Some(why) = self.over_budget(t.size) {
                    // Not decided: a run that continues this one takes it.
                    self.work = None;
                    return self.stop_now(env, StopWhy::Budget(why));
                }
                w.stage = Stage::Read;
                self.work = Some(w);
                self.walk(env)
            }
            Mode::Lock | Mode::Tombstone => self.against_mark(env, w, &f),
            Mode::Restore => self.fail_blob(env, "a restore asks B2 nothing".into()),
            Mode::Shorten => self.fail_blob(env, "a shorten asks B2 nothing".into()),
        }
    }

    fn sized(&self, f: &Found, claim: Option<String>, now_ms: i64) -> Evidence {
        Evidence {
            level: Level::Sized,
            size: f.size,
            sha256: claim,
            retain_until_ms: f.retain_until_ms,
            mode: f.mode.clone(),
            at_ms: now_ms,
            by_run: None,
        }
    }

    fn inventoried(&mut self, env: &Env, w: Work, e: Evidence) -> Next {
        let now = env.now_ms;
        match self.judged(&w, &e, &self.job.policy.clone(), now) {
            Verdict::Dehydratable { .. } => {
                self.candidate(&w);
                self.then_write(env, w, Vec::new(), Tally::Dehydratable)
            }
            Verdict::Kept { reason, detail } => {
                // What would pass once read back and locked.
                let lax = Policy {
                    require: Level::Sized,
                    ..self.job.policy.clone()
                };
                let maybe = self.judged(&w, &e, &lax, now);
                if matches!(maybe, Verdict::Dehydratable { .. })
                    || maybe.reason() == Some(Reason::Unlocked)
                {
                    self.candidate(&w);
                }
                self.then_write(env, w, Vec::new(), Tally::Kept { reason, detail })
            }
        }
    }

    fn candidate(&mut self, w: &Work) {
        let size = w.row.blob.size;
        self.counts.candidates += 1;
        self.counts.candidate_bytes = self.counts.candidate_bytes.saturating_add(size);
        if let Some(t) = &w.target {
            let r = self.rule(t);
            r.candidates += 1;
            r.candidate_bytes = r.candidate_bytes.saturating_add(size);
        }
    }

    fn over_budget(&self, size: u64) -> Option<String> {
        let c = &self.counts;
        if let Some(max) = self.job.max_reads
            && c.reads >= max
        {
            return Some(format!("the approved {max} reads are spent"));
        }
        if let Some(max) = self.job.max_bytes
            && c.bytes_read.saturating_add(size) > max
        {
            return Some(format!(
                "reading {size} more bytes would pass the approved {max}"
            ));
        }
        None
    }

    /// A lock's or a tombstone's blob, against its verified mark.
    fn against_mark(&mut self, env: &Env, mut w: Work, f: &Found) -> Next {
        let now = env.now_ms;
        let Some(e) = self.fresh_against_mark(&w, f, now) else {
            return self.kept_now(
                env,
                w,
                Reason::Unverified,
                "not verified: run a verify first".into(),
            );
        };
        let policy = self.job.policy.clone();
        let verdict = self.judged(&w, &e, &policy, now);
        let same = match (
            &verdict,
            w.row.mark.as_ref().and_then(|m| m.digest.as_ref()),
        ) {
            (Verdict::Dehydratable { digest, .. }, Some(d)) => digest == d,
            (Verdict::Kept { .. }, Some(d)) => w
                .target
                .as_ref()
                .is_some_and(|t| evidence_digest(&w.row.blob.sha256, &t.location, &e) == *d),
            _ => false,
        };
        let reason = verdict.reason();
        let lockable = reason.is_none() || reason == Some(Reason::Unlocked);
        if !lockable {
            let (r, d) = match verdict {
                Verdict::Kept { reason, detail } => (reason, detail),
                Verdict::Dehydratable { .. } => (Reason::Unverified, String::new()),
            };
            return self.kept_now(env, w, r, d);
        }
        if !same {
            return self.kept_now(
                env,
                w,
                Reason::Unverified,
                "the copy is not the one verified (its location or evidence changed): verify \
                 again"
                    .into(),
            );
        }
        w.evidence = Some(e.clone());
        match self.job.mode {
            Mode::Lock => {
                if reason.is_none() {
                    let mut m = self.mark(&w.row, locked_state(&w), now);
                    m.evidence = Some(e);
                    return self.then_write(
                        env,
                        w,
                        vec![Ask::Mark { mark: m }],
                        Tally::AlreadyLocked,
                    );
                }
                if self.job.dry_run {
                    return self.then_write(env, w, Vec::new(), Tally::Locked);
                }
                w.stage = Stage::Lock;
                self.work = Some(w);
                self.walk(env)
            }
            Mode::Tombstone => {
                if reason.is_some() {
                    return self.kept_now(
                        env,
                        w,
                        Reason::Unlocked,
                        format!(
                            "the copy is not locked for {} days from now: run a lock first",
                            policy.min_lock_days
                        ),
                    );
                }
                let digest = w
                    .row
                    .mark
                    .as_ref()
                    .and_then(|m| m.digest.clone())
                    .unwrap_or_default();
                let mut t = match Tombstone::new(
                    env,
                    &w.row.blob.sha256,
                    DEHYDRATED,
                    &self.approval(),
                    policy.grace_ms(),
                ) {
                    Ok(t) => t,
                    Err(p) => return self.fail_blob(env, said(&p)),
                };
                t.evidence = digest;
                let mut m = self.mark(&w.row, MarkState::Tombstoned, now);
                m.evidence = Some(e);
                self.then_write(
                    env,
                    w,
                    vec![Ask::Tombstone { tombstone: t }, Ask::Mark { mark: m }],
                    Tally::Tombstoned,
                )
            }
            _ => self.fail_blob(env, "only a lock or a tombstone goes by a mark".into()),
        }
    }

    fn locked(&mut self, env: &Env, mut w: Work, retain_until_ms: i64, mode: String) -> Next {
        let now = env.now_ms;
        self.pace.succeeded();
        let Some(mut e) = w.evidence.clone() else {
            return self.fail_blob(env, "a lock with no evidence".into());
        };
        e.retain_until_ms = Some(retain_until_ms);
        e.mode = Some(mode);
        let policy = self.job.policy.clone();
        match self.judged(&w, &e, &policy, now) {
            Verdict::Dehydratable { .. } => {
                let mut m = self.mark(&w.row, locked_state(&w), now);
                m.evidence = Some(e.clone());
                w.evidence = Some(e);
                self.then_write(env, w, vec![Ask::Mark { mark: m }], Tally::Locked)
            }
            Verdict::Kept { detail, .. } => {
                self.fail_blob(env, format!("the lock did not take: {detail}"))
            }
        }
    }

    fn read(&mut self, env: &Env, w: Work, size: u64, sha256: String) -> Next {
        let now = env.now_ms;
        self.pace.succeeded();
        self.counts.reads += 1;
        self.counts.bytes_read = self.counts.bytes_read.saturating_add(size);
        if !valid_sha256(&sha256) {
            return self.fail_blob(env, "the host answered no SHA-256 for the read".into());
        }
        let Some(f) = w.found.clone() else {
            return self.fail_blob(env, "a read with no HEAD".into());
        };
        let e = Evidence {
            level: Level::Hashed,
            size,
            sha256: Some(sha256),
            retain_until_ms: f.retain_until_ms,
            mode: f.mode.clone(),
            at_ms: now,
            by_run: Some(self.job.run.clone()),
        };
        let policy = self.job.policy.clone();
        let verdict = self.judged(&w, &e, &policy, now);
        let location = w.target.as_ref().map(|t| t.location.clone());
        match self.job.mode {
            Mode::Verify => {
                let digest = location
                    .as_ref()
                    .map(|l| evidence_digest(&w.row.blob.sha256, l, &e));
                match verdict {
                    Verdict::Dehydratable { .. } => {
                        let mut m = self.mark(&w.row, MarkState::Verified, now);
                        m.reason = None;
                        m.location = location;
                        m.evidence = Some(e);
                        m.digest = digest;
                        self.then_write(
                            env,
                            w,
                            vec![Ask::Mark { mark: m }],
                            Tally::Verified { dehydratable: true },
                        )
                    }
                    Verdict::Kept {
                        reason: Reason::Unlocked,
                        ..
                    } => {
                        let mut m = self.mark(&w.row, MarkState::Verified, now);
                        m.reason = Some(Reason::Unlocked);
                        m.location = location;
                        m.evidence = Some(e);
                        m.digest = digest;
                        self.then_write(
                            env,
                            w,
                            vec![Ask::Mark { mark: m }],
                            Tally::Verified {
                                dehydratable: false,
                            },
                        )
                    }
                    Verdict::Kept { reason, detail } => self.kept_now(env, w, reason, detail),
                }
            }
            Mode::Purge => {
                let Some(t) = w.row.blob.dehydrated().cloned() else {
                    return self.fail_blob(env, "no open dehydrate tombstone".into());
                };
                match verdict {
                    Verdict::Dehydratable { digest, .. } if digest == t.evidence => {
                        let key = match blob_key(&w.row.blob.sha256) {
                            Ok(k) => k,
                            Err(p) => return self.fail_blob(env, said(&p)),
                        };
                        let mut closed = t.clone();
                        if let Err(p) = closed.purged(now) {
                            return self.fail_blob(env, said(&p));
                        }
                        let mut m = self.mark(&w.row, MarkState::Purged, now);
                        m.location = location;
                        m.evidence = Some(e);
                        m.digest = Some(digest);
                        self.then_write(
                            env,
                            w,
                            vec![
                                Ask::Delete { key },
                                Ask::Tombstone { tombstone: closed },
                                Ask::Mark { mark: m },
                            ],
                            Tally::Purged,
                        )
                    }
                    Verdict::Dehydratable { .. } => self.then_write(
                        env,
                        w,
                        Vec::new(),
                        Tally::Stale {
                            detail: "the copy is not as it was when it was tombstoned: kept, \
                                     its tombstone open"
                                .into(),
                        },
                    ),
                    Verdict::Kept { reason, detail } => self.kept_now(env, w, reason, detail),
                }
            }
            _ => self.fail_blob(env, "only a verify or a purge reads".into()),
        }
    }

    fn work_answer(&mut self, env: &Env, w: Work, asked: Vec<Effect>, outcome: Outcome) -> Next {
        match (&w.stage, outcome) {
            (Stage::Rendition, Outcome::Answer(Answer::Rendition { rendition, why })) => {
                self.looked(env, w, rendition, why)
            }
            (Stage::Head, Outcome::Answer(Answer::Head { object })) => {
                self.pace.succeeded();
                self.headed(env, w, object)
            }
            (Stage::Record, Outcome::Answer(Answer::ExportRecord { size, sha256 })) => {
                self.pace.succeeded();
                let Some(f) = w.found.clone() else {
                    return self.fail_blob(env, "a record with no HEAD".into());
                };
                let claim = sha256.filter(|_| size.is_none_or(|s| s == f.size));
                let e = self.sized(&f, claim, env.now_ms);
                self.inventoried(env, w, e)
            }
            (Stage::Read, Outcome::Answer(Answer::Read { size, sha256 })) => {
                self.read(env, w, size, sha256)
            }
            (
                Stage::Lock,
                Outcome::Answer(Answer::Locked {
                    retain_until_ms,
                    mode,
                }),
            ) => self.locked(env, w, retain_until_ms, mode),
            (Stage::Write, Outcome::Reply(Reply::Done)) => {
                let mut w = w;
                w.writes.pop_front();
                self.work = Some(w);
                self.walk(env)
            }
            _ => self.reask(asked),
        }
    }

    fn page(&mut self, env: &Env, blobs: Vec<Indexed>, more: bool) -> Next {
        let mut last = self.cursor.clone();
        for b in blobs {
            if !valid_sha256(&b.blob.sha256)
                || last.as_deref().is_some_and(|l| b.blob.sha256.as_str() <= l)
            {
                return self.fail_with(
                    env,
                    codes::ANSWER,
                    format!(
                        "a page answered {} out of SHA-256 order, or not a SHA-256",
                        b.blob.sha256
                    ),
                );
            }
            last = Some(b.blob.sha256.clone());
            if self.job.takes(&b.blob.sha256) {
                self.queue.push_back(b);
            } else {
                self.note(format!(
                    "a page answered {}, not this run's: passed over",
                    b.blob.sha256
                ));
            }
        }
        if more && last == self.cursor {
            return self.fail_with(
                env,
                codes::ANSWER,
                "a page answered nothing new and more to come: it would never go on".into(),
            );
        }
        self.cursor = last;
        self.listed = !more;
        self.walk(env)
    }

    fn failed(&mut self, env: &Env, asked: &[Effect], problems: Problems) -> Next {
        let ask = asked.iter().find_map(|e| match e {
            Effect::Ask(a) => Some(a.clone()),
            Effect::Common(_) => None,
        });
        let what = ask.as_ref().map_or("effect", Ask::name);
        let throttled = pigeon_buckets_s3::throttled(&problems);
        let label = |m: &Dehydrate| {
            format!(
                "buckets.dehydrate.throttle:{what}:{}:{}:{}:{}",
                m.after.as_deref().unwrap_or_default(),
                m.counts.blobs,
                m.attempt,
                m.throttles
            )
        };
        if let Some(hint) = throttled {
            self.pace.throttled();
            if self.throttles < THROTTLE_TRIES {
                self.throttles += 1;
                let ms = pigeon_buckets_s3::throttle_wait(env, &label(self), self.throttles, hint);
                self.counts.throttled = self.counts.throttled.saturating_add(1);
                self.counts.throttle_ms = self.counts.throttle_ms.saturating_add(ms);
                return self.ask(vec![Effect::Common(Common::Sleep { ms })]);
            }
            self.throttles = 0;
        }
        self.attempt += 1;
        if self.attempt < ATTEMPTS {
            let i = usize::try_from(self.attempt - 1).unwrap_or(0);
            let ms = match throttled {
                Some(hint) => {
                    pigeon_buckets_s3::throttle_wait(env, &label(self), THROTTLE_TRIES, hint)
                }
                None => BACKOFF_MS[i.min(BACKOFF_MS.len() - 1)],
            };
            return self.ask(vec![Effect::Common(Common::Sleep { ms })]);
        }
        self.attempt = 0;
        self.throttles = 0;
        self.read_to = 0;
        let said = said(&problems);
        match (self.phase, &self.work) {
            (Phase::MailRefs, _) => {
                self.problems.extend(problems);
                self.fail_with(
                    env,
                    codes::INDEX,
                    format!("the blobs mail references could not be read: {said}"),
                )
            }
            (Phase::Walking, Some(w)) => {
                let deleted = w.stage == Stage::Write
                    && !w.writes.iter().any(|a| matches!(a, Ask::Delete { .. }))
                    && matches!(w.tally, Some(Tally::Purged));
                let more = if deleted {
                    " (its bytes are deleted, its tombstone not closed: a purge run again closes it)"
                } else {
                    ""
                };
                self.fail_blob(env, format!("{what} failed: {said}{more}"))
            }
            (Phase::Walking, None) => {
                self.problems.extend(problems);
                self.fail_with(
                    env,
                    codes::INDEX,
                    format!("the content index could not be read: {said}"),
                )
            }
            _ => self.next(env),
        }
    }

    fn answered(&mut self, env: &Env, asked: Vec<Effect>, outcome: Outcome) -> Next {
        let slept = asked
            .iter()
            .any(|e| matches!(e, Effect::Common(Common::Sleep { .. })));
        if slept {
            return self.next(env);
        }
        if let Outcome::Reply(Reply::Failed { problems }) = outcome {
            return self.failed(env, &asked, problems);
        }
        if let Outcome::Answer(Answer::Reading { read, problems }) = outcome {
            if read > self.read_to {
                self.read_to = read;
                self.attempt = 0;
                self.throttles = 0;
            }
            return self.failed(env, &asked, problems);
        }
        self.attempt = 0;
        self.throttles = 0;
        self.read_to = 0;
        let first = asked.iter().find_map(|e| match e {
            Effect::Ask(a) => Some(a.clone()),
            Effect::Common(_) => None,
        });
        match self.phase {
            Phase::MailRefs => match outcome {
                Outcome::Answer(Answer::MailRefs { sha256s }) => {
                    if let Some(bad) = sha256s.iter().find(|s| !valid_sha256(s)) {
                        return self.fail_with(
                            env,
                            codes::ANSWER,
                            format!("the mail references hold {bad}, not a SHA-256"),
                        );
                    }
                    let (from, below) = self.job.range();
                    self.mail = sha256s
                        .into_iter()
                        .filter(|s| {
                            s.as_str() >= from.as_str()
                                && below.as_deref().is_none_or(|b| s.as_str() < b)
                        })
                        .collect();
                    self.phase = Phase::Walking;
                    self.next(env)
                }
                _ => self.reask(asked),
            },
            Phase::Walking => {
                if let Some(w) = self.work.clone() {
                    return self.work_answer(env, w, asked, outcome);
                }
                match (first, outcome) {
                    (Some(Ask::Page { .. }), Outcome::Answer(Answer::Page { blobs, more })) => {
                        self.page(env, blobs, more)
                    }
                    _ => self.reask(asked),
                }
            }
            Phase::Done | Phase::Stopped | Phase::Failed => self.next(env),
        }
    }

    fn reask(&mut self, asked: Vec<Effect>) -> Next {
        if asked.is_empty() {
            Step::Wait
        } else {
            self.ask(asked)
        }
    }
}

impl Machine for Dehydrate {
    type Effect = Effect;
    type Outcome = Outcome;
    type Receipt = Report;
    const SNAPSHOT_SCHEMA: u32 = 1;
    const RESUMES: SchemaRange = SchemaRange::only(1);

    fn declaration() -> Declaration {
        crate::declaration()
    }

    fn step(&mut self, env: &Env, outcome: Option<Outcome>) -> Next {
        if self.started_ms.is_none() {
            self.started_ms = Some(env.now_ms);
        }
        let Some(outcome) = outcome else {
            if !self.asked.is_empty() {
                return Step::Do(self.asked.clone());
            }
            return self.next(env);
        };
        let asked = std::mem::take(&mut self.asked);
        if asked.is_empty() {
            return self.next(env);
        }
        self.answered(env, asked, outcome)
    }

    fn save(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    fn load(state: Value) -> Result<Self, Problems> {
        serde_json::from_value(state).map_err(|e| {
            Problems::one(Problem::error(
                codes::STATE,
                format!("a dehydrate's state does not read: {e}"),
            ))
        })
    }
}
