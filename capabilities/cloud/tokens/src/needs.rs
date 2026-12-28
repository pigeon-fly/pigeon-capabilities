//! What a plan's steps need of Cloudflare: permission groups, by their API names, at account
//! scope and on the zones the steps touch ([`needs`]); and what re-planning reads
//! ([`Needs::read`]).
//!
//! The table is [`step_groups`], an exhaustive match over [`Step`]: a new step does not compile
//! until it says what it needs. Steps that change nothing in the account (`ok`, `keep`,
//! `conflict`, `blocked`, `pending`, `adopt`) and the platform's own steps (the console's OAuth
//! client and passkey relying party) need nothing of Cloudflare.

use std::collections::{BTreeMap, BTreeSet};

use pigeon_kit::{Problem, Problems};
use pigeon_spaces_plan::Step;
use pigeon_spaces_plan::account::SeenZone;
use pigeon_spaces_plan::artifacts::ArtifactsStep;
use serde::{Deserialize, Serialize};

use crate::codes;

/// Cloudflare's permission group names (`GET /accounts/{id}/tokens/permission_groups`).
pub mod group {
    /// Reading the account's settings and details.
    pub const ACCOUNT_SETTINGS_READ: &str = "Account Settings Read";
    /// Reading Workers, their settings and workers.dev addresses.
    pub const WORKERS_SCRIPTS_READ: &str = "Workers Scripts Read";
    /// Uploading Workers, their workers.dev addresses and custom domains.
    pub const WORKERS_SCRIPTS_WRITE: &str = "Workers Scripts Write";
    /// Listing R2 buckets.
    pub const R2_READ: &str = "Workers R2 Storage Read";
    /// Creating R2 buckets.
    pub const R2_WRITE: &str = "Workers R2 Storage Write";
    /// Forward destinations.
    pub const MAIL_ADDRESSES_READ: &str = "Email Routing Addresses Read";
    /// Adding and removing forward destinations.
    pub const MAIL_ADDRESSES_WRITE: &str = "Email Routing Addresses Write";
    /// The zone itself.
    pub const ZONE_READ: &str = "Zone Read";
    /// DNS records.
    pub const DNS_READ: &str = "DNS Read";
    /// Adding and removing DNS records.
    pub const DNS_WRITE: &str = "DNS Write";
    /// Worker routes.
    pub const ROUTES_READ: &str = "Workers Routes Read";
    /// Adding and removing Worker routes.
    pub const ROUTES_WRITE: &str = "Workers Routes Write";
    /// Zone settings, Email Routing's status among them.
    pub const ZONE_SETTINGS_READ: &str = "Zone Settings Read";
    /// Turning Email Routing on and off.
    pub const ZONE_SETTINGS_WRITE: &str = "Zone Settings Write";
    /// Email Routing rules and the catch-all.
    pub const MAIL_RULES_READ: &str = "Email Routing Rules Read";
    /// Setting and removing Email Routing rules.
    pub const MAIL_RULES_WRITE: &str = "Email Routing Rules Write";
    /// Artifacts namespaces, repositories and their logs (plan.md A1).
    pub const ARTIFACTS_READ: &str = "Artifacts Read";
    /// Making namespaces, repositories, forks and repositories' git tokens.
    pub const ARTIFACTS_EDIT: &str = "Artifacts Edit";
    /// Queues, their consumers and event subscriptions.
    pub const QUEUES_READ: &str = "Queues Read";
    /// Making Queues, consumers and event subscriptions.
    pub const QUEUES_WRITE: &str = "Queues Write";
    /// Making a container image ready and making container applications.
    pub const CONTAINERS_WRITE: &str = "Workers Containers Write";
}

use group::*;

/// What re-planning reads at account scope: the Workers, buckets and forward destinations.
pub const READ_ACCOUNT: &[&str] = &[
    ACCOUNT_SETTINGS_READ,
    WORKERS_SCRIPTS_READ,
    R2_READ,
    MAIL_ADDRESSES_READ,
];

/// What re-planning reads on each zone: the zone, its DNS, routes, settings and mail rules.
pub const READ_ZONE: &[&str] = &[
    ZONE_READ,
    DNS_READ,
    ROUTES_READ,
    ZONE_SETTINGS_READ,
    MAIL_RULES_READ,
];

/// Where a permission group applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// The account: `com.cloudflare.api.account`.
    Account,
    /// One zone: `com.cloudflare.api.account.zone`.
    Zone,
}

impl Scope {
    /// Its scope key in a permission group's `scopes`, and the stem of its resource keys.
    pub fn key(self) -> &'static str {
        match self {
            Scope::Account => "com.cloudflare.api.account",
            Scope::Zone => "com.cloudflare.api.account.zone",
        }
    }
}

/// Which zone a step's zone groups apply to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneOf<'a> {
    /// The step touches no zone.
    None,
    /// The step names its zone's id.
    Id(&'a str),
    /// The step names a hostname or route pattern; its zone is the account's zone that holds
    /// it (the longest name that matches).
    Host(&'a str),
}

/// What one step needs: groups at account scope, groups on its zone, and which zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepGroups<'a> {
    pub account: &'static [&'static str],
    pub zone: &'static [&'static str],
    pub zone_of: ZoneOf<'a>,
}

const NONE: StepGroups<'static> = StepGroups {
    account: &[],
    zone: &[],
    zone_of: ZoneOf::None,
};

fn account(groups: &'static [&'static str]) -> StepGroups<'static> {
    StepGroups {
        account: groups,
        ..NONE
    }
}

fn zone<'a>(
    account: &'static [&'static str],
    zone: &'static [&'static str],
    zone_of: ZoneOf<'a>,
) -> StepGroups<'a> {
    StepGroups {
        account,
        zone,
        zone_of,
    }
}

/// A custom domain: the Worker's (account), and the zone it serves on, where Cloudflare
/// writes the DNS record for it.
const DOMAIN_ZONE: &[&str] = &[ROUTES_WRITE, DNS_WRITE];

/// The table: what each step needs. Every touched zone also gets `Zone Read` (in [`needs`]).
pub fn step_groups(step: &Step) -> StepGroups<'_> {
    match step {
        // Changes nothing in the account: an adoption changes only pigeon's ledger.
        Step::Ok { .. }
        | Step::Keep { .. }
        | Step::Conflict { .. }
        | Step::Blocked { .. }
        | Step::Pending { .. }
        | Step::Adopt { .. } => NONE,
        Step::CreateBucket { .. }
        | Step::LockBucket { .. }
        | Step::ExpireBucket { .. }
        | Step::TidyBucket { .. }
        | Step::DeleteBucket { .. } => account(&[R2_WRITE]),
        // Its upload also makes the container's image ready and the container application.
        Step::UploadWorker {
            transcoder: Some(_),
            ..
        } => account(&[WORKERS_SCRIPTS_WRITE, CONTAINERS_WRITE]),
        Step::UploadWorker { .. }
        | Step::UploadCapabilityWorker { .. }
        | Step::EnableWorkersDev { .. }
        | Step::DisableWorkersDev { .. } => account(&[WORKERS_SCRIPTS_WRITE]),
        Step::AttachDomain { zone_id, .. } => {
            zone(&[WORKERS_SCRIPTS_WRITE], DOMAIN_ZONE, ZoneOf::Id(zone_id))
        }
        Step::DetachDomain { hostname, .. } => zone(
            &[WORKERS_SCRIPTS_WRITE],
            DOMAIN_ZONE,
            ZoneOf::Host(hostname),
        ),
        Step::AddDns { zone_id, .. } | Step::RemoveDns { zone_id, .. } => {
            zone(&[], &[DNS_WRITE], ZoneOf::Id(zone_id))
        }
        Step::AddRoute { zone_id, .. } => zone(&[], &[ROUTES_WRITE], ZoneOf::Id(zone_id)),
        Step::RemoveRoute { pattern, .. } => zone(&[], &[ROUTES_WRITE], ZoneOf::Host(pattern)),
        // The platform's own: its OAuth clients and passkey relying parties.
        Step::RegisterClient { .. }
        | Step::RemoveClient { .. }
        | Step::AddRelyingParty { .. }
        | Step::RemoveRelyingParty { .. } => NONE,
        // Turning routing on, after which the provider writes its MX, SPF and DKIM records;
        // turning it off, after which the provider removes them.
        Step::EnableEmailRouting { zone_id, .. } | Step::DisableEmailRouting { zone_id, .. } => {
            zone(&[], &[ZONE_SETTINGS_WRITE, DNS_WRITE], ZoneOf::Id(zone_id))
        }
        Step::SetMailRule { zone_id, .. } | Step::RemoveMailRule { zone_id, .. } => {
            zone(&[], &[MAIL_RULES_WRITE], ZoneOf::Id(zone_id))
        }
        Step::AddDestination { .. } | Step::RemoveDestination { .. } => {
            account(&[MAIL_ADDRESSES_WRITE])
        }
    }
}

/// What re-planning also reads, at account scope, for a space whose repository is in
/// Artifacts: its namespace and repositories, the Queue, its consumers and subscriptions.
pub const READ_ARTIFACTS: &[&str] = &[ARTIFACTS_READ, QUEUES_READ];

/// What making one of a space's Artifacts parts needs (`spaces.plan`'s [`ArtifactsStep`], a
/// host step): Artifacts Edit for a namespace or repository, Queues Write for the Queue, its
/// consumer and a subscription. Every one at account scope.
pub fn artifacts_groups(step: &ArtifactsStep) -> &'static [&'static str] {
    match step {
        ArtifactsStep::Namespace { .. }
        | ArtifactsStep::Repo { .. }
        | ArtifactsStep::Fork { .. } => &[ARTIFACTS_EDIT],
        ArtifactsStep::Queue { .. }
        | ArtifactsStep::Consumer { .. }
        | ArtifactsStep::Subscribe { .. } => &[QUEUES_WRITE],
    }
}

/// The permission groups a token needs, by name: at account scope, and per zone id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Needs {
    /// The account's id.
    pub account: String,
    /// Groups at account scope.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub account_groups: BTreeSet<String>,
    /// Groups on each zone, by zone id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub zones: BTreeMap<String, BTreeSet<String>>,
}

impl Needs {
    /// Nothing yet, on `account`.
    pub fn new(account: impl Into<String>) -> Self {
        Needs {
            account: account.into(),
            ..Needs::default()
        }
    }

    /// Whether it needs nothing: the steps change nothing in the account.
    pub fn is_empty(&self) -> bool {
        self.account_groups.is_empty() && self.zones.values().all(BTreeSet::is_empty)
    }

    /// The zones it touches, by id.
    pub fn zone_ids(&self) -> impl Iterator<Item = &str> {
        self.zones.keys().map(String::as_str)
    }

    /// The same, with `groups` at account scope too.
    pub fn with_account(mut self, groups: &[&str]) -> Needs {
        self.add_account(groups);
        self
    }

    fn add_account(&mut self, groups: &[&str]) {
        self.account_groups
            .extend(groups.iter().map(|g| (*g).to_owned()));
    }

    fn add_zone(&mut self, id: &str, groups: &[&str]) {
        self.zones
            .entry(id.to_owned())
            .or_default()
            .extend(groups.iter().map(|g| (*g).to_owned()));
    }

    /// What re-planning reads, on the same account and zones: [`READ_ACCOUNT`] and, on each
    /// zone, [`READ_ZONE`]. Re-planning reads the whole space, so the host passes the space's
    /// other zones with [`Needs::read_for`] when it has them.
    pub fn read(&self) -> Needs {
        Needs::read_for(&self.account, self.zone_ids())
    }

    /// What re-planning a space reads: [`READ_ACCOUNT`] on `account` and [`READ_ZONE`] on each
    /// of `zones` (ids).
    pub fn read_for<I, S>(account: &str, zones: I) -> Needs
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut n = Needs::new(account);
        n.add_account(READ_ACCOUNT);
        for z in zones {
            n.add_zone(z.as_ref(), READ_ZONE);
        }
        n
    }

    /// Its ids checked: an account or zone id is 32 lowercase hex digits, so a resource key
    /// can never become a wildcard or another resource.
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        if !is_id(&self.account) {
            out.push(bad_id("account", &self.account));
        }
        for z in self.zones.keys().filter(|z| !is_id(z)) {
            out.push(bad_id("zone", z));
        }
        out
    }
}

/// Whether `s` is a Cloudflare id: 32 lowercase hex digits.
pub fn is_id(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn bad_id(what: &str, id: &str) -> Problem {
    Problem::error(
        codes::INVALID,
        format!("`{id}` is not a {what} id: 32 lowercase hex digits"),
    )
    .with(what, id)
}

/// The host a hostname or route pattern (`*.example.test/*`, `example.test/path*`) is on.
fn host_of(pattern: &str) -> &str {
    let host = pattern.split('/').next().unwrap_or(pattern);
    let host = host.strip_prefix("*.").unwrap_or(host);
    host.trim_start_matches('*')
}

/// The id of the zone of `zones` that holds `pattern`'s host: the longest name that is the
/// host or ends it after a dot.
pub fn zone_for<'z>(pattern: &str, zones: &'z [SeenZone]) -> Option<&'z str> {
    let host = host_of(pattern).trim_end_matches('.').to_ascii_lowercase();
    zones
        .iter()
        .filter(|z| {
            let name = z.name.to_ascii_lowercase();
            host == name
                || host
                    .strip_suffix(&name)
                    .is_some_and(|rest| rest.ends_with('.'))
        })
        .max_by_key(|z| z.name.len())
        .map(|z| z.id.as_str())
}

/// What applying `steps` on `account` needs. A step that names a hostname or route pattern
/// rather than a zone id finds its zone in `zones` (the account's, as the plan read them), and
/// is refused when none holds it. Every touched zone also gets `Zone Read`.
pub fn needs(steps: &[Step], account: &str, zones: &[SeenZone]) -> Result<Needs, Problems> {
    let mut n = Needs::new(account);
    let mut out = Problems::new();
    for (i, step) in steps.iter().enumerate() {
        let g = step_groups(step);
        n.add_account(g.account);
        let id = match g.zone_of {
            ZoneOf::None => continue,
            ZoneOf::Id(id) => id,
            ZoneOf::Host(host) => match zone_for(host, zones) {
                Some(id) => id,
                None => {
                    out.push(
                        Problem::error(
                            codes::ZONE,
                            format!(
                                "step {i} ({}): no zone of the account holds `{host}`",
                                step.name()
                            ),
                        )
                        .with("step", i)
                        .with("host", host),
                    );
                    continue;
                }
            },
        };
        n.add_zone(id, g.zone);
        n.add_zone(id, &[ZONE_READ]);
    }
    out.extend(n.check());
    if out.has_errors() { Err(out) } else { Ok(n) }
}
