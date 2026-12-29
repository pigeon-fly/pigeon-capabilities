//! Dehydrating the space (0.21.12): `buckets.dehydrate` runs, each walking the content index
//! the hydrations keep and proving, locking, tombstoning, purging or restoring the file blobs
//! whose bytes are in a locked Backblaze B2 copy, taken by the space's `Importer` object
//! ([`host`]) and each of its machines stepped by an `Importer` object of its own
//! ([`shard_object`]), as the exports' are.
//!
//! - **Started** by the writes `buckets.dehydrate.start` and, but for an inventory,
//!   `content.dehydrate.<mode>` beside it, proposed together (the console's Dehydrate view,
//!   `pigeon dehydrate start`) and approved with the passkey (a purge is destructive: no
//!   delegate approves it). The proposal is refused unless the pair is exactly what the job
//!   makes and the job takes the selection's map and policy
//!   (`transport::dehydrates::{together, admit}`). Once claimed, [`dispatch`] keeps the run at
//!   [`dehydrate_key`], `queued`, and [`dispatch_mode`] notes its mode approved: the
//!   `Importer` takes a run only then.
//! - **Stopped** by the session or a proposer key ([`DEHYDRATE_STOP`], `pigeon dehydrate
//!   stop`), or by an approved `buckets.dehydrate.stop`; **continued** by a new start
//!   ([`DEHYDRATE_RESUME`]).
//! - **Kept** in the console's state bucket: the run ([`Kept`]), each machine's snapshot
//!   ([`state_key`]), report ([`report_key`]) and the run's summary ([`summary_key`]); the mail
//!   references gathered once per run ([`mail_key`]); and, for every blob a dehydrate
//!   tombstoned, a marker at [`dehydrated_key`] the console's reads answer `410` from, or its
//!   lighter copy when asked ([`lighter`], 0.23.4).
//! - **Shown** at `#dehydrate` (`web.console::host::dehydrate`), read as data at
//!   [`DEHYDRATE_STATUS`].

pub mod host;
pub mod index;
pub mod ports;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use pigeon_approvals::executor::Order;
use pigeon_approvals::record::Via;
use pigeon_approvals_audit::{Kind, Record};
use pigeon_buckets_dehydrate::{
    Counts, Ending, Failure, JobSpec, KeptLine, LIST_MAX, Mode, NAME, Report, Resume, RuleTotals,
    StopSpec, new_run,
};
use pigeon_content_dehydrate::{HydrateKeys, Location};
use pigeon_content_renditions::{Outcome, Record as Made, links_prefix, rendition_key};
use pigeon_kit::Env;
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::problem::{Problem, Problems};
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::buckets::Lighter;
use pigeon_runtime_transport::console::WriteSubmission;
use pigeon_runtime_transport::dehydrates::{START, STOP};
use pigeon_web_console::host::dehydrate::{
    self as view, DEHYDRATE_RESTORE, DEHYDRATE_RESUME, DEHYDRATE_START, DEHYDRATE_STATUS,
    DEHYDRATE_STOP, DehydrateAsk, DehydrateDetail, DehydrateForm, DehydrateResumeAsk, DehydrateRow,
    DehydrateStatusAsk, Figures,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::console::writes::{DISPATCH, Dispatch};
use crate::console::{Console, Reply, Req};
use crate::store::{Store, get_json, put_json, update};

pub use pigeon_runtime_transport::dehydrates::{
    START as BUCKETS_DEHYDRATE_START, STOP as BUCKETS_DEHYDRATE_STOP,
};

/// Where the runs are kept, by run id: `<run>.json`.
pub const DEHYDRATES: &str = "_pigeon/console/dehydrates/";
/// Where each machine is kept while it runs.
pub const STATES: &str = "_pigeon/console/dehydrate-states/";
/// Where each machine's report is kept once it ends.
pub const REPORTS: &str = "_pigeon/console/dehydrate-reports/";
/// Where each run's summary is kept once its machines have ended.
pub const SUMMARIES: &str = "_pigeon/console/dehydrate-summaries/";
/// Where the mail references a run gathers are kept, by its (parent) run.
pub const MAIL: &str = "_pigeon/console/dehydrate-mail/";
/// Where a machine's read of a copy in hand is kept between slices.
pub const READS: &str = "_pigeon/console/dehydrate-reads/";
/// Where the blobs a dehydrate tombstoned are marked, by their key: what the reads answer
/// `410` from.
pub const DEHYDRATED: &str = "_pigeon/console/dehydrated/";

/// The console's routes for dehydrates, for a proposer key and the owner's session alike.
pub const ROUTES: &[&str] = &[
    DEHYDRATE_STATUS,
    DEHYDRATE_STOP,
    DEHYDRATE_RESUME,
    DEHYDRATE_START,
    DEHYDRATE_RESTORE,
];

pub fn dehydrate_key(run: &str) -> String {
    format!("{DEHYDRATES}{run}.json")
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

pub fn mail_key(run: &str) -> String {
    format!("{MAIL}{run}.json")
}

pub fn read_key(machine: &str) -> String {
    format!("{READS}{machine}.json")
}

/// The marker of a dehydrated blob at content key `key` (`blobs/sha256/…`).
pub fn dehydrated_key(key: &str) -> String {
    format!("{DEHYDRATED}{key}.json")
}

/// The name of the `Importer` object that steps machine `machine` of a dehydrate:
/// `<space>/dehydrate/<machine>` (an export's is `<space>/export/<machine>`, a hydrate
/// shard's `<space>/<run>`: never the same).
pub fn shard_object(space: &str, machine: &str) -> String {
    format!("{space}/dehydrate/{machine}")
}

/// The run id of a parent or machine is a run id.
pub fn valid_run(run: &str) -> bool {
    pigeon_buckets_export::valid_run(run)
}

/// A blob a dehydrate tombstoned, as marked at [`dehydrated_key`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dehydrated {
    pub sha256: String,
    /// `open` or `purged`.
    pub state: String,
    pub approval: String,
    /// Where its bytes are in B2, once its mark says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    pub at_ms: i64,
}

/// What the reads answer for a dehydrated blob: `410`, with where its bytes are and the
/// lighter copy the space's bucket holds of it, if any ([`lighter`]).
pub fn gone_reply(d: &Dehydrated, lighter: Option<&Lighter>) -> Reply {
    let mut v = json!({
        "ok": false,
        "dehydrated": true,
        "sha256": d.sha256,
        "state": d.state,
        "location": d.location,
        "error": "the blob is dehydrated: its bytes are in a locked Backblaze B2 copy",
    });
    if let Some(l) = lighter {
        v["lighter"] = json!(l);
        v["error"] = json!(
            "the blob is dehydrated: its bytes are in a locked Backblaze B2 copy, and the \
             space's bucket holds a lighter copy of it"
        );
    }
    Reply::json(410, v)
}

/// The lighter copy of the blob `sha256` (at `key`) that `content` holds now, by its records:
/// the newest recipe version's whose copy is there at its size, and by its SHA-256 where the
/// bucket knows one. It is for showing: a purge checks a copy whole itself. A record that does
/// not read is passed over, and logged.
pub async fn lighter<S: Store>(
    content: &S,
    key: &str,
    sha256: &str,
) -> Result<Option<Lighter>, String> {
    let prefix = links_prefix(sha256).map_err(|p| p.to_string())?;
    let mut records = Vec::new();
    for l in content.list(&prefix).await? {
        let Some(g) = content.get(&l.key).await? else {
            continue;
        };
        match Made::read(&l.key, &String::from_utf8_lossy(&g.bytes)) {
            Ok(r) => records.push(r),
            Err(p) => crate::log(&format!("{} not read: {p}", l.key)),
        }
    }
    records.sort_by_key(|r| std::cmp::Reverse(r.recipe.version));
    for r in records {
        let Outcome::Rendered { output, .. } = &r.result else {
            continue;
        };
        let at = rendition_key(&output.sha256).map_err(|p| p.to_string())?;
        let whole = content.sum(&at).await?.is_some_and(|(size, sha)| {
            size == output.size && sha.is_none_or(|s| s == output.sha256)
        });
        if whole {
            return Ok(Some(Lighter {
                of: key.to_owned(),
                original_size: r.source.size,
                key: at,
                sha256: output.sha256.clone(),
                size: output.size,
                mime: output.mime.clone(),
            }));
        }
    }
    Ok(None)
}

/// A stop asked of a run that its host has not done yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    pub want: String,
    pub by: String,
    pub at_ms: i64,
}

/// A run as kept at [`dehydrate_key`]: never a secret.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub run: String,
    pub proposal: String,
    pub approval: String,
    pub key: String,
    pub subject: String,
    pub job: JobSpec,
    pub approved_by: String,
    pub approved_ms: i64,
    pub queued_ms: i64,
    /// `queued`, `running`, `stopping`, then `done`, `stopped` or `failed`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<Asked>,
    /// Its `content.dehydrate.<mode>` write approved and handed on (an inventory needs none).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mode_approved: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub machines: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub apart: bool,
    #[serde(default)]
    pub figures: Counts,
    /// Kept blobs by reason, summed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kept: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What its host noted when it took it (a bucket's default retention too short, in an
    /// inventory).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl Kept {
    pub fn ended(&self) -> bool {
        matches!(self.status.as_str(), "done" | "stopped" | "failed")
    }

    /// Whether the host may take it: its mode's write approved (an inventory's needs none).
    pub fn approved(&self) -> bool {
        self.mode_approved || self.job.mode == Mode::Inventory
    }

    /// Its row in the console's views.
    pub fn row(&self) -> DehydrateRow<'_> {
        DehydrateRow {
            run: &self.run,
            mode: self.job.mode.name(),
            status: &self.status,
            asked: self.asked.as_ref().map(|a| a.want.as_str()),
            dry_run: self.job.dry_run,
            shards: self.job.shard_count(),
            figures: figures(&self.figures, &self.kept),
            approved_by: &self.approved_by,
            queued_ms: self.queued_ms,
            updated_ms: self.updated_ms,
            ends_ms: self.ends_ms,
            error: self.error.as_deref(),
        }
    }
}

/// The view's figures of `c` and `kept`.
pub fn figures(c: &Counts, kept: &BTreeMap<String, u64>) -> Figures {
    let counts = match serde_json::to_value(c) {
        Ok(Value::Object(o)) => o
            .into_iter()
            .filter_map(|(k, v)| v.as_u64().filter(|n| *n > 0).map(|n| (k, n)))
            .collect(),
        _ => Vec::new(),
    };
    Figures {
        counts,
        kept: kept.iter().map(|(k, n)| (k.clone(), *n)).collect(),
        failed: c.failed,
        throttled: c.throttled,
        throttle_ms: c.throttle_ms,
    }
}

/// Adds `b`'s counts to `a`'s, field by field (every count is a number).
pub fn add_counts(a: &mut Counts, b: &Counts) {
    let (Ok(Value::Object(mut x)), Ok(Value::Object(y))) =
        (serde_json::to_value(&*a), serde_json::to_value(b))
    else {
        return;
    };
    for (k, v) in y {
        let n = v.as_u64().unwrap_or(0) + x.get(&k).and_then(Value::as_u64).unwrap_or(0);
        x.insert(k, json!(n));
    }
    if let Ok(c) = serde_json::from_value(Value::Object(x)) {
        *a = c;
    }
}

/// The kept reasons of `r`, by name.
pub fn kept_of(r: &Report) -> BTreeMap<String, u64> {
    r.kept
        .iter()
        .map(|(why, n)| {
            let name = serde_json::to_value(why)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("{why:?}"));
            (name, *n)
        })
        .collect()
}

/// One machine's ending, and the last SHA-256 it decided.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShardEnd {
    pub run: String,
    pub ending: Ending,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// A run's machines' reports together, kept at [`summary_key`] once all have ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub run: String,
    pub mode: Mode,
    pub ending: Ending,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    pub counts: Counts,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kept: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<RuleTotals>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_list: Vec<KeptLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<Failure>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hydrate: Vec<HydrateKeys>,
    pub shards: Vec<ShardEnd>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub problems: Problems,
}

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
pub fn summarize(run: &str, mode: Mode, reports: &[Report]) -> Summary {
    let mut s = Summary {
        run: run.to_owned(),
        mode,
        ending: ending_of(&reports.iter().map(|r| r.ending).collect::<Vec<_>>()),
        dry_run: reports.iter().any(|r| r.dry_run),
        counts: Counts::default(),
        kept: BTreeMap::new(),
        rules: Vec::new(),
        kept_list: Vec::new(),
        failures: Vec::new(),
        hydrate: Vec::new(),
        shards: Vec::new(),
        notes: Vec::new(),
        problems: Problems::new(),
    };
    for r in reports {
        add_counts(&mut s.counts, &r.counts);
        for (k, n) in kept_of(r) {
            *s.kept.entry(k).or_default() += n;
        }
        for t in &r.rules {
            match s.rules.iter_mut().find(|x| x.rule == t.rule) {
                Some(x) => {
                    x.blobs += t.blobs;
                    x.bytes += t.bytes;
                    x.found += t.found;
                    x.missing += t.missing;
                    x.candidates += t.candidates;
                    x.candidate_bytes += t.candidate_bytes;
                    x.dehydratable += t.dehydratable;
                    x.dehydratable_bytes += t.dehydratable_bytes;
                }
                None => s.rules.push(t.clone()),
            }
        }
        let room = |n: usize| LIST_MAX.saturating_sub(n);
        s.kept_list
            .extend(r.kept_list.iter().take(room(s.kept_list.len())).cloned());
        s.failures
            .extend(r.failures.iter().take(room(s.failures.len())).cloned());
        for h in &r.hydrate {
            match s
                .hydrate
                .iter_mut()
                .find(|x| x.account == h.account && x.bucket == h.bucket)
            {
                Some(x) => x.keys.extend(h.keys.iter().cloned()),
                None => s.hydrate.push(h.clone()),
            }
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
    for h in &mut s.hydrate {
        h.keys.sort();
        h.keys.dedup();
    }
    s
}

/// What a run's view shows of its summary.
pub fn detail(k: &Kept, s: &Summary) -> DehydrateDetail {
    let reason = |l: &KeptLine| {
        let why = serde_json::to_value(l.reason)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        if l.detail.is_empty() {
            why
        } else {
            format!("{why}: {}", l.detail)
        }
    };
    DehydrateDetail {
        kept: s
            .kept_list
            .iter()
            .take(view::LINES_LISTED)
            .map(|l| (l.sha256.clone(), reason(l)))
            .collect(),
        failures: s
            .failures
            .iter()
            .take(view::LINES_LISTED)
            .map(|f| (f.sha256.clone(), f.reason.clone()))
            .collect(),
        rules: s
            .rules
            .iter()
            .map(|t| {
                let rule = k
                    .job
                    .sources
                    .rules
                    .get(t.rule)
                    .map(|r| {
                        format!(
                            "{}/{}{} -> {}/{}{}",
                            r.from_account,
                            r.from_bucket,
                            if r.from_prefix.is_empty() {
                                String::new()
                            } else {
                                format!("/{}", r.from_prefix)
                            },
                            r.to.bucket,
                            r.to.prefix,
                            ""
                        )
                    })
                    .or_else(|| {
                        let to = k.job.sources.exported.as_ref()?;
                        Some(format!("its own key -> {}/{}", to.bucket, to.prefix))
                    })
                    .unwrap_or_else(|| format!("rule {}", t.rule));
                (
                    rule,
                    format!(
                        "{} blobs ({} bytes): {} found, {} missing, {} candidates, {} dehydratable",
                        t.blobs, t.bytes, t.found, t.missing, t.candidates, t.dehydratable
                    ),
                )
            })
            .collect(),
        hydrate: s
            .hydrate
            .iter()
            .map(|h| (h.account.clone(), h.bucket.clone(), h.keys.len()))
            .collect(),
        after: s
            .shards
            .iter()
            .map(|e| (e.run.clone(), e.after.clone()))
            .collect(),
        next: (s.ending == Ending::Done && s.counts.failed == 0)
            .then(|| view::next_mode(k.job.mode.name(), s.dry_run).map(str::to_owned))
            .flatten(),
        notes: k.notes.iter().chain(&s.notes).cloned().collect(),
        problems: s.problems.iter().map(|p| p.to_string()).collect(),
    }
}

/// The continuation of stopped run `k`: its job again under a new run id, each shard after
/// the last SHA-256 it decided.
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
    job.run = new_run(env, &job.space);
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

/// `buckets.dehydrate.start`'s job, refused unless it checks, is this space's and whole.
pub fn check(space: &str, subject: &Subject) -> Result<JobSpec, String> {
    pigeon_runtime_transport::dehydrates::job_of(space, subject)
}

/// `content.dehydrate.<mode>`'s change, refused unless it is this space's.
pub fn check_mode(space: &str, subject: &Subject) -> Result<(), String> {
    pigeon_runtime_transport::dehydrates::change_of(space, subject).map(drop)
}

/// `buckets.dehydrate.stop`'s run, refused unless it checks and is this space's.
pub fn check_stop(space: &str, subject: &Subject) -> Result<StopSpec, String> {
    pigeon_runtime_transport::dehydrates::stop_of(space, subject)
}

fn answer(k: &Kept) -> Value {
    json!({
        "run": k.run,
        "status": k.status,
        "queued_for": "Dehydrator",
        "kept": dehydrate_key(&k.run),
    })
}

/// Keeps an approved start for the `Importer`, once: handed on again, it answers as before.
pub async fn dispatch<S: Store>(state: &S, d: &Dispatch<'_>) -> Result<Value, Problems> {
    let refuse = |m: String| Problems::one(Problem::error(DISPATCH, m));
    let space = d.order.subject.to.space.id.clone();
    let job = check(&space, &d.order.subject).map_err(refuse)?;
    let key = dehydrate_key(&job.run);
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
        mode_approved: false,
        machines: Vec::new(),
        apart: false,
        figures: Counts::default(),
        kept: BTreeMap::new(),
        started_ms: None,
        ends_ms: None,
        updated_ms: None,
        wake_ms: Some(d.now_ms),
        error: None,
        notes: Vec::new(),
    };
    put_json(state, &key, &k).await.map_err(refuse)?;
    Ok(answer(&k))
}

/// An approved `content.dehydrate.<mode>`: its run's mode noted approved, once the start
/// beside it was kept under the same approval and its job is the change's.
pub async fn dispatch_mode<S: Store>(state: &S, d: &Dispatch<'_>) -> Result<Value, Problems> {
    let refuse = |m: String| Problems::one(Problem::error(DISPATCH, m));
    let space = d.order.subject.to.space.id.clone();
    let c = pigeon_runtime_transport::dehydrates::change_of(&space, &d.order.subject)
        .map_err(refuse)?;
    let mut wrong = None;
    let k = update(state, &dehydrate_key(&c.run), |k: &mut Kept| {
        wrong = None;
        if k.approval != d.approval.id {
            wrong = Some(format!(
                "run {} was approved under {}, not {}",
                k.run, k.approval, d.approval.id
            ));
            return Ok(false);
        }
        let j = &k.job;
        if j.mode.name() != c.mode
            || j.sources != c.sources
            || j.policy != c.policy
            || j.only != c.only
        {
            wrong = Some(format!("run {}'s job is not the write's change", k.run));
            return Ok(false);
        }
        if k.mode_approved {
            return Ok(false);
        }
        k.mode_approved = true;
        Ok(true)
    })
    .await
    .map_err(refuse)?
    .ok_or_else(|| refuse(format!("no dehydrate {} is kept here", c.run)))?;
    if let Some(w) = wrong {
        return Err(refuse(w));
    }
    let mut v = answer(&k);
    v["mode"] = json!(c.mode);
    Ok(v)
}

/// An approved `buckets.dehydrate.stop`: the stop kept on the run for the `Importer`.
pub async fn dispatch_stop<S: Store>(state: &S, d: &Dispatch<'_>) -> Result<Value, Problems> {
    let refuse = |m: String| Problems::one(Problem::error(DISPATCH, m));
    let space = d.order.subject.to.space.id.clone();
    let s = check_stop(&space, &d.order.subject).map_err(refuse)?;
    let (by, _) = d.approved();
    let k = update(state, &dehydrate_key(&s.run), |k: &mut Kept| {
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
    .ok_or_else(|| refuse(format!("no dehydrate {} is kept here", s.run)))?;
    Ok(answer(&k))
}

/// What was kept for `order` when it was handed on; none when it never was.
pub async fn kept<S: Store>(state: &S, order: &Order) -> Result<Option<Value>, String> {
    let tool = order.subject.to.tool_ref().to_string();
    if tool == STOP {
        let Ok(s) = order.subject.change_as::<StopSpec>() else {
            return Ok(None);
        };
        let got = get_json::<S, Kept>(state, &dehydrate_key(&s.run)).await?;
        return Ok(got
            .filter(|(k, _)| k.asked.is_some() || k.ended())
            .map(|(k, _)| answer(&k)));
    }
    if tool != START {
        let space = order.subject.to.space.id.clone();
        let Ok(c) = pigeon_runtime_transport::dehydrates::change_of(&space, &order.subject) else {
            return Ok(None);
        };
        let got = get_json::<S, Kept>(state, &dehydrate_key(&c.run)).await?;
        return Ok(got
            .filter(|(k, _)| k.mode_approved)
            .map(|(k, _)| answer(&k)));
    }
    let Ok(job) = order.subject.change_as::<JobSpec>() else {
        return Ok(None);
    };
    let got = get_json::<S, Kept>(state, &dehydrate_key(&job.run)).await?;
    Ok(got
        .filter(|(k, _)| k.key == order.key)
        .map(|(k, _)| answer(&k)))
}

/// Every run kept in `state`, newest first.
pub async fn kept_all<S: Store>(state: &S) -> Result<Vec<Kept>, String> {
    let mut out = Vec::new();
    for l in state.list(DEHYDRATES).await? {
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

/// The marker of the content blob at `key`, when a dehydrate tombstoned it and it is not
/// restored: what a read of it answers `410` from. None for any other key.
pub async fn dehydrated<S: Store>(state: &S, key: &str) -> Result<Option<Dehydrated>, String> {
    if pigeon_content::blob_sha256(key).is_err() {
        return Ok(None);
    }
    Ok(get_json::<S, Dehydrated>(state, &dehydrated_key(key))
        .await?
        .map(|(d, _)| d))
}

/// The content keys under `prefix` a dehydrate marked, for a listing's badge (a prefix
/// within one `blobs/sha256/<2>/`; none for a wider one).
pub async fn dehydrated_under<S: Store>(
    state: &S,
    prefix: &str,
) -> Result<std::collections::BTreeSet<String>, String> {
    // Only a listing within one `blobs/sha256/<2>/` is badged: one listing of its markers,
    // never every marker of the space.
    if !prefix.starts_with(pigeon_content::BLOBS) || prefix.len() < pigeon_content::BLOBS.len() + 3
    {
        return Ok(Default::default());
    }
    Ok(state
        .list(&format!("{DEHYDRATED}{prefix}"))
        .await?
        .into_iter()
        .filter_map(|l| {
            l.key
                .strip_prefix(DEHYDRATED)
                .and_then(|k| k.strip_suffix(".json"))
                .map(str::to_owned)
        })
        .collect())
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
        format!("dehydrate {} stopped by {person}", k.run),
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
    pub async fn dehydrates_kept(&self) -> Result<Vec<Kept>, String> {
        kept_all(self.state).await
    }

    /// Whether a run is queued, running or stopping: the executor keeps the `Importer` awake.
    pub async fn dehydrates_under_way(&self) -> bool {
        self.dehydrates_kept()
            .await
            .is_ok_and(|k| k.iter().any(|k| view::under_way(&k.status)))
    }

    async fn dehydrate(&self, run: &str) -> Result<Kept, Reply> {
        bad_run(run)?;
        get_json::<S, Kept>(self.state, &dehydrate_key(run))
            .await
            .map_err(internal)?
            .map(|(k, _)| k)
            .ok_or_else(|| Reply::error(404, format!("no dehydrate {run} is kept here")))
    }

    async fn dehydrate_summary(&self, run: &str) -> Result<Option<Summary>, Reply> {
        Ok(get_json::<S, Summary>(self.state, &summary_key(run))
            .await
            .map_err(internal)?
            .map(|(s, _)| s))
    }

    fn why_no_dehydrate(&self) -> Option<String> {
        pigeon_runtime_transport::dehydrates::selection(&self.cfg.record).err()
    }

    /// The Dehydrate view (`DEHYDRATES_VIEW`): the newest runs and the start form.
    pub async fn dehydrates_view(&self) -> Result<Reply, Reply> {
        let kept = self.dehydrates_kept().await.map_err(internal)?;
        let rows: Vec<DehydrateRow<'_>> = kept
            .iter()
            .take(view::DEHYDRATES_SHOWN)
            .map(Kept::row)
            .collect();
        Ok(view::dehydrates_view(
            &rows,
            self.why_no_dehydrate().as_deref(),
        ))
    }

    /// One run's view: its record, and its summary once it ended.
    pub async fn dehydrate_view(&self, req: &Req<'_>, now_ms: i64) -> Result<Reply, Reply> {
        let run = view::run_query(req.path).ok_or_else(|| Reply::error(404, "no such run"))?;
        let k = self.dehydrate(run).await?;
        let d = self
            .dehydrate_summary(run)
            .await?
            .as_ref()
            .map(|s| detail(&k, s))
            .unwrap_or_default();
        Ok(view::dehydrate_view(&k.row(), &d, now_ms))
    }

    /// `pigeon dehydrate` and the view's buttons, as `by` (the owner, or a proposer key's
    /// name).
    pub async fn dehydrate_route(
        &self,
        by: &str,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        match req.bare() {
            DEHYDRATE_STATUS => self.dehydrate_status(req).await,
            DEHYDRATE_STOP => self.dehydrate_stop(req, by, Via::Session, env).await,
            DEHYDRATE_RESUME => self.dehydrate_resume(req, by, env).await,
            DEHYDRATE_START => self.dehydrate_start(req, by, env).await,
            DEHYDRATE_RESTORE => self.dehydrate_restore(req, by, env).await,
            _ => Err(Reply::error(404, "no such route")),
        }
    }

    /// The runs as data, or one with its summary and each machine's report.
    async fn dehydrate_status(&self, req: &Req<'_>) -> Result<Reply, Reply> {
        let ask: DehydrateStatusAsk = if req.body.is_empty() {
            DehydrateStatusAsk::default()
        } else {
            Reply::parse(req.body)?
        };
        let Some(run) = ask.run else {
            let kept = self.dehydrates_kept().await.map_err(internal)?;
            let runs: Vec<&Kept> = kept.iter().take(view::DEHYDRATES_SHOWN).collect();
            return Ok(Reply::json(200, json!({"ok": true, "runs": runs})));
        };
        let k = self.dehydrate(&run).await?;
        let summary = self.dehydrate_summary(&run).await?;
        let mut shards = Vec::new();
        for m in &k.machines {
            let report = get_json::<S, Report>(self.state, &report_key(m))
                .await
                .map_err(internal)?
                .map(|(r, _)| r);
            let held = get_json::<S, host::Held>(self.state, &state_key(m))
                .await
                .map_err(internal)?
                .map(|(h, _)| h);
            let counts = match (&report, &held) {
                (Some(r), _) => Some(r.counts.clone()),
                (None, Some(h)) => {
                    use pigeon_kit::machine::Machine as _;
                    pigeon_buckets_dehydrate::Dehydrate::load(h.machine.clone())
                        .ok()
                        .map(|m| m.counts)
                }
                (None, None) => None,
            };
            shards.push(json!({
                "machine": m,
                "object": if k.apart { shard_object(&self.cfg.space, m) } else { self.cfg.space.clone() },
                "ending": report.as_ref().map(|r| ending_word(r.ending)),
                "wake_ms": held.as_ref().filter(|h| !h.ended).and_then(|h| h.wake_ms),
                "counts": counts,
            }));
        }
        Ok(Reply::json(
            200,
            json!({ "ok": true, "run": k, "summary": summary, "shards": shards }),
        ))
    }

    /// Asks run `{run}` to stop, for `person`: kept on the run, the `Importer` woken; audited
    /// once.
    pub async fn dehydrate_stop(
        &self,
        req: &Req<'_>,
        person: &str,
        via: Via,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let ask: DehydrateAsk = Reply::parse(req.body)?;
        bad_run(&ask.run)?;
        let (mut asked, mut refused) = (false, None);
        let kept = update(self.state, &dehydrate_key(&ask.run), |k: &mut Kept| {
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
        .ok_or_else(|| Reply::error(404, format!("no dehydrate {} is kept here", ask.run)))?;
        if let Some(status) = refused {
            return Err(Reply::error(
                409,
                format!("dehydrate {} is {status}: it cannot stop", ask.run),
            ));
        }
        self.order(crate::console::imports::Order::Dehydrate {
            run: kept.run.clone(),
        });
        if asked {
            self.audit(
                &format!("dehydrate-{}-stop-{}", kept.run, env.now_ms),
                &stop_record(&self.cfg.space, &kept, person, via, env.now_ms),
            )
            .await;
        }
        Ok(Reply::json(
            200,
            json!({"ok": true, "run": kept.run, "status": kept.status, "asked": "stop"}),
        ))
    }

    /// Files `job`'s subjects as one proposal, for `by`.
    async fn file_dehydrate(
        &self,
        by: &str,
        job: &JobSpec,
        reason: String,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let mut subjects = pigeon_runtime_transport::dehydrates::start_subjects(job)
            .map_err(|e| Reply::error(422, e))?
            .into_iter();
        let subject = subjects
            .next()
            .ok_or_else(|| Reply::error(422, "the job makes no subject"))?;
        let r = self
            .file_write(
                by,
                WriteSubmission {
                    subject,
                    reason,
                    also: subjects.collect(),
                },
                env,
            )
            .await?;
        Ok(with_run(r, &job.run))
    }

    /// Proposes, as `by`, a start the form describes: its mode, the selection's map and policy.
    pub async fn dehydrate_start(
        &self,
        req: &Req<'_>,
        by: &str,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let f: DehydrateForm = Reply::parse(req.body)?;
        let job = pigeon_runtime_transport::dehydrates::start_job(
            &self.cfg.record,
            &self.cfg.settings,
            &f,
            env,
        )
        .map_err(|e| Reply::error(422, e))?;
        let reason = if f.reason.trim().is_empty() {
            format!(
                "{} the space's blobs",
                match job.mode {
                    Mode::Inventory => "inventory",
                    Mode::Verify => "verify the B2 copies of",
                    Mode::Lock => "lock the B2 copies of",
                    Mode::Tombstone => "tombstone",
                    Mode::Purge => "purge",
                    Mode::Restore => "restore",
                    Mode::Shorten => "shorten the grace of",
                }
            )
        } else {
            f.reason.clone()
        };
        self.file_dehydrate(by, &job, reason, env).await
    }

    /// Proposes, as `by`, the continuation of stopped run `{run}`.
    pub async fn dehydrate_resume(
        &self,
        req: &Req<'_>,
        by: &str,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let ask: DehydrateResumeAsk = Reply::parse(req.body)?;
        let k = self.dehydrate(&ask.run).await?;
        if !view::may_resume(&k.status) {
            return Err(Reply::error(
                409,
                format!(
                    "dehydrate {} is {}: only a stopped run is continued",
                    k.run, k.status
                ),
            ));
        }
        let summary = self.dehydrate_summary(&k.run).await?.ok_or_else(|| {
            Reply::error(
                409,
                format!("dehydrate {} has no summary to go on from", k.run),
            )
        })?;
        let job =
            continuation(&k, &summary, ask.max_minutes, env).map_err(|e| Reply::error(409, e))?;
        let reason = if ask.reason.trim().is_empty() {
            format!("continue dehydrate {}", k.run)
        } else {
            ask.reason.clone()
        };
        self.file_dehydrate(by, &job, reason, env).await
    }

    /// Proposes, as `by`, the `buckets.hydrate` runs restore run `{run}`'s report asks for:
    /// one per B2 bucket, reading exactly its keys back. A bucket the space's hydrate
    /// selection does not read is answered with what to add.
    pub async fn dehydrate_restore(
        &self,
        req: &Req<'_>,
        by: &str,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let ask: DehydrateAsk = Reply::parse(req.body)?;
        let k = self.dehydrate(&ask.run).await?;
        let summary = self
            .dehydrate_summary(&k.run)
            .await?
            .ok_or_else(|| Reply::error(409, format!("dehydrate {} has not ended", k.run)))?;
        if summary.hydrate.is_empty() {
            return Err(Reply::error(
                409,
                format!("dehydrate {} lists no B2 keys to read back", k.run),
            ));
        }
        let mut proposals = Vec::new();
        let mut refused = Vec::new();
        for h in &summary.hydrate {
            let job = match pigeon_runtime_transport::dehydrates::restore_job(
                &self.cfg.record,
                &self.cfg.settings,
                &self.cfg.account,
                h,
                env,
            ) {
                Ok(j) => j,
                Err(e) => {
                    refused.push(e);
                    continue;
                }
            };
            let subject = pigeon_runtime_transport::imports::start_subject(&job)
                .map_err(|e| Reply::error(422, e))?;
            let reason = if ask.reason.trim().is_empty() {
                format!(
                    "read {} purged blobs back from {} for dehydrate {}",
                    h.keys.len(),
                    h.bucket,
                    k.run
                )
            } else {
                ask.reason.clone()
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
                .await
            {
                Ok(Reply::Json { body, .. }) => proposals.push(json!({
                    "id": body["id"], "run": job.run, "bucket": h.bucket, "keys": h.keys.len(),
                })),
                Ok(_) => {}
                Err(Reply::Json { body, .. }) => {
                    refused.push(body["error"].as_str().unwrap_or("refused").to_owned());
                }
                Err(e) => return Err(e),
            }
        }
        if proposals.is_empty() {
            return Err(Reply::error(422, refused.join("; ")));
        }
        Ok(Reply::json(
            200,
            json!({"ok": true, "run": k.run, "proposals": proposals, "refused": refused}),
        ))
    }
}

/// A capability write's proposal of `subjects` checked against the space as it is: a
/// dehydrate's start beside exactly its mode's write, its job the selection's.
pub fn admit_write(cfg: &crate::console::Config, subjects: &[Subject]) -> Result<(), String> {
    pigeon_runtime_transport::dehydrates::together(&cfg.space, subjects)?;
    let Some(first) = subjects.first() else {
        return Ok(());
    };
    if first.to.tool_ref().to_string() != START {
        return Ok(());
    }
    let job = check(&cfg.space, first)?;
    pigeon_runtime_transport::dehydrates::admit(&cfg.record, &cfg.settings, &job)
}
