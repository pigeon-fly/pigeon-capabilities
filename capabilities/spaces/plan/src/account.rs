//! What the host reports exists in a space's account ([`Account`]), and what pigeon made there
//! ([`Ledger`]). Both are the host's to read; this crate only compares them with what the
//! record wants (design.md, "A space's life": anything with pigeon's names that the ledger does
//! not hold is a conflict, listed and never touched).
//!
//! Every step names what it depends on as an observation key ([`crate::Step::observes`]):
//! `worker:<name>`, `workers_dev:<name>`, `bucket:<name>`, `domain:<host>`, `dns:<name>`,
//! `route:<pattern>`, `client:<redirect uri>`, `party:<rp id>`, `zone:<name>`.
//! [`Account::state`] answers each from what the host reads, so the executor can check a
//! subject's basis again before it runs: a step's subject goes stale only when what *it*
//! touches changed.

use std::collections::BTreeMap;

use pigeon_identity_passkeys::RelyingParty;
use pigeon_kit::change::Digest;
use pigeon_kit::{Observed, Problems};
use serde::{Deserialize, Serialize};

/// A zone in the account, as the host reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenZone {
    pub name: String,
    pub id: String,
    /// Its nameservers are live (Cloudflare's `active`).
    #[serde(default)]
    pub active: bool,
}

/// A Worker in the account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenWorker {
    pub name: String,
    /// Whether its workers.dev address is on.
    #[serde(default)]
    pub workers_dev: bool,
}

/// A Workers custom domain: the hostname and the Worker it serves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenDomain {
    pub hostname: String,
    pub worker: String,
}

/// A DNS record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenDns {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub content: String,
    #[serde(default)]
    pub proxied: bool,
}

/// A Worker route.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenRoute {
    pub pattern: String,
    pub worker: String,
}

/// An OAuth client the platform keeps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenClient {
    pub client_id: String,
    pub redirect_uri: String,
}

/// What exists now: in the space's account (zones, Workers, buckets, custom domains, DNS,
/// routes) and in the platform (OAuth clients, passkey relying parties).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    /// The account read; none when the space has no account linked now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// The account's workers.dev subdomain, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workers_dev: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<SeenZone>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workers: Vec<SeenWorker>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buckets: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<SeenDomain>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dns: Vec<SeenDns>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<SeenRoute>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clients: Vec<SeenClient>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parties: Vec<RelyingParty>,
}

/// What is absent answers as this.
pub const ABSENT: &str = "absent";

impl Account {
    pub fn worker(&self, name: &str) -> Option<&SeenWorker> {
        self.workers.iter().find(|w| w.name == name)
    }

    pub fn domain(&self, host: &str) -> Option<&SeenDomain> {
        self.domains
            .iter()
            .find(|d| d.hostname.eq_ignore_ascii_case(host))
    }

    pub fn dns_named(&self, name: &str) -> Option<&SeenDns> {
        self.dns.iter().find(|d| d.name.eq_ignore_ascii_case(name))
    }

    pub fn route(&self, pattern: &str) -> Option<&SeenRoute> {
        self.routes.iter().find(|r| r.pattern == pattern)
    }

    pub fn client(&self, redirect_uri: &str) -> Option<&SeenClient> {
        self.clients.iter().find(|c| c.redirect_uri == redirect_uri)
    }

    pub fn party(&self, id: &str) -> Option<&RelyingParty> {
        self.parties.iter().find(|p| p.id == id)
    }

    /// The account's zone `host` is in: the longest zone name it is under.
    pub fn zone_of(&self, host: &str) -> Option<&SeenZone> {
        let host = host.to_ascii_lowercase();
        self.zones
            .iter()
            .filter(|z| pigeon_spaces::record::in_zone(&host, &z.name))
            .max_by_key(|z| z.name.len())
    }

    /// What the observation `what` (an observation key) holds now: a short, stable text, or
    /// [`ABSENT`].
    pub fn state(&self, what: &str) -> String {
        let absent = || ABSENT.to_owned();
        let Some((kind, name)) = what.split_once(':') else {
            return absent();
        };
        match kind {
            "worker" => self.worker(name).map_or_else(absent, |_| "present".into()),
            "workers_dev" => self.worker(name).map_or_else(absent, |w| {
                if w.workers_dev { "on" } else { "off" }.to_owned()
            }),
            "bucket" => {
                if self.buckets.iter().any(|b| b == name) {
                    "present".into()
                } else {
                    absent()
                }
            }
            "domain" => self.domain(name).map_or_else(absent, |d| d.worker.clone()),
            "dns" => self.dns_named(name).map_or_else(absent, |d| {
                format!(
                    "{} {}{}",
                    d.kind,
                    d.content,
                    if d.proxied { " proxied" } else { "" }
                )
            }),
            "route" => self.route(name).map_or_else(absent, |r| r.worker.clone()),
            "client" => self
                .client(name)
                .map_or_else(absent, |c| c.client_id.clone()),
            "party" => self.party(name).map_or_else(absent, |p| {
                let mut o = p.origins.clone();
                o.sort();
                o.join(" ")
            }),
            "zone" => self
                .zones
                .iter()
                .find(|z| z.name == name)
                .map_or_else(absent, |z| {
                    format!("{} {}", z.id, if z.active { "active" } else { "pending" })
                }),
            _ => absent(),
        }
    }

    /// Each of `whats` as an [`Observed`], from what the account holds now.
    pub fn observe<'a>(&self, whats: impl IntoIterator<Item = &'a str>) -> Vec<Observed> {
        whats
            .into_iter()
            .map(|w| Observed::new(w, self.state(w)))
            .collect()
    }
}

/// What pigeon made for a space, kept by the host beside its record. Only what it lists is
/// pigeon's to change or remove.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ledger {
    /// Workers pigeon uploaded, with the digest of what it last uploaded.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub workers: BTreeMap<String, String>,
    /// Workers whose workers.dev address pigeon turned on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workers_dev: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buckets: Vec<String>,
    /// Custom domains pigeon attached.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<String>,
    /// DNS records pigeon added, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dns: Vec<String>,
    /// Worker routes pigeon added, by pattern.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<String>,
    /// OAuth clients pigeon registered, by redirect URI.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clients: Vec<String>,
    /// Passkey relying parties pigeon added, by RP ID.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parties: Vec<String>,
}

/// The kind a ledger's digest is taken as.
pub const LEDGER_KIND: &str = "spaces.plan.ledger";

fn add(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|x| x == item) {
        list.push(item.to_owned());
        list.sort();
    }
}

fn drop(list: &mut Vec<String>, item: &str) {
    list.retain(|x| x != item);
}

impl Ledger {
    /// Its digest.
    pub fn digest(&self) -> Result<Digest, Problems> {
        Digest::of_typed(LEDGER_KIND, self)
    }

    /// Whether pigeon uploaded Worker `name`.
    pub fn has_worker(&self, name: &str) -> bool {
        self.workers.contains_key(name)
    }

    /// Whether it holds nothing.
    pub fn is_empty(&self) -> bool {
        *self == Ledger::default()
    }

    /// The ledger once `step` has been done: what it made is pigeon's, what it removed no
    /// longer is.
    pub fn after(&self, step: &crate::Step) -> Ledger {
        use crate::Step as S;
        let mut l = self.clone();
        match step {
            S::UploadWorker { name, module, .. }
            | S::UploadCapabilityWorker { name, module, .. } => {
                l.workers.insert(name.clone(), module.clone());
            }
            S::CreateBucket { name, .. } => add(&mut l.buckets, name),
            S::EnableWorkersDev { name } => add(&mut l.workers_dev, name),
            S::DisableWorkersDev { name } => drop(&mut l.workers_dev, name),
            S::AttachDomain { hostname, .. } => add(&mut l.domains, hostname),
            S::DetachDomain { hostname, .. } => drop(&mut l.domains, hostname),
            S::AddDns { name, .. } => add(&mut l.dns, name),
            S::RemoveDns { name, .. } => drop(&mut l.dns, name),
            S::AddRoute { pattern, .. } => add(&mut l.routes, pattern),
            S::RemoveRoute { pattern, .. } => drop(&mut l.routes, pattern),
            S::RegisterClient { redirect_uri, .. } => add(&mut l.clients, redirect_uri),
            S::RemoveClient { redirect_uri, .. } => drop(&mut l.clients, redirect_uri),
            S::AddRelyingParty { party, .. } => add(&mut l.parties, &party.id),
            S::RemoveRelyingParty { id } => drop(&mut l.parties, id),
            S::Ok { .. } | S::Keep { .. } | S::Conflict { .. } | S::Blocked { .. } => {}
        }
        l
    }
}
