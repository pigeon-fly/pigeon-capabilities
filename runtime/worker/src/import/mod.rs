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
//! - **Slices.** The alarm steps each running run in turn for at most [`SLICE_MS`] or
//!   [`SLICE_EFFECTS`] batches, whichever comes first, then saves its snapshot (and at every
//!   `checkpoint` effect), keeps the run's record (`status`, `progress`, `updated_ms`,
//!   `error`) and re-arms: at once while work remains, at a `sleep`'s end, or after
//!   [`SWEEP_MS`] to look for runs again. A slice is never cut inside a batch: the batch's
//!   outcome is given to the machine first, so a resumed slice asks for its next effects,
//!   and asking again for a batch saved pending is safe because every write is idempotent
//!   (create-only, or the same bytes).
//! - **Resuming.** A run's snapshot is resumed by `decide_resume` within the selection's pin;
//!   one idle past `buckets.import::MAX_IDLE_MS` is kept `idle` until the owner starts it
//!   again.
//! - **Effects.** `list` (`buckets.s3`'s signed `ListObjectsV2`, sent by `fetch`), `lookup`
//!   (the index in SQLite), `stage` (read with ranged `GET`s of [`SINGLE_MAX`], hashed with
//!   SHA-256 and BLAKE3: an object that fits one is kept in memory, and fingerprinted with
//!   SimHash when the job asks and it is a text; a larger one is streamed into a multipart
//!   upload at [`stage_key`] in the content bucket while it is hashed, each range read while
//!   the one before it goes up as a part; in a dry run, which never puts nor opens it, only
//!   read and hashed), `open` (a zip staged in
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
//!   beside `progress` at each slice ([`Host::keep`]), so a running run's figures are at most
//!   a slice old. A run continuing another (`job.resume`) starts from that run's timings,
//!   read from its record, so a restart from a checkpoint adds up too.
//!
//! Limits that shape it (Cloudflare's, as of this writing; check them on a live Worker):
//! a Worker isolate has 128 MB of memory, so at most one object of up to 16 MiB is held per
//! run, or, for a larger one being staged or put, two 16 MiB parts (one going up while the
//! next is read: plan.md T3); a Durable Object alarm has 15 minutes of wall time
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

use std::cell::RefCell;
use std::collections::BTreeMap;

use futures_util::future::join;
use pigeon_buckets::Keys;
use pigeon_buckets_import::{
    Answer, Ask, Effect, Import, JobSpec, MAX_IDLE_MS, Outcome, SourceSpec,
};
use pigeon_content::{Blake3, Kind, Known, Metrics, Verdict, simhash, sniff, valid_sha256};
use pigeon_content_archive::Directory;
use pigeon_content_manifest::{Report, RunState, Timings};
use pigeon_kit::machine::{Common, Offered, Progress, Reply, Resume, decide_resume};
use pigeon_kit::problem::Code;
use pigeon_kit::{Problem, Problems, Requirement, Run, Snapshot, Step};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::console::imports::Status;
use crate::console::writes::import_start::Queued;
use crate::console::writes::{RUNS, run_key};
use crate::store::{Store, get_json, update};
use ports::{Clock, Content, Db, Fetch, RunRow};
use s3::S3;

pub use pigeon_buckets_import::SINGLE_MAX;

/// The longest an alarm steps runs, in wall time: well under the alarm's 15 minutes and,
/// with I/O waiting most of it, under its default 30 s of CPU.
pub const SLICE_MS: i64 = 20_000;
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
    /// Bytes read per request, and the parts staged and put: [`SINGLE_MAX`].
    pub chunk: u64,
    pub slice_ms: i64,
    pub slice_effects: usize,
    /// Each step executed and the outcome given to it, for tests.
    pub trace: Option<&'a Trace>,
    /// Asked before each of the import's own effects runs, for tests: a failure it answers
    /// is the effect's.
    pub fault: Option<&'a Fault<'a>>,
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
            slice_ms: SLICE_MS,
            slice_effects: SLICE_EFFECTS,
            trace: None,
            fault: None,
        }
    }

    /// Whether the space may run `job` here: a run id that names its keys, this space's content
    /// bucket written, and the bucket the selection names read, within its prefix.
    pub fn admit(&self, job: &JobSpec) -> Result<(), String> {
        // The rest of the job is the machine's to check: one that does not is recorded failed.
        if !pigeon_content_manifest::valid_run(&job.run) {
            return Err("a run id is 1 to 96 of a-z, 0-9 and -".into());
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
        let run = q.run.clone();
        let now = self.clock.now_ms();
        if !matches!(q.status.as_str(), "queued" | "stopping") {
            return Ok(format!("run {run} is {}", q.status));
        }
        let admitted = if q.job.run == run {
            self.admit(&q.job)
        } else {
            Err(format!("the job is run {}, kept as {run}", q.job.run))
        };
        if self.db.row(&run)?.is_some() {
            return Ok(format!("run {run} is taken"));
        }
        let mut row = RunRow::running(&run, now);
        row.etag = etag;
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
    /// and timings, when, and why it failed. A failure to keep it is logged: the next slice
    /// keeps it again.
    async fn keep(
        &self,
        run: &str,
        status: Status,
        progress: Option<(Progress, Timings)>,
        error: Option<String>,
    ) {
        let now = self.clock.now_ms();
        let r = update(self.state, &run_key(run), |q: &mut Queued| {
            q.status = if status == Status::Running && q.status == Status::Stopping.word() {
                Status::Stopping.word().to_owned()
            } else {
                status.word().to_owned()
            };
            if let Some((p, t)) = &progress {
                q.progress = Some(p.clone());
                q.timings = Some(t.clone()).filter(|t| !t.is_empty());
            }
            q.updated_ms = Some(now);
            if error.is_some() {
                q.error = error.clone();
            }
            Ok(true)
        })
        .await;
        if let Err(e) = r {
            crate::log(&format!("import {run}: its record was not kept: {e}"));
        }
    }

    /// Takes every kept run that is `queued`, and marks to stop every running one kept
    /// `stopping`. A record whose etag is the one last seen is not read again.
    pub async fn pick_up(&self) -> Result<(), String> {
        for l in self.state.list(RUNS).await? {
            let Some(run) = l
                .key
                .strip_prefix(RUNS)
                .and_then(|k| k.strip_suffix(".json"))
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
            let (q, etag) = match get_json::<S, Queued>(self.state, &l.key).await {
                Ok(Some(got)) => got,
                Ok(None) => continue,
                Err(e) => {
                    crate::log(&format!("import {run}: {e}"));
                    continue;
                }
            };
            match row {
                None => {
                    let said = self.take(q, Some(etag), false).await?;
                    crate::log(&format!("import: {said}"));
                }
                Some(mut r) => {
                    if r.status == Status::Running && q.status == Status::Stopping.word() {
                        self.db.ask_stop(&r.run)?;
                    }
                    r.etag = Some(etag);
                    self.db.put_row(&r)?;
                }
            }
        }
        Ok(())
    }

    /// The alarm: picks up kept runs, steps each due run for a slice, and answers when to
    /// run again (Unix ms; now when work remains).
    pub async fn alarm(&self) -> Result<i64, String> {
        if let Err(e) = self.pick_up().await {
            crate::log(&format!("import: kept runs not read: {e}"));
        }
        let start = self.clock.now_ms();
        let deadline = start + self.slice_ms;
        let mut budget = self.slice_effects;
        let mut due: Vec<RunRow> = self
            .db
            .rows()?
            .into_iter()
            .filter(|r| r.due(start))
            .collect();
        due.sort_by_key(|r| r.updated_ms);
        for row in due {
            if self.clock.now_ms() >= deadline || budget == 0 {
                break;
            }
            let run = row.run.clone();
            if let Err(e) = self.slice(row, deadline, &mut budget).await {
                crate::log(&format!("import {run}: {e}"));
            }
        }
        let now = self.clock.now_ms();
        let next = self
            .db
            .rows()?
            .iter()
            .filter(|r| r.status == Status::Running)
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
            let Some((q, _)) = get_json::<S, Queued>(self.state, &run_key(&row.run)).await? else {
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
        match get_json::<S, Queued>(self.state, &run_key(&r.run)).await {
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

    /// Steps one run until it ends, sleeps, or the slice is spent.
    async fn slice(
        &self,
        mut row: RunRow,
        deadline: i64,
        budget: &mut usize,
    ) -> Result<(), String> {
        let Some(mut run) = self.load(&mut row).await? else {
            return Ok(());
        };
        let mut outcome: Option<Outcome> = row
            .answer
            .take()
            .and_then(|a| serde_json::from_str(&a).ok());
        row.wake_ms = None;
        let mut stopped = false;
        let mut first = true;
        let ended = loop {
            if !stopped && self.db.stop_asked(&row.run)? {
                run.machine.stop_now();
                stopped = true;
            }
            let given = outcome.take();
            let traced = given.as_ref().map(|o| json!(o));
            let step = run.step(&self.clock.env(), given);
            if let Some(t) = self.trace
                && let Some(last) = t.borrow_mut().last_mut()
                && last.1.is_none()
            {
                last.1 = traced;
            }
            match step {
                Step::Done(report) => {
                    self.traced(json!({ "done": report }));
                    break Some(report);
                }
                Step::Wait => break None,
                Step::Do(keyed) => {
                    if !first && (self.clock.now_ms() >= deadline || *budget == 0) {
                        break None;
                    }
                    first = false;
                    *budget = budget.saturating_sub(1);
                    let effects: Vec<Effect> = keyed.into_iter().map(|k| k.effect).collect();
                    self.traced(json!({ "do": effects }));
                    match self.execute(&mut run, &effects).await {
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
        self.save(&run)?;
        row.updated_ms = self.clock.now_ms();
        // The run's figures as they are now, not as at its last page (plan.md T0).
        let env = self.clock.env();
        let progress = Some((run.machine.progress(&env), run.machine.timings_now(&env)));
        match ended {
            Some(report) => self.finish(row, &report, progress).await,
            None => {
                self.db.put_row(&row)?;
                self.keep(&row.run, Status::Running, progress, None).await;
                Ok(())
            }
        }
    }

    fn traced(&self, step: Value) {
        if let Some(t) = self.trace {
            t.borrow_mut().push((step, None));
        }
    }

    /// A run that ended: its status from the report's state.
    async fn finish(
        &self,
        mut row: RunRow,
        report: &Report,
        progress: Option<(Progress, Timings)>,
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
                // The record keeps the run's progress as it is at the slice's end.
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
                    run.machine.timed(ask.name(), ms, bytes);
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
                fingerprint,
                member: None,
                ..
            } => {
                let metrics = self.stage(job, key, *fingerprint).await?;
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
    /// [`Host::chunk`], else into parts at its [`stage_key`]. With `print`, a text held in
    /// memory gets its SimHash too (one staged in parts does not: it is never held whole).
    ///
    /// A dry run reads a larger object in ranges and hashes it without staging it
    /// ([`Staged::Read`]): it never puts or opens one, and the metrics are the same, so the
    /// machine answers as it would have, and nothing is written under [`STAGE`].
    async fn stage(&self, job: &JobSpec, key: &str, print: bool) -> Result<Metrics, Problems> {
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
        if job.dry_run {
            let (size, _) = self.stage_parts(src, key, None, first, &mut hasher).await?;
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
            .stage_parts(src, key, Some((&stage, &upload)), first, &mut hasher)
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

    /// Reads the rest of `key` after `first` (already hashed), hashing each range in order:
    /// with `into`, a stage and its upload, each range is uploaded as a part of it while the
    /// next is read (plan.md T3: two ranges in hand at most, the one going up and the one
    /// coming down); without (a dry run), it is dropped once hashed. Both futures are awaited
    /// to the end before a failure is answered, so the caller's abort comes after the last
    /// part. Answers the size and the parts uploaded.
    async fn stage_parts(
        &self,
        src: &pigeon_buckets_s3::Source,
        key: &str,
        into: Option<(&str, &str)>,
        first: Vec<u8>,
        hasher: &mut Hashes,
    ) -> Result<(u64, Vec<(u16, String)>), Problems> {
        let s3 = self.s3();
        let mut parts = Vec::new();
        let mut size = 0u64;
        let mut number = 1u16;
        let mut chunk = first;
        loop {
            let n = chunk.len() as u64;
            size += n;
            let at = size;
            let next = async {
                if n < self.chunk {
                    return Ok(None);
                }
                s3.read(&self.clock.env(), src, key, at, self.chunk).await
            };
            let next = match into {
                Some((stage, upload)) => {
                    let (sent, next) =
                        join(self.content.upload_part(stage, upload, number, chunk), next).await;
                    parts.push((number, sent.map_err(problem)?));
                    next?
                }
                None => next.await?,
            };
            match next {
                Some(b) if !b.is_empty() => {
                    // Hashed after the part before it, so in order.
                    hasher.update(&b);
                    chunk = b;
                    number = number
                        .checked_add(1)
                        .filter(|n| *n <= 10_000)
                        .ok_or_else(|| problem("more than 10000 parts"))?;
                }
                _ => break,
            }
        }
        Ok((size, parts))
    }

    /// The object or member run `job` holds for `from`, staged again from the source when
    /// the isolate lost it; refused when the source's bytes are not the ones decided on. A
    /// zip being walked is held at its [`zip_slot`].
    async fn staged(
        &self,
        job: &JobSpec,
        from: Held<'_>,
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
                        self.stage(job, key, job.fingerprints).await?;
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
            self.stage(job, key, false).await?;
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
            let sha = self.stage(job, key, false).await?.sha256;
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
        let staged = self.staged(job, held, sha256).await?;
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

    /// Copies the stage at `stage` to `key` part by part, hashing on the way; completed only
    /// when the bytes are `sha256`'s. Part *n* goes up while part *n+1* of the stage is read
    /// (plan.md T3: two parts in hand at most). The content bucket is bound to the Worker as
    /// R2, which has no copy: the bytes cross the network again (see plan.md, "Found on the
    /// way (T3)").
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
        let read = |offset: u64| async move {
            let len = self.chunk.min(size - offset);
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
