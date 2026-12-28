//! Transcodes: `media.transcode` runs, each making a checked lighter copy of the space's videos,
//! sounds and pictures. It never changes or deletes a source.
//!
//! - **Started** by the write `media.transcode.start`, proposed (`pigeon transcode start`) and
//!   approved with the passkey as any capability write is. The job must name the container image
//!   the settings name (`transport::transcodes::admit`): checked when it is proposed, and again
//!   when it is taken. Once claimed, [`dispatch`] keeps the run at [`run_key`], `queued`.
//! - **Run** by the space's `Importer` object ([`host::Runs`]), which gives each of its machines
//!   to a `Transcoder` object ([`host::Stepper`], named by [`machine_object`]) that steps it and
//!   owns one container.
//! - **Stopped** by the session, a proposer key ([`TRANSCODE_STOP`]: it narrows) or an approved
//!   `media.transcode.stop`, kept on the record ([`Asked`]) for the machines' next slice. A
//!   stopped run is **continued** by a new start ([`TRANSCODE_RESUME`]).
//! - **Kept** in the console's state bucket: the run ([`Kept`]), each machine ([`state_key`]) and
//!   its report ([`report_key`]), and the run's [`Summary`] once all have ended.
//! - **Shown** at `#transcodes` in the console, and read as data at [`TRANSCODE_STATUS`].

pub mod host;
pub mod index;
pub mod ports;
pub mod shell;
pub mod source;

#[cfg(test)]
mod tests;

use pigeon_approvals::executor::Order;
use pigeon_approvals::record::Via;
use pigeon_approvals_audit::{Kind, Record};
use pigeon_kit::Env;
use pigeon_kit::address::{Address, SpaceRef};
use pigeon_kit::change::Subject;
use pigeon_kit::machine::Machine as _;
use pigeon_kit::problem::{Problem, Problems};
use pigeon_media_transcode::{
    Counts, Ending, Failure, JobSpec, Line, NAME, Report, Resume, StopSpec, Transcode, new_run,
    says, valid_run,
};
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::console::WriteSubmission;
use pigeon_runtime_transport::transcodes as wire;
use pigeon_web_console::host::transcodes::{
    self as view, Figures, MadeLine, TRANSCODE_RESUME, TRANSCODE_STATUS, TRANSCODE_STOP,
    TranscodeAsk, TranscodeDetail, TranscodeResumeAsk, TranscodeRow, TranscodeStatusAsk,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::console::writes::{DISPATCH, Dispatch};
use crate::console::{Console, Reply, Req};
use crate::store::{Store, get_json, put_json, update};

pub use pigeon_runtime_transport::transcodes::{
    START as MEDIA_TRANSCODE_START, STOP as MEDIA_TRANSCODE_STOP,
};

/// Where the runs are kept, by run id: `<run>.json`.
pub const RUNS: &str = "_pigeon/console/transcodes/";
/// Where each machine (the run's, or each shard's) is kept while it runs.
pub const STATES: &str = "_pigeon/console/transcode-states/";
/// Where each machine's report is kept once it ends.
pub const REPORTS: &str = "_pigeon/console/transcode-reports/";
/// Where each run's summary is kept once its machines have all ended.
pub const SUMMARIES: &str = "_pigeon/console/transcode-summaries/";
/// The binding of the class whose objects step a machine and own a container.
pub const BINDING: &str = pigeon_cloud_cloudflare::apply::TRANSCODER_BINDING;
/// Whom an approved write is queued for, as its answer says.
pub const QUEUED_FOR: &str = "Transcoder";
/// The most files made, and not made, that a summary lists of each.
pub const LINES_MAX: usize = 500;

/// The console's routes for transcodes, for a proposer key and the owner's session alike.
pub const ROUTES: &[&str] = &[TRANSCODE_STATUS, TRANSCODE_STOP, TRANSCODE_RESUME];

pub fn run_key(run: &str) -> String {
    format!("{RUNS}{run}.json")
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

/// The name of the `Transcoder` object that steps machine `machine`.
pub fn machine_object(space: &str, machine: &str) -> String {
    format!("{space}/{machine}")
}

/// A stop asked of a run that its host has not done yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    /// `stop`.
    pub want: String,
    pub by: String,
    pub at_ms: i64,
}

/// A run as kept at [`run_key`].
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
    /// Its machines' run ids, once taken: the run's own, or one for each shard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub machines: Vec<String>,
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
    /// Why it failed, in a line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Once ended: whether every file asked for was decided (`Report::complete`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complete: Option<bool>,
}

impl Kept {
    pub fn ended(&self) -> bool {
        matches!(self.status.as_str(), "done" | "stopped" | "failed")
    }

    /// Its row in the console's views.
    pub fn row(&self) -> TranscodeRow<'_> {
        let c = &self.figures;
        TranscodeRow {
            run: &self.run,
            status: &self.status,
            asked: self.asked.as_ref().map(|a| a.want.as_str()),
            says: says(&self.job),
            dry_run: self.job.dry_run,
            figures: Figures {
                listed: c.listed,
                media: c.media,
                held: c.held,
                made: c.made,
                made_from_bytes: c.made_from_bytes,
                made_bytes: c.made_bytes,
                left: c.passthrough + c.kept + c.unreadable,
                failed: c.failed,
                would_take: c.would_take,
                would_take_bytes: c.would_take_bytes,
            },
            approved_by: &self.approved_by,
            queued_ms: self.queued_ms,
            updated_ms: self.updated_ms,
            ends_ms: self.ends_ms,
            error: self.error.as_deref(),
        }
    }
}

/// One machine's ending, and the last source it decided: where a continuation goes on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineEnd {
    pub run: String,
    pub ending: Ending,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// A run's machines' reports together, kept at [`summary_key`] once all have ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub run: String,
    pub ending: Ending,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    pub counts: Counts,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<Failure>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub made: Vec<Line>,
    /// In shard order.
    pub machines: Vec<MachineEnd>,
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub problems: Problems,
    /// Every machine's report is complete.
    pub complete: bool,
}

/// Adds `b`'s counts to `a`'s.
pub fn add_counts(a: &mut Counts, b: &Counts) {
    // Taken apart by name: a count added to the job is added here, or this does not build.
    let Counts {
        listed,
        media,
        absent,
        too_large,
        held,
        files,
        bytes,
        made,
        made_from_bytes,
        made_bytes,
        passthrough,
        kept,
        unreadable,
        failed,
        would_take,
        would_take_bytes,
        pieces,
        pieces_found,
        lost,
    } = b;
    a.listed += listed;
    a.media += media;
    a.absent += absent;
    a.too_large += too_large;
    a.held += held;
    a.files += files;
    a.bytes += bytes;
    a.made += made;
    a.made_from_bytes += made_from_bytes;
    a.made_bytes += made_bytes;
    a.passthrough += passthrough;
    a.kept += kept;
    a.unreadable += unreadable;
    a.failed += failed;
    a.would_take += would_take;
    a.would_take_bytes += would_take_bytes;
    a.pieces += pieces;
    a.pieces_found += pieces_found;
    a.lost += lost;
}

/// The run's ending over its machines': failed if any failed, else stopped if any stopped,
/// else done.
fn ending_of(reports: &[Report]) -> Ending {
    let any = |e: Ending| reports.iter().any(|r| r.ending == e);
    if any(Ending::Failed) {
        Ending::Failed
    } else if any(Ending::Stopped) {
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
        ending: ending_of(reports),
        dry_run: reports.iter().any(|r| r.dry_run),
        counts: Counts::default(),
        failures: Vec::new(),
        made: Vec::new(),
        machines: Vec::new(),
        problems: Problems::new(),
        complete: !reports.is_empty() && reports.iter().all(Report::complete),
    };
    for r in reports {
        add_counts(&mut s.counts, &r.counts);
        let room = LINES_MAX.saturating_sub(s.failures.len());
        s.failures.extend(r.failures.iter().take(room).cloned());
        let room = LINES_MAX.saturating_sub(s.made.len());
        s.made.extend(r.made.iter().take(room).cloned());
        for p in r.problems.iter() {
            let mut p = p.clone();
            if reports.len() > 1 {
                p.message = format!("{}: {}", r.run, p.message);
            }
            s.problems.push(p);
        }
        s.machines.push(MachineEnd {
            run: r.run.clone(),
            ending: r.ending,
            after: r.after.clone(),
        });
    }
    s
}

/// What a run's view shows of its summary.
fn detail(s: &Summary) -> TranscodeDetail {
    TranscodeDetail {
        made: s
            .made
            .iter()
            .take(view::FILES_LISTED)
            .map(|l| MadeLine {
                sha256: l.sha256.clone(),
                mime: l.mime.clone(),
                size: l.size,
                output_size: l.output_size,
                similarity: l.similarity,
            })
            .collect(),
        failures: s
            .failures
            .iter()
            .take(view::FILES_LISTED)
            .map(|f| (f.sha256.clone(), f.mime.clone(), f.reason.clone()))
            .collect(),
        problems: s.problems.iter().map(|p| p.to_string()).collect(),
    }
}

/// The continuation of stopped run `k`: its job again under a new run id and the image the
/// settings name now, each machine going on after the last source it decided. One that had ended
/// goes on after its last too, and finds little.
pub fn continuation(
    k: &Kept,
    summary: &Summary,
    image: &str,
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
    let mut job = JobSpec {
        run: new_run(env),
        image: image.to_owned(),
        max_minutes: max_minutes.unwrap_or(k.job.max_minutes),
        resume: None,
        resumes: None,
        ..k.job.clone()
    };
    let mut from: Vec<Resume> = summary
        .machines
        .iter()
        .map(|e| Resume {
            run: e.run.clone(),
            after: e.after.clone(),
        })
        .collect();
    if from.len() != job.shard_count() as usize {
        return Err(format!(
            "run {} has {} reports of {}",
            k.run,
            from.len(),
            job.shard_count()
        ));
    }
    if job.shard_count() == 1 {
        job.resume = from.pop();
    } else {
        job.resumes = Some(from);
    }
    job.check()
        .into_result(())
        .map_err(|p| format!("the continuation: {p}"))?;
    Ok(job)
}

/// `media.transcode.start`'s job, refused unless it checks, is this space's and whole.
pub fn check(space: &str, subject: &Subject) -> Result<JobSpec, String> {
    wire::job_of(space, subject)
}

/// `media.transcode.stop`'s run, refused unless it checks and is this space's.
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

/// A capability write's proposal of `tool` checked against the space as it is: only
/// `media.transcode.start` is, here.
pub fn admit_write(
    cfg: &crate::console::Config,
    tool: &str,
    subject: &Subject,
) -> Result<(), String> {
    if tool != wire::START {
        return Ok(());
    }
    wire::admit(&cfg.record, &cfg.settings, &check(&cfg.space, subject)?)
}

fn answer(k: &Kept) -> Value {
    json!({
        "run": k.run,
        "status": k.status,
        "queued_for": QUEUED_FOR,
        "kept": run_key(&k.run),
    })
}

/// Keeps an approved start for the `Importer`, once: handed on again, it answers as before.
pub async fn dispatch<S: Store>(state: &S, d: &Dispatch<'_>) -> Result<Value, Problems> {
    let refuse = |m: String| Problems::one(Problem::error(DISPATCH, m));
    let space = d.order.subject.to.space.id.clone();
    let job = check(&space, &d.order.subject).map_err(refuse)?;
    let key = run_key(&job.run);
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
        figures: Counts::default(),
        started_ms: None,
        ends_ms: None,
        updated_ms: None,
        error: None,
        complete: None,
    };
    put_json(state, &key, &k).await.map_err(refuse)?;
    Ok(answer(&k))
}

/// An approved `media.transcode.stop`, kept on the run. A run already asked, or ended, answers as
/// it is.
pub async fn dispatch_stop<S: Store>(state: &S, d: &Dispatch<'_>) -> Result<Value, Problems> {
    let refuse = |m: String| Problems::one(Problem::error(DISPATCH, m));
    let space = d.order.subject.to.space.id.clone();
    let s = check_stop(&space, &d.order.subject).map_err(refuse)?;
    let (by, _) = d.approved();
    let k = update(state, &run_key(&s.run), |k: &mut Kept| {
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
    .ok_or_else(|| refuse(format!("no transcode {} is kept here", s.run)))?;
    Ok(answer(&k))
}

/// What was kept for `order` when it was handed on; none when it never was.
pub async fn kept<S: Store>(state: &S, order: &Order) -> Result<Option<Value>, String> {
    let stop = order.subject.to.tool_ref().to_string() == wire::STOP;
    let run = if stop {
        order.subject.change_as::<StopSpec>().map(|s| s.run)
    } else {
        order.subject.change_as::<JobSpec>().map(|j| j.run)
    };
    let Some(run) = run.ok().filter(|r| valid_run(r)) else {
        return Ok(None);
    };
    let got = get_json::<S, Kept>(state, &run_key(&run)).await?;
    Ok(got
        .filter(|(k, _)| {
            if stop {
                k.asked.is_some() || k.ended()
            } else {
                k.key == order.key
            }
        })
        .map(|(k, _)| answer(&k)))
}

/// Every run kept in `state`, newest first.
pub async fn kept_all<S: Store>(state: &S) -> Result<Vec<Kept>, String> {
    let mut out = Vec::new();
    for l in state.list(RUNS).await? {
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
fn stop_record(space: &str, k: &Kept, person: &str, at_ms: i64) -> Record {
    let mut r = Record::new(
        Kind::Stopped,
        at_ms,
        person,
        format!("transcode {} stopped by {person}", k.run),
    );
    r.approval = Some(k.approval.clone());
    r.digest = Some(k.subject.clone());
    r.subjects = vec![Address::new(space, NAME, "stop").to_string()];
    r.by = Some(person.to_owned());
    r.via = Some(Via::Session);
    r.key = Some(k.key.clone());
    r
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// Whether a run is queued, running or stopping: the executor keeps the `Importer` awake.
    pub async fn transcodes_under_way(&self) -> bool {
        kept_all(self.state)
            .await
            .is_ok_and(|k| k.iter().any(|k| view::under_way(&k.status)))
    }

    async fn transcode(&self, run: &str) -> Result<Kept, Reply> {
        if !valid_run(run) {
            return Err(Reply::error(422, "a run id is 1 to 96 of a-z, 0-9 and -"));
        }
        get_json::<S, Kept>(self.state, &run_key(run))
            .await
            .map_err(Reply::internal)?
            .map(|(k, _)| k)
            .ok_or_else(|| Reply::error(404, format!("no transcode {run} is kept here")))
    }

    async fn transcode_summary(&self, run: &str) -> Result<Option<Summary>, Reply> {
        Ok(get_json::<S, Summary>(self.state, &summary_key(run))
            .await
            .map_err(Reply::internal)?
            .map(|(s, _)| s))
    }

    /// The Transcodes view (`TRANSCODES_VIEW`): the newest runs.
    pub async fn transcodes_view(&self) -> Result<Reply, Reply> {
        let kept = kept_all(self.state).await.map_err(Reply::internal)?;
        let rows: Vec<TranscodeRow<'_>> = kept
            .iter()
            .take(view::TRANSCODES_SHOWN)
            .map(Kept::row)
            .collect();
        let why = if self.cfg.record.selection(NAME).is_none() {
            Some(format!(
                "The record selects no {NAME}: select it to start one."
            ))
        } else {
            wire::image_of(&self.cfg.settings).err()
        };
        Ok(view::transcodes_view(&rows, why.as_deref()))
    }

    /// One run's view: its record, and its summary once it ended.
    pub async fn transcode_view(&self, req: &Req<'_>, now_ms: i64) -> Result<Reply, Reply> {
        let run = view::run_query(req.path).ok_or_else(|| Reply::error(404, "no such run"))?;
        let k = self.transcode(run).await?;
        let summary = self.transcode_summary(run).await?;
        let d = summary.as_ref().map(detail).unwrap_or_default();
        Ok(view::transcode_view(&k.row(), &d, now_ms))
    }

    /// `pigeon transcode` and the page's buttons, as `by` (the owner, or a proposer key's name).
    pub async fn transcode_route(
        &self,
        by: &str,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        match req.bare() {
            TRANSCODE_STATUS => self.transcode_status(req).await,
            TRANSCODE_STOP => self.transcode_stop(req, by, env).await,
            TRANSCODE_RESUME => self.transcode_resume(req, by, env).await,
            _ => Err(Reply::error(404, "no such route")),
        }
    }

    /// The runs as data, or one with its summary and where each of its machines is.
    async fn transcode_status(&self, req: &Req<'_>) -> Result<Reply, Reply> {
        let ask: TranscodeStatusAsk = if req.body.is_empty() {
            TranscodeStatusAsk::default()
        } else {
            Reply::parse(req.body)?
        };
        let Some(run) = ask.run else {
            let kept = kept_all(self.state).await.map_err(Reply::internal)?;
            let runs: Vec<&Kept> = kept.iter().take(view::TRANSCODES_SHOWN).collect();
            return Ok(Reply::json(200, json!({"ok": true, "runs": runs})));
        };
        let k = self.transcode(&run).await?;
        let summary = self.transcode_summary(&run).await?;
        let mut machines = Vec::new();
        for m in &k.machines {
            machines.push(self.machine_status(m).await?);
        }
        Ok(Reply::json(
            200,
            json!({"ok": true, "run": k, "summary": summary, "machines": machines}),
        ))
    }

    /// Machine `id` as it was last kept: its counts, and the file in its hand.
    async fn machine_status(&self, id: &str) -> Result<Value, Reply> {
        let report = get_json::<S, Report>(self.state, &report_key(id))
            .await
            .map_err(Reply::internal)?;
        if let Some((r, _)) = report {
            return Ok(json!({
                "machine": id, "ending": ending_word(r.ending), "counts": r.counts,
            }));
        }
        let held = get_json::<S, host::Held>(self.state, &state_key(id))
            .await
            .map_err(Reply::internal)?
            .map(|(h, _)| h);
        let m = held
            .as_ref()
            .and_then(|h| Transcode::load(h.machine.clone()).ok());
        Ok(json!({
            "machine": id,
            "wake_ms": held.as_ref().and_then(|h| h.wake_ms),
            "container": held.as_ref().is_some_and(|h| h.container.is_some()),
            "counts": m.as_ref().map(|m| &m.counts),
            "in_hand": m.as_ref().and_then(|m| m.work.as_ref()).map(|w| &w.source),
        }))
    }

    /// Asks run `{run}` to stop, for `person`: kept on the run for its machines, which this
    /// request wakes; audited once. Asked again before it is done, it answers as before.
    async fn transcode_stop(&self, req: &Req<'_>, person: &str, env: &Env) -> Result<Reply, Reply> {
        let ask: TranscodeAsk = Reply::parse(req.body)?;
        self.transcode(&ask.run).await?;
        let (mut asked, mut refused) = (false, None);
        let kept = update(self.state, &run_key(&ask.run), |k: &mut Kept| {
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
        .map_err(Reply::internal)?
        .ok_or_else(|| Reply::error(404, format!("no transcode {} is kept here", ask.run)))?;
        if let Some(status) = refused {
            return Err(Reply::error(
                409,
                format!("transcode {} is {status}: it cannot stop", ask.run),
            ));
        }
        // Asked again, the `Importer` is told again: the first order may have been lost.
        self.order(crate::console::imports::Order::Transcode {
            run: kept.run.clone(),
        });
        if asked {
            self.audit(
                &format!("transcode-{}-stop-{}", kept.run, env.now_ms),
                &stop_record(&self.cfg.space, &kept, person, env.now_ms),
            )
            .await;
        }
        Ok(Reply::json(
            200,
            json!({"ok": true, "run": kept.run, "status": kept.status, "asked": "stop"}),
        ))
    }

    /// Proposes, as `by`, the continuation of stopped run `{run}`, filed as any write is.
    async fn transcode_resume(&self, req: &Req<'_>, by: &str, env: &Env) -> Result<Reply, Reply> {
        let ask: TranscodeResumeAsk = Reply::parse(req.body)?;
        let k = self.transcode(&ask.run).await?;
        let conflict = |e: String| Reply::error(409, e);
        if !view::may_resume(&k.status) {
            return Err(conflict(format!(
                "transcode {} is {}: only a stopped run is continued",
                k.run, k.status
            )));
        }
        let summary = self
            .transcode_summary(&k.run)
            .await?
            .ok_or_else(|| conflict(format!("transcode {} has no summary to go on from", k.run)))?;
        let image = wire::image_of(&self.cfg.settings).map_err(conflict)?;
        let job = continuation(&k, &summary, image, ask.max_minutes, env).map_err(conflict)?;
        let subject = wire::start_subject(&job).map_err(|e| Reply::error(422, e))?;
        let reason = match ask.reason.trim() {
            "" => format!("continue transcode {}", k.run),
            r => r.to_owned(),
        };
        let filed = WriteSubmission {
            subject,
            reason,
            also: Vec::new(),
        };
        let r = self.file_write(by, filed, env).await?;
        Ok(with_run(r, &job.run))
    }
}
