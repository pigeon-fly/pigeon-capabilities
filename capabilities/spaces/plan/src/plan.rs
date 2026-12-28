//! From a space's record and its resolved catalogue to the steps that set it up and keep it in
//! step, diffed against what its account holds (design.md, "A space's life", "The space serves
//! it", "Zones", "How a lent name is served").
//!
//! What the record wants:
//!
//! - **One Worker**, carrying the route table `web.routes` compiles, the lease table of the
//!   names it lends (`spaces.names::lender_plan`), the console's bundle
//!   (`web.console::plan_inputs`) and the capabilities it runs inline; each capability placed in
//!   a Worker of its own gets that Worker.
//! - **A bucket** per site.
//! - **A custom domain** for each host its own zones serve (sites, redirects, the console on a
//!   subdomain). Borrowed names are served by their lender; the borrower's Worker is its
//!   protected origin, reached at its workers.dev address.
//! - **A wildcard** DNS record and Worker route per zone it lends from.
//! - **The console**: its OAuth client of the platform and its passkey relying party.
//!
//! - **Mail** (`crate::mail`), on each zone that receives it: Email Routing on, the catch-all
//!   or each address's rule to the Worker; the forward destinations, once each.
//!
//! Then each is compared with the account and the ledger: there and pigeon's is `ok`; missing
//! is made; there, not pigeon's and just as the plan wants it is adopted (the ledger takes it,
//! the account is not changed: a custom domain served by the Worker, a DNS record or route of
//! the same content, a mail rule to the Worker, a forward destination, Email Routing with its
//! records; a Worker or bucket only when another of pigeon's ledgers holds it, `adopt`); there,
//! not pigeon's and different is a conflict, never touched, and the plan stops. What pigeon made that the record
//! no longer wants (a custom domain, a wildcard, a console's client) is removed, a step the
//! person approves; buckets and Workers stay until `spaces.retire`. The home space's plan never
//! touches the platform's own Workers or hosts.

use std::collections::{BTreeMap, BTreeSet};

use pigeon_kit::change::Digest;
use pigeon_kit::declare::Placement;
use pigeon_kit::{Day, Problem, Problems};
use pigeon_spaces::{Record, Rules};
use pigeon_spaces_catalogue::{Resolved, own_worker_name};
use pigeon_spaces_names::{BorrowerPlan, LeaseTable, LenderPlan};
use pigeon_web_console::Served;
use pigeon_web_routes::{Compiled, Lend, Table, Zone, compile};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::account::{Account, Adoptable, Ledger, dns_key};
use crate::codes;
use crate::step::Held;
use crate::step::Step;
use pigeon_spaces_names::plan::DnsRecord;

/// What the planner is given.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inputs {
    pub record: Record,
    /// What the record runs on this host (`spaces.catalogue::resolve`).
    pub resolved: Resolved,
    /// The records of the spaces it lends to or borrows from.
    #[serde(default)]
    pub peers: Vec<Record>,
    #[serde(default)]
    pub account: Account,
    #[serde(default)]
    pub ledger: Ledger,
    /// What another of pigeon's ledgers holds in this account and this plan may take over (at
    /// a cutover: the old instance's Workers and buckets).
    #[serde(default)]
    pub adopt: Adoptable,
    /// The platform's own names: needed for the home space, whose plan never touches them.
    /// A host of one space passes `Rules::default()`: no names of its own, and its plan
    /// uploads the space's Worker.
    #[serde(default)]
    pub rules: Option<Rules>,
    /// Sites whose builds run a script (a path-mounted console needs its host's sites
    /// script-free).
    #[serde(default)]
    pub scripted: BTreeSet<String>,
    /// Cookie names the space's zone sets for the whole zone: dropped from forwarded requests.
    #[serde(default)]
    pub lender_cookies: Vec<String>,
    /// Where the leases copy their mail (each lease's `forward_to`, `${FORWARD_TO}` filled):
    /// forward destinations the plan adds, waits on until verified, and keeps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<String>,
}

/// What the Worker carries, for the host to install with it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tables {
    pub routes: Compiled,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leases: Option<LeaseTable>,
}

/// A plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub space: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub steps: Vec<Step>,
    /// None when the space serves nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tables: Option<Tables>,
    /// The console, or headless.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console: Option<Served>,
    /// What refuses nothing: an unrouted zone, a lease half made, an expired lease.
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub notes: Problems,
    /// Over the space, the account read and the steps.
    pub digest: Digest,
}

impl Plan {
    /// Whether a step stops it.
    pub fn stopped(&self) -> bool {
        self.steps.iter().any(Step::stops)
    }

    /// The steps that change something.
    pub fn changes(&self) -> impl Iterator<Item = &Step> {
        self.steps.iter().filter(|s| s.changes())
    }

    /// The plan in words.
    pub fn lines(&self) -> Vec<String> {
        self.steps.iter().map(Step::line).collect()
    }
}

/// Why a name is left alone on the home space.
pub const PLATFORM_OWNED: &str = "platform-owned: the platform deploys it, never a space's plan";
/// Why the home space's plan uploads no Worker.
pub const NO_SCRIPTS: &str =
    "the home space's plan uploads no Worker: the platform deploys its Workers";
/// Why buckets and Workers stay.
pub const ONLY_RETIRE: &str = "a plan never removes a Worker or a bucket; retiring the space does";

/// The kind a plan's digest is taken as.
pub const PLAN_KIND: &str = "spaces.plan";

/// The route table of `record`: its own zones, the names it borrows (from `borrowed`, the
/// whole and unexpired leases), its enabled routes, private paths, lends, and the console's
/// mount from what it runs (`resolved`'s `web.console` options; none: headless).
pub fn table(
    record: &Record,
    borrowed: &[Zone],
    resolved: Option<&Resolved>,
) -> Result<Table, Problems> {
    let mut zones: Vec<Zone> = record
        .zones
        .iter()
        .map(|z| Zone {
            name: z.name.to_ascii_lowercase(),
            primary: z.primary,
            borrowed_for: None,
            face: match z.face {
                pigeon_spaces::Face::Gate => pigeon_web_routes::Face::Gate,
                pigeon_spaces::Face::Site => pigeon_web_routes::Face::Site,
            },
        })
        .collect();
    zones.extend(borrowed.iter().cloned());
    let routes = record
        .routes
        .iter()
        .filter(|r| r.enabled)
        .map(|r| {
            convert(json!({
                "hosts": r.hosts, "path": r.path, "site": r.site, "redirect": r.redirect,
            }))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let access = record
        .access
        .iter()
        .map(|a| convert(json!({"hosts": a.hosts, "path": a.path, "allow": a.allow})))
        .collect::<Result<Vec<_>, _>>()?;
    let lends = record
        .lend
        .iter()
        .map(|l| {
            convert::<Lend>(json!({
                "name": l.name, "to": l.to, "for": l.uses, "zone": l.zone, "until": l.until,
            }))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let console = match resolved.and_then(|r| r.entry(pigeon_spaces::record::CONSOLE)) {
        Some(e) => Some(pigeon_web_console::mount::from_options(&e.options)?),
        None => None,
    };
    Ok(Table {
        zones,
        routes,
        access,
        lends,
        console,
    })
}

fn convert<T: serde::de::DeserializeOwned>(v: serde_json::Value) -> Result<T, Problems> {
    serde_json::from_value(v).map_err(|e| {
        Problems::one(Problem::error(
            codes::TABLE,
            format!("the record's rows do not make a route table: {e}"),
        ))
    })
}

/// The console's pin: the record's, else the major the catalogue serves.
fn console_pin(record: &Record, resolved: &Resolved) -> String {
    record
        .selection(pigeon_spaces::record::CONSOLE)
        .and_then(|s| s.pin.clone())
        .or_else(|| {
            resolved
                .entry(pigeon_spaces::record::CONSOLE)
                .map(|e| format!("^{}", e.version.major))
        })
        .unwrap_or_else(|| "^1".into())
}

/// What the platform owns, from its rules: its Workers and hosts; and whether the home
/// space's plan uploads its own Worker.
struct Owned {
    workers: Vec<String>,
    hosts: Vec<String>,
    /// A platform with no Worker of its own (`rules.platform_worker` empty) is a host of one
    /// space, its home space, whose plan uploads that space's Worker: nothing else deploys it.
    uploads: bool,
}

impl Owned {
    fn of(rules: &Rules) -> Self {
        let mut workers = rules.reserved_workers.clone();
        workers.push(rules.platform_worker.clone());
        workers.retain(|w| !w.is_empty());
        Owned {
            workers,
            hosts: rules.platform_hosts(),
            uploads: rules.platform_worker.is_empty(),
        }
    }
    fn worker(&self, name: &str) -> bool {
        self.workers.iter().any(|w| w == name)
    }
    fn host(&self, host: &str) -> bool {
        self.hosts.iter().any(|h| h.eq_ignore_ascii_case(host))
    }
}

fn ok(what: &str, name: &str) -> Step {
    Step::Ok {
        what: what.into(),
        name: name.into(),
    }
}

fn conflict(what: &str, name: &str, why: impl Into<String>) -> Step {
    Step::Conflict {
        what: what.into(),
        name: name.into(),
        why: why.into(),
    }
}

fn keep(what: &str, name: &str, why: impl Into<String>) -> Step {
    Step::Keep {
        what: what.into(),
        name: name.into(),
        why: why.into(),
    }
}

fn blocked(why: impl Into<String>) -> Step {
    Step::Blocked { why: why.into() }
}

/// The digest of what the space's Worker is uploaded with.
fn worker_module(parts: &serde_json::Value) -> String {
    Digest::of("spaces.plan.worker", parts).to_string()
}

/// The plan for `inputs`, or every problem with the record that keeps it from being planned
/// (its route table, its borrowed names' limits, a name lent onward, the console's mount).
pub fn plan(inputs: &Inputs, today: Day) -> Result<Plan, Problems> {
    let r = &inputs.record;
    let a = &inputs.account;
    let ledger = &inputs.ledger;
    let mut notes = Problems::new();
    let mut steps = Vec::new();

    // The record's own problems first: no plan is made of a record that does not hold.
    let mut problems = pigeon_spaces_names::check_change(None, r);
    let borrowed: BorrowerPlan = pigeon_spaces_names::borrower_plan(r, &inputs.peers, today);
    problems.extend(pigeon_spaces_names::check_borrower(r, &borrowed.limits));
    problems.check()?;
    notes.extend(borrowed.notes.clone());

    let home = r.is_home();
    let owned = match (&inputs.rules, home) {
        (Some(rules), true) => Some(Owned::of(rules)),
        (None, true) => {
            return Err(Problems::one(Problem::error(
                codes::HOME,
                "the home space's plan needs the platform's own names (rules), and none were given",
            )));
        }
        _ => None,
    };

    let mail = crate::mail::wanted(r, Some(&inputs.resolved), &borrowed.limits)?;
    notes.extend(crate::mail::notes(r, &mail));
    let table = table(r, &borrowed.zones, Some(&inputs.resolved))?;
    let compiled = compile(&table)?;
    notes.extend(compiled.notes.clone());
    let pin = console_pin(r, &inputs.resolved);
    let console = pigeon_web_console::plan_inputs(&r.id, &table, &inputs.scripted, &pin)?;
    let lender: Option<LenderPlan> = if r.lend.is_empty() {
        None
    } else {
        let p = pigeon_spaces_names::lender_plan(r, &inputs.peers, &inputs.lender_cookies, today)?;
        notes.extend(p.notes.clone());
        Some(p)
    };

    let serves = !compiled.hosts.is_empty()
        || !borrowed.zones.is_empty()
        || lender.as_ref().is_some_and(|l| !l.table.rows.is_empty())
        || !r.sites.is_empty()
        || (!mail.is_empty() && crate::mail::inline(&inputs.resolved));
    let own_workers: Vec<_> = inputs
        .resolved
        .entries
        .iter()
        .filter(|e| e.placement == Placement::OwnWorker)
        .collect();
    let worker = r
        .worker
        .clone()
        .or_else(|| pigeon_spaces::check::worker_for(r));
    let account_id = a.account_id.clone();

    if a.account_id.is_none() && (serves || !own_workers.is_empty()) {
        steps.push(blocked(
            "the space's account is not linked now: link it, then plan again",
        ));
    }

    // The zones: each own zone must be in the account with its nameservers live.
    for z in &r.zones {
        match a
            .zones
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(&z.name))
        {
            Some(s) if s.active => steps.push(ok("zone", &z.name)),
            Some(_) => steps.push(blocked(format!(
                "zone {} is in the account, but its nameservers are not live yet",
                z.name
            ))),
            None if owned.as_ref().is_some_and(|o| o.host(&z.name)) => {
                steps.push(keep("zone", &z.name, PLATFORM_OWNED))
            }
            None => steps.push(blocked(format!(
                "zone {} is not in the space's account: add it there first",
                z.name
            ))),
        }
    }

    // Buckets, one per site.
    let mut buckets: BTreeMap<String, Option<String>> = BTreeMap::new();
    for s in &r.sites {
        buckets
            .entry(s.bucket.clone())
            .or_insert(s.jurisdiction.clone());
    }
    for (name, jurisdiction) in &buckets {
        let there = a.buckets.contains(name);
        let ours = ledger.buckets.contains(name);
        steps.push(match (there, ours) {
            (false, _) => Step::CreateBucket {
                name: name.clone(),
                jurisdiction: jurisdiction.clone(),
            },
            (true, true) => ok("bucket", name),
            (true, false) if inputs.adopt.bucket(name) => Step::Adopt {
                what: Held::Bucket,
                name: name.clone(),
            },
            (true, false) => conflict("bucket", name, NOT_MADE_BUCKET),
        });
    }

    // The Worker.
    let leases_digest = lender
        .as_ref()
        .map(|l| Digest::of_typed("spaces.names.leases", &l.table))
        .transpose()?
        .map(|d| d.to_string());
    let routes_digest = compiled.digest()?;
    let bundle = match &console {
        Served::On(p) => Some(p.bundle.clone()),
        Served::Headless { .. } => None,
    };
    let inline: Vec<String> = inputs
        .resolved
        .entries
        .iter()
        .filter(|e| e.placement == Placement::Inline)
        .map(|e| format!("{}@{}", e.name, e.version))
        .collect();
    let protected = !borrowed.zones.is_empty();
    let previews = r.sites.iter().any(|s| s.preview);
    let mut tables = None;
    match worker.as_deref() {
        None if serves => steps.push(blocked(
            "the space serves hosts but has no Worker: give it a zone or name one",
        )),
        None => {}
        Some(name) if serves => {
            let bucket_names: Vec<String> = buckets.keys().cloned().collect();
            let module = worker_module(&json!({
                "worker": name, "routes": routes_digest, "leases": leases_digest,
                "console": bundle, "inline": inline, "buckets": buckets, "protected": protected,
            }));
            tables = Some(Tables {
                routes: compiled.clone(),
                leases: lender.as_ref().map(|l| l.table.clone()),
            });
            let upload = |replaces| Step::UploadWorker {
                name: name.into(),
                module: module.clone(),
                replaces,
                routes: routes_digest.clone(),
                leases: leases_digest.clone(),
                console: bundle.clone(),
                inline: inline.clone(),
                buckets: bucket_names.clone(),
                protected,
                executor: None,
                importer: None,
                transcoder: None,
                imported: Vec::new(),
            };
            for step in worker_steps(a, ledger, &inputs.adopt, name, &module, upload) {
                steps.push(guard_worker(step, name, owned.as_ref()));
            }
            let wants_dev = protected || previews;
            let dev = a.worker(name).map(|w| w.workers_dev);
            let dev_step = match (wants_dev, dev) {
                (true, Some(true)) => Some(ok("workers.dev", name)),
                (true, _) => Some(Step::EnableWorkersDev { name: name.into() }),
                (false, Some(true)) if ledger.workers_dev.iter().any(|w| w == name) => {
                    Some(Step::DisableWorkersDev { name: name.into() })
                }
                (false, _) => None,
            };
            if let Some(s) = dev_step {
                steps.push(guard_worker(s, name, owned.as_ref()));
            }
            if protected && a.workers_dev.is_none() {
                steps.push(blocked(
                    "a borrowed name is forwarded to the space's workers.dev address, and the \
                     account has no workers.dev subdomain yet",
                ));
            }
        }
        Some(_) => {}
    }

    // Capabilities in Workers of their own.
    for e in own_workers {
        let name = e
            .worker
            .clone()
            .unwrap_or_else(|| own_worker_name(&r.id, &e.name));
        let module = worker_module(&json!({
            "capability": e.name, "version": e.version.to_string(), "options": e.options,
        }));
        let upload = |replaces| Step::UploadCapabilityWorker {
            capability: e.name.clone(),
            version: e.version.to_string(),
            name: name.clone(),
            module: module.clone(),
            replaces,
        };
        for step in worker_steps(a, ledger, &inputs.adopt, &name, &module, upload) {
            steps.push(guard_worker(step, &name, owned.as_ref()));
        }
    }

    // Custom domains: every host an own zone serves.
    let mut hosts: BTreeSet<String> = BTreeSet::new();
    if let Some(name) = worker.as_deref() {
        for host in compiled.hosts.keys() {
            if compiled.zone_of(host).is_some_and(|z| !z.borrowed()) {
                hosts.insert(host.clone());
            }
        }
        for host in &hosts {
            steps.push(domain(a, ledger, host, name, owned.as_ref()));
        }
    }
    for host in ledger.domains.iter().filter(|h| !hosts.contains(*h)) {
        match a.domain(host) {
            Some(d) if ledger.has_worker(&d.worker) => steps.push(Step::DetachDomain {
                hostname: host.clone(),
                worker: d.worker.clone(),
            }),
            Some(d) => steps.push(keep(
                "custom domain",
                host,
                format!(
                    "it is served by Worker {}, which pigeon did not upload",
                    d.worker
                ),
            )),
            None => {}
        }
    }

    // Wildcards of the zones it lends from; for each name lent for mail, its own AAAA record
    // (an explicit record stops the wildcard covering it); and per zone with mail leases, the
    // `*.zone` MX and SPF mirrors.
    let mut wanted_dns = BTreeSet::new();
    let mut wanted_routes = BTreeSet::new();
    for w in lender.iter().flat_map(|l| &l.wildcards) {
        wanted_dns.insert(w.dns.name.clone());
        wanted_routes.insert(w.route.pattern.clone());
        let Some(zone) = a
            .zones
            .iter()
            .find(|z| z.name.eq_ignore_ascii_case(&w.zone))
        else {
            continue; // blocked above with the zone
        };
        steps.push(dns_step(a, ledger, &zone.id, &w.dns));
        steps.push(match a.route(&w.route.pattern) {
            Some(s) if s.worker == w.route.worker => {
                if ledger.routes.contains(&w.route.pattern) {
                    ok("route", &w.route.pattern)
                } else {
                    Step::Adopt {
                        what: Held::Route,
                        name: w.route.pattern.clone(),
                    }
                }
            }
            Some(s) => conflict(
                "route",
                &w.route.pattern,
                format!("it already goes to Worker {}", s.worker),
            ),
            None => Step::AddRoute {
                zone_id: zone.id.clone(),
                pattern: w.route.pattern.clone(),
                worker: w.route.worker.clone(),
            },
        });
    }
    let lent_mail = lender
        .as_ref()
        .map(|l| l.mail.as_slice())
        .unwrap_or_default();
    let copies = crate::mail::copies(&inputs.copies, &mail)?;
    let mirrors = lender
        .as_ref()
        .map(|l| l.mirrors.as_slice())
        .unwrap_or_default();
    let records = lent_mail
        .iter()
        .flat_map(|n| {
            std::iter::once(&n.dns)
                .chain(&n.children)
                .map(move |d| (&n.zone, d))
        })
        .chain(
            mirrors
                .iter()
                .flat_map(|m| m.records.iter().map(move |d| (&m.zone, d))),
        );
    for (zone, d) in records {
        wanted_dns.insert(dns_key(&d.name, &d.kind, &d.content));
        let Some(z) = a.zones.iter().find(|z| z.name.eq_ignore_ascii_case(zone)) else {
            continue; // blocked above with the zone
        };
        steps.push(dns_step(a, ledger, &z.id, d));
    }
    for key in ledger.dns.iter().filter(|n| !wanted_dns.contains(*n)) {
        if let Some(d) = a.dns_by_key(key) {
            let zone_id = a
                .zone_of(d.name.trim_start_matches("*."))
                .map(|z| z.id.clone());
            let mail = key.contains(' ');
            steps.push(match zone_id {
                Some(zone_id) => Step::RemoveDns {
                    zone_id,
                    name: d.name.clone(),
                    kind: mail.then(|| d.kind.to_ascii_uppercase()),
                    content: mail.then(|| d.content.clone()),
                },
                None => keep("dns", key, "its zone is no longer in the account"),
            });
        }
    }
    for pattern in ledger.routes.iter().filter(|p| !wanted_routes.contains(*p)) {
        if let Some(s) = a.route(pattern) {
            steps.push(Step::RemoveRoute {
                pattern: pattern.clone(),
                worker: s.worker.clone(),
            });
        }
    }

    // The console: its OAuth client and its relying party.
    let (client, party) = match &console {
        Served::On(p) => (Some(&p.oauth), Some(&p.passkeys)),
        Served::Headless { .. } => (None, None),
    };
    if let Some(c) = client {
        steps.push(match a.client(&c.redirect_uri) {
            Some(_) => ok("oauth client", &c.redirect_uri),
            None => Step::RegisterClient {
                origin: c.origin.clone(),
                client_name: c.client_name.clone(),
                redirect_uri: c.redirect_uri.clone(),
            },
        });
    }
    for uri in ledger
        .clients
        .iter()
        .filter(|u| client.is_none_or(|c| c.redirect_uri != **u))
    {
        if let Some(c) = a.client(uri) {
            steps.push(Step::RemoveClient {
                redirect_uri: uri.clone(),
                client_id: c.client_id.clone(),
            });
        }
    }
    if let Some(p) = party {
        let ours = ledger.parties.contains(&p.id);
        steps.push(match a.party(&p.id) {
            None => Step::AddRelyingParty {
                party: p.clone(),
                replaces: false,
            },
            Some(seen) if p.origins.iter().all(|o| seen.origins.contains(o)) => {
                ok("relying party", &p.id)
            }
            Some(_) if ours => Step::AddRelyingParty {
                party: p.clone(),
                replaces: true,
            },
            Some(_) => conflict(
                "relying party",
                &p.id,
                "passkeys are already made for it with other origins, not by this space's plan",
            ),
        });
    }
    for id in ledger
        .parties
        .iter()
        .filter(|id| party.is_none_or(|p| p.id != **id))
    {
        if a.party(id).is_some() {
            steps.push(Step::RemoveRelyingParty { id: id.clone() });
        }
    }

    // Mail: per domain Email Routing and its rules; the forward destinations.
    let receiver = crate::mail::receiver(r, &inputs.resolved, worker.as_deref());
    crate::mail::steps(
        &mail,
        receiver.as_deref(),
        lent_mail,
        &copies,
        a,
        ledger,
        &mut steps,
    );

    // What pigeon made and no longer serves: kept, until retire.
    for name in ledger.workers.keys() {
        let wanted = worker.as_deref() == Some(name.as_str()) && serves
            || inputs.resolved.entries.iter().any(|e| {
                e.worker.as_deref() == Some(name.as_str())
                    || own_worker_name(&r.id, &e.name) == *name
            });
        if !wanted && a.worker(name).is_some() {
            steps.push(keep("worker", name, ONLY_RETIRE));
        }
    }
    for name in ledger.buckets.iter().filter(|b| !buckets.contains_key(*b)) {
        if a.buckets.contains(name) {
            steps.push(keep("bucket", name, ONLY_RETIRE));
        }
    }

    let digest = Digest::of(
        PLAN_KIND,
        &json!({"space": r.id, "account_id": account_id, "steps": steps}),
    );
    Ok(Plan {
        space: r.id.clone(),
        account_id,
        steps,
        tables,
        console: Some(console),
        notes,
        digest,
    })
}

/// The step for DNS record `d` in zone `zone_id`: ok when pigeon added it; adopted when it is
/// there just so; for a web record (one a name), a conflict when another is at its name; else
/// added.
fn dns_step(a: &Account, ledger: &Ledger, zone_id: &str, d: &DnsRecord) -> Step {
    let key = dns_key(&d.name, &d.kind, &d.content);
    let mail = key.contains(' ');
    let there = if mail {
        a.dns_by_key(&key)
    } else {
        a.dns_named(&d.name)
    };
    match there {
        Some(s)
            if s.kind.eq_ignore_ascii_case(&d.kind)
                && crate::mail::txt_value(&s.content) == d.content
                && s.proxied == d.proxied =>
        {
            if ledger.dns.contains(&key) {
                ok("dns", &key)
            } else {
                Step::Adopt {
                    what: Held::Dns,
                    name: key,
                }
            }
        }
        Some(s) => conflict(
            "dns",
            &d.name,
            format!("a {} record with another content is there", s.kind),
        ),
        None => Step::AddDns {
            zone_id: zone_id.into(),
            name: d.name.clone(),
            kind: d.kind.clone(),
            content: d.content.clone(),
            proxied: d.proxied,
            priority: d.priority,
        },
    }
}

/// A Worker step as the home space may take it: the platform's Workers are kept, and no other
/// Worker is uploaded by a plan of the home space, unless the platform has no Worker of its
/// own (a host of one space, which deploys that space's Worker itself).
fn guard_worker(step: Step, name: &str, owned: Option<&Owned>) -> Step {
    let Some(o) = owned else {
        return step;
    };
    match step {
        s if o.worker(name) => keep("worker", name, format!("{PLATFORM_OWNED} ({})", s.name())),
        s @ (Step::Ok { .. } | Step::Keep { .. } | Step::Conflict { .. }) => s,
        s if o.uploads => s,
        _ => blocked(format!("Worker {name}: {NO_SCRIPTS}")),
    }
}

/// Why a Worker that is there is not pigeon's.
pub const NOT_MADE_WORKER: &str = "a Worker with this name exists, pigeon did not upload it, and \
     no ledger it may be adopted from holds it";
/// Why a bucket that is there is not pigeon's.
pub const NOT_MADE_BUCKET: &str = "a bucket with this name exists, pigeon did not create it, and \
     no ledger it may be adopted from holds it";

/// The steps for Worker `name`, wanted with `module`: uploaded when missing; ok when pigeon's
/// last upload matches; a new version when it differs; adopted first (then a new version) when
/// another of pigeon's ledgers holds it; else a conflict.
fn worker_steps(
    a: &Account,
    ledger: &Ledger,
    adopt: &Adoptable,
    name: &str,
    module: &str,
    upload: impl Fn(bool) -> Step,
) -> Vec<Step> {
    match (a.worker(name).is_some(), ledger.workers.get(name)) {
        (false, _) => vec![upload(false)],
        (true, Some(d)) if d == module => vec![ok("worker", name)],
        (true, Some(_)) => vec![upload(true)],
        (true, None) if adopt.worker(name) => vec![
            Step::Adopt {
                what: Held::Worker,
                name: name.into(),
            },
            upload(true),
        ],
        (true, None) => vec![conflict("worker", name, NOT_MADE_WORKER)],
    }
}

/// The custom domain step for `host` on `worker`: ok when pigeon attached it, adopted when the
/// Worker serves it and the ledger does not hold it yet, a conflict when another Worker does.
fn domain(a: &Account, ledger: &Ledger, host: &str, worker: &str, owned: Option<&Owned>) -> Step {
    if let Some(o) = owned
        && (o.host(host) || o.worker(worker))
    {
        return keep("custom domain", host, PLATFORM_OWNED);
    }
    match a.domain(host) {
        Some(d) if d.worker == worker => {
            if ledger.domains.iter().any(|h| h.eq_ignore_ascii_case(host)) {
                ok("custom domain", host)
            } else {
                Step::Adopt {
                    what: Held::Domain,
                    name: host.into(),
                }
            }
        }
        Some(d) => conflict(
            "custom domain",
            host,
            format!("it is already served by Worker {}", d.worker),
        ),
        None => match a.zone_of(host) {
            Some(z) => Step::AttachDomain {
                hostname: host.into(),
                zone_id: z.id.clone(),
                worker: worker.into(),
            },
            None => blocked(format!("the zone of {host} is not in the space's account")),
        },
    }
}
