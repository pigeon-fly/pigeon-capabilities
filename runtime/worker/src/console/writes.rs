//! Capability writes as proposals (plan.md B3): a proposal that carries a write's subject
//! (`<space>:buckets.hydrate.start` with its job) in place of a host plan.
//!
//! - **Proposing** ([`WRITE_PATH`], a proposer key or the owner's session): the subject is for
//!   this space, its write is one the runtime carries (the offer's declarations) and runs
//!   ([`CapabilityRuns`]), its change passes the capability's own check, and the policy
//!   (`pigeon_policy::DEFAULT`) decides who approves: for now only a write one person approves
//!   alone is taken. On a space with a page that is its owner; on a headless space, which has
//!   no passkeys, it is its one approver (`approvers`, the owner of a space on another
//!   platform), standing in for the owner ([`Console::stand_in`], `pigeon_policy::StandIn`,
//!   plan.md F0). It is filed with `approvals` (`executor::file_through`: its digest,
//!   approvers and floor), shown by its card (`approvals.cards`) as the proposal's lines, and
//!   kept as an ordinary proposal whose [`Proposal::write`] holds the approval. Its lines are
//!   shared with the approver's console as any proposal's are (`proposals_view`).
//! - **Approving**: the owner's passkey is bound to the approval's id and digest
//!   ([`Console::binding`]), and the approval is decided by them (`Approval::decide`); or a
//!   delegate's key approves it under a grant, held first ([`super::grants`], plan.md B7); or,
//!   on a headless space, the approver decides it from their console over federation
//!   (`Approval::decide_remote`, `crate::federation`'s `approve_in`, plan.md F1).
//! - **Running**: the executor takes it once (approved → running, conditionally), checks it
//!   again (`approvals.core::executor::claim_through`: not expired or stale, still carried, of
//!   the shape approved, the policy satisfied, through the stand-in the settings name now) and hands each subject to its capability's entry in
//!   [`Runs`], once by its order's key. `buckets.hydrate.start` records the approved run under
//!   [`RUNS`] for the `Importer` to take, and orders it to start ([`Console::order`]; B4).

use pigeon_approvals::executor::{self, Current, Order};
use pigeon_approvals::record::{Approver, Lifetime, Via};
use pigeon_approvals::{Approval as Record, RunStatus as ApprovalRun, State};
use pigeon_buckets_hydrate::JobSpec;
use pigeon_cloud_tokens::{Outcome, Status as RunStatus};
use pigeon_kit::Env;
use pigeon_kit::address::SpaceRef;
use pigeon_kit::change::Subject;
use pigeon_kit::problem::{Code, Problem, Problems};
use pigeon_policy::{Party, StandIn};
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::console::WriteSubmission;
use pigeon_spaces_plan::host::proposal::Inputs;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::proposals::{Proposal, Status};
use super::{Console, MAX_PENDING, PROPOSAL_TTL_MS, Reply, Req, at, internal, parse};
use crate::store::{Store, get_json, put_json, update};

pub use pigeon_runtime_transport::console::WRITE_PATH;

/// Where approved runs are kept for the host that runs them, by run id: `<run>.json`.
pub const RUNS: &str = "_pigeon/console/runs/";

/// `buckets.hydrate`'s `start`: the one write the console runs so far.
pub const BUCKETS_HYDRATE_START: &str = "buckets.hydrate.start";

/// `buckets.hydrate`'s `tree`: a past run's tree written from its manifest parts.
pub const BUCKETS_HYDRATE_TREE: &str = "buckets.hydrate.tree";

/// Where approved trees are kept for the `Importer`, by run id: `<run>.json`.
pub const TREES_KEPT: &str = "_pigeon/console/trees/";

/// Where the tree of run `run` is kept.
pub fn tree_task_key(run: &str) -> String {
    format!("{TREES_KEPT}{run}.json")
}

/// The problem a run handed on that its capability did not take.
pub const DISPATCH: Code = Code::new("runtime.dispatch");

/// Where approved run `run` is kept.
pub fn run_key(run: &str) -> String {
    format!("{RUNS}{run}.json")
}

/// Where the `Importer` keeps the shards of sharded runs (plan.md T4), by run id: apart from
/// [`RUNS`], so the runs' lists hold each sharded run once.
pub const SHARDS: &str = "_pigeon/console/shards/";

/// Where shard `run` of a sharded run is kept.
pub fn shard_key(run: &str) -> String {
    format!("{SHARDS}{run}.json")
}

/// The inputs of a write's proposal: none (it plans no host).
pub fn no_inputs() -> Inputs {
    Inputs {
        record: String::new(),
        host: String::new(),
        site: None,
        bundle: None,
    }
}

/// What a run may spend, from its approval: writes, bytes and minutes; none is no bound.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunBudget {
    pub writes: Option<u64>,
    pub bytes: Option<u64>,
    /// The approved run time.
    pub minutes: Option<u64>,
}

impl RunBudget {
    /// The budget approval `a` gives a run of `job` (plan.md B7, open question settled here).
    ///
    /// Approved with the owner's passkey, it is the job's own approved budget: `max_minutes`,
    /// and `max_bytes` and `max_writes` when the job sets them (a job without them bounds no
    /// bytes or writes, as before). Approved by a delegate under `grant`, each is also bounded
    /// by the grant's `max` on that field (`max_bytes`, `max_writes`, `max_minutes`) for
    /// `buckets.hydrate.start`: the smaller. A limit `per_day` bounds the grant's day (UTC), not
    /// one run: each approval reserves its job's own value toward it when the delegate
    /// approves (`approvals.grants::check` with the day's usage, [`super::grants`]), so the
    /// run's budget is its job's value, which fits what was left of the day.
    pub fn of(
        _a: &Record,
        job: &JobSpec,
        grant: Option<&pigeon_approvals_grants::Grant>,
    ) -> RunBudget {
        let to = pigeon_kit::address::Address::new(&job.space, "buckets.hydrate", "start");
        let granted = |field: &str| -> Option<u64> {
            let g = grant?;
            let allow = g.allow.iter().find(|al| al.address.matches(&to))?;
            let max = allow.limits.get(field)?.max?.0;
            (max.is_finite() && max >= 0.0).then(|| max.floor() as u64)
        };
        let least = |mine: Option<u64>, field: &str| match (mine, granted(field)) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (x, y) => x.or(y),
        };
        RunBudget {
            writes: least(job.max_writes, "max_writes"),
            bytes: least(job.max_bytes, "max_bytes"),
            minutes: least(job.max_minutes, "max_minutes"),
        }
    }

    /// As `buckets.hydrate`'s machine takes it.
    pub fn machine(&self) -> pigeon_buckets_hydrate::Budget {
        pigeon_buckets_hydrate::Budget {
            writes: self.writes,
            bytes: self.bytes,
        }
    }
}

/// One approved subject handed to its capability.
pub struct Dispatch<'a> {
    /// The console's proposal.
    pub proposal: &'a str,
    /// The approval, claimed.
    pub approval: &'a Record,
    pub order: &'a Order,
    pub now_ms: i64,
}

impl Dispatch<'_> {
    /// Who approved it, and when: the last approving decision.
    pub fn approved(&self) -> (String, i64) {
        self.approval
            .decisions
            .iter()
            .rev()
            .find(|d| d.approve)
            .map_or((String::new(), 0), |d| (d.by.clone(), d.at_ms))
    }
}

/// The dispatch seam: what runs an approved capability write, by `capability.write`.
#[allow(async_fn_in_trait)]
pub trait CapabilityRuns {
    /// Whether it runs `tool` (`buckets.hydrate.start`).
    fn runs(&self, tool: &str) -> bool;
    /// The capability's own check of a subject for `space`: refused unless it takes it.
    fn check(&self, space: &str, subject: &Subject) -> Result<(), String>;
    /// Hands an approved order on. Once: an order handed on before is answered again, as it
    /// was. The answer is kept in the approval's run.
    async fn dispatch<S: Store>(&self, state: &S, d: &Dispatch<'_>) -> Result<Value, Problems>;
    /// What was kept for `order` when it was handed on; none when it never was.
    async fn kept<S: Store>(&self, state: &S, order: &Order) -> Result<Option<Value>, String>;
}

/// The writes this runtime runs, by tool: `buckets.hydrate.start`, kept for the `Importer`,
/// `buckets.import.start`, kept for the executor (`crate::copy`, plan.md S4), and the app's
/// (`crate::apps`), kept for it too.
pub struct Runs;

use crate::apps::{APPS_IDENTITY, APPS_START};
use crate::copy::BUCKETS_IMPORT_START;
use crate::dehydrate::{BUCKETS_DEHYDRATE_START, BUCKETS_DEHYDRATE_STOP};
use crate::export::{BUCKETS_EXPORT_START, BUCKETS_EXPORT_STOP};
use crate::transcode::{MEDIA_TRANSCODE_START, MEDIA_TRANSCODE_STOP};
use pigeon_runtime_transport::dehydrates::MODE_WRITES;

use super::reads::{BUCKETS_READ_GRANT, BUCKETS_READ_REVOKE, grant_write, revoke_write};

impl CapabilityRuns for Runs {
    fn runs(&self, tool: &str) -> bool {
        matches!(
            tool,
            BUCKETS_HYDRATE_START
                | BUCKETS_HYDRATE_TREE
                | BUCKETS_IMPORT_START
                | BUCKETS_EXPORT_START
                | BUCKETS_EXPORT_STOP
                | BUCKETS_DEHYDRATE_START
                | BUCKETS_DEHYDRATE_STOP
                | MEDIA_TRANSCODE_START
                | MEDIA_TRANSCODE_STOP
                | BUCKETS_READ_GRANT
                | BUCKETS_READ_REVOKE
                | APPS_IDENTITY
                | APPS_START
        ) || MODE_WRITES.contains(&tool)
    }

    fn check(&self, space: &str, subject: &Subject) -> Result<(), String> {
        match subject.to.tool_ref().to_string().as_str() {
            BUCKETS_HYDRATE_START => import_start::check(space, subject).map(drop),
            BUCKETS_HYDRATE_TREE => tree_write::check(space, subject).map(drop),
            BUCKETS_IMPORT_START => crate::copy::check(space, subject).map(drop),
            BUCKETS_EXPORT_START => crate::export::check(space, subject).map(drop),
            BUCKETS_EXPORT_STOP => crate::export::check_stop(space, subject).map(drop),
            BUCKETS_DEHYDRATE_START => crate::dehydrate::check(space, subject).map(drop),
            BUCKETS_DEHYDRATE_STOP => crate::dehydrate::check_stop(space, subject).map(drop),
            MEDIA_TRANSCODE_START => crate::transcode::check(space, subject).map(drop),
            MEDIA_TRANSCODE_STOP => crate::transcode::check_stop(space, subject).map(drop),
            t if MODE_WRITES.contains(&t) => crate::dehydrate::check_mode(space, subject),
            BUCKETS_READ_GRANT => grant_write::check(space, subject).map(drop),
            BUCKETS_READ_REVOKE => revoke_write::check(space, subject).map(drop),
            APPS_IDENTITY => crate::apps::check_identity(space, subject).map(drop),
            APPS_START => crate::apps::check_start(space, subject).map(drop),
            other => Err(format!("{other} is not a write this console runs")),
        }
    }

    async fn dispatch<S: Store>(&self, state: &S, d: &Dispatch<'_>) -> Result<Value, Problems> {
        match d.order.subject.to.tool_ref().to_string().as_str() {
            BUCKETS_HYDRATE_START => import_start::dispatch(state, d).await,
            BUCKETS_HYDRATE_TREE => tree_write::dispatch(state, d).await,
            BUCKETS_IMPORT_START => crate::copy::dispatch(state, d).await,
            BUCKETS_EXPORT_START => crate::export::dispatch(state, d).await,
            BUCKETS_EXPORT_STOP => crate::export::dispatch_stop(state, d).await,
            BUCKETS_DEHYDRATE_START => crate::dehydrate::dispatch(state, d).await,
            BUCKETS_DEHYDRATE_STOP => crate::dehydrate::dispatch_stop(state, d).await,
            MEDIA_TRANSCODE_START => crate::transcode::dispatch(state, d).await,
            MEDIA_TRANSCODE_STOP => crate::transcode::dispatch_stop(state, d).await,
            t if MODE_WRITES.contains(&t) => crate::dehydrate::dispatch_mode(state, d).await,
            BUCKETS_READ_GRANT => grant_write::dispatch(state, d).await,
            BUCKETS_READ_REVOKE => revoke_write::dispatch(state, d).await,
            APPS_IDENTITY | APPS_START => crate::apps::dispatch(state, d).await,
            other => Err(Problems::one(Problem::error(
                DISPATCH,
                format!("{other} is not a write this console runs"),
            ))),
        }
    }

    async fn kept<S: Store>(&self, state: &S, order: &Order) -> Result<Option<Value>, String> {
        match order.subject.to.tool_ref().to_string().as_str() {
            BUCKETS_HYDRATE_START => import_start::kept(state, order).await,
            BUCKETS_HYDRATE_TREE => tree_write::kept(state, order).await,
            BUCKETS_IMPORT_START => crate::copy::kept(state, order).await,
            BUCKETS_EXPORT_START | BUCKETS_EXPORT_STOP => crate::export::kept(state, order).await,
            BUCKETS_DEHYDRATE_START | BUCKETS_DEHYDRATE_STOP => {
                crate::dehydrate::kept(state, order).await
            }
            MEDIA_TRANSCODE_START | MEDIA_TRANSCODE_STOP => {
                crate::transcode::kept(state, order).await
            }
            t if MODE_WRITES.contains(&t) => crate::dehydrate::kept(state, order).await,
            BUCKETS_READ_GRANT => grant_write::kept(state, order).await,
            BUCKETS_READ_REVOKE => revoke_write::kept(state, order).await,
            APPS_IDENTITY | APPS_START => crate::apps::kept(state, order).await,
            _ => Ok(None),
        }
    }
}

/// `buckets.hydrate.start`: the approved run recorded for the `Importer` (B4 enqueues it there).
pub mod import_start {
    use super::*;

    /// An approved import as kept at [`run_key`]: what the `Importer` takes. Never a secret:
    /// the source's key is the Worker's, named by the space's selection.
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct Queued {
        pub run: String,
        /// The console's proposal and the approval it ran under.
        pub proposal: String,
        pub approval: String,
        /// The order's idempotency key (`<approval>/<digest>/<index>`).
        pub key: String,
        /// The subject's digest.
        pub subject: String,
        pub job: JobSpec,
        pub budget: RunBudget,
        pub approved_by: String,
        pub approved_ms: i64,
        pub queued_ms: i64,
        /// `queued`, until the `Importer` takes it; then as [`crate::console::imports::Status`]
        /// says.
        pub status: String,
        /// The run's progress as the `Importer` last kept it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub progress: Option<pigeon_kit::machine::Progress>,
        /// Where its time goes, as the `Importer` last kept it beside `progress` (plan.md T0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub timings: Option<pigeon_content_manifest::Timings>,
        /// When the `Importer` last kept this record.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub updated_ms: Option<i64>,
        /// When the owner asked it to stop.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub stop_asked_ms: Option<i64>,
        /// Why it failed, in a line: never a secret.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub error: Option<String>,
        /// For a shard (kept at [`shard_key`] by the `Importer`, plan.md T4): the sharded
        /// run it is of, whose approval admits it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub parent: Option<String>,
        /// For a scan (`job.scan`, plan.md V0): what it has found, as the `Importer` last kept
        /// it beside `progress`. Its top-level prefixes are paths: they stay in this record and
        /// the run's report, and the shared read takes its counts alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub scan: Option<pigeon_content_manifest::Scan>,
    }

    impl Queued {
        /// The shards' run ids of a sharded run; none for a run of one shard.
        pub fn shard_runs(&self) -> Vec<String> {
            let n = self.job.shard_count();
            if n <= 1 || self.parent.is_some() {
                return Vec::new();
            }
            (0..n)
                .map(|i| pigeon_buckets_hydrate::shard_run(&self.run, i))
                .collect()
        }
    }

    /// The job, refused unless it checks and writes to `space`. A shard's job is refused:
    /// shards are made by the `Importer` from an approved sharded run, never approved alone.
    pub fn check(space: &str, subject: &Subject) -> Result<JobSpec, String> {
        let job: JobSpec = subject.change_as().map_err(|p| p.to_string())?;
        job.check()
            .into_result(())
            .map_err(|p| format!("the job: {p}"))?;
        if job.shard.is_some() {
            return Err(
                "the job is one shard of a run: a run is started whole, with shards".into(),
            );
        }
        if job.space != space || !subject.to.is_in(&SpaceRef::local(space)) {
            return Err(format!(
                "the job writes to space {}, not to {space}",
                job.space
            ));
        }
        Ok(job)
    }

    fn answer(q: &Queued) -> Value {
        json!({
            "run": q.run,
            "status": q.status,
            "queued_for": "Importer",
            "kept": run_key(&q.run),
        })
    }

    pub async fn dispatch<S: Store>(state: &S, d: &Dispatch<'_>) -> Result<Value, Problems> {
        let refuse = |m: String| Problems::one(Problem::error(DISPATCH, m));
        let space = d.order.subject.to.space.id.clone();
        let job = check(&space, &d.order.subject).map_err(refuse)?;
        let key = run_key(&job.run);
        if let Some((q, _)) = get_json::<S, Queued>(state, &key).await.map_err(refuse)? {
            if q.key == d.order.key {
                return Ok(answer(&q));
            }
            return Err(refuse(format!(
                "run {} was started before, under approval {}: a run id starts once",
                job.run, q.approval
            )));
        }
        if state.has(&shard_key(&job.run)).await.map_err(refuse)? {
            return Err(refuse(format!(
                "run {} is a shard of another run: a run id starts once",
                job.run
            )));
        }
        let (approved_by, approved_ms) = d.approved();
        let grant = match super::super::grants::grant_of(d.approval) {
            Some((id, _)) => super::super::grants::kept(state, id)
                .await
                .map_err(refuse)?
                .map(|k| k.grant),
            None => None,
        };
        let q = Queued {
            run: job.run.clone(),
            proposal: d.proposal.to_owned(),
            approval: d.approval.id.clone(),
            key: d.order.key.clone(),
            subject: d.order.subject.digest().to_string(),
            budget: RunBudget::of(d.approval, &job, grant.as_ref()),
            job,
            approved_by,
            approved_ms,
            queued_ms: d.now_ms,
            status: "queued".into(),
            progress: None,
            timings: None,
            updated_ms: None,
            stop_asked_ms: None,
            error: None,
            parent: None,
            scan: None,
        };
        put_json(state, &key, &q).await.map_err(refuse)?;
        Ok(answer(&q))
    }

    pub async fn kept<S: Store>(state: &S, order: &Order) -> Result<Option<Value>, String> {
        let Ok(job) = order.subject.change_as::<JobSpec>() else {
            return Ok(None);
        };
        if job.check().into_result(()).is_err() {
            return Ok(None);
        }
        let got = get_json::<S, Queued>(state, &run_key(&job.run)).await?;
        Ok(got
            .filter(|(q, _)| q.key == order.key)
            .map(|(q, _)| answer(&q)))
    }
}

/// `buckets.hydrate.tree`: an approved tree kept for the `Importer`, which writes it a few
/// parts an alarm from the run's manifest parts in the content bucket.
pub mod tree_write {
    use super::*;
    use pigeon_buckets_hydrate::TreeSpec;

    /// An approved tree as kept at [`tree_task_key`]: the `Importer` moves `status` from
    /// `queued` through `running` to `done` or `failed`, and keeps `next` and `parts`.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub struct TreeTask {
        pub run: String,
        pub proposal: String,
        pub approval: String,
        /// The order's idempotency key.
        pub key: String,
        pub approved_by: String,
        pub queued_ms: i64,
        /// `queued`, `running`, `done` or `failed`.
        pub status: String,
        /// The manifest part to read next (the first is 0).
        pub next: u64,
        /// The tree parts written.
        pub parts: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub updated_ms: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub error: Option<String>,
    }

    impl TreeTask {
        /// Whether the `Importer` has it still to write.
        pub fn under_way(&self) -> bool {
            matches!(self.status.as_str(), "queued" | "running")
        }
    }

    /// The run, refused unless it checks and is in `space`.
    pub fn check(space: &str, subject: &Subject) -> Result<TreeSpec, String> {
        let t: TreeSpec = subject.change_as().map_err(|p| p.to_string())?;
        t.check()
            .into_result(())
            .map_err(|p| format!("the tree: {p}"))?;
        if t.space != space || !subject.to.is_in(&SpaceRef::local(space)) {
            return Err(format!("the run is in space {}, not in {space}", t.space));
        }
        Ok(t)
    }

    fn answer(t: &TreeTask) -> Value {
        json!({
            "tree": t.run,
            "status": t.status,
            "queued_for": "Importer",
            "kept": tree_task_key(&t.run),
        })
    }

    /// Keeps the tree for the `Importer`. Once per order; a run's tree is written again only
    /// once the one before it has ended.
    pub async fn dispatch<S: Store>(state: &S, d: &Dispatch<'_>) -> Result<Value, Problems> {
        let refuse = |m: String| Problems::one(Problem::error(DISPATCH, m));
        let space = d.order.subject.to.space.id.clone();
        let t = check(&space, &d.order.subject).map_err(refuse)?;
        let key = tree_task_key(&t.run);
        if let Some((kept, _)) = get_json::<S, TreeTask>(state, &key).await.map_err(refuse)? {
            if kept.key == d.order.key {
                return Ok(answer(&kept));
            }
            if kept.under_way() {
                return Err(refuse(format!(
                    "run {}'s tree is being written, under approval {}",
                    t.run, kept.approval
                )));
            }
        }
        let (approved_by, _) = d.approved();
        let task = TreeTask {
            run: t.run,
            proposal: d.proposal.to_owned(),
            approval: d.approval.id.clone(),
            key: d.order.key.clone(),
            approved_by,
            queued_ms: d.now_ms,
            status: "queued".into(),
            next: 0,
            parts: 0,
            updated_ms: None,
            error: None,
        };
        put_json(state, &key, &task).await.map_err(refuse)?;
        Ok(answer(&task))
    }

    /// How long a tree under way may go unmoved before the executor tells the `Importer`
    /// again (0.21.1): an order lost, or an alarm that never came.
    pub const STALE_MS: i64 = 10 * 60 * 1000;

    /// Every tree kept here, by run.
    pub async fn all<S: Store>(state: &S) -> Result<Vec<TreeTask>, String> {
        let mut out = Vec::new();
        for l in state.list(super::TREES_KEPT).await? {
            if let Some((t, _)) = get_json::<S, TreeTask>(state, &l.key).await? {
                out.push(t);
            }
        }
        out.sort_by(|a, b| a.run.cmp(&b.run));
        Ok(out)
    }

    /// The runs whose trees are under way and have not moved for [`STALE_MS`] at `now_ms`.
    pub fn stale(tasks: &[TreeTask], now_ms: i64) -> Vec<String> {
        tasks
            .iter()
            .filter(|t| t.under_way() && now_ms - t.updated_ms.unwrap_or(t.queued_ms) >= STALE_MS)
            .map(|t| t.run.clone())
            .collect()
    }

    /// A tree as the console's status shows it.
    pub fn summary(t: &TreeTask) -> Value {
        json!({
            "run": t.run,
            "status": t.status,
            "proposal": t.proposal,
            "next": t.next,
            "parts": t.parts,
            "queued_ms": t.queued_ms,
            "updated_ms": t.updated_ms,
            "error": t.error,
        })
    }

    pub async fn kept<S: Store>(state: &S, order: &Order) -> Result<Option<Value>, String> {
        let Ok(t) = order.subject.change_as::<TreeSpec>() else {
            return Ok(None);
        };
        if t.check().into_result(()).is_err() {
            return Ok(None);
        }
        let got = get_json::<S, TreeTask>(state, &tree_task_key(&t.run)).await?;
        Ok(got
            .filter(|(k, _)| k.key == order.key)
            .map(|(k, _)| answer(&k)))
    }
}

/// The orders of a claimed approval, again: each subject under its run's key.
fn orders_of(a: &Record) -> Vec<Order> {
    let Some(run) = &a.run else {
        return Vec::new();
    };
    a.bundle
        .0
        .iter()
        .enumerate()
        .map(|(index, subject)| Order {
            key: format!("{}/{index}", run.key),
            index,
            approval: a.id.clone(),
            subject: subject.clone(),
        })
        .collect()
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// What the runtime carries now, as the approvals' executor reads it: every write the
    /// offer declares, under the default policy.
    pub fn current(&self) -> Current {
        Current::carrying(pigeon_policy::DEFAULT, self.cfg.offer.declarations())
    }

    /// Who approves in place of the owner of this space, as its settings say now: none when
    /// it has a page (the owner approves with their passkey here); for a headless space, its
    /// one approver (plan.md F0). Why there is none that may, when its approvers are not one
    /// owner of a space on another platform.
    pub fn stand_in(&self) -> Result<Option<StandIn>, String> {
        if !self.cfg.headless() {
            return Ok(None);
        }
        let parties: Vec<Party> = self
            .cfg
            .settings
            .approvers
            .iter()
            .filter_map(|a| pigeon_spaces::host::remote_owner(a))
            .map(|(space, platform)| {
                Party::Owner(SpaceRef::remote(platform.to_ascii_lowercase(), space))
            })
            .collect();
        StandIn::new(&SpaceRef::local(&self.cfg.space), &parties)
            .map(Some)
            .map_err(|p| p.to_string())
    }

    /// The owner of this space, as an approver.
    fn owner(&self, person: &str, via: Via) -> Approver {
        let mut a = Approver::owner(person, &SpaceRef::local(&self.cfg.space));
        a.via = via;
        a
    }

    /// A capability write proposed ([`WRITE_PATH`]): checked, filed, its card made, kept.
    pub(super) async fn propose_write(
        &self,
        by: &str,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        self.file_write(by, parse(req.body)?, env).await
    }

    /// A capability write's subject proposed by `by`, from [`WRITE_PATH`] or the console's own
    /// forms (a run restarted, plan.md B5): checked, filed, its card made, kept.
    pub(crate) async fn file_write(
        &self,
        by: &str,
        sub: WriteSubmission,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let subject = sub.subject;
        // A key a grant names acts as that name (`ai-agent:planner`).
        let by = &self.actor(by, env.now_ms).await;
        let refused = |e: String| Reply::error(422, e);
        let tool = subject.to.tool_ref().to_string();
        let current = self.current();
        // 0.21.12: the subjects approved with it (a dehydrate's mode), each checked alike.
        let mut subjects = vec![subject];
        subjects.extend(sub.also);
        for s in &subjects {
            let tool = s.to.tool_ref().to_string();
            if !s.to.is_in(&SpaceRef::local(&self.cfg.space)) {
                return Err(refused(format!(
                    "the subject is for {}, not {}",
                    s.to.space, self.cfg.space
                )));
            }
            if current.write_for(&s.to).is_none() {
                return Err(refused(format!(
                    "{tool} is not a write this runtime carries"
                )));
            }
            if !Runs.runs(&tool) {
                return Err(refused(format!("{tool} is not a write this console runs")));
            }
            Runs.check(&self.cfg.space, s).map_err(refused)?;
        }
        crate::export::admit_write(self.cfg, &tool, &subjects[0]).map_err(refused)?;
        crate::dehydrate::admit_write(self.cfg, &subjects).map_err(refused)?;
        crate::transcode::admit_write(self.cfg, &tool, &subjects[0]).map_err(refused)?;
        self.admit_app(&tool, &subjects[0], env.now_ms)
            .await
            .map_err(refused)?;
        let open = self
            .proposals()
            .await
            .map_err(internal)?
            .iter()
            .filter(|p| p.open(env.now_ms))
            .count();
        if open >= MAX_PENDING {
            return Err(Reply::error(
                429,
                format!("{MAX_PENDING} proposals already wait"),
            ));
        }
        // A read grant's card says what it reads, in words, after what it creates.
        let mut words = super::reads::card_lines(&tool, &subjects[0]);
        words.extend(crate::apps::card_lines(&tool, &subjects[0]));
        let filed = pigeon_approvals::Proposal {
            subjects,
            proposer: by.to_owned(),
            reason: sub.reason,
            lifetime: Lifetime::Draft,
            after: None,
        };
        let stand_in = self.stand_in().map_err(refused)?;
        let mut a = executor::file_through(env, &filed, &current, stand_in.as_ref())
            .map_err(|p| refused(p.to_string()))?;
        let one = match &stand_in {
            Some(s) => s.by.clone(),
            None => Party::Owner(SpaceRef::local(&self.cfg.space)),
        };
        if a.approvers.parties() != [one.clone()] {
            return Err(refused(format!(
                "{tool} asks for {}: only a write {} approves alone is proposed here",
                a.approvers.words(),
                one.words()
            )));
        }
        a.expires_ms = a.expires_ms.min(env.now_ms + PROPOSAL_TTL_MS);
        let card = pigeon_approvals_cards::render(&a, &current, &[], env.now_ms)
            .map_err(|p| refused(p.to_string()))?;
        let (mut kinds, mut lines): (Vec<String>, Vec<String>) =
            card.lines().into_iter().map(|l| (l.kind, l.text)).unzip();
        let at = lines.len().min(2);
        for (i, w) in words.into_iter().enumerate() {
            kinds.insert(at + i, "grant".into());
            lines.insert(at + i, w);
        }
        // A long list (a run's named keys) shows its first items, then a count (0.22.1).
        let (kinds, lines) = fold_lists(kinds, lines);
        let id = hex::encode(env.bytes::<12>("pigeon.console.proposal"));
        let p = Proposal {
            id: id.clone(),
            created_ms: env.now_ms,
            expires_ms: a.expires_ms,
            status: Status::Pending,
            by: by.to_owned(),
            inputs: no_inputs(),
            digest: a.digest.to_string(),
            lines,
            kinds,
            approval_bundle: String::new(),
            notes: Vec::new(),
            approval: None,
            outcome: None,
            write: Some(a),
            git_token: None,
        };
        put_json(self.state, &at::proposal(&id), &p)
            .await
            .map_err(internal)?;
        self.notify(&p);
        Ok(Reply::json(
            200,
            json!({
                "ok": true,
                "id": id,
                "write": tool,
                "digest": p.digest,
                "lines": p.lines,
                "expires_ms": p.expires_ms,
                "card": card,
            }),
        ))
    }

    /// The owner `person` approves write proposal `q` with their passkey: its approval decided
    /// for its digest. Why not, when it is not approved by it.
    pub(super) fn decide_write(
        &self,
        q: &mut Proposal,
        person: &str,
        approve: bool,
        now_ms: i64,
    ) -> Result<(), String> {
        let Some(a) = q.write.as_mut() else {
            return Ok(());
        };
        let via = if approve { Via::Passkey } else { Via::Session };
        let digest = a.digest.to_string();
        a.decide(&self.owner(person, via), approve, &digest, "", now_ms)
            .map_err(|p| p.to_string())?;
        if approve && a.state != State::Approved {
            return Err(format!(
                "it still waits for {}",
                pigeon_policy::ApproverSet::of(a.missing()).words()
            ));
        }
        Ok(())
    }

    /// Runs write proposal `p`, taken (running): its approval checked again and claimed, kept,
    /// then each subject handed to its capability, once; the outcome kept and audited.
    pub(super) async fn run_write(&self, env: &Env, p: Proposal) -> Result<Outcome, String> {
        let now = env.now_ms;
        let mut a = p.write.clone().ok_or("not a write's proposal")?;
        let mut o = Outcome::started(now);
        o.digest = Some(a.digest.to_string());
        let delegated = a.delegated().next().is_some();
        // Under a grant: the grants as kept now, and the grant's limits checked again.
        let current = if delegated {
            self.current_now().await?
        } else {
            self.current()
        };
        let checked = if delegated && a.state == State::Approved && !a.is_held(now) {
            self.recheck(&a, &current, now).await
        } else {
            Ok(())
        };
        // The stand-in as the settings name it now: none that may, and the approver's slot
        // fills nothing.
        let stand_in = self.stand_in().ok().flatten();
        let claimed = match checked {
            Ok(()) => executor::claim_through(&mut a, &current, stand_in.as_ref(), now),
            Err(problems) => {
                if let Some(f) = problems.iter().next() {
                    a.end(
                        State::Denied,
                        f.code.clone(),
                        f.message.clone(),
                        json!(f.data),
                    );
                }
                Err(problems)
            }
        };
        match claimed {
            Err(problems) => {
                o.status = RunStatus::Refused;
                o.reason = Some(problems.to_string());
            }
            Ok(orders) => {
                // Claimed (executed) before anything runs: a run that stops here runs nothing
                // twice.
                let claimed = a.clone();
                update(self.state, &at::proposal(&p.id), |q: &mut Proposal| {
                    q.write = Some(claimed.clone());
                    Ok(true)
                })
                .await?;
                o.status = RunStatus::Applied;
                for order in &orders {
                    let d = Dispatch {
                        proposal: &p.id,
                        approval: &a,
                        order,
                        now_ms: now,
                    };
                    match Runs.dispatch(self.state, &d).await {
                        Ok(v) => {
                            o.log.push(format!("{}: {v}", order.key));
                            if let Some(run) = v["run"].as_str() {
                                o.reason = Some(format!(
                                    "queued for {}: run {run}",
                                    v["queued_for"].as_str().unwrap_or("its host")
                                ));
                                // Its host is told once the alarm is done ([`super::imports`]);
                                // an import is the executor's own, stepped by this alarm.
                                if v["queued_for"] == "Importer" {
                                    self.order(super::imports::Order::Start {
                                        run: run.to_owned(),
                                    });
                                } else if v["queued_for"] == "Exporter" {
                                    self.order(super::imports::Order::Export {
                                        run: run.to_owned(),
                                    });
                                } else if v["queued_for"] == "Dehydrator" {
                                    self.order(super::imports::Order::Dehydrate {
                                        run: run.to_owned(),
                                    });
                                } else if v["queued_for"] == crate::transcode::QUEUED_FOR {
                                    self.order(super::imports::Order::Transcode {
                                        run: run.to_owned(),
                                    });
                                } else {
                                    self.wake_copies.set(true);
                                }
                            }
                            if let Some(run) = v["tree"].as_str() {
                                o.reason = Some(format!("queued for Importer: run {run}'s tree"));
                                self.order(super::imports::Order::Tree {
                                    run: run.to_owned(),
                                });
                            }
                            executor::finish(&mut a, order.index, Ok(&v), now);
                        }
                        Err(problems) => {
                            o.status = RunStatus::Failed;
                            o.reason = Some(problems.to_string());
                            executor::finish(&mut a, order.index, Err(&problems), now);
                            break;
                        }
                    }
                }
            }
        }
        let status = match o.status {
            RunStatus::Applied => Status::Applied,
            RunStatus::Refused => Status::Refused,
            RunStatus::Failed => Status::Failed,
        };
        let (kept, ended) = (o.clone(), a.clone());
        update(self.state, &at::proposal(&p.id), |q: &mut Proposal| {
            q.status = status;
            q.outcome = Some(kept.clone());
            q.write = Some(ended.clone());
            Ok(true)
        })
        .await?;
        self.audit(&p.id, &super::run::run_record(&p, &o, now))
            .await;
        if delegated && let Some(before) = &p.write {
            // Decided for you under a grant: ran, or ended (revoked, expired, refused).
            for r in pigeon_approvals_audit::records(Some(before), &a, now) {
                self.audit(&p.id, &r).await;
            }
        }
        Ok(o)
    }

    /// How write proposal `p`, found running when no run is under way, ended: applied when
    /// every subject was handed on before it stopped, failed otherwise; its approval's run
    /// finished to match.
    pub(super) async fn write_stopped(
        &self,
        p: &Proposal,
        now_ms: i64,
    ) -> Option<(Status, Outcome, Record)> {
        let mut a = p.write.clone()?;
        let orders = orders_of(&a);
        let mut o = Outcome::started(now_ms);
        o.digest = Some(a.digest.to_string());
        let mut all = !orders.is_empty();
        for order in &orders {
            match Runs.kept(self.state, order).await {
                Ok(Some(v)) => {
                    // Its order may have been lost with the run: given again (taking a run
                    // twice takes it once).
                    if let Some(run) = v["run"].as_str()
                        && v["queued_for"] == "Importer"
                    {
                        self.order(super::imports::Order::Start {
                            run: run.to_owned(),
                        });
                    }
                    if let Some(run) = v["run"].as_str()
                        && v["queued_for"] == "Exporter"
                    {
                        self.order(super::imports::Order::Export {
                            run: run.to_owned(),
                        });
                    }
                    if let Some(run) = v["run"].as_str()
                        && v["queued_for"] == crate::transcode::QUEUED_FOR
                    {
                        self.order(super::imports::Order::Transcode {
                            run: run.to_owned(),
                        });
                    }
                    if let Some(run) = v["run"].as_str()
                        && v["queued_for"] == "Dehydrator"
                    {
                        self.order(super::imports::Order::Dehydrate {
                            run: run.to_owned(),
                        });
                    }
                    executor::finish(&mut a, order.index, Ok(&v), now_ms);
                }
                _ => {
                    all = false;
                    let why = Problems::one(Problem::error(
                        DISPATCH,
                        "the run stopped before this subject was handed on",
                    ));
                    executor::finish(&mut a, order.index, Err(&why), now_ms);
                    break;
                }
            }
        }
        let status = if all
            && a.run
                .as_ref()
                .is_some_and(|r| r.status == ApprovalRun::Done)
        {
            o.status = RunStatus::Applied;
            o.reason = Some(
                "the run stopped after it handed every subject on: queued, its outcome not \
                 recorded"
                    .into(),
            );
            Status::Applied
        } else {
            o.reason = Some(
                "the run stopped before it handed its subjects on: nothing ran; propose again"
                    .into(),
            );
            Status::Failed
        };
        Some((status, o, a))
    }
}

/// How many items of one list a card's lines show before they count the rest.
pub const CARD_LIST: usize = pigeon_web_console::host::imports::KEYS_LISTED;

/// A card's lines with each list's field lines (`keys.0 = …`, `keys.1 = …`) past the first
/// [`CARD_LIST`] counted in one line (`keys: 9980 more, 10000 in all`) in their place (0.22.1).
pub fn fold_lists(kinds: Vec<String>, lines: Vec<String>) -> (Vec<String>, Vec<String>) {
    let item = |text: &str| -> Option<(String, usize)> {
        let (path, _) = text.split_once(" = ")?;
        let (list, n) = path.rsplit_once('.')?;
        Some((list.to_owned(), n.parse().ok()?))
    };
    let mut count: std::collections::BTreeMap<String, usize> = Default::default();
    for (k, l) in kinds.iter().zip(&lines) {
        if k == "field"
            && let Some((list, _)) = item(l)
        {
            *count.entry(list).or_default() += 1;
        }
    }
    let mut out = (Vec::new(), Vec::new());
    for (k, l) in kinds.into_iter().zip(lines) {
        match item(&l).filter(|_| k == "field") {
            Some((list, n)) if count.get(&list).is_some_and(|c| *c > CARD_LIST) => {
                let all = count[&list];
                if n < CARD_LIST {
                    out.0.push(k);
                    out.1.push(l);
                } else if n == CARD_LIST {
                    out.0.push(k);
                    out.1
                        .push(format!("{list}: {} more, {all} in all", all - CARD_LIST));
                }
            }
            _ => {
                out.0.push(k);
                out.1.push(l);
            }
        }
    }
    out
}

#[cfg(test)]
mod fold_tests {
    #[test]
    fn a_long_list_shows_its_first_items_then_a_count() {
        let mut kinds = vec!["buckets.hydrate.start".to_owned()];
        let mut lines = vec!["Hydrate".to_owned()];
        for i in 0..25 {
            kinds.push("field".into());
            lines.push(format!("keys.{i} = 2024/{i}.jpg"));
        }
        kinds.push("field".into());
        lines.push("run = r1".into());
        kinds.push("field".into());
        lines.push("limits.max_depth = 3".into());
        let (k, l) = super::fold_lists(kinds, lines);
        assert_eq!(k.len(), l.len());
        assert_eq!(l.len(), 1 + 20 + 1 + 2);
        assert_eq!(l[20], "keys.19 = 2024/19.jpg");
        assert_eq!(l[21], "keys: 5 more, 25 in all");
        assert_eq!(l[22], "run = r1");
        // A short list is shown whole.
        let (_, l) = super::fold_lists(vec!["field".into()], vec!["keys.0 = a".into()]);
        assert_eq!(l, ["keys.0 = a"]);
    }
}
