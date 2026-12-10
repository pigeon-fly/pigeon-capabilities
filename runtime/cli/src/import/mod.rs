//! `pigeon import`: `buckets.import`'s host on the person's machine (plan.md B8), the same
//! machine and snapshots as the Worker's `Importer` (`runtime/worker/src/import`), so a job
//! behaves the same here as there. Written against [`ports`], so it runs natively in tests.
//!
//! - **Source.** A folder on this machine ([`folder::Folder`], listed in the shape of an S3
//!   listing) or an S3-compatible bucket ([`s3::Bucket`], with the person's key from the
//!   environment, held in memory only).
//! - **Destination.** The space's `CONTENT` bucket over R2's S3 API ([`s3::R2`]): blobs under
//!   `blobs/sha256/…` create-only (`If-None-Match: *`, `x-amz-meta-sha256`, the payload hash
//!   signed), verified by a `HEAD` after; an object of [`SINGLE_MAX`] or more in parts; the run's
//!   files under `ingest/runs/<run>/`, exactly as the Worker writes them.
//! - **Staging.** An object under [`SINGLE_MAX`] is held in memory; a larger one is hashed where
//!   it is (a folder's file) or streamed to a file in the run's folder (a bucket's object), and
//!   put from there in parts, hashed again on the way. Not in the bucket's `ingest/stage/`, as
//!   the Worker must: this machine has a disk.
//! - **The index** ([`state::IndexFile`]): what the space holds of each source key, kept by this
//!   machine as JSON lines, updated from each manifest part written (not in a dry run), so a
//!   second run over an unchanged source records every object `unchanged`. It is this machine's,
//!   apart from the `Importer`'s.
//! - **Snapshots** ([`state::RunDir`]): saved before and after every batch that writes to the
//!   bucket (a blob, a manifest part), at each `checkpoint` effect, and otherwise at most every [`SAVE_MS`], so
//!   a run killed resumes from its last batch (`pigeon import --resume <run>`). A batch asked
//!   again is safe, every write being create-only or the same bytes; what is done again after a
//!   kill is at most the batch in flight and the reads since the last save (listing, lookups,
//!   stages, heads), never a write, so no object is written or recorded twice and each keeps
//!   its verdict.
//! - **Resuming** follows `decide_resume` within the space's pin of `buckets.import` ([`resume`]):
//!   a pigeon upgraded within the pin resumes the run; one the pin does not allow refuses it.
//!   Unlike the Worker, which drains a run on the version that wrote it, a run outside the pin
//!   is resumed only with `--drain`: here a person is at the terminal to choose.
//! - **Stopping.** Ctrl-C (or a stop file, `pigeon import stop <run>`) calls
//!   `Import::stop_now`: the object in hand is finished, the part and checkpoint written, and
//!   the report says `stopped`. `--resume` continues a stopped run as a new run from its
//!   checkpoint, as the console's restart does.

pub mod command;
pub mod folder;
pub mod ports;
pub mod s3;
pub mod state;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

use pigeon_buckets_import::{
    Answer, Ask, Effect, File, Import, JobSpec, MAX_IDLE_MS, Outcome, SourceSpec,
};
use pigeon_content::{Known, Metrics, Verdict, sniff, valid_sha256};
use pigeon_content_manifest::Report;
use pigeon_kit::machine::{Common, Offered, Reply, Resume, decide_resume};
use pigeon_kit::problem::Code;
use pigeon_kit::{Problem, Problems, Requirement, Run, Snapshot, Step};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use ports::{Clock, Content, Index, Source};
use state::RunDir;

pub use pigeon_buckets_import::SINGLE_MAX;

/// What the local importer refuses or fails with.
pub const IMPORT: Code = Code::new("runtime.import");

/// The longest a run steps between snapshots when nothing else saves one.
pub const SAVE_MS: i64 = 1_000;

fn problem(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(IMPORT, message))
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The space's selection of `buckets.import`: its pin and its options.
#[derive(Clone, Debug, Default)]
pub struct Selected {
    pub pin: Option<Requirement>,
    pub options: Map<String, Value>,
}

/// The version of `buckets.import` this pigeon carries.
pub fn ours() -> Offered {
    Offered::of::<Import>()
}

/// Whether the space may run `job` from here: a run id that names its keys, this space's content
/// bucket written, the space selecting `buckets.import` at a pin this pigeon's version meets,
/// and a bucket source the one the selection names, within its prefix (as the Worker's
/// `Host::admit`). A folder is the person's own: any folder is read.
pub fn admit(
    space: &str,
    selected: Option<&Selected>,
    content_bucket: Option<&str>,
    job: &JobSpec,
) -> Result<(), String> {
    if !pigeon_content_manifest::valid_run(&job.run) {
        return Err("a run id is 1 to 96 of a-z, 0-9 and -".into());
    }
    if job.space != space {
        return Err(format!("the job writes to {}, not {space}", job.space));
    }
    let Some(sel) = selected else {
        return Err(format!(
            "{space} does not select buckets.import: its record needs \
             [capabilities.\"buckets.import\"]"
        ));
    };
    let v = ours().version;
    if let Some(pin) = &sel.pin
        && !pin.matches(&v)
    {
        return Err(format!(
            "the space pins buckets.import {pin}; this pigeon carries {v}"
        ));
    }
    if let SourceSpec::S3(src) = &job.source {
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
    }
    match content_bucket {
        Some(b) if b == job.dest.bucket => Ok(()),
        Some(b) => Err(format!(
            "the job writes to {}, not the space's content bucket {b}",
            job.dest.bucket
        )),
        None => Err("the space has no content bucket ([buckets] content)".into()),
    }
}

/// Resumes `snapshot` within `pin` (`decide_resume`, offered only this pigeon's version): on
/// it when the pin allows it and it takes the snapshot; with `drain`, on the version that wrote
/// it when that is this one. `restart` resumes a run idle past `MAX_IDLE_MS`.
pub fn resume(
    snapshot: Snapshot,
    pin: Option<&Requirement>,
    now_ms: i64,
    restart: bool,
    drain: bool,
) -> Result<Run<Import>, String> {
    let ours = ours();
    let max_idle = (!restart).then_some(MAX_IDLE_MS);
    let written = snapshot.version;
    let pinned = pin.map_or_else(|| "any version".to_owned(), ToString::to_string);
    match decide_resume(&snapshot, pin, &[ours], now_ms, max_idle) {
        Resume::On { .. } => {}
        Resume::Drain { version } if drain && version == ours.version => {}
        Resume::Drain { version } => {
            return Err(format!(
                "the space pins buckets.import {pinned}, which this pigeon's {} does not meet; \
                 the run was written by {written}. Upgrade pigeon within the pin, or finish the \
                 run on {version} with --drain",
                ours.version
            ));
        }
        Resume::Idle(p) => {
            return Err(format!("{p}: start it again with --restart, or leave it"));
        }
        Resume::Corrupt(p) | Resume::Stranded(p) => return Err(p.to_string()),
    }
    Run::<Import>::resume(snapshot).map_err(|p| format!("it does not resume: {p}"))
}

/// The object a run holds between `stage` and `put`. Kept in memory only: one lost with the
/// process is staged again when it is put.
#[derive(Clone, Debug)]
pub enum Staged {
    /// Under the part size, in memory.
    Memory {
        from: String,
        bytes: Vec<u8>,
        metrics: Metrics,
    },
    /// A file: the folder's own (`temp` false), or one staged in the run's folder.
    File {
        from: String,
        path: std::path::PathBuf,
        temp: bool,
        metrics: Metrics,
    },
}

impl Staged {
    fn from(&self) -> &str {
        match self {
            Staged::Memory { from, .. } | Staged::File { from, .. } => from,
        }
    }

    fn metrics(&self) -> &Metrics {
        match self {
            Staged::Memory { metrics, .. } | Staged::File { metrics, .. } => metrics,
        }
    }
}

/// Each step executed, and the outcome given to it (for tests).
pub type Trace = RefCell<Vec<(Value, Option<Value>)>>;

/// A fault asked for before an import effect runs (for tests): its failure is the effect's.
pub type Fault<'a> = dyn Fn(&Ask) -> Option<Problems> + 'a;

/// How a drive ended.
#[derive(Debug)]
pub enum Ended {
    /// The run's report.
    Done(Box<Report>),
    /// Cut dead after [`Host::cut_after`] batches, as a kill (for tests).
    Cut,
}

/// One run's host on this machine.
pub struct Host<'a, C, S, I, K> {
    pub content: &'a C,
    pub source: &'a S,
    pub index: &'a I,
    pub clock: &'a K,
    pub dir: &'a RunDir,
    /// Set when the person stops the run (Ctrl-C): it stops after the object in hand.
    pub stop: &'a AtomicBool,
    /// A folder's listing prefix (a bucket's is its job's).
    pub prefix: String,
    /// Bytes read per request, and the parts staged and put: [`SINGLE_MAX`].
    pub chunk: u64,
    /// The longest between snapshots: [`SAVE_MS`].
    pub save_ms: i64,
    pub scratch: RefCell<Option<Staged>>,
    /// Progress said on stderr.
    pub say: bool,
    /// Each step executed and the outcome given to it, for tests.
    pub trace: Option<&'a Trace>,
    /// Asked before each of the import's own effects runs, for tests.
    pub fault: Option<&'a Fault<'a>>,
    /// Ends the drive dead after this many batches, the last one's outcome lost (for tests).
    pub cut_after: Option<usize>,
}

impl<'a, C, S, I, K> Host<'a, C, S, I, K>
where
    C: Content,
    S: Source,
    I: Index,
    K: Clock,
{
    pub fn new(
        content: &'a C,
        source: &'a S,
        index: &'a I,
        clock: &'a K,
        dir: &'a RunDir,
        stop: &'a AtomicBool,
    ) -> Self {
        Host {
            content,
            source,
            index,
            clock,
            dir,
            stop,
            prefix: String::new(),
            chunk: SINGLE_MAX,
            save_ms: SAVE_MS,
            scratch: RefCell::new(None),
            say: false,
            trace: None,
            fault: None,
            cut_after: None,
        }
    }

    fn save(&self, run: &Run<Import>) -> Result<(), String> {
        let text = serde_json::to_string(&run.snapshot()).map_err(|e| e.to_string())?;
        self.dir.put_snapshot(&text)?;
        let mut rec = self.dir.record()?;
        rec.updated_ms = self.clock.now_ms();
        rec.version = run_version();
        rec.counters = serde_json::to_value(&run.machine.tally.counters).ok();
        self.dir.put_record(&rec)
    }

    fn traced(&self, step: Value) {
        if let Some(t) = self.trace {
            t.borrow_mut().push((step, None));
        }
    }

    /// Steps `run` until it ends (its report), or the test's cut.
    pub async fn drive(&self, run: &mut Run<Import>) -> Result<Ended, String> {
        let mut outcome: Option<Outcome> = None;
        let mut stopped = false;
        let mut batches = 0usize;
        let mut saved_ms = i64::MIN;
        let mut put_last = false;
        loop {
            if !stopped && (self.stop.load(Ordering::SeqCst) || self.dir.stop_asked()) {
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
                    self.save(run)?;
                    self.drop_stage();
                    return Ok(Ended::Done(Box::new(report)));
                }
                Step::Wait => {
                    self.save(run)?;
                    return Err("the run waits with nothing asked".into());
                }
                Step::Do(keyed) => {
                    let effects: Vec<Effect> = keyed.into_iter().map(|k| k.effect).collect();
                    let writes = effects.iter().any(|e| {
                        matches!(
                            e,
                            Effect::Ask(Ask::Put { .. } | Ask::Write { .. })
                                | Effect::Common(Common::Checkpoint)
                        )
                    });
                    let now = self.clock.now_ms();
                    if writes || put_last || now.saturating_sub(saved_ms) >= self.save_ms {
                        self.save(run)?;
                        saved_ms = now;
                    }
                    put_last = effects
                        .iter()
                        .any(|e| matches!(e, Effect::Ask(Ask::Put { .. })));
                    self.traced(json!({ "do": effects }));
                    let (o, sleep) = self.execute(run, &effects).await;
                    batches += 1;
                    if self.cut_after.is_some_and(|n| batches >= n) {
                        return Ok(Ended::Cut);
                    }
                    if let Some(ms) = sleep {
                        self.clock.sleep(ms);
                    }
                    outcome = Some(o);
                }
            }
        }
    }

    /// Runs one batch: each effect in turn; the first failure answers for the batch. Answers the
    /// outcome and how long to wait before giving it.
    async fn execute(&self, run: &Run<Import>, effects: &[Effect]) -> (Outcome, Option<u64>) {
        let job = &run.machine.job;
        let mut answer = None;
        let mut sleep = None;
        for e in effects {
            let done: Result<Option<Answer>, Problems> = match e {
                Effect::Common(Common::Checkpoint) => self.save(run).map(|_| None).map_err(problem),
                Effect::Common(Common::Sleep { ms }) => {
                    sleep = Some(*ms);
                    Ok(None)
                }
                Effect::Common(Common::Progress(p)) => {
                    if self.say {
                        eprintln!("{}: {} {}", job.run, p.done, p.unit);
                    }
                    Ok(None)
                }
                Effect::Common(other) => Err(problem(format!(
                    "pigeon import does not do {}",
                    other.kind()
                ))),
                Effect::Ask(ask) => match self.fault.and_then(|f| f(ask)) {
                    Some(p) => Err(p),
                    None => self.ask(job, ask).await,
                },
            };
            match done {
                Ok(Some(a)) => answer = Some(a),
                Ok(None) => {}
                Err(problems) => {
                    return (Outcome::Reply(Reply::Failed { problems }), sleep);
                }
            }
        }
        (
            answer.map_or(Outcome::Reply(Reply::Done), Outcome::Answer),
            sleep,
        )
    }

    async fn ask(&self, job: &JobSpec, ask: &Ask) -> Result<Option<Answer>, Problems> {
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
                let (a, b) = job.source.account_bucket();
                if (account.as_str(), bucket.as_str(), prefix.as_str())
                    != (a, b, job.source.prefix())
                {
                    return Err(problem("a listing of another source than the job's"));
                }
                let prefix = match &job.source {
                    SourceSpec::S3(s) => s.prefix.as_str(),
                    SourceSpec::Local { .. } => self.prefix.as_str(),
                };
                let (objects, next) = self
                    .source
                    .list(
                        &self.clock.env(),
                        prefix,
                        after.as_deref(),
                        token.as_deref(),
                        *max_keys,
                    )
                    .await?;
                Ok(Some(Answer::Listed { objects, next }))
            }
            Ask::Lookup {
                account,
                bucket,
                keys,
            } => {
                let known = self.index.lookup(account, bucket, keys).map_err(problem)?;
                Ok(Some(Answer::Known { known }))
            }
            Ask::Stage { key, .. } => {
                let metrics = self.stage(key).await?;
                Ok(Some(Answer::Staged { metrics }))
            }
            Ask::Head { key } => {
                let head = self.content.head(key).await.map_err(problem)?;
                Ok(Some(Answer::Head { head }))
            }
            Ask::Put {
                from,
                key,
                size,
                sha256,
                ..
            } => {
                let quarantine = format!("{}{run}/", pigeon_content::QUARANTINE);
                if !key.starts_with(pigeon_content::BLOBS) && !key.starts_with(&quarantine) {
                    return Err(problem(format!(
                        "{key} is not a blob or this run's quarantine"
                    )));
                }
                self.put(from, key, *size, sha256).await.map(|_| None)
            }
            Ask::Write { key, body } => {
                if !key.starts_with(&pigeon_content_manifest::run_prefix(run)) {
                    return Err(problem(format!("{key} is not this run's")));
                }
                self.write(job, key, body).await.map(|_| None)
            }
            Ask::Record { file, key, value } => {
                if !key.starts_with(&pigeon_content_manifest::run_prefix(run)) {
                    return Err(problem(format!("{key} is not this run's")));
                }
                let bytes = serde_json::to_vec(value).map_err(|e| problem(e.to_string()))?;
                self.content
                    .put(key, bytes, "application/json")
                    .await
                    .map_err(problem)?;
                if *file == File::Checkpoint {
                    self.dir.put_checkpoint(value).map_err(problem)?;
                }
                Ok(None)
            }
        }
    }

    /// Lets go of the object held, and a file staged in the run's folder.
    fn drop_stage(&self) {
        if let Some(Staged::File {
            path, temp: true, ..
        }) = self.scratch.borrow_mut().take()
            && let Err(e) = std::fs::remove_file(&path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("a staged file was not removed: {e}");
        }
    }

    /// Reads `key` from the source and hashes it: in memory under [`Host::chunk`]; else where it
    /// is (a folder's file) or into a file in the run's folder.
    async fn stage(&self, key: &str) -> Result<Metrics, Problems> {
        self.drop_stage();
        let env = self.clock.env();
        let first = self
            .source
            .read(&env, key, 0, self.chunk)
            .await?
            .unwrap_or_default();
        let mut hasher = Sha256::new();
        hasher.update(&first);
        let (mime, kind) = sniff(&first[..first.len().min(pigeon_content::SNIFF_BYTES)]);
        let metrics = |size: u64, hasher: Sha256| Metrics {
            size,
            sha256: hex::encode(hasher.finalize()),
            blake3: None,
            mime: mime.clone(),
            kind,
        };
        if (first.len() as u64) < self.chunk {
            let m = metrics(first.len() as u64, hasher);
            *self.scratch.borrow_mut() = Some(Staged::Memory {
                from: key.to_owned(),
                bytes: first,
                metrics: m.clone(),
            });
            return Ok(m);
        }
        let (path, temp) = match self.source.local_path(key) {
            Some(p) => (p, false),
            None => (self.dir.stage_path(key).map_err(problem)?, true),
        };
        let mut out = if temp {
            let mut f = std::fs::File::create(&path)
                .map_err(|e| problem(format!("the stage of {key}: {e}")))?;
            std::io::Write::write_all(&mut f, &first)
                .map_err(|e| problem(format!("the stage of {key}: {e}")))?;
            Some(f)
        } else {
            None
        };
        let mut size = first.len() as u64;
        drop(first);
        let staged: Result<(), Problems> = async {
            loop {
                match self.source.read(&env, key, size, self.chunk).await? {
                    Some(b) if !b.is_empty() => {
                        hasher.update(&b);
                        size += b.len() as u64;
                        if let Some(f) = out.as_mut() {
                            std::io::Write::write_all(f, &b)
                                .map_err(|e| problem(format!("the stage of {key}: {e}")))?;
                        }
                        if (b.len() as u64) < self.chunk {
                            break;
                        }
                    }
                    _ => break,
                }
            }
            Ok(())
        }
        .await;
        if let Err(e) = staged {
            if temp {
                let _ = std::fs::remove_file(&path);
            }
            return Err(e);
        }
        let m = metrics(size, hasher);
        *self.scratch.borrow_mut() = Some(Staged::File {
            from: key.to_owned(),
            path,
            temp,
            metrics: m.clone(),
        });
        Ok(m)
    }

    /// The object held for `from`, staged again when this process lost it; refused when the
    /// source's bytes are not the ones decided on.
    async fn staged(&self, from: &str, sha256: &str) -> Result<Staged, Problems> {
        let held = self
            .scratch
            .borrow()
            .as_ref()
            .filter(|s| s.from() == from)
            .cloned();
        let s = match held {
            Some(s) => s,
            None => {
                self.stage(from).await?;
                self.scratch
                    .borrow()
                    .clone()
                    .ok_or_else(|| problem("the object was not staged"))?
            }
        };
        if s.metrics().sha256 != sha256 {
            return Err(problem(format!(
                "{from} changed at the source since it was read"
            )));
        }
        Ok(s)
    }

    /// What is at `key` already: the same bytes is done; anything else is a conflict.
    async fn already(&self, key: &str, size: u64, sha256: &str) -> Result<(), Problems> {
        match self.content.head(key).await.map_err(problem)? {
            Some(h) if h.matches_bytes(size, sha256, None) => Ok(()),
            Some(_) => Err(problem(format!(
                "{key} was written by another writer, with other bytes or none attested"
            ))),
            None => Err(problem(format!("{key} was not written"))),
        }
    }

    /// Writes the staged object to `key`, create-only, and checks it there.
    async fn put(&self, from: &str, key: &str, size: u64, sha256: &str) -> Result<(), Problems> {
        let staged = self.staged(from, sha256).await?;
        if staged.metrics().size != size {
            return Err(problem(format!(
                "{from} is {} bytes, not {size}",
                staged.metrics().size
            )));
        }
        match staged {
            Staged::Memory { bytes, metrics, .. } => {
                let made = self
                    .content
                    .create(key, bytes, &metrics.mime, Some(sha256))
                    .await
                    .map_err(problem)?;
                if !made {
                    // Something was there: the same bytes (a batch asked again) is done.
                    return self.already(key, size, sha256).await;
                }
            }
            Staged::File { path, metrics, .. } => {
                if self.content.head(key).await.map_err(problem)?.is_some() {
                    return self.already(key, size, sha256).await;
                }
                self.copy_parts(&path, key, size, sha256, &metrics.mime)
                    .await?;
            }
        }
        self.already(key, size, sha256).await?;
        self.drop_stage();
        Ok(())
    }

    /// Uploads the file at `path` to `key` part by part, hashing on the way; completed only when
    /// the bytes are `sha256`'s.
    async fn copy_parts(
        &self,
        path: &std::path::Path,
        key: &str,
        size: u64,
        sha256: &str,
        mime: &str,
    ) -> Result<(), Problems> {
        let upload = self
            .content
            .start_multipart(key, mime, Some(sha256))
            .await
            .map_err(problem)?;
        let mut hasher = Sha256::new();
        let mut parts = Vec::new();
        let copied: Result<(), String> = async {
            let mut f = std::fs::File::open(path).map_err(|e| format!("{key}: {e}"))?;
            let mut offset = 0u64;
            let mut number = 1u16;
            while offset < size {
                let len = self.chunk.min(size - offset);
                let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
                std::io::Read::read_to_end(&mut std::io::Read::take(&mut f, len), &mut bytes)
                    .map_err(|e| format!("{key}: {e}"))?;
                if bytes.len() as u64 != len {
                    return Err(format!(
                        "the file of {key} is shorter than when it was read"
                    ));
                }
                hasher.update(&bytes);
                let etag = self
                    .content
                    .upload_part(key, &upload, number, bytes)
                    .await?;
                parts.push((number, etag));
                offset += len;
                number = number
                    .checked_add(1)
                    .filter(|n| *n <= 10_000)
                    .ok_or("more than 10000 parts")?;
            }
            Ok(())
        }
        .await;
        let whole = copied.and_then(|_| {
            if hex::encode(hasher.finalize()) == sha256 {
                Ok(())
            } else {
                Err(format!("{key} changed at the source since it was read"))
            }
        });
        if let Err(e) = whole {
            if let Err(x) = self.content.abort_multipart(key, &upload).await {
                eprintln!("the upload to {key} was not aborted: {x}");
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
            .create(key, bytes, "application/x-ndjson", Some(&sha))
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
            self.index
                .index(&l.origin.account, &l.origin.bucket, &l.origin.key, &known)
                .map_err(problem)?;
        }
        Ok(())
    }
}

/// The version of `buckets.import` that steps runs here, as a run's record keeps it.
pub fn run_version() -> String {
    ours().version.to_string()
}

/// The lines of a run's report a person reads first.
pub fn report_text(r: &Report) -> String {
    let c = serde_json::to_value(&r.counters).unwrap_or(Value::Null);
    let n = |k: &str| c.get(k).and_then(Value::as_u64).unwrap_or(0);
    let mut out = format!(
        "run {}: {}{}\n  listed {}, uploaded {} ({} bytes), duplicates {}, unchanged {}, conflicts {}, failed {}, skipped {}\n",
        r.run,
        json!(r.state).as_str().unwrap_or("?"),
        if r.dry_run { " (dry run)" } else { "" },
        n("listed"),
        n("uploaded"),
        n("uploaded_bytes"),
        n("duplicates"),
        n("unchanged"),
        n("conflicts"),
        n("failed"),
        n("skipped"),
    );
    if let Some(e) = &r.error {
        out.push_str(&format!("  error: {e}\n"));
    }
    out
}

/// The listing's prefix of a folder source's run, which its job does not carry.
pub fn folder_prefix(prefix: &str) -> Result<String, String> {
    if prefix.is_empty() {
        return Ok(String::new());
    }
    if !pigeon_buckets_s3::valid_prefix(prefix) || prefix.starts_with('/') {
        return Err(format!("{prefix} is not a prefix"));
    }
    Ok(prefix.to_owned())
}
