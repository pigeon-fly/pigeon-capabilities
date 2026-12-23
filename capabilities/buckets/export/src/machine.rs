//! The run as a [`Machine`]: check the destination's key and its Object Lock, walk the source
//! a page at a time, HEAD each key at the destination, copy what is absent (one PUT, or a
//! multipart upload), verify every copy, then compare the two buckets by key and size, and
//! end with a [`Report`].
//!
//! ```text
//! CheckingKey → CheckingLock → Walking (list → head → decide → copy → verify)* → Comparing → Done
//! any of them → Failed;  Walking or Comparing → Stopped (the time, the budget, or a stop)
//! ```
//!
//! **Only adds.** A key the destination already holds is never written: of the same size it is
//! `same`, of another size a `conflict` (reported, never replaced): each key is HEADed just
//! before it is written. Writes are asked without `if-none-match: *`, which B2's S3 API answers
//! `501 NotImplemented`; a `412` ([`Answer::Exists`]) from a destination that does send one is
//! still taken as a race, and the key is HEADed again. Nothing is ever deleted; the only removal the run asks for is
//! [`Ask::Abort`] of its own unfinished multipart upload.
//!
//! **Copies.** An object of at most [`SINGLE_MAX`] bytes is one [`Ask::Put`]: the host reads
//! it from R2, hashes it, signs the body with its SHA-256 and stores that SHA-256 as the
//! metadata `sha256` ([`META_SHA256`]). A larger one is a multipart upload: [`Ask::CreateMultipart`],
//! parts of [`part_size`] bytes ([`Ask::PutPart`], each a ranged read of R2), then
//! [`Ask::Complete`]. The run keeps the upload's id, the parts done with their ETags, and the
//! SHA-256's state after each part ([`ChainDigest`]), so a lost isolate goes on mid-object;
//! the last part's answer is the object's SHA-256, kept in the report's [`Line`]s. After every
//! put or completion the key is HEADed: the size, and for a single put the `sha256`
//! metadata, must be what was sent. A copy that fails ([`ATTEMPTS`] tries, [`BACKOFF_MS`]
//! apart) or does not verify is counted `failed` with its reason; its multipart upload, if not
//! completed, is aborted. A HEAD batch of the walk that keeps failing counts each of its keys
//! `failed` and the walk goes on, up to [`HEAD_FAILS_MAX`] such batches in a row, which fail
//! the run. A throttle (`buckets.s3.slow_down`: B2's `503 SlowDown`, a `429`) is not a failed
//! try: it is waited out ([`pigeon_buckets_s3::throttle_wait`], up to [`THROTTLE_TRIES`] in a
//! row before it counts as one), counted in [`Counts::throttled`].
//!
//! **Budgets and time.** Before each copy the run checks the approved writes and bytes; before
//! each decision, the approved time ([`JobSpec::stop_at_ms`]). Past any of them it stops,
//! `stopped`, with the last key it decided ([`Report::after`]): a run that continues it
//! ([`JobSpec::resume`]) lists the source after that key. A multipart upload in hand goes on
//! to the approved time's end, and is aborted past it or on a stop.
//!
//! **Comparing.** The source under its prefix and the destination under its prefix are listed
//! a page at a time and merged ([`Merge`]) by the key both share (each key less its bucket's
//! prefix, [`JobSpec::relative`]); a sharded run compares its shard's keys only. Keys the
//! destination holds that the source does not are `extra`, as expected of a bucket that is
//! only added to.
//!
//! Effects are derived from the state ([`Export::next`]), so a retry, a resume or a pause's
//! end asks again exactly what the state still needs. The key's secret is never in the state:
//! the host holds it.

use std::collections::VecDeque;

use pigeon_buckets::{Comparison, KEYS_MAX, Listed, Merge, Side};
use pigeon_buckets_backblaze::{Lock, check_write_authorization, parse_lock};
use pigeon_buckets_s3::{MAX_KEY, MAX_PUT};
use pigeon_kit::machine::{Common, Machine, Progress, Reply, SchemaRange, Step};
use pigeon_kit::{Code, Declaration, Env, Problem, Problems};
use pigeon_transfer::{ChainDigest, MAX_PARTS, PART_BYTES, part_bytes, valid_sha256};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codes;
use crate::job::{DestSpec, JobSpec, Resume, Shard, SourceSpec};

/// Tries of one effect before it counts as failed.
pub const ATTEMPTS: u32 = 3;
/// The pause before each retry, by retry.
pub const BACKOFF_MS: [u64; 2] = [1_000, 10_000];
/// Throttled tries of one effect in a row (`buckets.s3.slow_down`) waited out before they
/// count as one of its [`ATTEMPTS`] (0.1.3): each waits [`pigeon_buckets_s3::throttle_wait`]
/// (2 s doubling to 120 s, jittered, or the answer's `Retry-After` to 300 s).
pub const THROTTLE_TRIES: u32 = 12;
/// The largest object copied by one PUT: 16 MiB. Larger ones go in parts.
pub const SINGLE_MAX: u64 = 16 * 1024 * 1024;
/// Keys a listing page asks for.
pub const PAGE_KEYS: u32 = 1000;
/// Destination keys one [`Ask::Head`] asks for at most.
pub const HEAD_KEYS: usize = 50;
/// [`Ask::Head`] batches of the walk that may fail in a row ([`ATTEMPTS`] tries each) before
/// the run fails: up to it, each key of a failed batch is counted `failed`, with the reason,
/// and the walk goes on.
pub const HEAD_FAILS_MAX: u32 = 5;
/// Notes the report keeps; past it, the oldest are dropped.
pub const NOTES_MAX: usize = 100;
/// The user metadata a single PUT stores its SHA-256 under (`x-amz-meta-sha256`).
pub const META_SHA256: &str = "sha256";

/// The part size of a multipart copy of `size` bytes: [`PART_BYTES`] (16 MiB), or more, a whole
/// number of MiB, when that would take over [`MAX_PARTS`] parts. None past what one upload
/// holds (parts of at most [`MAX_PUT`]).
pub fn part_size(size: u64) -> Option<u64> {
    const MIB: u64 = 1024 * 1024;
    let need = size.div_ceil(MAX_PARTS).div_ceil(MIB).saturating_mul(MIB);
    let part = need.max(PART_BYTES);
    (part <= MAX_PUT).then_some(part)
}

/// A source listing's entry, or a destination's. A host may answer whole listing entries:
/// other fields are ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub key: String,
    pub size: u64,
    /// R2's ETag: the copy reads the object only while it still has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
}

/// What a HEAD of the destination found at a key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub key: String,
    /// `content-length`.
    pub size: u64,
    /// The `x-amz-meta-sha256` metadata, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// A part uploaded: its number and its ETag as B2 answered it, quotes and all.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartDone {
    pub number: u32,
    pub etag: String,
}

/// What the run asks its host. On the wire: `{"effect": "<kind>", …}`. The host adds the
/// job's buckets (the source's binding, the destination's endpoint and bucket) and the
/// destination's key; see the README's host contract.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum Ask {
    /// Authorize the destination's key with B2 (`b2_authorize_account`). Answered
    /// [`Answer::Authorized`].
    CheckKey,
    /// Read the destination bucket's Object Lock (`b2_list_buckets` for it). Answered
    /// [`Answer::Buckets`].
    Lock,
    /// List a page of the source (R2) under `prefix`: after `start_after` (the first page of
    /// a resumed run), or from `cursor`. Answered [`Answer::Listed`].
    ListSource {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        prefix: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_after: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
        limit: u32,
    },
    /// List a page of the destination (B2, S3 ListObjectsV2) under `prefix`, after the
    /// continuation `token`. Answered [`Answer::Listed`].
    ListDest {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        prefix: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        limit: u32,
    },
    /// HEAD each destination key. Answered [`Answer::Heads`], naming the keys found.
    Head { keys: Vec<String> },
    /// Copy `source_key` (`size` bytes, while it has `etag`) to `dest_key` in one PUT, its
    /// body signed with its SHA-256 and that SHA-256 stored as the metadata `sha256`.
    /// Answered [`Answer::Put`], [`Answer::Exists`] or [`Answer::SourceChanged`].
    Put {
        source_key: String,
        dest_key: String,
        size: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        etag: Option<String>,
        if_none_match: bool,
    },
    /// Start a multipart upload at `dest_key`, with no metadata. Answered
    /// [`Answer::Created`] or [`Answer::Exists`].
    CreateMultipart {
        dest_key: String,
        if_none_match: bool,
    },
    /// Upload part `part` of `upload_id`: the `length` bytes of `source_key` from `offset`,
    /// read while it has `etag`. `sha_state` is the object's SHA-256 before them: the host
    /// takes the bytes into it and answers [`Answer::PartPut`] with the state after them, or,
    /// for the `last` part, the object's SHA-256.
    PutPart {
        source_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        etag: Option<String>,
        dest_key: String,
        upload_id: String,
        part: u32,
        offset: u64,
        length: u64,
        last: bool,
        sha_state: ChainDigest,
    },
    /// Complete `upload_id` with `parts`. Answered `done`.
    Complete {
        dest_key: String,
        upload_id: String,
        parts: Vec<PartDone>,
    },
    /// Abort `upload_id`: B2 drops its parts. Answered `done`.
    Abort { dest_key: String, upload_id: String },
}

impl Ask {
    /// Its kind, as the declaration's `machine.effects` lists it.
    pub fn name(&self) -> &'static str {
        match self {
            Ask::CheckKey => "check_key",
            Ask::Lock => "lock",
            Ask::ListSource { .. } => "list_source",
            Ask::ListDest { .. } => "list_dest",
            Ask::Head { .. } => "head",
            Ask::Put { .. } => "put",
            Ask::CreateMultipart { .. } => "create_multipart",
            Ask::PutPart { .. } => "put_part",
            Ask::Complete { .. } => "complete",
            Ask::Abort { .. } => "abort",
        }
    }

    /// Whether it writes to the destination (a dry run asks none of these).
    pub fn writes(&self) -> bool {
        matches!(
            self,
            Ask::Put { .. }
                | Ask::CreateMultipart { .. }
                | Ask::PutPart { .. }
                | Ask::Complete { .. }
                | Ask::Abort { .. }
        )
    }
}

/// Every effect: the kit's common ones (`checkpoint`, `sleep`, `progress`) and the run's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Effect {
    Common(Common),
    Ask(Ask),
}

/// What the host answers to an [`Ask`]. On the wire: `{"answer": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Answer {
    /// `b2_authorize_account`'s JSON answer, without its `authorizationToken`.
    Authorized { value: Value },
    /// `b2_list_buckets`'s JSON answer for the destination bucket.
    Buckets { value: Value },
    /// A page of a listing; `next` is its continuation (R2's cursor, or S3's continuation
    /// token), none on the last page.
    Listed {
        #[serde(default)]
        objects: Vec<Entry>,
        #[serde(default)]
        next: Option<String>,
    },
    /// The keys a [`Ask::Head`] found; a key not named is absent (`404`).
    Heads {
        #[serde(default)]
        objects: Vec<Found>,
    },
    /// The single PUT is done: the SHA-256 sent.
    Put { sha256: String },
    /// `412`: the key exists (the write's `if-none-match: *`).
    Exists,
    /// The source no longer has the object as listed (gone, another size or ETag).
    SourceChanged {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
    },
    /// The multipart upload started.
    Created { upload_id: String },
    /// The part uploaded: its ETag, and the SHA-256's state after it (`sha_state`), or for
    /// the last part the object's SHA-256 (`sha256`).
    PartPut {
        etag: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha_state: Option<ChainDigest>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
    },
}

/// Every outcome: a common reply (`done`, `failed`) or an [`Answer`].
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
    CheckingKey,
    CheckingLock,
    /// The source listed, each key HEADed at the destination, copied when absent.
    Walking,
    /// Both buckets listed and compared.
    Comparing,
    Done,
    Stopped,
    Failed,
}

impl Phase {
    /// Whether the run has ended.
    pub fn ended(self) -> bool {
        matches!(self, Phase::Done | Phase::Stopped | Phase::Failed)
    }
}

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ending {
    /// Walked and compared (or, dry, walked).
    Done,
    /// Stopped, checkpointed: by a stop, the time or the budget. [`Report::resume`] continues it.
    Stopped,
    /// Something went wrong: the report's problems say what.
    Failed,
}

/// Why a run stops.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopWhy {
    /// A person stopped it.
    Asked,
    /// The approved time ran out.
    Time,
    /// The approved writes or bytes ran out: what would pass them.
    Budget(String),
}

/// The run's counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    /// Source objects this run took (its shard's, after the key it resumed from).
    pub listed: u64,
    pub listed_bytes: u64,
    /// Copied and verified.
    pub copied: u64,
    pub bytes_copied: u64,
    /// Already at the destination, of the same size: not written.
    pub same: u64,
    pub same_bytes: u64,
    /// At the destination, of another size: reported, not written.
    pub conflict: u64,
    /// Not copied: each with its reason in [`Report::failures`].
    pub failed: u64,
    /// A dry run's: what a run would copy.
    pub would_copy: u64,
    pub would_copy_bytes: u64,
    /// Copies begun, and their bytes: what the budget counts.
    pub writes: u64,
    pub bytes_written: u64,
    /// Parts uploaded.
    pub parts: u64,
    /// Writes the destination refused as existing (`412`), each HEADed again.
    pub raced: u64,
    /// Tries B2 answered with a throttle (`503 SlowDown`, `429`), each waited out and asked
    /// again without counting as a failed try; and the milliseconds of those waits. Left out
    /// while 0, and 0 in a record from before.
    #[serde(default, skip_serializing_if = "is_zero64")]
    pub throttled: u64,
    #[serde(default, skip_serializing_if = "is_zero64")]
    pub throttle_ms: u64,
}

fn is_zero64(n: &u64) -> bool {
    *n == 0
}

/// A key the destination holds at another size.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub key: String,
    pub dest_key: String,
    pub size: u64,
    pub dest_size: u64,
}

/// A key not copied, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub key: String,
    pub dest_key: String,
    pub size: u64,
    pub reason: String,
}

/// A multipart copy: its SHA-256, which is in no metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub key: String,
    pub dest_key: String,
    pub size: u64,
    pub parts: u32,
    pub sha256: String,
}

/// What a run ends with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub space: String,
    pub run: String,
    pub source: SourceSpec,
    pub dest: DestSpec,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard: Option<Shard>,
    pub ending: Ending,
    pub counts: Counts,
    /// The first [`KEYS_MAX`] conflicts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<Conflict>,
    /// The first [`KEYS_MAX`] keys not copied.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<Failure>,
    /// The first [`KEYS_MAX`] multipart copies, with their SHA-256.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub multipart: Vec<Line>,
    /// The last source key decided: a run that continues this one lists after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// The destination's Object Lock, as read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<Lock>,
    /// The two buckets compared, once walked (not in a dry run).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<Comparison>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub problems: Problems,
    pub started_ms: i64,
    pub ended_ms: i64,
}

impl Report {
    /// Whether every source key is at the destination, of its size: the run walked and
    /// compared (not dry), nothing failed, no conflict, and the comparison has nothing missing,
    /// of another size or unplaced (extra keys are the destination's own).
    pub fn complete(&self) -> bool {
        self.ending == Ending::Done
            && !self.dry_run
            && self.counts.failed == 0
            && self.counts.conflict == 0
            && self
                .comparison
                .as_ref()
                .is_some_and(|c| c.missing == 0 && c.size_differs == 0 && c.unplaced == 0)
    }

    /// Where a run that continues this stopped one starts: this run, after its last key.
    pub fn resume(&self) -> Option<Resume> {
        (self.ending == Ending::Stopped).then(|| Resume {
            run: self.run.clone(),
            after: self.after.clone(),
        })
    }
}

/// A listed key waiting for its HEAD.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub object: Entry,
    pub dest_key: String,
}

/// A HEADed key waiting for its decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Headed {
    pub object: Entry,
    pub dest_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found: Option<Found>,
}

/// A multipart upload in hand.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Upload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub part_size: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<PartDone>,
    /// The SHA-256's state after the parts done.
    pub sha: ChainDigest,
    #[serde(default)]
    pub completed: bool,
}

/// What the copy in hand does next.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum Stage {
    Put,
    /// HEAD again after a `412`.
    Recheck,
    Create,
    Part,
    Complete,
    Verify,
    /// Abort the upload, then count the key failed for `reason` (or stop).
    Abort {
        reason: String,
    },
}

/// The copy in hand.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    pub object: Entry,
    pub dest_key: String,
    #[serde(flatten)]
    pub stage: Stage,
    /// The SHA-256 sent: a single put's, or a multipart's once its last part is up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload: Option<Upload>,
}

impl Work {
    fn parts_count(&self) -> u32 {
        self.upload.as_ref().map_or(0, |u| {
            u32::try_from(self.object.size.div_ceil(u.part_size.max(1))).unwrap_or(u32::MAX)
        })
    }
}

/// The run's state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Export {
    pub job: JobSpec,
    #[serde(default)]
    pub phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<Lock>,
    /// The source listing's continuation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Whether the first page was read (a resume's `start_after` is for it only).
    #[serde(default)]
    pub begun: bool,
    /// Whether the last page was read.
    #[serde(default)]
    pub listed: bool,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub pending: VecDeque<Pending>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub headed: VecDeque<Headed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<Work>,
    /// The last source key decided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default)]
    pub counts: Counts,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<Conflict>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<Failure>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub multipart: Vec<Line>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge: Option<Merge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub problems: Problems,
    #[serde(default)]
    pub attempt: u32,
    /// Throttled tries in a row of the effect in hand ([`THROTTLE_TRIES`]), not counted in
    /// `attempt`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub throttles: u32,
    /// The walk's HEAD batches that failed in a row ([`HEAD_FAILS_MAX`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub head_fails: u32,
    #[serde(default)]
    pub stopping: bool,
    /// Why the run stops once the upload in hand is aborted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_after_abort: Option<StopWhy>,
    /// The effects under way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<Effect>,
}

type Next = Step<Effect, Report>;

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn said(problems: &Problems) -> String {
    problems
        .iter()
        .map(|p| p.message.as_str())
        .collect::<Vec<_>>()
        .join("; ")
}

impl Export {
    /// A run of `job`, not yet started. The host checks the job first ([`JobSpec::check`]).
    pub fn new(job: JobSpec) -> Self {
        Export {
            job,
            phase: Phase::CheckingKey,
            started_ms: None,
            ended_ms: None,
            lock: None,
            cursor: None,
            begun: false,
            listed: false,
            pending: VecDeque::new(),
            headed: VecDeque::new(),
            work: None,
            after: None,
            counts: Counts::default(),
            conflicts: Vec::new(),
            failures: Vec::new(),
            multipart: Vec::new(),
            merge: None,
            notes: Vec::new(),
            problems: Problems::new(),
            attempt: 0,
            throttles: 0,
            head_fails: 0,
            stopping: false,
            stop_after_abort: None,
            asked: Vec::new(),
        }
    }

    /// Stop: after the copy in hand (a multipart upload is aborted), the run ends `stopped`,
    /// checkpointed. Nothing once it has ended.
    pub fn stop(&mut self) {
        if !self.phase.ended() {
            self.stopping = true;
        }
    }

    /// The report, as it stands.
    pub fn report(&self) -> Report {
        Report {
            space: self.job.space.clone(),
            run: self.job.run.clone(),
            source: self.job.source.clone(),
            dest: self.job.dest.clone(),
            dry_run: self.job.dry_run,
            shard: self.job.shard.clone(),
            ending: match self.phase {
                Phase::Done => Ending::Done,
                Phase::Stopped => Ending::Stopped,
                _ => Ending::Failed,
            },
            counts: self.counts.clone(),
            conflicts: self.conflicts.clone(),
            failures: self.failures.clone(),
            multipart: self.multipart.clone(),
            after: self.after.clone(),
            lock: self.lock.clone(),
            comparison: self.merge.as_ref().map(|m| m.found.clone()),
            notes: self.notes.clone(),
            problems: self.problems.clone(),
            started_ms: self.started_ms.unwrap_or_default(),
            ended_ms: self.ended_ms.or(self.started_ms).unwrap_or_default(),
        }
    }

    /// Its progress, for the host's bars: source objects decided.
    pub fn progress_now(&self) -> Progress {
        let c = &self.counts;
        Progress {
            unit: "objects".into(),
            done: c.copied + c.same + c.conflict + c.failed + c.would_copy,
            total: None,
            label: {
                let mut l = if self.job.dry_run {
                    format!("{} would copy, {} already there", c.would_copy, c.same)
                } else {
                    format!("{} copied, {} already there", c.copied, c.same)
                };
                if c.throttled > 0 {
                    l.push_str(&format!(
                        ", throttled {} times ({} s waited)",
                        c.throttled,
                        c.throttle_ms / 1000
                    ));
                }
                l
            },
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

    fn fail(&mut self, env: &Env, problems: Problems) -> Next {
        self.problems.extend(problems);
        self.phase = Phase::Failed;
        self.end(env)
    }

    fn fail_with(&mut self, env: &Env, code: Code, message: String) -> Next {
        self.fail(env, Problems::one(Problem::error(code, message)))
    }

    /// Ends: the walk's queues are dropped (the report's `after` says where to go on), and the
    /// keys found are summed up.
    fn end(&mut self, env: &Env) -> Next {
        self.pending.clear();
        self.headed.clear();
        self.work = None;
        self.asked.clear();
        if self.phase == Phase::Done {
            let c = self.counts.clone();
            if c.conflict > 0 {
                self.problems.push(Problem::warning(
                    codes::CONFLICT,
                    format!(
                        "{} keys are at the destination at another size: reported, not replaced",
                        c.conflict
                    ),
                ));
            }
            if c.failed > 0 {
                self.problems.push(Problem::warning(
                    codes::FAILED,
                    format!(
                        "{} objects were not copied: see each one's reason",
                        c.failed
                    ),
                ));
            }
        }
        self.ended_ms = Some(env.now_ms);
        Step::Done(self.report())
    }

    fn stop_now(&mut self, env: &Env, why: StopWhy) -> Next {
        match why {
            StopWhy::Asked => self.note("stopped".into()),
            StopWhy::Time => {
                let minutes = self.job.max_minutes;
                self.problems.push(Problem::warning(
                    codes::TIME,
                    format!("the approved {minutes} minutes ran out: stopped, to continue"),
                ));
            }
            StopWhy::Budget(what) => {
                self.problems.push(Problem::warning(
                    codes::BUDGET,
                    format!("{what}: stopped, to continue"),
                ));
            }
        }
        self.stopping = false;
        self.phase = Phase::Stopped;
        self.end(env)
    }

    /// What the state needs next.
    pub fn next(&mut self, env: &Env) -> Next {
        if self.phase.ended() {
            if self.ended_ms.is_none() {
                self.ended_ms = Some(env.now_ms);
            }
            return Step::Done(self.report());
        }
        match self.phase {
            Phase::CheckingKey | Phase::CheckingLock if self.stopping => {
                self.stop_now(env, StopWhy::Asked)
            }
            Phase::CheckingKey => self.one(Ask::CheckKey),
            Phase::CheckingLock => self.one(Ask::Lock),
            Phase::Walking => self.walk(env),
            Phase::Comparing => self.comparing(env),
            Phase::Done | Phase::Stopped | Phase::Failed => Step::Done(self.report()),
        }
    }

    fn comparing(&mut self, env: &Env) -> Next {
        if self.stopping {
            return self.stop_now(env, StopWhy::Asked);
        }
        if env.now_ms >= self.job.deadline_ms(self.started()) {
            return self.stop_now(env, StopWhy::Time);
        }
        let merge = self.merge.get_or_insert_with(Merge::default);
        match merge.wants() {
            Some(Side::Source) => {
                let cursor = merge.source.next.clone();
                self.one(Ask::ListSource {
                    prefix: self.job.source.prefix.clone(),
                    start_after: None,
                    cursor,
                    limit: PAGE_KEYS,
                })
            }
            Some(Side::Target) => {
                let token = merge.target.next.clone();
                self.one(Ask::ListDest {
                    prefix: self.job.dest.prefix.clone(),
                    token,
                    limit: PAGE_KEYS,
                })
            }
            None => {
                self.phase = Phase::Done;
                self.end(env)
            }
        }
    }

    /// Whether one more copy of `size` bytes passes the budget: what it would pass.
    fn over_budget(&self, key: &str, size: u64) -> Option<String> {
        let c = &self.counts;
        if let Some(max) = self.job.max_writes
            && c.writes >= max
        {
            return Some(format!("the approved {max} writes are spent"));
        }
        if let Some(max) = self.job.max_bytes
            && c.bytes_written.saturating_add(size) > max
        {
            return Some(format!(
                "copying {key} ({size} bytes) would pass the approved {max} bytes"
            ));
        }
        None
    }

    fn keep_failure(&mut self, object: &Entry, dest_key: &str, reason: String) {
        self.counts.failed += 1;
        if self.failures.len() < KEYS_MAX {
            self.failures.push(Failure {
                key: object.key.clone(),
                dest_key: dest_key.to_owned(),
                size: object.size,
                reason,
            });
        }
        self.after = Some(object.key.clone());
    }

    /// The copy in hand failed for `reason`: counted, and the walk goes on.
    fn fail_key(&mut self, env: &Env, reason: String) -> Next {
        if let Some(w) = self.work.take() {
            self.keep_failure(&w.object, &w.dest_key, reason);
        }
        self.walk(env)
    }

    fn found_there(&mut self, object: &Entry, dest_key: &str, found: &Found) {
        if found.size == object.size {
            self.counts.same += 1;
            self.counts.same_bytes = self.counts.same_bytes.saturating_add(object.size);
        } else {
            self.counts.conflict += 1;
            if self.conflicts.len() < KEYS_MAX {
                self.conflicts.push(Conflict {
                    key: object.key.clone(),
                    dest_key: dest_key.to_owned(),
                    size: object.size,
                    dest_size: found.size,
                });
            }
        }
        self.after = Some(object.key.clone());
    }

    /// Takes the copy of `object` in hand.
    fn begin(&mut self, env: &Env, object: Entry, dest_key: String) -> Next {
        if dest_key.len() > MAX_KEY {
            self.keep_failure(
                &object,
                &dest_key,
                format!("the destination key is longer than {MAX_KEY} bytes"),
            );
            return self.walk(env);
        }
        let (stage, upload) = if object.size <= SINGLE_MAX {
            (Stage::Put, None)
        } else if let Some(part) = part_size(object.size) {
            (
                Stage::Create,
                Some(Upload {
                    id: None,
                    part_size: part,
                    parts: Vec::new(),
                    sha: ChainDigest::default(),
                    completed: false,
                }),
            )
        } else {
            self.keep_failure(
                &object,
                &dest_key,
                "too large for one multipart upload".into(),
            );
            return self.walk(env);
        };
        self.counts.writes += 1;
        self.counts.bytes_written = self.counts.bytes_written.saturating_add(object.size);
        self.work = Some(Work {
            object,
            dest_key,
            stage,
            sha256: None,
            upload,
        });
        self.walk(env)
    }

    fn walk(&mut self, env: &Env) -> Next {
        if let Some(w) = self.work.clone() {
            return self.work_next(env, w);
        }
        loop {
            if self.stopping {
                return self.stop_now(env, StopWhy::Asked);
            }
            if env.now_ms >= self.job.stop_at_ms(self.started()) {
                return self.stop_now(env, StopWhy::Time);
            }
            if let Some(h) = self.headed.pop_front() {
                match &h.found {
                    Some(f) => self.found_there(&h.object, &h.dest_key, f),
                    None if self.job.dry_run => {
                        self.counts.would_copy += 1;
                        self.counts.would_copy_bytes =
                            self.counts.would_copy_bytes.saturating_add(h.object.size);
                        self.after = Some(h.object.key.clone());
                    }
                    None => {
                        if let Some(why) = self.over_budget(&h.object.key, h.object.size) {
                            return self.stop_now(env, StopWhy::Budget(why));
                        }
                        return self.begin(env, h.object, h.dest_key);
                    }
                }
                continue;
            }
            if !self.pending.is_empty() {
                let keys = self
                    .pending
                    .iter()
                    .take(HEAD_KEYS)
                    .map(|p| p.dest_key.clone())
                    .collect();
                return self.one(Ask::Head { keys });
            }
            if !self.listed {
                let p = self.progress_now();
                let start_after = if self.begun {
                    None
                } else {
                    self.job.start_after()
                };
                return self.ask(vec![
                    Effect::Common(Common::Checkpoint),
                    Effect::Common(Common::Progress(p)),
                    Effect::Ask(Ask::ListSource {
                        prefix: self.job.source.prefix.clone(),
                        start_after,
                        cursor: self.cursor.clone(),
                        limit: PAGE_KEYS,
                    }),
                ]);
            }
            if self.job.dry_run {
                self.phase = Phase::Done;
                return self.end(env);
            }
            self.phase = Phase::Comparing;
            return self.next(env);
        }
    }

    fn work_next(&mut self, env: &Env, w: Work) -> Next {
        let Work {
            object, dest_key, ..
        } = w.clone();
        match &w.stage {
            Stage::Put => self.one(Ask::Put {
                source_key: object.key,
                dest_key,
                size: object.size,
                etag: object.etag,
                if_none_match: false,
            }),
            Stage::Recheck | Stage::Verify => self.one(Ask::Head {
                keys: vec![dest_key],
            }),
            Stage::Create => self.one(Ask::CreateMultipart {
                dest_key,
                if_none_match: false,
            }),
            Stage::Part => {
                let Some(up) = w.upload.clone() else {
                    return self.fail_with(env, codes::STATE, "a part with no upload".into());
                };
                let Some(upload_id) = up.id.clone() else {
                    return self.fail_with(env, codes::STATE, "a part with no upload id".into());
                };
                let why = if self.stopping {
                    Some(StopWhy::Asked)
                } else if env.now_ms >= self.job.deadline_ms(self.started()) {
                    Some(StopWhy::Time)
                } else {
                    None
                };
                if let Some(why) = why {
                    self.stop_after_abort = Some(why);
                    return self.move_to(
                        env,
                        Stage::Abort {
                            reason: "stopped mid-object".into(),
                        },
                    );
                }
                let number = u32::try_from(up.parts.len() + 1).unwrap_or(u32::MAX);
                let offset = u64::from(number - 1).saturating_mul(up.part_size);
                let Some(length) = part_bytes(object.size, up.part_size, number) else {
                    return self.fail_with(env, codes::STATE, "a part past the object".into());
                };
                self.ask(vec![
                    Effect::Common(Common::Checkpoint),
                    Effect::Ask(Ask::PutPart {
                        source_key: object.key,
                        etag: object.etag,
                        dest_key,
                        upload_id,
                        part: number,
                        offset,
                        length,
                        last: offset + length >= object.size,
                        sha_state: up.sha,
                    }),
                ])
            }
            Stage::Complete => {
                let Some(up) = w.upload.clone() else {
                    return self.fail_with(env, codes::STATE, "a completion with no upload".into());
                };
                let Some(upload_id) = up.id else {
                    return self.fail_with(env, codes::STATE, "a completion with no id".into());
                };
                self.one(Ask::Complete {
                    dest_key,
                    upload_id,
                    parts: up.parts,
                })
            }
            Stage::Abort { reason } => match w.upload.as_ref().and_then(|u| u.id.clone()) {
                Some(upload_id) => self.one(Ask::Abort {
                    dest_key,
                    upload_id,
                }),
                None => {
                    let reason = reason.clone();
                    self.aborted(env, reason)
                }
            },
        }
    }

    fn move_to(&mut self, env: &Env, stage: Stage) -> Next {
        if let Some(w) = self.work.as_mut() {
            w.stage = stage;
        }
        self.walk(env)
    }

    /// The upload in hand is aborted (or had not started): stop, or count the key failed.
    fn aborted(&mut self, env: &Env, reason: String) -> Next {
        if let Some(why) = self.stop_after_abort.take() {
            // Not decided: a run that continues this one copies it.
            self.work = None;
            return self.stop_now(env, why);
        }
        self.fail_key(env, reason)
    }

    /// The copy in hand did not go through for `reason`: its upload, if started and not
    /// completed, is aborted first.
    fn give_up(&mut self, env: &Env, reason: String) -> Next {
        let open = self
            .work
            .as_ref()
            .and_then(|w| w.upload.as_ref())
            .is_some_and(|u| u.id.is_some() && !u.completed);
        if open {
            self.move_to(env, Stage::Abort { reason })
        } else {
            self.fail_key(env, reason)
        }
    }

    fn verified(&mut self, env: &Env, w: Work, found: Option<&Found>) -> Next {
        let multipart = w.upload.is_some();
        let problem = match found {
            None => Some("the destination holds nothing at the key after the copy".to_owned()),
            Some(f) if f.size != w.object.size => Some(format!(
                "the destination holds {} bytes, not the {} sent",
                f.size, w.object.size
            )),
            Some(f) if !multipart && f.sha256 != w.sha256 => Some(format!(
                "the destination's sha256 metadata is {}, not the {} sent",
                f.sha256.as_deref().unwrap_or("absent"),
                w.sha256.as_deref().unwrap_or("none")
            )),
            Some(_) => None,
        };
        if let Some(p) = problem {
            if self.problems.iter().all(|x| x.code != codes::VERIFY) {
                self.problems.push(Problem::warning(
                    codes::VERIFY,
                    format!("a copy did not verify: {} ({p})", w.object.key),
                ));
            }
            return self.give_up(env, format!("not verified: {p}"));
        }
        self.counts.copied += 1;
        self.counts.bytes_copied = self.counts.bytes_copied.saturating_add(w.object.size);
        if let (Some(up), Some(sha256)) = (&w.upload, &w.sha256)
            && self.multipart.len() < KEYS_MAX
        {
            self.multipart.push(Line {
                key: w.object.key.clone(),
                dest_key: w.dest_key.clone(),
                size: w.object.size,
                parts: u32::try_from(up.parts.len()).unwrap_or(u32::MAX),
                sha256: sha256.clone(),
            });
        }
        self.after = Some(w.object.key.clone());
        self.work = None;
        self.walk(env)
    }

    fn part_put(
        &mut self,
        env: &Env,
        mut w: Work,
        etag: String,
        sha_state: Option<ChainDigest>,
        sha256: Option<String>,
    ) -> Next {
        let count = w.parts_count();
        let Some(up) = w.upload.as_mut() else {
            return self.fail_with(env, codes::STATE, "a part with no upload".into());
        };
        let number = u32::try_from(up.parts.len() + 1).unwrap_or(u32::MAX);
        let end = u64::from(number)
            .saturating_mul(up.part_size)
            .min(w.object.size);
        let last = number >= count;
        let reads = !etag.trim().is_empty()
            && if last {
                sha256.as_deref().is_some_and(valid_sha256)
            } else {
                sha_state.as_ref().is_some_and(|s| s.bytes() == end)
            };
        if !reads {
            return self.give_up(
                env,
                format!("the host's answer for part {number} does not read"),
            );
        }
        up.parts.push(PartDone { number, etag });
        if let Some(s) = sha_state.filter(|_| !last) {
            up.sha = s;
        }
        self.counts.parts += 1;
        if last {
            w.sha256 = sha256;
            w.stage = Stage::Complete;
        }
        self.work = Some(w);
        self.walk(env)
    }

    fn work_answer(&mut self, env: &Env, w: Work, asked: Vec<Effect>, outcome: Outcome) -> Next {
        match (&w.stage, outcome) {
            (Stage::Put, Outcome::Answer(Answer::Put { sha256 })) => {
                if !valid_sha256(&sha256) {
                    return self.give_up(env, "the host answered no SHA-256 for the put".into());
                }
                let mut w = w;
                w.sha256 = Some(sha256);
                w.stage = Stage::Verify;
                self.work = Some(w);
                self.walk(env)
            }
            (Stage::Put | Stage::Create, Outcome::Answer(Answer::Exists)) => {
                self.counts.raced += 1;
                self.move_to(env, Stage::Recheck)
            }
            (
                Stage::Put | Stage::Create | Stage::Part,
                Outcome::Answer(Answer::SourceChanged { size }),
            ) => {
                let now = size.map_or("gone".to_owned(), |s| format!("{s} bytes"));
                self.give_up(
                    env,
                    format!("the source changed during the run (now {now})"),
                )
            }
            (Stage::Recheck, Outcome::Answer(Answer::Heads { objects })) => {
                match objects.iter().find(|f| f.key == w.dest_key) {
                    Some(f) => {
                        self.work = None;
                        self.found_there(&w.object, &w.dest_key, f);
                        self.walk(env)
                    }
                    None => self.fail_key(
                        env,
                        "the destination refused the write as existing (412), yet holds nothing \
                         at the key"
                            .into(),
                    ),
                }
            }
            (Stage::Verify, Outcome::Answer(Answer::Heads { objects })) => {
                let found = objects.iter().find(|f| f.key == w.dest_key).cloned();
                self.verified(env, w, found.as_ref())
            }
            (Stage::Create, Outcome::Answer(Answer::Created { upload_id })) => {
                if upload_id.trim().is_empty() {
                    return self.fail_key(env, "the host answered an empty upload id".into());
                }
                let mut w = w;
                if let Some(up) = w.upload.as_mut() {
                    up.id = Some(upload_id);
                }
                w.stage = Stage::Part;
                self.work = Some(w);
                self.walk(env)
            }
            (
                Stage::Part,
                Outcome::Answer(Answer::PartPut {
                    etag,
                    sha_state,
                    sha256,
                }),
            ) => self.part_put(env, w, etag, sha_state, sha256),
            (Stage::Complete, Outcome::Reply(Reply::Done)) => {
                let mut w = w;
                if let Some(up) = w.upload.as_mut() {
                    up.completed = true;
                }
                w.stage = Stage::Verify;
                self.work = Some(w);
                self.walk(env)
            }
            (Stage::Abort { reason }, Outcome::Reply(Reply::Done)) => {
                let reason = reason.clone();
                self.aborted(env, reason)
            }
            _ => self.reask(asked),
        }
    }

    /// A page of the source, walked: the keys this run takes wait for their HEAD.
    fn page(
        &mut self,
        env: &Env,
        objects: Vec<Entry>,
        next: Option<String>,
        asked_with: Option<String>,
    ) -> Next {
        if next.is_some() && next == asked_with {
            return self.fail_with(
                env,
                codes::LIST,
                "the source's listing answered the cursor it was asked with: it would never go on"
                    .into(),
            );
        }
        self.begun = true;
        for o in objects {
            let Some(rel) = self.job.relative(&o.key) else {
                self.note(format!("listed outside the prefix, passed over: {}", o.key));
                continue;
            };
            if !self.job.takes(rel) {
                continue;
            }
            let Some(dest_key) = self.job.dest_key(&o.key) else {
                continue;
            };
            self.counts.listed += 1;
            self.counts.listed_bytes = self.counts.listed_bytes.saturating_add(o.size);
            self.pending.push_back(Pending {
                object: o,
                dest_key,
            });
        }
        self.listed = next.is_none();
        self.cursor = next;
        self.walk(env)
    }

    /// The walk's HEAD batch failed every try: each of its keys is counted failed and the
    /// walk goes on (a later run copies them), unless [`HEAD_FAILS_MAX`] batches have failed
    /// in a row, which fails the run.
    fn heads_failed(
        &mut self,
        env: &Env,
        asked: &[Effect],
        problems: Problems,
        said: &str,
    ) -> Next {
        self.head_fails += 1;
        if self.head_fails >= HEAD_FAILS_MAX {
            self.problems.extend(problems);
            return self.fail_with(
                env,
                codes::FAILED,
                format!("head failed: {said} ({} batches in a row)", self.head_fails),
            );
        }
        let keys = asked
            .iter()
            .find_map(|e| match e {
                Effect::Ask(Ask::Head { keys }) => Some(keys.len()),
                _ => None,
            })
            .unwrap_or(0);
        let mut n = 0u64;
        for _ in 0..keys {
            let Some(p) = self.pending.pop_front() else {
                break;
            };
            self.keep_failure(&p.object, &p.dest_key, format!("head failed: {said}"));
            n += 1;
        }
        self.note(format!(
            "a HEAD of {n} keys failed: {said}; counted failed, to copy in a later run"
        ));
        self.walk(env)
    }

    fn heads(&mut self, env: &Env, keys: &[String], objects: Vec<Found>) -> Next {
        self.head_fails = 0;
        if let Some(f) = objects.iter().find(|f| !keys.contains(&f.key)) {
            return self.fail_with(
                env,
                codes::ANSWER,
                format!("a HEAD answered {}, which was not asked", f.key),
            );
        }
        for _ in 0..keys.len() {
            let Some(p) = self.pending.pop_front() else {
                break;
            };
            let found = objects.iter().find(|f| f.key == p.dest_key).cloned();
            self.headed.push_back(Headed {
                object: p.object,
                dest_key: p.dest_key,
                found,
            });
        }
        self.walk(env)
    }

    fn compared(
        &mut self,
        env: &Env,
        side: Side,
        objects: Vec<Entry>,
        next: Option<String>,
    ) -> Next {
        let list: Vec<Listed> = objects
            .into_iter()
            .filter_map(|o| {
                let rel = match side {
                    Side::Source => self.job.relative(&o.key),
                    Side::Target => self.job.dest_relative(&o.key),
                }?;
                self.job.takes(rel).then(|| Listed {
                    key: rel.to_owned(),
                    size: o.size,
                })
            })
            .collect();
        let merge = self.merge.get_or_insert_with(Merge::default);
        match merge.page(side, list, next, codes::LIST) {
            Ok(()) => self.next(env),
            Err(p) => self.fail(env, p),
        }
    }

    /// An effect failed: asked again after a pause, then given up on as the phase says.
    fn failed(&mut self, env: &Env, asked: &[Effect], problems: Problems) -> Next {
        let what = asked
            .iter()
            .find_map(|e| match e {
                Effect::Ask(a) => Some(a.name()),
                Effect::Common(_) => None,
            })
            .unwrap_or("effect");
        let throttled = pigeon_buckets_s3::throttled(&problems);
        let label = |m: &Export| {
            format!(
                "buckets.export.throttle:{what}:{}:{}:{}:{}",
                m.after.as_deref().unwrap_or_default(),
                m.counts.listed,
                m.attempt,
                m.throttles
            )
        };
        if let Some(hint) = throttled {
            if self.throttles < THROTTLE_TRIES {
                self.throttles += 1;
                let ms = pigeon_buckets_s3::throttle_wait(env, &label(self), self.throttles, hint);
                self.counts.throttled = self.counts.throttled.saturating_add(1);
                self.counts.throttle_ms = self.counts.throttle_ms.saturating_add(ms);
                return self.ask(vec![Effect::Common(Common::Sleep { ms })]);
            }
            // Its throttled tries spent: the try counts, and its throttles start again.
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
        let said = said(&problems);
        match self.phase {
            Phase::CheckingKey => {
                self.problems.extend(problems);
                self.fail_with(
                    env,
                    codes::KEY,
                    format!("the destination's key could not be authorized: {said}"),
                )
            }
            Phase::CheckingLock => {
                self.problems.extend(problems);
                self.fail_with(
                    env,
                    codes::RETENTION,
                    format!("the destination's Object Lock could not be read: {said}"),
                )
            }
            Phase::Walking => match self.work.clone() {
                Some(w) => match w.stage {
                    Stage::Part => self.give_up(env, format!("{what} failed: {said}")),
                    Stage::Complete => {
                        // It may have completed all the same: the HEAD says.
                        self.note(format!(
                            "complete of {} failed, verified by HEAD: {said}",
                            w.dest_key
                        ));
                        self.move_to(env, Stage::Verify)
                    }
                    Stage::Verify => self.give_up(env, format!("{what} failed: {said}")),
                    Stage::Abort { reason } => {
                        let id = w
                            .upload
                            .as_ref()
                            .and_then(|u| u.id.clone())
                            .unwrap_or_default();
                        self.problems.push(
                            Problem::warning(
                                codes::ABORT,
                                format!(
                                    "the upload {id} of {} was not aborted: B2 keeps its parts \
                                     until it is cancelled ({said})",
                                    w.dest_key
                                ),
                            )
                            .with("upload_id", id.as_str())
                            .with("key", w.dest_key.as_str()),
                        );
                        self.aborted(env, reason)
                    }
                    Stage::Put | Stage::Create | Stage::Recheck => {
                        self.fail_key(env, format!("{what} failed: {said}"))
                    }
                },
                None if what == "head" => self.heads_failed(env, asked, problems, &said),
                None => {
                    let code = if what == "list_source" {
                        codes::LIST
                    } else {
                        codes::FAILED
                    };
                    self.problems.extend(problems);
                    self.fail_with(env, code, format!("{what} failed: {said}"))
                }
            },
            Phase::Comparing => {
                self.problems.extend(problems);
                self.fail_with(env, codes::LIST, format!("{what} failed: {said}"))
            }
            Phase::Done | Phase::Stopped | Phase::Failed => self.next(env),
        }
    }

    fn preflight(&mut self, env: &Env, answer: Answer, asked: Vec<Effect>) -> Next {
        match (self.phase, answer) {
            (Phase::CheckingKey, Answer::Authorized { value }) => {
                let dest = self.job.dest.destination();
                match check_write_authorization(&dest, &value, false) {
                    Ok(()) => {
                        self.phase = Phase::CheckingLock;
                        self.next(env)
                    }
                    Err(p) => {
                        self.problems.extend(p);
                        self.fail_with(
                            env,
                            codes::KEY,
                            "the destination's key is not an export's: scoped to exactly its \
                             bucket and prefix, writing, never deleting"
                                .into(),
                        )
                    }
                }
            }
            (Phase::CheckingLock, Answer::Buckets { value }) => {
                let lock = match parse_lock(&value, &self.job.dest.bucket) {
                    Ok(l) => l,
                    Err(p) => return self.fail(env, p),
                };
                self.lock = Some(lock.clone());
                if !lock.readable {
                    self.note(
                        "the destination's Object Lock is not readable with its key: whether \
                         it sets a default retention is not known"
                            .into(),
                    );
                }
                if let Some(r) = &lock.default_retention {
                    if !self.job.accept_retention {
                        return self.fail(
                            env,
                            Problems::one(
                                Problem::error(
                                    codes::RETENTION,
                                    format!(
                                        "the destination locks every new object for {} days \
                                         ({}): accept it with accept_retention",
                                        r.days, r.mode
                                    ),
                                )
                                .with("days", r.days)
                                .with("mode", r.mode.as_str()),
                            ),
                        );
                    }
                    self.note(format!(
                        "every object copied is locked for {} days ({}), as accepted",
                        r.days, r.mode
                    ));
                }
                self.phase = Phase::Walking;
                self.next(env)
            }
            _ => self.reask(asked),
        }
    }

    fn answered(&mut self, env: &Env, asked: Vec<Effect>, outcome: Outcome) -> Next {
        let slept = asked
            .iter()
            .any(|e| matches!(e, Effect::Common(Common::Sleep { .. })));
        if slept {
            // A pause cannot fail: go on as if it ended.
            return self.next(env);
        }
        if let Outcome::Reply(Reply::Failed { problems }) = outcome {
            return self.failed(env, &asked, problems);
        }
        self.attempt = 0;
        self.throttles = 0;
        let first = asked.iter().find_map(|e| match e {
            Effect::Ask(a) => Some(a.clone()),
            Effect::Common(_) => None,
        });
        match self.phase {
            Phase::CheckingKey | Phase::CheckingLock => match outcome {
                Outcome::Answer(a) => self.preflight(env, a, asked),
                Outcome::Reply(_) => self.reask(asked),
            },
            Phase::Walking => {
                if let Some(w) = self.work.clone() {
                    return self.work_answer(env, w, asked, outcome);
                }
                match (first, outcome) {
                    (
                        Some(Ask::ListSource { cursor, .. }),
                        Outcome::Answer(Answer::Listed { objects, next }),
                    ) => self.page(env, objects, next, cursor),
                    (Some(Ask::Head { keys }), Outcome::Answer(Answer::Heads { objects })) => {
                        self.heads(env, &keys, objects)
                    }
                    _ => self.reask(asked),
                }
            }
            Phase::Comparing => match (first, outcome) {
                (
                    Some(Ask::ListSource { .. }),
                    Outcome::Answer(Answer::Listed { objects, next }),
                ) => self.compared(env, Side::Source, objects, next),
                (Some(Ask::ListDest { .. }), Outcome::Answer(Answer::Listed { objects, next })) => {
                    self.compared(env, Side::Target, objects, next)
                }
                _ => self.reask(asked),
            },
            Phase::Done | Phase::Stopped | Phase::Failed => self.next(env),
        }
    }

    /// An answer this point does not expect: ask again for what it waits on.
    fn reask(&mut self, asked: Vec<Effect>) -> Next {
        if asked.is_empty() {
            Step::Wait
        } else {
            self.ask(asked)
        }
    }
}

impl Machine for Export {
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
                // Resumed, or asked again: the same effects.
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
                format!("an export's state does not read: {e}"),
            ))
        })
    }
}
