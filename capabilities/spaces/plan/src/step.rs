//! One step of a plan, with what it does ([`Step::effects`]) and what it depends on
//! ([`Step::observes`]).

use pigeon_identity_passkeys::RelyingParty;

use crate::account::SeenDns;
use pigeon_kit::declare::Effect;
use serde::{Deserialize, Serialize};

/// The console's bundle in the space's Worker: `site`'s `console` variant at the pin.
pub use pigeon_web_console::plan::Bundle;

/// How many days pigeon's tidy rules wait ([`Step::TidyBucket`]): a run stopped and restarted
/// within them finds its large object's stage and upload as it left them.
pub const TIDY_DAYS: u64 = 3;
/// The key prefix large objects are staged under while a run hydrates them (`ingest/stage/`).
pub const STAGE_PREFIX: &str = "ingest/stage/";

/// One step, in the order the host applies them. A plan holds a few, so the upload's size is
/// left as it is.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    /// Already as it should be.
    Ok { what: String, name: String },
    /// There, but not the plan's to change: left alone, and the plan goes on.
    Keep {
        what: String,
        name: String,
        why: String,
    },
    /// Something with pigeon's name that pigeon did not make: left alone, and the plan stops.
    Conflict {
        what: String,
        name: String,
        why: String,
    },
    /// Something only the person can do first: the plan stops.
    Blocked { why: String },
    /// Waits on someone outside the plan (a forward destination's verification): shown, and
    /// the plan goes on without it.
    Pending {
        what: String,
        name: String,
        why: String,
    },
    /// There as the plan wants it, and not in this space's ledger: the ledger takes it, and
    /// nothing in the account changes.
    Adopt { what: Held, name: String },

    /// Create an R2 bucket for a site.
    CreateBucket {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        jurisdiction: Option<String>,
    },
    /// Upload the space's one Worker: its route table, lease table, console bundle and the
    /// capabilities it runs inline, bound to its sites' buckets (a new Worker, or a new version
    /// of pigeon's). `module` is the digest of all of it, which the ledger keeps.
    UploadWorker {
        name: String,
        module: String,
        replaces: bool,
        /// The digest of the compiled route table it carries (`Plan::tables.routes`).
        routes: String,
        /// The digest of the lease table it forwards lent names by, when it lends.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leases: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        console: Option<Bundle>,
        /// `name@version` of each capability it runs inline.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        inline: Vec<String>,
        /// The buckets bound to it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        buckets: Vec<String>,
        /// It is a borrower's protected origin: it answers only requests bearing its origin
        /// key, which the lender's Worker adds.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        protected: bool,
        /// The Durable Object its executor runs in, bound as `EXECUTOR` (the host's to set).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        executor: Option<ExecutorObject>,
        /// The Durable Object `buckets.hydrate`'s runs step in, bound as `IMPORTER`, for a space
        /// that selects it (the host's to set; plan.md, B1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        importer: Option<Box<ExecutorObject>>,
        /// The Durable Object that starts the media container, bound as `TRANSCODER`, and the
        /// image it starts, for a space that selects `media.transcode` (the host's to set).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transcoder: Option<Box<ContainerObject>>,
        /// The buckets the space imports from (`[buckets] imported`, plan.md S5), bound as
        /// `IMPORTED_<n>` in this order and never served (the host's to set).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        imported: Vec<String>,
    },
    /// Give an imported bucket being removed a lifecycle rule that deletes every object a day
    /// after it was written (plan.md S5): the first of the two proposals that remove it.
    ExpireBucket { name: String },
    /// Delete an imported bucket the Worker no longer binds, its objects expired (plan.md S5):
    /// the second proposal. R2 deletes only an empty bucket: one not yet empty is refused, and
    /// a later plan asks again.
    DeleteBucket { name: String },
    /// Keep the content bucket of a space that hydrates tidy (0.18.0): pigeon's two lifecycle
    /// rules in it, beside any other the bucket has (kept as they are): multipart uploads left
    /// unfinished are aborted, and objects under `ingest/stage/` deleted, after
    /// [`TIDY_DAYS`] days. A run cut off leaves both behind (seen at damp-jazz: 253 GB).
    TidyBucket { name: String },
    /// Set an R2 bucket's lock rule: no object in it overwritten or deleted before
    /// `retention_days`, or, without it, ever. `replaces` when the bucket had another rule.
    LockBucket {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retention_days: Option<u32>,
        replaces: bool,
    },
    /// Upload a capability's own Worker, `<space>-<capability>`.
    UploadCapabilityWorker {
        capability: String,
        version: String,
        name: String,
        module: String,
        replaces: bool,
    },
    /// Turn on a Worker's workers.dev address: a borrower's protected origin, or a preview.
    EnableWorkersDev { name: String },
    /// Turn it off again.
    DisableWorkersDev { name: String },
    /// Serve a hostname from the Worker as a Workers custom domain; Cloudflare makes its DNS
    /// record and certificate.
    AttachDomain {
        hostname: String,
        zone_id: String,
        worker: String,
    },
    /// Stop serving a custom domain pigeon attached.
    DetachDomain { hostname: String, worker: String },
    /// Add a DNS record (a lending zone's wildcard; a name lent for mail's own record and the
    /// zone's mail mirrors).
    AddDns {
        zone_id: String,
        name: String,
        #[serde(rename = "type")]
        kind: String,
        content: String,
        proxied: bool,
        /// An MX's priority.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<u16>,
    },
    /// Remove a DNS record pigeon added: the web record at `name`, or, with `type` and
    /// `content`, that MX or TXT record.
    RemoveDns {
        zone_id: String,
        name: String,
        #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<String>,
    },
    /// Add a Worker route (a lending zone's `*.zone/*`).
    AddRoute {
        zone_id: String,
        pattern: String,
        worker: String,
    },
    /// Remove a Worker route pigeon added.
    RemoveRoute { pattern: String, worker: String },
    /// Register the console as an OAuth client of the platform, with its one exact redirect.
    RegisterClient {
        origin: String,
        client_name: String,
        redirect_uri: String,
    },
    /// Forget a console's OAuth client: its tokens stop working.
    RemoveClient {
        redirect_uri: String,
        client_id: String,
    },
    /// Add (or replace the origins of) the passkey relying party of the console's domain.
    AddRelyingParty { party: RelyingParty, replaces: bool },
    /// Forget a relying party pigeon added: passkeys made for it stop being accepted.
    RemoveRelyingParty { id: String },
    /// Turn Email Routing on for a zone. The provider then writes the DNS records it needs
    /// (its MX, SPF and DKIM), listed in `adds` as the account named them.
    EnableEmailRouting {
        zone: String,
        zone_id: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        adds: Vec<SeenDns>,
    },
    /// Turn Email Routing off for a name pigeon turned it on for, under zone `zone_id`: a name
    /// lent for mail that no lease wants mail at any more. Never a zone's apex. The provider
    /// removes the records it wrote there (its MX and SPF), listed in `removes` as the account
    /// holds them, so the name answers no mail lookup.
    DisableEmailRouting {
        zone: String,
        zone_id: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        removes: Vec<SeenDns>,
    },
    /// Send the mail a rule matches (`*@zone`: the catch-all; `local@zone`: one address) to a
    /// Worker. `replaces` when it changes a rule pigeon set before.
    SetMailRule {
        zone_id: String,
        matches: String,
        worker: String,
        replaces: bool,
    },
    /// Stop a rule pigeon set: a literal rule is removed, the catch-all goes back to dropping.
    RemoveMailRule {
        zone_id: String,
        matches: String,
        action: String,
    },
    /// Add a forward destination to the account; the provider emails it a link to verify.
    AddDestination { email: String },
    /// Remove a forward destination pigeon added: nothing is forwarded to it any more.
    RemoveDestination { email: String },
}

/// A Durable Object class a Worker runs (its executor's, or its importer's), and the migration
/// that makes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutorObject {
    /// The class, as the Worker exports it (`Executor`, `Importer`).
    pub class: String,
    /// The migration tag the Worker is at once uploaded.
    pub tag: String,
    /// Whether the upload carries the migration that makes the class (SQLite-backed): the
    /// Worker is not at `tag` yet.
    pub migrate: bool,
}

/// A Durable Object class that starts a container, and the one image it may start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContainerObject {
    pub object: ExecutorObject,
    /// The image, `<repository>@sha256:<digest>`, in the account's own registry.
    pub image: String,
}

/// What an [`Step::Adopt`] takes into the ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Held {
    Worker,
    Bucket,
    Domain,
    Dns,
    Route,
    EmailRouting,
    MailRule,
    Destination,
}

impl Held {
    /// Its observation key's kind ([`crate::Account::state`]).
    pub fn key(self) -> &'static str {
        match self {
            Held::Worker => "worker",
            Held::Bucket => "bucket",
            Held::Domain => "domain",
            Held::Dns => "dns",
            Held::Route => "route",
            Held::EmailRouting => "routing",
            Held::MailRule => "rule",
            Held::Destination => "destination",
        }
    }

    /// Its name in words.
    pub fn words(self) -> &'static str {
        match self {
            Held::Worker => "Worker",
            Held::Bucket => "bucket",
            Held::Domain => "custom domain",
            Held::Dns => "DNS record",
            Held::Route => "route",
            Held::EmailRouting => "Email Routing on",
            Held::MailRule => "mail rule",
            Held::Destination => "forward destination",
        }
    }
}

impl Step {
    /// Its name on the wire: `upload_worker`, `attach_domain`, …
    pub fn name(&self) -> &'static str {
        match self {
            Step::Ok { .. } => "ok",
            Step::Keep { .. } => "keep",
            Step::Conflict { .. } => "conflict",
            Step::Blocked { .. } => "blocked",
            Step::Pending { .. } => "pending",
            Step::Adopt { .. } => "adopt",
            Step::CreateBucket { .. } => "create_bucket",
            Step::LockBucket { .. } => "lock_bucket",
            Step::ExpireBucket { .. } => "expire_bucket",
            Step::DeleteBucket { .. } => "delete_bucket",
            Step::TidyBucket { .. } => "tidy_bucket",
            Step::UploadWorker { .. } => "upload_worker",
            Step::UploadCapabilityWorker { .. } => "upload_capability_worker",
            Step::EnableWorkersDev { .. } => "enable_workers_dev",
            Step::DisableWorkersDev { .. } => "disable_workers_dev",
            Step::AttachDomain { .. } => "attach_domain",
            Step::DetachDomain { .. } => "detach_domain",
            Step::AddDns { .. } => "add_dns",
            Step::RemoveDns { .. } => "remove_dns",
            Step::AddRoute { .. } => "add_route",
            Step::RemoveRoute { .. } => "remove_route",
            Step::RegisterClient { .. } => "register_client",
            Step::RemoveClient { .. } => "remove_client",
            Step::AddRelyingParty { .. } => "add_relying_party",
            Step::RemoveRelyingParty { .. } => "remove_relying_party",
            Step::EnableEmailRouting { .. } => "enable_email_routing",
            Step::DisableEmailRouting { .. } => "disable_email_routing",
            Step::SetMailRule { .. } => "set_mail_rule",
            Step::RemoveMailRule { .. } => "remove_mail_rule",
            Step::AddDestination { .. } => "add_destination",
            Step::RemoveDestination { .. } => "remove_destination",
        }
    }

    /// What applying it does. Nothing for a step that changes nothing; an adoption changes
    /// only pigeon's ledger (an update: what the account holds stays as it is).
    pub fn effects(&self) -> Vec<Effect> {
        match self {
            Step::Ok { .. }
            | Step::Keep { .. }
            | Step::Pending { .. }
            | Step::Conflict { .. }
            | Step::Blocked { .. } => {
                vec![]
            }
            Step::UploadWorker { replaces: true, .. }
            | Step::UploadCapabilityWorker { replaces: true, .. }
            | Step::AddRelyingParty { replaces: true, .. }
            | Step::SetMailRule { replaces: true, .. }
            | Step::LockBucket { replaces: true, .. }
            | Step::Adopt { .. } => vec![Effect::Update],
            Step::CreateBucket { .. }
            | Step::LockBucket { .. }
            | Step::UploadWorker { .. }
            | Step::UploadCapabilityWorker { .. }
            | Step::EnableWorkersDev { .. }
            | Step::AttachDomain { .. }
            | Step::AddDns { .. }
            | Step::AddRoute { .. }
            | Step::RegisterClient { .. }
            | Step::AddRelyingParty { .. }
            | Step::EnableEmailRouting { .. }
            | Step::SetMailRule { .. }
            | Step::AddDestination { .. } => vec![Effect::Create],
            // An expiry deletes every object in a day.
            Step::ExpireBucket { .. }
            | Step::DeleteBucket { .. }
            | Step::TidyBucket { .. }
            | Step::DisableWorkersDev { .. }
            | Step::DetachDomain { .. }
            | Step::RemoveDns { .. }
            | Step::RemoveRoute { .. }
            | Step::DisableEmailRouting { .. }
            | Step::RemoveMailRule { .. }
            | Step::RemoveDestination { .. } => vec![Effect::Delete],
            Step::RemoveClient { .. } | Step::RemoveRelyingParty { .. } => vec![Effect::Revoke],
        }
    }

    /// Whether applying it changes anything.
    pub fn changes(&self) -> bool {
        !self.effects().is_empty()
    }

    /// Whether it only makes or updates (no effect is destructive): what a delegate may
    /// approve under a grant.
    pub fn creates(&self) -> bool {
        self.changes() && !self.effects().iter().any(Effect::is_destructive)
    }

    /// Whether it stops the plan from being applied.
    pub fn stops(&self) -> bool {
        matches!(self, Step::Conflict { .. } | Step::Blocked { .. })
    }

    /// How the person is shown it: `stop`, `unchanged`, `notice`, `adopt` (the ledger takes
    /// what is there) or `change`.
    pub fn kind(&self) -> &'static str {
        match self {
            s if s.stops() => "stop",
            Step::Ok { .. } => "unchanged",
            Step::Keep { .. } | Step::Pending { .. } => "notice",
            Step::Adopt { .. } => "adopt",
            _ => "change",
        }
    }

    /// The observation keys ([`crate::Account::state`]) it depends on: its basis.
    pub fn observes(&self) -> Vec<String> {
        let k = |kind: &str, name: &str| format!("{kind}:{name}");
        match self {
            Step::Ok { .. }
            | Step::Keep { .. }
            | Step::Pending { .. }
            | Step::Conflict { .. }
            | Step::Blocked { .. } => {
                vec![]
            }
            Step::Adopt { what, name } => vec![k(what.key(), name)],
            Step::EnableEmailRouting { zone, .. } | Step::DisableEmailRouting { zone, .. } => {
                vec![k("routing", zone), k("mail_dns", zone)]
            }
            Step::SetMailRule { matches, .. } | Step::RemoveMailRule { matches, .. } => {
                vec![k("rule", matches)]
            }
            Step::AddDestination { email } | Step::RemoveDestination { email } => {
                vec![k("destination", email)]
            }
            Step::CreateBucket { name, .. } => vec![k("bucket", name)],
            Step::LockBucket { name, .. } => vec![k("lock", name)],
            Step::ExpireBucket { name } => vec![k("lifecycle", name)],
            Step::DeleteBucket { name } => vec![k("bucket", name), k("lifecycle", name)],
            Step::TidyBucket { name } => vec![k("tidy", name)],
            Step::UploadWorker { name, .. } | Step::UploadCapabilityWorker { name, .. } => {
                vec![k("worker", name)]
            }
            Step::EnableWorkersDev { name } | Step::DisableWorkersDev { name } => {
                vec![k("workers_dev", name)]
            }
            Step::AttachDomain { hostname, .. } | Step::DetachDomain { hostname, .. } => {
                vec![k("domain", hostname)]
            }
            Step::AddDns {
                name,
                kind,
                content,
                ..
            } => vec![k("dns", &crate::account::dns_key(name, kind, content))],
            Step::RemoveDns {
                name,
                kind,
                content,
                ..
            } => vec![k(
                "dns",
                &crate::account::dns_key(
                    name,
                    kind.as_deref().unwrap_or("AAAA"),
                    content.as_deref().unwrap_or_default(),
                ),
            )],
            Step::AddRoute { pattern, .. } | Step::RemoveRoute { pattern, .. } => {
                vec![k("route", pattern)]
            }
            Step::RegisterClient { redirect_uri, .. } | Step::RemoveClient { redirect_uri, .. } => {
                vec![k("client", redirect_uri)]
            }
            Step::AddRelyingParty { party, .. } => vec![k("party", &party.id)],
            Step::RemoveRelyingParty { id } => vec![k("party", id)],
        }
    }

    /// The step in words, for the card.
    pub fn line(&self) -> String {
        match self {
            Step::Ok { what, name } => format!("{what} {name} is as it should be"),
            Step::Keep { what, name, why } => format!("keep {what} {name}: {why}"),
            Step::Conflict { what, name, why } => format!("stop: {what} {name}: {why}"),
            Step::Blocked { why } => format!("stop: {why}"),
            Step::Pending { what, name, why } => format!("waits: {what} {name}: {why}"),
            Step::Adopt { what, name } => format!(
                "adopt {} {name}: it is there as the plan wants it; pigeon's ledger takes it, \
                 and nothing in the account changes",
                what.words()
            ),
            Step::CreateBucket { name, jurisdiction } => match jurisdiction {
                Some(j) => format!("create bucket {name} ({j})"),
                None => format!("create bucket {name}"),
            },
            Step::LockBucket {
                name,
                retention_days,
                ..
            } => match retention_days {
                Some(d) => {
                    format!("lock bucket {name}: nothing in it overwritten or deleted for {d} days")
                }
                None => format!("lock bucket {name}: nothing in it ever overwritten or deleted"),
            },
            Step::ExpireBucket { name } => format!(
                "expire bucket {name}: every object in it deleted a day after it was written, \
                 so a later proposal can delete the bucket"
            ),
            Step::DeleteBucket { name } => {
                format!("delete bucket {name}, no longer bound and its objects expired")
            }
            Step::TidyBucket { name } => format!(
                "tidy bucket {name}: unfinished uploads aborted and ingest/stage/ \
                 deleted after {TIDY_DAYS} days (its other lifecycle rules kept)"
            ),
            Step::UploadWorker {
                name,
                replaces,
                executor,
                importer,
                transcoder,
                imported,
                ..
            } => {
                let mut line = if *replaces {
                    format!("upload a new version of Worker {name}")
                } else {
                    format!("upload Worker {name}")
                };
                if !imported.is_empty() {
                    line.push_str(&format!(
                        ", reading the imported bucket(s) {} (never served)",
                        imported.join(", ")
                    ));
                }
                for (whose, x) in [
                    ("executor", executor.as_ref()),
                    ("importer", importer.as_deref()),
                    ("transcoder", transcoder.as_ref().map(|t| &t.object)),
                ] {
                    if let Some(x) = x {
                        line.push_str(&if x.migrate {
                            format!(
                                ", making its {whose}'s Durable Object {} (migration {})",
                                x.class, x.tag
                            )
                        } else {
                            format!(", with its {whose}'s Durable Object {}", x.class)
                        });
                    }
                }
                if let Some(t) = transcoder {
                    line.push_str(&format!(", which starts the container image {}", t.image));
                }
                line
            }
            Step::UploadCapabilityWorker {
                capability,
                version,
                name,
                ..
            } => format!("upload {capability} {version} as its own Worker {name}"),
            Step::EnableWorkersDev { name } => format!("turn on {name}'s workers.dev address"),
            Step::DisableWorkersDev { name } => format!("turn off {name}'s workers.dev address"),
            Step::AttachDomain {
                hostname, worker, ..
            } => format!("serve {hostname} from Worker {worker}"),
            Step::DetachDomain { hostname, worker } => {
                format!("stop serving {hostname} from Worker {worker}")
            }
            Step::AddDns {
                name,
                kind,
                content,
                proxied,
                ..
            } => format!(
                "add DNS record {kind} {name} {content}{}",
                if *proxied { ", proxied" } else { "" }
            ),
            Step::RemoveDns {
                name,
                kind: Some(kind),
                content: Some(content),
                ..
            } => format!("remove DNS record {kind} {name} {content}"),
            Step::RemoveDns { name, .. } => format!("remove DNS record {name}"),
            Step::AddRoute {
                pattern, worker, ..
            } => {
                format!("route {pattern} to Worker {worker}")
            }
            Step::RemoveRoute { pattern, worker } => {
                format!("remove the route {pattern} to Worker {worker}")
            }
            Step::RegisterClient { origin, .. } => {
                format!("register the console at {origin} as an OAuth client of the platform")
            }
            Step::RemoveClient { redirect_uri, .. } => {
                format!("forget the OAuth client for {redirect_uri}: its tokens stop working")
            }
            Step::AddRelyingParty { party, replaces } => format!(
                "{} passkeys for {} on {}",
                if *replaces { "accept" } else { "make" },
                party.id,
                party.origins.join(", ")
            ),
            Step::RemoveRelyingParty { id } => {
                format!("stop accepting passkeys made for {id}")
            }
            Step::EnableEmailRouting { zone, adds, .. } if adds.is_empty() => format!(
                "turn on Email Routing for {zone}: the provider adds its MX, SPF and DKIM records"
            ),
            Step::EnableEmailRouting { zone, adds, .. } => format!(
                "turn on Email Routing for {zone}: the provider adds {}",
                adds.iter()
                    .map(crate::mail::record_line)
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
            Step::DisableEmailRouting { zone, removes, .. } if removes.is_empty() => format!(
                "turn off Email Routing for {zone}: the provider removes its MX and SPF records"
            ),
            Step::DisableEmailRouting { zone, removes, .. } => format!(
                "turn off Email Routing for {zone}: the provider removes {}",
                removes
                    .iter()
                    .map(crate::mail::record_line)
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
            Step::SetMailRule {
                matches, worker, ..
            } => match matches.strip_prefix("*@") {
                Some(zone) => {
                    format!("send mail to every address @{zone} (the catch-all) to Worker {worker}")
                }
                None => format!("send mail to {matches} to Worker {worker}"),
            },
            Step::RemoveMailRule {
                matches, action, ..
            } => match matches.strip_prefix("*@") {
                Some(zone) => {
                    format!("turn the catch-all of {zone} off ({action}): its mail is dropped")
                }
                None => format!("remove the rule for {matches} ({action})"),
            },
            Step::AddDestination { email } => {
                format!("add forward destination {email}: the provider emails it a link to verify")
            }
            Step::RemoveDestination { email } => {
                format!("remove forward destination {email}: nothing is forwarded to it")
            }
        }
    }
}
