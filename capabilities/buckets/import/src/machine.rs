//! The ingest engine as a [`Machine`]: list a page, look its keys up in the index, then for
//! each object stage (read and hash), decide, upload (single or multipart) and record its
//! manifest line; cut manifest parts with a checkpoint between pages, and end with a report.
//! It stops itself, checkpointed, before its approved time ends or its write budget runs out,
//! or when the person stops it ([`Import::stop_now`]), and retries the host's failures with a
//! pause. One object at a time: the host may run effects of different runs side by side.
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
    Entry, Facts, Flag, NotOpened, NotOpenedReason, Raw, classify, fate, holds, zip_fate,
};
use pigeon_content_manifest::{
    Checkpoint, DUP_CAP, Ending, Extracted, ManifestLine, Member, Origin, PART_LINES, Report,
    RunState, Scan, Status, Tally, Timings, checkpoint_key, complete, cut, job_key, line_id, rate,
    report_key, status_key,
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
/// The pause before each retry, by retry.
pub const BACKOFF_MS: [u64; 2] = [2_000, 10_000];
/// Keys a page asks for.
pub const PAGE_KEYS: u32 = 1000;
/// SHA-256 values a run keeps as seen ([`Import::seen`]): about 300 KB of snapshot. Past it,
/// the smallest are let go: a live run's later duplicate of one is answered by the blob's
/// `HEAD` instead (still `duplicate`, reason `in_r2`, not `seen_in_run`); a dry run's is
/// counted `would_upload` again.
pub const SEEN_MAX: usize = 4096;
/// Objects larger than this are uploaded in parts.
pub const SINGLE_MAX: u64 = pigeon_transfer::PART_BYTES;
/// What a host holds to walk a zip: the zip itself (at most [`SINGLE_MAX`]: a larger one is
/// staged in parts, never held whole, and kept unopened, `over_spool`) and one member at once.
/// A zip whose own size and largest member pass it is kept whole (`over_scratch`).
pub const ARCHIVE_SCRATCH: u64 = 2 * SINGLE_MAX;
/// Members walked in one zip at most, whatever the job's `limits.max_entries`: their lines
/// wait in the snapshot until the zip's own line is written. Past it the walk stops,
/// `too_many_entries`, and the zip is kept whole.
pub const MEMBERS_MAX: u64 = 2000;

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

    /// Its name as the run's timings count it (`content.manifest::TIMED`): its effect's, or
    /// `stage_member` and `put_member` for a zip's member.
    pub fn name(&self) -> &'static str {
        match self {
            Ask::List { .. } => "list",
            Ask::Lookup { .. } => "lookup",
            Ask::Stage { member: None, .. } => "stage",
            Ask::Stage {
                member: Some(_), ..
            } => "stage_member",
            Ask::Open { .. } => "open",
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
    LookingUp,
    Staging,
    Heading,
    Putting,
    /// Reading a zip's directory.
    Opening,
    /// A zip's member: staged, its blob key asked, written.
    MemberStaging,
    MemberHeading,
    MemberPutting,
    /// Pausing before asking again.
    Retrying,
    Flushing,
    Reporting,
    Done,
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
}

/// The member in hand.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InHand {
    pub entry: Entry,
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

/// An import run's state (snapshot schema 3). Only `job` is needed to start one: the rest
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
    pub current: Option<Current>,
    /// SHA-256 values stored or confirmed in this run: at most [`SEEN_MAX`], so the snapshot
    /// stays small whatever the run's length.
    pub seen: BTreeSet<String>,
    pub attempt: u32,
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
            current: None,
            seen: BTreeSet::new(),
            attempt: 0,
            retry: None,
            asked: Vec::new(),
            ending: None,
            report: None,
            stopping: false,
            timings: Timings::default(),
            scan: None,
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

    /// The run's timings now, with its pace: objects decided and bytes read, and a second
    /// since it started (this session's, as `status.json`'s `read_rate`), and its wall and
    /// idle time (plan.md V0: with the runs it continues).
    pub fn timings_now(&self, env: &Env) -> Timings {
        let c = &self.tally.counters;
        let (listed, _, read) = self.tally.base;
        let elapsed = env.now_ms.saturating_sub(self.started_ms);
        let at = self.timings.at(u64::try_from(elapsed).unwrap_or(0));
        Timings {
            objects: c.listed,
            bytes_read: c.bytes_read,
            bytes: c.listed_bytes,
            objects_per_s: steady(rate(c.listed.saturating_sub(listed), elapsed)),
            bytes_per_s: steady(rate(c.bytes_read.saturating_sub(read), elapsed)),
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

    /// Stops the run after the object in hand, as reaching `stop_at_ms` does: the part and
    /// checkpoint are written, then the status and report say `stopped`, and a later run
    /// continues after the last finished key. Nothing is undone and nothing more is written
    /// than the object in hand. A run already ending is left as it is.
    pub fn stop_now(&mut self) {
        if self.ending.is_none() && self.phase != Phase::Done {
            self.stopping = true;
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
            let after = self.after.clone();
            self.page = keys
                .iter()
                .filter(|k| after.as_deref().is_none_or(|a| k.as_str() > a))
                .map(|k| Object {
                    key: k.clone(),
                    size: 0,
                    etag: String::new(),
                    last_modified: String::new(),
                })
                .collect();
            self.listed_all = true;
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

    fn lookup_or_next(&mut self, env: &Env) -> Step<Effect, Report> {
        self.known.clear();
        let keys: Vec<String> = self
            .page
            .iter()
            .filter(|o| self.job.takes(&o.key, o.size))
            .map(|o| o.key.clone())
            .collect();
        if self.job.revalidate || keys.is_empty() {
            return self.next(env);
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

    fn next(&mut self, env: &Env) -> Step<Effect, Report> {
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
                if !self.open.is_empty() {
                    return self.flush(env);
                }
                return self.list(env);
            };
            if !self.job.takes(&o.key, o.size) {
                self.after = Some(o.key.clone());
                continue;
            }
            if self.job.skip_over.is_some_and(|max| o.size > max) {
                let d = Decision {
                    verdict: Verdict::Skipped,
                    reason: Reason::Flagged,
                };
                let line = self.line(env, &o, None, d, vec![Flag::TooLarge], None, None);
                self.finish(&o, line, false);
                continue;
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
                self.finish(&o, line, false);
                continue;
            }
            let stage = Ask::Stage {
                key: o.key.clone(),
                size: o.size,
                etag: Some(o.etag.clone()).filter(|e| !e.is_empty()),
                fingerprint: self.job.fingerprints,
                member: None,
            };
            self.current = Some(Current {
                object: o,
                metrics: None,
                decision: None,
                key: None,
                reopen,
                walk: None,
            });
            return self.ask(Phase::Staging, vec![Effect::Ask(stage)]);
        }
    }

    fn staged(&mut self, env: &Env, metrics: Metrics) -> Step<Effect, Report> {
        self.attempt = 0;
        let sha = metrics.sha256.clone();
        let Some(c) = self.current.as_mut() else {
            return self.next(env);
        };
        c.metrics = Some(metrics);
        if self.seen.contains(&sha) {
            return self.decided(env, &Lookup::SeenInRun);
        }
        match blob_key(&sha) {
            Ok(key) => self.ask(Phase::Heading, vec![Effect::Ask(Ask::Head { key })]),
            Err(p) => self.failed_object(env, &p),
        }
    }

    fn decided(&mut self, env: &Env, lookup: &Lookup) -> Step<Effect, Report> {
        self.attempt = 0;
        let dry = self.job.dry_run;
        let run = self.job.run.clone();
        let max_depth = self.job.limits.max_depth;
        let Some(c) = self.current.as_mut() else {
            return self.next(env);
        };
        let Some(m) = c.metrics.clone() else {
            return self.next(env);
        };
        let d = decide(&m, lookup, dry);
        c.decision = Some(d);
        c.key = match (d.verdict, dry) {
            (Verdict::Conflict, false) => quarantine_key(&run, &m.sha256).ok(),
            _ => blob_key(&m.sha256).ok(),
        };
        let zip = m.mime == "application/zip" && m.size <= SINGLE_MAX;
        if zip && c.walk.is_none() && zip_fate(d.verdict, 0, max_depth, c.reopen).open {
            c.walk = Some(Walking::default());
            let open = Ask::Open {
                from: c.object.key.clone(),
                sha256: m.sha256.clone(),
            };
            return self.ask(Phase::Opening, vec![Effect::Ask(open)]);
        }
        self.write_or_settle(env)
    }

    /// Writes the object in hand when its decision says so (within the budget), then records
    /// it.
    fn write_or_settle(&mut self, env: &Env) -> Step<Effect, Report> {
        let dry = self.job.dry_run;
        let Some(c) = self.current.as_mut() else {
            return self.next(env);
        };
        let (Some(m), Some(d)) = (c.metrics.clone(), c.decision) else {
            return self.next(env);
        };
        let writes = !dry && matches!(d.verdict, Verdict::Upload | Verdict::Conflict);
        let Some(key) = c.key.clone().filter(|_| writes) else {
            return self.settle(env);
        };
        if self.over_budget(m.size) {
            return self.out_of_budget(env);
        }
        let Some(c) = self.current.as_ref() else {
            return self.next(env);
        };
        let put = Ask::Put {
            from: c.object.key.clone(),
            key,
            size: m.size,
            sha256: m.sha256.clone(),
            blake3: m.blake3.clone(),
            multipart: m.size > SINGLE_MAX,
            member: None,
        };
        self.ask(Phase::Putting, vec![Effect::Ask(put)])
    }

    /// Whether one more write of `size` bytes passes the budget.
    fn over_budget(&self, size: u64) -> bool {
        let over_writes = self
            .budget
            .writes
            .is_some_and(|w| self.spent.writes.saturating_add(1) > w);
        let over_bytes = self
            .budget
            .bytes
            .is_some_and(|b| self.spent.bytes.saturating_add(size) > b);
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
    ) -> Step<Effect, Report> {
        self.attempt = 0;
        let keep = self.job.keep_archives;
        let mut limits = self.job.limits.clone();
        limits.max_entries = limits.max_entries.min(MEMBERS_MAX);
        let Some(c) = self.current.as_mut() else {
            return self.next(env);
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
        let mut budget =
            pigeon_content_archive::Budget::new(limits.for_archive(size, ARCHIVE_SCRATCH));
        let plan =
            pigeon_content_archive::plan(size, &entries, ARCHIVE_SCRATCH, &mut budget, hides, keep);
        walk.flags = plan.flags;
        walk.todo = plan.members.into();
        self.next_member(env)
    }

    /// The next member of the zip in hand: one skipped is recorded unread; one to read is
    /// staged. With none left, the zip itself.
    fn next_member(&mut self, env: &Env) -> Step<Effect, Report> {
        loop {
            let Some(c) = self.current.as_mut() else {
                return self.next(env);
            };
            let Some(w) = c.walk.as_mut() else {
                return self.write_or_settle(env);
            };
            let Some(member) = w.todo.pop_front() else {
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
                        w.lines.push(line);
                    }
                }
                pigeon_content_archive::Member::Read { entry } => {
                    let stage = Ask::Stage {
                        key: c.object.key.clone(),
                        size: entry.declared_size,
                        etag: Some(c.object.etag.clone()).filter(|e| !e.is_empty()),
                        fingerprint: self.job.fingerprints,
                        member: Some(MemberRef {
                            index: entry.index,
                            path: entry.path.clone(),
                        }),
                    };
                    w.member = Some(InHand {
                        entry,
                        metrics: None,
                        decision: None,
                        key: None,
                    });
                    return self.ask(Phase::MemberStaging, vec![Effect::Ask(stage)]);
                }
            }
        }
    }

    fn in_hand(&mut self) -> Option<&mut InHand> {
        self.current
            .as_mut()
            .and_then(|c| c.walk.as_mut())
            .and_then(|w| w.member.as_mut())
    }

    fn member_staged(&mut self, env: &Env, metrics: Metrics) -> Step<Effect, Report> {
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
            Ok(key) => self.ask(Phase::MemberHeading, vec![Effect::Ask(Ask::Head { key })]),
            Err(p) => self.member_failed(env, &p),
        }
    }

    fn member_decided(&mut self, env: &Env, lookup: &Lookup) -> Step<Effect, Report> {
        self.attempt = 0;
        let dry = self.job.dry_run;
        let run = self.job.run.clone();
        let Some(from) = self.current.as_ref().map(|c| c.object.key.clone()) else {
            return self.next(env);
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
            return self.out_of_budget(env);
        }
        let put = Ask::Put {
            from,
            key,
            size: m.size,
            sha256: m.sha256.clone(),
            blake3: m.blake3.clone(),
            multipart: m.size > SINGLE_MAX,
            member: Some(index),
        };
        self.ask(Phase::MemberPutting, vec![Effect::Ask(put)])
    }

    fn member_put_done(&mut self, env: &Env) -> Step<Effect, Report> {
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

    /// Records the member in hand as decided: a nested archive is kept whole, flagged
    /// `not_opened` (only one level is walked).
    fn member_settle(&mut self, env: &Env) -> Step<Effect, Report> {
        let Some(h) = self
            .current
            .as_mut()
            .and_then(|c| c.walk.as_mut())
            .and_then(|w| w.member.take())
        else {
            return self.next_member(env);
        };
        let (Some(m), Some(d)) = (h.metrics.as_ref(), h.decision) else {
            return self.next_member(env);
        };
        let flags = if m.mime == "application/zip" || m.kind == Kind::Archive {
            vec![Flag::NotOpened]
        } else {
            Vec::new()
        };
        let line = self.member_line(env, &h.entry, Some(m), d, flags, h.key.clone(), None);
        self.remember(&line);
        if let Some(w) = self.current.as_mut().and_then(|c| c.walk.as_mut()) {
            w.lines.push(line);
        }
        self.next_member(env)
    }

    fn member_failed(&mut self, env: &Env, problems: &Problems) -> Step<Effect, Report> {
        self.attempt = 0;
        let Some(h) = self
            .current
            .as_mut()
            .and_then(|c| c.walk.as_mut())
            .and_then(|w| w.member.take())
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
            w.lines.push(line);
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
        let parent = c
            .metrics
            .as_ref()
            .map(|m| m.sha256.clone())
            .unwrap_or_default();
        let mut line = self.line(env, &c.object, m, d, flags, key, error);
        let chain = vec![entry.index];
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
            depth: 1,
            chain,
        });
        line
    }

    /// Every member done: when the run does not keep archives and the zip was opened
    /// completely with every member held, its own bytes are not written (`not_kept`, with the
    /// proof); otherwise it is written as any object is.
    fn walked(&mut self, env: &Env) -> Step<Effect, Report> {
        let keep = self.job.keep_archives;
        let max_depth = self.job.limits.max_depth;
        let Some(c) = self.current.as_ref() else {
            return self.next(env);
        };
        let (Some(m), Some(d), Some(w)) = (c.metrics.as_ref(), c.decision, c.walk.as_ref()) else {
            return self.write_or_settle(env);
        };
        let facts = Facts::of(m.kind, true);
        if w.note.is_none() && holds(keep, &facts, d.verdict, 0, max_depth, c.reopen) {
            let own = self.line(env, &c.object, Some(m), d, w.flags.clone(), None, None);
            let lines: Vec<ManifestLine> = std::iter::once(own)
                .chain(w.lines.iter().cloned())
                .collect();
            if let Some(proof) = complete(&lines, 0, c.reopen) {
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

    fn put_done(&mut self, env: &Env) -> Step<Effect, Report> {
        self.attempt = 0;
        if let Some(m) = self.current.as_ref().and_then(|c| c.metrics.as_ref()) {
            self.spent.writes += 1;
            self.spent.bytes += m.size;
        }
        self.settle(env)
    }

    /// Records the object in hand as decided, then its members' lines, and goes on. A zip
    /// not walked carries why (`content.archive::fate`): another archive type is
    /// `not_opened`, one too large to hold whole `over_spool`; a duplicate is not opened again.
    fn settle(&mut self, env: &Env) -> Step<Effect, Report> {
        let max_depth = self.job.limits.max_depth;
        let Some(mut c) = self.current.take() else {
            return self.next(env);
        };
        let (Some(m), Some(d)) = (c.metrics.as_ref(), c.decision) else {
            return self.next(env);
        };
        let walk = c.walk.take();
        let (flags, note, extracted, members) = match walk {
            Some(w) => (w.flags, w.note, w.extracted, w.lines),
            None => {
                let zip = m.mime == "application/zip";
                let facts = Facts {
                    zip,
                    container: None,
                    archive: m.kind == Kind::Archive,
                    over_spool: zip && m.size > SINGLE_MAX,
                };
                let mut flags = fate(&facts, d.verdict, 0, max_depth, c.reopen).flags;
                if facts.over_spool {
                    flags.push(Flag::OverSpool);
                }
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
        self.finish(&c.object, line, true);
        for l in members {
            self.recorded(l);
        }
        self.next(env)
    }

    fn failed_object(&mut self, env: &Env, problems: &Problems) -> Step<Effect, Report> {
        self.attempt = 0;
        let Some(c) = self.current.take() else {
            return self.next(env);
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
        self.finish(&c.object, line, c.metrics.is_some());
        // A zip whose own write failed after its members: their lines stand.
        for l in c.walk.map(|w| w.lines).unwrap_or_default() {
            self.recorded(l);
        }
        self.next(env)
    }

    /// Writes the open lines as parts, then the checkpoint, and (unless the run is ending,
    /// when the report's status follows) the status.
    fn flush(&mut self, env: &Env) -> Step<Effect, Report> {
        let now = self.checkpoint_now();
        let parts = cut(&self.job.run, &self.open, self.open.len(), &now, Some(&now));
        let next = parts.last().map_or(now, |p| p.checkpoint.clone());
        let mut effects: Vec<Effect> = parts
            .into_iter()
            .map(|p| {
                Effect::Ask(Ask::Write {
                    key: p.key,
                    body: p.body,
                })
            })
            .collect();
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
        let now = self.checkpoint_now();
        self.settled = Checkpoint {
            seq: self.settled.seq + parts_of(&self.job.run, &self.open, &now),
            ..now
        };
        self.open.clear();
        if self.ending.is_some() {
            return self.report(env);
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
        if !self.open.is_empty() {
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
        self.attempt += 1;
        let retried = self.attempt < ATTEMPTS;
        let i = usize::try_from(self.attempt.saturating_sub(1)).unwrap_or(0);
        let ms = problems
            .iter()
            .filter_map(|p| match p.next {
                Some(Next::Retry { after_ms }) => Some(after_ms),
                _ => None,
            })
            .max()
            .unwrap_or(BACKOFF_MS[i.min(BACKOFF_MS.len() - 1)]);
        // Counted by the batch's first effect, with its problems' codes (plan.md V0).
        if let Some(name) = asked.iter().find_map(|e| match e {
            Effect::Ask(a) => Some(a.timed_name()),
            Effect::Common(_) => None,
        }) {
            let codes: Vec<String> = problems.iter().map(|p| p.code.to_string()).collect();
            self.timings.failure(
                name,
                codes.iter().map(String::as_str),
                retried,
                if retried { ms } else { 0 },
            );
        }
        if retried {
            self.retry = Some((self.phase, asked));
            return self.ask(Phase::Retrying, vec![Effect::Common(Common::Sleep { ms })]);
        }
        self.attempt = 0;
        let first = problems
            .iter()
            .next()
            .map(|p| format!("{}: {}", p.code, p.message))
            .unwrap_or_default();
        match self.phase {
            Phase::Staging | Phase::Heading | Phase::Putting => self.failed_object(env, &problems),
            // A directory that does not read: the zip is kept whole, flagged.
            Phase::Opening => {
                if let Some(w) = self.current.as_mut().and_then(|c| c.walk.as_mut()) {
                    w.flags = vec![Flag::Unreadable];
                }
                self.walked(env)
            }
            Phase::MemberStaging | Phase::MemberHeading | Phase::MemberPutting => {
                self.member_failed(env, &problems)
            }
            Phase::LookingUp => self.next(env),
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

/// How many parts `lines` cut into.
fn parts_of(run: &str, lines: &[ManifestLine], now: &Checkpoint) -> u64 {
    cut(run, lines, lines.len(), now, Some(now)).len() as u64
}

impl Machine for Import {
    type Effect = Effect;
    type Outcome = Outcome;
    type Receipt = Report;
    const SNAPSHOT_SCHEMA: u32 = 3;
    const RESUMES: SchemaRange = SchemaRange::new(2, 3);

    fn declaration() -> Declaration {
        crate::declaration()
    }

    fn step(&mut self, env: &Env, outcome: Option<Outcome>) -> Step<Effect, Report> {
        let Some(outcome) = outcome else {
            if !self.asked.is_empty() {
                return Step::Do(self.asked.clone());
            }
            return match self.phase {
                Phase::Start => self.start(env),
                Phase::Done => Step::Done(self.receipt()),
                _ => Step::Wait,
            };
        };
        let asked = std::mem::take(&mut self.asked);
        match (self.phase, outcome) {
            (Phase::Done, _) => Step::Done(self.receipt()),
            (_, Outcome::Reply(Reply::Failed { problems })) if !asked.is_empty() => {
                self.failed(env, asked, problems)
            }
            (Phase::Starting, Outcome::Reply(Reply::Done)) => self.started(env),
            (Phase::Listing, Outcome::Answer(Answer::Listed { objects, next })) => {
                self.listed(env, objects, next)
            }
            (Phase::LookingUp, Outcome::Answer(Answer::Known { known })) => {
                self.attempt = 0;
                self.known = known;
                self.next(env)
            }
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
            (Phase::MemberStaging, Outcome::Answer(Answer::Staged { metrics })) => {
                self.member_staged(env, metrics)
            }
            (Phase::MemberHeading, Outcome::Answer(Answer::Head { head })) => {
                let lookup = head.map_or(Lookup::Absent, Lookup::Present);
                self.member_decided(env, &lookup)
            }
            (Phase::MemberPutting, Outcome::Reply(Reply::Done)) => self.member_put_done(env),
            (Phase::Retrying, Outcome::Reply(Reply::Done)) => match self.retry.take() {
                Some((phase, effects)) => self.ask(phase, effects),
                None => self.next(env),
            },
            (Phase::Flushing, Outcome::Reply(Reply::Done)) => self.flushed(env),
            (Phase::Reporting, Outcome::Reply(Reply::Done)) => {
                self.phase = Phase::Done;
                Step::Done(self.receipt())
            }
            (_, _) => {
                // An answer this point does not expect: ask again for what it waits on.
                if asked.is_empty() {
                    Step::Wait
                } else {
                    self.asked = asked.clone();
                    Step::Do(asked)
                }
            }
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

    /// Schema 2 to 3: the job's space was `instance`; it is `space`.
    fn migrate(old: Snapshot) -> Result<Snapshot, Problems> {
        if old.schema != 2 {
            return Err(pigeon_kit::machine::no_migration(old.schema));
        }
        let mut s = old;
        if let Some(job) = s.state.get_mut("job").and_then(Value::as_object_mut)
            && let Some(space) = job.remove("instance")
        {
            job.insert("space".into(), space);
        }
        s.schema = 3;
        Ok(s)
    }
}
