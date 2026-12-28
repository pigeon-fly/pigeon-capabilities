//! A host's plan: [`plan`](crate::plan::plan) for the record against the account, with what a
//! host of one space adds (its mail bucket, its site's publish, a new Worker version when its
//! code changed, a lender's lease table and lending key), cut to a [`Stage`], with one digest
//! and the approval it would be asked as. Moved here from the hosts' own `plan.rs` (plan.md,
//! "H: hosts as data", H1).
//!
//! What a host carries ([`Carries`]): a lender (an own zone) carries every step but a
//! capability Worker, an OAuth client and a relying party; a borrower (a lent name) carries
//! no zone, custom domain, DNS record, route or mail routing either: those are the lender's,
//! in the lender's account. A borrower with a zone of its own (plan.md E) carries what a
//! lender does, for its own zones: the plan makes no such step for a borrowed name. Lending
//! from its own zones (plan.md L3) is a lender's too: the wildcard record and route, each mail
//! lease's records, Email Routing and rule, the zone's wildcard MX and SPF, the lease table and
//! the lending key. A borrower without a zone writes no lease table and makes no lending key. A
//! step a host does not carry stops the plan.
//!
//! Stages, each including the ones before: `preview` (buckets, the Worker, the site,
//! workers.dev), `domains` (custom domains, DNS, routes), `mail` (Email Routing, the rules,
//! the forward destination). No stage is every step.

use std::collections::BTreeMap;

use pigeon_kit::change::Bundle;
use pigeon_kit::{Address, Day, Digest, Problem, Problems, Subject};
use pigeon_spaces::Record;
use pigeon_spaces_catalogue::Resolved;
use pigeon_web::publish::{self, Manifest};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::account::{Account, Ledger};
use crate::artifacts::{self, ArtifactsStep};
use crate::codes;
use crate::step::{Held, Step};

fn problem(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::HOST, message))
}

/// What a host carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Carries {
    /// A space with zones of its own, which may lend names.
    Lender,
    /// A space named by a lent name: no zone of its own.
    Borrower,
    /// A space named by a lent name that also owns a zone (plan.md E, N6): its own zones'
    /// steps as a lender's; its lent names stay the lender's.
    BorrowerWithZone,
}

/// Whether a host that carries `carries` cannot apply `step`.
pub fn unsupported(carries: Carries, step: &Step) -> bool {
    match carries {
        Carries::Lender | Carries::BorrowerWithZone => matches!(
            step,
            Step::UploadCapabilityWorker { .. }
                | Step::RegisterClient { .. }
                | Step::RemoveClient { .. }
                | Step::AddRelyingParty { .. }
                | Step::RemoveRelyingParty { .. }
        ),
        Carries::Borrower => match step {
            Step::CreateBucket { .. }
            | Step::LockBucket { .. }
            | Step::ExpireBucket { .. }
            | Step::DeleteBucket { .. }
            | Step::TidyBucket { .. }
            | Step::UploadWorker { .. }
            | Step::EnableWorkersDev { .. }
            | Step::DisableWorkersDev { .. }
            | Step::Ok { .. }
            | Step::Keep { .. }
            | Step::Conflict { .. }
            | Step::Pending { .. }
            | Step::Blocked { .. } => false,
            Step::Adopt { what, .. } => !matches!(what, Held::Worker | Held::Bucket),
            _ => true,
        },
    }
}

/// How far a plan goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Preview,
    Domains,
    Mail,
}

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Preview => "preview",
            Stage::Domains => "domains",
            Stage::Mail => "mail",
        }
    }
}

/// The stage a space step belongs to.
pub fn stage_of(step: &Step) -> Stage {
    let by_what = |what: &str| match what {
        "custom domain" | "dns" | "route" | "oauth client" | "relying party" => Stage::Domains,
        "Email Routing" | "mail rule" | "forward destination" | "MX" => Stage::Mail,
        w if w.ends_with(" record") => Stage::Mail,
        _ => Stage::Preview,
    };
    match step {
        Step::CreateBucket { .. }
        | Step::LockBucket { .. }
        | Step::ExpireBucket { .. }
        | Step::DeleteBucket { .. }
        | Step::TidyBucket { .. }
        | Step::UploadWorker { .. }
        | Step::UploadCapabilityWorker { .. }
        | Step::EnableWorkersDev { .. }
        | Step::DisableWorkersDev { .. } => Stage::Preview,
        Step::AttachDomain { .. }
        | Step::DetachDomain { .. }
        | Step::AddDns { .. }
        | Step::RemoveDns { .. }
        | Step::AddRoute { .. }
        | Step::RemoveRoute { .. }
        | Step::RegisterClient { .. }
        | Step::RemoveClient { .. }
        | Step::AddRelyingParty { .. }
        | Step::RemoveRelyingParty { .. } => Stage::Domains,
        Step::EnableEmailRouting { .. }
        | Step::DisableEmailRouting { .. }
        | Step::SetMailRule { .. }
        | Step::RemoveMailRule { .. }
        | Step::AddDestination { .. }
        | Step::RemoveDestination { .. } => Stage::Mail,
        Step::Adopt { what, .. } => match what {
            Held::Worker | Held::Bucket => Stage::Preview,
            Held::Domain | Held::Dns | Held::Route => Stage::Domains,
            Held::EmailRouting | Held::MailRule | Held::Destination => Stage::Mail,
        },
        Step::Blocked { why } if why.contains("mail") => Stage::Mail,
        Step::Blocked { .. } => Stage::Preview,
        Step::Ok { what, .. }
        | Step::Keep { what, .. }
        | Step::Conflict { what, .. }
        | Step::Pending { what, .. } => by_what(what),
    }
}

/// The site's publish.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Publish {
    pub site: String,
    pub bucket: String,
    /// The manifest published, by its digest.
    pub manifest: String,
    /// The last manifest, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
    pub put: Vec<String>,
    pub delete: Vec<String>,
}

/// The lease table's write.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteLeases {
    pub bucket: String,
    pub key: String,
    /// What is written, by its digest.
    pub digest: String,
    /// Its leases, by full host.
    pub hosts: Vec<String>,
    /// The table there now, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
}

/// One step of a host's plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostStep {
    /// A step of `spaces.plan`, or one the host makes in its shape (the mail bucket).
    Space(Step),
    /// Upload the site's changed files and delete the ones it no longer has.
    Publish(Publish),
    /// The site in the bucket is the build.
    Published { site: String, manifest: String },
    /// Write the lease table the Worker forwards lent names by.
    Leases(WriteLeases),
    /// The lease table in the bucket is the record's.
    LeasesWritten { digest: String, rows: usize },
    /// Make the lending key: a fresh Ed25519 pair, its seed set as Worker `worker`'s secret
    /// `LEND_KEY`, its public half written to `bucket`/`key`. The seed is never shown.
    LendKey {
        worker: String,
        bucket: String,
        key: String,
    },
    /// The lending key is made: its public half, which a borrower pins.
    LendKeyMade { public: String },
    /// Make the trust key: a fresh P-256 key, its scalar set as Worker `worker`'s secret
    /// `TRUST_KEY`, its public half written to `bucket`/`key`. The secret is never shown.
    TrustKey {
        worker: String,
        bucket: String,
        key: String,
    },
    /// The trust key is made: its id and public half, which another platform's `[[trust]]`
    /// row pins.
    TrustKeyMade { kid: String, public: String },
    /// Make one of the space's Artifacts parts: its namespace, repositories, Queue, the Queue's
    /// consumer or a subscription (plan.md A1). Only ever made: never replaced or removed.
    Artifacts(ArtifactsStep),
}

impl HostStep {
    pub fn changes(&self) -> bool {
        match self {
            HostStep::Space(s) => s.changes(),
            HostStep::Publish(_)
            | HostStep::Leases(_)
            | HostStep::LendKey { .. }
            | HostStep::TrustKey { .. }
            | HostStep::Artifacts(_) => true,
            HostStep::Published { .. }
            | HostStep::LeasesWritten { .. }
            | HostStep::LendKeyMade { .. }
            | HostStep::TrustKeyMade { .. } => false,
        }
    }

    pub fn stops(&self) -> bool {
        matches!(self, HostStep::Space(s) if s.stops())
    }

    pub fn line(&self) -> String {
        match self {
            HostStep::Space(s) => s.line(),
            HostStep::Publish(p) => format!(
                "publish site {} to bucket {}: {} to upload, {} to delete",
                p.site,
                p.bucket,
                p.put.len(),
                p.delete.len()
            ),
            HostStep::Published { site, .. } => format!("site {site} is published as built"),
            HostStep::Leases(w) => format!(
                "write the lease table to bucket {} ({} lease(s){})",
                w.bucket,
                w.hosts.len(),
                if w.hosts.is_empty() {
                    String::new()
                } else {
                    format!(": {}", w.hosts.join(", "))
                }
            ),
            HostStep::LeasesWritten { rows, .. } => {
                format!("the lease table is the record's ({rows} lease(s))")
            }
            HostStep::LendKey { worker, .. } => format!(
                "make the lending key: its seed to Worker {worker}'s secret LEND_KEY, its public \
                 half to the site bucket"
            ),
            HostStep::LendKeyMade { public } => format!("the lending key is made: {public}"),
            HostStep::TrustKey {
                worker,
                bucket,
                key,
            } => format!(
                "make the trust key: its secret to Worker {worker}'s secret TRUST_KEY, its public \
                 half to {bucket}/{key}"
            ),
            HostStep::TrustKeyMade { kid, public } => {
                format!("the trust key is made: kid {kid}, {public}")
            }
            HostStep::Artifacts(a) => a.line(),
        }
    }

    /// How it is shown: `stop`, `change`, `unchanged`, `notice`, `adopt`.
    pub fn kind(&self) -> &'static str {
        match self {
            s if s.stops() => "stop",
            HostStep::Space(s) => s.kind(),
            HostStep::Publish(_)
            | HostStep::Leases(_)
            | HostStep::LendKey { .. }
            | HostStep::TrustKey { .. }
            | HostStep::Artifacts(_) => "change",
            HostStep::Published { .. }
            | HostStep::LeasesWritten { .. }
            | HostStep::LendKeyMade { .. }
            | HostStep::TrustKeyMade { .. } => "unchanged",
        }
    }
}

/// The approval a plan would be asked as: `spaces.plan`'s `apply` subjects for its space steps,
/// a `site.publish` subject for the publish, and `spaces.names` subjects for the lease table
/// and the lending key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Approval {
    pub subjects: Bundle,
    /// The bundle's digest: what an approval names.
    pub bundle: String,
}

/// A plan as `plan.json` keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostPlan {
    pub space: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<Stage>,
    /// The Worker bundle's digest, when it was built.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<String>,
    /// The route table the Worker carries, by digest.
    pub routes: String,
    pub steps: Vec<HostStep>,
    pub lines: Vec<String>,
    /// Notes that refuse nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    pub stopped: bool,
    pub approval: Approval,
    /// Over the space, the account, the stage, the bundle, the steps and the approval.
    pub digest: String,
}

impl HostPlan {
    pub fn changes(&self) -> impl Iterator<Item = &HostStep> {
        self.steps.iter().filter(|s| s.changes())
    }
}

/// An object in a bucket: where a host keeps its own (the ledger, the site's last manifest,
/// what it uploaded).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub bucket: String,
    pub key: String,
}

/// What a host keeps of its own beside the ledger: what it uploaded.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Uploads {
    /// The digest of the Worker bundle last uploaded, by Worker.
    #[serde(default)]
    pub bundles: BTreeMap<String, String>,
}

/// What a lender lends with: where its lease table and lending key live, and what is there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lending {
    /// Where the lease table is written.
    pub bucket: String,
    pub key: String,
    /// The table the record makes: its digest and its hosts.
    pub digest: String,
    pub hosts: Vec<String>,
    /// The table there now, by digest, and whether it holds any lease.
    pub current: Option<String>,
    pub current_empty: bool,
    /// Where the lending key's public half is written.
    pub key_bucket: String,
    pub key_key: String,
    /// The lending key's public half, when it is made.
    pub public: Option<String>,
}

/// A federating host's trust key: where its public half is kept, and that half once made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trusting {
    pub bucket: String,
    pub key: String,
    pub public: Option<String>,
}

/// A bucket the host keeps locked: nothing in it overwritten or deleted before
/// `retention_days`, or ever.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BucketLock {
    pub bucket: String,
    pub retention_days: Option<u32>,
}

/// The migration tag a Worker is at once its executor's class is made.
pub const EXECUTOR_TAG: &str = "v1";

/// The migration tag a Worker is at once its importer's class is made too (plan.md, B1): after
/// [`EXECUTOR_TAG`], so a Worker at `v2` holds both classes.
pub const IMPORTER_TAG: &str = "v2";

/// The migration tag a Worker is at once its transcoder's class is made too: after
/// [`IMPORTER_TAG`], so a Worker at `v3` holds all three classes.
pub const TRANSCODER_TAG: &str = "v3";

/// Whether a Worker at migration tag `at` (`v<n>`; none: no migration yet) holds the classes
/// made by `tag`: tags are made in order, each holding every class made before it.
pub fn at_least(at: Option<&str>, tag: &str) -> bool {
    let n = |t: &str| t.strip_prefix('v').and_then(|n| n.parse::<u32>().ok());
    match (at.and_then(n), n(tag)) {
        (Some(a), Some(t)) => a >= t,
        _ => at == Some(tag),
    }
}

/// What a host's plan is made from.
pub struct Made<'a> {
    /// The buckets the space imports from, and those being removed (plan.md S5).
    pub imports: Imports,
    /// The host's name: what its plan's digest is taken as (`<host>.host.plan`).
    pub host: &'a str,
    pub carries: Carries,
    pub record: &'a Record,
    pub resolved: &'a Resolved,
    /// The records of the spaces it lends to or borrows from.
    pub peers: Vec<Record>,
    /// What the account holds and what pigeon made there.
    pub account: &'a Account,
    pub ledger: &'a Ledger,
    /// The Worker bundle each Worker was last uploaded with, by name.
    pub uploads: &'a BTreeMap<String, String>,
    /// The site's last manifest in its bucket, if any.
    pub published: Option<&'a Manifest>,
    /// The buckets the host keeps beside its sites': the mail bucket, or each bucket of
    /// `[buckets]` no record site holds.
    pub buckets: Vec<String>,
    /// The bucket the host locks, and how: the audit bucket.
    pub lock: Option<BucketLock>,
    /// The Durable Object class the Worker's executor runs in, when it runs one.
    pub executor: Option<String>,
    /// The Durable Object class `buckets.hydrate`'s runs step in, when the space selects it;
    /// only beside an executor.
    pub importer: Option<String>,
    /// The Durable Object that starts the media container, when the space selects
    /// `media.transcode`; only beside an importer.
    pub transcoder: Option<Starts>,
    /// The bucket `buckets.hydrate` writes to, kept tidy (0.18.0, [`Step::TidyBucket`]): the
    /// content bucket of a space that selects it; none otherwise.
    pub tidy: Option<String>,
    /// The site's build, when the record has a site.
    pub site: Option<&'a Manifest>,
    /// The built Worker bundle's digest.
    pub bundle: Option<String>,
    /// A lender's lease table and lending key; none for a borrower.
    pub lending: Option<Lending>,
    /// A federating host's trust key; none for a host that does not federate.
    pub trusting: Option<Trusting>,
    pub stage: Option<Stage>,
    pub today: Day,
    /// Notes from before.
    pub notes: Vec<String>,
    /// Where the leases copy their mail, `${FORWARD_TO}` filled ([`crate::Inputs::copies`]).
    pub copies: Vec<String>,
}

impl Made<'_> {
    /// What a step marks as changed in the ledger the planner sees, so a Worker whose code
    /// changed is uploaded again (the plan's module digest covers the record, not the code).
    pub fn code_changed(&self) -> String {
        format!("{}: the Worker bundle changed", self.host)
    }
}

/// A Durable Object class that starts a container, and the image it starts
/// (`<repository>@sha256:<digest>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Starts {
    pub class: String,
    pub image: String,
}

/// The space's imported buckets (plan.md S5): `[buckets] imported`, bound to the Worker in
/// this order, and `[buckets] expiring`, being removed; and the buckets it made and no longer
/// binds, being deleted (`[buckets] retiring`, plan.md W, rollout 5).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Imports {
    pub bound: Vec<String>,
    pub expiring: Vec<String>,
    pub retiring: Vec<String>,
}

/// Makes the plan.
pub fn make(m: &Made<'_>) -> Result<HostPlan, Problems> {
    let r = m.record;
    if m.importer.is_some() && m.executor.is_none() {
        // Its migration tag comes after the executor's: made alone, the executor's would never be.
        return Err(problem(
            "the importer's Durable Object rides beside the executor's: the space needs a console",
        ));
    }
    if m.transcoder.is_some() && m.importer.is_none() {
        // Its runs step in the importer's object, and its tag comes after the importer's.
        return Err(problem(
            "the transcoder's Durable Object rides beside the importer's: the plan has none",
        ));
    }
    // Every account read below is this one.
    let account = m.account.with_lent_mail(r);
    let worker = r
        .worker
        .clone()
        .or_else(|| pigeon_spaces::check::worker_for(r));
    let mut seen_ledger: Ledger = m.ledger.clone();
    let mut notes = m.notes.clone();
    match (&worker, &m.bundle) {
        (Some(w), Some(b)) => {
            if seen_ledger.workers.contains_key(w) && m.uploads.get(w) != Some(b) {
                seen_ledger.workers.insert(w.clone(), m.code_changed());
            }
        }
        (Some(_), None) => notes.push(
            "the Worker bundle is not built (worker-build): its code is not compared, and apply \
             needs it"
                .into(),
        ),
        _ => {}
    }
    let inputs = crate::Inputs {
        record: r.clone(),
        resolved: m.resolved.clone(),
        peers: m.peers.clone(),
        account: account.clone(),
        ledger: seen_ledger,
        adopt: Default::default(),
        // The home space of a platform of one space: no platform names to keep out of it.
        rules: Some(pigeon_spaces::Rules::default()),
        scripted: Default::default(),
        lender_cookies: vec![],
        copies: m.copies.clone(),
    };
    let planned = crate::plan(&inputs, m.today)?;
    notes.extend(planned.notes.iter().map(|p| p.to_string()));
    let routes = match &planned.tables {
        Some(t) => t.routes.digest()?,
        None => String::new(),
    };

    // The host's own buckets, made like a site's.
    let bucket_step = |name: &str| match (
        account.buckets.iter().any(|b| b == name),
        m.ledger.buckets.iter().any(|b| b == name),
    ) {
        (false, _) => Step::CreateBucket {
            name: name.to_owned(),
            jurisdiction: None,
        },
        (true, true) => Step::Ok {
            what: "bucket".into(),
            name: name.to_owned(),
        },
        (true, false) => Step::Conflict {
            what: "bucket".into(),
            name: name.to_owned(),
            why: crate::plan::NOT_MADE_BUCKET.into(),
        },
    };
    let mut extra: Vec<HostStep> = m
        .buckets
        .iter()
        .map(|b| HostStep::Space(bucket_step(b)))
        .collect();

    // The lock, once its bucket is there.
    if let Some(l) = &m.lock {
        let want = match l.retention_days {
            Some(d) => format!("{d} days"),
            None => "indefinite".into(),
        };
        let now = account.state(&format!("lock:{}", l.bucket));
        extra.push(HostStep::Space(if now == want {
            Step::Ok {
                what: "bucket lock".into(),
                name: l.bucket.clone(),
            }
        } else {
            Step::LockBucket {
                name: l.bucket.clone(),
                retention_days: l.retention_days,
                replaces: now != "none" && now != crate::account::ABSENT,
            }
        }));
    }

    // A hydrating space's content bucket (0.18.0): pigeon's tidy rules in its lifecycle, so
    // what a run cut off leaves (multipart uploads unfinished, stages) goes in a few days.
    if let Some(name) = &m.tidy {
        extra.push(HostStep::Space(
            if account.state(&format!("tidy:{name}")) == crate::account::TIDY {
                Step::Ok {
                    what: "bucket tidiness".into(),
                    name: name.clone(),
                }
            } else {
                Step::TidyBucket { name: name.clone() }
            },
        ));
    }

    // The buckets the space imports from (plan.md S5): the account's already, bound and never
    // made. One being removed goes in two proposals: still bound, it is given a rule that
    // expires its objects in a day; then, no longer bound, it is deleted once the rule is seen,
    // after the Worker's upload unbinds it.
    let has = |name: &str| account.buckets.iter().any(|b| b == name);
    let expires =
        |name: &str| account.state(&format!("lifecycle:{name}")) == crate::account::EXPIRE;
    for name in &m.imports.bound {
        extra.push(HostStep::Space(if has(name) {
            Step::Ok {
                what: "imported bucket".into(),
                name: name.clone(),
            }
        } else {
            Step::Blocked {
                why: format!(
                    "imported bucket {name} is not in the account: a plan binds an imported \
                     bucket and never makes one"
                ),
            }
        }));
        if m.imports.expiring.contains(name) && has(name) {
            extra.push(HostStep::Space(if expires(name) {
                Step::Ok {
                    what: "bucket expiry".into(),
                    name: name.clone(),
                }
            } else {
                Step::ExpireBucket { name: name.clone() }
            }));
        }
    }
    let mut removals: Vec<HostStep> = Vec::new();
    for name in m
        .imports
        .expiring
        .iter()
        .filter(|n| !m.imports.bound.contains(n))
    {
        removals.push(HostStep::Space(if !has(name) {
            Step::Ok {
                what: "deleted bucket".into(),
                name: name.clone(),
            }
        } else if expires(name) {
            Step::DeleteBucket { name: name.clone() }
        } else {
            Step::Blocked {
                why: format!(
                    "imported bucket {name} is deleted only once its objects expire: first \
                     propose it in both [buckets] imported and expiring"
                ),
            }
        }));
    }

    // The buckets the space made and no longer binds, being deleted (plan.md W, rollout 5), in two
    // proposals as an imported bucket is: a rule that expires every object in a day, then,
    // once the rule is seen, the delete. Only a bucket the space's ledger holds: the plan
    // never deletes one it did not make.
    for name in &m.imports.retiring {
        removals.push(HostStep::Space(if !has(name) {
            Step::Ok {
                what: "deleted bucket".into(),
                name: name.clone(),
            }
        } else if !m.ledger.buckets.iter().any(|b| b == name) {
            Step::Blocked {
                why: format!(
                    "bucket {name} is not one this space made: a plan deletes only a bucket \
                     its ledger holds"
                ),
            }
        } else if expires(name) {
            Step::DeleteBucket { name: name.clone() }
        } else {
            Step::ExpireBucket { name: name.clone() }
        }));
    }

    // The publish.
    let publish = match (r.sites.first(), m.site) {
        (Some(s), Some(built)) => {
            let old = m.published;
            let (put, delete) = publish::diff_to(old, built, &s.bucket);
            Some(if put.is_empty() && delete.is_empty() {
                HostStep::Published {
                    site: s.name.clone(),
                    manifest: built.digest(),
                }
            } else {
                HostStep::Publish(Publish {
                    site: s.name.clone(),
                    bucket: s.bucket.clone(),
                    manifest: built.digest(),
                    replaces: old.map(Manifest::digest),
                    put,
                    delete,
                })
            })
        }
        (Some(_), None) => return Err(problem("the record has a site and no build was given")),
        _ => None,
    };

    // In order: the space's steps, the mail bucket and the publish before the Worker.
    let is_worker = |s: &Step| match s {
        Step::UploadWorker { .. }
        | Step::Adopt {
            what: Held::Worker, ..
        } => true,
        Step::Ok { what, .. } | Step::Conflict { what, .. } => what == "worker",
        _ => false,
    };
    let mut steps: Vec<HostStep> = Vec::new();
    let mut placed = false;
    extra.extend(publish);
    for mut s in planned.steps.iter().cloned() {
        // The host's buckets are its own: the planner, not knowing them, keeps them as retired.
        if matches!(&s, Step::Keep { what, name, .. } if what == "bucket" && m.buckets.contains(name))
        {
            continue;
        }
        // The executor's, the importer's and the transcoder's Durable Objects ride on the Worker's upload; each
        // class is made once, in tag order.
        if let Step::UploadWorker {
            name,
            executor,
            importer,
            transcoder,
            imported,
            ..
        } = &mut s
        {
            *imported = m.imports.bound.clone();
            let at = m
                .account
                .worker(name)
                .and_then(|w| w.migration_tag.as_deref());
            let object = |class: &String, tag: &str| crate::step::ExecutorObject {
                class: class.clone(),
                tag: tag.into(),
                migrate: !at_least(at, tag),
            };
            *executor = m.executor.as_ref().map(|c| object(c, EXECUTOR_TAG));
            *importer = m
                .importer
                .as_ref()
                .map(|c| Box::new(object(c, IMPORTER_TAG)));
            *transcoder = m.transcoder.as_ref().map(|t| {
                Box::new(crate::step::ContainerObject {
                    object: object(&t.class, TRANSCODER_TAG),
                    image: t.image.clone(),
                })
            });
        }
        if !placed && is_worker(&s) {
            steps.append(&mut extra);
            placed = true;
        }
        // A bucket being deleted is planned below, not kept.
        if matches!(&s, Step::Keep { what, name, .. }
            if what == "bucket" && m.imports.retiring.contains(name))
        {
            continue;
        }
        steps.push(HostStep::Space(s));
    }
    steps.append(&mut extra);
    // An imported bucket deleted after the Worker no longer binds it.
    steps.append(&mut removals);

    // The lease table and the lending key, once the Worker and the bucket are there.
    if let Some(l) = &m.lending {
        let lends = !r.lend.is_empty();
        if lends || (l.current.is_some() && !l.current_empty) {
            steps.push(if l.current.as_ref() == Some(&l.digest) {
                HostStep::LeasesWritten {
                    digest: l.digest.clone(),
                    rows: l.hosts.len(),
                }
            } else {
                HostStep::Leases(WriteLeases {
                    bucket: l.bucket.clone(),
                    key: l.key.clone(),
                    digest: l.digest.clone(),
                    hosts: l.hosts.clone(),
                    replaces: l.current.clone(),
                })
            });
        }
        if lends {
            steps.push(match (&l.public, &worker) {
                (Some(public), _) => HostStep::LendKeyMade {
                    public: public.clone(),
                },
                (None, Some(w)) => HostStep::LendKey {
                    worker: w.clone(),
                    bucket: l.key_bucket.clone(),
                    key: l.key_key.clone(),
                },
                (None, None) => return Err(problem("the record lends names and has no Worker")),
            });
        }
    }

    // The trust key, once the Worker and the data bucket are there.
    if let Some(t) = &m.trusting {
        steps.push(match (&t.public, &worker) {
            (Some(public), _) => HostStep::TrustKeyMade {
                kid: pigeon_spaces::trust::key_id(public),
                public: public.clone(),
            },
            (None, Some(w)) => HostStep::TrustKey {
                worker: w.clone(),
                bucket: t.bucket.clone(),
                key: t.key.clone(),
            },
            (None, None) => return Err(problem("the space federates and has no Worker")),
        });
    }

    // The space's Artifacts (plan.md A1), once its Worker is there to consume the Queue.
    if let Some(want) = artifacts::wanted(r, worker.as_deref()) {
        for s in artifacts::steps(&want, account.artifacts.as_ref()) {
            steps.push(match s {
                artifacts::Planned::Make(a) => HostStep::Artifacts(a),
                artifacts::Planned::Space(s) => HostStep::Space(s),
            });
        }
    }

    // The stage.
    if let Some(stage) = m.stage {
        steps.retain(|s| match s {
            HostStep::Space(step) => stage_of(step) <= stage,
            _ => true,
        });
    }

    // What the host does not carry stops the plan.
    let refusal = match m.carries {
        Carries::Lender => "this host does not carry",
        Carries::Borrower => "a borrower's host does not carry",
        Carries::BorrowerWithZone => "a borrower's host with a zone does not carry",
    };
    for s in &mut steps {
        match s {
            HostStep::Space(step) if unsupported(m.carries, step) => {
                *step = Step::Blocked {
                    why: format!("{refusal} {}: {}", step.name(), step.line()),
                };
            }
            // A borrower without a zone lends nothing: no lease table, no lending key.
            HostStep::Leases(_) | HostStep::LendKey { .. } if m.carries == Carries::Borrower => {
                *s = HostStep::Space(Step::Blocked {
                    why: format!("{refusal} what a lender writes: {}", s.line()),
                });
            }
            _ => {}
        }
    }

    let stopped = steps.iter().any(HostStep::stops);
    let approval = approval(&planned, &steps, r, &account, m.published)?;
    let lines = steps.iter().map(HostStep::line).collect();
    let mut over = json!({
        "space": r.id, "account_id": account.account_id,
        "bundle": m.bundle, "routes": routes, "steps": steps, "approval": approval.bundle,
    });
    if let Some(stage) = m.stage {
        over["stage"] = json!(stage);
    }
    let digest = Digest::of(&format!("{}.host.plan", m.host), &over).to_string();
    Ok(HostPlan {
        space: r.id.clone(),
        stage: m.stage,
        bundle: m.bundle.clone(),
        routes,
        steps,
        lines,
        notes,
        stopped,
        approval,
        digest,
    })
}

/// The subjects the plan's changes would be approved as.
fn approval(
    planned: &crate::Plan,
    steps: &[HostStep],
    record: &Record,
    account: &Account,
    old: Option<&Manifest>,
) -> Result<Approval, Problems> {
    let mut subjects: Vec<Subject> = Vec::new();
    if !steps.iter().any(HostStep::stops) {
        let mut cut = planned.clone();
        cut.steps = steps
            .iter()
            .filter_map(|s| match s {
                HostStep::Space(s) => Some(s.clone()),
                _ => None,
            })
            .collect();
        subjects.extend(crate::subjects(&cut, record, account)?);
        let space = record.id.as_str();
        for s in steps {
            match s {
                HostStep::Leases(w) => subjects.push(
                    Subject::typed(Address::new(space, "spaces.names", "leases"), w)?.observed(
                        format!("leases:{}", w.bucket),
                        w.replaces.clone().unwrap_or_else(|| "absent".to_owned()),
                    ),
                ),
                HostStep::LendKey { worker, .. } => subjects.push(
                    Subject::typed(
                        Address::new(space, "spaces.names", "lend-key"),
                        &json!({ "worker": worker }),
                    )?
                    .observed("lend-key", "absent"),
                ),
                HostStep::TrustKey { worker, .. } => subjects.push(
                    Subject::typed(
                        Address::new(space, "spaces.federation", "trust-key"),
                        &json!({ "worker": worker }),
                    )?
                    .observed("trust-key", "absent"),
                ),
                HostStep::Artifacts(a) => subjects.push(
                    Subject::typed(Address::new(space, "cloud.cloudflare", "artifacts"), a)?
                        .observed(a.observes(), "absent"),
                ),
                HostStep::Publish(p) => subjects.push(
                    Subject::typed(Address::new(space, "site", "publish"), p)?.observed(
                        format!("manifest:{}", p.bucket),
                        old.map_or_else(|| "absent".to_owned(), Manifest::digest),
                    ),
                ),
                _ => {}
            }
        }
    }
    let bundle = Bundle(subjects);
    let digest = bundle.digest().to_string();
    Ok(Approval {
        subjects: bundle,
        bundle: digest,
    })
}

pub mod proposal;
pub mod run;

#[cfg(test)]
mod tests;
