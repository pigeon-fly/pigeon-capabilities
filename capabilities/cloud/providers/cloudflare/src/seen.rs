//! What an account's answers say, as a space's plan reads it: `spaces.plan`'s [`Account`],
//! with the [`Ids`] a host needs to change or remove what it read. A host makes the calls (in
//! the order it likes) and hands each answer to a [`Reading`]; nothing here does I/O. Moved
//! from the hosts' own account reads (plan.md, "H: hosts as data", H1).

use std::collections::BTreeMap;
use std::fmt::Display;

use pigeon_spaces::Record;
use pigeon_spaces::record::in_zone;
use pigeon_spaces_plan::account::{
    Account, SeenDestination, SeenDns, SeenDomain, SeenRoute, SeenRouting, SeenRule, SeenWorker,
    SeenZone,
};

use crate::{AddressInfo, DnsRecord, DomainInfo, RouteInfo, RoutingSettings, RuleInfo, ZoneInfo};

/// The ids behind what was read, for the steps that change or remove it.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Ids {
    /// Custom domain ids by hostname.
    pub domains: BTreeMap<String, String>,
    /// DNS records by name (lowercase): the zone id, the record id, its type and content.
    pub dns: BTreeMap<String, Vec<DnsId>>,
    /// Worker route ids by pattern, with the zone id.
    pub routes: BTreeMap<String, (String, String)>,
    /// Literal mail rule ids by address.
    pub rules: BTreeMap<String, String>,
    /// Destination ids by address (lowercase).
    pub destinations: BTreeMap<String, String>,
}

/// A DNS record read: its zone, its id, its type and its content.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DnsId {
    pub zone: String,
    pub id: String,
    pub kind: String,
    pub content: String,
}

fn norm(s: &str) -> String {
    s.trim()
        .trim_matches('"')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

impl DnsId {
    /// Whether this is the record a removal names: any at the name, or that type and content.
    pub fn matches(&self, kind: Option<&str>, content: Option<&str>) -> bool {
        kind.is_none_or(|k| k.eq_ignore_ascii_case(&self.kind))
            && content.is_none_or(|c| norm(c) == norm(&self.content))
    }
}

/// Whether two DNS records are the same record: type, name and content (a TXT's quotes and a
/// host's final dot aside).
pub fn same_dns(a: &SeenDns, b: &SeenDns) -> bool {
    a.kind.eq_ignore_ascii_case(&b.kind)
        && a.name.eq_ignore_ascii_case(&b.name)
        && norm(&a.content) == norm(&b.content)
}

/// A DNS record as the plan sees it: its name lowercase, its type uppercase.
pub fn seen_dns(r: &DnsRecord) -> SeenDns {
    SeenDns {
        name: r.name.to_ascii_lowercase(),
        kind: r.kind.to_ascii_uppercase(),
        content: r.content.clone(),
        proxied: r.proxied,
    }
}

/// A mail rule as the plan sees it: `*@zone` for the catch-all, else the address it matches;
/// none for a rule that matches otherwise.
pub fn seen_rule(r: &RuleInfo, zone: &str) -> Option<SeenRule> {
    let matches = match r.matchers.first() {
        Some(m) if m.kind == "all" => format!("*@{zone}"),
        Some(m) if m.kind == "literal" => m.value.clone()?.to_ascii_lowercase(),
        _ => return None,
    };
    let mut worker = None;
    let mut forward = Vec::new();
    for a in &r.actions {
        match a.kind.as_str() {
            "worker" => worker = a.value.first().cloned(),
            "forward" => forward.extend(a.value.iter().cloned()),
            _ => {}
        }
    }
    Some(SeenRule {
        matches,
        worker,
        forward,
        enabled: r.enabled,
    })
}

/// One of the records Email Routing writes: Cloudflare's MX, the SPF include, its DKIM key.
pub fn routing_record(d: &SeenDns) -> bool {
    match d.kind.as_str() {
        "MX" => {
            d.content.ends_with(".mx.cloudflare.net") || d.content.ends_with(".mx.cloudflare.net.")
        }
        "TXT" => {
            d.content.contains("include:_spf.mx.cloudflare.net")
                || (d.name.contains("._domainkey.") && d.content.contains("v=DKIM1"))
        }
        _ => false,
    }
}

/// Whether the records show Email Routing on: three MX, the SPF include and a DKIM key.
pub fn routing_on(records: &[SeenDns]) -> bool {
    records.iter().filter(|d| d.kind == "MX").count() >= 3
        && records
            .iter()
            .any(|d| d.kind == "TXT" && d.content.contains("_spf.mx.cloudflare.net"))
        && records
            .iter()
            .any(|d| d.kind == "TXT" && d.name.contains("._domainkey."))
}

/// An account being read: each answer folded in as it comes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub account: Account,
    pub ids: Ids,
    /// The zones read, by name (lowercase) and id.
    pub zones: Vec<(String, String)>,
}

impl Reading {
    /// The account `account_id`, with its workers.dev subdomain if it has one.
    pub fn new(account_id: &str, workers_dev: Option<String>) -> Self {
        Reading {
            account: Account {
                account_id: Some(account_id.to_owned()),
                workers_dev,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// A zone of the record's, if the account holds it.
    pub fn zone(&mut self, info: Option<ZoneInfo>) {
        if let Some(info) = info {
            let name = info.name.to_ascii_lowercase();
            self.account.zones.push(SeenZone {
                name: name.clone(),
                id: info.id.clone(),
                active: info.status == "active",
            });
            self.zones.push((name, info.id));
        }
    }

    /// A Worker, and whether its workers.dev address is on (read only for the space's own).
    pub fn worker(&mut self, name: String, workers_dev: bool, migration_tag: Option<String>) {
        self.account.workers.push(SeenWorker {
            name,
            workers_dev,
            migration_tag,
        });
    }

    /// A bucket's lock rules, as read: locked when an enabled rule covers every key.
    pub fn lock(&mut self, bucket: &str, rules: Vec<crate::types::LockRule>) {
        let whole = rules
            .iter()
            .filter(|r| r.enabled && r.prefix.as_deref().unwrap_or_default().is_empty());
        let mut locked = false;
        let mut days: Option<Option<u32>> = None;
        for r in whole {
            locked = true;
            let d = r.condition.days();
            // The longest rule holds: for ever over any age.
            days = Some(match (days, d) {
                (None, d) => d,
                (Some(None), _) | (_, None) => None,
                (Some(Some(a)), Some(b)) => Some(a.max(b)),
            });
        }
        self.account
            .locks
            .push(pigeon_spaces_plan::account::SeenLock {
                bucket: bucket.to_owned(),
                locked,
                retention_days: days.flatten(),
            });
    }

    /// A bucket's lifecycle rules, as read: expiring when a rule deletes every object by age.
    pub fn lifecycle(&mut self, bucket: &str, rules: &[crate::types::LifecycleRule]) {
        if rules.iter().any(crate::types::LifecycleRule::expires_all) {
            self.account.expiring.push(bucket.to_owned());
        }
    }

    /// A hydrating space's content bucket's lifecycle rules, as answered (0.18.0): tidy when
    /// pigeon's two rules are there as written; the others kept to write back beside them.
    pub fn tidy_lifecycle(&mut self, bucket: &str, rules: Vec<serde_json::Value>) {
        let want = crate::account::tidy_rules();
        let found = |id: &str| {
            rules
                .iter()
                .find(|r| r.get("id").and_then(serde_json::Value::as_str) == Some(id))
                .and_then(|r| serde_json::from_value::<crate::types::LifecycleRule>(r.clone()).ok())
        };
        if want.iter().all(|w| found(&w.id).as_ref() == Some(w)) {
            self.account.tidy.push(bucket.to_owned());
        }
        self.account
            .lifecycles
            .push(pigeon_spaces_plan::account::SeenRules {
                bucket: bucket.to_owned(),
                others: rules
                    .into_iter()
                    .filter(|r| !crate::account::is_tidy_rule(r))
                    .collect(),
            });
    }

    /// The account's buckets.
    pub fn buckets(&mut self, mut names: Vec<String>) {
        names.sort();
        self.account.buckets = names;
    }

    /// The account's custom domains: only those of the record's zones (other spaces share the
    /// account).
    pub fn domains(&mut self, record: &Record, domains: Vec<DomainInfo>) {
        for d in domains {
            if !self.zones.iter().any(|(_, id)| *id == d.zone_id)
                && !record.zones.iter().any(|z| in_zone(&d.hostname, &z.name))
            {
                continue;
            }
            let host = d.hostname.to_ascii_lowercase();
            self.ids.domains.insert(host.clone(), d.id);
            self.account.domains.push(SeenDomain {
                hostname: host,
                worker: d.service,
            });
        }
    }

    /// The DNS records of zone `zone_id`.
    pub fn dns(&mut self, zone_id: &str, records: Vec<DnsRecord>) {
        for r in records {
            self.ids
                .dns
                .entry(r.name.to_ascii_lowercase())
                .or_default()
                .push(DnsId {
                    zone: zone_id.to_owned(),
                    id: r.id.clone(),
                    kind: r.kind.clone(),
                    content: r.content.clone(),
                });
            self.account.dns.push(seen_dns(&r));
        }
    }

    /// The Worker routes of zone `zone_id`.
    pub fn routes(&mut self, zone_id: &str, routes: Vec<RouteInfo>) {
        for r in routes {
            self.ids
                .routes
                .insert(r.pattern.clone(), (zone_id.to_owned(), r.id));
            self.account.routes.push(SeenRoute {
                pattern: r.pattern,
                worker: r.script.unwrap_or_default(),
            });
        }
    }

    /// Email Routing on zone `zone`: its settings and the records it needs. Some tokens are
    /// refused these two reads (HTTP 403) though they may change the zone's rules: then it is
    /// read from the zone's DNS (read first), on when the zone holds Cloudflare's MX, the SPF
    /// include and a DKIM key, else left unread. Answers a note to show when it was not read
    /// from the settings; any other failure is the read's.
    pub fn routing<E: Display>(
        &mut self,
        zone: &str,
        settings: Result<Option<RoutingSettings>, E>,
        needs: Result<Vec<DnsRecord>, E>,
    ) -> Result<Option<String>, E> {
        match (settings, needs) {
            (Ok(settings), Ok(needs)) => {
                self.account.routing.push(SeenRouting {
                    zone: zone.to_owned(),
                    enabled: settings.is_some_and(|s| s.enabled),
                    records: needs.iter().map(seen_dns).collect(),
                });
                Ok(None)
            }
            (Err(e), _) | (_, Err(e)) if e.to_string().contains("HTTP 403") => {
                let dkim = format!("._domainkey.{zone}");
                let ours: Vec<SeenDns> = self
                    .account
                    .dns
                    .iter()
                    .filter(|d| d.name == zone || d.name.ends_with(&dkim))
                    .filter(|d| routing_record(d))
                    .cloned()
                    .collect();
                if routing_on(&ours) {
                    self.account.routing.push(SeenRouting {
                        zone: zone.to_owned(),
                        enabled: true,
                        records: ours,
                    });
                    Ok(Some(format!(
                        "Email Routing on {zone}: read from its DNS records ({e})"
                    )))
                } else {
                    Ok(Some(format!(
                        "Email Routing on {zone} could not be read ({e}); left unread"
                    )))
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        }
    }

    /// The mail rules of zone `zone`, then its catch-all (unless a rule already matches all).
    pub fn rules(&mut self, zone: &str, rules: Vec<RuleInfo>, catch_all: Option<RuleInfo>) {
        for r in rules {
            if let Some(seen) = seen_rule(&r, zone) {
                if !seen.matches.starts_with("*@") {
                    self.ids.rules.insert(seen.matches.clone(), r.id.clone());
                }
                self.account.rules.push(seen);
            }
        }
        if let Some(c) = catch_all
            && let Some(seen) = seen_rule(&c, zone)
            && self.account.rule(&seen.matches).is_none()
        {
            self.account.rules.push(seen);
        }
    }

    /// The account's forward destinations.
    pub fn destinations(&mut self, destinations: Vec<AddressInfo>) {
        for d in destinations {
            let email = d.email.to_ascii_lowercase();
            self.ids.destinations.insert(email.clone(), d.id);
            self.account.destinations.push(SeenDestination {
                email,
                verified: d.verified.is_some(),
            });
        }
    }

    /// Each name the record lends for mail, under a zone read and not read already, is a mail
    /// domain of its zone: Email Routing writes its MX and SPF there (no DKIM key on a
    /// subdomain), so it is on when the zone's DNS holds them. Read after the zones' DNS.
    pub fn lent_mail(&mut self, record: &Record) {
        for l in record
            .lend
            .iter()
            .filter(|l| l.uses.iter().any(|u| u == "mail"))
        {
            let Some(zone) = l.zone.as_deref().or(record.primary_zone()) else {
                continue;
            };
            let name = format!("{}.{zone}", l.name).to_ascii_lowercase();
            if !self.zones.iter().any(|(z, _)| in_zone(&name, z))
                || self.account.routing_of(&name).is_some()
            {
                continue;
            }
            let needs: Vec<SeenDns> = pigeon_spaces_names::plan::DnsRecord::mail(&name)
                .iter()
                .map(|d| SeenDns {
                    name: d.name.clone(),
                    kind: d.kind.clone(),
                    content: d.content.clone(),
                    proxied: d.proxied,
                })
                .collect();
            let enabled = needs
                .iter()
                .all(|n| self.account.dns.iter().any(|d| same_dns(n, d)));
            self.account.routing.push(SeenRouting {
                zone: name,
                enabled,
                records: needs,
            });
        }
    }
}
