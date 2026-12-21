//! The run as a [`Machine`]: create the temporary bucket (or, for a retry, check the one an
//! earlier run created), mint the job's credentials, start
//! the Super Slurper job, follow it to its end, revoke the credentials, then compare the two
//! buckets by key and size, and end with a [`Report`].
//!
//! ```text
//! CreatingBucket → MintingCredentials → StartingJob → Copying ⇄ (Pausing → Paused → Resuming)
//!       → Closing (revoke) → Comparing → Done
//! any of them → Closing (abort the job, revoke) → Failed | Aborted
//! ```
//!
//! **Retry** (`JobSpec::retry_of`): `CheckingBucket` takes `CreatingBucket`'s place. The host
//! answers `done` when the bucket exists and is the one it kept for the run retried, in this
//! space; [`Answer::Missing`] (`buckets.import.missing`) or [`Answer::Refused`]
//! (`buckets.import.retry`) fail the run. The rest is the same: a new token, a new job (never
//! overwriting, so only what is missing is copied), polled, revoked, and the two buckets
//! compared whole.
//!
//! **Copying.** The run polls the job's progress (`poll`), then sleeps [`POLL_MS`] (the host's
//! 5-minute watch). When the progress counts more failed or skipped objects than the logs read
//! so far named, it reads the logs (`logs`, [`LOG_PAGE`] at a time, from the last entry read)
//! and keeps every key failed or skipped. When the job has ended, it reads the logs to their
//! end. A job aborted elsewhere ends the run `failed` (`buckets.import.aborted`); one not
//! completed in the approved time is aborted (`buckets.import.time`).
//!
//! **Stop** ([`Import::stop`]) pauses the job and waits (`Paused`) for [`Import::restart`]
//! (resume) or [`Import::abandon`] (abort). A stop before the job has started abandons it.
//! **Abandon** aborts the job, if started, revokes the credentials and ends `aborted`.
//!
//! **Closing.** Every token the run minted is revoked before it ends, and the job aborted
//! unless it ended. A revoke that keeps failing is noted (`buckets.import.revoke`): the sweep
//! revokes the token after its expiry.
//!
//! **Comparing.** The source (under the job's prefix) and the temporary bucket (whole) are
//! listed a page at a time and merged in key order ([`Merge`]): every key missing, extra or
//! of another size. ETags are not compared. A run that ended after its job completed may be
//! compared again ([`Import::compare_again`]): a listing that failed does not copy anything
//! again.
//!
//! Effects are derived from the state ([`Import::next`]), so a retry, a resume or a pause's
//! end asks again exactly what the state still needs. The token's value is never in the
//! state: the host keeps it from the mint to the start, and answers [`Answer::Remint`] if it
//! lost it.

use pigeon_kit::machine::{Common, Machine, Progress, Reply, SchemaRange, Step};
use pigeon_kit::{Declaration, Env, Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codes;
use crate::compare::{Comparison, Listed, Merge, Side};
use crate::job::{JobSpec, SourceSpec};
use crate::slurper::{self, LOG_PAGE_MAX, LogEntry, Means};

/// Tries of one effect before it counts as failed.
pub const ATTEMPTS: u32 = 3;
/// The pause before each retry, by retry.
pub const BACKOFF_MS: [u64; 2] = [1_000, 10_000];
/// The pause between two polls of a running job: the executor's watch.
pub const POLL_MS: u64 = 5 * 60_000;
/// The pause before asking again to start a job while the account runs as many as it may
/// (409, [`slurper::CONCURRENT_LIMIT`]).
pub const BUSY_MS: u64 = 5 * 60_000;
/// Polls in a row that may fail (each after [`ATTEMPTS`]) before the run gives up on the job:
/// about an hour.
pub const POLL_FAILURES_MAX: u32 = 12;
/// Tokens a run may mint (the first, and again when the host lost one).
pub const MINTS_MAX: u32 = 3;
/// Log entries asked for at once.
pub const LOG_PAGE: u32 = LOG_PAGE_MAX;
/// Keys a listing page asks for.
pub const PAGE_KEYS: u32 = 1000;
/// Keys the report lists failed, and skipped; past it, only counted.
pub const NOTED_MAX: usize = 10_000;
/// Notes the report keeps (job errors, retries given up); past it, the latest are dropped.
pub const NOTES_MAX: usize = 100;

/// What the run asks its host. On the wire: `{"effect": "<kind>", …}`. The host adds the
/// account and its keys; the paths are [`slurper::Call`]'s.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum Ask {
    /// Create the R2 bucket `bucket`, create-only. Answered `done`, or [`Answer::Exists`].
    CreateBucket { bucket: String },
    /// A retry's bucket: whether the R2 bucket `bucket` exists and is the one the host kept
    /// for run `run` of this space. Answered `done`, [`Answer::Missing`] or
    /// [`Answer::Refused`].
    CheckBucket { bucket: String, run: String },
    /// Mint a bucket token for `bucket` (`cloud.tokens::bucket_mint_body`), living `ttl_ms`.
    /// Answered [`Answer::Minted`]; the host keeps the value for the start.
    Mint { bucket: String, ttl_ms: i64 },
    /// Create the Super Slurper job ([`slurper::CreateJob::new`], `overwrite: false`): the
    /// source with the space's keys for `source.account`, the target `bucket` with the S3
    /// credentials of the token `token` (`cloud.tokens::s3_credentials`). Answered
    /// [`Answer::Started`], [`Answer::Busy`] or [`Answer::Remint`].
    StartJob {
        source: SourceSpec,
        bucket: String,
        token: String,
    },
    /// Read the job's progress. Answered [`Answer::Polled`].
    Poll { job: String },
    /// Read the job's logs from entry `offset`. Answered [`Answer::Logs`].
    Logs {
        job: String,
        offset: u64,
        limit: u32,
    },
    /// Pause the job. Answered `done`.
    Pause { job: String },
    /// Resume the job. Answered `done`.
    Resume { job: String },
    /// Abort the job. Answered `done`.
    Abort { job: String },
    /// Revoke the token `token`. Answered `done`.
    Revoke { token: String },
    /// List a page of `bucket` (the source's with its keys, or the temporary bucket) under
    /// `prefix`, after the continuation `token`. Answered [`Answer::Listed`].
    List {
        side: Side,
        bucket: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefix: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        max_keys: u32,
    },
}

impl Ask {
    /// Its kind, as the declaration's `machine.effects` lists it.
    pub fn name(&self) -> &'static str {
        match self {
            Ask::CreateBucket { .. } => "create_bucket",
            Ask::CheckBucket { .. } => "check_bucket",
            Ask::Mint { .. } => "mint",
            Ask::StartJob { .. } => "start_job",
            Ask::Poll { .. } => "poll",
            Ask::Logs { .. } => "logs",
            Ask::Pause { .. } => "pause",
            Ask::Resume { .. } => "resume",
            Ask::Abort { .. } => "abort",
            Ask::Revoke { .. } => "revoke",
            Ask::List { .. } => "list",
        }
    }
}

/// Every effect: the kit's common ones (`sleep`, `progress`) and the run's own.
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
    /// The bucket to create already exists: it is never reused.
    Exists,
    /// A retry's bucket is not there.
    Missing,
    /// A retry's bucket is not one the host kept for the run retried, in this space: why.
    Refused { reason: String },
    /// The token minted: its id (never its value) and expiry.
    Minted {
        token: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expires_on: Option<String>,
    },
    /// The job created.
    Started { job: String },
    /// 409: the account runs as many jobs as it may.
    Busy,
    /// The host no longer holds the token's value: revoke it and mint another.
    Remint,
    /// The job's progress.
    Polled { progress: slurper::Progress },
    /// A page of the job's logs, oldest first.
    Logs {
        #[serde(default)]
        logs: Vec<LogEntry>,
    },
    /// A page of a listing; `next` is its continuation, none on the last page.
    Listed {
        #[serde(default)]
        objects: Vec<Listed>,
        #[serde(default)]
        next: Option<String>,
    },
}

/// Every outcome: a common reply (`done`, `failed`) or an [`Answer`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Outcome {
    Reply(Reply),
    Answer(Answer),
}

/// Where the run is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    CreatingBucket,
    /// A retry: the earlier run's bucket is checked, not created.
    CheckingBucket,
    MintingCredentials,
    StartingJob,
    /// The job runs: polled, its logs read.
    Copying,
    /// Asked to stop: the job is being paused.
    Pausing,
    /// The job is paused; the run waits for a restart or an abandon.
    Paused,
    /// Restarted: the job is being resumed.
    Resuming,
    /// Aborting the job if it runs, and revoking every token.
    Closing,
    /// The job completed: the buckets are listed and compared.
    Comparing,
    Done,
    Failed,
    Aborted,
}

impl Phase {
    /// Whether the run has ended.
    pub fn ended(self) -> bool {
        matches!(self, Phase::Done | Phase::Failed | Phase::Aborted)
    }
}

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ending {
    /// The job completed and the buckets were compared (the comparison says whether they
    /// are the same).
    Done,
    /// Something went wrong: the report's problems say what.
    Failed,
    /// Abandoned by the person.
    Aborted,
}

/// A token the run minted: its id, never its value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Token {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_on: Option<String>,
    #[serde(default)]
    pub revoked: bool,
}

/// The job's counts, as last polled.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub status: slurper::Status,
    pub objects: u64,
    pub transferred: u64,
    pub skipped: u64,
    pub failed: u64,
}

impl Counts {
    fn of(p: &slurper::Progress) -> Counts {
        Counts {
            status: p.status,
            objects: p.objects,
            transferred: p.transferred_objects,
            skipped: p.skipped_objects,
            failed: p.failed_objects,
        }
    }
}

/// A key the logs named failed or skipped, with why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Noted {
    pub key: String,
    pub log_type: slurper::LogType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// What a run ends with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub space: String,
    pub run: String,
    /// A retry: the run whose bucket it filled again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_of: Option<String>,
    /// The temporary bucket: what a hydrate reads.
    pub bucket: String,
    pub source: SourceSpec,
    pub ending: Ending,
    /// The Super Slurper job's id, once started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    /// The job's counts, as last polled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Counts>,
    /// Objects the logs named failed (retries exhausted), and the first [`NOTED_MAX`] keys.
    pub failed: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_keys: Vec<Noted>,
    /// Objects the logs named skipped, and the first [`NOTED_MAX`] keys.
    pub skipped: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_keys: Vec<Noted>,
    /// The two buckets compared, when the job completed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<Comparison>,
    /// Job errors from the logs, and what the run gave up on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub problems: Problems,
    /// Every token minted, and whether each was revoked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tokens: Vec<Token>,
    pub started_ms: i64,
    pub ended_ms: i64,
}

impl Report {
    /// Whether the source is in the temporary bucket whole: the job completed, nothing
    /// failed or was skipped, and every key is there, of its size, with nothing else.
    pub fn complete(&self) -> bool {
        self.ending == Ending::Done
            && self.failed == 0
            && self.skipped == 0
            && self.comparison.as_ref().is_some_and(Comparison::same)
    }
}

/// The run's state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Import {
    pub job: JobSpec,
    #[serde(default)]
    pub phase: Phase,
    /// When it first stepped: the approved time runs from here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    /// Every token minted, the latest last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tokens: Vec<Token>,
    /// The token the host holds the value of, for the start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Counts>,
    /// Log entries read.
    #[serde(default)]
    pub logs_read: u64,
    /// Whether the logs are to be read (more failed or skipped than named, or the job ended).
    #[serde(default)]
    pub logs_due: bool,
    #[serde(default)]
    pub failed: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_keys: Vec<Noted>,
    #[serde(default)]
    pub skipped: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_keys: Vec<Noted>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub problems: Problems,
    /// Whether the next step in `Copying` is the pause between polls.
    #[serde(default)]
    pub wait_next: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge: Option<Merge>,
    /// What closing still does, and the phase it ends in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closing: Vec<Ask>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_to: Option<Phase>,
    #[serde(default)]
    pub attempt: u32,
    #[serde(default)]
    pub poll_failures: u32,
    #[serde(default)]
    pub mints: u32,
    /// The job's starts that failed.
    #[serde(default)]
    pub start_failures: u32,
    #[serde(default)]
    pub stopping: bool,
    #[serde(default)]
    pub restarting: bool,
    #[serde(default)]
    pub abandoning: bool,
    /// The effects under way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<Effect>,
}

type Next = Step<Effect, Report>;

impl Import {
    /// A run of `job`, not yet started: it creates the bucket, or checks it for a retry. The
    /// host checks the job first ([`JobSpec::check`]).
    pub fn new(job: JobSpec) -> Self {
        let phase = match job.retry_of {
            Some(_) => Phase::CheckingBucket,
            None => Phase::CreatingBucket,
        };
        Import {
            job,
            phase,
            started_ms: None,
            ended_ms: None,
            tokens: Vec::new(),
            token: None,
            job_id: None,
            progress: None,
            logs_read: 0,
            logs_due: false,
            failed: 0,
            failed_keys: Vec::new(),
            skipped: 0,
            skipped_keys: Vec::new(),
            notes: Vec::new(),
            problems: Problems::new(),
            wait_next: false,
            merge: None,
            closing: Vec::new(),
            close_to: None,
            attempt: 0,
            poll_failures: 0,
            mints: 0,
            start_failures: 0,
            stopping: false,
            restarting: false,
            abandoning: false,
            asked: Vec::new(),
        }
    }

    /// Stop: the job is paused after the effect under way (a pause between polls is cut short
    /// when the host answers it), and the run waits for [`Import::restart`] or
    /// [`Import::abandon`]. Before the job has started, it abandons the run: nothing has been
    /// copied. Nothing once the run is closing or ended.
    pub fn stop(&mut self) {
        match self.phase {
            Phase::CreatingBucket
            | Phase::CheckingBucket
            | Phase::MintingCredentials
            | Phase::StartingJob => {
                self.abandoning = true;
            }
            Phase::Copying | Phase::Resuming => self.stopping = true,
            _ => {}
        }
    }

    /// Resume a paused job.
    pub fn restart(&mut self) {
        if matches!(self.phase, Phase::Paused | Phase::Pausing) {
            self.restarting = true;
        }
    }

    /// Abandon: abort the job if it started, revoke the credentials, end `aborted`. The
    /// temporary bucket and what it holds are kept. Nothing once the run is closing or ended.
    pub fn abandon(&mut self) {
        if !self.phase.ended() && self.phase != Phase::Closing {
            self.abandoning = true;
        }
    }

    /// Whether the buckets may be compared again: the run ended, done or failed, after its
    /// job completed (its tokens revoked, nothing left to copy).
    pub fn may_compare_again(&self) -> bool {
        matches!(self.phase, Phase::Done | Phase::Failed)
            && self
                .progress
                .as_ref()
                .is_some_and(|p| p.status == slurper::Status::Completed)
            && self.closing.is_empty()
    }

    /// Compare again: an ended run whose job completed ([`Import::may_compare_again`]) lists
    /// and compares the two buckets anew, from the first page, and ends with a new report. Its
    /// errors are dropped, each noted (a listing that failed is why it is asked); its
    /// warnings are kept. Copies nothing, and needs no approved time. False, and nothing
    /// changed, for any other run.
    pub fn compare_again(&mut self) -> bool {
        if !self.may_compare_again() {
            return false;
        }
        let (errors, kept): (Vec<Problem>, Vec<Problem>) = std::mem::take(&mut self.problems)
            .0
            .into_iter()
            .partition(Problem::is_error);
        self.problems.extend(kept);
        for p in errors {
            self.note(format!("compared again after: {}", p.message));
        }
        self.phase = Phase::Comparing;
        self.merge = None;
        self.ended_ms = None;
        self.close_to = None;
        self.attempt = 0;
        self.asked.clear();
        true
    }

    /// When the approved time ends.
    pub fn deadline_ms(&self) -> Option<i64> {
        self.started_ms.map(|s| s.saturating_add(self.job.max_ms()))
    }

    fn past_deadline(&self, env: &Env) -> bool {
        self.deadline_ms().is_some_and(|d| env.now_ms >= d)
    }

    /// The report, as it stands.
    pub fn report(&self) -> Report {
        Report {
            space: self.job.space.clone(),
            run: self.job.run.clone(),
            retry_of: self.job.retry_of.clone(),
            bucket: self.job.bucket.clone(),
            source: self.job.source.clone(),
            ending: match self.phase {
                Phase::Done => Ending::Done,
                Phase::Aborted => Ending::Aborted,
                _ => Ending::Failed,
            },
            job: self.job_id.clone(),
            progress: self.progress.clone(),
            failed: self.failed,
            failed_keys: self.failed_keys.clone(),
            skipped: self.skipped,
            skipped_keys: self.skipped_keys.clone(),
            comparison: self.merge.as_ref().map(|m| m.found.clone()),
            notes: self.notes.clone(),
            problems: self.problems.clone(),
            tokens: self.tokens.clone(),
            started_ms: self.started_ms.unwrap_or_default(),
            ended_ms: self.ended_ms.or(self.started_ms).unwrap_or_default(),
        }
    }

    /// Its progress, for the host's bars: objects the job has dealt with, of those it found.
    pub fn progress_now(&self) -> Progress {
        let c = self.progress.clone().unwrap_or_default();
        Progress {
            unit: "objects".into(),
            done: c.transferred + c.skipped + c.failed,
            total: Some(c.objects),
            label: format!("{:?}", c.status).to_lowercase(),
        }
    }

    fn note(&mut self, note: String) {
        if self.notes.len() >= NOTES_MAX {
            self.notes.remove(0);
        }
        self.notes.push(note);
    }

    fn ask(&mut self, effects: Vec<Effect>) -> Next {
        self.asked = effects.clone();
        Step::Do(effects)
    }

    fn one(&mut self, ask: Ask) -> Next {
        self.ask(vec![Effect::Ask(ask)])
    }

    fn sleep(&mut self, ms: u64) -> Next {
        self.ask(vec![Effect::Common(Common::Sleep { ms })])
    }

    /// Ends after closing: abort the job unless it ended or completed, revoke every token
    /// not revoked.
    fn close(&mut self, env: &Env, to: Phase) -> Next {
        self.closing.clear();
        let ended = self.progress.as_ref().is_some_and(|p| p.status.ended());
        if to != Phase::Comparing
            && !ended
            && let Some(job) = &self.job_id
        {
            self.closing.push(Ask::Abort { job: job.clone() });
        }
        for t in self.tokens.iter().filter(|t| !t.revoked) {
            self.closing.push(Ask::Revoke {
                token: t.id.clone(),
            });
        }
        self.phase = Phase::Closing;
        self.close_to = Some(to);
        self.attempt = 0;
        self.stopping = false;
        self.restarting = false;
        self.abandoning = false;
        self.next(env)
    }

    fn fail(&mut self, env: &Env, problems: Problems) -> Next {
        self.problems.extend(problems);
        self.close(env, Phase::Failed)
    }

    fn fail_with(&mut self, env: &Env, code: pigeon_kit::Code, message: String) -> Next {
        self.fail(env, Problems::one(Problem::error(code, message)))
    }

    fn time_up(&mut self, env: &Env) -> Next {
        let minutes = self.job.max_minutes;
        self.fail_with(
            env,
            codes::TIME,
            format!("the job's approved {minutes} minutes ran out before it completed"),
        )
    }

    /// What the state needs next.
    pub fn next(&mut self, env: &Env) -> Next {
        if self.phase.ended() {
            if self.ended_ms.is_none() {
                self.ended_ms = Some(env.now_ms);
            }
            return Step::Done(self.report());
        }
        if self.abandoning && self.phase != Phase::Closing {
            return self.close(env, Phase::Aborted);
        }
        match self.phase {
            Phase::CreatingBucket => {
                if self.past_deadline(env) {
                    return self.time_up(env);
                }
                self.one(Ask::CreateBucket {
                    bucket: self.job.bucket.clone(),
                })
            }
            Phase::CheckingBucket => {
                if self.past_deadline(env) {
                    return self.time_up(env);
                }
                match self.job.retry_of.clone() {
                    Some(run) => self.one(Ask::CheckBucket {
                        bucket: self.job.bucket.clone(),
                        run,
                    }),
                    None => {
                        self.fail_with(env, codes::STATE, "checking a bucket for no retry".into())
                    }
                }
            }
            Phase::MintingCredentials => {
                let left = self.deadline_ms().map_or(0, |d| d - env.now_ms);
                if left < 60_000 {
                    return self.time_up(env);
                }
                self.one(Ask::Mint {
                    bucket: self.job.bucket.clone(),
                    ttl_ms: left,
                })
            }
            Phase::StartingJob => {
                if self.past_deadline(env) {
                    return self.time_up(env);
                }
                match self.token.clone() {
                    Some(token) => self.one(Ask::StartJob {
                        source: self.job.source.clone(),
                        bucket: self.job.bucket.clone(),
                        token,
                    }),
                    None => {
                        self.phase = Phase::MintingCredentials;
                        self.next(env)
                    }
                }
            }
            Phase::Copying => self.copying(env),
            Phase::Pausing => match self.job_id.clone() {
                Some(job) => self.one(Ask::Pause { job }),
                None => self.close(env, Phase::Aborted),
            },
            Phase::Paused => {
                if self.restarting {
                    if self.past_deadline(env) {
                        return self.time_up(env);
                    }
                    self.phase = Phase::Resuming;
                    return self.next(env);
                }
                self.asked.clear();
                Step::Wait
            }
            Phase::Resuming => match self.job_id.clone() {
                Some(job) => self.one(Ask::Resume { job }),
                None => self.close(env, Phase::Aborted),
            },
            Phase::Closing => match self.closing.first().cloned() {
                Some(ask) => self.one(ask),
                None => {
                    self.phase = self.close_to.take().unwrap_or(Phase::Failed);
                    self.attempt = 0;
                    self.next(env)
                }
            },
            Phase::Comparing => {
                let merge = self.merge.get_or_insert_with(Merge::default);
                match merge.wants() {
                    Some(side) => {
                        let (bucket, prefix, token) = match side {
                            Side::Source => (
                                self.job.source.bucket.clone(),
                                self.job.source.prefix.clone(),
                                merge.source.next.clone(),
                            ),
                            Side::Target => {
                                (self.job.bucket.clone(), None, merge.target.next.clone())
                            }
                        };
                        self.one(Ask::List {
                            side,
                            bucket,
                            prefix,
                            token,
                            max_keys: PAGE_KEYS,
                        })
                    }
                    None => {
                        self.phase = Phase::Done;
                        self.next(env)
                    }
                }
            }
            Phase::Done | Phase::Failed | Phase::Aborted => Step::Done(self.report()),
        }
    }

    fn copying(&mut self, env: &Env) -> Next {
        let Some(job) = self.job_id.clone() else {
            return self.fail_with(env, codes::STATE, "copying with no job".into());
        };
        if self.logs_due {
            return self.one(Ask::Logs {
                job,
                offset: self.logs_read,
                limit: LOG_PAGE,
            });
        }
        match self.progress.as_ref().map(|p| p.status) {
            Some(slurper::Status::Completed) => return self.close(env, Phase::Comparing),
            Some(slurper::Status::Aborted) => {
                return self.fail_with(
                    env,
                    codes::ABORTED,
                    format!("the job {job} was aborted, but not by this run"),
                );
            }
            _ => {}
        }
        if self.stopping {
            self.phase = Phase::Pausing;
            return self.next(env);
        }
        if self.past_deadline(env) {
            return self.time_up(env);
        }
        if self.wait_next {
            self.wait_next = false;
            let p = self.progress_now();
            return self.ask(vec![
                Effect::Common(Common::Progress(p)),
                Effect::Common(Common::Sleep { ms: POLL_MS }),
            ]);
        }
        self.one(Ask::Poll { job })
    }

    fn keep(list: &mut Vec<Noted>, count: &mut u64, e: &LogEntry) {
        *count += 1;
        if list.len() < NOTED_MAX {
            list.push(Noted {
                key: e.object_key.clone().unwrap_or_default(),
                log_type: e.log_type,
                message: e.message.clone(),
            });
        }
    }

    fn logs(&mut self, logs: Vec<LogEntry>) {
        let n = logs.len();
        for e in &logs {
            match e.log_type.means() {
                Means::Failed => Self::keep(&mut self.failed_keys, &mut self.failed, e),
                Means::Skipped => Self::keep(&mut self.skipped_keys, &mut self.skipped, e),
                Means::JobError => {
                    let said = e.message.clone().unwrap_or_default();
                    self.note(format!("{:?}: {said}", e.log_type));
                }
                Means::JobEvent => {}
            }
        }
        self.logs_read += n as u64;
        if n < LOG_PAGE as usize {
            self.logs_due = false;
        }
    }

    fn polled(&mut self, env: &Env, p: &slurper::Progress) -> Next {
        self.poll_failures = 0;
        let c = Counts::of(p);
        if c.status.ended() || c.failed + c.skipped > self.failed + self.skipped {
            self.logs_due = true;
        }
        if c.status == slurper::Status::Paused
            && self.progress.as_ref().map(|p| p.status) != Some(slurper::Status::Paused)
        {
            self.note("the job was paused, but not by this run".into());
        }
        self.progress = Some(c);
        self.wait_next = true;
        self.next(env)
    }

    /// An effect failed: asked again after a pause, then given up on as the phase says.
    fn failed(&mut self, env: &Env, asked: &[Effect], problems: Problems) -> Next {
        // A failed start is tried again with a new token: the host holds a token's value only
        // until its turn ends, and the pause ends it. Counted apart from `attempt`, which a
        // mint's answer resets.
        if self.phase == Phase::StartingJob {
            self.start_failures += 1;
            let said = problems
                .iter()
                .map(|p| p.message.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            self.note(format!("start_job failed: {said}"));
            if self.start_failures >= ATTEMPTS {
                self.attempt = 0;
                return self.fail(env, problems);
            }
            self.token = None;
            let i = usize::try_from(self.start_failures - 1).unwrap_or(0);
            return self.sleep(BACKOFF_MS[i.min(BACKOFF_MS.len() - 1)]);
        }
        self.attempt += 1;
        if self.attempt < ATTEMPTS {
            let i = usize::try_from(self.attempt - 1).unwrap_or(0);
            return self.sleep(BACKOFF_MS[i.min(BACKOFF_MS.len() - 1)]);
        }
        self.attempt = 0;
        let what = asked
            .iter()
            .find_map(|e| match e {
                Effect::Ask(a) => Some(a.name()),
                Effect::Common(_) => None,
            })
            .unwrap_or("effect");
        let said = problems
            .iter()
            .map(|p| p.message.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        match self.phase {
            Phase::Closing => {
                let first = self.closing.first().cloned();
                if let Some(Ask::Revoke { token }) = &first {
                    self.problems.push(
                        Problem::warning(
                            codes::REVOKE,
                            format!("token {token} not revoked: the sweep revokes it after its expiry ({said})"),
                        )
                        .with("token", token.as_str()),
                    );
                } else {
                    self.note(format!("{what} gave up: {said}"));
                }
                if !self.closing.is_empty() {
                    self.closing.remove(0);
                }
                self.next(env)
            }
            Phase::Copying => {
                self.poll_failures += 1;
                if self.poll_failures >= POLL_FAILURES_MAX {
                    return self.fail(env, problems);
                }
                self.note(format!(
                    "{what} failed, asked again after the pause: {said}"
                ));
                self.sleep(POLL_MS)
            }
            Phase::Pausing => {
                self.note(format!("the job could not be paused: {said}"));
                self.phase = Phase::Copying;
                self.stopping = false;
                self.next(env)
            }
            _ => self.fail(env, problems),
        }
    }

    fn answered(&mut self, env: &Env, asked: Vec<Effect>, outcome: Outcome) -> Next {
        let slept = asked
            .iter()
            .any(|e| matches!(e, Effect::Common(Common::Sleep { .. })));
        if let Outcome::Reply(Reply::Failed { problems }) = outcome {
            if slept {
                // A pause cannot fail: go on as if it ended.
                return self.next(env);
            }
            return self.failed(env, &asked, problems);
        }
        if slept {
            return self.next(env);
        }
        let first = asked.iter().find_map(|e| match e {
            Effect::Ask(a) => Some(a.clone()),
            Effect::Common(_) => None,
        });
        self.attempt = match (&first, &outcome) {
            // Busy is not a failure, and keeps no count.
            (_, Outcome::Answer(Answer::Busy)) => self.attempt,
            _ => 0,
        };
        match (self.phase, outcome) {
            (Phase::CreatingBucket, Outcome::Reply(Reply::Done)) => {
                self.phase = Phase::MintingCredentials;
                self.next(env)
            }
            (Phase::CreatingBucket, Outcome::Answer(Answer::Exists)) => {
                let bucket = self.job.bucket.clone();
                self.fail(
                    env,
                    Problems::one(
                        Problem::error(
                            codes::EXISTS,
                            format!(
                                "the bucket {bucket} already exists: it is created, never reused"
                            ),
                        )
                        .with("bucket", bucket.as_str()),
                    ),
                )
            }
            (Phase::CheckingBucket, Outcome::Reply(Reply::Done)) => {
                self.phase = Phase::MintingCredentials;
                self.next(env)
            }
            (Phase::CheckingBucket, Outcome::Answer(Answer::Missing)) => {
                let bucket = self.job.bucket.clone();
                self.fail(
                    env,
                    Problems::one(
                        Problem::error(
                            codes::MISSING,
                            format!("the bucket {bucket} to retry into is not there"),
                        )
                        .with("bucket", bucket.as_str()),
                    ),
                )
            }
            (Phase::CheckingBucket, Outcome::Answer(Answer::Refused { reason })) => {
                let bucket = self.job.bucket.clone();
                self.fail(
                    env,
                    Problems::one(
                        Problem::error(
                            codes::RETRY,
                            format!("the bucket {bucket} is not retried into: {reason}"),
                        )
                        .with("bucket", bucket.as_str()),
                    ),
                )
            }
            (Phase::MintingCredentials, Outcome::Answer(Answer::Minted { token, expires_on })) => {
                self.mints += 1;
                self.tokens.push(Token {
                    id: token.clone(),
                    expires_on,
                    revoked: false,
                });
                self.token = Some(token);
                self.phase = Phase::StartingJob;
                self.next(env)
            }
            (Phase::StartingJob, Outcome::Answer(Answer::Started { job })) => {
                self.token = None;
                self.job_id = Some(job);
                self.phase = Phase::Copying;
                self.wait_next = false;
                self.next(env)
            }
            (Phase::StartingJob, Outcome::Answer(Answer::Busy)) => {
                if self.past_deadline(env) {
                    return self.time_up(env);
                }
                if !self.notes.iter().any(|n| n.starts_with("the account runs")) {
                    self.note("the account runs as many jobs as it may: waiting to start".into());
                }
                self.sleep(BUSY_MS)
            }
            (Phase::StartingJob, Outcome::Answer(Answer::Remint)) => {
                self.token = None;
                if self.mints >= MINTS_MAX {
                    return self.fail_with(
                        env,
                        codes::SLURPER,
                        format!("the job's credentials were lost {MINTS_MAX} times"),
                    );
                }
                // The lost token is revoked when the run closes.
                self.phase = Phase::MintingCredentials;
                self.next(env)
            }
            (Phase::Copying, Outcome::Answer(Answer::Polled { progress })) => {
                self.polled(env, &progress)
            }
            (Phase::Copying, Outcome::Answer(Answer::Logs { logs })) => {
                self.logs(logs);
                self.next(env)
            }
            (Phase::Pausing, Outcome::Reply(Reply::Done)) => {
                self.stopping = false;
                if let Some(p) = self.progress.as_mut() {
                    p.status = slurper::Status::Paused;
                }
                self.phase = Phase::Paused;
                self.next(env)
            }
            (Phase::Resuming, Outcome::Reply(Reply::Done)) => {
                self.restarting = false;
                if let Some(p) = self.progress.as_mut() {
                    p.status = slurper::Status::Running;
                }
                self.phase = Phase::Copying;
                self.wait_next = false;
                self.next(env)
            }
            (Phase::Closing, Outcome::Reply(Reply::Done)) => {
                if let Some(done) = (!self.closing.is_empty()).then(|| self.closing.remove(0)) {
                    match done {
                        Ask::Revoke { token } => {
                            for t in self.tokens.iter_mut().filter(|t| t.id == token) {
                                t.revoked = true;
                            }
                        }
                        Ask::Abort { .. } => {
                            if let Some(p) = self.progress.as_mut() {
                                p.status = slurper::Status::Aborted;
                            }
                        }
                        _ => {}
                    }
                }
                self.next(env)
            }
            (Phase::Comparing, Outcome::Answer(Answer::Listed { objects, next })) => {
                let side = match first {
                    Some(Ask::List { side, .. }) => side,
                    _ => return self.reask(asked),
                };
                let merge = self.merge.get_or_insert_with(Merge::default);
                match merge.page(side, objects, next, codes::LIST) {
                    Ok(()) => self.next(env),
                    Err(p) => self.fail(env, p),
                }
            }
            _ => self.reask(asked),
        }
    }

    /// An answer this point does not expect: ask again for what it waits on.
    fn reask(&mut self, asked: Vec<Effect>) -> Next {
        if asked.is_empty() {
            Step::Wait
        } else {
            self.ask(asked)
        }
    }
}

impl Machine for Import {
    type Effect = Effect;
    type Outcome = Outcome;
    type Receipt = Report;
    const SNAPSHOT_SCHEMA: u32 = 1;
    const RESUMES: SchemaRange = SchemaRange::only(1);

    fn declaration() -> Declaration {
        crate::declaration()
    }

    fn step(&mut self, env: &Env, outcome: Option<Outcome>) -> Next {
        if self.started_ms.is_none() {
            self.started_ms = Some(env.now_ms);
        }
        let Some(outcome) = outcome else {
            if !self.asked.is_empty() {
                // Resumed, or asked again: the same effects.
                return Step::Do(self.asked.clone());
            }
            return self.next(env);
        };
        let asked = std::mem::take(&mut self.asked);
        if asked.is_empty() {
            // Nothing was under way (paused, or ended): the outcome answers nothing.
            return self.next(env);
        }
        self.answered(env, asked, outcome)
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
}
