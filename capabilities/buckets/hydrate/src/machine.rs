//! The ingest engine as a [`Machine`]: list a page, look its keys up in the index, then for
//! each object stage (read and hash), decide, upload (single or multipart) and record its
//! manifest line; cut manifest parts with a checkpoint between pages, and end with a report.
//! It stops itself, checkpointed, before its approved time ends or its write budget runs out,
//! or when the person stops it ([`Import::stop_now`]), and retries the host's failures with a
//! pause.
//!
//! **The window** (plan.md V1). The run holds up to [`Import::width`] objects in hand (set by
//! the host; 1, the default, is one object at a time, effect for effect as before 0.4.3), each
//! in its own phase ([`Slot`]), and asks for the next effect of every object that is ready in
//! one batch (phase [`Phase::Window`]). The host answers the effects as they end
//! ([`Answer::Each`], each with the effect it answers), so an object that waits (for memory,
//! or on a slow source) holds its slot and not the others. Lines are kept in listing order: an
//! object's lines wait in its slot until every object before it is decided, and only then are
//! counted and given to the next part, so the checkpoint's `after_key` is the last key with
//! everything before it decided, and a run continued from it asks again at most a window of
//! objects (every write is idempotent). Listing, lookups, flushes, pauses and the end are asked
//! only with no object's effect outstanding. A zip's members are walked one at a time in its
//! slot. Of two objects with the same bytes in the window, the one staged second waits until
//! the first is decided, then finds it `seen`, as one object at a time would.
//!
//! Every write it asks for is create-only: a blob's key is its SHA-256, a conflict (other
//! bytes at the key, or an object there with no SHA-256 to compare) goes aside under
//! `quarantine/`, and a manifest part is written once under its run.
//!
//! A scan (`job.scan`, plan.md V0) only lists: each page is counted into [`Import::scan`] and
//! the next asked, and the report holds what it found; it writes no manifest line.
//!
//! The run's files: `job.json` first; `status.json` at the start, with each flush between
//! pages and at the end; `checkpoint.json` with each flush; `report.json` at the end.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use pigeon_buckets::Object;
use pigeon_content::{
    Decision, Head, Kind, Known, Lookup, Metrics, Reason, Verdict, blob_key, decide, normalise,
    quarantine_key, unchanged,
};
use pigeon_content_archive::{
    Entry, Facts, Flag, Located, NotOpened, NotOpenedReason, Raw, Signs, classify, fate, holds,
    over_scratch, plan_page, zip_fate,
};
use pigeon_content_manifest::{
    Checkpoint, Counters, DUP_CAP, Ending, Extracted, Failure, ManifestLine, Member, Origin,
    PART_LINES, Part, Report, RunState, Scan, Status, Tally, Timings, checkpoint_key, complete,
    cut, failures_key, job_key, line_id, missing_key, rate, report_key, status_key,
};
use pigeon_kit::machine::{Common, Machine, Progress, Reply, SchemaRange, Step};
use pigeon_kit::problem::Next;
use pigeon_kit::{Declaration, Env, Problem, Problems, Snapshot};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::codes;
use crate::job::JobSpec;

/// Tries of one effect before it counts as failed.
pub const ATTEMPTS: u32 = 3;
/// The pause before each retry, by retry: a quarter of a second, then five. A source that
/// fails each object's first read once (seen live, plan.md V0) costs a quarter of a second an
/// object, not two; one that keeps failing still waits before its last try.
pub const BACKOFF_MS: [u64; 2] = [250, 5_000];
/// Throttled tries of one effect (0.5.5: a source's `503 SlowDown`, `429`,
/// `buckets.s3.slow_down`) waited out before they count as one of its [`ATTEMPTS`]: each is
/// asked again after [`throttle_wait`], so an object fails only after about
/// `ATTEMPTS × THROTTLE_TRIES` throttles in a row (some 20 minutes to an hour of them).
pub const THROTTLE_TRIES: u32 = 12;
pub use pigeon_buckets_s3::throttle::{
    THROTTLE_BASE_MS, THROTTLE_CAP_MS, THROTTLE_HINT_MAX_MS, THROTTLE_MIN_MS, throttle_wait,
};
/// The pace a run first keeps between new objects once throttled ([`Pace`]); doubled by each
/// throttle, to [`PACE_MAX_MS`].
pub const PACE_FIRST_MS: u64 = 250;
pub const PACE_MAX_MS: u64 = 10_000;
/// Successful reads of the source in a row after which the pace eases by a tenth; below
/// [`PACE_FIRST_MS`] / 2 it is let go.
pub const PACE_EASE_AFTER: u32 = 50;

/// How a run slows itself while its source throttles it (per shard: each shard's machine
/// keeps its own): `ms` waited between one new object's first request to the source and the
/// next's, raised on each throttle ([`PACE_FIRST_MS`], doubled, to [`PACE_MAX_MS`]) and eased
/// by a tenth after [`PACE_EASE_AFTER`] reads in a row that succeed. Kept in the snapshot,
/// left out while idle (a snapshot without it reads as not slowed).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pace {
    #[serde(skip_serializing_if = "is_zero64")]
    pub ms: u64,
    /// No new object's first request before this time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_at_ms: Option<i64>,
    /// Reads that succeeded since the last throttle or easing.
    #[serde(skip_serializing_if = "is_zero")]
    pub calm: u32,
}

impl Pace {
    /// Whether the run is not slowed and remembers nothing.
    pub fn is_idle(&self) -> bool {
        *self == Pace::default()
    }

    /// A throttle: slower.
    pub fn throttled(&mut self) {
        self.ms = self.ms.saturating_mul(2).clamp(PACE_FIRST_MS, PACE_MAX_MS);
        self.calm = 0;
    }

    /// A read of the source that succeeded: eased after enough in a row.
    pub fn succeeded(&mut self) {
        if self.ms == 0 {
            return;
        }
        self.calm = self.calm.saturating_add(1);
        if self.calm >= PACE_EASE_AFTER {
            self.calm = 0;
            self.ms = self.ms.saturating_mul(9) / 10;
            if self.ms < PACE_FIRST_MS / 2 {
                *self = Pace::default();
            }
        }
    }

    /// How long a new object waits at `now_ms`: none when it may go now.
    fn holds(&self, now_ms: i64) -> Option<i64> {
        self.next_at_ms.filter(|at| self.ms > 0 && *at > now_ms)
    }

    /// A new object's first request goes now: the next waits the pace.
    fn went(&mut self, now_ms: i64) {
        self.next_at_ms = (self.ms > 0)
            .then(|| now_ms.saturating_add(i64::try_from(self.ms).unwrap_or(i64::MAX)));
    }
}

/// Whether a failure is for a person to settle (`Next::AskPerson`, as `codes::TOO_SLOW`): the
/// run does not ask it again.
fn for_a_person(problems: &Problems) -> bool {
    problems.iter().any(|p| p.next == Some(Next::AskPerson))
}

/// Keys a page asks for.
pub const PAGE_KEYS: u32 = 1000;
/// Named keys (a job's `keys`) looked for at the source in one [`Ask::Probe`] (0.5.6): each
/// is a request of its own, so its size and ETag are known before it is looked up or read.
pub const PROBE_KEYS: usize = 50;
/// SHA-256 values a run keeps as seen ([`Import::seen`]): about 300 KB of snapshot. Past it,
/// the smallest are let go: a live run's later duplicate of one is answered by the blob's
/// `HEAD` instead (still `duplicate`, reason `in_r2`, not `seen_in_run`); a dry run's is
/// counted `would_upload` again.
pub const SEEN_MAX: usize = 4096;
/// Objects larger than this are uploaded in parts.
pub const SINGLE_MAX: u64 = pigeon_transfer::PART_BYTES;
/// What a host holds to walk a zip held whole: the zip itself (at most [`SINGLE_MAX`]: a
/// larger one is read by ranges, plan.md X) and one member at once. A zip whose own size and
/// largest member pass it is read by ranges too.
pub const ARCHIVE_SCRATCH: u64 = 2 * SINGLE_MAX;
/// Members walked in one zip held in memory at most: their lines wait in the snapshot until
/// the zip's own line is written. A zip with more (or larger than [`SINGLE_MAX`], or whose
/// largest member does not fit [`ARCHIVE_SCRATCH`] beside it) is walked by ranges instead
/// (plan.md X: [`Ask::Directory`], [`Ask::StageMember`]), up to the job's
/// `limits.max_entries`, its lines given to the manifest as they are decided.
pub const MEMBERS_MAX: u64 = 2000;
/// The member lines a walk keeps in the snapshot before it gives them to the manifest
/// (plan.md X): a part is written with them, and a checkpoint naming the zip `inside`, so a
/// zip of any number of members keeps the snapshot small. Its own line is written last.
pub const SPILL_LINES: usize = 500;

/// `x` to a thousandth: a rate the run keeps in its state (in a status or report asked for,
/// or its report) reads back from the snapshot's text as the same number. `serde_json` parses
/// a decimal of more than about 15 digits only approximately, so a rate such as
/// `4540.518638573744` can come back one bit off, and the snapshot's digest no longer matches
/// (`snapshot.corrupt`): a run resumed while its status or report was pending failed so.
pub fn steady(x: f64) -> f64 {
    if x.is_finite() && x.abs() < 1e12 {
        (x * 1000.0).round() / 1000.0
    } else {
        x.round()
    }
}

/// Which run file a [`Ask::Record`] writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum File {
    /// `job.json`: the job, recorded first.
    Job,
    /// `status.json`.
    Status,
    /// `checkpoint.json`.
    Checkpoint,
    /// `report.json`.
    Report,
    /// A part of the run's failures, every one (`content.manifest::failures_key`, 0.5.6).
    Failures,
    /// A part of the run's missing keys (`content.manifest::missing_key`, 0.5.6).
    Missing,
}

/// What the import asks its host. On the wire: `{"effect": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum Ask {
    /// List one page of the source, signed with the run's keys ([`pigeon_buckets_s3`]):
    /// `start-after` `after` on the first page, the continuation `token` after it. Answered
    /// [`Answer::Listed`].
    List {
        account: String,
        bucket: String,
        prefix: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        max_keys: u32,
    },
    /// Look for each of these named source keys at the source (a job's `keys`, 0.5.6): its
    /// size, ETag and time, as a listing gives them (a `HEAD` of each, or a listing of one
    /// key under it). Answered [`Answer::Probed`] with the objects found; a key not found
    /// is not at the source.
    Probe {
        account: String,
        bucket: String,
        keys: Vec<String>,
    },
    /// Ask the space's index what it knows of these source keys. Answered [`Answer::Known`].
    Lookup {
        account: String,
        bucket: String,
        keys: Vec<String>,
    },
    /// Read one object into the host's scratch and hash it. Answered [`Answer::Staged`].
    ///
    /// The host computes SHA-256 and BLAKE3 as it reads, and, with `fingerprint` (the job's
    /// `fingerprints`), the SimHash of a text it holds whole.
    Stage {
        key: String,
        size: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        etag: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        fingerprint: bool,
        /// A member of the zip at `key`, which the host holds whole ([`Ask::Open`]): inflated
        /// (at most `size` bytes) and hashed as an object is. `size` is the member's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member: Option<MemberRef>,
    },
    /// Read the central directory of the zip staged from `from` (the object in hand, held
    /// whole), whose SHA-256 is `sha256`, and keep it held while its members are staged.
    /// Answered [`Answer::Directory`].
    Open { from: String, sha256: String },
    /// Read a zip by ranges (plan.md X), a zip of any size: with no `at`, its end and its
    /// whole central directory once, for what classifies it and whether a name repeats
    /// (answered [`Answer::Summed`]); with `at`, one page of its directory from there
    /// (answered [`Answer::Page`]). Never held whole.
    Directory {
        zip: ZipRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<DirAt>,
    },
    /// Read member `member` of the zip `zip` by ranges at `spot`, inflated as a stream (at
    /// most `size` bytes, its CRC-32 checked) and hashed as an object is ([`Ask::Stage`]):
    /// held whole under [`SINGLE_MAX`], else staged in parts. `chain` is its place: the
    /// indexes of the zips it is nested in, then its own. Answered [`Answer::Staged`].
    StageMember {
        zip: ZipRef,
        member: MemberRef,
        chain: Vec<u64>,
        spot: Spot,
        size: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        fingerprint: bool,
    },
    /// `HEAD` a key at the destination. Answered [`Answer::Head`].
    Head { key: String },
    /// Write the staged bytes of `from` to `key`, create-only, single or in parts
    /// (`transfer.multipart`'s plan), and verify size and SHA-256 at the destination.
    /// Answered `done`.
    ///
    /// With `blake3`, the object carries it too (`x-amz-meta-blake3`), so a later `head`
    /// compares both hashes.
    Put {
        from: String,
        key: String,
        size: u64,
        sha256: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blake3: Option<String>,
        multipart: bool,
        /// The member of the zip `from` to write, by its index in the directory, rather than
        /// the zip.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member: Option<u64>,
        /// A member of a zip walked by ranges ([`Ask::StageMember`]): where it is, so it is
        /// staged again if the host lost it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ranged: Option<Box<RangedRef>>,
    },
    /// Write a manifest part, create-only. Answered `done`.
    Write { key: String, body: String },
    /// Write a run file. Answered `done`.
    Record {
        file: File,
        key: String,
        value: Value,
    },
}

impl Ask {
    /// Its name as a failure of it is counted (plan.md V0): [`Ask::name`], with `stage` and
    /// `put` of a part or more (`SINGLE_MAX`, as listed: as the host times them) as `stage_large` and `put_large`.
    pub fn timed_name(&self) -> &'static str {
        match self {
            Ask::Stage {
                member: None, size, ..
            } if *size >= SINGLE_MAX => "stage_large",
            Ask::Put {
                member: None, size, ..
            } if *size >= SINGLE_MAX => "put_large",
            other => other.name(),
        }
    }

    /// Whether it reads the source (its listing, an object, a zip by ranges from the source):
    /// what a throttle slows ([`Pace`]).
    pub fn reads_source(&self) -> bool {
        match self {
            Ask::List { .. } | Ask::Probe { .. } | Ask::StageMember { .. } => true,
            Ask::Stage { member, .. } => member.is_none(),
            Ask::Directory { zip, .. } => zip.blob.is_none(),
            _ => false,
        }
    }

    /// The key it is about, for a throttled wait's randomness.
    fn about(&self) -> &str {
        match self {
            Ask::List { prefix, .. } => prefix,
            Ask::Lookup { bucket, .. } | Ask::Probe { bucket, .. } => bucket,
            Ask::Stage { key, .. } | Ask::Head { key } | Ask::Write { key, .. } => key,
            Ask::Put { from, .. } | Ask::Open { from, .. } => from,
            Ask::Directory { zip, .. } | Ask::StageMember { zip, .. } => &zip.from,
            Ask::Record { key, .. } => key,
        }
    }

    /// Its name as the run's timings count it (`content.manifest::TIMED`): its effect's, or
    /// `stage_member` and `put_member` for a zip's member.
    pub fn name(&self) -> &'static str {
        match self {
            // A named key looked for is timed as the listing it stands for.
            Ask::List { .. } | Ask::Probe { .. } => "list",
            Ask::Lookup { .. } => "lookup",
            Ask::Stage { member: None, .. } => "stage",
            Ask::Stage {
                member: Some(_), ..
            } => "stage_member",
            // A walk by ranges is timed as the walk of a zip held whole is.
            Ask::Open { .. } | Ask::Directory { .. } => "open",
            Ask::StageMember { .. } => "stage_member",
            Ask::Head { .. } => "head",
            Ask::Put { member: None, .. } => "put",
            Ask::Put {
                member: Some(_), ..
            } => "put_member",
            Ask::Write { .. } => "write",
            Ask::Record { .. } => "record",
        }
    }
}

/// A member of a zip, by its index in the directory and its safe path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberRef {
    pub index: u64,
    pub path: String,
}

/// The zip a walk by ranges reads (plan.md X): the listed object `from`, held to `sha256`
/// and `size`, read from the stored blob `blob` when there is one (a zip stored already, or
/// one nested in another), else as the host staged it or from the source.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZipRef {
    pub from: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
}

/// Where a walk by ranges goes on in a zip's central directory: the next entry's offset and
/// index, the entries in all, and where the directory ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirAt {
    pub offset: u64,
    pub index: u64,
    pub count: u64,
    pub end: u64,
}

/// Where a member's bytes are in its zip: its method, CRC-32, local header and compressed
/// size, from its directory entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spot {
    pub method: u16,
    pub crc32: u32,
    pub offset: u64,
    pub compressed: u64,
}

impl Spot {
    /// The spot of a directory entry.
    pub fn of(e: &Located) -> Spot {
        Spot {
            method: e.method,
            crc32: e.crc32,
            offset: e.offset,
            compressed: e.raw.compressed,
        }
    }
}

/// A member of a zip walked by ranges, as a [`Ask::Put`] names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RangedRef {
    pub zip: ZipRef,
    pub chain: Vec<u64>,
    pub spot: Spot,
    pub path: String,
}

/// Every effect: the kit's common ones and the import's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Effect {
    Common(Common),
    Ask(Ask),
}

/// What the host answers to an [`Ask`] that reads. On the wire: `{"answer": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Answer {
    /// One page; `next` is the continuation token, none on the last page.
    Listed {
        objects: Vec<Object>,
        #[serde(default)]
        next: Option<String>,
    },
    /// The named keys found at the source ([`Ask::Probe`]); a key not found is left out.
    Probed {
        #[serde(default)]
        objects: Vec<Object>,
    },
    /// What the index holds of the keys asked, by key; a key it does not know is left out.
    Known {
        #[serde(default)]
        known: BTreeMap<String, Known>,
    },
    /// The staged object's bytes.
    Staged { metrics: Metrics },
    /// The destination's answer; none when nothing is at the key.
    Head {
        #[serde(default)]
        head: Option<Head>,
    },
    /// A zip's central directory, in order (`content.archive::zip::directory`): `hides` when
    /// a name repeats; `mimetype`, the first member's text when it is named so.
    Directory {
        #[serde(default)]
        entries: Vec<Raw>,
        #[serde(default)]
        hides: bool,
        #[serde(default)]
        mimetype: Option<String>,
    },
    /// A zip read by ranges, its whole directory seen once ([`Ask::Directory`] with no
    /// `at`): whether a name repeats, the first member's text when it is `mimetype`, what
    /// classifies it, and where its first page is (none for a zip of no entries).
    Summed {
        #[serde(default)]
        hides: bool,
        #[serde(default)]
        mimetype: Option<String>,
        #[serde(default)]
        signs: Signs,
        #[serde(default)]
        at: Option<DirAt>,
    },
    /// One page of a zip's directory read by ranges, and where the next is (none after the
    /// last).
    Page {
        #[serde(default)]
        entries: Vec<Located>,
        #[serde(default)]
        next: Option<DirAt>,
    },
    /// Effects of objects in the window ([`Phase::Window`]) that have ended, each with the
    /// effect it answers; those not here are still under way.
    Each {
        #[serde(default)]
        each: Vec<Answered>,
    },
}

/// One effect of an object in the window, and its outcome ([`Answer::Each`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Answered {
    pub ask: Ask,
    pub outcome: Outcome,
}

/// Every outcome: a common reply (`done`, `failed`) or an [`Answer`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Outcome {
    Reply(Reply),
    Answer(Answer),
}

/// What a run may still write, from its grant: none is no limit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Budget {
    pub writes: Option<u64>,
    pub bytes: Option<u64>,
}

/// What a run has written.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spent {
    pub writes: u64,
    pub bytes: u64,
}

/// Where the run is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Start,
    Starting,
    Listing,
    /// Looking for named keys at the source ([`Ask::Probe`], 0.5.6).
    Probing,
    LookingUp,
    Staging,
    Heading,
    Putting,
    /// Reading a zip's directory.
    Opening,
    /// Reading a zip's directory by ranges (plan.md X): once whole, then a page at a time.
    Paging,
    /// A zip's member: staged, its blob key asked, written.
    MemberStaging,
    MemberHeading,
    MemberPutting,
    /// Pausing before asking again.
    Retrying,
    Flushing,
    Reporting,
    Done,
    /// The objects in the window ([`Import::window`]) are asked for, each in its own phase.
    Window,
}

/// The object in hand.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Current {
    pub object: Object,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Metrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
    /// The key it is written to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// A zip the index holds that the job reopens (`reopen_kept_archives`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reopen: bool,
    /// The walk of its members, once it is a zip being opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub walk: Option<Walking>,
}

impl Current {
    /// An object taken, nothing known of it yet.
    fn of(object: Object) -> Current {
        Current {
            object,
            metrics: None,
            decision: None,
            key: None,
            reopen: false,
            walk: None,
        }
    }
}

/// An object in the window (plan.md V1): its own phase, the effect it waits on, and, once it
/// is decided, its lines, kept until every object before it is decided.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    /// The object; none only while it is stepped (as [`Import::current`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<Current>,
    #[serde(default)]
    pub phase: Phase,
    /// The effect it asked and waits on (or asks again after its pause).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<Effect>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attempt: u32,
    /// Throttled tries of its effect in a row ([`THROTTLE_TRIES`]), not counted in `attempt`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub throttles: u32,
    /// Paused after a failure: asked again at this time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at_ms: Option<i64>,
    /// Its lines, once decided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided: Option<Decided>,
    /// The last key listed after it and not taken by this run (another shard's, or outside
    /// the job): the checkpoint moves past it with this object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub then_after: Option<String>,
    /// Let go undecided (the write budget is spent): neither it nor any object after it is
    /// recorded, and a later run asks for them again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dropped: bool,
    /// Its member lines are to be given to the manifest before its effects are asked
    /// (plan.md X): once it is first in the window and nothing else is under way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spill: bool,
    /// Its effects (`asked`) are not yet with the host: asked once its lines are spilled.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ready: bool,
}

/// What an object in the window came to: its own line (none for an object let go of without
/// one) and its members' lines.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Decided {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<ManifestLine>,
    /// Its bytes were read (counted in `bytes_read`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub read: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<ManifestLine>,
}

impl Slot {
    fn new(current: Current) -> Slot {
        Slot {
            current: Some(current),
            phase: Phase::Staging,
            asked: Vec::new(),
            attempt: 0,
            throttles: 0,
            retry_at_ms: None,
            decided: None,
            then_after: None,
            dropped: false,
            spill: false,
            ready: false,
        }
    }

    /// Still to be decided: in hand.
    fn open(&self) -> bool {
        self.decided.is_none() && !self.dropped
    }

    /// Its effect is with the host.
    fn in_flight(&self) -> bool {
        self.open() && !self.asked.is_empty() && self.retry_at_ms.is_none() && !self.ready
    }

    /// Staged, and waiting for an object of the same bytes to be decided first.
    fn twin_waits(&self) -> bool {
        self.open()
            && self.asked.is_empty()
            && self.retry_at_ms.is_none()
            && !self.ready
            && self.phase == Phase::Staging
            && self.current.as_ref().is_some_and(|c| c.metrics.is_some())
    }
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_one(n: &u32) -> bool {
    *n == 1
}

/// What an object's step comes to: the one-object run and the window each go on from it.
enum Then {
    /// Ask these for the object in hand, in this phase.
    Ask(Phase, Vec<Effect>),
    /// Ask these again after a pause of `ms` (the window's retry).
    Pause(u64, Phase, Vec<Effect>),
    /// The object is decided.
    Decided(Object, Box<Decided>),
    /// Wait until an object of the same bytes in the window is decided.
    Twin,
    /// No object in hand.
    Nothing,
    /// The write budget is spent before its write.
    Spent,
    /// Ask these for the object in hand once its member lines are given to the manifest
    /// (plan.md X).
    Spill(Phase, Vec<Effect>),
}

/// An object listed, as the run takes it.
enum Take {
    /// Not this run's (another shard's, or past the job's keys).
    No(Object),
    /// Decided without reading it (unchanged, or too large).
    Decided(Object, ManifestLine),
    /// To be staged.
    Stage(Current, Box<Ask>),
}

/// A zip's walk ([`pigeon_content_archive::plan`]) in progress: the members still to do, the
/// lines of those done, and the member in hand. The zip's own line is written after them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Walking {
    /// Flags for the zip's own line.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<Flag>,
    /// A document or package format, kept whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<NotOpened>,
    #[serde(skip_serializing_if = "VecDeque::is_empty")]
    pub todo: VecDeque<pigeon_content_archive::Member>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<ManifestLine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member: Option<InHand>,
    /// The proof it was opened completely, when its own bytes are not kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extracted: Option<Extracted>,
    /// A walk by ranges (plan.md X): the zip it reads and where its directory goes on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paged: Option<Paged>,
    /// Zips nested in it being walked by ranges from their stored blobs, innermost last: the
    /// member in hand is the innermost's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nested: Vec<Nested>,
    /// The inflated bytes its walks by ranges may admit, the zips nested in it included.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget: Option<pigeon_content_archive::Budget>,
    /// Its member lines already given to the manifest (plan.md X).
    #[serde(skip_serializing_if = "is_zero64")]
    pub spilled: u64,
    /// Its direct members' lines so far, for the proof once some are spilled.
    #[serde(skip_serializing_if = "Proof::is_empty")]
    pub proof: Proof,
}

/// A walk by ranges of one zip (plan.md X).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Paged {
    pub zip: ZipRef,
    /// The page of its directory to read next; none once it is read, or the walk stopped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<DirAt>,
    /// Where the members to read of the page in hand are, by index.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub spots: BTreeMap<u64, Spot>,
}

/// A zip nested in the one in hand, walked by ranges from its stored blob (plan.md X).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Nested {
    /// Its entry in the zip around it.
    pub entry: Entry,
    /// Its line as a member, written once its walk ends, with its walk's flags.
    pub line: ManifestLine,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<Flag>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<NotOpened>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub todo: VecDeque<pigeon_content_archive::Member>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<InHand>,
    #[serde(default)]
    pub paged: Paged,
}

/// A zip's direct members decided so far (plan.md X): the proof [`complete`] gives, kept as
/// they are decided, so it holds when their lines are spilled.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Proof {
    pub members: u64,
    pub member_bytes: u64,
    /// A direct member is not held.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub broken: bool,
}

impl Proof {
    fn is_empty(&self) -> bool {
        *self == Proof::default()
    }
}

fn is_zero64(n: &u64) -> bool {
    *n == 0
}

impl Walking {
    /// The members still to do of the innermost zip.
    fn todo(&mut self) -> &mut VecDeque<pigeon_content_archive::Member> {
        match self.nested.last_mut() {
            Some(n) => &mut n.todo,
            None => &mut self.todo,
        }
    }

    /// The member in hand of the innermost zip.
    fn hand(&mut self) -> &mut Option<InHand> {
        match self.nested.last_mut() {
            Some(n) => &mut n.member,
            None => &mut self.member,
        }
    }

    /// The innermost zip's walk by ranges, if it is walked so.
    fn pages(&mut self) -> Option<&mut Paged> {
        match self.nested.last_mut() {
            Some(n) => Some(&mut n.paged),
            None => self.paged.as_mut(),
        }
    }

    /// The flags of the innermost zip's own line.
    fn flags_mut(&mut self) -> &mut Vec<Flag> {
        match self.nested.last_mut() {
            Some(n) => &mut n.flags,
            None => &mut self.flags,
        }
    }

    /// The place of member `index` of the innermost zip: the nested zips' indexes, then its.
    fn chain_of(&self, index: u64) -> Vec<u64> {
        self.nested
            .iter()
            .map(|n| n.entry.index)
            .chain(std::iter::once(index))
            .collect()
    }

    /// Keeps a member's line, counting a direct member's for the proof.
    fn push(&mut self, line: ManifestLine) {
        if line.member.as_ref().is_some_and(|m| m.chain.len() == 1) {
            self.proof.members += 1;
            self.proof.member_bytes += line.size;
            self.proof.broken |= !line.verdict.held();
        }
        self.lines.push(line);
    }
}

/// The member in hand.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InHand {
    pub entry: Entry,
    /// Where it is, for a member of a zip walked by ranges.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spot: Option<Spot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Metrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// How the run is ending.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct End {
    pub state: RunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub budget_spent: bool,
}

/// An import run's state (snapshot schema 4). Only `job` is needed to start one: the rest
/// defaults.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Import {
    pub job: JobSpec,
    pub budget: Budget,
    pub spent: Spent,
    pub phase: Phase,
    pub started_ms: i64,
    pub stop_at_ms: Option<i64>,
    /// The run this one continues.
    pub continues: Option<String>,
    /// The checkpoint at the end of the last part written.
    pub settled: Checkpoint,
    /// The last listing key finished.
    pub after: Option<String>,
    pub tally: Tally,
    /// Lines of finished objects not yet in a part.
    pub open: Vec<ManifestLine>,
    pub page: VecDeque<Object>,
    pub token: Option<String>,
    pub listed_all: bool,
    pub known: BTreeMap<String, Known>,
    /// A missing scan's lookups of the page so far in its job's `seen_in` (0.5.7): 0 while
    /// at the source. Left out while 0.
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub seen_at: usize,
    /// The object in hand, one at a time (a [`Import::width`] of 1, and a run recorded
    /// before 0.4.3: a resumed run finishes it so, then goes on with its window).
    pub current: Option<Current>,
    /// The objects in hand, in listing order, with a width over 1 (plan.md V1): left out
    /// while empty, so a run of one object at a time records as before.
    #[serde(skip_serializing_if = "VecDeque::is_empty")]
    pub window: VecDeque<Slot>,
    /// How many objects it holds undecided at once: set by the host ([`Import::set_width`]);
    /// 1 when none is set.
    #[serde(skip_serializing_if = "is_one")]
    pub width: u32,
    /// The largest zip held whole to be walked ([`Import::set_held_max`]); none is
    /// [`SINGLE_MAX`]. Set by the host, not recorded.
    #[serde(skip)]
    pub held_max: Option<u64>,
    /// The write budget ran out in the window: the run ends once nothing is under way.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub spent_out: bool,
    /// The milliseconds of its time since it started that any of its effects was under way,
    /// as the host measured them ([`Import::busy`]); none while the host measures none (its
    /// effects are then taken to have run one at a time).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub busy_ms: Option<u64>,
    /// SHA-256 values stored or confirmed in this run: at most [`SEEN_MAX`], so the snapshot
    /// stays small whatever the run's length.
    pub seen: BTreeSet<String>,
    pub attempt: u32,
    /// Throttled tries in a row of the effect in hand ([`THROTTLE_TRIES`]), not counted in
    /// `attempt`. Left out while 0.
    #[serde(skip_serializing_if = "is_zero")]
    pub throttles: u32,
    /// How the run slows itself while the source throttles it. Left out while idle.
    #[serde(skip_serializing_if = "Pace::is_idle")]
    pub pace: Pace,
    /// The phase and effects a retry asks again.
    pub retry: Option<(Phase, Vec<Effect>)>,
    /// The effects asked and not yet answered.
    pub asked: Vec<Effect>,
    pub ending: Option<End>,
    pub report: Option<Report>,
    /// The person asked it to stop ([`Import::stop_now`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stopping: bool,
    /// Where its time goes: each effect as the host measured it ([`Import::timed`]), and the
    /// objects over one part it decided. Its pace is filled in when it is shown
    /// ([`Import::timings_now`]). Empty, and left out, until something is measured.
    #[serde(skip_serializing_if = "Timings::is_empty")]
    pub timings: Timings,
    /// What a scan (`job.scan`, plan.md V0) has listed so far; none for a run that is not one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scan: Option<Scan>,
    /// The object in hand whose member lines are being given to the manifest before it is
    /// decided (plan.md X): its parts' checkpoints name it `inside`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inside: Option<Inside>,
    /// What the object in hand asks once its lines are written (one object at a time).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_flush: Option<(Phase, Vec<Effect>)>,
    /// A job's named keys not yet looked for at the source (0.5.6: [`Ask::Probe`], then
    /// looked up and read as a page). Left out while empty.
    #[serde(skip_serializing_if = "VecDeque::is_empty")]
    pub named: VecDeque<String>,
    /// Failures recorded since the last flush, written at the next as a failures part
    /// (0.5.6). Left out while empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub failing: Vec<Failure>,
    /// Missing keys found since the last flush, written at the next as a missing part
    /// (0.5.6). Left out while empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    /// The next failures and missing parts' number. Left out while 0.
    #[serde(skip_serializing_if = "is_zero64")]
    pub notes_seq: u64,
}

/// An object whose member lines are spilled before it is decided (plan.md X): its key, where
/// its lines start among the open lines, and the counters before them (the checkpoint's).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Inside {
    pub key: String,
    pub from: usize,
    pub counters: Counters,
}

impl Default for JobSpec {
    fn default() -> Self {
        serde_json::from_value(json!({
            "run": "", "space": "",
            "source": {"kind": "local", "account": "", "root": ""},
            "dest": {"endpoint": "", "bucket": ""}
        }))
        .unwrap_or_else(|_| unreachable!("a literal job"))
    }
}

impl Default for Import {
    fn default() -> Self {
        Import::new(JobSpec::default(), Budget::default())
    }
}

impl Import {
    /// A run of `job` within `budget`.
    pub fn new(job: JobSpec, budget: Budget) -> Self {
        Import {
            job,
            budget,
            spent: Spent::default(),
            phase: Phase::Start,
            started_ms: 0,
            stop_at_ms: None,
            continues: None,
            settled: Checkpoint::default(),
            after: None,
            tally: Tally::default(),
            open: Vec::new(),
            page: VecDeque::new(),
            token: None,
            listed_all: false,
            known: BTreeMap::new(),
            seen_at: 0,
            current: None,
            window: VecDeque::new(),
            width: 1,
            held_max: None,
            spent_out: false,
            busy_ms: None,
            seen: BTreeSet::new(),
            attempt: 0,
            throttles: 0,
            pace: Pace::default(),
            retry: None,
            asked: Vec::new(),
            ending: None,
            report: None,
            stopping: false,
            timings: Timings::default(),
            scan: None,
            inside: None,
            after_flush: None,
            named: VecDeque::new(),
            failing: Vec::new(),
            missing: Vec::new(),
            notes_seq: 0,
        }
    }

    /// The host's measure of one effect it did for this run (plan.md T0): `effect` by its
    /// name ([`Ask::name`]), `ms` by the host's clock, and its bytes (read from the source for
    /// `list` and `stage`, written for `put`, `write` and `record`). Kept in the snapshot, so
    /// it adds up across slices, and in `status.json` and `report.json`. A host that measures
    /// nothing runs as before.
    pub fn timed(&mut self, effect: &str, ms: u64, bytes: u64) {
        self.timings.add(effect, ms, bytes);
    }

    /// The host's measure of an alarm that stepped this run (plan.md V0): the most bytes its
    /// runs held at once and the subrequests it had made. The run keeps the most of each.
    pub fn alarm(&mut self, peak_bytes: u64, subrequests: u64) {
        self.timings.alarm(peak_bytes, subrequests);
    }

    /// The host had any of the run's effects under way for `ms` more (plan.md V1: effects that
    /// overlap count once), so its idle time is its wall time less that. A host that measures
    /// sets [`Import::busy_ms`] to `Some(0)` for a run it starts, and calls this with 0 as it
    /// takes a run in hand, before any effect of it is timed: for a run recorded by a host
    /// that measured none, the measure then starts from the effect time so far (one at a time).
    pub fn busy(&mut self, ms: u64) {
        let so_far = self.busy_ms.unwrap_or_else(|| self.timings.session_ms());
        self.busy_ms = Some(so_far.saturating_add(ms));
    }

    /// The run's timings now, with its pace: objects decided and bytes read, and a second
    /// since it started (this session's, as `status.json`'s `read_rate`), and its wall and
    /// idle time (plan.md V0: with the runs it continues; idle as [`Import::busy`] says).
    pub fn timings_now(&self, env: &Env) -> Timings {
        let c = &self.tally.counters;
        let (listed, _, read) = self.tally.base;
        let elapsed = env.now_ms.saturating_sub(self.started_ms);
        let at = self
            .timings
            .at(u64::try_from(elapsed).unwrap_or(0), self.busy_ms);
        Timings {
            objects: c.listed,
            bytes_read: c.bytes_read,
            bytes: c.listed_bytes,
            objects_per_s: steady(rate(c.listed.saturating_sub(listed), elapsed)),
            bytes_per_s: steady(rate(c.bytes_read.saturating_sub(read), elapsed)),
            pace_ms: self.pace.ms,
            ..at
        }
    }

    /// The run's progress now: the objects decided so far (each listed object once its line
    /// is recorded; for a scan, each listed), labelled with the time.
    pub fn progress(&self, env: &Env) -> Progress {
        Progress {
            unit: "objects".into(),
            done: self
                .scan
                .as_ref()
                .map_or(self.tally.counters.listed, |s| s.objects),
            total: None,
            label: pigeon_kit::env::format_time(env.now_ms),
        }
    }

    /// [`Import::timings_now`] as a run file holds it; none while nothing is measured.
    fn timings_value(&self, env: &Env) -> Option<Value> {
        let t = self.timings_now(env);
        (!t.is_empty()).then(|| json!(t))
    }

    /// Sets how many objects the run holds undecided at once (plan.md V1; 0 is 1). Set by the
    /// host each time it steps the run; a run with objects in hand finishes them, then fills
    /// its window to the new width.
    pub fn set_width(&mut self, width: u32) {
        self.width = width.max(1);
    }

    /// Sets the largest zip it asks the host to hold whole ([`Ask::Open`]): a larger one is
    /// walked by ranges (plan.md X). [`SINGLE_MAX`] unless a host with less to spare sets
    /// less; the lines are the same either way.
    pub fn set_held_max(&mut self, size: u64) {
        self.held_max = Some(size.min(SINGLE_MAX));
    }

    /// Whether the effects it asks now are its window's ([`Phase::Window`]): the host answers
    /// each as it ends, by [`Answer::Each`], and may start the next ones before the others end.
    pub fn in_window(&self) -> bool {
        self.phase == Phase::Window
    }

    /// The source keys of the objects in hand: what the host may hold for the run (its
    /// staged bytes, a zip it walks), and nothing else.
    pub fn holding(&self) -> BTreeSet<String> {
        self.current
            .iter()
            .chain(
                self.window
                    .iter()
                    .filter(|s| s.open())
                    .filter_map(|s| s.current.as_ref()),
            )
            .map(|c| c.object.key.clone())
            .collect()
    }

    /// Stops the run after the object in hand, as reaching `stop_at_ms` does: the part and
    /// checkpoint are written, then the status and report say `stopped`, and a later run
    /// continues after the last finished key. Nothing is undone and nothing more is written
    /// than the object in hand. A run already ending is left as it is.
    pub fn stop_now(&mut self) {
        if self.ending.is_none() && self.phase != Phase::Done {
            self.stopping = true;
        }
    }

    /// The host found a manifest part it was asked to write already there, with the same
    /// source keys in the same order (0.13.3): the part an earlier try wrote before its
    /// isolate was lost, and so before this run's snapshot. That part's lines are the run's:
    /// its counters (and report lists) are corrected from `wrote`, the lines it decided again,
    /// to `there`, as if it had decided those, and their bytes are seen.
    pub fn part_there(&mut self, wrote: &[ManifestLine], there: &[ManifestLine]) {
        let counted = |lines: &[ManifestLine]| {
            let mut t = Tally::default();
            for l in lines {
                t.record(l, l.flags.contains(&Flag::NotOpened), false);
                if was_read(l) {
                    t.counters.bytes_read += l.size;
                }
            }
            serde_json::to_value(&t.counters).unwrap_or(Value::Null)
        };
        let (less, more) = (counted(wrote), counted(there));
        let mut now = serde_json::to_value(&self.tally.counters).unwrap_or(Value::Null);
        if let (Some(now), Some(less), Some(more)) =
            (now.as_object_mut(), less.as_object(), more.as_object())
        {
            for (k, v) in now.iter_mut() {
                let n = |m: &serde_json::Map<String, Value>| {
                    m.get(k).and_then(Value::as_u64).unwrap_or(0)
                };
                if let Some(x) = v.as_u64() {
                    *v = json!(x.saturating_sub(n(less)).saturating_add(n(more)));
                }
            }
        }
        if let Ok(c) = serde_json::from_value(now) {
            self.tally.counters = c;
        }
        let keys: BTreeSet<&str> = wrote.iter().map(|l| l.origin.key.as_str()).collect();
        let t = &mut self.tally;
        for list in [&mut t.conflicts, &mut t.failures, &mut t.too_large] {
            list.retain(|l| !keys.contains(l.origin.key.as_str()));
        }
        for l in there {
            match l.verdict {
                Verdict::Conflict => self.tally.conflicts.push(l.clone()),
                Verdict::Failed => self.tally.failures.push(l.clone()),
                Verdict::Skipped if l.flags.contains(&Flag::TooLarge) => {
                    self.tally.too_large.push(l.clone());
                }
                _ => {}
            }
            self.remember(l);
        }
    }

    /// Whether it stops before the next object: asked to, or its time is up.
    fn stops(&self, env: &Env) -> bool {
        self.stopping || self.stop_at_ms.is_some_and(|s| env.now_ms >= s)
    }

    fn ask(&mut self, phase: Phase, effects: Vec<Effect>) -> Step<Effect, Report> {
        self.phase = phase;
        self.asked = effects.clone();
        Step::Do(effects)
    }

    fn account_bucket(&self) -> (String, String) {
        let (a, b) = self.job.source.account_bucket();
        (a.to_owned(), b.to_owned())
    }

    fn checkpoint_now(&self) -> Checkpoint {
        Checkpoint {
            seq: self.settled.seq,
            after_key: self.after.clone(),
            counters: self.tally.counters.clone(),
            inside: None,
        }
    }

    fn status(&self, env: &Env, state: RunState) -> Status {
        let c = &self.tally.counters;
        Status {
            run: self.job.run.clone(),
            state,
            dry_run: self.job.dry_run,
            counters: c.clone(),
            started_ms: self.started_ms,
            updated_ms: env.now_ms,
            read_rate: steady(rate(
                c.bytes_read.saturating_sub(self.tally.base.2),
                env.now_ms - self.started_ms,
            )),
            eta_s: None,
            last_error: self.ending.as_ref().and_then(|e| e.error.clone()),
            timings: self.timings_value(env),
            activity: None,
            log: Vec::new(),
        }
    }

    fn record(&self, file: File, value: Value) -> Effect {
        let run = &self.job.run;
        let key = match file {
            File::Job => job_key(run),
            File::Status => status_key(run),
            File::Checkpoint => checkpoint_key(run),
            File::Report => report_key(run),
            File::Failures => failures_key(run, self.notes_seq),
            File::Missing => missing_key(run, self.notes_seq),
        };
        Effect::Ask(Ask::Record { file, key, value })
    }

    fn start(&mut self, env: &Env) -> Step<Effect, Report> {
        self.started_ms = env.now_ms;
        let problems = self.job.check();
        if !problems.is_empty() {
            let codes: Vec<&str> = problems.codes();
            return self.end(
                env,
                RunState::Failed,
                Some(format!("the job is not well formed: {}", codes.join(", "))),
                false,
            );
        }
        if self.job.shard_count() > 1 {
            // A sharded job is approved whole and run as its shards (`JobSpec::shards`).
            return self.end(
                env,
                RunState::Failed,
                Some(format!(
                    "a job of {} shards runs as its shards, not whole",
                    self.job.shard_count()
                )),
                false,
            );
        }
        self.stop_at_ms = self.job.stop_at_ms(self.started_ms);
        self.after = self.job.start_after();
        if let Some(r) = &self.job.resume {
            self.continues = Some(r.run.clone());
            if self.after.is_some() {
                self.tally = Tally::resume(r.checkpoint.counters.clone(), DUP_CAP);
            }
        }
        self.settled = self.checkpoint_now();
        if let Some(keys) = &self.job.keys {
            // Named keys (0.5.6): each looked for at the source first ([`Ask::Probe`]), a
            // batch at a time, so its size and ETag are known before it is looked up or read.
            let after = self.after.clone();
            let shard = self.job.shard.clone();
            self.named = keys
                .iter()
                .filter(|k| after.as_deref().is_none_or(|a| k.as_str() > a))
                .filter(|k| {
                    shard
                        .as_ref()
                        .is_none_or(|s| crate::job::shard_of(k, s.count) == s.index)
                })
                .cloned()
                .collect();
        }
        let status = self.status(env, RunState::Running);
        let effects = vec![
            self.record(File::Job, json!(self.job)),
            self.record(File::Status, json!(status)),
        ];
        self.ask(Phase::Starting, effects)
    }

    fn started(&mut self, env: &Env) -> Step<Effect, Report> {
        self.attempt = 0;
        if self.stopping {
            return self.end(env, RunState::Stopped, None, false);
        }
        if self.listed_all {
            self.next(env)
        } else {
            self.list(env)
        }
    }

    fn list(&mut self, env: &Env) -> Step<Effect, Report> {
        if self.job.keys.is_some() {
            return self.probe(env);
        }
        let (account, bucket) = self.account_bucket();
        let list = Ask::List {
            account,
            bucket,
            prefix: self.job.source.prefix().to_owned(),
            after: if self.token.is_none() {
                self.after.clone()
            } else {
                None
            },
            token: self.token.clone(),
            max_keys: PAGE_KEYS,
        };
        let progress = Common::Progress(self.progress(env));
        self.ask(
            Phase::Listing,
            vec![Effect::Ask(list), Effect::Common(progress)],
        )
    }

    fn listed(
        &mut self,
        env: &Env,
        objects: Vec<Object>,
        next: Option<String>,
    ) -> Step<Effect, Report> {
        self.attempt = 0;
        self.listed_all = next.is_none();
        self.token = next;
        let after = self.after.clone();
        let mut page: Vec<Object> = objects
            .into_iter()
            .filter(|o| after.as_deref().is_none_or(|a| o.key.as_str() > a))
            .collect();
        page.sort_by(|a, b| a.key.cmp(&b.key));
        page.dedup_by(|a, b| a.key == b.key);
        if self.job.scan {
            return self.scanned(env, page);
        }
        if let Some(i) = page.iter().position(|o| self.job.past_last_key(&o.key)) {
            page.truncate(i + 1);
            self.listed_all = true;
        }
        self.page = page.into();
        self.lookup_or_next(env)
    }

    /// The next named keys looked for at the source (0.5.6); with none left, the run has
    /// taken every key it names.
    fn probe(&mut self, env: &Env) -> Step<Effect, Report> {
        if self.named.is_empty() {
            self.listed_all = true;
            return self.next(env);
        }
        let (account, bucket) = self.account_bucket();
        let keys: Vec<String> = self.named.iter().take(PROBE_KEYS).cloned().collect();
        let progress = Common::Progress(self.progress(env));
        self.ask(
            Phase::Probing,
            vec![
                Effect::Ask(Ask::Probe {
                    account,
                    bucket,
                    keys,
                }),
                Effect::Common(progress),
            ],
        )
    }

    /// Named keys found at the source: those found are the page, with their size and ETag,
    /// looked up and read as a listing's; those not are missing, counted and written to
    /// the run's missing parts, and not read.
    fn probed(
        &mut self,
        env: &Env,
        asked: &[Effect],
        objects: Vec<Object>,
    ) -> Step<Effect, Report> {
        self.attempt = 0;
        let found: BTreeMap<String, Object> =
            objects.into_iter().map(|o| (o.key.clone(), o)).collect();
        for k in probe_keys(asked) {
            if self.named.front() == Some(&k) {
                self.named.pop_front();
            }
            // A key named twice is found twice.
            match found.get(&k).cloned() {
                Some(o) => self.page.push_back(o),
                None => self.went_missing(&k, 0),
            }
        }
        self.lookup_or_next(env)
    }

    /// A key missing: at the source with no sighting (a missing scan), or named and not at
    /// the source.
    fn went_missing(&mut self, key: &str, size: u64) {
        let c = &mut self.tally.counters;
        c.missing += 1;
        c.missing_bytes = c.missing_bytes.saturating_add(size);
        self.missing.push(key.to_owned());
    }

    /// Named keys whose look at the source failed for good: each recorded `failed`, unread.
    fn probe_failed(
        &mut self,
        env: &Env,
        asked: &[Effect],
        problems: &Problems,
    ) -> Step<Effect, Report> {
        let error = problems
            .iter()
            .next()
            .map(|p| format!("{}: {}", p.code, p.message));
        for k in probe_keys(asked) {
            if self.named.front() == Some(&k) {
                self.named.pop_front();
            }
            let o = Object {
                key: k,
                size: 0,
                etag: String::new(),
                last_modified: String::new(),
            };
            let d = Decision {
                verdict: Verdict::Failed,
                reason: Reason::Error,
            };
            let line = self.line(env, &o, None, d, Vec::new(), None, error.clone());
            self.finish(&o, line, false);
        }
        self.lookup_or_next(env)
    }

    /// A missing scan's page (0.5.6), looked up: each key it takes counted, and those the
    /// index holds no sighting of missing; then a flush (its missing keys and checkpoint),
    /// and the next page, or the end.
    fn missing_page(&mut self, env: &Env) -> Step<Effect, Report> {
        let page = std::mem::take(&mut self.page);
        for o in &page {
            if !self.job.takes(&o.key, o.size) {
                continue;
            }
            let c = &mut self.tally.counters;
            c.listed += 1;
            c.listed_bytes = c.listed_bytes.saturating_add(o.size);
            if !self.known.contains_key(&o.key) {
                self.went_missing(&o.key, o.size);
            }
        }
        self.known.clear();
        if let Some(last) = page.back() {
            self.after = Some(last.key.clone());
        }
        if self.listed_all {
            return self.end(env, RunState::Done, None, false);
        }
        if self.stops(env) {
            return self.end(env, RunState::Stopped, None, false);
        }
        self.flush(env)
    }

    /// A page looked up: a missing scan's counted, any other's objects taken.
    fn looked_up(&mut self, env: &Env) -> Step<Effect, Report> {
        if self.job.missing {
            self.missing_page(env)
        } else {
            self.next(env)
        }
    }

    /// A scan's page (plan.md V0): each object counted, nothing looked up or read; then the
    /// next page, or the end.
    fn scanned(&mut self, env: &Env, page: Vec<Object>) -> Step<Effect, Report> {
        let prefix = self.job.source.prefix().to_owned();
        let scan = self.scan.get_or_insert_with(Scan::default);
        for o in &page {
            scan.add(&o.key, &prefix, o.size, o.size > SINGLE_MAX);
        }
        if let Some(last) = page.last() {
            self.after = Some(last.key.clone());
        }
        if self.listed_all {
            return self.end(env, RunState::Done, None, false);
        }
        if self.stops(env) {
            return self.end(env, RunState::Stopped, None, false);
        }
        self.list(env)
    }

    /// A missing scan's next lookup in its job's `seen_in` (0.5.7), of the page's keys taken
    /// and not yet known: none once every bucket is asked or every key is known.
    fn look_in_seen(&mut self, _env: &Env) -> Option<Step<Effect, Report>> {
        if !self.job.missing {
            return None;
        }
        let at = self.job.seen_in.get(self.seen_at)?.clone();
        self.seen_at += 1;
        let keys: Vec<String> = self
            .page
            .iter()
            .filter(|o| self.job.takes(&o.key, o.size) && !self.known.contains_key(&o.key))
            .map(|o| o.key.clone())
            .collect();
        if keys.is_empty() {
            return None;
        }
        Some(self.ask(
            Phase::LookingUp,
            vec![Effect::Ask(Ask::Lookup {
                account: at.account,
                bucket: at.bucket,
                keys,
            })],
        ))
    }

    fn lookup_or_next(&mut self, env: &Env) -> Step<Effect, Report> {
        self.known.clear();
        self.seen_at = 0;
        let keys: Vec<String> = self
            .page
            .iter()
            .filter(|o| self.job.takes(&o.key, o.size))
            .map(|o| o.key.clone())
            .collect();
        if (self.job.revalidate && !self.job.missing) || keys.is_empty() {
            return self.looked_up(env);
        }
        let (account, bucket) = self.account_bucket();
        self.ask(
            Phase::LookingUp,
            vec![Effect::Ask(Ask::Lookup {
                account,
                bucket,
                keys,
            })],
        )
    }

    fn origin(&self, o: &Object) -> Origin {
        let (account, bucket) = self.account_bucket();
        Origin {
            account,
            bucket,
            key: o.key.clone(),
            etag: Some(o.etag.clone()).filter(|e| !e.is_empty()),
            listed_size: o.size,
            modified: Some(o.last_modified.clone()).filter(|m| !m.is_empty()),
            mail: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn line(
        &self,
        env: &Env,
        o: &Object,
        m: Option<&Metrics>,
        d: Decision,
        flags: Vec<Flag>,
        key: Option<String>,
        error: Option<String>,
    ) -> ManifestLine {
        let origin = self.origin(o);
        ManifestLine {
            id: line_id(&origin, &[]),
            origin,
            member: None,
            sha256: m.map(|m| m.sha256.clone()).unwrap_or_default(),
            blake3: m.and_then(|m| m.blake3.clone()).unwrap_or_default(),
            size: m.map_or(o.size, |m| m.size),
            mime: m.map_or_else(|| "application/octet-stream".to_owned(), |m| m.mime.clone()),
            kind: m.map_or(Kind::Other, |m| m.kind),
            norm_name: normalise(&o.key).0,
            simhash: m.and_then(|m| m.simhash.clone()),
            verdict: d.verdict,
            reason: d.reason,
            flags,
            hints: Vec::new(),
            r2_key: key,
            error,
            at_ms: env.now_ms,
            not_opened: None,
            transform: Vec::new(),
            extracted: None,
        }
    }

    /// Records a finished object's line.
    fn finish(&mut self, o: &Object, line: ManifestLine, read: bool) {
        let c = &mut self.tally.counters;
        let size = o.size.max(line.size);
        c.listed += 1;
        c.listed_bytes += size;
        if read {
            c.bytes_read += line.size;
        }
        if size > SINGLE_MAX {
            self.timings.large_objects += 1;
            self.timings.large_bytes = self.timings.large_bytes.saturating_add(size);
        }
        self.recorded(line);
        self.after = Some(o.key.clone());
    }

    /// Counts a line, remembers its SHA-256 as seen when the space holds it, and keeps it for
    /// the next part.
    fn recorded(&mut self, line: ManifestLine) {
        if line.verdict == Verdict::Failed {
            // Every failure, for the run's failures parts (0.5.6).
            self.failing.push(Failure::of(&line));
        }
        let not_opened = line.flags.contains(&Flag::NotOpened);
        self.tally.record(&line, not_opened, false);
        self.remember(&line);
        self.open.push(line);
    }

    /// Keeps the line's SHA-256 as seen in the run when the space holds its bytes now.
    fn remember(&mut self, line: &ManifestLine) {
        if line.verdict.held() && !line.sha256.is_empty() && line.verdict != Verdict::Unchanged {
            self.seen.insert(line.sha256.clone());
            while self.seen.len() > SEEN_MAX {
                self.seen.pop_first();
            }
        }
    }

    /// How an object listed is taken: not this run's, decided unread, or to be staged.
    fn take(&self, env: &Env, o: Object) -> Take {
        if !self.job.takes(&o.key, o.size) {
            return Take::No(o);
        }
        if self.job.skip_over.is_some_and(|max| o.size > max) {
            let d = Decision {
                verdict: Verdict::Skipped,
                reason: Reason::Flagged,
            };
            let line = self.line(env, &o, None, d, vec![Flag::TooLarge], None, None);
            return Take::Decided(o, line);
        }
        let known = self.known.get(&o.key).cloned();
        let reopen = known
            .as_ref()
            .is_some_and(|k| self.job.reopen_kept_archives.reopens(k));
        if let Some(k) = known.filter(|k| {
            !self.job.revalidate && unchanged(k, Some(o.etag.as_str()), o.size) && !reopen
        }) {
            let m = Metrics {
                size: k.size,
                sha256: k.sha256.clone(),
                blake3: k.blake3.clone(),
                simhash: None,
                mime: k.mime.clone(),
                kind: k.kind,
            };
            let d = Decision {
                verdict: Verdict::Unchanged,
                reason: Reason::SameSource,
            };
            let key = blob_key(&k.sha256).ok();
            let flags = pigeon_content_archive::Flag::parse_list(&k.flags.join(","));
            let line = self.line(env, &o, Some(&m), d, flags, key, None);
            return Take::Decided(o, line);
        }
        let stage = Ask::Stage {
            key: o.key.clone(),
            size: o.size,
            etag: Some(o.etag.clone()).filter(|e| !e.is_empty()),
            fingerprint: self.job.fingerprints,
            member: None,
        };
        let mut c = Current::of(o);
        c.reopen = reopen;
        Take::Stage(c, Box::new(stage))
    }

    /// The next object, one at a time; with a width over 1 (or objects in the window), the
    /// window's ([`Import::fill`]).
    fn next(&mut self, env: &Env) -> Step<Effect, Report> {
        if self.width > 1 || !self.window.is_empty() {
            return self.fill(env, Vec::new());
        }
        loop {
            if self.open.len() >= PART_LINES {
                return self.flush(env);
            }
            if self.stops(env) {
                return self.end(env, RunState::Stopped, None, false);
            }
            let Some(o) = self.page.pop_front() else {
                if self.listed_all {
                    return self.end(env, RunState::Done, None, false);
                }
                if !self.open.is_empty() && self.job.keys.is_none() {
                    return self.flush(env);
                }
                return self.list(env);
            };
            match self.take(env, o) {
                Take::No(o) => self.after = Some(o.key),
                Take::Decided(o, line) => self.finish(&o, line, false),
                Take::Stage(c, stage) => {
                    self.current = Some(c);
                    if let Some(at) = self.pace.holds(env.now_ms) {
                        // Slowed by throttles: its stage is asked once the pace lets it.
                        let ms = u64::try_from(at.saturating_sub(env.now_ms)).unwrap_or(0);
                        self.pace.went(at);
                        self.retry = Some((Phase::Staging, vec![Effect::Ask(*stage)]));
                        return self
                            .ask(Phase::Retrying, vec![Effect::Common(Common::Sleep { ms })]);
                    }
                    self.pace.went(env.now_ms);
                    return self.ask(Phase::Staging, vec![Effect::Ask(*stage)]);
                }
            }
        }
    }

    /// One object at a time: what its step comes to.
    fn drive(&mut self, env: &Env, then: Then) -> Step<Effect, Report> {
        match then {
            Then::Ask(phase, effects) => self.ask(phase, effects),
            // Only the window pauses an object or makes it wait for a twin: here neither
            // comes, and the object is asked again.
            Then::Pause(_, phase, effects) => self.ask(phase, effects),
            Then::Twin => self.next(env),
            Then::Decided(o, d) => {
                self.current = None;
                self.commit(&o, *d);
                self.next(env)
            }
            Then::Nothing => self.next(env),
            Then::Spent => self.out_of_budget(env),
            Then::Spill(phase, effects) => {
                self.spill();
                self.after_flush = Some((phase, effects));
                self.flush(env)
            }
        }
    }

    /// Gives the member lines of the object in hand to the open lines (plan.md X), before it
    /// is decided: counted now, and its parts' checkpoints name it `inside`, with the
    /// counters from before its first, so a run resumed there records it again whole.
    fn spill(&mut self) {
        let Some(c) = self.current.as_mut() else {
            return;
        };
        let key = c.object.key.clone();
        let Some(w) = c.walk.as_mut() else {
            return;
        };
        let lines = std::mem::take(&mut w.lines);
        w.spilled += lines.len() as u64;
        if self.inside.as_ref().is_none_or(|i| i.key != key) {
            self.inside = Some(Inside {
                key,
                from: self.open.len(),
                counters: self.tally.counters.clone(),
            });
        }
        for l in lines {
            self.recorded(l);
        }
    }

    /// Counts an object decided and gives its lines to the next part: its own, then its
    /// members'.
    fn commit(&mut self, o: &Object, d: Decided) {
        // An object whose member lines were spilled (plan.md X): the rest of them, then its
        // own, last.
        if self.inside.as_ref().is_some_and(|i| i.key == o.key) {
            for l in d.members {
                self.recorded(l);
            }
            match d.line {
                Some(line) => self.finish(o, line, d.read),
                None => self.after = Some(o.key.clone()),
            }
            self.inside = None;
            return;
        }
        match d.line {
            Some(line) => self.finish(o, line, d.read),
            None => self.after = Some(o.key.clone()),
        }
        for l in d.members {
            self.recorded(l);
        }
    }

    fn staged(&mut self, env: &Env, metrics: Metrics) -> Then {
        self.attempt = 0;
        let sha = metrics.sha256.clone();
        let Some(c) = self.current.as_mut() else {
            return Then::Nothing;
        };
        c.metrics = Some(metrics);
        if self.twin_in_hand(&sha) {
            return Then::Twin;
        }
        if self.seen.contains(&sha) {
            return self.decided(env, &Lookup::SeenInRun);
        }
        match blob_key(&sha) {
            Ok(key) => Then::Ask(Phase::Heading, vec![Effect::Ask(Ask::Head { key })]),
            Err(p) => self.failed_object(env, &p),
        }
    }

    /// Whether another object in the window has the bytes `sha256` and is on its way to a
    /// decision (not itself waiting for a twin).
    fn twin_in_hand(&self, sha256: &str) -> bool {
        self.window.iter().any(|s| {
            s.open()
                && !s.twin_waits()
                && s.current
                    .as_ref()
                    .and_then(|c| c.metrics.as_ref())
                    .is_some_and(|m| m.sha256 == sha256)
        })
    }

    fn decided(&mut self, env: &Env, lookup: &Lookup) -> Then {
        self.attempt = 0;
        let dry = self.job.dry_run;
        let run = self.job.run.clone();
        let max_depth = self.job.limits.max_depth;
        let Some(c) = self.current.as_mut() else {
            return Then::Nothing;
        };
        let Some(m) = c.metrics.clone() else {
            return Then::Nothing;
        };
        let d = decide(&m, lookup, dry);
        c.decision = Some(d);
        c.key = match (d.verdict, dry) {
            (Verdict::Conflict, false) => quarantine_key(&run, &m.sha256).ok(),
            _ => blob_key(&m.sha256).ok(),
        };
        let zip = m.mime == "application/zip";
        if zip && c.walk.is_none() && zip_fate(d.verdict, 0, max_depth, c.reopen).open {
            c.walk = Some(Walking::default());
            if m.size <= self.held_max.unwrap_or(SINGLE_MAX) {
                let open = Ask::Open {
                    from: c.object.key.clone(),
                    sha256: m.sha256.clone(),
                };
                return Then::Ask(Phase::Opening, vec![Effect::Ask(open)]);
            }
            // Larger than one part (plan.md X): walked by ranges, never held whole.
            return self.by_ranges();
        }
        self.write_or_settle(env)
    }

    /// Starts walking the zip in hand by ranges (plan.md X): from its stored blob when the
    /// space holds it already, else as the host staged it.
    fn by_ranges(&mut self) -> Then {
        let Some(c) = self.current.as_mut() else {
            return Then::Nothing;
        };
        let (Some(m), Some(d)) = (c.metrics.as_ref(), c.decision) else {
            return Then::Nothing;
        };
        let held = matches!(d.verdict, Verdict::Duplicate | Verdict::Unchanged);
        let zip = ZipRef {
            from: c.object.key.clone(),
            sha256: m.sha256.clone(),
            size: m.size,
            blob: c.key.clone().filter(|_| held),
        };
        let w = c.walk.get_or_insert_with(Walking::default);
        w.paged = Some(Paged {
            zip: zip.clone(),
            ..Paged::default()
        });
        Then::Ask(
            Phase::Paging,
            vec![Effect::Ask(Ask::Directory { zip, at: None })],
        )
    }

    /// Writes the object in hand when its decision says so (within the budget), then records
    /// it.
    fn write_or_settle(&mut self, env: &Env) -> Then {
        let dry = self.job.dry_run;
        let Some(c) = self.current.as_mut() else {
            return Then::Nothing;
        };
        let (Some(m), Some(d)) = (c.metrics.clone(), c.decision) else {
            return Then::Nothing;
        };
        let writes = !dry && matches!(d.verdict, Verdict::Upload | Verdict::Conflict);
        let Some(key) = c.key.clone().filter(|_| writes) else {
            return self.settle(env);
        };
        if self.over_budget(m.size) {
            return Then::Spent;
        }
        let Some(c) = self.current.as_ref() else {
            return Then::Nothing;
        };
        let put = Ask::Put {
            from: c.object.key.clone(),
            key,
            size: m.size,
            sha256: m.sha256.clone(),
            blake3: m.blake3.clone(),
            multipart: m.size > SINGLE_MAX,
            member: None,
            ranged: None,
        };
        Then::Ask(Phase::Putting, vec![Effect::Ask(put)])
    }

    /// Whether one more write of `size` bytes passes the budget, with the writes the window
    /// has under way.
    fn over_budget(&self, size: u64) -> bool {
        let (puts, put_bytes) = self
            .window
            .iter()
            .filter(|s| s.open())
            .flat_map(|s| s.asked.iter())
            .fold((0u64, 0u64), |(n, b), e| match e {
                Effect::Ask(Ask::Put { size, .. }) => (n + 1, b.saturating_add(*size)),
                _ => (n, b),
            });
        let over_writes = self
            .budget
            .writes
            .is_some_and(|w| self.spent.writes.saturating_add(puts).saturating_add(1) > w);
        let over_bytes = self.budget.bytes.is_some_and(|b| {
            self.spent
                .bytes
                .saturating_add(put_bytes)
                .saturating_add(size)
                > b
        });
        over_writes || over_bytes
    }

    /// The budget is spent: the object in hand is not finished (a zip's members written so
    /// far are let go: their blobs stay, and a later run finds them), so it is put back and
    /// the checkpoint stops before it.
    fn out_of_budget(&mut self, env: &Env) -> Step<Effect, Report> {
        if let Some(c) = self.current.take() {
            self.page.push_front(c.object);
        }
        self.end(env, RunState::Stopped, None, true)
    }

    /// The zip's directory: a document or package format is kept whole; any other is walked
    /// by [`pigeon_content_archive::plan`] under the job's limits.
    fn opened(
        &mut self,
        env: &Env,
        entries: Vec<Raw>,
        hides: bool,
        mimetype: Option<String>,
    ) -> Then {
        self.attempt = 0;
        let keep = self.job.keep_archives;
        let mut limits = self.job.limits.clone();
        limits.max_entries = limits.max_entries.min(MEMBERS_MAX);
        let Some(c) = self.current.as_mut() else {
            return Then::Nothing;
        };
        let size = c.metrics.as_ref().map_or(c.object.size, |m| m.size);
        let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
        let walk = c.walk.get_or_insert_with(Walking::default);
        if let Some(found) = classify(&c.object.key, &names, mimetype.as_deref()) {
            walk.flags = vec![Flag::NotOpened];
            walk.note = Some(NotOpened {
                reason: NotOpenedReason::DocumentContainer,
                format: found.container,
            });
            return self.walked(env);
        }
        // More members than the snapshot holds, or one that does not fit beside the zip: walked
        // by ranges instead (plan.md X), its lines given to the manifest as they are decided.
        let listed: Vec<Entry> = entries
            .iter()
            .enumerate()
            .map(|(i, r)| pigeon_content_archive::entry(i as u64, r))
            .collect();
        let files = listed.iter().filter(|e| !e.is_dir).count() as u64;
        if files > MEMBERS_MAX || over_scratch(size, &listed, ARCHIVE_SCRATCH) {
            return self.by_ranges();
        }
        let mut budget =
            pigeon_content_archive::Budget::new(limits.for_archive(size, ARCHIVE_SCRATCH));
        let plan =
            pigeon_content_archive::plan(size, &entries, ARCHIVE_SCRATCH, &mut budget, hides, keep);
        walk.flags = plan.flags;
        walk.todo = plan.members.into();
        self.next_member(env)
    }

    /// The next member of the zip in hand: one skipped is recorded unread; one to read is
    /// staged. With none left in the page in hand, the next page of a walk by ranges; with
    /// none left at all, the end of a nested zip's walk, or the zip itself. Once its lines
    /// reach [`SPILL_LINES`], what it asks next waits for them to be spilled (plan.md X).
    fn next_member(&mut self, env: &Env) -> Then {
        let then = self.next_member_now(env);
        let spill = self
            .current
            .as_ref()
            .and_then(|c| c.walk.as_ref())
            .is_some_and(|w| w.lines.len() >= SPILL_LINES);
        match then {
            Then::Ask(phase, effects) if spill => Then::Spill(phase, effects),
            other => other,
        }
    }

    fn next_member_now(&mut self, env: &Env) -> Then {
        loop {
            let fingerprint = self.job.fingerprints;
            let Some(c) = self.current.as_mut() else {
                return Then::Nothing;
            };
            let key = c.object.key.clone();
            let etag = Some(c.object.etag.clone()).filter(|e| !e.is_empty());
            let Some(w) = c.walk.as_mut() else {
                return self.write_or_settle(env);
            };
            let Some(member) = w.todo().pop_front() else {
                if let Some(p) = w.pages()
                    && let Some(at) = p.next
                {
                    let ask = Ask::Directory {
                        zip: p.zip.clone(),
                        at: Some(at),
                    };
                    return Then::Ask(Phase::Paging, vec![Effect::Ask(ask)]);
                }
                if !w.nested.is_empty() {
                    self.nested_done();
                    continue;
                }
                return self.walked(env);
            };
            match member {
                pigeon_content_archive::Member::Skip { entry, flag } => {
                    let d = Decision {
                        verdict: Verdict::Skipped,
                        reason: Reason::Flagged,
                    };
                    let line = self.member_line(env, &entry, None, d, vec![flag], None, None);
                    if let Some(w) = self.current.as_mut().and_then(|c| c.walk.as_mut()) {
                        w.push(line);
                    }
                }
                pigeon_content_archive::Member::Read { entry } => {
                    let chain = w.chain_of(entry.index);
                    let member = MemberRef {
                        index: entry.index,
                        path: entry.path.clone(),
                    };
                    let (stage, spot) = match w.pages() {
                        Some(p) => {
                            let Some(spot) = p.spots.remove(&entry.index) else {
                                // Never so: a page's member has its spot.
                                let d = Decision {
                                    verdict: Verdict::Skipped,
                                    reason: Reason::Flagged,
                                };
                                let flags = vec![Flag::Unreadable];
                                let line =
                                    self.member_line(env, &entry, None, d, flags, None, None);
                                if let Some(w) = self.current.as_mut().and_then(|c| c.walk.as_mut())
                                {
                                    w.push(line);
                                }
                                continue;
                            };
                            let ask = Ask::StageMember {
                                zip: p.zip.clone(),
                                member,
                                chain,
                                spot,
                                size: entry.declared_size,
                                fingerprint,
                            };
                            (ask, Some(spot))
                        }
                        None => {
                            let ask = Ask::Stage {
                                key,
                                size: entry.declared_size,
                                etag,
                                fingerprint,
                                member: Some(member),
                            };
                            (ask, None)
                        }
                    };
                    *w.hand() = Some(InHand {
                        entry,
                        spot,
                        metrics: None,
                        decision: None,
                        key: None,
                    });
                    return Then::Ask(Phase::MemberStaging, vec![Effect::Ask(stage)]);
                }
            }
        }
    }

    /// The innermost nested zip's walk is over: its line, with its walk's flags, is its
    /// zip's member.
    fn nested_done(&mut self) {
        let Some(w) = self.current.as_mut().and_then(|c| c.walk.as_mut()) else {
            return;
        };
        let Some(n) = w.nested.pop() else {
            return;
        };
        let mut line = n.line;
        for f in n.flags {
            if !line.flags.contains(&f) {
                line.flags.push(f);
            }
        }
        line.not_opened = n.note;
        w.push(line);
    }

    /// A zip read by ranges, its whole directory seen (plan.md X): a document or package
    /// format is kept whole; any other is walked a page at a time, under the job's limits
    /// and one budget for it and the zips nested in it.
    fn summed(
        &mut self,
        env: &Env,
        hides: bool,
        mimetype: Option<String>,
        signs: &Signs,
        at: Option<DirAt>,
    ) -> Then {
        self.attempt = 0;
        let keep = self.job.keep_archives;
        let limits = self.job.limits.clone();
        let Some(c) = self.current.as_mut() else {
            return Then::Nothing;
        };
        let size = c.metrics.as_ref().map_or(c.object.size, |m| m.size);
        let name = c.object.key.clone();
        let Some(w) = c.walk.as_mut() else {
            return self.write_or_settle(env);
        };
        let name = w.nested.last().map_or(name, |n| n.entry.path.clone());
        if let Some(found) = signs.classify(&name, mimetype.as_deref()) {
            let note = Some(NotOpened {
                reason: NotOpenedReason::DocumentContainer,
                format: found.container,
            });
            match w.nested.last_mut() {
                Some(n) => {
                    n.flags = vec![Flag::NotOpened];
                    n.note = note;
                }
                None => {
                    w.flags = vec![Flag::NotOpened];
                    w.note = note;
                }
            }
            if let Some(p) = w.pages() {
                p.next = None;
            }
            return self.next_member(env);
        }
        if hides && !keep {
            w.flags_mut().push(Flag::DuplicateNames);
        }
        w.budget.get_or_insert_with(|| {
            pigeon_content_archive::Budget::new(limits.for_archive(size, u64::MAX))
        });
        if let Some(p) = w.pages() {
            p.next = at;
        }
        self.next_member(env)
    }

    /// A page of the directory of the zip read by ranges: its entries planned under the
    /// walk's budget, from the index the page began at.
    fn paged(&mut self, env: &Env, entries: Vec<Located>, next: Option<DirAt>) -> Then {
        self.attempt = 0;
        let limits = self.job.limits.clone();
        let Some(c) = self.current.as_mut() else {
            return Then::Nothing;
        };
        let size = c.metrics.as_ref().map_or(c.object.size, |m| m.size);
        let Some(w) = c.walk.as_mut() else {
            return self.write_or_settle(env);
        };
        let mut budget = w.budget.take().unwrap_or_else(|| {
            pigeon_content_archive::Budget::new(limits.for_archive(size, u64::MAX))
        });
        let Some(p) = w.pages() else {
            w.budget = Some(budget);
            return self.next_member(env);
        };
        let first = p.next.map_or(0, |a| a.index);
        let raws: Vec<Raw> = entries.iter().map(|e| e.raw.clone()).collect();
        let (members, stop) = plan_page(first, &raws, &mut budget);
        p.spots = members
            .iter()
            .filter_map(|m| match m {
                pigeon_content_archive::Member::Read { entry } => {
                    let i = usize::try_from(entry.index.checked_sub(first)?).ok()?;
                    Some((entry.index, Spot::of(entries.get(i)?)))
                }
                pigeon_content_archive::Member::Skip { .. } => None,
            })
            .collect();
        p.next = if stop.is_some() { None } else { next };
        w.budget = Some(budget);
        w.todo().extend(members);
        if let Some(flag) = stop {
            w.flags_mut().push(flag);
        }
        self.next_member(env)
    }

    fn in_hand(&mut self) -> Option<&mut InHand> {
        self.current
            .as_mut()
            .and_then(|c| c.walk.as_mut())
            .and_then(|w| w.hand().as_mut())
    }

    /// The member in hand's place in a zip walked by ranges, for its put.
    fn ranged_ref(&self) -> Option<Box<RangedRef>> {
        let w = self.current.as_ref()?.walk.as_ref()?;
        let (paged, hand) = match w.nested.last() {
            Some(n) => (Some(&n.paged), n.member.as_ref()),
            None => (w.paged.as_ref(), w.member.as_ref()),
        };
        let (paged, hand) = (paged?, hand?);
        Some(Box::new(RangedRef {
            zip: paged.zip.clone(),
            chain: w.chain_of(hand.entry.index),
            spot: hand.spot?,
            path: hand.entry.path.clone(),
        }))
    }

    fn member_staged(&mut self, env: &Env, metrics: Metrics) -> Then {
        self.attempt = 0;
        let sha = metrics.sha256.clone();
        let Some(h) = self.in_hand() else {
            return self.next_member(env);
        };
        h.metrics = Some(metrics);
        if self.seen.contains(&sha) {
            return self.member_decided(env, &Lookup::SeenInRun);
        }
        match blob_key(&sha) {
            Ok(key) => Then::Ask(Phase::MemberHeading, vec![Effect::Ask(Ask::Head { key })]),
            Err(p) => self.member_failed(env, &p),
        }
    }

    fn member_decided(&mut self, env: &Env, lookup: &Lookup) -> Then {
        self.attempt = 0;
        let dry = self.job.dry_run;
        let run = self.job.run.clone();
        let Some(from) = self.current.as_ref().map(|c| c.object.key.clone()) else {
            return Then::Nothing;
        };
        let Some(h) = self.in_hand() else {
            return self.next_member(env);
        };
        let Some(m) = h.metrics.clone() else {
            return self.next_member(env);
        };
        let d = decide(&m, lookup, dry);
        h.decision = Some(d);
        let write = match (d.verdict, dry) {
            (Verdict::Upload, false) => blob_key(&m.sha256).ok(),
            (Verdict::Conflict, false) => quarantine_key(&run, &m.sha256).ok(),
            _ => None,
        };
        let Some(key) = write else {
            h.key = blob_key(&m.sha256).ok();
            return self.member_settle(env);
        };
        h.key = Some(key.clone());
        let index = h.entry.index;
        if self.over_budget(m.size) {
            return Then::Spent;
        }
        let put = Ask::Put {
            from,
            key,
            size: m.size,
            sha256: m.sha256.clone(),
            blake3: m.blake3.clone(),
            multipart: m.size > SINGLE_MAX,
            member: Some(index),
            ranged: self.ranged_ref(),
        };
        Then::Ask(Phase::MemberPutting, vec![Effect::Ask(put)])
    }

    fn member_put_done(&mut self, env: &Env) -> Then {
        self.attempt = 0;
        if let Some(size) = self
            .in_hand()
            .and_then(|h| h.metrics.as_ref())
            .map(|m| m.size)
        {
            self.spent.writes += 1;
            self.spent.bytes += size;
        }
        self.member_settle(env)
    }

    /// Records the member in hand as decided. A zip the space now holds (written, or held
    /// already) is walked by ranges from its blob (plan.md X), within the job's depth; any
    /// other archive, or a zip a dry run never stored, is kept whole, flagged `not_opened`
    /// (and `depth_limit` past the depth).
    fn member_settle(&mut self, env: &Env) -> Then {
        let dry = self.job.dry_run;
        let max_depth = self.job.limits.max_depth;
        let Some(c) = self.current.as_mut() else {
            return Then::Nothing;
        };
        let reopen = c.reopen;
        let from = c.object.key.clone();
        let Some(w) = c.walk.as_mut() else {
            return self.next_member(env);
        };
        let Some(h) = w.hand().take() else {
            return self.next_member(env);
        };
        let depth = w.chain_of(h.entry.index).len() as u32;
        let (Some(m), Some(d)) = (h.metrics.as_ref(), h.decision) else {
            return self.next_member(env);
        };
        let zip = m.mime == "application/zip";
        let mut flags = if zip || m.kind == Kind::Archive {
            vec![Flag::NotOpened]
        } else {
            Vec::new()
        };
        let mut nest = None;
        if zip {
            let f = zip_fate(d.verdict, depth, max_depth, reopen);
            let stored = !dry && matches!(d.verdict, Verdict::Upload | Verdict::Duplicate);
            if f.open && stored {
                flags.clear();
                nest = Some(ZipRef {
                    from,
                    sha256: m.sha256.clone(),
                    size: m.size,
                    blob: h.key.clone(),
                });
            } else if d.reason == Reason::SeenInRun && f.flags.is_empty() {
                // The same bytes were walked where this run first met them.
                flags.clear();
            } else {
                flags.extend(f.flags.into_iter().filter(|f| *f != Flag::NotOpened));
            }
        }
        let line = self.member_line(env, &h.entry, Some(m), d, flags, h.key.clone(), None);
        self.remember(&line);
        let Some(w) = self.current.as_mut().and_then(|c| c.walk.as_mut()) else {
            return Then::Nothing;
        };
        let Some(zip) = nest else {
            w.push(line);
            return self.next_member(env);
        };
        w.nested.push(Nested {
            entry: h.entry,
            line,
            flags: Vec::new(),
            note: None,
            todo: VecDeque::new(),
            member: None,
            paged: Paged {
                zip: zip.clone(),
                ..Paged::default()
            },
        });
        Then::Ask(
            Phase::Paging,
            vec![Effect::Ask(Ask::Directory { zip, at: None })],
        )
    }

    fn member_failed(&mut self, env: &Env, problems: &Problems) -> Then {
        self.attempt = 0;
        let Some(h) = self
            .current
            .as_mut()
            .and_then(|c| c.walk.as_mut())
            .and_then(|w| w.hand().take())
        else {
            return self.next_member(env);
        };
        let d = Decision {
            verdict: Verdict::Failed,
            reason: Reason::Error,
        };
        let error = problems
            .iter()
            .next()
            .map(|p| format!("{}: {}", p.code, p.message));
        let line = self.member_line(
            env,
            &h.entry,
            h.metrics.as_ref(),
            d,
            Vec::new(),
            None,
            error,
        );
        if let Some(w) = self.current.as_mut().and_then(|c| c.walk.as_mut()) {
            w.push(line);
        }
        self.next_member(env)
    }

    /// A member's line: the zip's origin, the member's place in it, and its decision.
    #[allow(clippy::too_many_arguments)]
    fn member_line(
        &self,
        env: &Env,
        entry: &Entry,
        m: Option<&Metrics>,
        d: Decision,
        flags: Vec<Flag>,
        key: Option<String>,
        error: Option<String>,
    ) -> ManifestLine {
        let Some(c) = self.current.as_ref() else {
            unreachable!("a member line is of the object in hand")
        };
        let nested = c.walk.as_ref().and_then(|w| w.nested.last());
        let parent = match nested {
            Some(n) => n.line.sha256.clone(),
            None => c
                .metrics
                .as_ref()
                .map(|m| m.sha256.clone())
                .unwrap_or_default(),
        };
        let mut line = self.line(env, &c.object, m, d, flags, key, error);
        let chain = c
            .walk
            .as_ref()
            .map_or_else(|| vec![entry.index], |w| w.chain_of(entry.index));
        line.id = line_id(&line.origin, &chain);
        line.norm_name = normalise(&entry.path).0;
        if m.is_none() {
            line.size = entry.declared_size;
            line.mime = "application/octet-stream".into();
            line.kind = Kind::Other;
        }
        line.member = Some(Member {
            parent_sha256: parent,
            path: entry.path.clone(),
            raw_name: entry.raw_name.clone(),
            index: entry.index,
            depth: chain.len() as u32,
            chain,
        });
        line
    }

    /// Every member done: when the run does not keep archives and the zip was opened
    /// completely with every member held, its own bytes are not written (`not_kept`, with the
    /// proof); otherwise it is written as any object is.
    fn walked(&mut self, env: &Env) -> Then {
        let keep = self.job.keep_archives;
        let max_depth = self.job.limits.max_depth;
        let Some(c) = self.current.as_ref() else {
            return Then::Nothing;
        };
        let (Some(m), Some(d), Some(w)) = (c.metrics.as_ref(), c.decision, c.walk.as_ref()) else {
            return self.write_or_settle(env);
        };
        let facts = Facts::of(m.kind, true);
        if w.note.is_none() && holds(keep, &facts, d.verdict, 0, max_depth, c.reopen) {
            let own = self.line(env, &c.object, Some(m), d, w.flags.clone(), None, None);
            let proof = if w.spilled == 0 {
                let lines: Vec<ManifestLine> = std::iter::once(own)
                    .chain(w.lines.iter().cloned())
                    .collect();
                complete(&lines, 0, c.reopen)
            } else {
                // Its lines given to the manifest (plan.md X): the proof kept as they were.
                (!own.flags.iter().any(|f| f.breaks()) && !w.proof.broken).then_some(Extracted {
                    members: w.proof.members,
                    member_bytes: w.proof.member_bytes,
                    reopened: c.reopen,
                })
            };
            if let Some(proof) = proof {
                if let Some(c) = self.current.as_mut() {
                    c.decision = Some(Decision {
                        verdict: Verdict::NotKept,
                        reason: Reason::Extracted,
                    });
                    if let Some(w) = c.walk.as_mut() {
                        w.extracted = Some(proof);
                    }
                }
                return self.settle(env);
            }
        }
        self.write_or_settle(env)
    }

    fn put_done(&mut self, env: &Env) -> Then {
        self.attempt = 0;
        if let Some(m) = self.current.as_ref().and_then(|c| c.metrics.as_ref()) {
            self.spent.writes += 1;
            self.spent.bytes += m.size;
        }
        self.settle(env)
    }

    /// The object in hand decided: its line, then its members'. A zip not walked carries why
    /// (`content.archive::fate`): another archive type is `not_opened`; a duplicate is not
    /// opened again. Any size is walked (plan.md X), so none is `over_spool`.
    fn settle(&mut self, env: &Env) -> Then {
        let max_depth = self.job.limits.max_depth;
        let Some(mut c) = self.current.take() else {
            return Then::Nothing;
        };
        let (Some(m), Some(d)) = (c.metrics.as_ref(), c.decision) else {
            return Then::Nothing;
        };
        let walk = c.walk.take();
        let (flags, note, extracted, members) = match walk {
            Some(w) => (w.flags, w.note, w.extracted, w.lines),
            None => {
                // A zip of any size is walked (plan.md X): one not walked was not to be
                // opened (held already), never too large to.
                let facts = Facts {
                    zip: m.mime == "application/zip",
                    container: None,
                    archive: m.kind == Kind::Archive,
                    over_spool: false,
                };
                let flags = fate(&facts, d.verdict, 0, max_depth, c.reopen).flags;
                (flags, None, None, Vec::new())
            }
        };
        let key = if d.verdict == Verdict::NotKept {
            None
        } else {
            c.key.clone()
        };
        let mut line = self.line(env, &c.object, Some(m), d, flags, key, None);
        line.not_opened = note;
        line.extracted = extracted;
        Then::Decided(
            c.object,
            Box::new(Decided {
                line: Some(line),
                read: true,
                members,
            }),
        )
    }

    fn failed_object(&mut self, env: &Env, problems: &Problems) -> Then {
        self.attempt = 0;
        let Some(c) = self.current.take() else {
            return Then::Nothing;
        };
        let d = Decision {
            verdict: Verdict::Failed,
            reason: Reason::Error,
        };
        let error = problems
            .iter()
            .next()
            .map(|p| format!("{}: {}", p.code, p.message));
        let line = self.line(
            env,
            &c.object,
            c.metrics.as_ref(),
            d,
            Vec::new(),
            None,
            error,
        );
        // A zip whose own write failed after its members: their lines stand, the nested zips'
        // own among them.
        let members = c
            .walk
            .map(|mut w| {
                while let Some(n) = w.nested.pop() {
                    w.lines.push(n.line);
                }
                w.lines
            })
            .unwrap_or_default();
        Then::Decided(
            c.object,
            Box::new(Decided {
                line: Some(line),
                read: c.metrics.is_some(),
                members,
            }),
        )
    }

    /// The object in hand's answer in its phase; none for an answer the phase does not
    /// expect.
    fn answered(&mut self, env: &Env, outcome: Outcome) -> Option<Then> {
        Some(match (self.phase, outcome) {
            (Phase::Staging, Outcome::Answer(Answer::Staged { metrics })) => {
                self.staged(env, metrics)
            }
            (Phase::Heading, Outcome::Answer(Answer::Head { head })) => {
                let lookup = head.map_or(Lookup::Absent, Lookup::Present);
                self.decided(env, &lookup)
            }
            (Phase::Putting, Outcome::Reply(Reply::Done)) => self.put_done(env),
            (
                Phase::Opening,
                Outcome::Answer(Answer::Directory {
                    entries,
                    hides,
                    mimetype,
                }),
            ) => self.opened(env, entries, hides, mimetype),
            (
                Phase::Paging,
                Outcome::Answer(Answer::Summed {
                    hides,
                    mimetype,
                    signs,
                    at,
                }),
            ) => self.summed(env, hides, mimetype, &signs, at),
            (Phase::Paging, Outcome::Answer(Answer::Page { entries, next })) => {
                self.paged(env, entries, next)
            }
            (Phase::MemberStaging, Outcome::Answer(Answer::Staged { metrics })) => {
                self.member_staged(env, metrics)
            }
            (Phase::MemberHeading, Outcome::Answer(Answer::Head { head })) => {
                let lookup = head.map_or(Lookup::Absent, Lookup::Present);
                self.member_decided(env, &lookup)
            }
            (Phase::MemberPutting, Outcome::Reply(Reply::Done)) => self.member_put_done(env),
            _ => return None,
        })
    }

    /// The object in hand's effect failed for good: what its phase does with it.
    fn object_failed(&mut self, env: &Env, problems: &Problems) -> Then {
        match self.phase {
            // A directory that does not read: the zip is kept whole, flagged.
            Phase::Opening => {
                if let Some(w) = self.current.as_mut().and_then(|c| c.walk.as_mut()) {
                    w.flags = vec![Flag::Unreadable];
                }
                self.walked(env)
            }
            // A zip read by ranges whose directory does not read (plan.md X): the walk
            // stops there, flagged; what it decided stands.
            Phase::Paging => {
                if let Some(w) = self.current.as_mut().and_then(|c| c.walk.as_mut()) {
                    w.todo().clear();
                    if let Some(p) = w.pages() {
                        p.next = None;
                    }
                    let flags = w.flags_mut();
                    if !flags.contains(&Flag::Unreadable) {
                        flags.push(Flag::Unreadable);
                    }
                }
                self.next_member(env)
            }
            Phase::MemberStaging | Phase::MemberHeading | Phase::MemberPutting => {
                self.member_failed(env, problems)
            }
            _ => self.failed_object(env, problems),
        }
    }

    /// The pause before asking again after a failure: the problems' own, or the backoff of
    /// this attempt.
    fn backoff(&self, problems: &Problems) -> u64 {
        let i = usize::try_from(self.attempt.saturating_sub(1)).unwrap_or(0);
        problems
            .iter()
            .filter_map(|p| match p.next {
                Some(Next::Retry { after_ms }) => Some(after_ms),
                _ => None,
            })
            .max()
            .unwrap_or(BACKOFF_MS[i.min(BACKOFF_MS.len() - 1)])
    }

    /// A failure that is a throttle (`buckets.s3.slow_down`): the run slows ([`Pace`]) and,
    /// while the effect has throttled tries left ([`THROTTLE_TRIES`]), answers the wait before
    /// it is asked again ([`throttle_wait`]), counted as a throttle and not as one of its
    /// [`ATTEMPTS`]. None for any other failure, and once the throttled tries are spent: the
    /// try then counts as an attempt, its throttles start again.
    fn throttle_pause(&mut self, env: &Env, asked: &[Effect], problems: &Problems) -> Option<u64> {
        let hint = pigeon_buckets_s3::throttled(problems)?;
        if for_a_person(problems) {
            return None;
        }
        self.pace.throttled();
        if self.throttles >= THROTTLE_TRIES {
            self.throttles = 0;
            return None;
        }
        self.throttles += 1;
        let ms = throttle_wait(env, &self.throttle_label(asked), self.throttles, hint);
        let codes: Vec<String> = problems.iter().map(|p| p.code.to_string()).collect();
        self.timings.throttle(codes.iter().map(String::as_str), ms);
        for p in problems.iter() {
            self.timings.note(p.code.as_str(), &p.message);
        }
        Some(ms)
    }

    /// The randomness label of a throttled wait: the effect's key and try, so objects
    /// throttled together wait apart.
    fn throttle_label(&self, asked: &[Effect]) -> String {
        let about = asked
            .iter()
            .find_map(|e| match e {
                Effect::Ask(a) => Some(a.about()),
                Effect::Common(_) => None,
            })
            .unwrap_or_default();
        format!(
            "buckets.hydrate.throttle:{about}:{}:{}",
            self.attempt, self.throttles
        )
    }

    /// The pause before asking again a failed try that counts: a throttle whose throttled
    /// tries are spent waits as its last one would; any other as [`Import::backoff`] says.
    fn pause_after(&self, env: &Env, asked: &[Effect], problems: &Problems) -> u64 {
        match pigeon_buckets_s3::throttled(problems) {
            Some(hint) => throttle_wait(env, &self.throttle_label(asked), THROTTLE_TRIES, hint),
            None => self.backoff(problems),
        }
    }

    /// An effect answered: a read of the source that succeeded eases the pace, and the
    /// effect's throttles start again.
    fn answered_ok(&mut self, asked: &[Effect]) {
        if asked.iter().any(|e| matches!(e, Effect::Ask(_))) {
            self.throttles = 0;
        }
        if asked
            .iter()
            .any(|e| matches!(e, Effect::Ask(a) if a.reads_source()))
        {
            self.pace.succeeded();
        }
    }

    /// Counts a failed try (plan.md V0) by the first effect asked, with its problems' codes:
    /// `retries` and the pause before it if it is asked again, `failed` if not. The same for
    /// the object in hand and a window's slot.
    fn count_failure(&mut self, asked: &[Effect], problems: &Problems, retried: bool, ms: u64) {
        let Some(name) = asked.iter().find_map(|e| match e {
            Effect::Ask(a) => Some(a.timed_name()),
            Effect::Common(_) => None,
        }) else {
            return;
        };
        let codes: Vec<String> = problems.iter().map(|p| p.code.to_string()).collect();
        self.timings.failure(
            name,
            codes.iter().map(String::as_str),
            retried,
            if retried { ms } else { 0 },
        );
        for p in problems.iter() {
            self.timings.note(p.code.as_str(), &p.message);
        }
    }

    // The window (plan.md V1).

    /// Whether an object of the window other than slot `i` has slot `i`'s bytes and is on its
    /// way to a decision (not itself waiting for a twin).
    fn twin_in_hand_besides(&self, i: usize) -> bool {
        let sha = |s: &Slot| {
            s.current
                .as_ref()
                .and_then(|c| c.metrics.as_ref())
                .map(|m| m.sha256.clone())
        };
        let Some(mine) = self.window.get(i).and_then(sha) else {
            return false;
        };
        self.window
            .iter()
            .enumerate()
            .any(|(j, s)| j != i && s.open() && !s.twin_waits() && sha(s).as_ref() == Some(&mine))
    }

    /// Steps the object of slot `i` with `outcome` (none: its twin is decided, so it goes on
    /// from its stage): its state is the run's object in hand while it is stepped. Answers the
    /// effects it asks now.
    fn step_slot(&mut self, env: &Env, i: usize, outcome: Option<Outcome>) -> Vec<Effect> {
        let Some(s) = self.window.get_mut(i) else {
            return Vec::new();
        };
        self.current = s.current.take();
        self.phase = s.phase;
        self.attempt = s.attempt;
        self.throttles = s.throttles;
        let asked = std::mem::take(&mut s.asked);
        let then = match outcome {
            // A twin decided: staged again, as answered.
            None => match self.current.as_ref().and_then(|c| c.metrics.clone()) {
                Some(m) => self.staged(env, m),
                None => Then::Nothing,
            },
            Some(Outcome::Reply(Reply::Failed { problems })) => {
                if let Some(ms) = self.throttle_pause(env, &asked, &problems) {
                    Then::Pause(ms, self.phase, asked)
                } else {
                    self.attempt += 1;
                    let retried = self.attempt < ATTEMPTS && !for_a_person(&problems);
                    let ms = self.pause_after(env, &asked, &problems);
                    self.count_failure(&asked, &problems, retried, ms);
                    if retried {
                        Then::Pause(ms, self.phase, asked)
                    } else {
                        self.attempt = 0;
                        self.throttles = 0;
                        self.object_failed(env, &problems)
                    }
                }
            }
            Some(o) => {
                self.answered_ok(&asked);
                self.answered(env, o)
                    .unwrap_or(Then::Ask(self.phase, asked))
            }
        };
        let current = self.current.take();
        let attempt = std::mem::take(&mut self.attempt);
        let throttles = std::mem::take(&mut self.throttles);
        self.phase = Phase::Window;
        // With the budget spent, the objects after the first let go are let go too; those
        // before it go on (to a decision that writes nothing, or to the same end).
        let spent_out = self.spent_out
            && self
                .window
                .iter()
                .position(|s| s.dropped)
                .is_some_and(|first| first < i);
        let Some(s) = self.window.get_mut(i) else {
            return Vec::new();
        };
        s.current = current;
        s.attempt = attempt;
        s.throttles = throttles;
        match then {
            Then::Ask(..) | Then::Pause(..) | Then::Twin | Then::Spill(..) if spent_out => {
                s.dropped = true;
            }
            Then::Ask(phase, effects) => {
                s.phase = phase;
                s.asked = effects.clone();
                return effects;
            }
            Then::Pause(ms, phase, effects) => {
                s.phase = phase;
                s.asked = effects;
                let ms = i64::try_from(ms).unwrap_or(i64::MAX);
                s.retry_at_ms = Some(env.now_ms.saturating_add(ms));
            }
            Then::Twin => {}
            Then::Decided(o, d) => {
                s.current = Some(Current::of(o));
                s.decided = Some(*d);
                if let Some(line) = s.decided.as_ref().and_then(|d| d.line.clone()) {
                    // Seen at once, so a twin waiting on it finds it.
                    self.remember(&line);
                }
            }
            Then::Nothing => s.decided = Some(Decided::default()),
            Then::Spent => {
                s.dropped = true;
                self.spent_out = true;
            }
            // Its effects wait until its lines are spilled (plan.md X), when it is first in
            // the window and nothing else is under way ([`Import::fill`]).
            Then::Spill(phase, effects) => {
                s.phase = phase;
                s.asked = effects;
                s.ready = true;
                s.spill = true;
            }
        }
        Vec::new()
    }

    /// The effects the window waits on, in listing order.
    fn outstanding(&self) -> Vec<Effect> {
        self.window
            .iter()
            .filter(|s| s.in_flight())
            .flat_map(|s| s.asked.iter().cloned())
            .collect()
    }

    /// Effects of the window answered: each given to the object that asked it, in listing
    /// order (so of two objects of the same bytes staged together, the first is decided first).
    fn windowed(&mut self, env: &Env, each: Vec<Answered>) -> Step<Effect, Report> {
        let mut found: Vec<(usize, Outcome)> = Vec::new();
        for a in each {
            let asked = Effect::Ask(a.ask);
            let Some(i) = self.window.iter().enumerate().position(|(i, s)| {
                s.in_flight() && s.asked.first() == Some(&asked) && !found.iter().any(|f| f.0 == i)
            }) else {
                continue;
            };
            found.push((i, a.outcome));
        }
        found.sort_by_key(|f| f.0);
        let mut fresh = Vec::new();
        for (i, outcome) in found {
            fresh.extend(self.step_slot(env, i, Some(outcome)));
        }
        self.fill(env, fresh)
    }

    /// Fills the window: records the objects decided at its front, asks again those whose
    /// pause is over and those a twin waited on, and takes objects from the page while fewer
    /// than [`Import::width`] are undecided. With nothing under way: a pause, or what one
    /// object at a time does between objects (a flush, a listing, the end).
    fn fill(&mut self, env: &Env, mut fresh: Vec<Effect>) -> Step<Effect, Report> {
        loop {
            while self.window.front().is_some_and(|s| s.decided.is_some()) {
                if let Some(s) = self.window.pop_front() {
                    if let (Some(c), Some(d)) = (s.current, s.decided) {
                        self.commit(&c.object, d);
                    }
                    if let Some(k) = s.then_after {
                        self.after = Some(k);
                    }
                }
            }
            // The first object's member lines, once nothing else is under way (plan.md X).
            if self.window.front().is_some_and(|s| s.open() && s.spill)
                && !self.window.iter().any(Slot::in_flight)
                && fresh.is_empty()
            {
                return self.spill_front(env);
            }
            for i in 0..self.window.len() {
                let s = &mut self.window[i];
                if s.open() && s.ready && !s.spill {
                    s.ready = false;
                    fresh.extend(s.asked.iter().cloned());
                    continue;
                }
                if s.open() && s.retry_at_ms.is_some_and(|at| at <= env.now_ms) {
                    s.retry_at_ms = None;
                    fresh.extend(s.asked.iter().cloned());
                    continue;
                }
                let waits = s.twin_waits();
                if waits && !self.twin_in_hand_besides(i) {
                    fresh.extend(self.step_slot(env, i, None));
                }
            }
            if self.window.front().is_some_and(|s| s.decided.is_some()) {
                continue;
            }
            while !self.spent_out
                && !self.stops(env)
                && !self.window.iter().any(|s| s.spill)
                && self.open.len() < PART_LINES
                && self.window.iter().filter(|s| s.open()).count()
                    < usize::try_from(self.width.max(1)).unwrap_or(usize::MAX)
            {
                // A key listed twice (a job's `keys`) waits for the first to be decided.
                let Some(o) = self
                    .page
                    .front()
                    .filter(|o| {
                        !self.window.iter().any(|s| {
                            s.open() && s.current.as_ref().is_some_and(|c| c.object.key == o.key)
                        })
                    })
                    .cloned()
                else {
                    break;
                };
                self.page.pop_front();
                let took = self.take(env, o);
                if let Take::Stage(c, _) = &took
                    && self.pace.holds(env.now_ms).is_some()
                {
                    // Slowed by throttles: the object waits its turn at the front.
                    self.page.push_front(c.object.clone());
                    break;
                }
                match took {
                    Take::No(o) => match self.window.back_mut() {
                        Some(last) => last.then_after = Some(o.key),
                        None => self.after = Some(o.key),
                    },
                    Take::Decided(o, line) => {
                        if self.window.is_empty() {
                            self.finish(&o, line, false);
                        } else {
                            let mut s = Slot::new(Current::of(o));
                            s.decided = Some(Decided {
                                line: Some(line),
                                read: false,
                                members: Vec::new(),
                            });
                            self.window.push_back(s);
                        }
                    }
                    Take::Stage(c, stage) => {
                        self.pace.went(env.now_ms);
                        let mut s = Slot::new(c);
                        s.asked = vec![Effect::Ask((*stage).clone())];
                        self.window.push_back(s);
                        fresh.push(Effect::Ask(*stage));
                    }
                }
            }
            if !fresh.is_empty() || self.window.iter().any(Slot::in_flight) {
                self.phase = Phase::Window;
                self.asked = Vec::new();
                return Step::Do(fresh);
            }
            // Waiting for a paused object, or for the pace to let the next one go.
            let paced = self
                .pace
                .holds(env.now_ms)
                .filter(|_| !self.page.is_empty() && !self.stops(env));
            if let Some(at) = self
                .window
                .iter()
                .filter(|s| s.open())
                .filter_map(|s| s.retry_at_ms)
                .chain(paced)
                .min()
                .filter(|_| !self.spent_out)
            {
                let ms = u64::try_from(at.saturating_sub(env.now_ms)).unwrap_or(0);
                self.retry = None;
                return self.ask(Phase::Retrying, vec![Effect::Common(Common::Sleep { ms })]);
            }
            if !self.spent_out && self.window.iter().any(Slot::open) {
                // Never so: every object in hand is under way, paused or waiting for a twin
                // under way. Ended, rather than recorded past objects not decided.
                self.window.clear();
                return self.end(
                    env,
                    RunState::Failed,
                    Some("objects were in hand with nothing asked for them".into()),
                    false,
                );
            }
            // Nothing under way and nothing to wait for: the objects still in hand are let go
            // (the budget is spent). Those decided after the first of them are asked again by
            // a later run.
            self.window.clear();
            if std::mem::take(&mut self.spent_out) {
                return self.end(env, RunState::Stopped, None, true);
            }
            if self.open.len() >= PART_LINES {
                return self.flush(env);
            }
            if self.stops(env) {
                return self.end(env, RunState::Stopped, None, false);
            }
            if self.page.is_empty() {
                if self.listed_all {
                    return self.end(env, RunState::Done, None, false);
                }
                // Named keys are looked for a batch at a time: their lines are written a
                // part at a time, not after each batch.
                if !self.open.is_empty() && self.job.keys.is_none() {
                    return self.flush(env);
                }
                return self.list(env);
            }
        }
    }

    /// Spills the member lines of the window's first object (plan.md X), which waits on
    /// them: they are written with the open lines, then its effects are asked.
    fn spill_front(&mut self, env: &Env) -> Step<Effect, Report> {
        let Some(s) = self.window.front_mut() else {
            return self.fill(env, Vec::new());
        };
        s.spill = false;
        self.current = s.current.take();
        self.spill();
        let current = self.current.take();
        if let Some(s) = self.window.front_mut() {
            s.current = current;
        }
        self.flush(env)
    }

    /// The parts of the open lines: up to the object whose lines are spilled, if one is
    /// (plan.md X), with the checkpoints of the last whole object naming it `inside`.
    fn parts_now(&self) -> (Vec<Part>, Checkpoint) {
        let now = self.checkpoint_now();
        match &self.inside {
            Some(i) => {
                let settled = Checkpoint {
                    seq: self.settled.seq,
                    after_key: self.after.clone(),
                    counters: i.counters.clone(),
                    inside: None,
                };
                let from = i.from.min(self.open.len());
                let parts = cut(&self.job.run, &self.open, from, &settled, None);
                let next = parts.last().map_or(settled, |p| p.checkpoint.clone());
                (parts, next)
            }
            None => {
                let parts = cut(&self.job.run, &self.open, self.open.len(), &now, Some(&now));
                let next = parts.last().map_or(now, |p| p.checkpoint.clone());
                (parts, next)
            }
        }
    }

    /// Writes the open lines as parts, then the checkpoint, and (unless the run is ending,
    /// when the report's status follows) the status.
    fn flush(&mut self, env: &Env) -> Step<Effect, Report> {
        let (parts, next) = self.parts_now();
        let mut effects: Vec<Effect> = parts
            .into_iter()
            .map(|p| {
                Effect::Ask(Ask::Write {
                    key: p.key,
                    body: p.body,
                })
            })
            .collect();
        // Every failure and missing key since the last flush, a part of each (0.5.6).
        if !self.failing.is_empty() {
            effects.push(self.record(File::Failures, json!(self.failing)));
        }
        if !self.missing.is_empty() {
            effects.push(self.record(File::Missing, json!(self.missing)));
        }
        effects.push(self.record(File::Checkpoint, json!(next)));
        if self.ending.is_none() {
            let status = self.status(env, RunState::Running);
            effects.push(self.record(File::Status, json!(status)));
        }
        effects.push(Effect::Common(Common::Checkpoint));
        // Progress at every flush (plan.md T0), as at every listing page.
        effects.push(Effect::Common(Common::Progress(self.progress(env))));
        self.ask(Phase::Flushing, effects)
    }

    fn flushed(&mut self, env: &Env) -> Step<Effect, Report> {
        self.attempt = 0;
        let (parts, next) = self.parts_now();
        self.settled = Checkpoint {
            seq: self.settled.seq + parts.len() as u64,
            ..next
        };
        self.open.clear();
        if !self.failing.is_empty() || !self.missing.is_empty() {
            self.failing.clear();
            self.missing.clear();
            self.notes_seq += 1;
        }
        if let Some(i) = self.inside.as_mut() {
            i.from = 0;
        }
        if self.ending.is_some() {
            return self.report(env);
        }
        // One object at a time: what it waited on its lines to ask (plan.md X).
        if let Some((phase, effects)) = self.after_flush.take() {
            return self.ask(phase, effects);
        }
        self.next(env)
    }

    fn end(
        &mut self,
        env: &Env,
        state: RunState,
        error: Option<String>,
        budget_spent: bool,
    ) -> Step<Effect, Report> {
        self.ending = Some(End {
            state,
            error,
            budget_spent,
        });
        if !self.open.is_empty() || !self.failing.is_empty() || !self.missing.is_empty() {
            return self.flush(env);
        }
        self.report(env)
    }

    fn report(&mut self, env: &Env) -> Step<Effect, Report> {
        let end = self.ending.clone().unwrap_or(End {
            state: RunState::Done,
            error: None,
            budget_spent: false,
        });
        let report = self.tally.report(&Ending {
            run: self.job.run.clone(),
            state: end.state,
            dry_run: self.job.dry_run,
            started_ms: self.started_ms,
            finished_ms: env.now_ms,
            continues: self.continues.clone(),
            budget_spent: end.budget_spent,
            error: end.error.clone(),
        });
        let mut report = report;
        report.files_per_s = steady(report.files_per_s);
        report.bytes_per_s = steady(report.bytes_per_s);
        report.timings = self.timings_value(env);
        report.scan = self.scan.clone();
        let status = self.status(env, end.state);
        self.report = Some(report.clone());
        let mut effects = vec![
            self.record(File::Status, json!(status)),
            self.record(File::Report, json!(report)),
        ];
        if self.phase == Phase::Start {
            // Refused at its start: the job is still recorded first.
            effects.insert(0, self.record(File::Job, json!(self.job)));
        }
        self.ask(Phase::Reporting, effects)
    }

    fn receipt(&self) -> Report {
        self.report.clone().unwrap_or_else(|| {
            self.tally.report(&Ending {
                run: self.job.run.clone(),
                state: RunState::Failed,
                dry_run: self.job.dry_run,
                started_ms: self.started_ms,
                finished_ms: self.started_ms,
                continues: self.continues.clone(),
                budget_spent: false,
                error: Some("the run ended without a report".into()),
            })
        })
    }

    /// A failed effect: asked again after a pause, up to [`ATTEMPTS`] tries; then what the
    /// phase does with a failure.
    fn failed(
        &mut self,
        env: &Env,
        asked: Vec<Effect>,
        problems: Problems,
    ) -> Step<Effect, Report> {
        if let Some(ms) = self.throttle_pause(env, &asked, &problems) {
            self.retry = Some((self.phase, asked));
            return self.ask(Phase::Retrying, vec![Effect::Common(Common::Sleep { ms })]);
        }
        self.attempt += 1;
        let retried = self.attempt < ATTEMPTS && !for_a_person(&problems);
        let ms = self.pause_after(env, &asked, &problems);
        self.count_failure(&asked, &problems, retried, ms);
        if retried {
            self.retry = Some((self.phase, asked));
            return self.ask(Phase::Retrying, vec![Effect::Common(Common::Sleep { ms })]);
        }
        self.attempt = 0;
        self.throttles = 0;
        let first = problems
            .iter()
            .next()
            .map(|p| format!("{}: {}", p.code, p.message))
            .unwrap_or_default();
        match self.phase {
            Phase::Staging
            | Phase::Heading
            | Phase::Putting
            | Phase::Opening
            | Phase::Paging
            | Phase::MemberStaging
            | Phase::MemberHeading
            | Phase::MemberPutting => {
                let then = self.object_failed(env, &problems);
                self.drive(env, then)
            }
            // A missing scan without its lookup would call every key missing: it ends.
            Phase::LookingUp if self.job.missing => self.end(
                env,
                RunState::Failed,
                Some(format!("the index could not be read ({first})")),
                false,
            ),
            Phase::LookingUp => self.next(env),
            Phase::Probing => self.probe_failed(env, &asked, &problems),
            // The job and status are for the person's eyes: the run goes on without them.
            Phase::Starting => self.started(env),
            Phase::Listing => self.end(
                env,
                RunState::Failed,
                Some(format!(
                    "{}: the source could not be listed ({first})",
                    codes::LIST
                )),
                false,
            ),
            Phase::Flushing => {
                // The parts were not written: the run ends at its last checkpoint.
                self.open.clear();
                self.ending = Some(End {
                    state: RunState::Failed,
                    error: Some(format!("the manifest could not be written ({first})")),
                    budget_spent: false,
                });
                self.report(env)
            }
            _ => {
                self.phase = Phase::Done;
                Step::Done(self.receipt())
            }
        }
    }
}

/// The named keys an [`Ask::Probe`] among `asked` looks for.
fn probe_keys(asked: &[Effect]) -> Vec<String> {
    asked
        .iter()
        .find_map(|e| match e {
            Effect::Ask(Ask::Probe { keys, .. }) => Some(keys.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Whether a line's object was read from the source (its bytes counted in `bytes_read`): it
/// was hashed, and not answered from the index.
fn was_read(l: &ManifestLine) -> bool {
    !l.sha256.is_empty() && !matches!(l.verdict, Verdict::Unchanged | Verdict::Skipped)
}

impl Machine for Import {
    type Effect = Effect;
    type Outcome = Outcome;
    type Receipt = Report;
    const SNAPSHOT_SCHEMA: u32 = 4;
    const RESUMES: SchemaRange = SchemaRange::new(2, 4);
    /// A run recorded before the rename (0.4 and earlier) resumes as this one's.
    const FORMERLY: &'static [&'static str] = &[crate::FORMER_NAME];

    fn declaration() -> Declaration {
        crate::declaration()
    }

    fn step(&mut self, env: &Env, outcome: Option<Outcome>) -> Step<Effect, Report> {
        let Some(outcome) = outcome else {
            if self.phase == Phase::Window {
                // Resumed: every effect the window waits on is asked again.
                let again = self.outstanding();
                if !again.is_empty() {
                    return Step::Do(again);
                }
                return self.fill(env, Vec::new());
            }
            if !self.asked.is_empty() {
                return Step::Do(self.asked.clone());
            }
            return match self.phase {
                Phase::Start => self.start(env),
                Phase::Done => Step::Done(self.receipt()),
                _ => Step::Wait,
            };
        };
        if self.phase == Phase::Window {
            let each = match outcome {
                Outcome::Answer(Answer::Each { each }) => each,
                // One answer alone answers the one effect under way.
                other => match self.outstanding().as_slice() {
                    [Effect::Ask(ask)] => vec![Answered {
                        ask: ask.clone(),
                        outcome: other,
                    }],
                    _ => Vec::new(),
                },
            };
            return self.windowed(env, each);
        }
        let asked = std::mem::take(&mut self.asked);
        if !matches!(outcome, Outcome::Reply(Reply::Failed { .. })) {
            self.answered_ok(&asked);
        }
        match (self.phase, outcome) {
            (Phase::Done, _) => Step::Done(self.receipt()),
            (_, Outcome::Reply(Reply::Failed { problems })) if !asked.is_empty() => {
                self.failed(env, asked, problems)
            }
            (Phase::Starting, Outcome::Reply(Reply::Done)) => self.started(env),
            (Phase::Listing, Outcome::Answer(Answer::Listed { objects, next })) => {
                self.listed(env, objects, next)
            }
            (Phase::Probing, Outcome::Answer(Answer::Probed { objects })) => {
                self.probed(env, &asked, objects)
            }
            (Phase::LookingUp, Outcome::Answer(Answer::Known { known })) => {
                self.attempt = 0;
                if self.seen_at == 0 {
                    self.known = known;
                } else {
                    self.known.extend(known);
                }
                if let Some(step) = self.look_in_seen(env) {
                    return step;
                }
                self.seen_at = 0;
                self.looked_up(env)
            }
            (Phase::Retrying, Outcome::Reply(Reply::Done)) => match self.retry.take() {
                Some((phase, effects)) => self.ask(phase, effects),
                None => self.next(env),
            },
            (Phase::Flushing, Outcome::Reply(Reply::Done)) => self.flushed(env),
            (Phase::Reporting, Outcome::Reply(Reply::Done)) => {
                self.phase = Phase::Done;
                Step::Done(self.receipt())
            }
            (_, outcome) => match self.answered(env, outcome) {
                Some(then) => self.drive(env, then),
                None => {
                    // An answer this point does not expect: ask again for what it waits on.
                    if asked.is_empty() {
                        Step::Wait
                    } else {
                        self.asked = asked.clone();
                        Step::Do(asked)
                    }
                }
            },
        }
    }

    fn save(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    fn load(state: Value) -> Result<Self, Problems> {
        serde_json::from_value(state).map_err(|e| {
            Problems::one(Problem::error(
                codes::STATE,
                format!("an import's state does not read: {e}"),
            ))
        })
    }

    /// Schema 2 to 3: the job's space was `instance`; it is `space`. Schema 3 to 4 (plan.md
    /// X): the walk by ranges, nested walks and spilled lines are new state that defaults, so
    /// a schema-3 run resumes as it was; the schema moves so a host that carries no walk by
    /// ranges refuses a run that may be in one.
    fn migrate(old: Snapshot) -> Result<Snapshot, Problems> {
        let mut s = old;
        match s.schema {
            2 => {
                if let Some(job) = s.state.get_mut("job").and_then(Value::as_object_mut)
                    && let Some(space) = job.remove("instance")
                {
                    job.insert("space".into(), space);
                }
                s.schema = 3;
            }
            3 => s.schema = 4,
            other => return Err(pigeon_kit::machine::no_migration(other)),
        }
        Ok(s)
    }
}

fn is_zero_usize(n: &usize) -> bool {
    *n == 0
}
