//! A space that borrows its name and lends names on a zone of its own (plan.md L3): its host
//! carries a lender's steps for its own zone beside the zone's own; a registration
//! (`for = []`) plans nothing, and the last row serving drops the wildcard; a name no longer
//! lent for mail has its Email Routing turned off (never a zone's own); a borrower without
//! a zone lends nothing; the shapes spaces have today plan as before.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use pigeon_kit::Day;
use pigeon_spaces::Record;
use pigeon_spaces_catalogue::Resolved;
use pigeon_spaces_plan::account::{
    SeenDestination, SeenDns, SeenDomain, SeenRoute, SeenRouting, SeenRule, SeenWorker, SeenZone,
};
use pigeon_spaces_plan::host::{Carries, HostPlan, HostStep, Lending, Made, make};
use pigeon_spaces_plan::{Account, Ledger, Step};
use pigeon_web::publish::{Entry, Manifest};
use serde_json::json;

const TODAY: Day = Day(20_791);
const OWNER: &str = "owner@example.org";

/// The registry today: its own site and mail at its apex, two names lent from its zone.
const REGISTRY: &str = r#"
id = "home-a"
title = "Home A"
account = { kind = "linked", account_id = "00000000000000000000000000000001" }
worker = "home-a"

[[zone]]
name = "example.test"
primary = true
face = "site"

[[site]]
name = "main"
bucket = "home-a-site"

[[route]]
hosts = ["example.test"]
site = "main"

[[route]]
hosts = ["www.example.test"]
redirect = { to = "https://example.test" }

[[lend]]
name = "rough-pear"
to = "rough-pear"
for = ["site", "mail"]

[[lend]]
name = "soft-plum"
to = "soft-plum"
for = ["site", "mail"]

[capabilities."email.receive".options]
catch_all = true
forward_to = "owner@example.org"
forward_scope = "all"
"#;

/// A headless space named by its lent name today.
const HEADLESS: &str = r#"
id = "soft-plum"
title = "Soft Plum"
account = { kind = "linked", account_id = "00000000000000000000000000000003" }

[[borrow]]
name = "soft-plum.example.test"
from = "home-a"
"#;

/// A space named by its lent name with a zone of its own today: its site at the zone's apex and
/// www, every address there caught and forwarded.
const ZONE: &str = r#"
id = "rough-pear"
title = "Rough Pear"
account = { kind = "linked", account_id = "00000000000000000000000000000002" }
worker = "rough-pear"

[[zone]]
name = "example-b.test"
primary = true
face = "site"

[[borrow]]
name = "rough-pear.example.test"
from = "home-a"

[[site]]
name = "main"
bucket = "rough-pear-site"

[[route]]
hosts = ["example-b.test"]
site = "main"

[[route]]
hosts = ["www.example-b.test"]
redirect = { to = "https://example-b.test" }

[capabilities."email.receive".options]
catch_all = true
forward_to = "owner@example.org"
forward_scope = "all"
"#;

/// What the zone lender adds: its own lease and a lease to another space, both for the web and
/// mail, each under the registry.
const LENDS: &str = r#"
[[lend]]
name = "rough-pear"
zone = "example-b.test"
to = "rough-pear"
for = ["site", "mail"]
registry = "home-a"

[[lend]]
name = "soft-plum"
zone = "example-b.test"
to = "soft-plum"
for = ["site", "mail"]
registry = "home-a"
"#;

fn parse(text: &str) -> Record {
    pigeon_spaces::parse(text).unwrap()
}

/// The zone lender: today's record with its two `[[lend]]` rows.
fn zone_lender() -> Record {
    let mut r = parse(ZONE);
    r.lend = parse(&format!(
        "id = \"x\"\ntitle = \"X\"\naccount = {{ kind = \"linked\" }}\n{LENDS}"
    ))
    .lend;
    r
}

/// The registry's registrations once the zone lender lends: each serves as before and
/// delegates to the zone lender.
fn registry_delegating() -> Record {
    let mut r = parse(REGISTRY);
    for l in &mut r.lend {
        l.delegate = vec![pigeon_spaces::record::Delegate {
            lender: "rough-pear".into(),
            zone: "example-b.test".into(),
            uses: vec!["site".into(), "mail".into()],
        }];
    }
    r
}

/// The borrower once it holds its second name.
fn headless_two_names() -> Record {
    let mut r = parse(HEADLESS);
    r.borrow.push(pigeon_spaces::Borrow {
        name: "soft-plum.example-b.test".into(),
        from: "rough-pear".into(),
        face: pigeon_spaces::Face::Gate,
    });
    r
}

fn resolved(r: &Record) -> Resolved {
    serde_json::from_value(json!({"space": r.id, "home": false, "entries": []})).unwrap()
}

fn built() -> Manifest {
    let entry = |n: u8| Entry {
        sha256: format!("{n:02x}").repeat(32),
        size: 10,
        content_type: "text/html; charset=utf-8".into(),
        cache_control: "public, max-age=300".into(),
    };
    Manifest {
        template: "site@1".into(),
        version: "1".into(),
        output: "v1:00".into(),
        objects: [("index.html".to_owned(), entry(1))].into(),
        bucket: None,
    }
}

/// One space's account, ledger and host state, applied on paper.
struct World {
    carries: Carries,
    record: Record,
    peers: Vec<Record>,
    account: Account,
    ledger: Ledger,
    uploads: BTreeMap<String, String>,
    published: Option<Manifest>,
    /// The lease table there, by digest, and whether it holds a lease.
    leases: Option<(String, bool)>,
    lend_key: Option<String>,
    copies: Vec<String>,
}

impl World {
    fn new(carries: Carries, record: Record, peers: Vec<Record>, zones: &[(&str, &str)]) -> Self {
        let account = Account {
            account_id: match &record.account {
                pigeon_spaces::Account::Linked { account_id } => account_id.clone(),
                _ => None,
            },
            workers_dev: Some("sub-a".into()),
            zones: zones
                .iter()
                .map(|(name, id)| SeenZone {
                    name: (*name).into(),
                    id: (*id).into(),
                    active: true,
                })
                .collect(),
            ..Default::default()
        };
        World {
            carries,
            record,
            peers,
            account,
            ledger: Ledger::default(),
            uploads: BTreeMap::new(),
            published: None,
            leases: None,
            lend_key: None,
            copies: vec![],
        }
    }

    /// The host's lease table and lending key, as spaces.host gives them when the settings
    /// hold `[leases]` and `[lend_key]`.
    fn lending(&self) -> Option<Lending> {
        if self.record.lend.is_empty() && self.leases.is_none() {
            return None;
        }
        let made = pigeon_spaces_names::lend::leases(&self.record, &self.peers, TODAY, &|_, _| {
            Some(pigeon_spaces_names::lend::Origin {
                origin: "https://origin.example.test".into(),
                forward_to: None,
            })
        })
        .unwrap();
        Some(Lending {
            bucket: format!("{}-site", self.record.id),
            key: "_pigeon/leases.json".into(),
            digest: made.digest(),
            hosts: made.table.rows.keys().cloned().collect(),
            current: self.leases.as_ref().map(|(d, _)| d.clone()),
            current_empty: self.leases.as_ref().is_none_or(|(_, any)| !any),
            key_bucket: format!("{}-site", self.record.id),
            key_key: "_pigeon/lend-key".into(),
            public: self.lend_key.clone(),
        })
    }

    fn try_plan(&self) -> Result<HostPlan, pigeon_kit::Problems> {
        let site = built();
        make(&Made {
            host: "host-a",
            carries: self.carries,
            record: &self.record,
            resolved: &resolved(&self.record),
            peers: self.peers.clone(),
            account: &self.account,
            ledger: &self.ledger,
            uploads: &self.uploads,
            published: self.published.as_ref(),
            buckets: vec![],
            lock: None,
            executor: None,
            importer: None,
            transcoder: None,
            tidy: None,
            imports: Default::default(),
            site: self.record.sites.first().map(|_| &site),
            bundle: Some("bundle-1".into()),
            lending: self.lending(),
            trusting: None,
            stage: None,
            today: TODAY,
            notes: vec![],
            copies: self.copies.clone(),
        })
    }

    fn plan(&self) -> HostPlan {
        self.try_plan().expect("plan")
    }

    /// The plan applied on paper: the account as its steps leave it, the ledger after each.
    fn apply(&mut self, p: &HostPlan) {
        assert!(!p.stopped, "{:#?}", p.lines);
        let a = &mut self.account;
        for s in &p.steps {
            let step = match s {
                HostStep::Space(step) => step,
                HostStep::Publish(publish) => {
                    self.published = Some(Manifest {
                        bucket: Some(publish.bucket.clone()),
                        ..built()
                    });
                    continue;
                }
                HostStep::Leases(w) => {
                    self.leases = Some((w.digest.clone(), !w.hosts.is_empty()));
                    continue;
                }
                HostStep::LendKey { .. } => {
                    self.lend_key = Some("lend-key-public".into());
                    continue;
                }
                _ => continue,
            };
            self.ledger = self.ledger.after(step);
            match step {
                Step::CreateBucket { name, .. } => a.buckets.push(name.clone()),
                Step::UploadWorker { name, .. } => {
                    if a.worker(name).is_none() {
                        a.workers.push(SeenWorker {
                            name: name.clone(),
                            workers_dev: false,
                            migration_tag: None,
                        });
                    }
                    self.uploads
                        .insert(name.clone(), p.bundle.clone().unwrap_or_default());
                }
                Step::EnableWorkersDev { name } => {
                    for w in a.workers.iter_mut().filter(|w| w.name == *name) {
                        w.workers_dev = true;
                    }
                }
                Step::AttachDomain {
                    hostname, worker, ..
                } => a.domains.push(SeenDomain {
                    hostname: hostname.clone(),
                    worker: worker.clone(),
                }),
                Step::AddDns {
                    name,
                    kind,
                    content,
                    proxied,
                    ..
                } => a.dns.push(SeenDns {
                    name: name.clone(),
                    kind: kind.clone(),
                    content: content.clone(),
                    proxied: *proxied,
                }),
                Step::RemoveDns {
                    name,
                    kind,
                    content,
                    ..
                } => a.dns.retain(|d| {
                    !(d.name == *name
                        && kind.as_ref().is_none_or(|k| *k == d.kind)
                        && content.as_ref().is_none_or(|c| *c == d.content))
                }),
                Step::AddRoute {
                    pattern, worker, ..
                } => a.routes.push(SeenRoute {
                    pattern: pattern.clone(),
                    worker: worker.clone(),
                }),
                Step::RemoveRoute { pattern, .. } => a.routes.retain(|r| r.pattern != *pattern),
                Step::EnableEmailRouting { zone, adds, .. } => {
                    a.dns.extend(adds.iter().cloned());
                    a.routing.retain(|r| r.zone != *zone);
                    a.routing.push(SeenRouting {
                        zone: zone.clone(),
                        enabled: true,
                        records: adds.clone(),
                    });
                }
                Step::DisableEmailRouting { zone, removes, .. } => {
                    a.dns.retain(|d| !removes.contains(d));
                    a.routing.retain(|r| r.zone != *zone);
                }
                Step::SetMailRule {
                    matches, worker, ..
                } => {
                    a.rules.retain(|r| r.matches != *matches);
                    a.rules.push(SeenRule {
                        matches: matches.clone(),
                        worker: Some(worker.clone()),
                        forward: vec![],
                        enabled: true,
                    });
                }
                Step::RemoveMailRule { matches, .. } => a.rules.retain(|r| r.matches != *matches),
                Step::AddDestination { email } => a.destinations.push(SeenDestination {
                    email: email.clone(),
                    verified: true,
                }),
                Step::RemoveDestination { email } => a.destinations.retain(|d| d.email != *email),
                _ => {}
            }
        }
    }

    /// Plans and applies until a plan changes nothing; that plan.
    fn settle(&mut self) -> HostPlan {
        for _ in 0..3 {
            let p = self.plan();
            if p.changes().next().is_none() {
                return p;
            }
            self.apply(&p);
        }
        let p = self.plan();
        panic!("not in step: {:#?}", p.lines);
    }
}

fn space_steps(p: &HostPlan) -> Vec<&Step> {
    p.steps
        .iter()
        .filter_map(|s| match s {
            HostStep::Space(s) => Some(s),
            _ => None,
        })
        .collect()
}

fn has(p: &HostPlan, f: impl Fn(&Step) -> bool) -> bool {
    space_steps(p).into_iter().any(f)
}

fn ok(p: &HostPlan, what: &str, name: &str) -> bool {
    has(
        p,
        |s| matches!(s, Step::Ok { what: w, name: n } if w == what && n == name),
    )
}

/// Every lender step for `host`'s mail, in zone `zone`.
fn mail_lease_added(p: &HostPlan, host: &str, worker: &str) -> bool {
    has(
        p,
        |s| matches!(s, Step::EnableEmailRouting { zone, .. } if zone == host),
    ) && has(p, |s| {
        matches!(s, Step::SetMailRule { matches, worker: w, replaces: false, .. }
            if *matches == format!("mail@{host}") && w == worker)
    }) && has(
        p,
        |s| matches!(s, Step::AddDns { name, kind, .. } if name == host && kind == "AAAA"),
    ) && has(
        p,
        |s| matches!(s, Step::AddDns { name, kind, .. } if *name == format!("*.{host}") && kind == "MX"),
    )
}

/// The zone lender, in step with its record of today, about to lend.
fn zone_lender_today() -> World {
    let mut w = World::new(
        Carries::BorrowerWithZone,
        parse(ZONE),
        vec![parse(REGISTRY)],
        &[("example-b.test", "zone-b")],
    );
    w.settle();
    w.record = zone_lender();
    w.peers = vec![registry_delegating(), headless_two_names()];
    w.leases = None;
    w.copies = vec![OWNER.into()];
    w
}

#[test]
fn a_borrower_with_a_zone_lends_beside_its_zones_own_steps() {
    let w = zone_lender_today();
    let p = w.plan();
    assert!(!p.stopped, "{:#?}", p.lines);
    assert!(
        p.lines.iter().all(|l| !l.contains("does not carry")),
        "{:#?}",
        p.lines
    );

    // The zone's own steps read as they did.
    for host in ["example-b.test", "www.example-b.test"] {
        assert!(ok(&p, "custom domain", host), "{:#?}", p.lines);
    }
    assert!(ok(&p, "Email Routing", "example-b.test"), "{:#?}", p.lines);
    assert!(ok(&p, "mail rule", "*@example-b.test"), "{:#?}", p.lines);
    assert!(ok(&p, "forward destination", OWNER), "{:#?}", p.lines);

    // The lender's: the wildcard and its route to the space's own Worker.
    assert!(has(
        &p,
        |s| matches!(s, Step::AddDns { name, kind, proxied: true, .. }
        if name == "*.example-b.test" && kind == "AAAA")
    ));
    assert!(has(
        &p,
        |s| matches!(s, Step::AddRoute { pattern, worker, .. }
        if pattern == "*.example-b.test/*" && worker == "rough-pear")
    ));
    // Each mail lease, the own one too, ruled to the space's own Worker.
    for host in ["rough-pear.example-b.test", "soft-plum.example-b.test"] {
        assert!(
            mail_lease_added(&p, host, "rough-pear"),
            "{host}: {:#?}",
            p.lines
        );
    }
    // The zone's wildcard MX and SPF.
    for (kind, content) in [
        ("MX", "route1.mx.cloudflare.net"),
        ("TXT", "v=spf1 include:_spf.mx.cloudflare.net ~all"),
    ] {
        assert!(has(
            &p,
            |s| matches!(s, Step::AddDns { name, kind: k, content: c, .. }
            if name == "*.example-b.test" && k == kind && c == content)
        ));
    }
    // Nothing in the registry's zone, and nothing removed.
    assert!(
        p.lines.iter().all(|l| !l.contains(".example.test")),
        "{:#?}",
        p.lines
    );
    assert!(!has(&p, |s| matches!(
        s,
        Step::RemoveDns { .. }
            | Step::RemoveRoute { .. }
            | Step::RemoveMailRule { .. }
            | Step::RemoveDestination { .. }
            | Step::DetachDomain { .. }
    )));
    // One forward destination: a lease copying to the space's own forward shares it.
    assert!(!has(&p, |s| matches!(s, Step::AddDestination { .. })));

    // The lease table (both names, the own lease with them) and the lending key.
    let leases = p
        .steps
        .iter()
        .find_map(|s| match s {
            HostStep::Leases(l) => Some(l),
            _ => None,
        })
        .expect("the lease table");
    assert_eq!(
        leases.hosts,
        ["rough-pear.example-b.test", "soft-plum.example-b.test"]
    );
    assert!(
        p.steps
            .iter()
            .any(|s| matches!(s, HostStep::LendKey { worker, .. } if worker == "rough-pear"))
    );

    // Applied, it is in step.
    let mut w = w;
    w.apply(&p);
    let again = w.plan();
    assert!(again.changes().next().is_none(), "{:#?}", again.lines);
}

#[test]
fn the_own_lease_has_no_forward_destination_of_its_own() {
    // No lease copies anywhere: the space's own forward is the only destination.
    let mut w = zone_lender_today();
    w.copies = vec![];
    let p = w.plan();
    assert!(!p.stopped, "{:#?}", p.lines);
    let dests: Vec<&Step> = space_steps(&p)
        .into_iter()
        .filter(|s| {
            matches!(
                s,
                Step::AddDestination { .. } | Step::RemoveDestination { .. }
            ) || matches!(s, Step::Ok { what, .. } if what == "forward destination")
        })
        .collect();
    assert_eq!(dests.len(), 1, "{dests:?}");
    assert!(ok(&p, "forward destination", OWNER));
    // A lease that copies elsewhere adds that one.
    w.copies = vec!["person-b@example.org".into()];
    let p = w.plan();
    assert!(has(
        &p,
        |s| matches!(s, Step::AddDestination { email } if email == "person-b@example.org")
    ));
}

#[test]
fn dropping_mail_from_one_row_removes_only_that_names_mail() {
    let mut w = zone_lender_today();
    w.settle();
    let plum = w
        .record
        .lend
        .iter_mut()
        .find(|l| l.name == "soft-plum")
        .unwrap();
    plum.uses = vec!["site".into()];
    let p = w.plan();
    assert!(!p.stopped, "{:#?}", p.lines);
    let host = "soft-plum.example-b.test";
    assert!(has(
        &p,
        |s| matches!(s, Step::RemoveMailRule { matches, .. }
        if *matches == format!("mail@{host}"))
    ));
    assert!(has(
        &p,
        |s| matches!(s, Step::RemoveDns { name, .. } if name == host)
    ));
    assert!(has(
        &p,
        |s| matches!(s, Step::RemoveDns { name, .. } if *name == format!("*.{host}"))
    ));
    // Its Email Routing goes off, and with it the MX and SPF the provider wrote at the name;
    // the other name and the zone keep theirs.
    assert!(routing_off(&p, host, "zone-b"), "{:#?}", p.lines);
    assert!(!has(
        &p,
        |s| matches!(s, Step::Keep { what, .. } if what == "Email Routing")
    ));
    let removed: Vec<String> = space_steps(&p)
        .into_iter()
        .filter(|s| {
            matches!(
                s,
                Step::RemoveDns { .. }
                    | Step::RemoveRoute { .. }
                    | Step::RemoveMailRule { .. }
                    | Step::DisableEmailRouting { .. }
            )
        })
        .map(Step::line)
        .collect();
    assert!(removed.iter().all(|l| l.contains(host)), "{removed:#?}");
    for ok_name in [
        "*.example-b.test/*",
        "mail@rough-pear.example-b.test",
        "*@example-b.test",
    ] {
        assert!(
            space_steps(&p)
                .into_iter()
                .any(|s| matches!(s, Step::Ok { name, .. } if name == ok_name)),
            "{ok_name}: {:#?}",
            p.lines
        );
    }
    assert!(ok(&p, "Email Routing", "rough-pear.example-b.test"));
    assert!(ok(&p, "Email Routing", "example-b.test"));

    // Applied, the name answers no mail lookup, and the plan is in step.
    w.apply(&p);
    assert!(
        w.account.dns.iter().all(
            |d| !(d.name == host || d.name.ends_with(&format!(".{host}"))) || d.kind == "AAAA"
        ),
        "{:#?}",
        w.account.dns
    );
    assert!(!w.ledger.email_routing.iter().any(|z| z == host));
    let again = w.plan();
    assert!(again.changes().next().is_none(), "{:#?}", again.lines);
}

/// Email Routing turned off for `host` under zone `zone_id`, removing its MX and SPF.
fn routing_off(p: &HostPlan, host: &str, zone_id: &str) -> bool {
    has(p, |s| match s {
        Step::DisableEmailRouting {
            zone,
            zone_id: z,
            removes,
        } => {
            zone == host
                && z == zone_id
                && removes.iter().filter(|d| d.kind == "MX").count() == 3
                && removes
                    .iter()
                    .any(|d| d.kind == "TXT" && d.content.contains("_spf.mx.cloudflare.net"))
                && removes.iter().all(|d| d.name == host)
        }
        _ => false,
    })
}

#[test]
fn a_name_off_mail_is_turned_off_from_its_records_alone() {
    // The account read names a lent name's Email Routing only while it is lent for mail: once
    // the row drops `mail`, the name's MX and SPF are what show it on.
    let mut w = zone_lender_today();
    w.settle();
    let host = "soft-plum.example-b.test";
    w.account.routing.retain(|r| r.zone != host);
    w.record
        .lend
        .iter_mut()
        .find(|l| l.name == "soft-plum")
        .unwrap()
        .uses = vec!["site".into()];
    let p = w.plan();
    assert!(!p.stopped, "{:#?}", p.lines);
    assert!(routing_off(&p, host, "zone-b"), "{:#?}", p.lines);
    let step = space_steps(&p)
        .into_iter()
        .find(|s| matches!(s, Step::DisableEmailRouting { .. }))
        .unwrap();
    assert_eq!(step.effects(), [pigeon_kit::declare::Effect::Delete]);
    assert_eq!(
        step.observes(),
        [format!("routing:{host}"), format!("mail_dns:{host}")]
    );
    assert!(
        step.line().starts_with(&format!(
            "turn off Email Routing for {host}: the provider removes MX"
        )),
        "{}",
        step.line()
    );

    // Already off by hand, with its records gone: nothing to do for it.
    w.account.dns.retain(|d| d.name != host || d.kind == "AAAA");
    let p = w.plan();
    assert!(!has(&p, |s| matches!(s, Step::DisableEmailRouting { .. })));
}

#[test]
fn a_name_off_mail_plans_alike_on_the_read_from_before_and_the_executors() {
    // The snapshot a proposal is planned on was read with the record the Worker served, which
    // still lends the name for mail, so it names the name's Email Routing; the executor reads
    // again with the proposal's record, which does not. Both plan, and digest, alike.
    let mut w = zone_lender_today();
    w.settle();
    let host = "soft-plum.example-b.test";
    assert!(w.account.routing_of(host).is_some_and(|r| r.enabled));
    w.record
        .lend
        .iter_mut()
        .find(|l| l.name == "soft-plum")
        .unwrap()
        .uses = vec!["site".into()];
    let before = w.plan();
    w.account.routing.retain(|r| r.zone != host);
    let executors = w.plan();
    assert!(routing_off(&before, host, "zone-b"), "{:#?}", before.lines);
    assert_eq!(before.lines, executors.lines);
    assert_eq!(before.digest, executors.digest);
}

#[test]
fn email_routing_pigeon_did_not_turn_on_is_never_turned_off() {
    let mut w = zone_lender_today();
    w.settle();
    // Another name's Email Routing, on by hand: its records and routing are there, and pigeon's
    // ledger does not hold it.
    let other = "elsewhere.example-b.test";
    for d in pigeon_spaces_names::plan::DnsRecord::mail(other) {
        w.account.dns.push(SeenDns {
            name: d.name,
            kind: d.kind,
            content: d.content,
            proxied: d.proxied,
        });
    }
    w.account.routing.push(SeenRouting {
        zone: other.into(),
        enabled: true,
        records: vec![],
    });
    for l in &mut w.record.lend {
        l.uses = vec!["site".into()];
    }
    let p = w.plan();
    assert!(!p.stopped, "{:#?}", p.lines);
    for host in ["rough-pear.example-b.test", "soft-plum.example-b.test"] {
        assert!(routing_off(&p, host, "zone-b"), "{host}: {:#?}", p.lines);
    }
    assert!(p.lines.iter().all(|l| !l.contains(other)), "{:#?}", p.lines);
    // The zone's own Email Routing and catch-all are as they were.
    assert!(ok(&p, "Email Routing", "example-b.test"));
    assert!(ok(&p, "mail rule", "*@example-b.test"));
}

#[test]
fn a_registration_plans_nothing_and_the_last_one_serving_drops_the_wildcard() {
    let mut w = World::new(
        Carries::Lender,
        parse(REGISTRY),
        vec![parse(ZONE), parse(HEADLESS)],
        &[("example.test", "zone-a")],
    );
    // What pigeon did not make is never touched.
    w.account.dns.push(SeenDns {
        name: "elsewhere.example.test".into(),
        kind: "CAA".into(),
        content: "0 issue \"ca.example.org\"".into(),
        proxied: false,
    });
    w.account.routes.push(SeenRoute {
        pattern: "example.test/elsewhere/*".into(),
        worker: "another".into(),
    });
    w.settle();
    assert!(ok(&w.plan(), "route", "*.example.test/*"));

    // Every row a registration: the wildcard, its route, the zone's wildcard MX and SPF, and
    // each name's records and rule go; the apex's site and mail stay.
    for l in &mut w.record.lend {
        l.uses.clear();
    }
    let p = w.plan();
    assert!(!p.stopped, "{:#?}", p.lines);
    assert!(has(
        &p,
        |s| matches!(s, Step::RemoveDns { name, kind: None, .. } if name == "*.example.test")
    ));
    assert!(has(
        &p,
        |s| matches!(s, Step::RemoveRoute { pattern, .. } if pattern == "*.example.test/*")
    ));
    for kind in ["MX", "TXT"] {
        assert!(has(
            &p,
            |s| matches!(s, Step::RemoveDns { name, kind: Some(k), .. }
            if name == "*.example.test" && k == kind)
        ));
    }
    for host in ["rough-pear.example.test", "soft-plum.example.test"] {
        assert!(has(
            &p,
            |s| matches!(s, Step::RemoveMailRule { matches, .. }
            if *matches == format!("mail@{host}"))
        ));
        assert!(has(
            &p,
            |s| matches!(s, Step::RemoveDns { name, .. } if name == host)
        ));
    }
    // Each name's Email Routing goes off; the apex's Email Routing and catch-all stay.
    for host in ["rough-pear.example.test", "soft-plum.example.test"] {
        assert!(routing_off(&p, host, "zone-a"), "{host}: {:#?}", p.lines);
    }
    assert!(!has(
        &p,
        |s| matches!(s, Step::DisableEmailRouting { zone, .. } if zone == "example.test")
    ));
    assert!(ok(&p, "Email Routing", "example.test"));
    for host in ["example.test", "www.example.test"] {
        assert!(ok(&p, "custom domain", host));
    }
    assert!(ok(&p, "mail rule", "*@example.test"));
    assert!(ok(&p, "forward destination", OWNER));
    assert!(
        p.lines
            .iter()
            .all(|l| !l.contains("CAA") && !l.contains("elsewhere"))
    );
    // The lease table is written empty.
    assert!(
        p.steps
            .iter()
            .any(|s| matches!(s, HostStep::Leases(l) if l.hosts.is_empty()))
    );

    // Applied, nothing of the names is left, and the plan is in step.
    w.apply(&p);
    let again = w.plan();
    assert!(again.changes().next().is_none(), "{:#?}", again.lines);
    assert!(
        w.account
            .routes
            .iter()
            .all(|r| r.pattern != "*.example.test/*")
    );
    assert!(w.account.dns.iter().any(|d| d.kind == "CAA"));
    assert!(w.account.dns.iter().all(|d| !d.name.contains("rough-pear")));
    assert!(w.account.dns.iter().all(|d| !d.name.contains("soft-plum")));
    assert_eq!(w.ledger.email_routing, ["example.test"]);
}

#[test]
fn a_borrower_without_a_zone_lends_nothing() {
    // A row under a zone it does not own is refused.
    let mut r = parse(HEADLESS);
    r.lend = parse(&format!(
        "id = \"x\"\ntitle = \"X\"\naccount = {{ kind = \"linked\" }}\n{LENDS}"
    ))
    .lend;
    r.lend.retain(|l| l.name == "rough-pear");
    r.lend[0].registry = None;
    let mut w = World::new(
        Carries::Borrower,
        r,
        vec![parse(REGISTRY), parse(ZONE)],
        &[("example-b.test", "zone-b")],
    );
    let e = w.try_plan().expect_err("refused");
    assert!(e.to_string().contains("not a zone the space owns"), "{e}");

    // A lease table it was given anyway is not written, and no lending key is made.
    w.record.lend.clear();
    w.leases = Some(("v1:aa".into(), true));
    let p = w.plan();
    assert!(p.stopped, "{:#?}", p.lines);
    assert!(
        p.lines
            .iter()
            .any(|l| l.starts_with("stop: a borrower's host does not carry what a lender writes")),
        "{:#?}",
        p.lines
    );
    assert!(p.approval.subjects.is_empty());
    assert!(
        !p.steps
            .iter()
            .any(|s| matches!(s, HostStep::Leases(_) | HostStep::LendKey { .. }))
    );
}

/// The shapes of today's three spaces plan as before L3: the same steps, by digest, from an
/// empty account and once in step.
#[test]
fn todays_spaces_plan_as_before() {
    let worlds = [
        World::new(
            Carries::Lender,
            parse(REGISTRY),
            vec![parse(ZONE), parse(HEADLESS)],
            &[("example.test", "zone-a")],
        ),
        World::new(
            Carries::Borrower,
            parse(HEADLESS),
            vec![parse(REGISTRY)],
            &[],
        ),
        World::new(
            Carries::BorrowerWithZone,
            parse(ZONE),
            vec![parse(REGISTRY)],
            &[("example-b.test", "zone-b")],
        ),
    ];
    let mut digests = Vec::new();
    for mut w in worlds {
        if w.carries == Carries::Lender {
            w.copies = vec![OWNER.into()];
        }
        let first = w.plan();
        digests.push(first.digest.clone());
        let settled = w.settle();
        digests.push(settled.digest);
    }
    // Taken from the planner before L3 (spaces.plan 0.8.0, spaces.names 0.3.1).
    assert_eq!(
        digests,
        [
            "v1:a1d3678560ff016a0ced9d77141839dd83c4bbd3448676cedea42d346210f0f0",
            "v1:b622f1c439e35c8477176a552438750c685fd4e17cbee4d0e41be4a28be78603",
            "v1:6730c989e70138c316fa74444df34a0bfa651482f03c8a10811c5f2378d35671",
            "v1:cec1b704e81f312227c7032d3e15506a47e2455d816fb2de85869f98f1a63288",
            "v1:37914507390b4f940dead4f78a7dbc56c9a68c71bcbc8a50bad5dcb1dd93f64c",
            "v1:9e1aa3f52db44236217a208abc20fdf680e0af9f2480c622b3e0f6571dc5523c",
        ],
        "{digests:#?}"
    );
}
