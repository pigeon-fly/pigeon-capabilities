//! What the host reports exists in a space's account ([`Account`]), and what pigeon made there
//! ([`Ledger`]). Both are the host's to read; this crate only compares them with what the
//! record wants (design.md, "A space's life": anything with pigeon's names that the ledger does
//! not hold is a conflict, listed and never touched).
//!
//! Every step names what it depends on as an observation key ([`crate::Step::observes`]):
//! `worker:<name>`, `workers_dev:<name>`, `bucket:<name>`, `domain:<host>`, `dns:<name>`,
//! `route:<pattern>`, `client:<redirect uri>`, `party:<rp id>`, `zone:<name>`, and for mail
//! `routing:<zone>`, `mail_dns:<zone>`, `rule:<matcher>` (`*@zone` for the catch-all,
//! `local@zone` for an address) and `destination:<address>`.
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
    /// Its Durable Object migration tag, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migration_tag: Option<String>,
}

/// An R2 bucket's lock, as read: one rule over the whole bucket, or none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenLock {
    pub bucket: String,
    /// Whether a rule covering every key is enabled, and for how long it holds; `None` with
    /// `locked`: for ever.
    pub locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_days: Option<u32>,
}

/// A Workers custom domain: the hostname and the Worker it serves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenDomain {
    pub hostname: String,
    pub worker: String,
}

fn mail_kind(kind: &str) -> bool {
    kind.eq_ignore_ascii_case("MX") || kind.eq_ignore_ascii_case("TXT")
}

/// How the ledger names a DNS record pigeon added: a web record by its name alone (one a name);
/// an MX or TXT record, of which a name holds several, as `<name> <TYPE> <content>`.
pub fn dns_key(name: &str, kind: &str, content: &str) -> String {
    if mail_kind(kind) {
        format!("{name} {} {content}", kind.to_ascii_uppercase())
    } else {
        name.to_owned()
    }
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

/// Email Routing on a zone, as the host reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenRouting {
    /// The zone's name.
    pub zone: String,
    /// Whether Email Routing is on.
    #[serde(default)]
    pub enabled: bool,
    /// The DNS records Email Routing needs on the zone, as the provider names them (its MX, SPF
    /// and DKIM): what it writes when it is turned on. Empty when it named none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<SeenDns>,
}

/// An Email Routing rule: what it matches, and where it sends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenRule {
    /// `*@zone` for the zone's catch-all, else the literal address it matches.
    pub matches: String,
    /// The Worker it sends to, if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// The addresses it forwards to, if it does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forward: Vec<String>,
    #[serde(default)]
    pub enabled: bool,
}

impl SeenRule {
    /// What it does, in a few stable words: `worker <name>`, `forward <a> <b>` or `drop`, with
    /// ` (off)` when it is disabled.
    pub fn action(&self) -> String {
        let what = match (&self.worker, self.forward.is_empty()) {
            (Some(w), _) => format!("worker {w}"),
            (None, false) => format!("forward {}", self.forward.join(" ")),
            (None, true) => "drop".to_owned(),
        };
        if self.enabled {
            what
        } else {
            format!("{what} (off)")
        }
    }

    /// Whether it sends mail on to Worker `worker`, and is on.
    pub fn sends_to(&self, worker: &str) -> bool {
        self.enabled && self.worker.as_deref() == Some(worker) && self.forward.is_empty()
    }

    /// Whether it does nothing: off, or on and dropping (a zone's catch-all as the provider
    /// first makes it).
    pub fn idle(&self) -> bool {
        !self.enabled || (self.worker.is_none() && self.forward.is_empty())
    }
}

/// A forward destination address of the account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenDestination {
    pub email: String,
    /// Whether the address has opened the link the provider emailed it.
    #[serde(default)]
    pub verified: bool,
}

/// What another of pigeon's ledgers in this account holds and this space's plan may take over
/// when it wants the same name (at a cutover: the old instance's rows). A Worker or bucket
/// that exists but no ledger holds is never adopted by its name alone: its content cannot be
/// compared, so it stays a conflict.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Adoptable {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buckets: Vec<String>,
}

impl Adoptable {
    pub fn worker(&self, name: &str) -> bool {
        self.workers.iter().any(|w| w == name)
    }
    pub fn bucket(&self, name: &str) -> bool {
        self.buckets.iter().any(|b| b == name)
    }
}

/// What exists now: in the space's account (zones, Workers, buckets, custom domains, DNS,
/// routes, Email Routing, its rules and forward destinations) and in the platform (OAuth
/// clients, passkey relying parties).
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
    /// Email Routing, per zone read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routing: Vec<SeenRouting>,
    /// Email Routing rules, of every zone read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<SeenRule>,
    /// The lock of each bucket whose lock was read (the audit bucket).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locks: Vec<SeenLock>,
    /// The account's forward destination addresses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub destinations: Vec<SeenDestination>,
    /// The buckets read whose lifecycle expires every object (plan.md S5: imported buckets
    /// being removed; only those are read).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expiring: Vec<String>,
    /// The content buckets read whose lifecycle holds pigeon's tidy rules as they should be
    /// (0.18.0, [`crate::Step::TidyBucket`]; only a hydrating space's content bucket is read).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tidy: Vec<String>,
    /// The other lifecycle rules of each content bucket read, as the provider answered them:
    /// written back as they are beside pigeon's (a provider's write replaces every rule).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lifecycles: Vec<SeenRules>,
    /// The space's Artifacts namespace, repositories, Queue and subscriptions, when the record
    /// keeps its repository in Artifacts and they were read (plan.md A1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifacts: Option<crate::artifacts::SeenArtifacts>,
}

/// A bucket's lifecycle rules that are not pigeon's, as read (0.18.0).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenRules {
    pub bucket: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<serde_json::Value>,
}

/// A content bucket whose lifecycle holds pigeon's tidy rules (`tidy:<bucket>`, 0.18.0).
pub const TIDY: &str = "tidy";

/// What is absent answers as this.
pub const ABSENT: &str = "absent";
/// A bucket whose lifecycle expires every object (`lifecycle:<bucket>`, plan.md S5).
pub const EXPIRE: &str = "expire";

impl Account {
    pub fn worker(&self, name: &str) -> Option<&SeenWorker> {
        self.workers.iter().find(|w| w.name == name)
    }

    pub fn domain(&self, host: &str) -> Option<&SeenDomain> {
        self.domains
            .iter()
            .find(|d| d.hostname.eq_ignore_ascii_case(host))
    }

    /// The web record at `name` (any but MX and TXT, which mail mirrors share names with).
    pub fn dns_named(&self, name: &str) -> Option<&SeenDns> {
        self.dns
            .iter()
            .find(|d| d.name.eq_ignore_ascii_case(name) && !mail_kind(&d.kind))
    }

    /// The record a ledger key names ([`dns_key`]).
    pub fn dns_by_key(&self, key: &str) -> Option<&SeenDns> {
        let mut parts = key.splitn(3, ' ');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(name), Some(kind), Some(content)) => self.dns.iter().find(|d| {
                d.name.eq_ignore_ascii_case(name)
                    && d.kind.eq_ignore_ascii_case(kind)
                    && crate::mail::txt_value(&d.content).eq_ignore_ascii_case(content)
            }),
            _ => self.dns_named(key),
        }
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

    /// The account's Email Routing as a read with `record` gives it: for each name `record`
    /// lends for mail under a zone it holds, the name's routing (its MX and SPF,
    /// `DnsRecord::mail`; on when the zone's DNS holds them), where the read has none; and none
    /// for a name under a zone that `record` does not lend for mail. A read names a lent name's
    /// routing only for the record it read with, and the executor reads again with the
    /// proposal's record: a proposal planned on a snapshot read before a name was lent for mail,
    /// or while it still was, then plans, and digests, as the executor's plan after reading
    /// with it.
    pub fn with_lent_mail(&self, record: &pigeon_spaces::Record) -> Account {
        let mut a = self.clone();
        let lent: Vec<String> = record
            .lend
            .iter()
            .filter(|l| l.uses.iter().any(|u| u == "mail"))
            .filter_map(|l| {
                let zone = l.zone.as_deref().or(record.primary_zone())?;
                Some(format!("{}.{zone}", l.name).to_ascii_lowercase())
            })
            .collect();
        let zones: Vec<String> = a
            .zones
            .iter()
            .map(|z| z.name.to_ascii_lowercase())
            .collect();
        a.routing.retain(|r| {
            let name = r.zone.to_ascii_lowercase();
            zones.contains(&name) || lent.contains(&name)
        });
        for l in record
            .lend
            .iter()
            .filter(|l| l.uses.iter().any(|u| u == "mail"))
        {
            let Some(zone) = l.zone.as_deref().or(record.primary_zone()) else {
                continue;
            };
            let name = format!("{}.{zone}", l.name).to_ascii_lowercase();
            if !a.zones.iter().any(|z| z.name.eq_ignore_ascii_case(zone))
                || a.routing_of(&name).is_some()
            {
                continue;
            }
            let records: Vec<SeenDns> = pigeon_spaces_names::plan::DnsRecord::mail(&name)
                .iter()
                .map(|d| SeenDns {
                    name: d.name.clone(),
                    kind: d.kind.clone(),
                    content: d.content.clone(),
                    proxied: d.proxied,
                })
                .collect();
            let enabled = records
                .iter()
                .all(|w| a.dns.iter().any(|h| crate::mail::same(w, h)));
            a.routing.push(SeenRouting {
                zone: name,
                enabled,
                records,
            });
        }
        a
    }

    /// Email Routing on `zone`, if it was read.
    pub fn routing_of(&self, zone: &str) -> Option<&SeenRouting> {
        self.routing
            .iter()
            .find(|r| r.zone.eq_ignore_ascii_case(zone))
    }

    /// The rule matching `matches` (`*@zone` or an address).
    pub fn rule(&self, matches: &str) -> Option<&SeenRule> {
        self.rules
            .iter()
            .find(|r| r.matches.eq_ignore_ascii_case(matches))
    }

    pub fn destination(&self, email: &str) -> Option<&SeenDestination> {
        self.destinations
            .iter()
            .find(|d| d.email.eq_ignore_ascii_case(email))
    }

    /// The zone's mail records: its MX and SPF at the apex, and its DKIM keys
    /// (`*._domainkey.zone`).
    pub fn mail_dns(&self, zone: &str) -> Vec<&SeenDns> {
        self.dns
            .iter()
            .filter(|d| crate::mail::is_mail_record(zone, d))
            .collect()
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
            "lock" => match self.locks.iter().find(|l| l.bucket == name) {
                Some(SeenLock {
                    locked: true,
                    retention_days: Some(d),
                    ..
                }) => format!("{d} days"),
                Some(SeenLock { locked: true, .. }) => "indefinite".into(),
                Some(_) => "none".into(),
                None => absent(),
            },
            // An imported bucket being removed (plan.md S5), or a bucket being deleted (plan.md W, rollout 5):
            // `expire` once its rule is seen.
            "lifecycle" => {
                if !self.buckets.iter().any(|b| b == name) {
                    absent()
                } else if self.expiring.iter().any(|b| b == name) {
                    EXPIRE.into()
                } else {
                    "none".into()
                }
            }
            // A hydrating space's content bucket (0.18.0): `tidy` once pigeon's rules are seen.
            "tidy" => {
                if !self.buckets.iter().any(|b| b == name) {
                    absent()
                } else if self.tidy.iter().any(|b| b == name) {
                    TIDY.into()
                } else {
                    "none".into()
                }
            }
            "bucket" => {
                if self.buckets.iter().any(|b| b == name) {
                    "present".into()
                } else {
                    absent()
                }
            }
            "domain" => self.domain(name).map_or_else(absent, |d| d.worker.clone()),
            "dns" => self.dns_by_key(name).map_or_else(absent, |d| {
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
            "routing" => self
                .routing_of(name)
                .map_or_else(absent, |r| if r.enabled { "on" } else { "off" }.to_owned()),
            "mail_dns" => {
                let mut lines: Vec<String> = self
                    .mail_dns(name)
                    .iter()
                    .map(|d| crate::mail::record_line(d))
                    .collect();
                if lines.is_empty() {
                    return absent();
                }
                lines.sort();
                lines.join("; ")
            }
            "rule" => self.rule(name).map_or_else(absent, SeenRule::action),
            "destination" => self.destination(name).map_or_else(absent, |d| {
                if d.verified { "verified" } else { "unverified" }.to_owned()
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
    /// Zones whose Email Routing pigeon turned on (or adopted).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub email_routing: Vec<String>,
    /// Email Routing rules pigeon set, by what they match (`*@zone`, `local@zone`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mail_rules: Vec<String>,
    /// Forward destination addresses pigeon added.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub destinations: Vec<String>,
}

/// What an adopted Worker's digest is kept as: pigeon did not upload what runs, so its next
/// plan uploads a new version.
pub const ADOPTED: &str = "adopted";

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
            // A lock is a setting of a bucket pigeon made: the ledger already holds it.
            S::LockBucket { .. } => {}
            // An imported bucket is the account's, never pigeon's (plan.md S5).
            S::ExpireBucket { .. } => {}
            // A bucket the space made, deleted (plan.md W, rollout 5), leaves the ledger; an imported one
            // was never in it.
            S::DeleteBucket { name } => drop(&mut l.buckets, name),
            // A bucket's lifecycle is a setting of it, as its lock is.
            S::TidyBucket { .. } => {}
            S::EnableWorkersDev { name } => add(&mut l.workers_dev, name),
            S::DisableWorkersDev { name } => drop(&mut l.workers_dev, name),
            S::AttachDomain { hostname, .. } => add(&mut l.domains, hostname),
            S::DetachDomain { hostname, .. } => drop(&mut l.domains, hostname),
            S::AddDns {
                name,
                kind,
                content,
                ..
            } => add(&mut l.dns, &dns_key(name, kind, content)),
            S::RemoveDns {
                name,
                kind,
                content,
                ..
            } => drop(
                &mut l.dns,
                &dns_key(
                    name,
                    kind.as_deref().unwrap_or("AAAA"),
                    content.as_deref().unwrap_or_default(),
                ),
            ),
            S::AddRoute { pattern, .. } => add(&mut l.routes, pattern),
            S::RemoveRoute { pattern, .. } => drop(&mut l.routes, pattern),
            S::RegisterClient { redirect_uri, .. } => add(&mut l.clients, redirect_uri),
            S::RemoveClient { redirect_uri, .. } => drop(&mut l.clients, redirect_uri),
            S::AddRelyingParty { party, .. } => add(&mut l.parties, &party.id),
            S::RemoveRelyingParty { id } => drop(&mut l.parties, id),
            S::EnableEmailRouting { zone, .. } => add(&mut l.email_routing, zone),
            S::DisableEmailRouting { zone, .. } => drop(&mut l.email_routing, zone),
            S::SetMailRule { matches, .. } => add(&mut l.mail_rules, matches),
            S::RemoveMailRule { matches, .. } => drop(&mut l.mail_rules, matches),
            S::AddDestination { email } => add(&mut l.destinations, email),
            S::RemoveDestination { email } => drop(&mut l.destinations, email),
            S::Adopt { what, name } => {
                use crate::step::Held as H;
                match what {
                    H::Worker => {
                        l.workers
                            .entry(name.clone())
                            .or_insert_with(|| ADOPTED.to_owned());
                    }
                    H::Bucket => add(&mut l.buckets, name),
                    H::Domain => add(&mut l.domains, name),
                    H::Dns => add(&mut l.dns, name),
                    H::Route => add(&mut l.routes, name),
                    H::EmailRouting => add(&mut l.email_routing, name),
                    H::MailRule => add(&mut l.mail_rules, name),
                    H::Destination => add(&mut l.destinations, name),
                }
            }
            S::Ok { .. }
            | S::Keep { .. }
            | S::Pending { .. }
            | S::Conflict { .. }
            | S::Blocked { .. } => {}
        }
        l
    }
}
