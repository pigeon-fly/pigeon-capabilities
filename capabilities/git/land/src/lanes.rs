//! Deploy lanes, one per Worker. Pure.
//!
//! Each Worker has a lane that runs at most one deploy at a time; lanes run in parallel, at most
//! [`MAX_PARALLEL_DEPLOYS`] deploys at once (Cloudflare's API rate limit). A lane
//! deploys the newest merged commit that affects its Worker ("deploy latest") and so carries
//! every older merged landing for that Worker: main moves forward only, and landings merge one
//! at a time with strictly increasing `merged_at`, so a deploy at the commit merged at `covers`
//! holds every landing merged at or before it.
//!
//! A landing that affects core and is `ordered` (it changed a path in the map's `core_first`,
//! such as the contract between the Workers) deploys core first: no other lane deploys a commit
//! at or after such a landing's merge until core has deployed one that covers it. Then the other
//! lanes run in parallel. Any other landing's lanes, core's included, run in parallel at once.
//!
//! A landing that changed the deploy proxy's allowlist (the map's `proxy_first` paths) is `proxy_first`:
//! no other lane, core's included, deploys a commit at or after it until the proxy has deployed
//! it or its deploy has failed. If it is also `ordered`, core goes first, then the proxy.
//!
//! A landing is landed once every Worker it affects has deployed a commit at or after its merge.
//! It is deploy_failed once an incident (a lane's deploy that failed, attributed by
//! the host's bisect) finds it the cause, or finds its commit holds the cause, or cannot isolate the
//! cause; error once a lane's deploy carrying it could not be run on the gateway's side. A
//! failed deploy outside an incident (one an older Lander recorded) fails what it carried.

use serde::{Deserialize, Serialize};

use crate::state::Seen;
use crate::workers::PROXY as PROXY_WORKER;

/// A live landing in main, waiting for its deploys: `merged` or `deploying`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Merged {
    pub id: String,
    /// When it reached main; strictly increasing in main's order.
    pub merged_at: i64,
    /// Its commit on main.
    pub commit: String,
    /// The Workers it affects, by name.
    pub workers: Vec<String>,
    /// Whether the other lanes wait for core to deploy it first.
    #[serde(default)]
    pub ordered: bool,
    /// Whether no lane deploys it before the proxy has (it changed the deploy proxy's allowlist).
    #[serde(default)]
    pub proxy_first: bool,
}

/// Bit of `landings.ordered`: core deploys first.
pub const ORDER_CORE_FIRST: i64 = 1;

/// Bit of `landings.ordered`: the proxy deploys first.
pub const ORDER_PROXY_FIRST: i64 = 2;

/// How a lane's deploy stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeployState {
    Running,
    Succeeded,
    /// Its CI job ended without passing.
    Failed,
    /// The gateway could not run it.
    Error,
}

impl DeployState {
    pub fn name(self) -> &'static str {
        match self {
            DeployState::Running => "running",
            DeployState::Succeeded => "succeeded",
            DeployState::Failed => "failed",
            DeployState::Error => "error",
        }
    }

    pub fn named(s: &str) -> Option<DeployState> {
        [
            DeployState::Running,
            DeployState::Succeeded,
            DeployState::Failed,
            DeployState::Error,
        ]
        .into_iter()
        .find(|d| d.name() == s)
    }
}

/// One deploy of one Worker, as the lanes need it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deploy {
    pub worker: String,
    /// The `merged_at` of the landing whose commit it deploys: it carries every landing merged
    /// at or before.
    pub covers: i64,
    pub state: DeployState,
    /// Part of an incident (the host's bisect): the deploy whose failure opened it, or one of its
    /// rollback, bisect or restore deploys. Its failure is the incident's to judge, so it fails
    /// no landing by itself; a success covers as any other.
    #[serde(default)]
    pub incident: bool,
}

/// A deploy a lane starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Start {
    pub worker: String,
    /// The landing whose commit it deploys: the newest the lane may deploy.
    pub landing: String,
    pub commit: String,
    pub covers: i64,
    /// The landings it carries, oldest first, the target last.
    pub carries: Vec<String>,
}

/// Whether `worker` has deployed a commit at or after `merged_at`.
pub fn covered(deploys: &[Deploy], worker: &str, merged_at: i64) -> bool {
    deploys
        .iter()
        .any(|d| d.worker == worker && d.state == DeployState::Succeeded && d.covers >= merged_at)
}

/// The deploy for `worker` that carried a landing merged at `merged_at` and did not pass, if
/// one did and the Worker never deployed the landing otherwise.
fn failed_for(deploys: &[Deploy], worker: &str, merged_at: i64) -> Option<DeployState> {
    if covered(deploys, worker, merged_at) {
        return None;
    }
    deploys
        .iter()
        .filter(|d| d.worker == worker && d.covers >= merged_at && !d.incident)
        .map(|d| d.state)
        .find(|s| matches!(s, DeployState::Failed | DeployState::Error))
}

/// What a live merged landing has come to, as the move its state takes: `JobEnded { passed:
/// true }` once every Worker it affects deployed it, `JobEnded { passed: false }` once a deploy
/// that carried it failed, `Failed` once one could not be run; `None` while it waits.
pub fn outcome(landing: &Merged, deploys: &[Deploy]) -> Option<Seen> {
    let mut all = true;
    for w in &landing.workers {
        match failed_for(deploys, w, landing.merged_at) {
            Some(DeployState::Error) => return Some(Seen::Failed),
            Some(_) => return Some(Seen::JobEnded { passed: false }),
            None => {}
        }
        all &= covered(deploys, w, landing.merged_at);
    }
    all.then_some(Seen::JobEnded { passed: true })
}

/// At most this many deploys run at once, across every lane, rollbacks included. Each deploy
/// makes the same Cloudflare API calls at its start, and the account's API rate limit (10429)
/// refused them when every lane started together; a lane waits for a free slot instead.
pub const MAX_PARALLEL_DEPLOYS: usize = 2;

/// The deploys the lanes start next, given the live merged landings (any order) and every
/// deploy so far; `core` names the Worker that deploys first. A lane with a running deploy, or
/// `held` by an open incident, starts nothing, and no more start than leave at most
/// [`MAX_PARALLEL_DEPLOYS`] running. Core first, then the other lanes by name.
pub fn starts(core: &str, landings: &[Merged], deploys: &[Deploy], held: &[&str]) -> Vec<Start> {
    let running = deploys
        .iter()
        .filter(|d| d.state == DeployState::Running)
        .count();
    let mut slots = MAX_PARALLEL_DEPLOYS.saturating_sub(running);
    let mut sorted: Vec<&Merged> = landings.iter().collect();
    sorted.sort_by_key(|l| l.merged_at);
    // Still waiting for `w`: affects it, not deployed by it, and no deploy of it failed for it.
    let waits = |l: &Merged, w: &str| -> bool {
        l.workers.iter().any(|x| x == w)
            && !covered(deploys, w, l.merged_at)
            && failed_for(deploys, w, l.merged_at).is_none()
    };
    let mut lanes: Vec<&str> = sorted
        .iter()
        .flat_map(|l| l.workers.iter().map(String::as_str))
        .collect();
    lanes.sort_by_key(|w| (*w != core, *w));
    lanes.dedup();
    let mut out = Vec::new();
    for w in lanes {
        if slots == 0 {
            break;
        }
        let busy = deploys
            .iter()
            .any(|d| d.worker == w && d.state == DeployState::Running);
        if busy || held.contains(&w) {
            continue;
        }
        // Another lane deploys nothing at or after an ordered landing core has still to deploy.
        let core_block = if w == core {
            i64::MAX
        } else {
            sorted
                .iter()
                .filter(|l| waits(l, w) && l.ordered && l.workers.iter().any(|x| x == core))
                .filter(|l| !covered(deploys, core, l.merged_at))
                .map(|l| l.merged_at)
                .min()
                .unwrap_or(i64::MAX)
        };
        // Nor does a lane but the proxy's deploy at or after a proxy-first landing the proxy has
        // still to deploy and has not failed. Core goes first for one that is also core first.
        let proxy_block = if w == PROXY_WORKER {
            i64::MAX
        } else {
            sorted
                .iter()
                .filter(|l| l.proxy_first && l.workers.iter().any(|x| x == PROXY_WORKER))
                .filter(|l| w != core || !l.ordered)
                .filter(|l| {
                    !covered(deploys, PROXY_WORKER, l.merged_at)
                        && failed_for(deploys, PROXY_WORKER, l.merged_at).is_none()
                })
                .map(|l| l.merged_at)
                .min()
                .unwrap_or(i64::MAX)
        };
        let block = core_block.min(proxy_block);
        let carried: Vec<&&Merged> = sorted
            .iter()
            .filter(|l| waits(l, w) && l.merged_at < block)
            .collect();
        let Some(target) = carried.last() else {
            continue;
        };
        slots -= 1;
        out.push(Start {
            worker: w.to_string(),
            landing: target.id.clone(),
            commit: target.commit.clone(),
            covers: target.merged_at,
            carries: carried.iter().map(|l| l.id.clone()).collect(),
        });
    }
    out
}
