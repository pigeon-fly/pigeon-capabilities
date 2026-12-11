//! The space's import runs in the console (plan.md B5; `web.console::host::imports`): listed
//! and shown from what the console keeps ([`RUNS`]) and what each run wrote to the content
//! bucket; stopped and abandoned with the owner's session (they only narrow: design.md, open
//! question 25); restarted and started as `buckets.import.start` proposals, which take the
//! passkey.
//!
//! **What a view reads.** The runs' view lists [`RUNS`] once, reads the most recently kept
//! [`view::RUNS_SHOWN`] runs, and for the page shown ([`view::RUNS_PAGE`]) each run's
//! `status.json` in the content bucket, [`index::PARALLEL`] at a time; never a run's
//! manifest. A run's view reads it, and its `status.json`, `checkpoint.json` and
//! `report.json`.
//!
//! The console only reads a kept run, except to ask a stop (`stopping`, `stop_asked_ms`, and
//! [`Order::Stop`]) or to mark a stopped or idle run `abandoned`: the `Importer` owns the
//! rest ([`super::imports`]).
//!
//! **Across federation** (plan.md F3; `crate::federation`'s `runs`): an approver on another
//! platform reads the latest runs by state and counts alone, and the selection without its
//! keys (plan.md I0), both [`Console::runs_shared`]; and stops, abandons, restarts or proposes
//! them from their console; each of those does here exactly what the owner's does
//! ([`Console::stop_run`], [`Console::abandon_run`], [`Console::restart_run`],
//! [`Console::propose_form`]), for them, audited as them.

use futures_util::stream::{self, StreamExt as _};
use pigeon_approvals::record::Via;
use pigeon_approvals_audit::{Kind, Record};
use pigeon_buckets_import::{JobSpec, SourceSpec};
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::{Env, Pure as _};
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::console::WriteSubmission;
use pigeon_web_console::host::Paged;
use pigeon_web_console::host::imports::manifest::{self, Checkpoint, Report, Resume};
use pigeon_web_console::host::imports::{self as view, RunAsk, RunHead, RunRow, StartForm};
use serde_json::{Value, json};

use super::auth::SessionRecord;
use super::imports::{Order, Status};
use super::index;
use super::writes::import_start::Queued;
use super::writes::{RUNS, run_key};
use super::{Console, OWNER, Reply, Req, internal, parse};
use crate::store::{Store, get_json, update};

pub use view::{RUN_ABANDON, RUN_CHECK, RUN_RESTART, RUN_STOP, RUN_VIEW, RUNS_VIEW};

/// How many runs the status read lists, newest first.
pub const STATUS_RUNS: usize = 10;

/// What a kept run's row borrows of it.
pub fn head(q: &Queued) -> RunHead<'_> {
    let (account, bucket) = q.job.source.account_bucket();
    RunHead {
        run: &q.run,
        status: &q.status,
        account,
        bucket,
        prefix: q.job.source.prefix(),
        dry_run: q.job.dry_run,
        queued_ms: q.queued_ms,
        approved_by: &q.approved_by,
        updated_ms: q.updated_ms,
        stop_asked_ms: q.stop_asked_ms,
        progress: q.progress.as_ref(),
        error: q.error.as_deref(),
        continues: q.job.resume.as_ref().map(|r| r.run.as_str()),
    }
}

/// The audit record of `person` stopping (`Kind::Stopped`) or abandoning (`Kind::Ended`) run
/// `q`, signed in `via` (the owner's session here, or an approver's on their console,
/// `Via::Remote` without a passkey): its approval, digest and key, and the write's address.
pub fn run_record(
    space: &str,
    q: &Queued,
    kind: Kind,
    person: &str,
    via: Via,
    at_ms: i64,
) -> Record {
    let (write, did) = match kind {
        Kind::Stopped => ("stop", "stopped"),
        _ => ("start", "abandoned"),
    };
    let line = format!("run {} {did} by {person}", q.run);
    let mut r = Record::new(kind, at_ms, person, line);
    r.approval = Some(q.approval.clone());
    r.digest = Some(q.subject.clone());
    r.subjects = vec![Address::new(space, pigeon_buckets_import::NAME, write).to_string()];
    r.by = Some(person.to_owned());
    r.via = Some(via);
    r.key = Some(q.key.clone());
    r
}

fn bad_run(run: &str) -> Result<(), Reply> {
    if manifest::valid_run(run) {
        Ok(())
    } else {
        Err(Reply::error(422, "a run id is 1 to 96 of a-z, 0-9 and -"))
    }
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// The runs kept, newest first: the [`view::RUNS_SHOWN`] most recently kept, by when
    /// they were queued. Also every kept run's id, for a continuing run's new one.
    pub async fn runs(&self) -> Result<(Vec<Queued>, Vec<String>), String> {
        let mut listed = self.state.list(RUNS).await?;
        listed.retain(|l| l.key.ends_with(".json"));
        let ids = listed
            .iter()
            .filter_map(|l| l.key.strip_prefix(RUNS)?.strip_suffix(".json"))
            .map(str::to_owned)
            .collect();
        listed.sort_by_key(|l| std::cmp::Reverse(l.uploaded_ms));
        listed.truncate(view::RUNS_SHOWN);
        let keys: Vec<String> = listed.into_iter().map(|l| l.key).collect();
        let mut runs: Vec<Queued> = index::read_many::<S, Queued>(self.state, &keys)
            .await?
            .into_iter()
            .map(|(_, q, _)| q)
            .collect();
        runs.sort_by(|a, b| b.queued_ms.cmp(&a.queued_ms).then(b.run.cmp(&a.run)));
        Ok((runs, ids))
    }

    /// A file of run `run` in the content bucket, when it is bound and the file reads; one
    /// that does not read is logged and shown as none.
    async fn run_file<T: serde::de::DeserializeOwned>(&self, key: String) -> Option<T> {
        let content = self.content?;
        match get_json::<S, T>(content, &key).await {
            Ok(got) => got.map(|(v, _)| v),
            Err(e) => {
                crate::log(&format!("{key} not read: {e}"));
                None
            }
        }
    }

    /// The start form, filled from the space's `buckets.import` selection, when it has one.
    fn start_defaults(&self) -> Option<StartForm> {
        self.cfg
            .record
            .selection(pigeon_spaces_host::IMPORT)
            .map(|s| StartForm::from_options(&s.options))
    }

    /// The runs' view: a page of runs, each with its `status.json`, and the start form.
    pub(super) async fn runs_view(&self, req: &Req<'_>) -> Result<Reply, Reply> {
        let (runs, _) = self.runs().await.map_err(internal)?;
        self.mark("runs");
        let pages = runs.len().div_ceil(view::RUNS_PAGE).max(1);
        let n = pigeon_web_console::host::page_number(req.path).min(pages - 1);
        let shown: Vec<&Queued> = runs
            .iter()
            .skip(n * view::RUNS_PAGE)
            .take(view::RUNS_PAGE)
            .collect();
        let files: Vec<Option<manifest::Status>> = stream::iter(&shown)
            .map(|q| self.run_file::<manifest::Status>(manifest::status_key(&q.run)))
            .buffered(index::PARALLEL)
            .collect()
            .await;
        self.mark("files");
        let rows: Vec<RunRow<'_>> = shown
            .iter()
            .zip(&files)
            .map(|(q, st)| view::row(head(q), st.as_ref(), None))
            .collect();
        let form = self.start_defaults();
        Ok(view::runs_view(
            &Paged {
                items: rows,
                page: n,
                total: runs.len(),
                size: view::RUNS_PAGE,
            },
            form.as_ref(),
            self.content.is_some(),
        ))
    }

    /// One run's view: the run, its status, checkpoint and report.
    pub(super) async fn run_view(&self, req: &Req<'_>) -> Result<Reply, Reply> {
        let run = view::run_query(req.path).ok_or_else(|| Reply::error(404, "no such run"))?;
        let q = self.run(run).await?;
        let (st, cp, rep) = futures_util::future::join3(
            self.run_file::<manifest::Status>(manifest::status_key(run)),
            self.run_file::<Checkpoint>(manifest::checkpoint_key(run)),
            self.run_file::<Report>(manifest::report_key(run)),
        )
        .await;
        self.mark("files");
        let r = view::row(head(&q), st.as_ref(), cp.as_ref());
        Ok(view::run_view(&r, rep.as_ref()))
    }

    async fn run(&self, run: &str) -> Result<Queued, Reply> {
        bad_run(run)?;
        get_json::<S, Queued>(self.state, &run_key(run))
            .await
            .map_err(internal)?
            .map(|(q, _)| q)
            .ok_or_else(|| Reply::error(404, format!("no run {run} is kept here")))
    }

    /// Asks run `{run}` to stop, with the owner's session: only a queued or running one, once.
    /// Asked again while it is stopping, it answers as before and orders nothing.
    pub(super) async fn run_stop(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let ask: RunAsk = parse(req.body)?;
        self.stop_run(&ask, &s.person, Via::Session, env).await
    }

    /// Asks run `ask.run` to stop for `person`, signed in `via` (here, or on an approver's
    /// console: plan.md F3): `stopping`, [`Order::Stop`] to the `Importer`, audited once.
    pub async fn stop_run(
        &self,
        ask: &RunAsk,
        person: &str,
        via: Via,
        env: &Env,
    ) -> Result<Reply, Reply> {
        bad_run(&ask.run)?;
        let stopping = Status::Stopping.word();
        let (mut asked, mut refused) = (false, None);
        let kept = update(self.state, &run_key(&ask.run), |q: &mut Queued| {
            (asked, refused) = (false, None);
            if q.status == stopping {
                return Ok(false);
            }
            if !view::may_stop(&q.status) {
                refused = Some(q.status.clone());
                return Ok(false);
            }
            q.status = stopping.to_owned();
            q.stop_asked_ms = Some(env.now_ms);
            asked = true;
            Ok(true)
        })
        .await
        .map_err(internal)?
        .ok_or_else(|| Reply::error(404, format!("no run {} is kept here", ask.run)))?;
        if let Some(status) = refused {
            return Err(Reply::error(
                409,
                format!(
                    "run {} is {status}: only a queued or running run stops",
                    ask.run
                ),
            ));
        }
        if asked {
            self.order(Order::Stop {
                run: kept.run.clone(),
            });
            self.audit(
                &format!("run-{}-stop", kept.run),
                &run_record(
                    &self.cfg.space,
                    &kept,
                    Kind::Stopped,
                    person,
                    via,
                    env.now_ms,
                ),
            )
            .await;
        }
        Ok(Reply::json(
            200,
            json!({
                "ok": true,
                "run": kept.run,
                "status": kept.status,
                "stop_asked_ms": kept.stop_asked_ms,
            }),
        ))
    }

    /// Gives up run `{run}`, stopped or idle, with the owner's session: `abandoned`, nothing
    /// ordered. Asked again, it answers as before.
    pub(super) async fn run_abandon(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let ask: RunAsk = parse(req.body)?;
        self.abandon_run(&ask, &s.person, Via::Session, env).await
    }

    /// Gives up run `ask.run`, stopped or idle, for `person`, signed in `via`: `abandoned`,
    /// nothing ordered, audited once.
    pub async fn abandon_run(
        &self,
        ask: &RunAsk,
        person: &str,
        via: Via,
        env: &Env,
    ) -> Result<Reply, Reply> {
        bad_run(&ask.run)?;
        let abandoned = Status::Abandoned.word();
        let (mut done, mut refused) = (false, None);
        let kept = update(self.state, &run_key(&ask.run), |q: &mut Queued| {
            (done, refused) = (false, None);
            if q.status == abandoned {
                return Ok(false);
            }
            if !view::may_continue(&q.status) {
                refused = Some(q.status.clone());
                return Ok(false);
            }
            q.status = abandoned.to_owned();
            done = true;
            Ok(true)
        })
        .await
        .map_err(internal)?
        .ok_or_else(|| Reply::error(404, format!("no run {} is kept here", ask.run)))?;
        if let Some(status) = refused {
            return Err(Reply::error(
                409,
                format!(
                    "run {} is {status}: only a stopped or idle run is abandoned",
                    ask.run
                ),
            ));
        }
        if done {
            self.audit(
                &format!("run-{}-abandon", kept.run),
                &run_record(&self.cfg.space, &kept, Kind::Ended, person, via, env.now_ms),
            )
            .await;
        }
        Ok(Reply::json(
            200,
            json!({"ok": true, "run": kept.run, "status": kept.status}),
        ))
    }

    /// Proposes a run continuing run `{run}`, stopped or idle, from its `checkpoint.json`:
    /// its job again under a new run id, resuming it. The proposal takes the passkey.
    pub(super) async fn run_restart(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Reply> {
        let ask: RunAsk = parse(req.body)?;
        self.restart_run(&ask, OWNER, env).await
    }

    /// Proposes, as `by`, a run continuing run `ask.run` from its checkpoint (the owner here;
    /// an approver from their console, plan.md F3): filed as any write is, for the approvers
    /// the settings name. Answers the proposal and the run it would start.
    pub async fn restart_run(&self, ask: &RunAsk, by: &str, env: &Env) -> Result<Reply, Reply> {
        let q = self.run(&ask.run).await?;
        if !view::may_continue(&q.status) {
            return Err(Reply::error(
                409,
                format!(
                    "run {} is {}: only a stopped or idle run is restarted",
                    q.run, q.status
                ),
            ));
        }
        if self.content.is_none() {
            return Err(Reply::error(
                409,
                "the content bucket is not bound to this Worker: the run's checkpoint is not read",
            ));
        }
        let checkpoint = self
            .run_file::<Checkpoint>(manifest::checkpoint_key(&q.run))
            .await
            .ok_or_else(|| {
                Reply::error(
                    409,
                    format!("run {} has no checkpoint to continue from", q.run),
                )
            })?;
        let (_, ids) = self.runs().await.map_err(internal)?;
        let next = view::next_run(&q.run, &|r| ids.iter().any(|i| i == r))
            .ok_or_else(|| Reply::error(409, format!("run {} was continued too often", q.run)))?;
        let mut job = q.job.clone();
        job.run = next.clone();
        job.resume = Some(Resume {
            run: q.run.clone(),
            checkpoint,
        });
        let subject = start_subject(&job).map_err(|e| Reply::error(422, e))?;
        let reason = format!("continue run {} from its checkpoint", q.run);
        let r = self
            .file_write(by, WriteSubmission { subject, reason }, env)
            .await?;
        Ok(with_run(r, &next))
    }

    /// The start form's job, as `buckets.import`'s `check` answers it, and its subject: what
    /// the page proposes ([`super::writes::WRITE_PATH`]) once the owner has read it.
    pub(super) async fn run_check(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Reply> {
        let form: StartForm = parse(req.body)?;
        let (job, answer, subject) = self.check_form(&form, env)?;
        Ok(Reply::json(
            200,
            json!({
                "ok": true,
                "run": job.run,
                "check": answer,
                "html": view::check_section(&job.run, &answer, job.dry_run),
                "subject": subject,
            }),
        ))
    }

    /// The start form's job, what `buckets.import`'s `check` answers for it, and its subject.
    pub fn check_form(
        &self,
        form: &StartForm,
        env: &Env,
    ) -> Result<(JobSpec, Value, Subject), Reply> {
        let job = self.job_of(form, env).map_err(|e| Reply::error(422, e))?;
        let answer = pigeon_buckets_import::Tools::call(env, "check", &json!({"job": job}))
            .map_err(|p| Reply::error(422, p.to_string()))?;
        let subject = start_subject(&job).map_err(|e| Reply::error(422, e))?;
        Ok((job, answer, subject))
    }

    /// Proposes, as `by`, the start form's job (an approver from their console, plan.md F3):
    /// checked, then filed as any write is, for the approvers the settings name. Answers the
    /// proposal and the run it would start.
    pub async fn propose_form(
        &self,
        form: &StartForm,
        by: &str,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let (job, _, subject) = self.check_form(form, env)?;
        let reason = if form.reason.trim().is_empty() {
            "import a bucket".to_owned()
        } else {
            form.reason.clone()
        };
        let r = self
            .file_write(by, WriteSubmission { subject, reason }, env)
            .await?;
        Ok(with_run(r, &job.run))
    }

    /// The `imports` read another platform's console calls (plan.md F3): the
    /// [`view::shared::SHARED_RUNS`] most recently kept runs, each with its `status.json`,
    /// shared by state and counts alone (`view::shared::shared_run`).
    pub async fn runs_shared(&self) -> Result<view::shared::SharedRuns, String> {
        let (runs, _) = self.runs().await?;
        let shown: Vec<&Queued> = runs.iter().take(view::shared::SHARED_RUNS).collect();
        let files: Vec<Option<manifest::Status>> = stream::iter(&shown)
            .map(|q| self.run_file::<manifest::Status>(manifest::status_key(&q.run)))
            .buffered(index::PARALLEL)
            .collect()
            .await;
        let rows: Vec<RunRow<'_>> = shown
            .iter()
            .zip(&files)
            .map(|(q, st)| view::row(head(q), st.as_ref(), None))
            .collect();
        Ok(view::shared::shared_runs(
            &rows,
            runs.len(),
            self.shared_selection(),
        ))
    }

    /// The space's `buckets.import` selection as the `imports` read shares it (plan.md I0):
    /// its pin, source and prefix from the record, and the bucket it imports into from the
    /// settings ([`Self::job_of`]'s); never a key. None when it selects none.
    pub fn shared_selection(&self) -> Option<view::shared::SharedSelection> {
        let s = self.cfg.record.selection(pigeon_spaces_host::IMPORT)?;
        Some(view::shared::shared_selection(
            s,
            self.cfg.settings.content_bucket(),
        ))
    }

    /// The job the start form describes: from its source to this space's content bucket,
    /// under a new run id.
    fn job_of(&self, f: &StartForm, env: &Env) -> Result<JobSpec, String> {
        let bucket = self
            .cfg
            .settings
            .content_bucket()
            .ok_or("the settings name no data bucket ([buckets]) to import into")?;
        let source: SourceSpec = serde_json::from_value(json!({
            "kind": "s3",
            "account": f.account,
            "endpoint": f.endpoint,
            "region": f.region,
            "bucket": f.bucket,
            "prefix": f.prefix,
        }))
        .map_err(|e| format!("the source: {e}"))?;
        let mut job = JobSpec {
            run: manifest::new_run(env, &f.account, &f.bucket),
            space: self.cfg.space.clone(),
            source,
            dest: pigeon_buckets_import::DestSpec {
                endpoint: format!("https://{}.r2.cloudflarestorage.com", self.cfg.account),
                bucket: bucket.to_owned(),
            },
            dry_run: f.dry_run,
            max_minutes: f.max_minutes,
            skip_over: f.skip_over_mib.map(|m| m.saturating_mul(1 << 20)),
            ..JobSpec::default()
        };
        if let Some(d) = f.max_depth {
            job.limits.max_depth = d;
        }
        if let Some(n) = f.max_entries {
            job.limits.max_entries = n;
        }
        Ok(job)
    }

    /// The status's `runs`: the newest [`STATUS_RUNS`], each with its status, progress and
    /// error line.
    pub(super) async fn runs_status(&self) -> Result<Value, String> {
        let (runs, _) = self.runs().await?;
        Ok(Value::Array(
            runs.iter()
                .take(STATUS_RUNS)
                .map(|q| {
                    json!({
                        "run": q.run,
                        "status": q.status,
                        "progress": q.progress,
                        "queued_ms": q.queued_ms,
                        "updated_ms": q.updated_ms,
                        "error": q.error,
                    })
                })
                .collect(),
        ))
    }
}

/// `buckets.import.start`'s subject for `job`, as its `start` tool makes it: the job checked.
fn start_subject(job: &JobSpec) -> Result<Subject, String> {
    job.check()
        .into_result(())
        .map_err(|p| format!("the job: {p}"))?;
    Subject::typed(
        Address::new(&job.space, pigeon_buckets_import::NAME, "start"),
        job,
    )
    .map_err(|p| p.to_string())
}

/// A proposal's answer, with the run it would start.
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
