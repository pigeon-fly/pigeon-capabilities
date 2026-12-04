//! Moving a space to another account the person controls. One approved change reassigns the
//! record and its link: the space leaves the source account's index (departed, its claims kept
//! for a later cleanup) and joins the destination's, adopting the Worker and bucket a completed
//! stage already made and claimed for it there. No provider resource is written or removed: the
//! live site keeps running in the source until the zone move.

use pigeon_kit::change::Digest;
use pigeon_kit::{Address, Day, Problem, Problems, Subject};
use pigeon_spaces::Record;
use pigeon_spaces::record::{Account, Place};
use pigeon_spaces_plan::Ledger;
use serde::{Deserialize, Serialize};

use crate::index::{Departed, Index, Kind, Resource};
use crate::{NAME, codes};

/// The write a move is made by.
pub const MOVE: &str = "move";

/// What a completed stage proves: the source's site, staged in the destination as `worker`
/// serving `bucket`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    pub space: String,
    pub from: String,
    pub to: String,
    pub worker: String,
    pub bucket: String,
    /// The stage receipt's digest.
    pub digest: String,
}

/// The identities a move pins; each is checked again when the move is made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pinned {
    pub space: String,
    /// The record's version.
    pub version: u64,
    pub from: String,
    pub to: String,
    /// The source and destination indexes' revisions.
    pub from_revision: u64,
    pub to_revision: u64,
    /// The stage receipt's digest.
    pub stage: String,
}

/// What happens later to one thing the source ledger lists: nothing is left without a step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fate {
    pub what: String,
    pub name: String,
    pub later: String,
}

/// The move made.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    /// The record as it is in the destination.
    pub record: Record,
    /// The destination ledger it starts with.
    pub ledger: Ledger,
    pub source: Index,
    pub destination: Index,
    pub departed: Departed,
    pub fates: Vec<Fate>,
}

fn refuse(code: pigeon_kit::Code, msg: impl Into<String>) -> Problems {
    Problems::one(Problem::error(code, msg))
}

/// Why `record` cannot move, if it cannot: only a space bound to an exact linked account, not
/// the home space nor the platform's, whose footprint is one site served by its own Worker,
/// lending and borrowing no names, with no capability in a Worker of its own.
pub fn move_problem(record: &Record) -> Option<&'static str> {
    if record.account == Account::Home || record.platform.is_some() {
        return Some("the home space does not move");
    }
    if !matches!(
        record.account,
        Account::Linked {
            account_id: Some(_)
        }
    ) {
        return Some("only a space bound to an exact linked account can move");
    }
    if record.shared_sites {
        return Some("a shared-sites space changes account through admission, not a move");
    }
    if record.sites.len() != 1 {
        return Some("a move carries exactly one site with its own Worker");
    }
    if !record.lend.is_empty() || !record.borrow.is_empty() {
        return Some("a space that lends or borrows names moves once its leases have ended");
    }
    if record
        .capabilities
        .values()
        .any(|s| s.placement == Some(Place::OwnWorker))
    {
        return Some("a capability in a Worker of its own stays in the source: decide it first");
    }
    None
}

/// The record as it is in the destination: one version on, naming account `to`, served by the
/// staged Worker from the staged bucket (which has no jurisdiction).
pub fn moved_record(
    prior: &Record,
    to: &str,
    worker: &str,
    bucket: &str,
) -> Result<Record, Problems> {
    let mut next = prior.clone();
    next.account = Account::Linked {
        account_id: Some(to.to_owned()),
    };
    next.version = prior
        .version
        .checked_add(1)
        .ok_or_else(|| refuse(codes::MOVE, "the record's version is exhausted"))?;
    next.worker = Some(worker.to_owned());
    next.worker_override = pigeon_spaces::check::worker_for(&next).as_deref() != Some(worker);
    for s in &mut next.sites {
        s.bucket = bucket.to_owned();
        s.jurisdiction = None;
    }
    let derived = pigeon_spaces::check::bucket_for(&next);
    for s in &mut next.sites {
        s.bucket_override = derived.as_deref() != Some(bucket);
    }
    Ok(next)
}

/// The destination ledger the move starts: the staged Worker (marked as the stage's preview, so
/// the first plan replaces it with the full Worker) and the staged bucket.
pub fn seeded_ledger(worker: &str, bucket: &str) -> Ledger {
    let mut l = Ledger::default();
    l.workers.insert(worker.to_owned(), "staged-preview".into());
    l.buckets.push(bucket.to_owned());
    l
}

/// What later step takes care of each thing the source ledger lists. Something with no planned
/// step refuses the move (`spaces.tenancy.fate`).
pub fn fates(prior: &Record, ledger: &Ledger) -> Result<Vec<Fate>, Problems> {
    let fate = |what: &str, name: &str, later: &str| Fate {
        what: what.into(),
        name: name.into(),
        later: later.into(),
    };
    let none = |what: &str, name: &str| {
        refuse(
            codes::FATE,
            format!("the source {what} {name} has no planned step after the move: decide it first"),
        )
    };
    let worker = prior
        .worker
        .clone()
        .or_else(|| pigeon_spaces::check::worker_for(prior));
    let hosts: Vec<String> = prior
        .routes
        .iter()
        .flat_map(|r| r.hosts.iter())
        .map(|h| h.to_ascii_lowercase())
        .collect();
    let mut out = Vec::new();
    for name in ledger.workers.keys() {
        if worker.as_deref() != Some(name.as_str()) {
            return Err(none("Worker", name));
        }
        out.push(fate(
            "worker",
            name,
            "keeps serving in the source until the zone moves; the staged Worker replaces it; \
             removed by the later source cleanup",
        ));
    }
    for name in &ledger.workers_dev {
        out.push(fate(
            "workers.dev address",
            name,
            "goes with its Worker in the later source cleanup",
        ));
    }
    for name in &ledger.buckets {
        if !prior.sites.iter().any(|s| &s.bucket == name) {
            return Err(none("bucket", name));
        }
        out.push(fate(
            "bucket",
            name,
            "its releases were copied by the stage; kept for the later source cleanup",
        ));
    }
    for name in &ledger.domains {
        if !hosts.iter().any(|h| h == name) {
            return Err(none("custom domain", name));
        }
        out.push(fate(
            "domain",
            name,
            "moves with the zone; attached to the moved Worker by the plan in the destination",
        ));
    }
    if let Some(name) = ledger.dns.first().or(ledger.routes.first()) {
        return Err(none("lending wildcard", name));
    }
    for name in &ledger.clients {
        out.push(fate(
            "oauth client",
            name,
            "the same console origin: kept, and the plan in the destination finds it in step",
        ));
    }
    for name in &ledger.parties {
        out.push(fate(
            "relying party",
            name,
            "the same console origin: kept, so passkeys made for it keep working",
        ));
    }
    Ok(out)
}

/// Checks every pinned identity and makes the move on copies of both indexes: the record in the
/// destination, its ledger there, both indexes after, and what happens later to every source
/// resource.
pub fn transition(
    pinned: &Pinned,
    prior: &Record,
    ledger: &Ledger,
    source: &Index,
    destination: &Index,
    stage: &Stage,
    today: Day,
) -> Result<Transition, Problems> {
    if prior.id != pinned.space || prior.version != pinned.version {
        return Err(refuse(
            codes::STALE,
            "the space's record changed: plan the move again",
        ));
    }
    if let Some(why) = move_problem(prior) {
        return Err(refuse(codes::MOVE, why));
    }
    let from = match &prior.account {
        Account::Linked {
            account_id: Some(a),
        } => a.as_str(),
        _ => "",
    };
    if from != pinned.from
        || pinned.from == pinned.to
        || source.account_id != pinned.from
        || destination.account_id != pinned.to
    {
        return Err(refuse(
            codes::ACCOUNT,
            "the source and destination must be the record's account and another",
        ));
    }
    if stage.space != prior.id
        || stage.from != pinned.from
        || stage.to != pinned.to
        || stage.digest != pinned.stage
    {
        return Err(refuse(
            codes::STAGE,
            "the completed stage is not this space's, between these accounts",
        ));
    }
    let fates = fates(prior, ledger)?;
    let record = moved_record(prior, &pinned.to, &stage.worker, &stage.bucket)?;
    let mut released = source.clone();
    let departed = released.release_moved(&prior.id, &pinned.to, pinned.from_revision, today)?;
    let mut admitted = destination.clone();
    admitted.admit_moved(
        &record,
        &[
            Resource::new(Kind::Worker, stage.worker.clone()),
            Resource::new(Kind::Bucket, stage.bucket.clone()),
        ],
        pinned.to_revision,
    )?;
    Ok(Transition {
        record,
        ledger: seeded_ledger(&stage.worker, &stage.bucket),
        source: released,
        destination: admitted,
        departed,
        fates,
    })
}

/// The change a `move` subject carries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub pinned: Pinned,
    pub worker: String,
    pub bucket: String,
    /// The moved record's digest.
    pub record: String,
    /// What happens later to each source resource, in words.
    pub fates: Vec<String>,
}

/// The one subject of a move, made in the source space: the pins, the record it becomes, and
/// what happens later to each source resource. Its basis is the record, both indexes'
/// revisions and the stage, each checked again when the move is made.
pub fn subject(
    pinned: &Pinned,
    prior: &Record,
    stage: &Stage,
    t: &Transition,
) -> Result<Subject, Problems> {
    let change = Change {
        pinned: pinned.clone(),
        worker: stage.worker.clone(),
        bucket: stage.bucket.clone(),
        record: pigeon_spaces::digest(&t.record)?.to_string(),
        fates: t
            .fates
            .iter()
            .map(|f| format!("{} {}: {}", f.what, f.name, f.later))
            .collect(),
    };
    Ok(
        Subject::typed(Address::new(prior.id.as_str(), NAME, MOVE), &change)?
            .observed("record", pigeon_spaces::digest(prior)?.to_string())
            .observed(
                format!("index:{}", pinned.from),
                pinned.from_revision.to_string(),
            )
            .observed(
                format!("index:{}", pinned.to),
                pinned.to_revision.to_string(),
            )
            .observed(
                "stage",
                Digest::of_typed("spaces.tenancy.stage", stage)?.to_string(),
            ),
    )
}
