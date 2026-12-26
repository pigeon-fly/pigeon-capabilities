//! `pigeon hydrate`: `buckets.hydrate`'s host on the person's machine (plan.md B8), the same
//! machine and snapshots as the Worker's `Importer` (`runtime/worker/src/import`), so a job
//! behaves the same here as there. Written against [`ports`], so it runs natively in tests.
//!
//! - **Source.** A folder on this machine ([`folder::Folder`], listed in the shape of an S3
//!   listing) or an S3-compatible bucket ([`s3::Bucket`], with the person's key from the
//!   environment, held in memory only).
//! - **Destination.** The space's content bucket over R2's S3 API ([`s3::R2`]): its data bucket
//!   (`<space>-data`), or `[buckets] content` when the settings still name one (plan.md B10,
//!   `HostSettings::content_bucket`), beside mail's `mail/` and the host's `_pigeon/`. Blobs under
//!   `blobs/sha256/…` create-only (`If-None-Match: *`, `x-amz-meta-sha256` and
//!   `x-amz-meta-blake3`, the payload hash signed), verified by a `HEAD` after (size, SHA-256
//!   and BLAKE3); an object of [`SINGLE_MAX`] or more in parts; the run's files under
//!   `ingest/runs/<run>/`, exactly as the Worker writes them.
//! - **Staging.** Every object is hashed with SHA-256 and BLAKE3 as it is read. One under
//!   [`SINGLE_MAX`] is held in memory (and, when the job `fingerprints`, a text's SimHash is
//!   taken); a larger one is hashed where it is (a folder's file) or streamed to a file in the
//!   run's folder (a bucket's object), and put from there in parts, hashed again on the way.
//!   Not in the bucket's `ingest/stage/`, as the Worker must: this machine has a disk.
//! - **Zips.** `open` keeps a zip held in memory ([`Zip`]) with its directory
//!   (`content.archive::zip`) beside the member in hand; a member's `stage` inflates it from
//!   there and hashes it as an object, and its `put` writes it. A zip this process lost (a run
//!   resumed mid-walk) is read again from the source. A zip over [`Host::chunk`] (plan.md X)
//!   is read by ranges (`directory`, `stage_member`): from its blob, its file, or the source,
//!   each member inflated as a stream and, when large, written to a file in the run's folder.
//! - **The index** ([`state::IndexFile`]): what the space holds of each source key, kept by this
//!   machine as JSON lines, updated from each manifest part written (not in a dry run), so a
//!   second run over an unchanged source records every object `unchanged`. It is this machine's,
//!   apart from the `Importer`'s.
//! - **Snapshots** ([`state::RunDir`]): saved before and after every batch that writes to the
//!   bucket (a blob, a manifest part), at each `checkpoint` effect, and otherwise at most every [`SAVE_MS`], so
//!   a run killed resumes from its last batch (`pigeon hydrate --resume <run>`). A batch asked
//!   again is safe, every write being create-only or the same bytes; what is done again after a
//!   kill is at most the batch in flight and the reads since the last save (listing, lookups,
//!   stages, heads), never a write, so no object is written or recorded twice and each keeps
//!   its verdict.
//! - **Resuming** follows `decide_resume` within the space's pin of `buckets.hydrate` ([`resume`]):
//!   a pigeon upgraded within the pin resumes the run; one the pin does not allow refuses it.
//!   Unlike the Worker, which drains a run on the version that wrote it, a run outside the pin
//!   is resumed only with `--drain`: here a person is at the terminal to choose.
//! - **Stopping.** Ctrl-C (or a stop file, `pigeon hydrate stop <run>`) calls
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

use pigeon_buckets_hydrate::{
    Answer, Ask, DirAt, Effect, File, Import, JobSpec, MAX_IDLE_MS, Outcome, RangedRef, SourceSpec,
    Spot, ZipRef,
};
use pigeon_content::{Blake3, Kind, Known, Metrics, Verdict, simhash, sniff, valid_sha256};
use pigeon_content_archive::Directory;
use pigeon_content_archive::zip::{self as zips, Inflate, Summing, Tail};
use pigeon_content_manifest::Report;
use pigeon_kit::machine::{Common, Offered, Reply, Resume, decide_resume};
use pigeon_kit::problem::Code;
use pigeon_kit::{Problem, Problems, Requirement, Run, Snapshot, Step};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use ports::{Clock, Content, Index, Source};
use state::RunDir;

pub use pigeon_buckets_hydrate::SINGLE_MAX;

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

/// How a staged member is named among staged objects: its zip's key and its index, apart by
/// a NUL no key holds.
fn member_from(key: &str, index: u64) -> String {
    format!("{key}\0{index}")
}

/// How a member of a zip read by ranges is named (plan.md X): its top zip's key and its
/// chain; a top zip's member is named as one held whole is.
fn ranged_from(key: &str, chain: &[u64]) -> String {
    let place: Vec<String> = chain.iter().map(u64::to_string).collect();
    format!("{key}\0{}", place.join("."))
}

/// The directory entries a page of a zip read by ranges holds at most (plan.md X).
pub const PAGE_ENTRIES: usize = 500;

/// What a `put` writes: an object staged from its key, or a member of the zip at a key.
#[derive(Clone, Copy, Debug)]
enum Held<'a> {
    Object(&'a str),
    Member(&'a str, u64),
    /// A member of a zip read by ranges (plan.md X).
    Ranged(&'a RangedRef),
}

impl Held<'_> {
    /// The source key it was read from.
    fn key(&self) -> &str {
        match self {
            Held::Object(k) | Held::Member(k, _) => k,
            Held::Ranged(r) => &r.zip.from,
        }
    }

    /// Its name among staged objects ([`Staged::from`]).
    fn name(&self) -> String {
        match self {
            Held::Object(k) => (*k).to_owned(),
            Held::Member(k, i) => member_from(k, *i),
            Held::Ranged(r) => ranged_from(&r.zip.from, &r.chain),
        }
    }
}

/// The space's selection of `buckets.hydrate`: its pin and its options.
#[derive(Clone, Debug, Default)]
pub struct Selected {
    pub pin: Option<Requirement>,
    pub options: Map<String, Value>,
}

/// The version of `buckets.hydrate` this pigeon carries.
pub fn ours() -> Offered {
    Offered::of::<Import>()
}

/// Whether the space may run `job` from here: a run id that names its keys, this space's content
/// bucket (its data bucket, or `[buckets] content`) written, the space selecting
/// `buckets.hydrate` at a pin this pigeon's version meets,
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
            "{space} does not select buckets.hydrate: its record needs \
             [capabilities.\"buckets.hydrate\"]"
        ));
    };
    let v = ours().version;
    if let Some(pin) = &sel.pin
        && !pin.matches(&v)
    {
        return Err(format!(
            "the space pins buckets.hydrate {pin}; this pigeon carries {v}"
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
        None => Err("the space has no data bucket to import into ([buckets])".into()),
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
                "the space pins buckets.hydrate {pinned}, which this pigeon's {} does not meet; \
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

/// A zip being walked ([`Ask::Open`]): in memory with its directory, while its members are
/// staged one at a time beside it. Kept in memory only: one lost with the process is read
/// again from the source.
#[derive(Clone, Debug)]
pub struct Zip {
    pub from: String,
    pub bytes: Vec<u8>,
    pub metrics: Metrics,
    pub dir: Directory,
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
    /// The zip the run walks, beside the object or member in hand.
    pub zip: RefCell<Option<Zip>>,
    /// The zip the run reads by ranges (plan.md X), as it was staged, beside the member in
    /// hand.
    pub walked: RefCell<Option<Staged>>,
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
            zip: RefCell::new(None),
            walked: RefCell::new(None),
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
        // A zip larger than it holds whole is read by ranges (plan.md X).
        run.machine.set_held_max(self.chunk);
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
                    "pigeon hydrate does not do {}",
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
                    SourceSpec::R2(s) => s.prefix.as_str(),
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
            Ask::Probe {
                account,
                bucket,
                keys,
            } => {
                let (a, b) = job.source.account_bucket();
                if (account.as_str(), bucket.as_str()) != (a, b) {
                    return Err(problem("a look at another source than the job's"));
                }
                // Each named key looked for by a listing of one under it (0.22.1).
                let mut objects = Vec::new();
                for k in keys {
                    let (got, _) = self
                        .source
                        .list(&self.clock.env(), k, None, None, 1)
                        .await?;
                    objects.extend(got.into_iter().filter(|o| &o.key == k).take(1));
                }
                Ok(Some(Answer::Probed { objects }))
            }
            Ask::Lookup {
                account,
                bucket,
                keys,
            } => {
                let known = self.index.lookup(account, bucket, keys).map_err(problem)?;
                Ok(Some(Answer::Known { known }))
            }
            Ask::Stage {
                key,
                fingerprint,
                member: None,
                ..
            } => {
                let metrics = self.stage(key, *fingerprint).await?;
                Ok(Some(Answer::Staged { metrics }))
            }
            Ask::Stage {
                key,
                size,
                fingerprint,
                member: Some(m),
                ..
            } => {
                let metrics = self.stage_member(key, m.index, *size, *fingerprint).await?;
                Ok(Some(Answer::Staged { metrics }))
            }
            Ask::Open { from, sha256 } => {
                let dir = self.open(from, sha256).await?;
                Ok(Some(Answer::Directory {
                    entries: dir.raws(),
                    hides: dir.hides,
                    mimetype: dir.mimetype,
                }))
            }
            Ask::Directory { zip, at: None } => self.summed(zip).await.map(Some),
            Ask::Directory { zip, at: Some(at) } => self.page(zip, at).await.map(Some),
            Ask::StageMember {
                zip,
                chain,
                spot,
                size,
                fingerprint,
                ..
            } => {
                let metrics = self
                    .stage_ranged(zip, chain, spot, *size, *fingerprint)
                    .await?;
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
                blake3,
                member,
                ranged,
                ..
            } => {
                let quarantine = format!("{}{run}/", pigeon_content::QUARANTINE);
                if !key.starts_with(pigeon_content::BLOBS) && !key.starts_with(&quarantine) {
                    return Err(problem(format!(
                        "{key} is not a blob or this run's quarantine"
                    )));
                }
                let from = match (ranged, member) {
                    (Some(r), _) => Held::Ranged(r),
                    (None, Some(i)) => Held::Member(from, *i),
                    (None, None) => Held::Object(from),
                };
                self.put(job, from, key, *size, sha256, blake3.as_deref())
                    .await
                    .map(|_| None)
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

    /// Lets go of what the run holds: the object or member in hand, a file staged in the run's
    /// folder, and the zip it walks.
    fn drop_stage(&self) {
        self.zip.borrow_mut().take();
        self.drop_held();
        if let Some(Staged::File {
            path, temp: true, ..
        }) = self.walked.borrow_mut().take()
            && let Err(e) = std::fs::remove_file(&path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("a staged file was not removed: {e}");
        }
    }

    /// Lets go of the object or member in hand, and a file staged in the run's folder; not of
    /// the zip the run walks.
    fn drop_held(&self) {
        if let Some(Staged::File {
            path, temp: true, ..
        }) = self.scratch.borrow_mut().take()
            && let Err(e) = std::fs::remove_file(&path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("a staged file was not removed: {e}");
        }
    }

    /// Reads `key` from the source and hashes it (SHA-256 and BLAKE3): in memory under
    /// [`Host::chunk`]; else where it is (a folder's file) or into a file in the run's folder.
    /// With `print`, a text held in memory gets its SimHash too (one staged in a file does not:
    /// it is never held whole).
    async fn stage(&self, key: &str, print: bool) -> Result<Metrics, Problems> {
        self.drop_stage();
        let env = self.clock.env();
        let first = self
            .source
            .read(&env, key, 0, self.chunk)
            .await?
            .unwrap_or_default();
        let mut hasher = Hashes::default();
        hasher.update(&first);
        let (mime, kind) = sniff(&first[..first.len().min(pigeon_content::SNIFF_BYTES)]);
        if (first.len() as u64) < self.chunk {
            let mut m = hasher.metrics(first.len() as u64, mime, kind);
            if print {
                m.simhash = fingerprint(kind, &first);
            }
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
        let m = hasher.metrics(size, mime, kind);
        *self.scratch.borrow_mut() = Some(Staged::File {
            from: key.to_owned(),
            path,
            temp,
            metrics: m.clone(),
        });
        Ok(m)
    }

    /// The object or member held for `from`, staged again when this process lost it; refused
    /// when the source's bytes are not the ones decided on. A zip being walked is held as
    /// [`Host::zip`].
    async fn staged(
        &self,
        job: &JobSpec,
        from: Held<'_>,
        size: u64,
        sha256: &str,
    ) -> Result<Staged, Problems> {
        let name = from.name();
        let held = self
            .scratch
            .borrow()
            .as_ref()
            .filter(|s| s.from() == name)
            .cloned()
            .or_else(|| {
                self.walked
                    .borrow()
                    .as_ref()
                    .filter(|s| s.from() == name)
                    .cloned()
            })
            .or_else(|| {
                self.zip
                    .borrow()
                    .as_ref()
                    .filter(|z| z.from == name)
                    .map(|z| Staged::Memory {
                        from: z.from.clone(),
                        bytes: z.bytes.clone(),
                        metrics: z.metrics.clone(),
                    })
            });
        let s = match held {
            Some(s) => s,
            None => {
                match from {
                    Held::Object(key) => {
                        self.stage(key, job.fingerprints).await?;
                    }
                    Held::Member(key, index) => {
                        self.stage_member(key, index, u64::MAX, job.fingerprints)
                            .await?;
                    }
                    Held::Ranged(r) => {
                        self.stage_ranged(&r.zip, &r.chain, &r.spot, size, job.fingerprints)
                            .await?;
                    }
                }
                self.scratch
                    .borrow()
                    .clone()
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

    /// Holds the zip staged from `key` as [`Host::zip`] with its directory: the one held
    /// already, the object in hand, or read again from the source. Refused when its bytes are
    /// not `sha256`'s or it is not held whole (not under [`Host::chunk`]).
    async fn open(&self, key: &str, sha256: &str) -> Result<Directory, Problems> {
        let held = self
            .zip
            .borrow()
            .as_ref()
            .filter(|z| z.from == key && z.metrics.sha256 == sha256)
            .map(|z| z.dir.clone());
        if let Some(dir) = held {
            return Ok(dir);
        }
        let in_hand = self
            .scratch
            .borrow()
            .as_ref()
            .is_some_and(|s| s.from() == key);
        if !in_hand {
            self.stage(key, false).await?;
        }
        let Some(staged) = self.scratch.borrow_mut().take() else {
            return Err(problem("the zip was not staged"));
        };
        let Staged::Memory { bytes, metrics, .. } = staged else {
            *self.scratch.borrow_mut() = Some(staged);
            return Err(problem(format!("{key} is too large to open")));
        };
        if metrics.sha256 != sha256 {
            return Err(problem(format!(
                "{key} changed at the source since it was read"
            )));
        }
        let dir = pigeon_content_archive::directory(&bytes)
            .map_err(|f| problem(format!("{key}'s directory does not read ({f:?})")))?;
        *self.zip.borrow_mut() = Some(Zip {
            from: key.to_owned(),
            bytes,
            metrics,
            dir: dir.clone(),
        });
        Ok(dir)
    }

    /// Inflates member `index` (at most `size` bytes) of the zip from `key` the run walks, and
    /// hashes it as [`Host::stage`] does an object, held as the object in hand. The zip is read
    /// again from the source when this process lost it.
    async fn stage_member(
        &self,
        key: &str,
        index: u64,
        size: u64,
        print: bool,
    ) -> Result<Metrics, Problems> {
        self.drop_held();
        let walked = self.zip.borrow().as_ref().is_some_and(|z| z.from == key);
        if !walked {
            let sha = self.stage(key, false).await?.sha256;
            self.open(key, &sha).await?;
        }
        let bytes = {
            let zip = self.zip.borrow();
            let Some(z) = zip.as_ref() else {
                return Err(problem("the zip is not held"));
            };
            let entry = usize::try_from(index)
                .ok()
                .and_then(|i| z.dir.entries.get(i))
                .ok_or_else(|| problem(format!("{key} has no member {index}")))?;
            pigeon_content_archive::zip::member(&z.bytes, entry, size.min(entry.raw.size))
                .map_err(|f| problem(format!("member {index} of {key} does not read ({f:?})")))?
        };
        let mut hasher = Hashes::default();
        hasher.update(&bytes);
        let (mime, kind) = sniff(&bytes[..bytes.len().min(pigeon_content::SNIFF_BYTES)]);
        let mut metrics = hasher.metrics(bytes.len() as u64, mime, kind);
        if print {
            metrics.simhash = fingerprint(kind, &bytes);
        }
        *self.scratch.borrow_mut() = Some(Staged::Memory {
            from: member_from(key, index),
            bytes,
            metrics: metrics.clone(),
        });
        Ok(metrics)
    }

    /// `len` bytes of the zip `zip` from `at` (plan.md X): from its stored blob; else as the
    /// run holds it (in memory, or in a file); else from the source by range. Fewer only at
    /// its end. The zip staged as the object in hand is kept as [`Host::walked`] while it is
    /// read, beside its members.
    async fn zip_read(&self, zip: &ZipRef, at: u64, len: u64) -> Result<Vec<u8>, Problems> {
        let len = len.min(zip.size.saturating_sub(at));
        if len == 0 {
            return Ok(Vec::new());
        }
        if let Some(blob) = &zip.blob {
            return self.content.read(blob, at, len).await.map_err(problem);
        }
        let ours = |s: &Staged| s.from() == zip.from && s.metrics().sha256 == zip.sha256;
        if self.scratch.borrow().as_ref().is_some_and(ours) {
            *self.walked.borrow_mut() = self.scratch.borrow_mut().take();
        }
        let range = |bytes: &[u8]| {
            let a = usize::try_from(at).unwrap_or(usize::MAX).min(bytes.len());
            let b = usize::try_from(at + len)
                .unwrap_or(usize::MAX)
                .min(bytes.len());
            bytes[a..b].to_vec()
        };
        if let Some(z) = self.zip.borrow().as_ref()
            && z.from == zip.from
            && z.metrics.sha256 == zip.sha256
        {
            return Ok(range(&z.bytes));
        }
        let path = match self.walked.borrow().as_ref().filter(|s| ours(s)) {
            Some(Staged::Memory { bytes, .. }) => return Ok(range(bytes)),
            Some(Staged::File { path, .. }) => Some(path.clone()),
            None => None,
        };
        if let Some(path) = path {
            use std::io::{Read, Seek, SeekFrom};
            let read = || -> std::io::Result<Vec<u8>> {
                let mut f = std::fs::File::open(&path)?;
                f.seek(SeekFrom::Start(at))?;
                let mut out = Vec::new();
                f.take(len).read_to_end(&mut out)?;
                Ok(out)
            };
            return read().map_err(|e| problem(format!("the stage of {}: {e}", zip.from)));
        }
        Ok(self
            .source
            .read(&self.clock.env(), &zip.from, at, len)
            .await?
            .unwrap_or_default())
    }

    /// The directory of `zip` read whole once, a page at a time (plan.md X): whether a name
    /// repeats, what classifies it, its `mimetype` member's text, and its first page's place.
    async fn summed(&self, zip: &ZipRef) -> Result<Answer, Problems> {
        let unreadable = |f| problem(format!("{}'s directory does not read ({f:?})", zip.from));
        let n = zip.size.min(zips::TAIL_BYTES);
        let tail = self.zip_read(zip, zip.size - n, n).await?;
        let end = match zips::tail(&tail, zip.size).map_err(unreadable)? {
            Tail::End(e) => e,
            Tail::Zip64At(at) => {
                let record = self.zip_read(zip, at, zips::END64_BYTES).await?;
                zips::end64(&record, at).map_err(unreadable)?
            }
        };
        let stop = end.offset + end.size;
        let mut sum = Summing::default();
        let mut at = end.offset;
        let mut held: Vec<u8> = Vec::new();
        while sum.seen < end.count {
            let want = zips::PAGE_BYTES.min(stop - at - held.len() as u64);
            let more = self.zip_read(zip, at + held.len() as u64, want).await?;
            if more.is_empty() {
                return Err(unreadable(pigeon_content_archive::Flag::Unreadable));
            }
            held.extend_from_slice(&more);
            let (entries, next) =
                zips::entries(&held, at, end.count - sum.seen, usize::MAX).map_err(unreadable)?;
            for e in &entries {
                sum.see(e);
            }
            let used = usize::try_from(next - at).map_err(|e| problem(e.to_string()))?;
            held.drain(..used.min(held.len()));
            at = next;
        }
        let mimetype = match sum.mimetype() {
            Some(m) => {
                let bytes = self
                    .zip_read(zip, m.offset, zips::LOCAL_MAX + m.raw.size)
                    .await?;
                zips::mimetype_of(m, &bytes)
            }
            None => None,
        };
        let hides = sum.hides();
        Ok(Answer::Summed {
            hides,
            mimetype,
            signs: sum.signs,
            at: (end.count > 0).then_some(DirAt {
                offset: end.offset,
                index: 0,
                count: end.count,
                end: stop,
            }),
        })
    }

    /// One page of the directory of `zip` from `at` (plan.md X).
    async fn page(&self, zip: &ZipRef, at: &DirAt) -> Result<Answer, Problems> {
        let unreadable = |f| problem(format!("{}'s directory does not read ({f:?})", zip.from));
        let want = zips::PAGE_BYTES.min(at.end.saturating_sub(at.offset));
        let bytes = self.zip_read(zip, at.offset, want).await?;
        let left = at.count.saturating_sub(at.index);
        let (entries, next_at) =
            zips::entries(&bytes, at.offset, left, PAGE_ENTRIES).map_err(unreadable)?;
        if entries.is_empty() && left > 0 {
            return Err(unreadable(pigeon_content_archive::Flag::Unreadable));
        }
        let index = at.index + entries.len() as u64;
        let next = (index < at.count).then_some(DirAt {
            offset: next_at,
            index,
            ..*at
        });
        Ok(Answer::Page { entries, next })
    }

    /// Reads the member of `zip` at `spot` (its place `chain`, `size` bytes) by ranges and
    /// inflates it as a stream (plan.md X), hashed as [`Host::stage`] hashes an object:
    /// under [`Host::chunk`] held in memory, else written to a file in the run's folder as
    /// it comes. Its size and CRC-32 are the directory's or it is refused.
    async fn stage_ranged(
        &self,
        zip: &ZipRef,
        chain: &[u64],
        spot: &Spot,
        size: u64,
        print: bool,
    ) -> Result<Metrics, Problems> {
        let name = ranged_from(&zip.from, chain);
        // The zip in hand is kept apart from its members ([`Host::zip_read`]).
        let ours = |s: &Staged| s.from() == zip.from && s.metrics().sha256 == zip.sha256;
        if self.scratch.borrow().as_ref().is_some_and(ours) {
            *self.walked.borrow_mut() = self.scratch.borrow_mut().take();
        }
        self.drop_held();
        let failed = |f| problem(format!("{name} does not read ({f:?})").replace('\0', "#"));
        let header = self.zip_read(zip, spot.offset, zips::LOCAL_HEADER).await?;
        let data = zips::data_at(&header, spot.offset).map_err(failed)?;
        let mut inflate = Inflate::of(spot.method, spot.crc32, size).map_err(failed)?;
        let whole = size < self.chunk;
        let path = if whole {
            None
        } else {
            Some(self.dir.stage_path(&name).map_err(problem)?)
        };
        let mut file = match &path {
            Some(p) => Some(
                std::fs::File::create(p)
                    .map_err(|e| problem(format!("the stage of {}: {e}", zip.from)))?,
            ),
            None => None,
        };
        let room = usize::try_from(if whole { size + 1 } else { self.chunk }).unwrap_or(usize::MAX);
        let mut hasher = Hashes::default();
        let mut sniffed: Option<(String, Kind)> = None;
        let mut out: Vec<u8> = Vec::new();
        let mut at = data;
        let stop = data + spot.compressed;
        let mut input: Vec<u8> = Vec::new();
        let mut pos = 0usize;
        let inflated: Result<(), Problems> = async {
            loop {
                if pos == input.len() && at < stop {
                    input = self.zip_read(zip, at, self.chunk.min(stop - at)).await?;
                    pos = 0;
                    if input.is_empty() {
                        return Err(failed(pigeon_content_archive::Flag::Unreadable));
                    }
                    at += input.len() as u64;
                }
                let before = inflate.inflated();
                let free = room.saturating_sub(out.len());
                let used = inflate
                    .step(&input[pos..], &mut out, free)
                    .map_err(failed)?;
                pos += used;
                if sniffed.is_none()
                    && (out.len() >= pigeon_content::SNIFF_BYTES || inflate.ended())
                {
                    sniffed = Some(sniff(&out[..out.len().min(pigeon_content::SNIFF_BYTES)]));
                }
                if let Some(f) = file.as_mut()
                    && !out.is_empty()
                    && (out.len() >= room || inflate.ended())
                {
                    hasher.update(&out);
                    std::io::Write::write_all(f, &out)
                        .map_err(|e| problem(format!("the stage of {}: {e}", zip.from)))?;
                    out.clear();
                }
                if inflate.ended() {
                    return Ok(());
                }
                if used == 0 && inflate.inflated() == before && pos == input.len() && at >= stop {
                    return Err(failed(pigeon_content_archive::Flag::CrcMismatch));
                }
            }
        }
        .await;
        let checked = inflated.and_then(|_| inflate.finish().map_err(failed));
        if let Err(e) = checked {
            if let Some(p) = &path {
                let _ = std::fs::remove_file(p);
            }
            return Err(e);
        }
        let (mime, kind) = sniffed.unwrap_or_else(|| sniff(&[]));
        if whole {
            hasher.update(&out);
        }
        let mut metrics = hasher.metrics(inflate.inflated(), mime, kind);
        if whole && print {
            metrics.simhash = fingerprint(kind, &out);
        }
        *self.scratch.borrow_mut() = Some(match path {
            None => Staged::Memory {
                from: name,
                bytes: out,
                metrics: metrics.clone(),
            },
            Some(path) => Staged::File {
                from: name,
                path,
                temp: true,
                metrics: metrics.clone(),
            },
        });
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

    /// Writes the staged object or member to `key`, create-only, carrying its SHA-256 and
    /// BLAKE3, and checks it there. A `blake3` asked for must be the staged one's.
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
        if staged.metrics().size != size {
            return Err(problem(format!(
                "{from} is {} bytes, not {size}",
                staged.metrics().size
            )));
        }
        let b3 = staged.metrics().blake3.clone();
        if let (Some(asked), Some(have)) = (blake3, b3.as_deref())
            && asked != have
        {
            return Err(problem(format!(
                "{from} changed at the source since it was read"
            )));
        }
        let b3 = b3.as_deref().or(blake3);
        match staged {
            Staged::Memory {
                bytes, ref metrics, ..
            } => {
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
            Staged::File {
                ref path,
                ref metrics,
                ..
            } => {
                if self.content.head(key).await.map_err(problem)?.is_some() {
                    return self.already(key, size, sha256, b3).await;
                }
                self.copy_parts(path, key, size, (sha256, b3), &metrics.mime)
                    .await?;
            }
        }
        self.already(key, size, sha256, b3).await?;
        match held {
            // A member written: the zip it is in is still walked.
            Held::Member(..) | Held::Ranged(..) => self.drop_held(),
            Held::Object(_) => self.drop_stage(),
        }
        Ok(())
    }

    /// Uploads the file at `path` to `key` part by part, hashing on the way; completed only when
    /// the bytes are `sha256`'s.
    async fn copy_parts(
        &self,
        path: &std::path::Path,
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
            .create(key, bytes, "application/x-ndjson", Some(&sha), None)
            .await
            .map_err(problem)?;
        if !made {
            let there = self.content.get(key).await.map_err(problem)?;
            if there.as_deref() != Some(body.as_bytes()) {
                return Err(problem(format!("another part is at {key}")));
            }
        }
        // The tree part beside it (`trees/{run}/`), in a dry run too.
        if let Some((tree_key, csv)) = pigeon_content_browse::tree_part(&job.run, key, body) {
            self.content
                .put(&tree_key, csv.into_bytes(), "text/csv; charset=utf-8")
                .await
                .map_err(problem)?;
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

/// The version of `buckets.hydrate` that steps runs here, as a run's record keeps it.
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
