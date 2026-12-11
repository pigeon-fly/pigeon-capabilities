//! The `Importer`: `buckets.import`'s host in the Worker (plan.md B4), one Durable Object per
//! space, bound as `IMPORTER`. `runtime` binds it to workers-rs; everything here is written
//! against [`ports`] so it runs natively in tests.
//!
//! - **Where.** A run writes `blobs/`, `quarantine/` and `ingest/` (its files under
//!   `ingest/runs/<run>/`, large objects staged under [`STAGE`]) in the space's content
//!   bucket: its data bucket, `DATA`, unless the settings still name `[buckets] content`
//!   (plan.md B10). Those prefixes are apart from mail's `mail/` and the host's `_pigeon/`.
//!   Mail keeps its parts as blobs at the same address (`blobs/sha256/…`, with
//!   `x-amz-meta-sha256` and no BLAKE3), but under `mail/`, so an imported copy of a mail part
//!   is a blob of its own. A blob at the import's key with mail's metadata and the same bytes
//!   is a `duplicate`: `content::decide`'s rule 2 compares BLAKE3 only when both sides have one.
//! - **Orders.** `/start {run}` takes a run the console kept `queued`
//!   (`console::writes::import_start::Queued`), checks its job against the space's selection
//!   ([`Host::admit`]) and marks it `running`; `/stop {run}` marks it to stop after the object
//!   in hand (`Import::stop_now`). The alarm also takes every kept run that is `queued` or
//!   `stopping` ([`Host::pick_up`]): a lost order loses nothing.
//! - **Shards** (plan.md T4). A run approved with `shards = n` (its record at `run_key`) is
//!   split when it is taken ([`Host::take`]): its row is kept but never stepped (`RunRow::shards`),
//!   and `<run>-s0` … `<run>-s<n-1>` are kept at `shard_key` from `JobSpec::shards`, each
//!   admitted only as its approved parent's shard ([`Host::admit_shard`]: the parent's
//!   approval, and the job and budget its `shards()` gives for that index, never a shard field
//!   taken on trust), each its part of the approved bytes and writes and the full minutes. A
//!   stop of the parent stops every shard; its record is the shards' together (status,
//!   progress, timings, first error: [`Host::refresh`]) after each alarm that kept a shard's
//!   record, summed from the records that alarm wrote (the others read at once).
//!   One index (this object's SQLite) serves every shard, so `unchanged` and `duplicate` hold
//!   across them; two shards staging the same bytes at once may both decide `upload`: the
//!   second put finds the blob there (create-only, or a `HEAD` before a multipart one) with
//!   the same bytes and is done, so both lines say `upload` and one blob is kept (a multipart
//!   completion, which takes no condition, may write the same bytes again).
//! - **Slices.** The alarm steps its due runs together, at most [`together::AT_ONCE`], each
//!   for at most [`SLICE_MS`], the [`SLICE_EFFECTS`] batches shared between them, within one
//!   memory budget and one count of subrequests ([`together`]), then saves its snapshot (and at every
//!   `checkpoint` effect), and re-arms: at once while work remains, at a `sleep`'s end, or
//!   after [`SWEEP_MS`] to look for runs again. The run's record (`status`, `progress`,
//!   `timings`, `updated_ms`, `error`) is kept at once when its status changes (taken, ended,
//!   failed, idle) or it goes to sleep, and while it runs at its first slice and then every
//!   [`KEEP_SLICES`] slices or [`KEEP_MS`], whichever comes first (plan.md V5): two writes to
//!   the state bucket a run a slice, and a sharded run's sums, were a measured share of the
//!   time between effects. The snapshot, which a resume reads, is still saved every slice.
//!   A slice is never cut inside a batch: the batch's outcome is given to the machine first,
//!   so a resumed slice asks for its next effects, and asking again for a batch saved
//!   pending is safe because every write is idempotent (create-only, or the same bytes).
//! - **Resuming.** A run's snapshot is resumed by `decide_resume` within the selection's pin;
//!   one idle past `buckets.import::MAX_IDLE_MS` is kept `idle` until the owner starts it
//!   again.
//! - **Effects.** `list` (`buckets.s3`'s signed `ListObjectsV2`, sent by `fetch`), `lookup`
//!   (the index in SQLite), `stage` (read with ranged `GET`s, hashed with SHA-256 and BLAKE3:
//!   an object that fits the first, of [`SINGLE_MAX`], is kept in memory, and fingerprinted
//!   with SimHash when the job asks and it is a text; a larger one is streamed into a
//!   multipart upload at [`stage_key`] in the content bucket while it is hashed, in parts of
//!   [`part_size`] its size (8 MiB up to about 84 GB: plan.md V2), each part read while the
//!   one before it goes up; in a dry run, which never puts nor opens it, only read and
//!   hashed), `open` (a zip staged in
//!   memory kept at [`zip_slot`] with its directory, `content.archive::zip`), a member's
//!   `stage` (inflated from that zip and hashed), `head` (the content bucket's size and `sha256` and
//!   `blake3` metadata), `put` (create-only, `x-amz-meta-sha256` and
//!   `x-amz-meta-blake3` set, the bytes checked against the SHA-256; from the stage in
//!   parts, each read while the one before it goes up, hashed again on the way, completed
//!   only when they hash to it; verified by a `HEAD` after; the stage deleted), `write` (a manifest part, create-only; its lines that hold bytes update the
//!   index), `record` (a run file, replaced), `checkpoint`, `sleep` and `progress`. Retries
//!   are the machine's: a failure is answered `failed` with its problems.
//! - **Timings** (plan.md T0). Each of the import's own effects is measured by the host's
//!   clock ([`ports::Clock`]) and given to the run (`Import::timed`, by `Ask::name`) with its
//!   bytes: the answer read for `list`, the object read for `stage` (a member's inflated
//!   bytes for `stage_member`), the bytes written for `put`, `write` and `record`, none for
//!   the rest. Time spent inside an effect (a `put` reading its object again from the source
//!   after the isolate lost it) is that effect's. The run keeps them in its snapshot, so they
//!   add up across slices, and in `status.json` and its report; the run's record keeps them
//!   beside `progress` when it is kept ([`Host::keep`]), so a running run's figures are at
//!   most [`KEEP_SLICES`] slices or [`KEEP_MS`] old (about a minute at a slice of
//!   [`SLICE_MS`]), and an ended run's are its last. A run continuing another
//!   (`job.resume`) starts from that run's timings, read from its record, so a restart from a
//!   checkpoint adds up too.
//!   An object of a part or more is timed `stage_large` and `put_large`, apart from the small ones' round trips.
//!   At the end of each slice the run keeps the most bytes the alarm's runs held at once and
//!   the subrequests the alarm had made (`Import::alarm`, maxima), and its figures carry its
//!   wall and idle time (plan.md V0: what no effect took of its time since it started).
//! - **Scans** (plan.md V0). A job with `scan` is admitted as any start; the machine only asks
//!   `list` (and `record`), and the run's record keeps what it has found beside `progress`
//!   (`Queued::scan`, with its top-level prefixes: the shared read takes its counts alone).
//!
//! Limits that shape it (Cloudflare's, as of this writing; check them on a live Worker):
//! a Worker isolate has 128 MB of memory, so at most one object of up to 16 MiB is held per
//! run, or, for a larger one being staged or put, two of its parts (one going up while the
//! next is read: plan.md T3), 16 MiB for parts of 8 MiB ([`part_size`]: R2 takes at most
//! 10,000 parts of at least 5 MiB but the last, so larger only above about 84 GB); a
//! Durable Object alarm has 15 minutes of wall time
//! and by default 30 s of CPU (`limits.cpu_ms` raises it to 5 minutes), which a slice of
//! [`SLICE_MS`] stays well under, except that one `stage` or `put` is not cut: SHA-256 in
//! WebAssembly is roughly 100 to 300 MB/s, so an object of more than a few GB can pass the
//! CPU limit in one effect (deferred: a stage resumable across alarms); a SQLite value is at
//! most 2 MB, so a snapshot is kept in chunks; a statement binds at most 100 parameters, so
//! the index is read in batches of [`LOOKUP_BATCH`].

pub mod ports;
pub mod s3;
#[cfg(test)]
mod tests;
pub mod together;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use futures_util::future::join;
use pigeon_buckets::Keys;
use pigeon_buckets_import::{
    Answer, Ask, Effect, Import, JobSpec, MAX_IDLE_MS, Outcome, SourceSpec,
};
use pigeon_content::{Blake3, Kind, Known, Metrics, Verdict, simhash, sniff, valid_sha256};
use pigeon_content_archive::Directory;
use pigeon_content_manifest::{Report, RunState, Scan, Timings};
use pigeon_kit::machine::{Common, Offered, Progress, Reply, Resume, decide_resume};
use pigeon_kit::problem::Code;
use pigeon_kit::{Problem, Problems, Requirement, Run, Snapshot, Step};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::console::imports::Status;
use crate::console::writes::import_start::Queued;
use crate::console::writes::{RUNS, RunBudget, SHARDS, run_key, shard_key};
use crate::store::{Store, get_json, put_json, update};
use ports::{Clock, Content, Db, Fetch, RunRow};
use s3::S3;
use together::{Counted, Together};

pub use pigeon_buckets_import::SINGLE_MAX;

/// The smallest part a large object (one of [`SINGLE_MAX`] or more) is staged and put in
/// (plan.md V2): 8 MiB, over R2's 5 MiB minimum for every part but the last.
pub const PART_MIN: u64 = 8 << 20;
/// The most parts of a multipart upload (R2's, as S3's).
pub const PARTS_MAX: u64 = 10_000;
/// What a part size is rounded up to.
const PART_UNIT: u64 = 1 << 20;

/// The part size a large object of `size` bytes is staged and put in (plan.md V2):
/// `max(PART_MIN, ceil(size / PARTS_MAX))`, rounded up to a whole MiB. So 8 MiB up to
/// 10,000 × 8 MiB (about 84 GB), and larger only where the 10,000-part limit needs it.
/// Derived from the object's size alone, so a stage, its put and either again after an
/// isolate restart cut the same parts without keeping the size anywhere. A run holds two
/// parts of a large object at once (one read while one goes up), so admits `2 ×` this.
pub fn part_size(size: u64) -> u64 {
    size.div_ceil(PARTS_MAX)
        .max(PART_MIN)
        .div_ceil(PART_UNIT)
        .saturating_mul(PART_UNIT)
}

/// The longest an alarm steps runs, in wall time: well under the alarm's 15 minutes and,
/// with I/O waiting most of it, under its default 30 s of CPU.
pub const SLICE_MS: i64 = 20_000;
/// A running run's record is kept with its figures every this many slices
/// ([`Host::keep_slices`]), or after [`KEEP_MS`], whichever comes first; at once when its status
/// changes (plan.md V5).
pub const KEEP_SLICES: u32 = 3;
/// The longest a running run's record goes without its figures being kept.
pub const KEEP_MS: i64 = 60_000;
/// The most effect batches one alarm runs, whatever the time.
pub const SLICE_EFFECTS: usize = 2_000;
/// How long the alarm waits, with no run to step, before it looks for kept runs again.
pub const SWEEP_MS: i64 = 60 * 60 * 1000;
/// Where large objects are staged in the content bucket, by run.
pub const STAGE: &str = "ingest/stage/";
/// The longest piece of a snapshot in one SQLite value (2 MB at most).
pub const SNAPSHOT_CHUNK: usize = 1_000_000;
/// Source keys looked up in one statement (100 bound parameters at most).
pub const LOOKUP_BATCH: usize = 90;
/// The object metadata key holding a blob's SHA-256 (`x-amz-meta-sha256`, as
/// `content::Head` reads it).
pub const SHA256_META: &str = "sha256";
/// The object metadata key holding a blob's BLAKE3, when the host computed one.
pub const BLAKE3_META: &str = "blake3";

/// What the `Importer` refuses or fails with.
pub const IMPORT: Code = Code::new("runtime.import");

fn problem(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(IMPORT, message))
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// SHA-256 and BLAKE3 at once, over the bytes as they are read.
#[derive(Clone, Default)]
struct Hashes {
    sha256: Sha256,
    blake3: Blake3,
}

impl Hashes {
    fn update(&mut self, bytes: &[u8]) {
        self.sha256.update(bytes);
        self.blake3.update(bytes);
    }

    /// The metrics of `size` bytes so hashed, of `mime` and `kind`.
    fn metrics(self, size: u64, mime: String, kind: Kind) -> Metrics {
        Metrics {
            size,
            sha256: hex::encode(self.sha256.finalize()),
            blake3: Some(self.blake3.hex()),
            simhash: None,
            mime,
            kind,
        }
    }
}

/// The SimHash of a text held whole, as `content::simhash` takes it: invalid UTF-8 replaced.
fn fingerprint(kind: Kind, bytes: &[u8]) -> Option<String> {
    (kind == Kind::Text)
        .then(|| simhash(&String::from_utf8_lossy(bytes)))
        .flatten()
}

/// Where run `run` stages the source object `key` when it is larger than [`SINGLE_MAX`]: by
/// the key's digest, so a key's bytes never name an object.
pub fn stage_key(run: &str, key: &str) -> String {
    let d = sha256_hex(key.as_bytes());
    format!("{STAGE}{run}/{}", &d[..32])
}

/// The space's selection of `buckets.import`: its pin and its options (the source it reads;
/// the secrets' names are not here, only their values, as [`Host::keys`]).
#[derive(Clone, Debug, Default)]
pub struct Selected {
    pub pin: Option<Requirement>,
    pub options: Map<String, Value>,
}

/// The object a run holds between `stage` and `put`. Kept in the isolate only: one lost with
/// it is read from the source again when it is put.
#[derive(Clone, Debug)]
pub enum Staged {
    /// Up to [`SINGLE_MAX`], in memory.
    Memory {
        from: String,
        bytes: Vec<u8>,
        metrics: Metrics,
    },
    /// Larger, at [`stage_key`] in the content bucket.
    Parts {
        from: String,
        key: String,
        metrics: Metrics,
    },
    /// Larger, in a dry run: read in ranges and hashed, held nowhere. A dry run never puts
    /// it nor opens it (a zip over [`SINGLE_MAX`] is not opened), so its bytes are not kept;
    /// a `put` or `open` of it is refused.
    Read { from: String, metrics: Metrics },
    /// A zip being walked ([`Ask::Open`]), in memory with its directory, at [`zip_slot`]
    /// while its members are staged one at a time beside it.
    Zip {
        from: String,
        bytes: Vec<u8>,
        metrics: Metrics,
        dir: Directory,
    },
}

impl Staged {
    fn from(&self) -> &str {
        match self {
            Staged::Memory { from, .. }
            | Staged::Parts { from, .. }
            | Staged::Read { from, .. }
            | Staged::Zip { from, .. } => from,
        }
    }

    fn metrics(&self) -> &Metrics {
        match self {
            Staged::Memory { metrics, .. }
            | Staged::Parts { metrics, .. }
            | Staged::Read { metrics, .. }
            | Staged::Zip { metrics, .. } => metrics,
        }
    }
}

/// Where a run holds the zip it walks, beside the object or member in hand (a run id has no
/// `/`).
pub fn zip_slot(run: &str) -> String {
    format!("{run}/zip")
}

/// How a staged member is named among staged objects: its zip's key and its index, apart by
/// a NUL no key holds.
fn member_from(key: &str, index: u64) -> String {
    format!("{key}\0{index}")
}

/// What a `put` writes: an object staged from its key, or a member of the zip at a key.
#[derive(Clone, Copy, Debug)]
enum Held<'a> {
    Object(&'a str),
    Member(&'a str, u64),
}

impl Held<'_> {
    /// The source key it was read from.
    fn key(&self) -> &str {
        match self {
            Held::Object(k) | Held::Member(k, _) => k,
        }
    }

    /// Its name among staged objects ([`Staged::from`]).
    fn name(&self) -> String {
        match self {
            Held::Object(k) => (*k).to_owned(),
            Held::Member(k, i) => member_from(k, *i),
        }
    }
}

/// What the object keeps in its isolate: the object each run holds, by run, and the zip it
/// walks ([`zip_slot`]).
pub type Scratch = RefCell<BTreeMap<String, Staged>>;

/// Each step a host executed, and the outcome given to it (for tests).
pub type Trace = RefCell<Vec<(Value, Option<Value>)>>;

/// A fault asked for before an import effect runs (for tests): its failure is the effect's.
pub type Fault<'a> = dyn Fn(&Ask) -> Option<Problems> + 'a;

/// What a batch of effects came to.
enum Did {
    /// Step the machine with this now.
    Answer(Outcome),
    /// Step it with this at `wake_ms`, in a later alarm.
    Sleep(Outcome, i64),
}

/// The `Importer` for one event: the space, its object's storage and the buckets.
pub struct Host<'a, D, S, C, F, K> {
    /// The space's id: a job writing elsewhere is refused.
    pub space: &'a str,
    /// The space's selection of `buckets.import`; none when it selects none.
    pub selected: Option<&'a Selected>,
    /// The name of the space's content bucket, which jobs write to: its data bucket, or
    /// `[buckets] content` when the settings name one (`HostSettings::content_bucket`, B10).
    pub content_bucket: Option<&'a str>,
    pub db: &'a D,
    /// The console's state bucket, where approved runs are kept.
    pub state: &'a S,
    pub content: &'a C,
    pub fetch: &'a F,
    pub clock: &'a K,
    /// The source's key, from the Worker secrets the selection names: held in memory, never
    /// written.
    pub keys: Option<&'a Keys>,
    /// The secrets the selection names that are not set, for a failure's message.
    pub missing: &'a str,
    pub scratch: &'a Scratch,
    /// What is held whole: an object's first ranged read, of [`SINGLE_MAX`]. One that fills
    /// it is large, staged and put in parts of [`Host::part_of`] its size.
    pub chunk: u64,
    /// A large object's part size, by its size: [`part_size`].
    pub part_of: fn(u64) -> u64,
    /// How long the alarm steps runs: [`SLICE_MS`].
    pub slice_ms: i64,
    pub slice_effects: usize,
    /// Slices between keeps of a running run's record: [`KEEP_SLICES`].
    pub keep_slices: u32,
    /// Each step executed and the outcome given to it, for tests.
    pub trace: Option<&'a Trace>,
    /// Asked before each of the import's own effects runs, for tests: a failure it answers
    /// is the effect's.
    pub fault: Option<&'a Fault<'a>>,
    /// The bytes the runs of an alarm hold at once: [`together::MEMORY_BUDGET`].
    pub memory: u64,
    /// The subrequests past which an alarm starts no batch: [`together::SLICE_SUBREQUESTS`].
    pub subrequests: u32,
    /// The most runs an alarm steps together: [`together::AT_ONCE`].
    pub at_once: usize,
    /// For tests: the most bytes the runs of an alarm held at once, and whether any was
    /// admitted past the budget because every run waited.
    pub measure: Option<&'a std::cell::Cell<(u64, bool)>>,
    /// The records kept in this alarm, as written: summed by [`Host::refresh`] without
    /// reading them again. None outside an alarm.
    kept: RefCell<Option<BTreeMap<String, Queued>>>,
}

impl<'a, D, S, C, F, K> Host<'a, D, S, C, F, K>
where
    D: Db,
    S: Store,
    C: Content,
    F: Fetch,
    K: Clock,
{
    /// A host with the default slice and part sizes.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        space: &'a str,
        db: &'a D,
        state: &'a S,
        content: &'a C,
        fetch: &'a F,
        clock: &'a K,
        scratch: &'a Scratch,
    ) -> Self {
        Host {
            space,
            selected: None,
            content_bucket: None,
            db,
            state,
            content,
            fetch,
            clock,
            keys: None,
            missing: "",
            scratch,
            chunk: SINGLE_MAX,
            part_of: part_size,
            slice_ms: SLICE_MS,
            slice_effects: SLICE_EFFECTS,
            keep_slices: KEEP_SLICES,
            trace: None,
            fault: None,
            memory: together::MEMORY_BUDGET,
            subrequests: together::SLICE_SUBREQUESTS,
            at_once: together::AT_ONCE,
            measure: None,
            kept: RefCell::new(None),
        }
    }

    /// This host with its buckets and source counted, for the runs of one alarm.
    fn counted<'b, S2, C2, F2>(
        &'b self,
        state: &'b S2,
        content: &'b C2,
        fetch: &'b F2,
    ) -> Host<'b, D, S2, C2, F2, K> {
        Host {
            space: self.space,
            selected: self.selected,
            content_bucket: self.content_bucket,
            db: self.db,
            state,
            content,
            fetch,
            clock: self.clock,
            keys: self.keys,
            missing: self.missing,
            scratch: self.scratch,
            chunk: self.chunk,
            part_of: self.part_of,
            slice_ms: self.slice_ms,
            slice_effects: self.slice_effects,
            keep_slices: self.keep_slices,
            trace: self.trace,
            fault: self.fault,
            memory: self.memory,
            subrequests: self.subrequests,
            at_once: self.at_once,
            measure: self.measure,
            kept: RefCell::new(None),
        }
    }

    /// Whether the space may run `job` here: a run id that names its keys, this space's content
    /// bucket written, and the bucket the selection names read, within its prefix.
    /// A shard's job is not admitted here: only by its parent's approval
    /// ([`Host::admit_shard`]).
    pub fn admit(&self, job: &JobSpec) -> Result<(), String> {
        // The rest of the job is the machine's to check: one that does not is recorded failed.
        if !pigeon_content_manifest::valid_run(&job.run) {
            return Err("a run id is 1 to 96 of a-z, 0-9 and -".into());
        }
        if job.shard.is_some() {
            return Err("a shard is admitted only as its approved run's shard".into());
        }
        if job.space != self.space {
            return Err(format!(
                "the job writes to {}, not {}",
                job.space, self.space
            ));
        }
        let Some(sel) = self.selected else {
            return Err(format!("{} does not select buckets.import", self.space));
        };
        let SourceSpec::S3(src) = &job.source else {
            return Err("a hosted import reads an S3 bucket, not a local folder".into());
        };
        let opt = |name: &str| sel.options.get(name).and_then(Value::as_str);
        for (name, have) in [
            ("source", src.account.as_str()),
            ("endpoint", src.endpoint.as_str()),
            ("region", src.region.as_str()),
            ("bucket", src.bucket.as_str()),
        ] {
            if let Some(want) = opt(name)
                && want != have
            {
                return Err(format!(
                    "the job's source {name} is {have}; the space's selection names {want}"
                ));
            }
        }
        if let Some(prefix) = opt("prefix")
            && !src.prefix.starts_with(prefix)
        {
            return Err(format!(
                "the job's prefix is not within the selection's ({prefix})"
            ));
        }
        match self.content_bucket {
            Some(b) if b == job.dest.bucket => Ok(()),
            Some(b) => Err(format!(
                "the job writes to {}, not the space's content bucket {b}",
                job.dest.bucket
            )),
            None => Err("the space has no data bucket to import into ([buckets])".into()),
        }
    }

    /// `/start`: takes the kept run, or starts again one kept `idle`.
    pub async fn start(&self, run: &str) -> Result<String, String> {
        if let Some(row) = self.db.row(run)?
            && row.shards > 1
        {
            for shard in shard_ids(run, row.shards) {
                if let Some(mut r) = self.db.row(&shard)?
                    && r.status == Status::Idle
                {
                    r.status = Status::Running;
                    r.restart = true;
                    r.error = None;
                    r.updated_ms = self.clock.now_ms();
                    self.db.put_row(&r)?;
                    self.keep(&shard, Status::Running, None, None).await;
                }
            }
            self.refresh(run).await;
            return Ok(format!("run {run}'s idle shards started again"));
        }
        if let Some(mut row) = self.db.row(run)? {
            if row.status == Status::Idle {
                row.status = Status::Running;
                row.restart = true;
                row.error = None;
                row.updated_ms = self.clock.now_ms();
                self.db.put_row(&row)?;
                self.keep(run, Status::Running, None, None).await;
                return Ok(format!("run {run} started again"));
            }
            return Ok(format!("run {run} is {}", row.status.word()));
        }
        let Some((q, etag)) = get_json::<S, Queued>(self.state, &run_key(run)).await? else {
            return Err(format!("no run {run} is kept"));
        };
        self.take(q, Some(etag), false).await
    }

    /// `/stop`: the run stops after the object in hand; one not yet taken is taken to stop,
    /// so its files say so.
    pub async fn stop(&self, run: &str) -> Result<String, String> {
        match self.db.row(run)? {
            Some(row) if row.shards > 1 => {
                self.stop_shards(&row).await?;
                self.refresh(run).await;
                Ok(format!("run {run}'s shards stop after the object in hand"))
            }
            Some(row) if row.status == Status::Running => {
                self.db.ask_stop(run)?;
                Ok(format!("run {run} stops after the object in hand"))
            }
            Some(row) => Ok(format!("run {run} is {}", row.status.word())),
            None => {
                let Some((q, etag)) = get_json::<S, Queued>(self.state, &run_key(run)).await?
                else {
                    return Err(format!("no run {run} is kept"));
                };
                self.take(q, Some(etag), true).await
            }
        }
    }

    /// Takes a kept run: refused (`failed`, with why) unless [`Host::admit`] passes; else
    /// marked `running` for the alarm.
    async fn take(&self, q: Queued, etag: Option<String>, stop: bool) -> Result<String, String> {
        if q.parent.is_none() && q.job.shard_count() > 1 {
            return self.split(q, etag, stop).await;
        }
        self.take_one(q, etag, stop).await
    }

    /// Takes a kept run of one shard, or one shard of a sharded run.
    async fn take_one(
        &self,
        q: Queued,
        etag: Option<String>,
        stop: bool,
    ) -> Result<String, String> {
        let run = q.run.clone();
        let now = self.clock.now_ms();
        if !matches!(q.status.as_str(), "queued" | "stopping") {
            return Ok(format!("run {run} is {}", q.status));
        }
        let admitted = if q.job.run != run {
            Err(format!("the job is run {}, kept as {run}", q.job.run))
        } else if q.job.shard.is_some() {
            self.admit_shard(&q).await
        } else {
            self.admit(&q.job)
        };
        if self.db.row(&run)?.is_some() {
            return Ok(format!("run {run} is taken"));
        }
        let mut row = RunRow::running(&run, now);
        row.etag = etag;
        row.parent = q.parent.clone();
        if let Err(why) = admitted {
            row.status = Status::Failed;
            row.error = Some(why.clone());
            self.db.put_row(&row)?;
            self.keep(&run, Status::Failed, None, Some(why.clone()))
                .await;
            return Ok(format!("run {run} refused: {why}"));
        }
        self.db.put_row(&row)?;
        if stop || q.status == "stopping" {
            self.db.ask_stop(&run)?;
        }
        self.keep(&run, Status::Running, None, None).await;
        Ok(format!("run {run} taken"))
    }

    /// Keeps the run's record: its status (a `stopping` one stays so while it runs), progress
    /// and timings, when, and why it failed. Whether it was kept: a failure is logged, and a
    /// running run's next slice keeps it again.
    async fn keep(
        &self,
        run: &str,
        status: Status,
        progress: Option<(Progress, Timings, Option<Scan>)>,
        error: Option<String>,
    ) -> bool {
        let now = self.clock.now_ms();
        let r = update(self.state, &self.kept_key(run), |q: &mut Queued| {
            q.status = if status == Status::Running && q.status == Status::Stopping.word() {
                Status::Stopping.word().to_owned()
            } else {
                status.word().to_owned()
            };
            if let Some((p, t, scan)) = &progress {
                q.progress = Some(p.clone());
                q.timings = Some(t.clone()).filter(|t| !t.is_empty());
                // A scan's figures so far (plan.md V0): the record is the space's own, so its
                // top-level prefixes are kept here; the shared read takes its counts alone.
                if scan.is_some() {
                    q.scan = scan.clone();
                }
            }
            q.updated_ms = Some(now);
            if error.is_some() {
                q.error = error.clone();
            }
            Ok(true)
        })
        .await;
        match r {
            Ok(written) => {
                if let (Some(q), Some(kept)) = (written, self.kept.borrow_mut().as_mut()) {
                    kept.insert(run.to_owned(), q);
                }
                true
            }
            Err(e) => {
                crate::log(&format!("import {run}: its record was not kept: {e}"));
                false
            }
        }
    }

    /// Takes every kept run that is `queued`, and marks to stop every running one kept
    /// `stopping`. A record whose etag is the one last seen is not read again; the others are
    /// read all at once, then taken in turn.
    pub async fn pick_up(&self) -> Result<(), String> {
        // Both prefixes listed at once (plan.md V5).
        let (runs, shards) = join(self.state.list(RUNS), self.state.list(SHARDS)).await;
        let listed: Vec<(&str, crate::store::Listed)> = (runs?.into_iter().map(|l| (RUNS, l)))
            .chain(shards?.into_iter().map(|l| (SHARDS, l)))
            .collect();
        let mut changed = Vec::new();
        for (prefix, l) in &listed {
            let Some(run) = l
                .key
                .strip_prefix(prefix)
                .and_then(|k| k.strip_suffix(".json"))
                .filter(|r| pigeon_content_manifest::valid_run(r))
            else {
                continue;
            };
            let row = self.db.row(run)?;
            if row
                .as_ref()
                .is_some_and(|r| r.etag.as_deref() == Some(l.etag.as_str()))
            {
                continue;
            }
            changed.push((run, &l.key));
        }
        let read = futures_util::future::join_all(
            changed
                .iter()
                .map(|(_, key)| get_json::<S, Queued>(self.state, key)),
        )
        .await;
        for ((run, _), got) in changed.into_iter().zip(read) {
            let (q, etag) = match got {
                Ok(Some(got)) => got,
                Ok(None) => continue,
                Err(e) => {
                    crate::log(&format!("import {run}: {e}"));
                    continue;
                }
            };
            // Read again here: taking an earlier run may have changed it.
            let row = self.db.row(run)?;
            match row {
                None => {
                    let said = self.take(q, Some(etag), false).await?;
                    crate::log(&format!("import: {said}"));
                }
                Some(mut r) => {
                    if r.status == Status::Running && q.status == Status::Stopping.word() {
                        if r.shards > 1 {
                            self.stop_shards(&r).await?;
                        } else {
                            self.db.ask_stop(&r.run)?;
                        }
                    }
                    r.etag = Some(etag);
                    self.db.put_row(&r)?;
                }
            }
        }
        Ok(())
    }

    /// The alarm: picks up kept runs, steps the due runs together, each for a slice, sums the
    /// sharded runs it stepped, and answers when to run again (Unix ms; now when work
    /// remains). Every subrequest it makes is counted ([`together`]).
    pub async fn alarm(&self) -> Result<i64, String> {
        let t = Together::default();
        let (state, content, fetch) = (
            Counted::new(self.state, &t.sent),
            Counted::new(self.content, &t.sent),
            Counted::new(self.fetch, &t.sent),
        );
        let host = self.counted(&state, &content, &fetch);
        let next = host.step_due(&t).await;
        if let Some(m) = self.measure {
            let (peak, forced) = m.get();
            m.set((peak.max(t.peak.get()), forced || t.forced.get()));
        }
        let sent = t.sent.get();
        if sent > self.subrequests {
            crate::log(&format!("import: an alarm made {sent} subrequests"));
        }
        next
    }

    /// [`Host::alarm`]'s work, on the counted ports.
    async fn step_due(&self, t: &Together) -> Result<i64, String> {
        if let Err(e) = self.pick_up().await {
            crate::log(&format!("import: kept runs not read: {e}"));
        }
        let start = self.clock.now_ms();
        let deadline = start + self.slice_ms;
        let mut due: Vec<RunRow> = self
            .db
            .rows()?
            .into_iter()
            .filter(|r| r.due(start))
            .collect();
        due.sort_by_key(|r| r.updated_ms);
        // A run whose batch did not fit the last alarm's subrequests goes alone in this one.
        if let Some(i) = due.iter().position(|r| r.deferred) {
            due = vec![due.swap_remove(i)];
        }
        due.truncate(self.at_once.max(1));
        t.active.set(due.len());
        t.effects.set(self.slice_effects);
        *self.kept.borrow_mut() = Some(BTreeMap::new());
        // The sharded runs whose shards' records changed: summed again (plan.md V5). One whose
        // shard's slice failed is summed too, as before.
        let parents: BTreeSet<String> =
            futures_util::future::join_all(due.into_iter().map(|row| async move {
                let run = row.run.clone();
                let parent = row.parent.clone();
                let kept = match self.slice(row, deadline, t).await {
                    Ok(kept) => kept,
                    Err(e) => {
                        crate::log(&format!("import {run}: {e}"));
                        true
                    }
                };
                t.leave();
                parent.filter(|_| kept)
            }))
            .await
            .into_iter()
            .flatten()
            .collect();
        for p in &parents {
            self.refresh(p).await;
        }
        *self.kept.borrow_mut() = None;
        let now = self.clock.now_ms();
        let next = self
            .db
            .rows()?
            .iter()
            .filter(|r| r.steps())
            .map(|r| r.wake_ms.unwrap_or(now).max(now))
            .min();
        Ok(next.unwrap_or(now + SWEEP_MS))
    }

    /// Fails a run with `why`.
    async fn fail(&self, mut row: RunRow, why: String) -> Result<(), String> {
        row.status = Status::Failed;
        row.error = Some(why.clone());
        row.updated_ms = self.clock.now_ms();
        self.db.put_row(&row)?;
        self.drop_stage(&row.run).await;
        self.keep(&row.run, Status::Failed, None, Some(why)).await;
        Ok(())
    }

    /// The run of `row`: new from its kept job, or resumed from its snapshot within the pin.
    /// None when it does not run now (failed or idle, already kept so).
    async fn load(&self, row: &mut RunRow) -> Result<Option<Run<Import>>, String> {
        let env = self.clock.env();
        let Some(text) = self.db.snapshot(&row.run)? else {
            let Some((q, _)) = get_json::<S, Queued>(self.state, &kept_key(row)).await? else {
                self.fail(row.clone(), "its kept record is gone".into())
                    .await?;
                return Ok(None);
            };
            let mut machine = Import::new(q.job, q.budget.machine());
            if let Some(earlier) = self.continued_timings(&machine.job).await {
                machine.timings.carry(&earlier);
            }
            return Ok(Some(Run::start(machine, &row.run, &env)));
        };
        let snapshot: Snapshot = match serde_json::from_str(&text) {
            Ok(s) => s,
            Err(e) => {
                self.fail(row.clone(), format!("its snapshot does not read: {e}"))
                    .await?;
                return Ok(None);
            }
        };
        let max_idle = (!row.restart).then_some(MAX_IDLE_MS);
        row.restart = false;
        let pin = self.selected.and_then(|s| s.pin.as_ref());
        let ours = Offered::of::<Import>();
        let resumed = match decide_resume(&snapshot, pin, &[ours], env.now_ms, max_idle) {
            Resume::On { .. } => Run::<Import>::resume(snapshot),
            Resume::Drain { version } if version == ours.version => Run::<Import>::resume(snapshot),
            Resume::Idle(p) => {
                row.status = Status::Idle;
                row.error = Some(p.to_string());
                row.updated_ms = env.now_ms;
                self.db.put_row(row)?;
                self.keep(&row.run, Status::Idle, None, Some(p.to_string()))
                    .await;
                return Ok(None);
            }
            Resume::Drain { version } => Err(problem(format!(
                "it drains on buckets.import {version}, which this Worker does not carry"
            ))),
            Resume::Corrupt(p) | Resume::Stranded(p) => Err(p),
        };
        match resumed {
            Ok(r) => Ok(Some(r)),
            Err(p) => {
                self.fail(row.clone(), format!("it does not resume: {p}"))
                    .await?;
                Ok(None)
            }
        }
    }

    /// The timings of the run `job` continues from its checkpoint, from that run's record;
    /// none for a run that continues none, or starts from the beginning (as its counters do).
    async fn continued_timings(&self, job: &JobSpec) -> Option<Timings> {
        let r = job.resume.as_ref()?;
        job.start_after()?;
        let key = if job.shard.is_some() {
            shard_key(&r.run)
        } else {
            run_key(&r.run)
        };
        match get_json::<S, Queued>(self.state, &key).await {
            Ok(Some((q, _))) => q.timings,
            Ok(None) => None,
            Err(e) => {
                crate::log(&format!("import {}: {e}", job.run));
                None
            }
        }
    }

    fn save(&self, run: &Run<Import>) -> Result<(), String> {
        let text = serde_json::to_string(&run.snapshot()).map_err(|e| e.to_string())?;
        self.db.put_snapshot(&run.run, &text)
    }

    /// Steps one run until it ends, sleeps, or the slice is spent. Whether its record was
    /// kept: when its status changed, and for a running run every [`Host::keep_slices`] slices
    /// or [`KEEP_MS`], or when it goes to sleep; its snapshot is saved every slice.
    async fn slice(&self, mut row: RunRow, deadline: i64, t: &Together) -> Result<bool, String> {
        let Some(mut run) = self.load(&mut row).await? else {
            // Failed or idle: kept so.
            return Ok(true);
        };
        let mut outcome: Option<Outcome> = row
            .answer
            .take()
            .and_then(|a| serde_json::from_str(&a).ok());
        row.wake_ms = None;
        row.deferred = false;
        let mut stopped = false;
        let mut first = true;
        // The trace entry of this run's last batch, so runs stepped together pair their own.
        let mut traced_at: Option<usize> = None;
        let ended = loop {
            if !stopped && self.db.stop_asked(&row.run)? {
                run.machine.stop_now();
                stopped = true;
            }
            let given = outcome.take();
            let traced = given.as_ref().map(|o| json!(o));
            let step = run.step(&self.clock.env(), given);
            if let Some(tr) = self.trace {
                let mut tr = tr.borrow_mut();
                let entry = match traced_at.take() {
                    Some(i) => tr.get_mut(i),
                    None => tr.last_mut(),
                };
                if let Some(e) = entry
                    && e.1.is_none()
                {
                    e.1 = traced;
                }
            }
            match step {
                Step::Done(report) => {
                    self.traced(json!({ "done": report }));
                    break Some(report);
                }
                Step::Wait => break None,
                Step::Do(keyed) => {
                    if !first && (self.clock.now_ms() >= deadline || t.effects.get() == 0) {
                        break None;
                    }
                    let effects: Vec<Effect> = keyed.into_iter().map(|k| k.effect).collect();
                    let est = self.subrequests_of(&run.machine.job, &effects);
                    if !t.room(est, self.subrequests) {
                        // Past this alarm's subrequests: the batch waits for the next one,
                        // alone if it would not fit beside the others' (plan.md T4).
                        row.deferred = est > self.subrequests / 2;
                        break None;
                    }
                    let need = self.memory_of(&run.machine.job, &effects).await;
                    let job_run = run.machine.job.run.clone();
                    if need > 0
                        && !t
                            .admit(
                                need,
                                self.memory,
                                || self.held(&job_run),
                                || self.clock.now_ms() >= deadline,
                            )
                            .await
                    {
                        t.sent_for(est);
                        break None;
                    }
                    first = false;
                    t.effects.set(t.effects.get().saturating_sub(1));
                    traced_at = self.traced(json!({ "do": effects }));
                    let did = self.execute(&mut run, &effects).await;
                    t.release(need);
                    t.observe(self.held_all());
                    t.sent_for(est);
                    match did {
                        Did::Answer(o) => outcome = Some(o),
                        Did::Sleep(o, wake) => {
                            row.answer = serde_json::to_string(&o).ok();
                            row.wake_ms = Some(wake);
                            break None;
                        }
                    }
                }
            }
        };
        // What this alarm held and asked so far (plan.md V0): the run keeps the most of each.
        run.machine.alarm(t.peak.get(), u64::from(t.sent.get()));
        self.save(&run)?;
        row.updated_ms = self.clock.now_ms();
        // The run's figures as they are now, not as at its last page (plan.md T0).
        let env = self.clock.env();
        let progress = Some((
            run.machine.progress(&env),
            run.machine.timings_now(&env),
            run.machine.scan.clone(),
        ));
        match ended {
            Some(report) => self.finish(row, &report, progress).await.map(|_| true),
            None => {
                let now = row.updated_ms;
                row.unkept = row.unkept.saturating_add(1);
                let due = row.wake_ms.is_some()
                    || row.unkept >= self.keep_slices
                    || row.kept_ms.is_none_or(|k| now.saturating_sub(k) >= KEEP_MS);
                let kept = due && self.keep(&row.run, Status::Running, progress, None).await;
                if kept {
                    row.kept_ms = Some(now);
                    row.unkept = 0;
                }
                self.db.put_row(&row)?;
                Ok(kept)
            }
        }
    }

    /// Traces a step (for tests): its index.
    fn traced(&self, step: Value) -> Option<usize> {
        let t = self.trace?;
        let mut t = t.borrow_mut();
        t.push((step, None));
        Some(t.len() - 1)
    }

    /// A run that ended: its status from the report's state.
    async fn finish(
        &self,
        mut row: RunRow,
        report: &Report,
        progress: Option<(Progress, Timings, Option<Scan>)>,
    ) -> Result<(), String> {
        let status = match report.state {
            RunState::Done => Status::Done,
            RunState::Stopped => Status::Stopped,
            _ => Status::Failed,
        };
        row.status = status;
        row.error = report.error.clone();
        self.db.put_row(&row)?;
        self.drop_stage(&row.run).await;
        self.keep(&row.run, status, progress, report.error.clone())
            .await;
        Ok(())
    }

    /// Runs one batch: each effect in turn, each of the import's own measured
    /// (`Import::timed`); the first failure answers for the batch.
    async fn execute(&self, run: &mut Run<Import>, effects: &[Effect]) -> Did {
        let mut answer = None;
        let mut wake = None;
        for e in effects {
            let done: Result<Option<Answer>, Problems> = match e {
                Effect::Common(Common::Checkpoint) => self.save(run).map(|_| None).map_err(problem),
                Effect::Common(Common::Sleep { ms }) => {
                    let ms = i64::try_from(*ms).unwrap_or(i64::MAX);
                    wake = Some(self.clock.now_ms().saturating_add(ms));
                    Ok(None)
                }
                // The record keeps the run's progress as it is when it is next kept.
                Effect::Common(Common::Progress(_)) => Ok(None),
                Effect::Common(other) => Err(problem(format!(
                    "the Importer does not do {}",
                    other.kind()
                ))),
                Effect::Ask(ask) => {
                    let at = self.clock.now_ms();
                    let done = match self.fault.and_then(|f| f(ask)) {
                        Some(p) => Err(p),
                        None => self.ask(&run.machine.job, ask).await,
                    };
                    let ms = u64::try_from(self.clock.now_ms().saturating_sub(at)).unwrap_or(0);
                    let bytes = done.as_ref().map_or(0, |(_, n)| *n);
                    // An object of a chunk or more is read in ranges: timed apart from the
                    // small ones' round trips (plan.md T4).
                    let name = match ask.name() {
                        "stage" if bytes >= self.chunk => "stage_large",
                        // And its put, written in parts from the stage (plan.md V0).
                        "put" if bytes >= self.chunk => "put_large",
                        name => name,
                    };
                    run.machine.timed(name, ms, bytes);
                    done.map(|(a, _)| a)
                }
            };
            match done {
                Ok(Some(a)) => answer = Some(a),
                Ok(None) => {}
                Err(problems) => {
                    return Did::Answer(Outcome::Reply(Reply::Failed { problems }));
                }
            }
        }
        let o = answer.map_or(Outcome::Reply(Reply::Done), Outcome::Answer);
        match wake {
            Some(w) => Did::Sleep(o, w),
            None => Did::Answer(o),
        }
    }

    /// Where `run`'s record is kept: at `shard_key` for a shard, else at `run_key`.
    fn kept_key(&self, run: &str) -> String {
        match self.db.row(run) {
            Ok(Some(r)) => kept_key(&r),
            _ => run_key(run),
        }
    }

    /// Splits a sharded run taken (plan.md T4): checked and admitted as a whole, its shards
    /// kept at `shard_key` from `JobSpec::shards` with their parts of its budget, its row kept
    /// (never stepped), then each shard taken as a run of its own. Refused (`failed`, with
    /// why) when it is not admitted or a shard's run id is another run's.
    async fn split(&self, q: Queued, etag: Option<String>, stop: bool) -> Result<String, String> {
        let parent = q.run.clone();
        if !matches!(q.status.as_str(), "queued" | "stopping") {
            return Ok(format!("run {parent} is {}", q.status));
        }
        if self.db.row(&parent)?.is_some() {
            return Ok(format!("run {parent} is taken"));
        }
        let n = q.job.shard_count();
        let stopping = stop || q.status == Status::Stopping.word();
        let mut admitted = if q.job.run == parent {
            q.job
                .check()
                .into_result(())
                .map_err(|p| format!("the job: {p}"))
                .and_then(|_| self.admit(&q.job))
                .and_then(|_| q.job.shards(n).map_err(|p| p.to_string()))
        } else {
            Err(format!("the job is run {}, kept as {parent}", q.job.run))
        };
        let mut shards: Vec<(Queued, bool)> = Vec::new();
        if let Ok(jobs) = &admitted {
            for (i, job) in (0u32..).zip(jobs.iter().cloned()) {
                let id = job.run.clone();
                let kept = match get_json::<S, Queued>(self.state, &shard_key(&id)).await? {
                    Some((k, _))
                        if k.parent.as_deref() == Some(parent.as_str()) && k.key == q.key =>
                    {
                        Some(k)
                    }
                    Some(_) => {
                        admitted = Err(format!("shard {id} is kept for another run"));
                        break;
                    }
                    None => None,
                };
                let clash = self.state.has(&run_key(&id)).await?
                    || self
                        .db
                        .row(&id)?
                        .is_some_and(|r| r.parent.as_deref() != Some(parent.as_str()));
                if clash {
                    admitted = Err(format!("shard {id} is another run's id"));
                    break;
                }
                let fresh = kept.is_none();
                let s = kept.unwrap_or_else(|| Queued {
                    run: id,
                    job,
                    budget: split_budget(&q.budget, n, i),
                    status: if stopping { "stopping" } else { "queued" }.into(),
                    progress: None,
                    timings: None,
                    updated_ms: None,
                    error: None,
                    parent: Some(parent.clone()),
                    ..q.clone()
                });
                shards.push((s, fresh));
            }
        }
        let mut row = RunRow::running(&parent, self.clock.now_ms());
        row.etag = etag;
        row.shards = n;
        if let Err(why) = admitted {
            row.status = Status::Failed;
            row.error = Some(why.clone());
            self.db.put_row(&row)?;
            self.keep(&parent, Status::Failed, None, Some(why.clone()))
                .await;
            return Ok(format!("run {parent} refused: {why}"));
        }
        for (s, fresh) in &shards {
            if *fresh {
                put_json(self.state, &shard_key(&s.run), s).await?;
            }
        }
        self.db.put_row(&row)?;
        self.keep(&parent, Status::Running, None, None).await;
        for (s, _) in shards {
            let said = self.take_one(s, None, stopping).await?;
            crate::log(&format!("import: {said}"));
        }
        self.refresh(&parent).await;
        Ok(format!("run {parent} taken as {n} shards"))
    }

    /// Whether shard `q` is its approved parent's (plan.md T4): the parent is kept at
    /// `run_key`, approved under the same approval and order, of as many shards, and the
    /// shard's job and budget are exactly what the parent's `shards()` and budget give for its
    /// index; and the parent's job is one this space may run. A shard field is never taken on
    /// trust.
    pub async fn admit_shard(&self, q: &Queued) -> Result<(), String> {
        let Some(s) = &q.job.shard else {
            return Err("not a shard".into());
        };
        let Some((p, _)) = get_json::<S, Queued>(self.state, &run_key(&s.parent)).await? else {
            return Err(format!("its run {} is not kept", s.parent));
        };
        if p.parent.is_some() || p.run != s.parent || p.job.run != s.parent {
            return Err(format!("{} is not an approved run", s.parent));
        }
        if q.parent.as_deref().is_some_and(|x| x != s.parent) {
            return Err(format!(
                "it is kept as a shard of another run than {}",
                s.parent
            ));
        }
        if (p.approval.as_str(), p.key.as_str(), p.subject.as_str())
            != (q.approval.as_str(), q.key.as_str(), q.subject.as_str())
        {
            return Err(format!("it was not approved with run {}", s.parent));
        }
        let n = p.job.shard_count();
        if n != s.count || n <= 1 {
            return Err(format!("run {} is not of {} shards", s.parent, s.count));
        }
        let jobs = p.job.shards(n).map_err(|e| e.to_string())?;
        if jobs.get(s.index as usize) != Some(&q.job) {
            return Err(format!(
                "its job is not shard {} of run {}'s approved job",
                s.index, s.parent
            ));
        }
        if q.budget != split_budget(&p.budget, n, s.index) {
            return Err(format!(
                "its budget is not its part of run {}'s approved budget",
                s.parent
            ));
        }
        self.admit(&p.job)
    }

    /// Asks every shard of sharded run `row` to stop after the object in hand: marked so in
    /// the Importer and in its record (`stopping`); one not yet taken is taken to stop.
    async fn stop_shards(&self, row: &RunRow) -> Result<(), String> {
        let now = self.clock.now_ms();
        for shard in shard_ids(&row.run, row.shards) {
            if let Some(r) = self.db.row(&shard)?
                && r.status == Status::Running
            {
                self.db.ask_stop(&shard)?;
            }
            let r = update(self.state, &shard_key(&shard), |q: &mut Queued| {
                if !Status::from_word(&q.status).is_some_and(Status::stoppable) {
                    return Ok(false);
                }
                q.status = Status::Stopping.word().to_owned();
                q.stop_asked_ms = Some(now);
                Ok(true)
            })
            .await;
            if let Err(e) = r {
                crate::log(&format!("import {shard}: its stop was not kept: {e}"));
            }
        }
        Ok(())
    }

    /// Keeps sharded run `parent`'s row and record as its shards are together (plan.md T4):
    /// running while any shard is queued, running or stopping; else idle, stopped, failed or
    /// done, the first of those any shard is in (abandoned only when every shard is); the
    /// objects decided and the timings summed, and the first shard's error. A parent the
    /// owner abandoned stays so. Logged when it is not kept: the next alarm that keeps a
    /// shard's record sums them again.
    pub async fn refresh(&self, parent: &str) {
        if let Err(e) = self.refresh_or(parent).await {
            crate::log(&format!("import {parent}: its shards were not summed: {e}"));
        }
    }

    async fn refresh_or(&self, parent: &str) -> Result<(), String> {
        let Some(mut row) = self.db.row(parent)? else {
            return Ok(());
        };
        if row.shards <= 1 {
            return Ok(());
        }
        let now = self.clock.now_ms();
        let mut statuses = Vec::new();
        let mut done = 0u64;
        let mut timings: Option<Timings> = None;
        let mut error = None;
        // Each shard's record as this alarm kept it, else read: all at once (plan.md V5).
        let ids = shard_ids(parent, row.shards);
        let records = futures_util::future::join_all(ids.iter().map(|shard| async move {
            let cached = self
                .kept
                .borrow()
                .as_ref()
                .and_then(|k| k.get(shard).cloned());
            match cached {
                Some(q) => Ok(Some(q)),
                None => get_json::<S, Queued>(self.state, &shard_key(shard))
                    .await
                    .map(|got| got.map(|(q, _)| q)),
            }
        }))
        .await;
        for (shard, kept) in ids.into_iter().zip(records) {
            let kept = kept?;
            let in_db = self.db.row(&shard)?.map(|r| r.status);
            let status = match &kept {
                Some(q) if q.status == Status::Abandoned.word() => Status::Abandoned,
                _ => in_db.unwrap_or(Status::Queued),
            };
            statuses.push(status);
            if let Some(q) = kept {
                done += q.progress.as_ref().map_or(0, |p| p.done);
                if let Some(t) = &q.timings {
                    timings.get_or_insert_with(Timings::default).sum(t);
                }
                if error.is_none()
                    && let Some(e) = q.error
                {
                    error = Some(format!("shard {shard}: {e}"));
                }
            }
        }
        if let Some(t) = timings.as_mut() {
            t.objects_per_s = pigeon_buckets_import::steady(t.objects_per_s);
            t.bytes_per_s = pigeon_buckets_import::steady(t.bytes_per_s);
        }
        let status = together_status(&statuses);
        if row.status != Status::Abandoned {
            row.status = status;
        }
        row.error = error.clone();
        row.updated_ms = now;
        self.db.put_row(&row)?;
        let progress = Progress {
            unit: "objects".into(),
            done,
            total: None,
            label: pigeon_kit::env::format_time(now),
        };
        update(self.state, &run_key(parent), |q: &mut Queued| {
            let kept = q.status.as_str();
            if kept != Status::Abandoned.word()
                && !(status == Status::Running && kept == Status::Stopping.word())
            {
                q.status = status.word().to_owned();
            }
            q.progress = Some(progress.clone());
            q.timings = timings.clone().filter(|t| !t.is_empty());
            q.updated_ms = Some(now);
            q.error = error.clone();
            Ok(true)
        })
        .await?;
        Ok(())
    }

    /// The bytes `run` holds in the isolate (its object or member and the zip it walks), and
    /// the bytes the other runs do.
    fn held(&self, run: &str) -> (u64, u64) {
        let zip = zip_slot(run);
        self.scratch
            .borrow()
            .iter()
            .fold((0, 0), |(own, others), (k, v)| {
                let n = in_memory(v);
                if k == run || *k == zip {
                    (own + n, others)
                } else {
                    (own, others + n)
                }
            })
    }

    /// The bytes every run holds in the isolate.
    fn held_all(&self) -> u64 {
        self.scratch.borrow().values().map(in_memory).sum()
    }

    /// The bytes a batch will hold beside what its run holds (plan.md T4, V2): an object's
    /// listed size, or two of its parts ([`Host::part_of`]) for one of [`Host::chunk`] or
    /// more (read in ranges, one range read while the one before is uploaded); a member's
    /// size, at most two chunks; a zip not held, a chunk; a `put` of an object of a chunk or
    /// more, two of its parts. Before a `stage` the run lets go of what the stage would let go
    /// of first, so it never waits on itself.
    async fn memory_of(&self, job: &JobSpec, effects: &[Effect]) -> u64 {
        let run = &job.run;
        let two = self.chunk.saturating_mul(2);
        let parts = |size: u64| (self.part_of)(size).saturating_mul(2);
        for e in effects {
            let Effect::Ask(ask) = e else {
                continue;
            };
            match ask {
                Ask::Stage {
                    size, member: None, ..
                } => {
                    self.drop_stage(run).await;
                    return if *size >= self.chunk {
                        parts(*size)
                    } else {
                        (*size).max(1)
                    };
                }
                Ask::Stage {
                    size,
                    member: Some(_),
                    ..
                } => {
                    self.drop_held(run).await;
                    return (*size).min(two).max(1);
                }
                Ask::Open { from, .. } => {
                    let scratch = self.scratch.borrow();
                    let held = [run.clone(), zip_slot(run)]
                        .iter()
                        .any(|k| scratch.get(k).is_some_and(|s| s.from() == from));
                    return if held { 0 } else { self.chunk };
                }
                Ask::Put { size, .. } if *size >= self.chunk => return parts(*size),
                _ => {}
            }
        }
        0
    }

    /// At most how many subrequests a batch makes (plan.md T4): one for a listing, a `HEAD`
    /// or a run file; two for a manifest part; an object's ranged reads (and, staged, each
    /// part's upload, its start and end); a put's writes and checks (an object of a chunk or
    /// more: its stage read and each part uploaded, and its stage read again from the source
    /// if the isolate lost it). Parts are the object's own ([`Host::part_of`], plan.md V2).
    /// The index is SQLite: none.
    pub fn subrequests_of(&self, job: &JobSpec, effects: &[Effect]) -> u32 {
        let parts = |size: u64| {
            u32::try_from(size / (self.part_of)(size).max(1))
                .unwrap_or(u32::MAX)
                .saturating_add(1)
        };
        effects
            .iter()
            .map(|e| match e {
                Effect::Common(_) => 0,
                Effect::Ask(ask) => match ask {
                    Ask::List { .. } | Ask::Head { .. } | Ask::Record { .. } => 1,
                    Ask::Lookup { .. } => 0,
                    Ask::Write { .. } | Ask::Open { .. } => 2,
                    Ask::Stage {
                        member: Some(_), ..
                    } => 2,
                    Ask::Stage { size, .. } if *size < self.chunk => 1,
                    Ask::Stage { size, .. } if job.dry_run => parts(*size).saturating_add(1),
                    Ask::Stage { size, .. } => parts(*size).saturating_mul(2).saturating_add(4),
                    Ask::Put { size, .. } if *size < self.chunk => 4,
                    Ask::Put { size, .. } => parts(*size).saturating_mul(3).saturating_add(6),
                },
            })
            .fold(0u32, u32::saturating_add)
    }

    fn source<'j>(&self, job: &'j JobSpec) -> Result<&'j pigeon_buckets_s3::Source, Problems> {
        match &job.source {
            SourceSpec::S3(s) => Ok(s),
            SourceSpec::Local { .. } => Err(problem("a hosted import reads an S3 bucket")),
        }
    }

    fn s3(&self) -> S3<'_, F> {
        S3 {
            fetch: self.fetch,
            keys: self.keys,
            missing: self.missing,
        }
    }

    /// Does `ask`: its answer, and its bytes as its timing counts them.
    async fn ask(&self, job: &JobSpec, ask: &Ask) -> Result<(Option<Answer>, u64), Problems> {
        let run = &job.run;
        match ask {
            Ask::List {
                account,
                bucket,
                prefix,
                after,
                token,
                max_keys,
            } => {
                let src = self.source(job)?;
                if (account, bucket, prefix) != (&src.account, &src.bucket, &src.prefix) {
                    return Err(problem("a listing of another source than the job's"));
                }
                let (objects, next, read) = self
                    .s3()
                    .list(
                        &self.clock.env(),
                        src,
                        after.as_deref(),
                        token.as_deref(),
                        *max_keys,
                    )
                    .await?;
                Ok((Some(Answer::Listed { objects, next }), read))
            }
            Ask::Lookup {
                account,
                bucket,
                keys,
            } => {
                let mut known = BTreeMap::new();
                for batch in keys.chunks(LOOKUP_BATCH) {
                    known.extend(self.db.lookup(account, bucket, batch).map_err(problem)?);
                }
                Ok((Some(Answer::Known { known }), 0))
            }
            Ask::Stage {
                key,
                size,
                fingerprint,
                member: None,
                ..
            } => {
                let metrics = self.stage(job, key, *size, *fingerprint).await?;
                let read = metrics.size;
                Ok((Some(Answer::Staged { metrics }), read))
            }
            Ask::Stage {
                key,
                size,
                fingerprint,
                member: Some(m),
                ..
            } => {
                let metrics = self
                    .stage_member(job, key, m.index, *size, *fingerprint)
                    .await?;
                let read = metrics.size;
                Ok((Some(Answer::Staged { metrics }), read))
            }
            Ask::Open { from, sha256 } => {
                let dir = self.open(job, from, sha256).await?;
                let entries = dir.raws();
                Ok((
                    Some(Answer::Directory {
                        entries,
                        hides: dir.hides,
                        mimetype: dir.mimetype,
                    }),
                    0,
                ))
            }
            Ask::Head { key } => {
                let head = self.content.head(key).await.map_err(problem)?;
                Ok((Some(Answer::Head { head }), 0))
            }
            Ask::Put {
                from,
                key,
                size,
                sha256,
                blake3,
                member,
                ..
            } => {
                let quarantine = format!("{}{run}/", pigeon_content::QUARANTINE);
                if !key.starts_with(pigeon_content::BLOBS) && !key.starts_with(&quarantine) {
                    return Err(problem(format!(
                        "{key} is not a blob or this run's quarantine"
                    )));
                }
                let from = match member {
                    Some(i) => Held::Member(from, *i),
                    None => Held::Object(from),
                };
                self.put(job, from, key, *size, sha256, blake3.as_deref())
                    .await
                    .map(|_| (None, *size))
            }
            Ask::Write { key, body } => {
                if !key.starts_with(&pigeon_content_manifest::run_prefix(run)) {
                    return Err(problem(format!("{key} is not this run's")));
                }
                self.write(job, key, body)
                    .await
                    .map(|_| (None, body.len() as u64))
            }
            Ask::Record { key, value, .. } => {
                if !key.starts_with(&pigeon_content_manifest::run_prefix(run)) {
                    return Err(problem(format!("{key} is not this run's")));
                }
                let bytes = serde_json::to_vec(value).map_err(|e| problem(e.to_string()))?;
                let n = bytes.len() as u64;
                self.content
                    .put(key, bytes, "application/json")
                    .await
                    .map_err(problem)?;
                Ok((None, n))
            }
        }
    }

    /// Lets go of what `run` holds: the object in memory, a stage in the content bucket, and the zip
    /// it walks.
    async fn drop_stage(&self, run: &str) {
        self.scratch.borrow_mut().remove(&zip_slot(run));
        self.drop_held(run).await;
    }

    /// Lets go of the object or member `run` holds, and its stage in the content bucket; not of the
    /// zip it walks.
    async fn drop_held(&self, run: &str) {
        let held = self.scratch.borrow_mut().remove(run);
        if let Some(Staged::Parts { key, .. }) = held
            && let Err(e) = self.content.delete(&key).await
        {
            crate::log(&format!("import {run}: stage not deleted: {e}"));
        }
    }

    /// Reads `key` from the source and hashes it (SHA-256 and BLAKE3): in memory up to
    /// [`Host::chunk`], else into parts at its [`stage_key`], of [`Host::part_of`] `size` (its
    /// listed size: so the parts are the same whenever it is staged again). With `print`, a
    /// text held in memory gets its SimHash too (one staged in parts does not: it is never
    /// held whole).
    ///
    /// A dry run reads a larger object in ranges and hashes it without staging it
    /// ([`Staged::Read`]): it never puts or opens one, and the metrics are the same, so the
    /// machine answers as it would have, and nothing is written under [`STAGE`].
    async fn stage(
        &self,
        job: &JobSpec,
        key: &str,
        size: u64,
        print: bool,
    ) -> Result<Metrics, Problems> {
        let run = &job.run;
        self.drop_stage(run).await;
        let src = self.source(job)?;
        let s3 = self.s3();
        let env = self.clock.env();
        let first = s3
            .read(&env, src, key, 0, self.chunk)
            .await?
            .unwrap_or_default();
        let mut hasher = Hashes::default();
        hasher.update(&first);
        let (mime, kind) = sniff(&first[..first.len().min(pigeon_content::SNIFF_BYTES)]);
        if (first.len() as u64) < self.chunk {
            let mut metrics = hasher.metrics(first.len() as u64, mime, kind);
            if print {
                metrics.simhash = fingerprint(kind, &first);
            }
            self.scratch.borrow_mut().insert(
                run.clone(),
                Staged::Memory {
                    from: key.to_owned(),
                    bytes: first,
                    metrics: metrics.clone(),
                },
            );
            return Ok(metrics);
        }
        let part = (self.part_of)(size).max(1);
        if job.dry_run {
            let (size, _) = self
                .stage_parts(src, key, part, None, first, &mut hasher)
                .await?;
            let metrics = hasher.metrics(size, mime, kind);
            self.scratch.borrow_mut().insert(
                run.clone(),
                Staged::Read {
                    from: key.to_owned(),
                    metrics: metrics.clone(),
                },
            );
            return Ok(metrics);
        }
        let stage = stage_key(run, key);
        let upload = self
            .content
            .start_multipart(&stage, "application/octet-stream", None, None)
            .await
            .map_err(problem)?;
        let parts = self
            .stage_parts(src, key, part, Some((&stage, &upload)), first, &mut hasher)
            .await;
        let (size, parts) = match parts {
            Ok(p) => p,
            Err(e) => {
                if let Err(x) = self.content.abort_multipart(&stage, &upload).await {
                    crate::log(&format!("import {run}: stage not aborted: {x}"));
                }
                return Err(e);
            }
        };
        self.content
            .complete_multipart(&stage, &upload, parts)
            .await
            .map_err(problem)?;
        let metrics = hasher.metrics(size, mime, kind);
        self.scratch.borrow_mut().insert(
            run.clone(),
            Staged::Parts {
                from: key.to_owned(),
                key: stage,
                metrics: metrics.clone(),
            },
        );
        Ok(metrics)
    }

    /// Reads the rest of `key` after `first` (a whole [`Host::chunk`], already hashed) and
    /// cuts it into parts of `part` bytes, the last shorter, hashing each range in order as it
    /// is read: with `into`, a stage and its upload, each part is uploaded while the range
    /// that makes up the next is read (plan.md T3: two parts in hand at most, the one going
    /// up and the one coming down; `first` is two 8 MiB parts, plan.md V2); without (a dry
    /// run), it is dropped once hashed. A read shorter than asked is the object's last. Both
    /// futures are awaited to the end before a failure is answered, so the caller's abort
    /// comes after the last part. Answers the size and the parts uploaded.
    async fn stage_parts(
        &self,
        src: &pigeon_buckets_s3::Source,
        key: &str,
        part: u64,
        into: Option<(&str, &str)>,
        first: Vec<u8>,
        hasher: &mut Hashes,
    ) -> Result<(u64, Vec<(u16, String)>), Problems> {
        let s3 = self.s3();
        let env = self.clock.env();
        let read = |at: u64, want: u64| {
            let env = &env;
            let s3 = &s3;
            async move {
                if want == 0 {
                    return Ok(None);
                }
                s3.read(env, src, key, at, want)
                    .await
                    .map(|b| Some((want, b.unwrap_or_default())))
            }
        };
        let mut parts = Vec::new();
        let mut size = first.len() as u64;
        let mut more = size >= self.chunk;
        let mut held = first;
        let mut number = 0u16;
        loop {
            // A part larger than the first read: filled before it goes up.
            while more && (held.len() as u64) < part {
                let Some((want, b)) = read(size, part - held.len() as u64).await? else {
                    break;
                };
                hasher.update(&b);
                size += b.len() as u64;
                more = b.len() as u64 == want;
                if b.is_empty() {
                    break;
                }
                held.extend_from_slice(&b);
            }
            if held.is_empty() {
                break;
            }
            let rest = match usize::try_from(part) {
                Ok(p) if held.len() > p => {
                    let rest = held.split_off(p);
                    held.shrink_to_fit();
                    rest
                }
                _ => Vec::new(),
            };
            let body = std::mem::replace(&mut held, rest);
            number = number
                .checked_add(1)
                .filter(|n| u64::from(*n) <= PARTS_MAX)
                .ok_or_else(|| problem(format!("more than {PARTS_MAX} parts")))?;
            let want = if more {
                part.saturating_sub(held.len() as u64)
            } else {
                0
            };
            let next = read(size, want);
            let next = match into {
                Some((stage, upload)) => {
                    let (sent, next) =
                        join(self.content.upload_part(stage, upload, number, body), next).await;
                    parts.push((number, sent.map_err(problem)?));
                    next?
                }
                None => {
                    drop(body);
                    next.await?
                }
            };
            if let Some((want, b)) = next {
                // Hashed after the ranges before it, so in order.
                hasher.update(&b);
                size += b.len() as u64;
                more = b.len() as u64 == want;
                if held.is_empty() {
                    held = b;
                } else {
                    held.extend_from_slice(&b);
                }
            }
        }
        Ok((size, parts))
    }

    /// The object or member run `job` holds for `from`, staged again from the source when
    /// the isolate lost it (an object of `size` bytes, so in the same parts); refused when
    /// the source's bytes are not the ones decided on. A zip being walked is held at its
    /// [`zip_slot`].
    async fn staged(
        &self,
        job: &JobSpec,
        from: Held<'_>,
        size: u64,
        sha256: &str,
    ) -> Result<Staged, Problems> {
        let run = &job.run;
        let name = from.name();
        let held = {
            let scratch = self.scratch.borrow();
            scratch
                .get(run)
                .filter(|s| s.from() == name)
                .or_else(|| scratch.get(&zip_slot(run)).filter(|s| s.from() == name))
                .cloned()
        };
        let s = match held {
            Some(s) => s,
            None => {
                match from {
                    Held::Object(key) => {
                        self.stage(job, key, size, job.fingerprints).await?;
                    }
                    Held::Member(key, index) => {
                        self.stage_member(job, key, index, u64::MAX, job.fingerprints)
                            .await?;
                    }
                }
                self.scratch
                    .borrow()
                    .get(run)
                    .cloned()
                    .ok_or_else(|| problem("the object was not staged"))?
            }
        };
        if s.metrics().sha256 != sha256 {
            return Err(problem(format!(
                "{} changed at the source since it was read",
                from.key()
            )));
        }
        Ok(s)
    }

    /// Holds the zip staged from `key` at its [`zip_slot`] with its directory: the one held
    /// already, the object in hand, or read again from the source. Refused when its bytes
    /// are not `sha256`'s or it is not held whole (larger than [`SINGLE_MAX`]).
    async fn open(&self, job: &JobSpec, key: &str, sha256: &str) -> Result<Directory, Problems> {
        let run = &job.run;
        let slot = zip_slot(run);
        let held = self.scratch.borrow().get(&slot).and_then(|s| match s {
            Staged::Zip {
                from, metrics, dir, ..
            } if from == key && metrics.sha256 == sha256 => Some(dir.clone()),
            _ => None,
        });
        if let Some(dir) = held {
            return Ok(dir);
        }
        let in_hand = self
            .scratch
            .borrow()
            .get(run)
            .is_some_and(|s| s.from() == key);
        if !in_hand {
            // A zip opened is held whole, so its listed size is no matter: a chunk's.
            self.stage(job, key, self.chunk, false).await?;
        }
        let Some(staged) = self.scratch.borrow_mut().remove(run) else {
            return Err(problem("the zip was not staged"));
        };
        let Staged::Memory { bytes, metrics, .. } = staged else {
            let read = matches!(staged, Staged::Read { .. });
            self.scratch.borrow_mut().insert(run.clone(), staged);
            return Err(problem(if read {
                format!("{key} is too large to open, and a dry run does not stage it")
            } else {
                format!("{key} is too large to open")
            }));
        };
        if metrics.sha256 != sha256 {
            return Err(problem(format!(
                "{key} changed at the source since it was read"
            )));
        }
        let dir = pigeon_content_archive::directory(&bytes)
            .map_err(|f| problem(format!("{key}'s directory does not read ({f:?})")))?;
        self.scratch.borrow_mut().insert(
            slot,
            Staged::Zip {
                from: key.to_owned(),
                bytes,
                metrics,
                dir: dir.clone(),
            },
        );
        Ok(dir)
    }

    /// Inflates member `index` (at most `size` bytes) of the zip from `key` that run `job`
    /// walks, and hashes it as [`Host::stage`] does an object, held as the run's object in
    /// hand. The zip is read again from the source when the isolate lost it.
    async fn stage_member(
        &self,
        job: &JobSpec,
        key: &str,
        index: u64,
        size: u64,
        print: bool,
    ) -> Result<Metrics, Problems> {
        let run = &job.run;
        self.drop_held(run).await;
        let walked = self
            .scratch
            .borrow()
            .get(&zip_slot(run))
            .is_some_and(|s| matches!(s, Staged::Zip { from, .. } if from == key));
        if !walked {
            let sha = self.stage(job, key, self.chunk, false).await?.sha256;
            self.open(job, key, &sha).await?;
        }
        let bytes = {
            let scratch = self.scratch.borrow();
            let Some(Staged::Zip { bytes, dir, .. }) = scratch.get(&zip_slot(run)) else {
                return Err(problem("the zip is not held"));
            };
            let entry = usize::try_from(index)
                .ok()
                .and_then(|i| dir.entries.get(i))
                .ok_or_else(|| problem(format!("{key} has no member {index}")))?;
            pigeon_content_archive::zip::member(bytes, entry, size.min(entry.raw.size))
                .map_err(|f| problem(format!("member {index} of {key} does not read ({f:?})")))?
        };
        let mut hasher = Hashes::default();
        hasher.update(&bytes);
        let (mime, kind) = sniff(&bytes[..bytes.len().min(pigeon_content::SNIFF_BYTES)]);
        let mut metrics = hasher.metrics(bytes.len() as u64, mime, kind);
        if print {
            metrics.simhash = fingerprint(kind, &bytes);
        }
        self.scratch.borrow_mut().insert(
            run.clone(),
            Staged::Memory {
                from: member_from(key, index),
                bytes,
                metrics: metrics.clone(),
            },
        );
        Ok(metrics)
    }

    /// What is at `key` already: the same bytes (and the same BLAKE3, when both carry one) is
    /// done; anything else is a conflict.
    async fn already(
        &self,
        key: &str,
        size: u64,
        sha256: &str,
        blake3: Option<&str>,
    ) -> Result<(), Problems> {
        match self.content.head(key).await.map_err(problem)? {
            Some(h) if h.matches_bytes(size, sha256, blake3) => Ok(()),
            Some(_) => Err(problem(format!(
                "{key} was written by another writer, with other bytes or none attested"
            ))),
            None => Err(problem(format!("{key} was not written"))),
        }
    }

    /// Writes the staged object to `key`, create-only, carrying its SHA-256 and BLAKE3, and
    /// checks it there. A `blake3` asked for must be the staged object's.
    async fn put(
        &self,
        job: &JobSpec,
        held: Held<'_>,
        key: &str,
        size: u64,
        sha256: &str,
        blake3: Option<&str>,
    ) -> Result<(), Problems> {
        let from = held.key();
        let staged = self.staged(job, held, size, sha256).await?;
        let b3 = staged.metrics().blake3.clone();
        if let (Some(asked), Some(held)) = (blake3, b3.as_deref())
            && asked != held
        {
            return Err(problem(format!(
                "{from} changed at the source since it was read"
            )));
        }
        let b3 = b3.as_deref().or(blake3);
        match staged {
            Staged::Read { .. } => {
                return Err(problem(format!(
                    "{from} was read for a dry run and not staged: a dry run puts nothing"
                )));
            }
            Staged::Memory { bytes, metrics, .. } | Staged::Zip { bytes, metrics, .. } => {
                if bytes.len() as u64 != size {
                    return Err(problem(format!(
                        "{from} is {} bytes, not {size}",
                        bytes.len()
                    )));
                }
                let made = self
                    .content
                    .create(key, bytes, &metrics.mime, Some(sha256), b3)
                    .await
                    .map_err(problem)?;
                if !made {
                    // Something was there: the same bytes (a batch asked again) is done.
                    return self.already(key, size, sha256, b3).await;
                }
            }
            Staged::Parts {
                key: stage,
                ref metrics,
                ..
            } => {
                if metrics.size != size {
                    return Err(problem(format!(
                        "{from} is {} bytes, not {size}",
                        metrics.size
                    )));
                }
                if self.content.head(key).await.map_err(problem)?.is_some() {
                    return self.already(key, size, sha256, b3).await;
                }
                self.copy_parts(&stage, key, size, (sha256, b3), &metrics.mime)
                    .await?;
            }
        }
        self.already(key, size, sha256, b3).await?;
        match held {
            // A member written: the zip it is in is still walked.
            Held::Member(..) => self.drop_held(&job.run).await,
            Held::Object(_) => self.drop_stage(&job.run).await,
        }
        Ok(())
    }

    /// Copies the stage at `stage` to `key` part by part ([`Host::part_of`] `size`, plan.md
    /// V2), hashing on the way; completed only when the bytes are `sha256`'s. Part *n* goes up
    /// while part *n+1* of the stage is read (plan.md T3: two parts in hand at most). The
    /// content bucket is bound to the Worker as R2, which has no copy: the bytes cross the
    /// network again (see plan.md, "Found on the way (T3)").
    async fn copy_parts(
        &self,
        stage: &str,
        key: &str,
        size: u64,
        (sha256, blake3): (&str, Option<&str>),
        mime: &str,
    ) -> Result<(), Problems> {
        let upload = self
            .content
            .start_multipart(key, mime, Some(sha256), blake3)
            .await
            .map_err(problem)?;
        let mut hasher = Sha256::new();
        let mut parts = Vec::new();
        let part = (self.part_of)(size).max(1);
        let read = |offset: u64| async move {
            let len = part.min(size - offset);
            let bytes = self.content.read(stage, offset, len).await?;
            if bytes.len() as u64 != len {
                return Err(format!("the stage of {key} is short"));
            }
            Ok(bytes)
        };
        let copied: Result<(), String> = async {
            let mut held = if size > 0 { Some(read(0).await?) } else { None };
            let mut offset = 0u64;
            let mut number = 1u16;
            while let Some(bytes) = held.take() {
                hasher.update(&bytes);
                let end = offset + bytes.len() as u64;
                let next = async {
                    if end < size {
                        read(end).await.map(Some)
                    } else {
                        Ok(None)
                    }
                };
                let (sent, next) =
                    join(self.content.upload_part(key, &upload, number, bytes), next).await;
                parts.push((number, sent?));
                held = next?;
                offset = end;
                number = number.saturating_add(1);
            }
            Ok(())
        }
        .await;
        let whole = copied.and_then(|_| {
            if hex::encode(hasher.finalize()) == sha256 {
                Ok(())
            } else {
                Err(format!("the stage of {key} does not hash to its SHA-256"))
            }
        });
        if let Err(e) = whole {
            if let Err(x) = self.content.abort_multipart(key, &upload).await {
                crate::log(&format!("import: upload to {key} not aborted: {x}"));
            }
            return Err(problem(e));
        }
        self.content
            .complete_multipart(key, &upload, parts)
            .await
            .map_err(problem)
    }

    /// Writes a manifest part, create-only (the same bytes again is done), and indexes its
    /// lines that hold bytes in the space. A dry run indexes nothing.
    async fn write(&self, job: &JobSpec, key: &str, body: &str) -> Result<(), Problems> {
        let bytes = body.as_bytes().to_vec();
        let sha = sha256_hex(&bytes);
        let made = self
            .content
            .create(key, bytes, "application/x-ndjson", Some(&sha), None)
            .await
            .map_err(problem)?;
        if !made {
            let there = self.content.get(key).await.map_err(problem)?;
            if there.as_deref() != Some(body.as_bytes()) {
                return Err(problem(format!("another part is at {key}")));
            }
        }
        if job.dry_run {
            return Ok(());
        }
        let lines = pigeon_content_manifest::parse(body)
            .map_err(|(n, e)| problem(format!("line {n} of {key} does not read: {e}")))?;
        for l in lines {
            let holds = matches!(
                l.verdict,
                Verdict::Upload | Verdict::Duplicate | Verdict::Unchanged | Verdict::NotKept
            );
            if !holds || l.member.is_some() || !valid_sha256(&l.sha256) {
                continue;
            }
            let flags = l
                .flags
                .iter()
                .filter_map(|f| serde_json::to_value(f).ok())
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            let known = Known {
                etag: l.origin.etag.clone(),
                size: l.size,
                sha256: l.sha256.clone(),
                blake3: Some(l.blake3.clone()).filter(|b| !b.is_empty()),
                mime: l.mime.clone(),
                kind: l.kind,
                flags,
            };
            self.db
                .index(&l.origin.account, &l.origin.bucket, &l.origin.key, &known)
                .map_err(problem)?;
        }
        Ok(())
    }
}

/// Where the run of `row` is kept: at `shard_key` for a shard of a sharded run.
fn kept_key(row: &RunRow) -> String {
    if row.parent.is_some() {
        shard_key(&row.run)
    } else {
        run_key(&row.run)
    }
}

/// The run ids of `count` shards of `parent`.
fn shard_ids(parent: &str, count: u32) -> Vec<String> {
    (0..count)
        .map(|i| pigeon_buckets_import::shard_run(parent, i))
        .collect()
}

/// Shard `index`'s part of an approved budget split between `count` shards: bytes and writes
/// by `buckets.import::split` (adding up to the approved), the full minutes.
pub fn split_budget(b: &RunBudget, count: u32, index: u32) -> RunBudget {
    let part = |v: Option<u64>| v.map(|v| pigeon_buckets_import::split(v, count, index));
    RunBudget {
        writes: part(b.writes),
        bytes: part(b.bytes),
        minutes: b.minutes,
    }
}

/// The bytes a held object keeps in the isolate: its bytes in memory, none for one staged in
/// parts or only read.
fn in_memory(s: &Staged) -> u64 {
    match s {
        Staged::Memory { bytes, .. } | Staged::Zip { bytes, .. } => bytes.len() as u64,
        Staged::Parts { .. } | Staged::Read { .. } => 0,
    }
}

/// A sharded run's status from its shards': running while any is queued, running or
/// stopping; else idle, stopped, failed, done, the first any is in; abandoned when all are.
pub fn together_status(shards: &[Status]) -> Status {
    if shards
        .iter()
        .any(|s| matches!(s, Status::Queued | Status::Running | Status::Stopping))
    {
        return Status::Running;
    }
    if !shards.is_empty() && shards.iter().all(|s| *s == Status::Abandoned) {
        return Status::Abandoned;
    }
    [Status::Idle, Status::Stopped, Status::Failed]
        .into_iter()
        .find(|w| shards.contains(w))
        .unwrap_or(Status::Done)
}
