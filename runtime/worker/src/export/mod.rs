//! Bucket exports: `buckets.export` runs, each copying one of the space's bound R2 buckets into
//! a Backblaze B2 bucket through B2's S3-compatible API, key for key, adding only, taken by
//! the space's `Importer` object ([`host`]) beside its hydrations and, since 0.21.7, each of
//! its machines stepped by an `Importer` object of its own ([`shard_object`], [`Kept::apart`]).
//!
//! - **Started** by the write `buckets.export.start`, proposed (`pigeon export start`) and
//!   approved with the passkey as any capability write is (`console::writes`; a dry run too: it
//!   reads the destination with the key). The proposal is refused unless the job reads one of
//!   the space's bound buckets and writes to the selection's B2 account, region and bucket
//!   under its prefix (`transport::exports::admit`), and checked again when the `Importer`
//!   takes it. Once claimed, [`dispatch`] keeps the run at [`export_key`], `queued`, and the
//!   `Importer` is told (`console::imports::Order::Export`).
//! - **Stopped** by the session or a proposer key ([`EXPORT_STOP`], `pigeon export stop`: it
//!   narrows), or by an approved `buckets.export.stop`: kept on the record ([`Asked`]) and done
//!   by the `Importer`'s next step, which the request wakes (for a run taken apart, the
//!   space's object orders each machine's object at once). A stopped run is **continued** by
//!   a new start ([`EXPORT_RESUME`], `pigeon export resume`): its job again, under a new run id,
//!   resuming each shard after the last key it decided, proposed for the passkey.
//! - **Kept** in the console's state bucket: the run's record ([`Kept`]: what the views read),
//!   each machine's snapshot apart ([`state_key`], one per shard, saved at each `checkpoint`
//!   and at the end of each slice), each machine's report once it ends ([`report_key`]), and
//!   the run's summary over its shards ([`summary_key`], [`Summary`]) once all have ended.
//! - **Shown** at `#exports` in the console (`web.console::host::exports`) and read as data at
//!   [`EXPORT_STATUS`]. This space's alone: not shared across federation.

pub mod host;
pub mod ports;

#[cfg(test)]
mod tests;

use pigeon_approvals::executor::Order;
use pigeon_approvals::record::Via;
use pigeon_approvals_audit::{Kind, Record};
use pigeon_buckets_backblaze::Lock;
use pigeon_buckets_export::{
    Comparison, Conflict, Counts, Ending, Failure, JobSpec, KEYS_MAX, Line, NAME, Report, Resume,
    StopSpec, new_run, valid_run,
};
use pigeon_kit::Env;
use pigeon_kit::address::{Address, SpaceRef};
use pigeon_kit::change::Subject;
use pigeon_kit::problem::{Problem, Problems};
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::console::WriteSubmission;
use pigeon_runtime_transport::exports::{START, STOP};
use pigeon_web_console::host::exports::{
    self as view, Compared, EXPORT_RESUME, EXPORT_STATUS, EXPORT_STOP, ExportAsk, ExportDetail,
    ExportResumeAsk, ExportRow, ExportStatusAsk, Figures,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::console::writes::{DISPATCH, Dispatch};
use crate::console::{Console, Reply, Req};
use crate::store::{Store, get_json, put_json, update};

pub use pigeon_runtime_transport::exports::{
    START as BUCKETS_EXPORT_START, STOP as BUCKETS_EXPORT_STOP,
};

/// Where the runs are kept, by run id: `<run>.json`.
pub const EXPORTS: &str = "_pigeon/console/exports/";
/// Where each machine (the run's, or each shard's) is kept while it runs.
pub const STATES: &str = "_pigeon/console/export-states/";
/// Where each machine's report is kept once it ends.
pub const REPORTS: &str = "_pigeon/console/export-reports/";
/// Where each run's summary over its shards is kept once they have all ended.
pub const SUMMARIES: &str = "_pigeon/console/export-summaries/";

/// The console's routes for exports, for a proposer key and the owner's session alike.
pub const ROUTES: &[&str] = &[EXPORT_STATUS, EXPORT_STOP, EXPORT_RESUME];

pub fn export_key(run: &str) -> String {
    format!("{EXPORTS}{run}.json")
}

pub fn state_key(machine: &str) -> String {
    format!("{STATES}{machine}.json")
}

pub fn report_key(machine: &str) -> String {
    format!("{REPORTS}{machine}.json")
}

pub fn summary_key(run: &str) -> String {
    format!("{SUMMARIES}{run}.json")
}

/// The name of the `Importer` object that steps machine `machine` of a run taken apart
/// (0.21.7): `<space>/export/<machine>`. A hydrate shard's object is `<space>/<shard run>`,
/// and a run id never holds a `/`, so the two never name the same object.
pub fn shard_object(space: &str, machine: &str) -> String {
    format!("{space}/export/{machine}")
}

/// A stop asked of a run that its host has not done yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    /// `stop`.
    pub want: String,
    pub by: String,
    pub at_ms: i64,
}

/// A run as kept at [`export_key`]: never a secret.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub run: String,
    /// The console's proposal and the approval it ran under.
    pub proposal: String,
    pub approval: String,
    /// The order's idempotency key (`<approval>/<digest>/<index>`).
    pub key: String,
    /// The subject's digest.
    pub subject: String,
    pub job: JobSpec,
    pub approved_by: String,
    pub approved_ms: i64,
    pub queued_ms: i64,
    /// `queued`, `running`, `stopping`, then `done`, `stopped` or `failed`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<Asked>,
    /// Its machines' run ids, once taken: the run's own, or one per shard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub machines: Vec<String>,
    /// Taken apart (0.21.7): each machine is stepped by an `Importer` object of its own
    /// ([`shard_object`]), the space's object only summing them. A run taken before (false)
    /// keeps every machine stepped by the space's object, in turns, as it was.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub apart: bool,
    /// Its machines' counts, summed.
    #[serde(default)]
    pub figures: Counts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    /// When its approved time ends, once taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_ms: Option<i64>,
    /// When the host steps it next; none once ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_ms: Option<i64>,
    /// Why it failed, in a line: never a secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Once ended: whether every source key is in B2, of its size (`Report::complete`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complete: Option<bool>,
}

impl Kept {
    pub fn ended(&self) -> bool {
        matches!(self.status.as_str(), "done" | "stopped" | "failed")
    }

    /// Its row in the console's views.
    pub fn row(&self) -> ExportRow<'_> {
        let c = &self.figures;
        ExportRow {
            run: &self.run,
            status: &self.status,
            asked: self.asked.as_ref().map(|a| a.want.as_str()),
            source: format!("{}/{}", self.job.source.bucket, self.job.source.prefix),
            dest: format!("{}/{}", self.job.dest.bucket, self.job.dest.prefix),
            dry_run: self.job.dry_run,
            shards: self.job.shard_count(),
            figures: Figures {
                listed: c.listed,
                copied: c.copied,
                bytes_copied: c.bytes_copied,
                same: c.same,
                conflict: c.conflict,
                failed: c.failed,
                would_copy: c.would_copy,
                would_copy_bytes: c.would_copy_bytes,
            },
            approved_by: &self.approved_by,
            queued_ms: self.queued_ms,
            updated_ms: self.updated_ms,
            ends_ms: self.ends_ms,
            error: self.error.as_deref(),
        }
    }
}

/// One machine's ending, and the last key it decided: where a continuation goes on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShardEnd {
    pub run: String,
    pub ending: Ending,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// A run's machines' reports together, kept at [`summary_key`] once all have ended: the run's
/// merged view (each machine's own report is at [`report_key`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub run: String,
    pub ending: Ending,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    pub counts: Counts,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<Conflict>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<Failure>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub multipart: Vec<Line>,
    pub shards: Vec<ShardEnd>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<Lock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<Comparison>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub problems: Problems,
    /// Every machine's report is complete.
    pub complete: bool,
}

/// Adds `b`'s counts to `a`'s.
pub fn add_counts(a: &mut Counts, b: &Counts) {
    a.listed += b.listed;
    a.listed_bytes += b.listed_bytes;
    a.copied += b.copied;
    a.bytes_copied += b.bytes_copied;
    a.same += b.same;
    a.same_bytes += b.same_bytes;
    a.conflict += b.conflict;
    a.failed += b.failed;
    a.would_copy += b.would_copy;
    a.would_copy_bytes += b.would_copy_bytes;
    a.writes += b.writes;
    a.bytes_written += b.bytes_written;
    a.parts += b.parts;
    a.raced += b.raced;
    a.throttled += b.throttled;
    a.throttle_ms += b.throttle_ms;
}

fn add_comparison(a: &mut Comparison, b: &Comparison) {
    a.source_objects += b.source_objects;
    a.source_bytes += b.source_bytes;
    a.target_objects += b.target_objects;
    a.target_bytes += b.target_bytes;
    a.same += b.same;
    a.missing += b.missing;
    a.extra += b.extra;
    a.size_differs += b.size_differs;
    a.repeated += b.repeated;
    a.reordered += b.reordered;
    a.unplaced += b.unplaced;
    let room = |n: usize| KEYS_MAX.saturating_sub(n);
    a.missing_keys.extend(
        b.missing_keys
            .iter()
            .take(room(a.missing_keys.len()))
            .cloned(),
    );
    a.extra_keys
        .extend(b.extra_keys.iter().take(room(a.extra_keys.len())).cloned());
    a.size_keys
        .extend(b.size_keys.iter().take(room(a.size_keys.len())).cloned());
    a.unplaced_keys.extend(
        b.unplaced_keys
            .iter()
            .take(room(a.unplaced_keys.len()))
            .cloned(),
    );
}

/// The run's ending over its machines': failed if any failed, else stopped if any stopped,
/// else done.
pub fn ending_of(endings: &[Ending]) -> Ending {
    if endings.contains(&Ending::Failed) {
        Ending::Failed
    } else if endings.contains(&Ending::Stopped) {
        Ending::Stopped
    } else {
        Ending::Done
    }
}

pub fn ending_word(e: Ending) -> &'static str {
    match e {
        Ending::Done => "done",
        Ending::Stopped => "stopped",
        Ending::Failed => "failed",
    }
}

/// The summary of `run` over its machines' `reports`, in shard order.
pub fn summarize(run: &str, reports: &[Report]) -> Summary {
    let mut s = Summary {
        run: run.to_owned(),
        ending: ending_of(&reports.iter().map(|r| r.ending).collect::<Vec<_>>()),
        dry_run: reports.iter().any(|r| r.dry_run),
        counts: Counts::default(),
        conflicts: Vec::new(),
        failures: Vec::new(),
        multipart: Vec::new(),
        shards: Vec::new(),
        lock: reports.iter().find_map(|r| r.lock.clone()),
        comparison: None,
        notes: Vec::new(),
        problems: Problems::new(),
        complete: !reports.is_empty() && reports.iter().all(Report::complete),
    };
    for r in reports {
        add_counts(&mut s.counts, &r.counts);
        let room = |n: usize| KEYS_MAX.saturating_sub(n);
        s.conflicts
            .extend(r.conflicts.iter().take(room(s.conflicts.len())).cloned());
        s.failures
            .extend(r.failures.iter().take(room(s.failures.len())).cloned());
        s.multipart
            .extend(r.multipart.iter().take(room(s.multipart.len())).cloned());
        if let Some(c) = &r.comparison {
            add_comparison(s.comparison.get_or_insert_with(Comparison::default), c);
        }
        let tag = |line: &str| {
            if reports.len() > 1 {
                format!("{}: {line}", r.run)
            } else {
                line.to_owned()
            }
        };
        s.notes.extend(r.notes.iter().map(|n| tag(n)));
        for p in r.problems.iter() {
            let mut p = p.clone();
            p.message = tag(&p.message);
            s.problems.push(p);
        }
        s.shards.push(ShardEnd {
            run: r.run.clone(),
            ending: r.ending,
            after: r.after.clone(),
        });
    }
    s
}

/// The destination's Object Lock in words.
pub fn lock_words(l: &Lock) -> String {
    if !l.readable {
        return "not readable with this key".into();
    }
    match (&l.default_retention, l.enabled) {
        (Some(r), _) => format!("a default retention: {} for {} days", r.mode, r.days),
        (None, true) => "enabled, no default retention".into(),
        (None, false) => "not enabled".into(),
    }
}

/// What a run's view shows of its summary.
pub fn detail(s: &Summary) -> ExportDetail {
    ExportDetail {
        conflicts: s
            .conflicts
            .iter()
            .take(view::KEYS_LISTED)
            .map(|c| (c.key.clone(), c.dest_key.clone(), c.size, c.dest_size))
            .collect(),
        failures: s
            .failures
            .iter()
            .take(view::KEYS_LISTED)
            .map(|f| (f.key.clone(), f.reason.clone()))
            .collect(),
        multipart: s
            .multipart
            .iter()
            .take(view::KEYS_LISTED)
            .map(|l| (l.dest_key.clone(), l.parts, l.sha256.clone()))
            .collect(),
        compared: s.comparison.as_ref().map(|c| Compared {
            source: c.source_objects,
            target: c.target_objects,
            missing: c.missing,
            extra: c.extra,
            size_differs: c.size_differs,
            unplaced: c.unplaced,
            keys: c
                .missing_keys
                .iter()
                .map(|l| &l.key)
                .chain(c.size_keys.iter().map(|s| &s.key))
                .chain(c.unplaced_keys.iter().map(|l| &l.key))
                .take(view::KEYS_LISTED)
                .cloned()
                .collect(),
        }),
        complete: (!s.dry_run).then_some(s.complete),
        after: s
            .shards
            .iter()
            .map(|e| (e.run.clone(), e.after.clone()))
            .collect(),
        lock: s.lock.as_ref().map(lock_words),
        notes: s.notes.clone(),
        problems: s.problems.iter().map(|p| p.to_string()).collect(),
    }
}

/// The continuation of stopped run `k`, its machines having ended as `summary` says: its job
/// again under a new run id, each shard resuming after the last key it decided.
pub fn continuation(
    k: &Kept,
    summary: &Summary,
    max_minutes: Option<u64>,
    env: &Env,
) -> Result<JobSpec, String> {
    if summary.ending != Ending::Stopped {
        return Err(format!(
            "run {} ended {}: only a stopped run is continued",
            k.run,
            ending_word(summary.ending)
        ));
    }
    let resume = |e: &ShardEnd| Resume {
        run: e.run.clone(),
        after: e.after.clone(),
    };
    let mut job = k.job.clone();
    job.run = new_run(env, &job.source.bucket);
    job.resume = None;
    job.resumes = None;
    if let Some(m) = max_minutes {
        job.max_minutes = m;
    }
    match summary.shards.as_slice() {
        [one] if job.shard_count() <= 1 => job.resume = Some(resume(one)),
        all if all.len() == job.shard_count() as usize => {
            job.resumes = Some(all.iter().map(resume).collect());
        }
        all => {
            return Err(format!(
                "run {} has {} shard reports of {}",
                k.run,
                all.len(),
                job.shard_count()
            ));
        }
    }
    job.check()
        .into_result(())
        .map_err(|p| format!("the continuation: {p}"))?;
    Ok(job)
}

/// `buckets.export.start`'s job, refused unless it checks, is this space's and whole.
pub fn check(space: &str, subject: &Subject) -> Result<JobSpec, String> {
    pigeon_runtime_transport::exports::job_of(space, subject)
}

/// `buckets.export.stop`'s run, refused unless it checks and is this space's.
pub fn check_stop(space: &str, subject: &Subject) -> Result<StopSpec, String> {
    let s: StopSpec = subject.change_as().map_err(|p| p.to_string())?;
    s.check()
        .into_result(())
        .map_err(|p| format!("the stop: {p}"))?;
    if s.space != space || !subject.to.is_in(&SpaceRef::local(space)) {
        return Err(format!("the run is in space {}, not in {space}", s.space));
    }
    Ok(s)
}

fn answer(k: &Kept) -> Value {
    json!({
        "run": k.run,
        "status": k.status,
        "queued_for": "Exporter",
        "kept": export_key(&k.run),
    })
}

/// Keeps an approved start for the `Importer`, once: handed on again, it answers as before.
pub async fn dispatch<S: Store>(state: &S, d: &Dispatch<'_>) -> Result<Value, Problems> {
    let refuse = |m: String| Problems::one(Problem::error(DISPATCH, m));
    let space = d.order.subject.to.space.id.clone();
    let job = check(&space, &d.order.subject).map_err(refuse)?;
    let key = export_key(&job.run);
    if let Some((k, _)) = get_json::<S, Kept>(state, &key).await.map_err(refuse)? {
        if k.key == d.order.key {
            return Ok(answer(&k));
        }
        return Err(refuse(format!(
            "run {} was started before, under approval {}: a run id starts once",
            job.run, k.approval
        )));
    }
    let (approved_by, approved_ms) = d.approved();
    let k = Kept {
        run: job.run.clone(),
        proposal: d.proposal.to_owned(),
        approval: d.approval.id.clone(),
        key: d.order.key.clone(),
        subject: d.order.subject.digest().to_string(),
        job,
        approved_by,
        approved_ms,
        queued_ms: d.now_ms,
        status: "queued".into(),
        asked: None,
        machines: Vec::new(),
        apart: false,
        figures: Counts::default(),
        started_ms: None,
        ends_ms: None,
        updated_ms: None,
        wake_ms: Some(d.now_ms),
        error: None,
        complete: None,
    };
    put_json(state, &key, &k).await.map_err(refuse)?;
    Ok(answer(&k))
}

/// An approved `buckets.export.stop`: the stop kept on the run for the `Importer`. Once: a run
/// already asked, or ended, answers as it is.
pub async fn dispatch_stop<S: Store>(state: &S, d: &Dispatch<'_>) -> Result<Value, Problems> {
    let refuse = |m: String| Problems::one(Problem::error(DISPATCH, m));
    let space = d.order.subject.to.space.id.clone();
    let s = check_stop(&space, &d.order.subject).map_err(refuse)?;
    let (by, _) = d.approved();
    let k = update(state, &export_key(&s.run), |k: &mut Kept| {
        if k.ended() || k.asked.is_some() {
            return Ok(false);
        }
        k.asked = Some(Asked {
            want: "stop".into(),
            by: by.clone(),
            at_ms: d.now_ms,
        });
        Ok(true)
    })
    .await
    .map_err(refuse)?
    .ok_or_else(|| refuse(format!("no export {} is kept here", s.run)))?;
    Ok(answer(&k))
}

/// What was kept for `order` when it was handed on; none when it never was.
pub async fn kept<S: Store>(state: &S, order: &Order) -> Result<Option<Value>, String> {
    let tool = order.subject.to.tool_ref().to_string();
    if tool == STOP {
        let Ok(s) = order.subject.change_as::<StopSpec>() else {
            return Ok(None);
        };
        let got = get_json::<S, Kept>(state, &export_key(&s.run)).await?;
        return Ok(got
            .filter(|(k, _)| k.asked.is_some() || k.ended())
            .map(|(k, _)| answer(&k)));
    }
    let Ok(job) = order.subject.change_as::<JobSpec>() else {
        return Ok(None);
    };
    if job.check().into_result(()).is_err() {
        return Ok(None);
    }
    let got = get_json::<S, Kept>(state, &export_key(&job.run)).await?;
    Ok(got
        .filter(|(k, _)| k.key == order.key)
        .map(|(k, _)| answer(&k)))
}

/// Every run kept in `state`, newest first.
pub async fn kept_all<S: Store>(state: &S) -> Result<Vec<Kept>, String> {
    let mut out = Vec::new();
    for l in state.list(EXPORTS).await? {
        if !l.key.ends_with(".json") {
            continue;
        }
        match get_json::<S, Kept>(state, &l.key).await {
            Ok(Some((k, _))) => out.push(k),
            Ok(None) => {}
            Err(e) => crate::log(&format!("{} not read: {e}", l.key)),
        }
    }
    out.sort_by(|a, b| b.queued_ms.cmp(&a.queued_ms).then(b.run.cmp(&a.run)));
    Ok(out)
}

fn bad_run(run: &str) -> Result<(), Reply> {
    if valid_run(run) {
        Ok(())
    } else {
        Err(Reply::error(422, "a run id is 1 to 96 of a-z, 0-9 and -"))
    }
}

fn internal(e: impl std::fmt::Display) -> Reply {
    Reply::internal(e)
}

fn with_run(r: Reply, run: &str) -> Reply {
    match r {
        Reply::Json {
            status,
            mut body,
            set_cookie,
        } => {
            body["run"] = json!(run);
            Reply::Json {
                status,
                body,
                set_cookie,
            }
        }
        other => other,
    }
}

/// The audit record of `person` stopping run `k`.
pub fn stop_record(space: &str, k: &Kept, person: &str, via: Via, at_ms: i64) -> Record {
    let mut r = Record::new(
        Kind::Stopped,
        at_ms,
        person,
        format!("export {} stopped by {person}", k.run),
    );
    r.approval = Some(k.approval.clone());
    r.digest = Some(k.subject.clone());
    r.subjects = vec![Address::new(space, NAME, "stop").to_string()];
    r.by = Some(person.to_owned());
    r.via = Some(via);
    r.key = Some(k.key.clone());
    r
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// Every run kept, newest first.
    pub async fn exports_kept(&self) -> Result<Vec<Kept>, String> {
        kept_all(self.state).await
    }

    /// Whether a run is queued, running or stopping: the executor keeps the `Importer` awake.
    pub async fn exports_under_way(&self) -> bool {
        self.exports_kept()
            .await
            .is_ok_and(|k| k.iter().any(|k| view::under_way(&k.status)))
    }

    async fn export(&self, run: &str) -> Result<Kept, Reply> {
        bad_run(run)?;
        get_json::<S, Kept>(self.state, &export_key(run))
            .await
            .map_err(internal)?
            .map(|(k, _)| k)
            .ok_or_else(|| Reply::error(404, format!("no export {run} is kept here")))
    }

    async fn summary(&self, run: &str) -> Result<Option<Summary>, Reply> {
        Ok(get_json::<S, Summary>(self.state, &summary_key(run))
            .await
            .map_err(internal)?
            .map(|(s, _)| s))
    }

    /// The Exports view (`EXPORTS_VIEW`): the newest runs.
    pub async fn exports_view(&self) -> Result<Reply, Reply> {
        let kept = self.exports_kept().await.map_err(internal)?;
        let rows: Vec<ExportRow<'_>> = kept
            .iter()
            .take(view::EXPORTS_SHOWN)
            .map(Kept::row)
            .collect();
        let none = format!(
            "The record selects no {NAME}: select it, with its Backblaze B2 destination in its \
             options, to export a bucket."
        );
        let why = self.cfg.record.selection(NAME).is_none().then_some(none);
        Ok(view::exports_view(&rows, why.as_deref()))
    }

    /// One run's view: its record, and its summary once it ended.
    pub async fn export_view(&self, req: &Req<'_>, now_ms: i64) -> Result<Reply, Reply> {
        let run = view::run_query(req.path).ok_or_else(|| Reply::error(404, "no such run"))?;
        let k = self.export(run).await?;
        let d = self
            .summary(run)
            .await?
            .as_ref()
            .map(detail)
            .unwrap_or_default();
        Ok(view::export_view(&k.row(), &d, now_ms))
    }

    /// `pigeon export` and the page's buttons: [`EXPORT_STATUS`], [`EXPORT_STOP`] and
    /// [`EXPORT_RESUME`], as `by` (the owner, or a proposer key's name).
    pub async fn export_route(&self, by: &str, req: &Req<'_>, env: &Env) -> Result<Reply, Reply> {
        match req.bare() {
            EXPORT_STATUS => self.export_status(req).await,
            EXPORT_STOP => self.export_stop(req, by, Via::Session, env).await,
            EXPORT_RESUME => self.export_resume(req, by, env).await,
            _ => Err(Reply::error(404, "no such route")),
        }
    }

    /// The runs as data, or one with its summary and each machine's report.
    async fn export_status(&self, req: &Req<'_>) -> Result<Reply, Reply> {
        let ask: ExportStatusAsk = if req.body.is_empty() {
            ExportStatusAsk::default()
        } else {
            Reply::parse(req.body)?
        };
        let Some(run) = ask.run else {
            let kept = self.exports_kept().await.map_err(internal)?;
            let runs: Vec<&Kept> = kept.iter().take(view::EXPORTS_SHOWN).collect();
            return Ok(Reply::json(200, json!({"ok": true, "runs": runs})));
        };
        let k = self.export(&run).await?;
        let summary = self.summary(&run).await?;
        let mut reports = Vec::new();
        let mut shards = Vec::new();
        for m in &k.machines {
            let report = get_json::<S, Report>(self.state, &report_key(m))
                .await
                .map_err(internal)?
                .map(|(r, _)| r);
            shards.push(self.shard_status(&k, m, report.as_ref()).await?);
            reports.extend(report);
        }
        Ok(Reply::json(
            200,
            json!({
                "ok": true, "run": k, "summary": summary, "reports": reports, "shards": shards,
            }),
        ))
    }

    /// Machine `machine` of run `k` as it is (0.21.7): where it steps, whether it ended (its
    /// report's ending), when it is stepped next and its counts so far.
    async fn shard_status(
        &self,
        k: &Kept,
        machine: &str,
        report: Option<&Report>,
    ) -> Result<Value, Reply> {
        let held = get_json::<S, host::Held>(self.state, &state_key(machine))
            .await
            .map_err(internal)?
            .map(|(h, _)| h);
        let counts = match (report, &held) {
            (Some(r), _) => Some(r.counts.clone()),
            (None, Some(h)) => {
                use pigeon_kit::machine::Machine as _;
                pigeon_buckets_export::Export::load(h.machine.clone())
                    .ok()
                    .map(|m| m.counts)
            }
            (None, None) => None,
        };
        Ok(json!({
            "machine": machine,
            "object": if k.apart {
                shard_object(&self.cfg.space, machine)
            } else {
                self.cfg.space.clone()
            },
            "ending": report.map(|r| ending_word(r.ending)),
            "wake_ms": held.as_ref().filter(|h| !h.ended).and_then(|h| h.wake_ms),
            "counts": counts,
        }))
    }

    /// Asks run `{run}` to stop, for `person` signed in `via`: kept on the run for the
    /// `Importer`, which this request wakes; audited once. Asked again before it is done, it
    /// answers as before.
    pub async fn export_stop(
        &self,
        req: &Req<'_>,
        person: &str,
        via: Via,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let ask: ExportAsk = Reply::parse(req.body)?;
        bad_run(&ask.run)?;
        let (mut asked, mut refused) = (false, None);
        let kept = update(self.state, &export_key(&ask.run), |k: &mut Kept| {
            (asked, refused) = (false, None);
            if k.asked.is_some() {
                return Ok(false);
            }
            if !view::may_stop(&k.status) {
                refused = Some(k.status.clone());
                return Ok(false);
            }
            k.asked = Some(Asked {
                want: "stop".into(),
                by: person.to_owned(),
                at_ms: env.now_ms,
            });
            asked = true;
            Ok(true)
        })
        .await
        .map_err(internal)?
        .ok_or_else(|| Reply::error(404, format!("no export {} is kept here", ask.run)))?;
        if let Some(status) = refused {
            return Err(Reply::error(
                409,
                format!("export {} is {status}: it cannot stop", ask.run),
            ));
        }
        // Asked again, the `Importer` is told again: the first order may have been lost.
        self.order(crate::console::imports::Order::Export {
            run: kept.run.clone(),
        });
        if asked {
            self.audit(
                &format!("export-{}-stop-{}", kept.run, env.now_ms),
                &stop_record(&self.cfg.space, &kept, person, via, env.now_ms),
            )
            .await;
        }
        Ok(Reply::json(
            200,
            json!({"ok": true, "run": kept.run, "status": kept.status, "asked": "stop"}),
        ))
    }

    /// Proposes, as `by`, the continuation of stopped run `{run}`: its job again under a new
    /// run id, each shard after the last key it decided, filed as any write is.
    pub async fn export_resume(&self, req: &Req<'_>, by: &str, env: &Env) -> Result<Reply, Reply> {
        let ask: ExportResumeAsk = Reply::parse(req.body)?;
        let k = self.export(&ask.run).await?;
        if !view::may_resume(&k.status) {
            return Err(Reply::error(
                409,
                format!(
                    "export {} is {}: only a stopped run is continued",
                    k.run, k.status
                ),
            ));
        }
        let summary = self.summary(&k.run).await?.ok_or_else(|| {
            Reply::error(
                409,
                format!("export {} has no summary to go on from", k.run),
            )
        })?;
        let job =
            continuation(&k, &summary, ask.max_minutes, env).map_err(|e| Reply::error(409, e))?;
        let subject = pigeon_runtime_transport::exports::start_subject(&job)
            .map_err(|e| Reply::error(422, e))?;
        let reason = if ask.reason.trim().is_empty() {
            format!("continue export {}", k.run)
        } else {
            ask.reason.clone()
        };
        let r = self
            .file_write(
                by,
                WriteSubmission {
                    subject,
                    reason,
                    also: Vec::new(),
                },
                env,
            )
            .await?;
        Ok(with_run(r, &job.run))
    }
}

/// A capability write's proposal of `tool` checked against the space as it is (the
/// selection's destination, the bound buckets): only `buckets.export.start` is, here.
pub fn admit_write(
    cfg: &crate::console::Config,
    tool: &str,
    subject: &Subject,
) -> Result<(), String> {
    if tool != START {
        return Ok(());
    }
    let job = check(&cfg.space, subject)?;
    pigeon_runtime_transport::exports::admit(&cfg.record, &cfg.settings, &job)
}
