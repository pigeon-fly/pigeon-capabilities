//! Bucket imports (plan.md S4): `buckets.import` runs, each a Cloudflare Super Slurper job that
//! copies a source bucket 1-to-1 into a new temporary R2 bucket of the space, driven by the
//! executor's alarm ([`driver`]).
//!
//! - **Started** by the write `buckets.import.start`, proposed and approved with the passkey as
//!   any capability write is (`console::writes`): once claimed, [`dispatch`] keeps the run at
//!   [`copy_key`], `queued`, and the executor's alarm steps it at once.
//! - **Kept** in the console's state bucket, as the hydrations are: the run's record ([`Kept`],
//!   small: what the views read), the machine's snapshot apart ([`state_key`], with the ask
//!   under way), and the report once it ends ([`report_key`]). Saved after each effect, so a run
//!   whose isolate is lost goes on from its last effect on the next alarm.
//! - **Asked** from the console's timeline or `pigeon import` (a proposer key): stop
//!   (pause the job), resume (within the approved time), abandon (abort it, revoke its
//!   tokens) and, once ended after its job completed, compare (list and compare the two
//!   buckets again, copying nothing). Kept on the record ([`Asked`]) and done by the next alarm, which the request wakes.
//! - **Retried** into the same bucket: an ended run's job again under a new run id with
//!   `retry_of` (`buckets.import` 0.1.8), proposed by the console's Retry into this bucket
//!   ([`Console::copy_retry`], `COPY_RETRY`) or `pigeon import retry`. Its executor checks the
//!   bucket instead of creating it, and answers `refused` unless an ended run `retry_of` of this
//!   space is kept here with that same bucket ([`driver`]): a retry only ever fills a bucket an
//!   earlier import of this space created.
//! - **Shown** on the console's timeline (`web.console::host::timeline`, its start card under New
//!   run; one run's view at `web.console::host::copies::COPY_VIEW`) and read as data at
//!   `COPY_STATUS`. This space's alone: not shared across federation.

pub mod driver;

#[cfg(test)]
mod tests;

use pigeon_approvals::executor::Order;
use pigeon_approvals::record::Via;
use pigeon_approvals_audit::{Kind, Record};
use pigeon_buckets_import::{Ending, Import, JobSpec, NAME, Phase, Report};
use pigeon_kit::Env;
use pigeon_kit::address::{Address, SpaceRef};
use pigeon_kit::change::Subject;
use pigeon_kit::machine::Machine;
use pigeon_kit::problem::{Problem, Problems};
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::console::WriteSubmission;
use pigeon_web_console::host::copies::{
    self as view, Compared, CopyAsk, CopyDetail, CopyForm, CopyRetry, CopyRow, CopyStatusAsk,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::console::writes::{DISPATCH, Dispatch};
use crate::console::{Console, Reply, Req};
use crate::store::{Store, get_json, put_json, update};

pub use driver::{Fetch, Tick};

/// `buckets.import`'s `start`.
pub const BUCKETS_IMPORT_START: &str = "buckets.import.start";

/// Where the runs are kept, by run id: `<run>.json`.
pub const COPIES: &str = "_pigeon/console/copies/";
/// Where each run's machine is kept while it runs.
pub const STATES: &str = "_pigeon/console/copy-states/";
/// Where each run's report is kept once it ends.
pub const REPORTS: &str = "_pigeon/console/copy-reports/";

pub fn copy_key(run: &str) -> String {
    format!("{COPIES}{run}.json")
}

pub fn state_key(run: &str) -> String {
    format!("{STATES}{run}.json")
}

pub fn report_key(run: &str) -> String {
    format!("{REPORTS}{run}.json")
}

/// What the owner asked of a run that its executor has not done yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Want {
    Stop,
    Resume,
    Abandon,
    /// List and compare an ended run's two buckets again.
    Compare,
}

impl Want {
    pub fn word(self) -> &'static str {
        match self {
            Want::Stop => "stop",
            Want::Resume => "resume",
            Want::Abandon => "abandon",
            Want::Compare => "compare",
        }
    }
}

/// An ask, kept until the executor does it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    pub want: Want,
    pub by: String,
    pub at_ms: i64,
}

/// The job's counts as last read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Figures {
    pub objects: u64,
    pub transferred: u64,
    pub skipped: u64,
    pub failed: u64,
}

/// A run as kept at [`copy_key`]: never a secret, never a token's value.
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
    /// `queued` until its first step; then its machine's phase ([`word`]).
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<Asked>,
    /// When the executor steps it next; none while it waits for the owner (paused) or ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_ms: Option<i64>,
    #[serde(default)]
    pub figures: Figures,
    /// The Super Slurper job, once started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    /// When its approved time ends, once started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_ms: Option<i64>,
    /// Why it failed, in a line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Once ended: whether the source is in the temporary bucket whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complete: Option<bool>,
}

impl Kept {
    pub fn ended(&self) -> bool {
        matches!(self.status.as_str(), "done" | "failed" | "aborted")
    }

    /// Whether the executor steps it: not ended, and not paused with nothing asked; or ended
    /// and asked to compare again.
    pub fn under_way(&self) -> bool {
        if self.ended() {
            return self.asked.as_ref().is_some_and(|a| a.want == Want::Compare);
        }
        self.status != "paused" || self.asked.is_some()
    }

    /// Its row in the console's views.
    pub fn row(&self) -> CopyRow<'_> {
        let s = &self.job.source;
        CopyRow {
            run: &self.run,
            status: &self.status,
            retry_of: self.job.retry_of.as_deref(),
            asked: self.asked.as_ref().map(|a| a.want.word()),
            bucket: &self.job.bucket,
            source: format!(
                "{} {}/{}",
                s.account,
                s.bucket,
                s.prefix.as_deref().unwrap_or("")
            ),
            objects: self.figures.objects,
            transferred: self.figures.transferred,
            skipped: self.figures.skipped,
            failed: self.figures.failed,
            approved_by: &self.approved_by,
            queued_ms: self.queued_ms,
            updated_ms: self.updated_ms,
            ends_ms: self.ends_ms,
            error: self.error.as_deref(),
        }
    }
}

/// A phase as a run's status says it.
pub fn word(phase: Phase) -> &'static str {
    match phase {
        Phase::CreatingBucket => "creating",
        Phase::CheckingBucket => "checking",
        Phase::MintingCredentials => "minting",
        Phase::StartingJob => "starting",
        Phase::Copying => "copying",
        Phase::Pausing => "pausing",
        Phase::Paused => "paused",
        Phase::Resuming => "resuming",
        Phase::Closing => "closing",
        Phase::Comparing => "comparing",
        Phase::Done => "done",
        Phase::Failed => "failed",
        Phase::Aborted => "aborted",
    }
}

/// An ending as a run's status says it.
pub fn ending_word(e: Ending) -> &'static str {
    match e {
        Ending::Done => "done",
        Ending::Failed => "failed",
        Ending::Aborted => "aborted",
    }
}

/// What a run's view shows of its report.
pub fn detail(r: &Report) -> CopyDetail {
    let keys = |l: &[pigeon_buckets_import::Noted]| {
        l.iter()
            .take(view::KEYS_LISTED)
            .map(|n| {
                let why = n
                    .message
                    .clone()
                    .unwrap_or_else(|| format!("{:?}", n.log_type));
                (n.key.clone(), why)
            })
            .collect()
    };
    CopyDetail {
        job: r.job.clone(),
        failed_keys: keys(&r.failed_keys),
        skipped_keys: keys(&r.skipped_keys),
        compared: r.comparison.as_ref().map(|c| Compared {
            source: c.source_objects,
            target: c.target_objects,
            missing: c.missing,
            extra: c.extra,
            size_differs: c.size_differs,
            keys: c
                .missing_keys
                .iter()
                .map(|l| &l.key)
                .chain(c.extra_keys.iter().map(|l| &l.key))
                .chain(c.size_keys.iter().map(|s| &s.key))
                .take(view::KEYS_LISTED)
                .cloned()
                .collect(),
        }),
        complete: Some(r.complete()),
        notes: r.notes.clone(),
        problems: r.problems.iter().map(|p| p.to_string()).collect(),
        tokens: r.tokens.iter().map(|t| (t.id.clone(), t.revoked)).collect(),
    }
}

/// The job, refused unless it checks and writes to `space`.
pub fn check(space: &str, subject: &Subject) -> Result<JobSpec, String> {
    let job: JobSpec = subject.change_as().map_err(|p| p.to_string())?;
    job.check()
        .into_result(())
        .map_err(|p| format!("the job: {p}"))?;
    if job.space != space || !subject.to.is_in(&SpaceRef::local(space)) {
        return Err(format!(
            "the job copies for space {}, not for {space}",
            job.space
        ));
    }
    if !job
        .bucket
        .starts_with(&pigeon_buckets_import::temp_prefix(space))
    {
        return Err(format!(
            "the temporary bucket {} is not one of {space}'s ({}…)",
            job.bucket,
            pigeon_buckets_import::temp_prefix(space)
        ));
    }
    Ok(job)
}

fn answer(k: &Kept) -> Value {
    json!({
        "run": k.run,
        "status": k.status,
        "queued_for": "Executor",
        "kept": copy_key(&k.run),
    })
}

/// Keeps an approved start for the executor, once: handed on again, it answers as before.
pub async fn dispatch<S: Store>(state: &S, d: &Dispatch<'_>) -> Result<Value, Problems> {
    let refuse = |m: String| Problems::one(Problem::error(DISPATCH, m));
    let space = d.order.subject.to.space.id.clone();
    let job = check(&space, &d.order.subject).map_err(refuse)?;
    let key = copy_key(&job.run);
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
        wake_ms: Some(d.now_ms),
        figures: Figures::default(),
        job_id: None,
        ends_ms: None,
        updated_ms: None,
        error: None,
        complete: None,
    };
    put_json(state, &key, &k).await.map_err(refuse)?;
    Ok(answer(&k))
}

/// What was kept for `order` when it was handed on; none when it never was.
pub async fn kept<S: Store>(state: &S, order: &Order) -> Result<Option<Value>, String> {
    let Ok(job) = order.subject.change_as::<JobSpec>() else {
        return Ok(None);
    };
    if job.check().into_result(()).is_err() {
        return Ok(None);
    }
    let got = get_json::<S, Kept>(state, &copy_key(&job.run)).await?;
    Ok(got
        .filter(|(k, _)| k.key == order.key)
        .map(|(k, _)| answer(&k)))
}

fn bad_run(run: &str) -> Result<(), Reply> {
    if pigeon_buckets_import::valid_run(run) {
        Ok(())
    } else {
        Err(Reply::error(422, "a run id is 1 to 96 of a-z, 0-9 and -"))
    }
}

fn internal(e: impl std::fmt::Display) -> Reply {
    Reply::internal(e)
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// Every run kept, newest first.
    pub async fn copies_kept(&self) -> Result<Vec<Kept>, String> {
        let mut out = Vec::new();
        for l in self.state.list(COPIES).await? {
            if !l.key.ends_with(".json") {
                continue;
            }
            match get_json::<S, Kept>(self.state, &l.key).await {
                Ok(Some((k, _))) => out.push(k),
                Ok(None) => {}
                Err(e) => crate::log(&format!("{} not read: {e}", l.key)),
            }
        }
        out.sort_by(|a, b| b.queued_ms.cmp(&a.queued_ms).then(b.run.cmp(&a.run)));
        Ok(out)
    }

    pub(crate) async fn copy(&self, run: &str) -> Result<Kept, Reply> {
        bad_run(run)?;
        get_json::<S, Kept>(self.state, &copy_key(run))
            .await
            .map_err(internal)?
            .map(|(k, _)| k)
            .ok_or_else(|| Reply::error(404, format!("no import {run} is kept here")))
    }

    /// Whether this space selects `buckets.import`: its imports are then on the timeline, and
    /// New run offers one.
    pub fn selects_copies(&self) -> bool {
        self.cfg.record.selection(NAME).is_some()
    }

    /// The Imports view (`COPIES_VIEW`): the newest runs and the start card, as data; the page
    /// shows them on its timeline instead.
    pub async fn copies_view(&self) -> Result<Reply, Reply> {
        let kept = self.copies_kept().await.map_err(internal)?;
        let rows: Vec<CopyRow<'_>> = kept
            .iter()
            .take(view::COPIES_SHOWN)
            .map(Kept::row)
            .collect();
        let source = pigeon_runtime_transport::copies::source_view(&self.cfg.record);
        let start = match &source {
            Ok(s) => Ok(s),
            Err(e) => Err(e.as_str()),
        };
        Ok(view::copies_view(&rows, start))
    }

    /// One run's view: its record, and its report once it ended.
    pub async fn copy_view(&self, req: &Req<'_>, now_ms: i64) -> Result<Reply, Reply> {
        let run = view::run_query(req.path).ok_or_else(|| Reply::error(404, "no such run"))?;
        let k = self.copy(run).await?;
        let report = get_json::<S, Report>(self.state, &report_key(run))
            .await
            .map_err(internal)?
            .map(|(r, _)| r);
        let d = report.as_ref().map(detail).unwrap_or_else(|| CopyDetail {
            job: k.job_id.clone(),
            ..CopyDetail::default()
        });
        Ok(view::copy_view(&k.row(), &d, now_ms))
    }

    /// The runs as data, or one with its report (`pigeon import status`).
    pub async fn copy_status(&self, req: &Req<'_>) -> Result<Reply, Reply> {
        let ask: CopyStatusAsk = if req.body.is_empty() {
            CopyStatusAsk::default()
        } else {
            Reply::parse(req.body)?
        };
        match ask.run {
            Some(run) => {
                let k = self.copy(&run).await?;
                let report = get_json::<S, Report>(self.state, &report_key(&run))
                    .await
                    .map_err(internal)?
                    .map(|(r, _)| r);
                Ok(Reply::json(
                    200,
                    json!({"ok": true, "run": k, "report": report}),
                ))
            }
            None => {
                let kept = self.copies_kept().await.map_err(internal)?;
                let runs: Vec<&Kept> = kept.iter().take(view::COPIES_SHOWN).collect();
                Ok(Reply::json(200, json!({"ok": true, "runs": runs})))
            }
        }
    }

    /// The start card's job and subject, for the page to propose.
    pub async fn copy_check(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Reply> {
        let form: CopyForm = Reply::parse(req.body)?;
        let existing: Vec<String> = self
            .copies_kept()
            .await
            .map_err(internal)?
            .into_iter()
            .map(|k| k.job.bucket)
            .collect();
        let (job, subject) =
            pigeon_runtime_transport::copies::check_start(&self.cfg.record, &form, &existing, env)
                .map_err(|e| Reply::error(422, e))?;
        let source = format!(
            "{}/{}",
            job.source.bucket,
            job.source.prefix.as_deref().unwrap_or("")
        );
        Ok(Reply::json(
            200,
            json!({
                "ok": true,
                "run": job.run,
                "bucket": job.bucket,
                "html": view::check_section(&job.run, &job.bucket, &source, job.max_minutes),
                "subject": subject,
            }),
        ))
    }

    /// Proposes, as `by`, a retry of ended run `{run}` into its temporary bucket
    /// ([`CopyRetry`]): its job again under a new run id, `retry_of` naming it
    /// (`runtime.transport::copies::check_retry`), filed as any write is, for the passkey of
    /// whoever approves this space's writes. Answers the proposal and the run it would start.
    pub async fn copy_retry(&self, by: &str, req: &Req<'_>, env: &Env) -> Result<Reply, Reply> {
        let ask: CopyRetry = Reply::parse(req.body)?;
        let k = self.copy(&ask.run).await?;
        let (job, subject) =
            pigeon_runtime_transport::copies::check_retry(&k.job, &k.status, ask.max_minutes, env)
                .map_err(|e| Reply::error(409, e))?;
        let reason = match ask.reason.trim() {
            "" => format!("retry import {} into {}", k.run, k.job.bucket),
            r => r.to_owned(),
        };
        match self
            .file_write(
                by,
                WriteSubmission {
                    subject,
                    reason,
                    also: Vec::new(),
                },
                env,
            )
            .await?
        {
            Reply::Json {
                status,
                mut body,
                set_cookie,
            } => {
                body["run"] = json!(job.run);
                body["retry_of"] = json!(k.run);
                Ok(Reply::Json {
                    status,
                    body,
                    set_cookie,
                })
            }
            other => Ok(other),
        }
    }

    /// Asks run `{run}` to stop, resume, be abandoned or compare again, for `person` signed in
    /// `via`: kept on the run for the executor, which this request wakes; audited once. Asked
    /// again before the executor has done it, it answers as before. Compare only for a run
    /// whose machine says it may ([`Import::may_compare_again`]): ended after its job
    /// completed.
    pub async fn copy_ask(
        &self,
        want: Want,
        req: &Req<'_>,
        person: &str,
        via: Via,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let ask: CopyAsk = Reply::parse(req.body)?;
        bad_run(&ask.run)?;
        // Whether its job completed is the machine's to say.
        let comparable = want == Want::Compare
            && get_json::<S, driver::Held>(self.state, &state_key(&ask.run))
                .await
                .map_err(internal)?
                .and_then(|(h, _)| Import::load(h.machine).ok())
                .is_some_and(|m| m.may_compare_again());
        let (mut asked, mut refused) = (false, None);
        let kept = update(self.state, &copy_key(&ask.run), |k: &mut Kept| {
            (asked, refused) = (false, None);
            if k.asked.as_ref().is_some_and(|a| a.want == want) {
                return Ok(false);
            }
            let may = match want {
                Want::Stop => view::may_stop(&k.status),
                Want::Resume => view::may_resume(&k.status),
                Want::Abandon => view::may_abandon(&k.status),
                Want::Compare => view::may_compare(&k.status) && comparable,
            };
            if !may || k.asked.is_some() {
                refused = Some(match &k.asked {
                    Some(a) => format!("{} ({} asked)", k.status, a.want.word()),
                    None if want == Want::Compare && view::may_compare(&k.status) => {
                        format!("{}, its job not completed", k.status)
                    }
                    None => k.status.clone(),
                });
                return Ok(false);
            }
            k.asked = Some(Asked {
                want,
                by: person.to_owned(),
                at_ms: env.now_ms,
            });
            asked = true;
            Ok(true)
        })
        .await
        .map_err(internal)?
        .ok_or_else(|| Reply::error(404, format!("no import {} is kept here", ask.run)))?;
        if let Some(status) = refused {
            return Err(Reply::error(
                409,
                format!("import {} is {status}: it cannot {}", ask.run, want.word()),
            ));
        }
        // Asked again, the executor is woken again: the first wake may have been lost.
        self.wake_copies.set(true);
        if asked {
            self.audit(
                &format!("import-{}-{}-{}", kept.run, want.word(), env.now_ms),
                &ask_record(&self.cfg.space, &kept, want, person, via, env.now_ms),
            )
            .await;
        }
        Ok(Reply::json(
            200,
            json!({"ok": true, "run": kept.run, "status": kept.status, "asked": want.word()}),
        ))
    }

    /// Whether a request asked the executor to step the imports now, taken.
    pub fn take_wake_copies(&self) -> bool {
        self.wake_copies.replace(false)
    }
}

/// The audit record of `person` asking `want` of run `k`.
pub fn ask_record(space: &str, k: &Kept, want: Want, person: &str, via: Via, at_ms: i64) -> Record {
    let (kind, write, did) = match want {
        Want::Stop => (Kind::Stopped, "stop", "stopped"),
        Want::Resume => (Kind::Run, "start", "resumed"),
        Want::Abandon => (Kind::Ended, "start", "abandoned"),
        Want::Compare => (Kind::Run, "start", "asked to compare again"),
    };
    let mut r = Record::new(
        kind,
        at_ms,
        person,
        format!("import {} {did} by {person}", k.run),
    );
    r.approval = Some(k.approval.clone());
    r.digest = Some(k.subject.clone());
    r.subjects = vec![Address::new(space, NAME, write).to_string()];
    r.by = Some(person.to_owned());
    r.via = Some(via);
    r.key = Some(k.key.clone());
    r
}
