//! The space's import runs in the console (plan.md B5; `web.console::host::imports`): listed
//! and shown from what the console keeps ([`RUNS`]) and what each run wrote to the content
//! bucket; stopped and abandoned with the owner's session (they only narrow: design.md, open
//! question 25); restarted and started as `buckets.hydrate.start` proposals, which take the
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
//! **Shards** (plan.md T4): a sharded run's record is at [`RUNS`] and its shards' at
//! `writes::SHARDS`, kept by the `Importer`; the lists show the run once, its counters its
//! shards' `status.json` summed, and its view and the shared read its shards beneath. Stop asks
//! the run to stop and the `Importer` stops every shard; Abandon gives up its shards with it;
//! Restart proposes the job again with each shard's checkpoint (`JobSpec::resumes`).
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
use pigeon_buckets_hydrate::JobSpec;
use pigeon_kit::Env;
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::console::WriteSubmission;
use pigeon_runtime_transport::imports;
use pigeon_web_console::host::Paged;
use pigeon_web_console::host::imports::manifest::{self, Checkpoint, Report, Resume};
use pigeon_web_console::host::imports::{self as view, RunAsk, RunHead, RunRow, StartForm};
use serde_json::{Value, json};

use super::auth::SessionRecord;
use super::imports::{Order, Status};
use super::index;
use super::writes::import_start::Queued;
use super::writes::{RUNS, run_key, shard_key};
use super::{Console, Reply, Req, internal, parse};
use crate::store::{Store, get_json, update};

pub use view::{RUN_ABANDON, RUN_CHECK, RUN_HALT, RUN_RESTART, RUN_STOP, RUN_VIEW, RUNS_VIEW};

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
        timings: q.timings.as_ref(),
        error: q.error.as_deref(),
        continues: continues(&q.job),
        shards: if q.parent.is_some() {
            1
        } else {
            q.job.shard_count()
        },
        parent: q.parent.as_deref(),
        scanning: q.job.scan,
        scan: q.scan.as_ref(),
        missing: q.job.missing,
    }
}

/// The run `job` continues: its `resume`'s, or for a sharded run continuing another, the
/// parent of its first shard's (`JobSpec::continues`).
fn continues(job: &JobSpec) -> Option<&str> {
    if let Some(r) = &job.resume {
        return Some(&r.run);
    }
    let first = &job.resumes.as_ref()?.first()?.run;
    Some(first.strip_suffix("-s0").unwrap_or(first))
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
    r.subjects = vec![Address::new(space, pigeon_buckets_hydrate::NAME, write).to_string()];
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

    /// The start form, filled from the space's `buckets.hydrate` selection, when it has one,
    /// offering the space's imported buckets as its source.
    pub(super) fn start_defaults(&self) -> Option<StartForm> {
        self.cfg
            .record
            .selection(pigeon_spaces_host::HYDRATE)
            .map(|s| StartForm {
                // The space's imported buckets are offered as its source (plan.md S5).
                imported_choices: self
                    .cfg
                    .settings
                    .buckets
                    .as_ref()
                    .map(|b| b.imported.clone())
                    .unwrap_or_default(),
                ..StartForm::from_options(&s.options)
            })
    }

    /// The runs' view: a page of runs, each with its `status.json`, and the start form.
    pub(super) async fn runs_view(&self, req: &Req<'_>, now_ms: i64) -> Result<Reply, Reply> {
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
            .map(|q| self.status_of(q))
            .buffered(index::PARALLEL)
            .collect()
            .await;
        self.mark("files");
        let kept: Vec<RunHead<'_>> = runs.iter().map(head).collect();
        let rows: Vec<RunRow<'_>> = shown
            .iter()
            .zip(&files)
            .map(|(q, st)| {
                let mut r = view::row(head(q), st.as_ref(), None);
                view::with_eta(&mut r, &kept);
                r
            })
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
            now_ms,
        ))
    }

    /// One run's view: the run, its status, checkpoint and report.
    pub(super) async fn run_view(&self, req: &Req<'_>, now_ms: i64) -> Result<Reply, Reply> {
        let run = view::run_query(req.path).ok_or_else(|| Reply::error(404, "no such run"))?;
        let q = match self.run(run).await {
            Ok(q) => q,
            // A shard of a sharded run (plan.md T4): its own view, with no actions.
            Err(e) => get_json::<S, Queued>(self.state, &shard_key(run))
                .await
                .map_err(internal)?
                .map(|(q, _)| q)
                .ok_or(e)?,
        };
        let (st, cp, rep) = futures_util::future::join3(
            self.status_of(&q),
            self.run_file::<Checkpoint>(manifest::checkpoint_key(run)),
            self.run_file::<Report>(manifest::report_key(run)),
        )
        .await;
        let shards = self.shards_of(&q).await;
        self.mark("files");
        let mut r = view::row(head(&q), st.as_ref(), cp.as_ref());
        r.shards = shards
            .iter()
            .map(|(s, st)| view::row(head(s), st.as_ref(), None))
            .collect();
        // Its time left, from the latest scan of its source (plan.md V0): the kept runs are
        // read only for a run that moves.
        if view::moving(&q.status) && !q.job.scan {
            let (runs, _) = self.runs().await.map_err(internal)?;
            let kept: Vec<RunHead<'_>> = runs.iter().map(head).collect();
            view::with_eta(&mut r, &kept);
        }
        Ok(view::run_view(&r, rep.as_ref(), now_ms))
    }

    /// Run `q`'s `status.json`; for a sharded run (plan.md T4) its shards' summed
    /// (`view::sum_status`).
    pub(super) async fn status_of(&self, q: &Queued) -> Option<manifest::Status> {
        let shards = q.shard_runs();
        if shards.is_empty() {
            return self
                .run_file::<manifest::Status>(manifest::status_key(&q.run))
                .await;
        }
        let files: Vec<Option<manifest::Status>> = stream::iter(&shards)
            .map(|s| self.run_file::<manifest::Status>(manifest::status_key(s)))
            .buffered(index::PARALLEL)
            .collect()
            .await;
        view::sum_status(&q.run, &files)
    }

    /// A sharded run's shards as kept (plan.md T4), each with its `status.json`; none for a
    /// run of one shard, or a shard not kept yet.
    pub(super) async fn shards_of(&self, q: &Queued) -> Vec<(Queued, Option<manifest::Status>)> {
        let shards = q.shard_runs();
        let read: Vec<Option<(Queued, Option<manifest::Status>)>> = stream::iter(&shards)
            .map(|s| async move {
                let kept = match get_json::<S, Queued>(self.state, &shard_key(s)).await {
                    Ok(got) => got.map(|(k, _)| k),
                    Err(e) => {
                        crate::log(&format!("{s} not read: {e}"));
                        None
                    }
                };
                let k = kept?;
                let st = self
                    .run_file::<manifest::Status>(manifest::status_key(s))
                    .await;
                Some((k, st))
            })
            .buffered(index::PARALLEL)
            .collect()
            .await;
        read.into_iter().flatten().collect()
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

    /// Stops run `{run}` now, with the owner's session (the console's Stop now, 0.13.2): only
    /// a stopping one, whose objects in hand have not ended. [`Order::Halt`] to the
    /// `Importer`, which keeps it `stopped` without them; audited each time it is asked.
    pub(super) async fn run_halt(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let ask: RunAsk = parse(req.body)?;
        self.halt_run(&ask, &s.person, Via::Session, env).await
    }

    /// Asks run `ask.run`, stopping, to stop now for `person`, signed in `via` (here, or on an
    /// approver's console: plan.md F3). Only narrows: a stop already asked is made to end now.
    pub async fn halt_run(
        &self,
        ask: &RunAsk,
        person: &str,
        via: Via,
        env: &Env,
    ) -> Result<Reply, Reply> {
        bad_run(&ask.run)?;
        let q = self.run(&ask.run).await?;
        if !view::may_halt(&q.status) {
            return Err(Reply::error(
                409,
                format!(
                    "run {} is {}: only a stopping run is stopped now",
                    q.run, q.status
                ),
            ));
        }
        self.order(Order::Halt { run: q.run.clone() });
        self.audit(
            &format!("run-{}-halt-{}", q.run, env.now_ms),
            &run_record(&self.cfg.space, &q, Kind::Stopped, person, via, env.now_ms),
        )
        .await;
        Ok(Reply::json(
            200,
            json!({"ok": true, "run": q.run, "status": q.status, "halted": true}),
        ))
    }

    /// The runs kept here that the `Importer` may have in hand (queued, running or stopping),
    /// of the most recently kept: the executor watches the `Importer` while there are any
    /// (0.13.2).
    /// The trees under way: their runs (0.21.2: the executor's watch orders `/tree` while
    /// any is, and the `Importer` steps every tree under way on it), and those unmoved for
    /// `tree_write::STALE_MS` (0.21.1).
    pub async fn trees_due(&self, now_ms: i64) -> Result<(Vec<String>, Vec<String>), String> {
        let tasks = super::writes::tree_write::all(self.state).await?;
        Ok((
            tasks
                .iter()
                .filter(|t| t.under_way())
                .map(|t| t.run.clone())
                .collect(),
            super::writes::tree_write::stale(&tasks, now_ms),
        ))
    }

    pub async fn runs_under_way(&self) -> Result<Vec<String>, String> {
        let (runs, _) = self.runs().await?;
        Ok(runs
            .into_iter()
            .filter(|q| Status::from_word(&q.status).is_some_and(Status::under_way))
            .map(|q| q.run)
            .collect())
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
        for shard in kept.shard_runs() {
            // Its shards are given up with it (plan.md T4); one done stays done.
            let r = update(self.state, &shard_key(&shard), |q: &mut Queued| {
                if !view::may_continue(&q.status) {
                    return Ok(false);
                }
                q.status = abandoned.to_owned();
                Ok(true)
            })
            .await;
            if let Err(e) = r {
                crate::log(&format!("{shard} not abandoned: {e}"));
            }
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

    /// Proposes, as `by` (the owner's session, or a proposer key: `pigeon hydrate restart`,
    /// plan.md I2), a run continuing run `{run}`, stopped or idle, from its `checkpoint.json`:
    /// its job again under a new run id, resuming it. Only a proposal: it takes the passkey of
    /// whoever approves this space's writes, as any proposer's write does.
    pub(super) async fn run_restart(
        &self,
        by: &str,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let ask: RunAsk = parse(req.body)?;
        self.restart_run(&ask, by, env).await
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
        let shards = q.shard_runs();
        if !shards.is_empty() {
            return self.restart_sharded(&q, &shards, by, env).await;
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
        let subject = imports::start_subject(&job).map_err(|e| Reply::error(422, e))?;
        let reason = format!("continue run {} from its checkpoint", q.run);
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
        Ok(with_run(r, &next))
    }

    /// Proposes a sharded run continuing `q` (plan.md T4): its job again, under the next run
    /// id, each shard from its own `checkpoint.json` (`JobSpec::resumes`); a shard that ended
    /// done is fenced (it lists nothing again), one that wrote no checkpoint starts again
    /// from the beginning.
    async fn restart_sharded(
        &self,
        q: &Queued,
        shards: &[String],
        by: &str,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let kept = self.shards_of(q).await;
        let mut resumes = Vec::new();
        for s in shards {
            let done = kept
                .iter()
                .any(|(k, _)| &k.run == s && k.status == Status::Done.word());
            let resume = if done {
                manifest::fenced(s)
            } else {
                let checkpoint = self
                    .run_file::<Checkpoint>(manifest::checkpoint_key(s))
                    .await
                    .unwrap_or_default();
                Resume {
                    run: s.clone(),
                    checkpoint,
                }
            };
            resumes.push(resume);
        }
        let (_, ids) = self.runs().await.map_err(internal)?;
        // Within a sharded run's id (0.21.11: a longer id's middle is cut, so a run of an
        // 87-character id is continued too).
        let most = pigeon_buckets_hydrate::MAX_PARENT_RUN;
        let next = view::next_run_within(&q.run, most, &|r| ids.iter().any(|i| i == r))
            .filter(|n| n.len() <= most)
            .ok_or_else(|| Reply::error(409, format!("run {} cannot be continued again", q.run)))?;
        let mut job = q.job.clone();
        job.run = next.clone();
        job.resume = None;
        job.resumes = Some(resumes);
        let subject = imports::start_subject(&job).map_err(|e| Reply::error(422, e))?;
        let reason = format!(
            "continue run {} from its {} shards' checkpoints",
            q.run,
            shards.len()
        );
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
        Ok(with_run(r, &next))
    }

    /// The start form's job, as `buckets.hydrate`'s `check` answers it, and its subject: what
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
                "html": view::check_section(&job.run, &answer, job.dry_run, env.now_ms),
                "subject": subject,
            }),
        ))
    }

    /// The start form's job, what `buckets.hydrate`'s `check` answers for it, and its subject.
    pub fn check_form(
        &self,
        form: &StartForm,
        env: &Env,
    ) -> Result<(JobSpec, Value, Subject), Reply> {
        imports::check_start(
            form,
            &self.cfg.space,
            &self.cfg.account,
            &self.cfg.settings,
            env,
        )
        .map_err(|e| Reply::error(422, e))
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

    /// The `imports` read another platform's console calls (plan.md F3): the
    /// [`view::shared::SHARED_RUNS`] most recently kept runs, each with its `status.json`,
    /// shared by state and counts alone (`view::shared::shared_run`).
    pub async fn runs_shared(&self) -> Result<view::shared::SharedRuns, String> {
        let (runs, _) = self.runs().await?;
        let shown: Vec<&Queued> = runs.iter().take(view::shared::SHARED_RUNS).collect();
        let files: Vec<Option<manifest::Status>> = stream::iter(&shown)
            .map(|q| self.status_of(q))
            .buffered(index::PARALLEL)
            .collect()
            .await;
        let mut shards = Vec::new();
        for q in &shown {
            shards.push(self.shards_of(q).await);
        }
        let kept: Vec<RunHead<'_>> = runs.iter().map(head).collect();
        let rows: Vec<RunRow<'_>> = shown
            .iter()
            .zip(&files)
            .zip(&shards)
            .map(|((q, st), sh)| {
                let mut r = view::row(head(q), st.as_ref(), None);
                view::with_eta(&mut r, &kept);
                r.shards = sh
                    .iter()
                    .map(|(s, st)| view::row(head(s), st.as_ref(), None))
                    .collect();
                r
            })
            .collect();
        Ok(view::shared::shared_runs(
            &rows,
            runs.len(),
            self.shared_selection(),
        ))
    }

    /// The space's `buckets.hydrate` selection as the `imports` read shares it (plan.md I0):
    /// its pin, source and prefix from the record, and the bucket it imports into from the
    /// settings ([`Self::job_of`]'s); never a key. None when it selects none.
    pub fn shared_selection(&self) -> Option<view::shared::SharedSelection> {
        let s = self.cfg.record.selection(pigeon_spaces_host::HYDRATE)?;
        Some(view::shared::shared_selection(
            s,
            self.cfg.settings.content_bucket(),
        ))
    }

    /// The status's `runs`: the newest [`STATUS_RUNS`], each with its status, progress,
    /// timings (plan.md T0) and error line; a scan's figures, and a moving run's time left
    /// from the latest scan of its source (plan.md V0).
    pub(super) async fn runs_status(&self) -> Result<Value, String> {
        let (runs, _) = self.runs().await?;
        let kept: Vec<RunHead<'_>> = runs.iter().map(head).collect();
        let mut out = Vec::new();
        for q in runs.iter().take(STATUS_RUNS) {
            let mut v = json!({
                "run": q.run,
                "status": q.status,
                "progress": q.progress,
                "timings": q.timings,
                "queued_ms": q.queued_ms,
                "updated_ms": q.updated_ms,
                "error": q.error,
            });
            if let Some(scan) = &q.scan {
                v["scan"] = json!(scan);
            }
            let mut r = view::row(head(q), None, None);
            view::with_eta(&mut r, &kept);
            if let Some(eta) = r.eta_s {
                v["eta_s"] = json!(eta);
            }
            // A sharded run (plan.md T4): its figures are its shards' summed; each beneath.
            let shards = self.shards_of(q).await;
            if !shards.is_empty() {
                v["shards"] = Value::Array(
                    shards
                        .iter()
                        .map(|(s, _)| {
                            json!({
                                "run": s.run,
                                "status": s.status,
                                "progress": s.progress,
                                "error": s.error,
                            })
                        })
                        .collect(),
                );
            }
            out.push(v);
        }
        Ok(Value::Array(out))
    }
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
