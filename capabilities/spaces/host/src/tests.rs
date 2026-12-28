#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

const BORROWER: &str = r#"
id = "rough-pear"
title = "rough-pear"
account = { kind = "home" }
worker = "space"

[capabilities.site]
pin = "^0.2"
placement = "inline"

[capabilities."email.receive"]
pin = "^0.1"
placement = "inline"

[capabilities."email.receive".options]
addresses = ["mail"]

[[borrow]]
name = "rough-pear.example.test"
from = "tenant-a"

[[site]]
name = "main"
bucket = "space-site"
build = ".pigeon/site.toml"
template = "site@1"

[[route]]
hosts = ["rough-pear.example.test"]
path = "/"
site = "main"
"#;

const BORROWER_HOST: &str = r#"
account = "00000000000000000000000000000001"
mail_bucket = "space-mail"
compatibility_date = "2026-11-01"

[lender]
space = "tenant-a"
name = "rough-pear.example.test"
for = ["site", "mail"]
key = ""

[ledger]
bucket = "space-site"
key = "_pigeon/ledger.json"

[manifest]
bucket = "space-site"
key = "_pigeon/site-manifest.json"

[uploads]
bucket = "space-site"
key = "_pigeon/uploads.json"
"#;

const LENDER: &str = r#"
id = "tenant-a"
title = "Tenant A"
account = { kind = "home" }
worker = "tenant-a"
worker_override = true

[capabilities.site]
pin = "^0.2"
placement = "inline"

[capabilities."email.receive"]
pin = "^0.1"
placement = "inline"

[capabilities."email.receive".options]
addresses = ["hello"]
forward_to = "${FORWARD_TO}"

[[zone]]
name = "example.test"
primary = true
face = "site"

[[site]]
name = "main"
bucket = "tenant-a-site"
build = ".pigeon/site.toml"
template = "site@1"

[[route]]
hosts = ["example.test"]
path = "/"
site = "main"

[[lend]]
name = "rough-pear"
to = "rough-pear"
for = ["site", "mail"]
"#;

const LENDER_HOST: &str = r#"
mail_bucket = "tenant-a-mail"
compatibility_date = "2026-11-01"

[ledger]
bucket = "tenant-a-site"
key = "_pigeon/ledger.json"

[manifest]
bucket = "tenant-a-site"
key = "_pigeon/site-manifest.json"

[uploads]
bucket = "tenant-a-site"
key = "_pigeon/uploads.json"

[leases]
bucket = "tenant-a-site"
key = "_pigeon/leases.json"

[lend_key]
bucket = "tenant-a-site"
key = "_pigeon/lend-key.pub"

[lend."rough-pear"]
origin = "https://space.example-sub.workers.dev"
forward_to = "${FORWARD_TO}"
"#;

/// The runtime's offer: `site` as a stand-in declaration (a template is its domain's alone).
pub fn offer_() -> Offer {
    offer(vec![
        Declaration::new(
            "site",
            "The site template.",
            pigeon_kit::Version::new(0, 2, 0),
        ),
        pigeon_email_receive::declaration(),
    ])
}

fn manifest() -> Manifest {
    let entry = |n: u8| pigeon_web::publish::Entry {
        sha256: format!("{n:02x}").repeat(32),
        size: 10,
        content_type: "text/html; charset=utf-8".into(),
        cache_control: "public, max-age=300".into(),
    };
    Manifest {
        template: "site".into(),
        version: "1".into(),
        output: "v1:00".into(),
        objects: [
            ("index.html".to_owned(), entry(1)),
            ("404.html".to_owned(), entry(2)),
        ]
        .into(),
        bucket: None,
    }
}

fn read(account: &str) -> Read {
    let mut r = Read::default();
    r.account.account_id = Some(account.into());
    r.account.workers_dev = Some("example-sub".into());
    r
}

#[test]
fn a_borrower_plans_its_buckets_site_and_worker_and_no_zone() {
    let s = Space::load(BORROWER, BORROWER_HOST, &offer_(), &|_| None).expect("loads");
    assert_eq!(s.carries(), Carries::Borrower);
    assert_eq!(s.worker().as_deref(), Some("space"));
    assert_eq!(
        s.account_id(Some("ffffffffffffffffffffffffffffffff"))
            .expect("account"),
        "00000000000000000000000000000001"
    );
    assert!(s.leases(Day(20_791)).expect("leases").is_none());
    let compiled = s.routes().expect("routes");
    assert_eq!(compiled.primary, "rough-pear.example.test");
    let p = s
        .plan(
            &read("00000000000000000000000000000001"),
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert!(!p.stopped, "{:#?}", p.lines);
    assert_eq!(p.stage, None);
    assert!(p.steps.iter().all(|s| !matches!(
        s,
        pigeon_spaces_plan::host::HostStep::Space(pigeon_spaces_plan::Step::AttachDomain { .. })
    )));
    assert!(s.notes.iter().any(|n| n.contains("no key")));
}

#[test]
fn a_lender_plans_its_zone_mail_and_leases() {
    let s = Space::load(LENDER, LENDER_HOST, &offer_(), &|v| {
        (v == "FORWARD_TO").then(|| "owner@example.org".to_owned())
    })
    .expect("loads");
    assert_eq!(s.carries(), Carries::Lender);
    assert_eq!(s.peers.len(), 1);
    assert_eq!(
        s.account_id(Some("ffffffffffffffffffffffffffffffff"))
            .expect("account"),
        "ffffffffffffffffffffffffffffffff"
    );
    let leases = s.leases(Day(20_791)).expect("leases").expect("a lender's");
    assert_eq!(
        leases.table.rows.keys().collect::<Vec<_>>(),
        ["rough-pear.example.test"]
    );
    let p = s
        .plan(
            &read("ffffffffffffffffffffffffffffffff"),
            Some(&manifest()),
            None,
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert_eq!(p.stage, Some(Stage::Mail));
    assert!(
        p.steps
            .iter()
            .any(|s| matches!(s, pigeon_spaces_plan::host::HostStep::Leases(_)))
    );
}

#[test]
fn settings_and_record_must_agree() {
    // A borrower's settings pinning another name.
    let other = BORROWER_HOST.replace("rough-pear.example.test", "blue-fig.example.test");
    assert!(Space::load(BORROWER, &other, &offer_(), &|_| None).is_err());
    // A lender lending a name the settings give no origin.
    let bare = LENDER_HOST.replace("[lend.\"rough-pear\"]", "[lend.\"blue-fig\"]");
    let e = Space::load(LENDER, &bare, &offer_(), &|_| None).expect_err("refused");
    assert!(e.to_string().contains("rough-pear"), "{e}");
}

#[test]
fn its_declaration_checks() {
    let problems = pigeon_kit::declare::check(&declaration());
    assert!(problems.is_empty(), "{problems}");
}

/// The borrower with its buckets by role: its one site, behind the gate, in the site bucket.
fn by_role() -> (String, String) {
    let record = BORROWER
        .replace("worker = \"space\"", "worker = \"rough-pear\"")
        .replace(
            "bucket = \"space-site\"",
            "bucket = \"rough-pear-site\"\nbucket_override = true",
        );
    let host = r#"
runtime = "0.2.0"
account = "00000000000000000000000000000001"
compatibility_date = "2026-11-01"
console = true

[buckets]
site = "rough-pear-site"
data = "rough-pear-data"
audit = "rough-pear-data-audit"

[audit]

[lender]
space = "tenant-a"
name = "rough-pear.example.test"
for = ["site", "mail"]
key = ""
"#;
    (record, host.to_owned())
}

#[test]
fn a_site_behind_the_gate_lives_in_the_site_bucket() {
    let (record, host) = by_role();
    let s = Space::load(&record, &host, &offer_(), &|_| None).expect("loads");
    assert_eq!(s.settings.mail_bucket, "rough-pear-data");
    assert_eq!(s.settings.site_bucket(), Some("rough-pear-site"));
    // Served to anyone, it lives there too: privacy is by key, not bucket.
    let public = record.replace("[[borrow]]", "[[borrow]]\nface = \"site\"");
    if let Ok(r) = parse_record(&public) {
        assert!(site_buckets(&r, &s.settings).is_empty());
    }
}

#[test]
fn a_site_is_refused_outside_the_site_bucket() {
    let (record, host) = by_role();
    let data = record.replace("rough-pear-site", "rough-pear-data");
    let e = Space::load(&data, &host, &offer_(), &|_| None).expect_err("refused");
    assert!(e.to_string().contains("lives in the site bucket"), "{e}");
    let other = record.replace("rough-pear-site", "rough-pear-elsewhere");
    assert!(Space::load(&other, &host, &offer_(), &|_| None).is_err());
}

#[test]
fn how_a_route_serves_follows_face_and_access() {
    let (record, _) = by_role();
    let mut r = parse_record(&record).unwrap();
    assert_eq!(served(&r, "rough-pear.example.test", "/"), Served::Gated);
    r.borrow[0].face = pigeon_spaces::record::Face::Site;
    assert_eq!(served(&r, "rough-pear.example.test", "/"), Served::Public);
    r.access.push(pigeon_spaces::record::AccessRule {
        hosts: vec!["rough-pear.example.test".into()],
        path: "/reports/".into(),
        allow: vec!["members".into()],
    });
    assert_eq!(served(&r, "rough-pear.example.test", "/"), Served::Mixed);
    assert_eq!(
        served(&r, "rough-pear.example.test", "/reports/"),
        Served::Gated
    );
    assert_eq!(
        served(&r, "rough-pear.example.test", "/reports/q4/"),
        Served::Gated
    );
}

fn changes(p: &HostPlan) -> Vec<String> {
    p.steps
        .iter()
        .filter(|s| s.changes())
        .map(|s| s.line())
        .collect()
}

#[test]
fn buckets_by_role_plan_every_bucket_the_lock_and_the_executor() {
    let (record, host) = by_role();
    let s = Space::load(&record, &host, &offer_(), &|_| None).expect("loads");
    assert!(s.settings.executor_object());
    let p = s
        .plan(
            &read("00000000000000000000000000000001"),
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert!(!p.stopped, "{:#?}", p.lines);
    let lines = changes(&p);
    for b in [
        "rough-pear-site",
        "rough-pear-site",
        "rough-pear-data",
        "rough-pear-data-audit",
    ] {
        assert_eq!(
            lines
                .iter()
                .filter(|l| **l == format!("create bucket {b}"))
                .count(),
            1,
            "{lines:#?}"
        );
    }
    assert!(
        lines.contains(
            &"lock bucket rough-pear-data-audit: nothing in it ever overwritten or deleted".into()
        ),
        "{lines:#?}"
    );
    let upload = p
        .steps
        .iter()
        .find_map(|s| match s {
            pigeon_spaces_plan::host::HostStep::Space(
                st @ pigeon_spaces_plan::Step::UploadWorker { .. },
            ) => Some(st.clone()),
            _ => None,
        })
        .expect("an upload");
    let pigeon_spaces_plan::Step::UploadWorker { name, executor, .. } = &upload else {
        unreachable!()
    };
    assert_eq!(name, "rough-pear");
    let x = executor.as_ref().expect("the executor's object");
    assert_eq!(
        (x.class.as_str(), x.tag.as_str(), x.migrate),
        ("Executor", "v1", true)
    );
    // The buckets and the lock come before the Worker.
    let at = |l: &str| p.lines.iter().position(|x| x.starts_with(l)).unwrap();
    assert!(at("lock bucket") < at("upload Worker"));
    assert!(at("create bucket rough-pear-data-audit") < at("lock bucket"));

    // Applied: the buckets pigeon's, the lock read, the Worker at v1 with the same bundle.
    let mut done = read("00000000000000000000000000000001");
    for st in p.steps.iter() {
        if let pigeon_spaces_plan::host::HostStep::Space(st) = st {
            done.ledger = done.ledger.after(st);
            match st {
                pigeon_spaces_plan::Step::CreateBucket { name, .. } => {
                    done.account.buckets.push(name.clone())
                }
                pigeon_spaces_plan::Step::UploadWorker { name, .. } => {
                    done.account
                        .workers
                        .push(pigeon_spaces_plan::account::SeenWorker {
                            name: name.clone(),
                            workers_dev: false,
                            migration_tag: Some("v1".into()),
                        });
                    done.uploads.bundles.insert(name.clone(), "bundle-1".into());
                }
                pigeon_spaces_plan::Step::TidyBucket { name } => {
                    done.account.tidy.push(name.clone())
                }
                _ => {}
            }
        }
    }
    done.account
        .locks
        .push(pigeon_spaces_plan::account::SeenLock {
            bucket: "rough-pear-data-audit".into(),
            locked: true,
            retention_days: None,
        });
    // Kept as a run keeps it: with the bucket it went to.
    done.manifest = Some(Manifest {
        bucket: Some("rough-pear-site".into()),
        ..manifest()
    });
    let again = s
        .plan(
            &done,
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    let left = changes(&again);
    assert!(
        left.iter().all(|l| l.contains("workers.dev")),
        "only the origin is left: {left:#?}"
    );
    // A lock taken off outside pigeon is planned back.
    done.account.locks[0].locked = false;
    let back = s
        .plan(
            &done,
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert!(changes(&back).iter().any(|l| l.starts_with("lock bucket")));
}

#[test]
fn the_old_form_plans_its_mail_bucket_and_no_executor_object() {
    let s = Space::load(BORROWER, BORROWER_HOST, &offer_(), &|_| None).expect("loads");
    assert!(!s.settings.executor_object());
    assert_eq!(s.settings.host_buckets(["space-site"]), ["space-mail"]);
}

const PEER_KEY: &str =
    "BJqZivj_I0AisOMo6Zvfju7ZHcwg1yTw35QgJkA1tdyH_DHAjCq4SfEDmFZi4F6jLSJRSnPJnX1ib0OWg4zRpiY";

/// The by-role borrower federating: its settings hold a trust key, its record trusts a
/// platform and shares a read with that platform's home space.
fn federating() -> (String, String) {
    let (record, host) = by_role();
    let record = format!(
        "{record}
[[trust]]
platform = \"platform-b.example.test\"
owner = \"home-b\"
issuer = \"https://platform-b.example.test\"
keys = [{{ kid = \"k1\", public = \"{PEER_KEY}\" }}]

[[share]]
peer = \"home-b@platform-b.example.test\"
person = \"person-b\"
app = \"console\"
tools = [\"site.publish\"]
"
    );
    let host = host.replace(
        "runtime = \"0.2.0\"",
        "runtime = \"0.2.0\"\nfederation = true",
    );
    (record, host)
}

#[test]
fn a_federating_host_plans_its_trust_key_after_the_worker() {
    let (record, host) = federating();
    let s = Space::load(&record, &host, &offer_(), &|_| None).expect("loads");
    let mut r = read("00000000000000000000000000000001");
    let p = s
        .plan(
            &r,
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert!(!p.stopped, "{:#?}", p.lines);
    assert!(
        p.steps.iter().any(|s| matches!(
            s,
            pigeon_spaces_plan::host::HostStep::TrustKey { bucket, key, .. }
                if bucket == "rough-pear-data" && key == pigeon_spaces::host::TRUST_KEY_PUB
        )),
        "{:#?}",
        p.lines
    );
    // Once made, the plan shows it and makes no other.
    r.trust_key = Some(PEER_KEY.to_owned());
    let again = s
        .plan(
            &r,
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert!(again.steps.iter().any(|s| matches!(
        s,
        pigeon_spaces_plan::host::HostStep::TrustKeyMade { public, .. } if public == PEER_KEY
    )));
}

#[test]
fn trust_rows_need_a_federating_host_and_a_home_record() {
    let (record, host) = federating();
    // Trust rows, and no trust key to sign with.
    let off = host.replace("federation = true", "");
    let e = Space::load(&record, &off, &offer_(), &|_| None).expect_err("refused");
    assert!(e.to_string().contains("federation = true"), "{e}");
    // A share naming a platform no row trusts loads, with a note.
    let untrusted = record.replace(
        "peer = \"home-b@platform-b.example.test\"",
        "peer = \"home-c@platform-c.example.test\"",
    );
    let problems = federation_problems(
        &pigeon_spaces::parse(&untrusted).expect("record"),
        &pigeon_spaces::host::HostSettings::parse("host.toml", &host).expect("settings"),
    );
    assert!(!problems.has_errors(), "{problems}");
    assert!(
        problems.to_string().contains("platform-c.example.test"),
        "{problems}"
    );
    // A linked space does not federate.
    let linked = BORROWER.replace(
        "account = { kind = \"home\" }",
        "account = { kind = \"linked\" }",
    );
    let problems = federation_problems(
        &pigeon_spaces::parse(&linked).expect("record"),
        &pigeon_spaces::host::HostSettings::parse("host.toml", &host).expect("settings"),
    );
    assert!(problems.to_string().contains("home space"), "{problems}");
}

#[test]
fn an_approver_from_another_platform_is_the_home_owner_of_a_trusted_one() {
    let (record, host) = federating();
    let with = |a: &str| {
        host.replace(
            "federation = true",
            &format!("federation = true\napprovers = [\"{a}\"]"),
        )
    };
    let problems = |h: &str| {
        federation_problems(
            &pigeon_spaces::parse(&record).expect("record"),
            &pigeon_spaces::host::HostSettings::parse("host.toml", h).expect("settings"),
        )
    };
    let ok = with("owner:home-b@platform-b.example.test");
    assert!(!problems(&ok).has_errors(), "{}", problems(&ok));
    Space::load(&record, &ok, &offer_(), &|_| None).expect("loads");
    let s = pigeon_spaces::host::HostSettings::parse("host.toml", &ok).expect("settings");
    assert!(s.approves("home-b", "Platform-B.example.test"));
    assert!(!s.approves("home-c", "platform-b.example.test"));

    let untrusted = problems(&with("owner:home-c@platform-c.example.test"));
    assert!(
        untrusted.to_string().contains("no [[trust]] row"),
        "{untrusted}"
    );
    let not_home = problems(&with("owner:other@platform-b.example.test"));
    assert!(
        not_home.to_string().contains("home space is home-b"),
        "{not_home}"
    );

    // The form, and federation, are the settings' own checks.
    let bad = with("home-b@platform-b.example.test");
    assert!(pigeon_spaces::host::HostSettings::parse("host.toml", &bad).is_err());
    let off = with("owner:home-b@platform-b.example.test").replace("federation = true\n", "");
    assert!(pigeon_spaces::host::HostSettings::parse("host.toml", &off).is_err());
}

#[test]
fn each_lease_may_copy_its_mail_to_its_own_address() {
    let forward = |v: &str| (v == "FORWARD_TO").then(|| "owner@example.org".to_owned());
    // The binding: the lender's own address.
    let s = Space::load(LENDER, LENDER_HOST, &offer_(), &forward).expect("loads");
    assert_eq!(s.copies, ["owner@example.org"]);
    // A literal: that lease's own.
    let own = LENDER_HOST.replace(
        "forward_to = \"${FORWARD_TO}\"",
        "forward_to = \"rough-pear@example.net\"",
    );
    let s = Space::load(LENDER, &own, &offer_(), &forward).expect("loads");
    assert_eq!(s.copies, ["rough-pear@example.net"]);
    let p = s
        .plan(
            &read("ffffffffffffffffffffffffffffffff"),
            Some(&manifest()),
            None,
            Day(20_791),
            vec![],
        )
        .expect("plan");
    let added: Vec<&str> = p
        .steps
        .iter()
        .filter_map(|s| match s {
            pigeon_spaces_plan::host::HostStep::Space(
                pigeon_spaces_plan::Step::AddDestination { email },
            ) => Some(email.as_str()),
            _ => None,
        })
        .collect();
    assert!(added.contains(&"rough-pear@example.net"), "{added:?}");
    // The binding unset: no copy, and a note.
    let s = Space::load(LENDER, LENDER_HOST, &offer_(), &|_| None).expect("loads");
    assert!(s.copies.is_empty());
    assert!(
        s.notes
            .iter()
            .any(|n| n.contains("lend.rough-pear.forward_to is unset"))
    );
}

#[test]
fn a_lease_copies_to_another_name_but_never_to_its_own() {
    let with = |to: &str| {
        LENDER_HOST.replace(
            "forward_to = \"${FORWARD_TO}\"",
            &format!("forward_to = \"{to}\""),
        )
    };
    let s = Space::load(LENDER, &with("mail@other.example.test"), &offer_(), &|_| {
        None
    })
    .expect("another name's address");
    assert_eq!(s.copies, ["mail@other.example.test"]);
    for own in [
        "mail@rough-pear.example.test",
        "x@a.rough-pear.example.test",
    ] {
        let e = Space::load(LENDER, &with(own), &offer_(), &|_| None).expect_err(own);
        assert!(e.to_string().contains("the lease's own name"), "{e}");
    }
}

#[test]
fn a_lent_names_mail_plans_alike_whether_or_not_the_read_saw_the_lease() {
    let s = Space::load(LENDER, LENDER_HOST, &offer_(), &|v| {
        (v == "FORWARD_TO").then(|| "owner@example.org".to_owned())
    })
    .expect("loads");
    // The account as a read with the record before the lease saw it: the zone, no Email
    // Routing for the lent name.
    let mut before = read("ffffffffffffffffffffffffffffffff");
    before
        .account
        .zones
        .push(pigeon_spaces_plan::account::SeenZone {
            name: "example.test".into(),
            id: "0000000000000000000000000000000a".into(),
            active: true,
        });
    // The same account as a read with the lease saw it: the name's routing, off, with the
    // records any lent name needs.
    let mut after = before.clone();
    after
        .account
        .routing
        .push(pigeon_spaces_plan::account::SeenRouting {
            zone: "rough-pear.example.test".into(),
            enabled: false,
            records: pigeon_spaces_names::plan::DnsRecord::mail("rough-pear.example.test")
                .iter()
                .map(|d| pigeon_spaces_plan::account::SeenDns {
                    name: d.name.clone(),
                    kind: d.kind.clone(),
                    content: d.content.clone(),
                    proxied: d.proxied,
                })
                .collect(),
        });
    let plan = |r: &Read| {
        s.plan(r, Some(&manifest()), None, Day(20_791), vec![])
            .expect("plan")
    };
    let (b, a) = (plan(&before), plan(&after));
    assert!(
        b.lines
            .iter()
            .any(|l| l.contains("rough-pear.example.test: the provider adds MX")),
        "{:#?}",
        b.lines
    );
    assert_eq!(b.lines, a.lines);
    assert_eq!(
        serde_json::to_value(&b.steps).unwrap(),
        serde_json::to_value(&a.steps).unwrap()
    );
    assert_eq!(b.approval.bundle, a.approval.bundle);
    assert_eq!(b.digest, a.digest);
}

/// The borrower with a zone of its own (plan.md E): its site public on the zone, `www`
/// redirected, every address at the zone received and forwarded; its lent name as before.
fn with_zone() -> (String, String) {
    let (record, host) = by_role();
    let record = record
        .replace(
            "addresses = [\"mail\"]",
            "addresses = []\ncatch_all = true\nforward_to = \"owner@example.org\"\nforward_scope = \"all\"",
        )
        .replace(
            "[[route]]\nhosts = [\"rough-pear.example.test\"]\npath = \"/\"\nsite = \"main\"\n",
            "[[zone]]\nname = \"example-b.test\"\nprimary = true\nface = \"site\"\n\n\
             [[route]]\nhosts = [\"example-b.test\"]\npath = \"/\"\nsite = \"main\"\n\n\
             [[route]]\nhosts = [\"www.example-b.test\"]\n\
             redirect = { to = \"https://example-b.test\", keep_path = true, status = 301 }\n",
        );
    (record, host)
}

#[test]
fn a_borrower_with_a_zone_plans_the_zones_domains_and_mail() {
    use pigeon_spaces_plan::Step;
    use pigeon_spaces_plan::account::SeenZone;
    use pigeon_spaces_plan::host::HostStep;

    let (record, host) = with_zone();
    let s = Space::load(&record, &host, &offer_(), &|_| None).expect("loads");
    assert_eq!(s.carries(), Carries::BorrowerWithZone);
    assert_eq!(s.stage(), Some(Stage::Mail));
    let compiled = s.routes().expect("routes");
    assert_eq!(compiled.primary, "example-b.test");
    assert!(
        compiled.zone_of("rough-pear.example.test").is_some(),
        "the lent name is still served"
    );

    let mut r = read("00000000000000000000000000000001");
    r.account.zones.push(SeenZone {
        name: "example-b.test".into(),
        id: "zone-b".into(),
        active: true,
    });
    let p = s
        .plan(
            &r,
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    let refused: Vec<&String> = p
        .lines
        .iter()
        .filter(|l| l.contains("does not carry"))
        .collect();
    assert!(refused.is_empty(), "{refused:#?}");
    let attached: Vec<&str> = p
        .steps
        .iter()
        .filter_map(|s| match s {
            HostStep::Space(Step::AttachDomain { hostname, .. }) => Some(hostname.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(attached, ["example-b.test", "www.example-b.test"]);
    // Mail on the own zone; nothing in the lender's zone.
    assert!(
        p.lines
            .iter()
            .any(|l| l.contains("example-b.test") && l.to_lowercase().contains("email routing")),
        "{:#?}",
        p.lines
    );
    assert!(
        p.lines
            .iter()
            .all(|l| !l.contains("example.test ") && !l.contains("rough-pear.example.test")),
        "{:#?}",
        p.lines
    );
}

#[test]
fn a_borrower_without_a_zone_still_refuses_a_zones_steps() {
    let (record, host) = by_role();
    let s = Space::load(&record, &host, &offer_(), &|_| None).expect("loads");
    assert_eq!(s.carries(), Carries::Borrower);
    assert!(pigeon_spaces_plan::host::unsupported(
        s.carries(),
        &pigeon_spaces_plan::Step::AttachDomain {
            hostname: "example-b.test".into(),
            zone_id: "zone-b".into(),
            worker: "rough-pear".into(),
        }
    ));
    assert!(!pigeon_spaces_plan::host::unsupported(
        Carries::BorrowerWithZone,
        &pigeon_spaces_plan::Step::AttachDomain {
            hostname: "example-b.test".into(),
            zone_id: "zone-b".into(),
            worker: "rough-pear".into(),
        }
    ));
}

#[test]
fn the_console_is_at_the_root_of_a_lent_name_that_serves_no_site() {
    // A lent name serving the site: `/console/`.
    let (record, host) = by_role();
    let s = Space::load(&record, &host, &offer_(), &|_| None).expect("loads");
    assert_eq!(s.console_page(), CONSOLE_PAGE);
    // The site on a zone of its own, the lent name the console's alone: `/`.
    let (record, host) = with_zone();
    let s = Space::load(&record, &host, &offer_(), &|_| None).expect("loads");
    assert_eq!(s.console_page(), ROOT_PAGE);
    // A lender's console shares its name with its site.
    let s = Space::load(LENDER, LENDER_HOST, &offer_(), &|_| None).expect("loads");
    assert_eq!(s.console_page(), CONSOLE_PAGE);
}

/// N6: the site's canonical base, which its feeds, sitemap and canonical links use, is the
/// borrower's own zone; the lent name mounts no site, so no build reads it.
#[test]
fn a_borrower_with_a_zone_builds_its_site_on_its_zone() {
    let (record, host) = with_zone();
    let s = Space::load(&record, &host, &offer_(), &|_| None).expect("loads");
    let compiled = s.routes().expect("routes");
    assert_eq!(
        pigeon_web_routes::canonical(&compiled, "main").as_deref(),
        Some("https://example-b.test")
    );
    if let Some(pigeon_web_routes::Host::Served { mounts, .. }) =
        compiled.hosts.get("rough-pear.example.test")
    {
        assert!(
            mounts
                .iter()
                .all(|m| !matches!(m.target, pigeon_web_routes::Target::Site(_))),
            "the lent name mounts a site"
        );
    }
}

/// A borrower's lent name with no route answers the console at its root: no note tells the
/// owner to redirect it (that would hide the console).
#[test]
fn a_lent_name_without_a_route_is_not_noted_as_unrouted() {
    let (record, host) = with_zone();
    let s = Space::load(&record, &host, &offer_(), &|_| None).expect("loads");
    let compiled = s.routes().expect("routes");
    assert!(
        compiled
            .notes
            .iter()
            .all(|n| n.code.as_str() != "web.routes.zone_unrouted"),
        "{:?}",
        compiled.notes
    );
}

/// The borrower with a zone, headless: approved from platform-b by its home space's owner,
/// who reads its proposals; its site public on its own zone.
fn headless() -> (String, String) {
    let (record, host) = with_zone();
    let record = format!(
        "{record}
[[trust]]
platform = \"platform-b.example.test\"
owner = \"home-b\"
issuer = \"https://platform-b.example.test\"
keys = [{{ kid = \"k1\", public = \"{PEER_KEY}\" }}]

[[share]]
peer = \"home-b@platform-b.example.test\"
person = \"owner\"
app = \"console\"
tools = [\"web.console.proposals\", \"web.console.account\"]
"
    );
    let host = host.replace(
        "console = true",
        "console = \"headless\"\nfederation = true\napprovers = [\"owner:home-b@platform-b.example.test\"]",
    );
    (record, host)
}

#[test]
fn a_headless_space_loads_with_its_approvers_shared_and_its_site_public() {
    let (record, host) = headless();
    let s = Space::load(&record, &host, &offer_(), &|_| None).expect("loads");
    assert!(s.settings.headless() && s.settings.executor_object());
    assert!(!s.settings.serves_console_page());
}

#[test]
fn a_headless_space_shares_its_proposals_with_each_approver() {
    let (record, host) = headless();
    let unshared = record.replace(
        "tools = [\"web.console.proposals\", \"web.console.account\"]",
        "tools = [\"web.console.account\"]",
    );
    let e = Space::load(&unshared, &host, &offer_(), &|_| None).expect_err("refused");
    assert!(e.to_string().contains("web.console.proposals"), "{e}");
    let someone_else = record.replace("person = \"owner\"", "person = \"person-b\"");
    assert!(Space::load(&someone_else, &host, &offer_(), &|_| None).is_err());
    // An approver whose platform no row trusts is refused as for any federating host.
    let untrusted = host.replace("platform-b.example.test\"]", "platform-c.example.test\"]");
    let e = Space::load(&record, &untrusted, &offer_(), &|_| None).expect_err("refused");
    assert!(e.to_string().contains("no [[trust]] row"), "{e}");
}

#[test]
fn a_headless_space_serves_no_site_behind_the_gate() {
    let (record, host) = headless();
    // Its zone's face the gate: the site behind it, and nobody signs in.
    let gated = record.replace("face = \"site\"", "face = \"gate\"");
    let e = Space::load(&gated, &host, &offer_(), &|_| None).expect_err("refused");
    assert!(e.to_string().contains("behind the gate"), "{e}");
    // Its site in the site bucket, served to anyone: nothing behind the gate.
    let problems = headless_problems(
        &pigeon_spaces::parse(&record).expect("record"),
        &HostSettings::parse("host.toml", &host).expect("settings"),
    );
    assert!(problems.is_empty(), "{problems}");
}

// buckets.hydrate, hosted (plan.md, B1).

const IMPORT_SPACE: &str = include_str!("../fixtures/hydrate/space.toml");
const IMPORT_HOST: &str = include_str!("../fixtures/hydrate/host.toml");

/// The runtime's offer with buckets.hydrate inline, from its own declaration.
fn offer_with_import() -> Offer {
    offer(vec![
        Declaration::new(
            "site",
            "The site template.",
            pigeon_kit::Version::new(0, 2, 0),
        ),
        pigeon_email_receive::declaration(),
        pigeon_buckets_hydrate::declaration(),
    ])
}

/// The fixture's record, buckets.hydrate pinned at its declaration's own version.
fn import_space() -> String {
    let v = pigeon_buckets_hydrate::declaration().version;
    let mut out = String::new();
    let mut in_import = false;
    for line in IMPORT_SPACE.lines() {
        if line.starts_with('[') {
            in_import = line == "[capabilities.\"buckets.hydrate\"]";
        }
        if in_import && line.starts_with("pin = ") {
            out.push_str(&format!("pin = \"^{}.{}\"\n", v.major, v.minor));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Every variable set, to a value no record may hold.
fn leaky(_: &str) -> Option<String> {
    Some("not-a-name".into())
}

/// An empty account holding the fixture's zone.
fn import_read(account: &str) -> Read {
    let mut r = read(account);
    r.account.zones.push(pigeon_spaces_plan::account::SeenZone {
        id: "zone-a".into(),
        name: "example.test".into(),
        active: true,
    });
    r
}

/// The fixture's host with a content bucket of its own, as settings from before B10 name one.
fn legacy_host() -> String {
    IMPORT_HOST.replace(
        "audit = \"home-a-data-audit\"\n",
        "audit = \"home-a-data-audit\"\ncontent = \"home-a-content\"\n",
    )
}

fn upload(p: &HostPlan) -> pigeon_spaces_plan::Step {
    p.steps
        .iter()
        .find_map(|s| match s {
            pigeon_spaces_plan::host::HostStep::Space(
                st @ pigeon_spaces_plan::Step::UploadWorker { .. },
            ) => Some(st.clone()),
            _ => None,
        })
        .expect("an upload")
}

#[test]
fn the_offer_carries_buckets_hydrate_inline_with_the_host_s_options() {
    let o = offer_with_import();
    let d = pigeon_buckets_hydrate::declaration();
    let found = o.find(HYDRATE);
    let e = found.first().expect("carried");
    assert_eq!(e.declaration.version, d.version);
    assert!(
        e.placements
            .allowed
            .contains(&pigeon_kit::declare::Placement::Inline)
    );
    // Its parts are the runtime's own.
    assert!(
        e.declaration.depends.is_empty(),
        "{:?}",
        e.declaration.depends
    );
    let names: Vec<&str> = e
        .declaration
        .options
        .iter()
        .map(|o| o.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "source", "endpoint", "region", "bucket", "imported", "prefix", "key_id", "secret"
        ]
    );
    // Without it, the offer is as before.
    assert_eq!(
        offer_(),
        offer(vec![
            Declaration::new(
                "site",
                "The site template.",
                pigeon_kit::Version::new(0, 2, 0)
            ),
            pigeon_email_receive::declaration(),
        ])
    );
}

#[test]
fn a_selection_of_buckets_hydrate_checks_against_the_offer_and_keeps_its_secrets_named() {
    let s = Space::load(&import_space(), IMPORT_HOST, &offer_with_import(), &leaky).expect("loads");
    let options = &s.record.selection(HYDRATE).expect("selected").options;
    // Named, never filled from the host's variables.
    assert_eq!(options["key_id"], "${SOURCE_KEY_ID}");
    assert_eq!(options["secret"], "${SOURCE_SECRET}");
    assert_eq!(
        hydrate_secrets(&s.record),
        [
            ("key_id", "SOURCE_KEY_ID".to_owned()),
            ("secret", "SOURCE_SECRET".to_owned())
        ]
    );
    let resolved = s.resolve().expect("resolves");
    let e = resolved
        .entries
        .iter()
        .find(|e| e.name == HYDRATE)
        .expect("an entry");
    assert_eq!(e.version, pigeon_buckets_hydrate::declaration().version);
    assert_eq!(e.placement, pigeon_kit::declare::Placement::Inline);
    assert_eq!(e.options["bucket"], "home-a-photos");
    assert_eq!(e.options["prefix"], "2024/");

    // Checked against the offer: a value in place of a secret's name, an option it lacks, one
    // missing.
    let load = |record: &str| {
        Space::load(record, IMPORT_HOST, &offer_with_import(), &|_| None)
            .expect("loads")
            .resolve()
    };
    let raw = import_space().replace("\"${SOURCE_SECRET}\"", "\"abcd1234\"");
    let e = load(&raw).expect_err("a value");
    assert!(e.to_string().contains("secret"), "{e}");
    assert!(!e.to_string().contains("abcd1234"), "never shown: {e}");
    let unknown = import_space().replace("prefix = \"2024/\"", "colour = \"blue\"");
    assert!(load(&unknown).is_err());
    let missing = import_space().replace("bucket = \"home-a-photos\"\n", "");
    let e =
        Space::load(&missing, IMPORT_HOST, &offer_with_import(), &|_| None).expect_err("missing");
    assert!(e.to_string().contains("needs bucket"), "{e}");
    // A host that does not carry it.
    let s = Space::load(&import_space(), IMPORT_HOST, &offer_(), &|_| None).expect("loads");
    assert!(s.resolve().is_err());
}

#[test]
fn a_selection_of_buckets_hydrate_needs_buckets_a_console_and_its_own_secrets() {
    let refused = |record: &str, host: &str, says: &str| {
        let e = Space::load(record, host, &offer_with_import(), &|_| None).expect_err(says);
        assert!(e.to_string().contains(says), "{says}: {e}");
    };
    // No `[buckets] content` is needed (B10): the data bucket is the content bucket.
    let s = Space::load(&import_space(), IMPORT_HOST, &offer_with_import(), &|_| {
        None
    })
    .expect("loads without content");
    assert_eq!(s.settings.content_bucket(), Some("home-a-data"));
    Space::load(
        &import_space(),
        &legacy_host(),
        &offer_with_import(),
        &|_| None,
    )
    .expect("loads with a legacy content bucket");
    // Before `[buckets]` a host has no data bucket to copy into.
    let start = IMPORT_HOST.find("[buckets]").expect("buckets");
    let old_layout = format!(
        "{}mail_bucket = \"home-a-mail\"\n\n[ledger]\nbucket = \"home-a-site\"\nkey = \
         \"_pigeon/ledger.json\"\n\n[manifest]\nbucket = \"home-a-site\"\nkey = \
         \"_pigeon/site-manifest.json\"\n\n[uploads]\nbucket = \"home-a-site\"\nkey = \
         \"_pigeon/uploads.json\"\n",
        &IMPORT_HOST[..start]
    );
    refused(&import_space(), &old_layout, "the settings need [buckets]");
    let no_console = IMPORT_HOST.replace("console = true\n", "");
    refused(&import_space(), &no_console, "need a console");
    let same = import_space().replace("${SOURCE_SECRET}", "${SOURCE_KEY_ID}");
    refused(&same, IMPORT_HOST, "each is a secret of its own");
    let theirs = import_space().replace("${SOURCE_SECRET}", "${TRUST_KEY}");
    refused(&theirs, IMPORT_HOST, "which the Worker holds for itself");
    // The content bucket alone is the host's to keep: no selection needed.
    let without = import_space()
        .split("[capabilities.\"buckets.hydrate\"]")
        .next()
        .expect("head")
        .to_owned()
        + IMPORT_SPACE
            .split_once("[[zone]]")
            .map(|(_, z)| format!("[[zone]]{z}"))
            .expect("zone")
            .as_str();
    Space::load(&without, IMPORT_HOST, &offer_with_import(), &|_| None).expect("loads");
}

/// plan.md S3: a record that still selects buckets.hydrate under its former name, pinned as
/// it was (^0.4), is refused with the migration; renamed and pinned ^0.5 it loads and resolves.
#[test]
fn a_record_that_selects_the_former_name_is_refused_with_the_migration() {
    let (former, _, now, pin) = RENAMED[0];
    assert_eq!(former, pigeon_buckets_hydrate::FORMER_NAME);
    assert_eq!(now, pigeon_buckets_hydrate::NAME);
    assert_eq!(pin, pigeon_buckets_hydrate::PIN);
    let v = pigeon_buckets_hydrate::declaration().version;
    assert!(pigeon_kit::Requirement::parse(pin).unwrap().matches(&v));

    let old = import_space()
        .replace(&format!("\"{now}\""), &format!("\"{former}\""))
        .replace(
            &format!("pin = \"^{}.{}\"", v.major, v.minor),
            "pin = \"^0.4\"",
        );
    assert!(
        old.contains("[capabilities.\"buckets.import\".options]"),
        "{old}"
    );
    let e = Space::load(&old, IMPORT_HOST, &offer_with_import(), &|_| None)
        .expect_err("the former name is refused");
    assert_eq!(e.codes(), ["spaces.host.renamed"], "{e}");
    assert!(
        e.to_string().contains(
            "buckets.import is now buckets.hydrate: rename [capabilities.\"buckets.import\"] \
             (and its options) to [capabilities.\"buckets.hydrate\"] with pin = \"^0.5\""
        ),
        "{e}"
    );
    // So is an exact pin of its last version under that name (0.4.5, runtime 0.13.3).
    let exact = old.replace("pin = \"^0.4\"", "pin = \"=0.4.5\"");
    let e = Space::load(&exact, IMPORT_HOST, &offer_with_import(), &|_| None).expect_err("0.4.5");
    assert_eq!(e.codes(), ["spaces.host.renamed"], "{e}");
    // Unpinned, it is the former capability too.
    let unpinned = old.replace("pin = \"^0.4\"\n", "");
    let e =
        Space::load(&unpinned, IMPORT_HOST, &offer_with_import(), &|_| None).expect_err("unpinned");
    assert_eq!(e.codes(), ["spaces.host.renamed"], "{e}");
    // A pin that allows none of its versions names whatever carries the name now: not this
    // check's (here, the catalogue's: this host does not carry it).
    let later = old.replace("pin = \"^0.4\"", "pin = \"^0.1\"");
    let s = Space::load(&later, IMPORT_HOST, &offer_with_import(), &|_| None)
        .expect("not the former capability");
    assert!(
        s.resolve()
            .unwrap_err()
            .to_string()
            .contains("does not carry buckets.import")
    );

    let s = Space::load(&import_space(), IMPORT_HOST, &offer_with_import(), &|_| {
        None
    })
    .expect("the new name loads");
    assert_eq!(
        s.resolve()
            .expect("resolves")
            .entry(now)
            .expect("entry")
            .version,
        v
    );
}

/// plan.md S4: the new `buckets.import` (0.1, Super Slurper) reuses the former name. A record
/// that pins it is left alone by `RENAMED`, and resolves to it beside `buckets.hydrate`; a pin
/// of the former versions is still refused.
#[test]
fn a_pin_of_the_new_buckets_import_is_not_the_former_one() {
    let (former, versions, _, _) = RENAMED[0];
    let new = pigeon_buckets_import::declaration();
    assert_eq!(new.name, former);
    assert!(!versions.contains(&new.version.to_string().as_str()));
    let offered = offer(vec![
        Declaration::new(
            "site",
            "The site template.",
            pigeon_kit::Version::new(0, 2, 0),
        ),
        pigeon_email_receive::declaration(),
        pigeon_buckets_hydrate::declaration(),
        new.clone(),
    ]);
    // The selection goes among the capabilities, before the zones.
    let record = |pin: &str| {
        let s = import_space();
        let at = s.find("\n[[zone]]").expect("zones");
        format!(
            "{}\n[capabilities.\"{former}\"]\npin = \"{pin}\"\nplacement = \"inline\"\n{}",
            &s[..at],
            &s[at..]
        )
    };
    for pin in ["^0.1".to_owned(), format!("={}", new.version)] {
        let pin = pin.as_str();
        let r = record(pin);
        let s = Space::load(&r, IMPORT_HOST, &offered, &|_| None)
            .unwrap_or_else(|e| panic!("{pin}: {e}"));
        let resolved = s.resolve().expect("resolves");
        assert_eq!(
            resolved.entry(former).expect("the new import").version,
            new.version,
            "{pin}"
        );
        assert!(resolved.entry(HYDRATE).is_some());
    }
    // Its own source key's secrets (0.7.2) are named, never filled from the host's variables.
    let keyed = format!(
        "{}[capabilities.\"{former}\".options]\nkey_id = \"${{IMPORT_KEY_ID}}\"\n\
         secret = \"${{IMPORT_SECRET}}\"\n",
        record("^0.1")
    );
    let s = Space::load(&keyed, IMPORT_HOST, &offered, &leaky).expect("loads");
    let options = &s.record.selection(former).expect("selected").options;
    assert_eq!(options["key_id"], "${IMPORT_KEY_ID}");
    assert_eq!(options["secret"], "${IMPORT_SECRET}");
    for pin in ["^0.4", "=0.4.5", "^0.2"] {
        let e = Space::load(&record(pin), IMPORT_HOST, &offered, &|_| None)
            .expect_err("the former capability");
        assert_eq!(e.codes(), ["spaces.host.renamed"], "{pin}: {e}");
    }
}

/// `buckets.export` (0.1): a selection resolves beside the import and the hydrate, and its
/// destination key's secrets (0.8.2) are named, never filled from the host's variables.
#[test]
fn a_selection_of_buckets_export_keeps_its_secrets_named() {
    let export = pigeon_buckets_export::declaration();
    assert!(SECRET_SELECTIONS.contains(&export.name.as_str()));
    let offered = offer(vec![
        Declaration::new(
            "site",
            "The site template.",
            pigeon_kit::Version::new(0, 2, 0),
        ),
        pigeon_email_receive::declaration(),
        pigeon_buckets_hydrate::declaration(),
        pigeon_buckets_import::declaration(),
        export.clone(),
    ]);
    let s = import_space();
    let at = s.find("\n[[zone]]").expect("zones");
    let record = format!(
        "{}\n[capabilities.\"buckets.export\"]\npin = \"^0.1\"\nplacement = \"inline\"\n\n\
         [capabilities.\"buckets.export\".options]\naccount = \"backblaze:home-a\"\n\
         region = \"us-west-004\"\nbucket = \"photos-copy-a\"\n\
         key_id = \"${{EXPORT_KEY_ID}}\"\nsecret = \"${{EXPORT_SECRET}}\"\n{}",
        &s[..at],
        &s[at..]
    );
    let s = Space::load(&record, IMPORT_HOST, &offered, &leaky).expect("loads");
    let resolved = s.resolve().expect("resolves");
    assert_eq!(
        resolved
            .entry("buckets.export")
            .expect("the export")
            .version,
        export.version
    );
    let options = &s
        .record
        .selection("buckets.export")
        .expect("selected")
        .options;
    assert_eq!(options["key_id"], "${EXPORT_KEY_ID}");
    assert_eq!(options["secret"], "${EXPORT_SECRET}");
}

#[test]
fn a_space_that_imports_into_its_data_bucket_plans_no_bucket_of_its_own() {
    let s = Space::load(&import_space(), IMPORT_HOST, &offer_with_import(), &|_| {
        None
    })
    .expect("loads");
    let p = s
        .plan(
            &import_read("00000000000000000000000000000001"),
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert!(!p.stopped, "{:#?}", p.lines);
    let mut made: Vec<String> = changes(&p)
        .into_iter()
        .filter_map(|l| l.strip_prefix("create bucket ").map(str::to_owned))
        .collect();
    made.sort();
    assert_eq!(
        made,
        ["home-a-data", "home-a-data-audit", "home-a-site"],
        "the three by role and no fourth"
    );
    assert!(
        p.lines.iter().all(|l| !l.contains("content")),
        "{:#?}",
        p.lines
    );
    // The importer's object is still made, once.
    assert!(
        upload(&p)
            .line()
            .ends_with("making its importer's Durable Object Importer (migration v2)"),
        "{}",
        upload(&p).line()
    );
    let b = s.settings.buckets.as_ref().expect("buckets");
    assert!(b.all().iter().all(|(r, _)| r.binding() != "CONTENT"));
}

#[test]
fn a_space_that_imports_plans_a_legacy_content_bucket_and_the_importer_once() {
    let host = legacy_host();
    let s = Space::load(&import_space(), &host, &offer_with_import(), &|_| None).expect("loads");
    let account = "00000000000000000000000000000001";
    let p = s
        .plan(
            &import_read(account),
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert!(!p.stopped, "{:#?}", p.lines);
    let lines = changes(&p);
    assert!(
        lines.contains(&"create bucket home-a-content".to_owned()),
        "{lines:#?}"
    );
    let up = upload(&p);
    assert!(
        up.line().ends_with(
            "making its executor's Durable Object Executor (migration v1), making its \
             importer's Durable Object Importer (migration v2)"
        ),
        "{}",
        up.line()
    );
    let pigeon_spaces_plan::Step::UploadWorker { inline, .. } = &up else {
        unreachable!()
    };
    assert!(
        inline.iter().any(|i| i.starts_with("buckets.hydrate@")),
        "{inline:?}"
    );
    assert!(
        p.lines
            .iter()
            .position(|l| l == "create bucket home-a-content")
            < p.lines.iter().position(|l| l.starts_with("upload Worker"))
    );
    // Its content bucket kept tidy (0.18.0), once made.
    assert!(
        p.lines
            .iter()
            .position(|l| l == "create bucket home-a-content")
            < p.lines
                .iter()
                .position(|l| l.starts_with("tidy bucket home-a-content: ")),
        "{:#?}",
        p.lines
    );

    // Applied: the buckets made, the lock read, the Worker at v2 with the same bundle.
    let mut done = import_read(account);
    for st in &p.steps {
        if let pigeon_spaces_plan::host::HostStep::Space(st) = st {
            done.ledger = done.ledger.after(st);
            match st {
                pigeon_spaces_plan::Step::CreateBucket { name, .. } => {
                    done.account.buckets.push(name.clone())
                }
                pigeon_spaces_plan::Step::UploadWorker { name, .. } => {
                    done.account
                        .workers
                        .push(pigeon_spaces_plan::account::SeenWorker {
                            name: name.clone(),
                            workers_dev: false,
                            migration_tag: Some("v2".into()),
                        });
                    done.uploads.bundles.insert(name.clone(), "bundle-1".into());
                }
                pigeon_spaces_plan::Step::TidyBucket { name } => {
                    done.account.tidy.push(name.clone())
                }
                _ => {}
            }
        }
    }
    done.account
        .locks
        .push(pigeon_spaces_plan::account::SeenLock {
            bucket: "home-a-data-audit".into(),
            locked: true,
            retention_days: None,
        });
    done.manifest = Some(Manifest {
        bucket: Some("home-a-site".into()),
        ..manifest()
    });
    let again = s
        .plan(
            &done,
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    let left = changes(&again);
    assert!(
        left.iter()
            .all(|l| !l.contains("bucket") && !l.contains("upload")),
        "{left:#?}"
    );
    // Uploaded again (a new bundle): bound, neither class made again.
    let next = s
        .plan(
            &done,
            Some(&manifest()),
            Some("bundle-2".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    let pigeon_spaces_plan::Step::UploadWorker {
        executor, importer, ..
    } = upload(&next)
    else {
        unreachable!()
    };
    assert_eq!(
        (executor.map(|x| x.migrate), importer.map(|x| x.migrate)),
        (Some(false), Some(false))
    );
    // A Worker at v1 from before: only the importer's class is made.
    done.account.workers[0].migration_tag = Some("v1".into());
    let from_v1 = s
        .plan(
            &done,
            Some(&manifest()),
            Some("bundle-2".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert!(
        upload(&from_v1).line().ends_with(
            "with its executor's Durable Object Executor, making its importer's Durable \
             Object Importer (migration v2)"
        ),
        "{}",
        upload(&from_v1).line()
    );
}

fn digest_of(record: &str, host: &str, offer: &Offer, account: &str) -> String {
    let s = Space::load(record, host, offer, &|v| {
        (v == "FORWARD_TO").then(|| "owner@example.org".to_owned())
    })
    .expect("loads");
    s.plan(
        &read(account),
        Some(&manifest()),
        Some("bundle-1".into()),
        Day(20_791),
        vec![],
    )
    .expect("plan")
    .digest
}

/// A space that does not select buckets.hydrate plans byte for byte as before B1: the digests
/// below are these fixtures' plans made on the commit before it, and the runtime's offer
/// carrying buckets.hydrate changes none of them. (Re-pinned with email.receive 0.1.1, whose
/// declaration the offer carries; and with runtime 0.14's one site bucket, for the borrower's and
/// the headless space's settings.)
#[test]
fn without_the_selection_a_lender_a_borrower_and_a_headless_space_plan_as_before() {
    let (borrower, borrower_host) = by_role();
    let (headless, headless_host) = headless();
    for (what, record, host, account, before) in [
        (
            "lender",
            LENDER,
            LENDER_HOST,
            "ffffffffffffffffffffffffffffffff",
            "v1:38b1e30a13ead1af1a862bd16399931215cc91c9b22658bed366f60851a72f7d",
        ),
        (
            "borrower",
            borrower.as_str(),
            borrower_host.as_str(),
            "00000000000000000000000000000001",
            "v1:f1a7c361bcbd0a57959b02065550f8e71605f1d5b89cab38b9776fe997f3b705",
        ),
        (
            "headless",
            headless.as_str(),
            headless_host.as_str(),
            "00000000000000000000000000000001",
            "v1:150c6d36e402d2a6cb012e6a2e49d4fe851b528c4e4ccdd1e4b2d8464a5a6bfe",
        ),
    ] {
        for o in [offer_(), offer_with_import()] {
            assert_eq!(digest_of(record, host, &o, account), before, "{what}");
        }
    }
}

/// A release that names a capability this build does not carry inline (a Worker planning its
/// own upgrade to a runtime that adds one) is planned as this build's offer: the name is passed
/// over, the versions it does carry are the release's, and a space that selects the capability
/// is still refused when it is resolved (and so planned), since the offer lacks it.
#[test]
fn a_release_naming_a_capability_this_build_lacks_is_planned_without_it() {
    let without = offer(vec![
        Declaration::new(
            "site",
            "The site template.",
            pigeon_kit::Version::new(0, 2, 0),
        ),
        pigeon_email_receive::declaration(),
    ]);
    let release: std::collections::BTreeMap<String, String> = [
        ("buckets.hydrate".to_owned(), "0.5.0".to_owned()),
        ("site".to_owned(), "0.2.5".to_owned()),
    ]
    .into_iter()
    .collect();
    let planned = offer_as(&without, &release).expect("passed over");
    let names: Vec<&str> = planned
        .entries
        .iter()
        .map(|e| e.declaration.name.as_str())
        .collect();
    assert!(!names.contains(&"buckets.hydrate"), "{names:?}");
    let site = planned
        .entries
        .iter()
        .find(|e| e.declaration.name == "site")
        .expect("site");
    assert_eq!(site.declaration.version, pigeon_kit::Version::new(0, 2, 5));
    let bad: std::collections::BTreeMap<String, String> = [("site".to_owned(), "two".to_owned())]
        .into_iter()
        .collect();
    assert!(
        offer_as(&without, &bad).is_err(),
        "a version that does not read"
    );
    let lacking = Space::load(&import_space(), IMPORT_HOST, &planned, &|_| None).expect("loads");
    let refused = lacking
        .resolve()
        .expect_err("a space that selects it is refused");
    assert!(
        refused
            .to_string()
            .contains("does not carry buckets.hydrate"),
        "{refused}"
    );
    let carrying = offer_as(&offer_with_import(), &release).unwrap();
    let s = Space::load(&import_space(), IMPORT_HOST, &carrying, &|_| None).expect("loads");
    assert!(s.resolve().is_ok(), "a build that carries it resolves it");
}

/// plan.md L1: a borrower with a zone of its own that lends names of it under a registry,
/// one of them its own id.
fn zone_lender() -> (String, String) {
    let (record, host) = with_zone();
    let record = format!(
        "{record}\n[[lend]]\nname = \"soft-plum\"\nzone = \"example-b.test\"\nto = \"soft-plum\"\n\
         for = [\"site\", \"mail\"]\nregistry = \"tenant-a\"\n\n\
         [[lend]]\nname = \"rough-pear\"\nzone = \"example-b.test\"\nto = \"rough-pear\"\n\
         for = [\"site\", \"mail\"]\nregistry = \"tenant-a\"\n"
    );
    let host = format!(
        "{host}\n[leases]\nbucket = \"rough-pear-data\"\nkey = \"_pigeon/leases.json\"\n\n\
         [lend_key]\nbucket = \"rough-pear-data\"\nkey = \"_pigeon/lend-key.pub\"\n\n\
         [registry]\nspace = \"tenant-a\"\nkey = \"\"\n\n\
         [lend.\"soft-plum.example-b.test\"]\norigin = \"https://soft-plum.example-sub.workers.dev\"\n"
    );
    (record, host)
}

#[test]
fn a_borrower_with_a_zone_lends_under_a_registry() {
    let (record, host) = zone_lender();
    let s = Space::load(&record, &host, &offer_(), &|_| None).expect("loads");
    assert_eq!(s.carries(), Carries::BorrowerWithZone);
    assert!(s.peers.iter().any(|p| p.id == "tenant-a"));
    assert!(s.peers.iter().any(|p| p.id == "soft-plum"));
    assert!(!s.peers.iter().any(|p| p.id == "rough-pear"));
    // The console stays on the lent name, and also answers on its own lease's.
    assert_eq!(s.console_name().as_deref(), Some("rough-pear.example.test"));
    assert_eq!(
        s.console_names(),
        ["rough-pear.example.test", "rough-pear.example-b.test"]
    );
}

#[test]
fn a_borrower_without_a_zone_lends_nothing() {
    let (record, host) = zone_lender();
    let record = record.replace(
        "[[zone]]\nname = \"example-b.test\"\nprimary = true\nface = \"site\"\n",
        "",
    );
    let e = validate(
        &parse_record(&record).unwrap(),
        &HostSettings::parse(PATH, &host).unwrap(),
    );
    assert!(e.to_string().contains("lends nothing"), "{e}");
    // Settings that lend beside a record that does not are refused alike.
    let (record, host) = by_role();
    let host =
        format!("{host}\n[leases]\nbucket = \"rough-pear-data\"\nkey = \"_pigeon/leases.json\"\n");
    let e = Space::load(&record, &host, &offer_(), &|_| None).expect_err("refused");
    assert!(e.to_string().contains("lends nothing"), "{e}");
}

#[test]
fn a_registry_is_pinned_and_named_alike() {
    let (record, host) = zone_lender();
    let load = |r: &str, h: &str| Space::load(r, h, &offer_(), &|_| None);
    // A row naming a registry the settings do not pin.
    let unpinned = host.replace("[registry]\nspace = \"tenant-a\"\nkey = \"\"\n", "");
    let e = load(&record, &unpinned).expect_err("refused");
    assert!(e.to_string().contains("pin none"), "{e}");
    // A row naming another registry than the one pinned.
    let other = host.replace(
        "[registry]\nspace = \"tenant-a\"",
        "[registry]\nspace = \"tenant-c\"",
    );
    assert!(load(&record, &other).is_err());
    // A zone lender's row without `registry` under `[registry]`: the own lease is refused,
    // and a registry no row names is refused.
    let bare = record.replace("registry = \"tenant-a\"\n", "");
    assert!(load(&bare, &host).is_err());
    let one_bare = record.replacen("registry = \"tenant-a\"\n", "", 1);
    let e = load(&one_bare, &host).expect_err("refused");
    assert!(
        e.to_string().contains("every [[lend]] row is delegated"),
        "{e}"
    );
    let (lender_record, lender_host) = (LENDER, LENDER_HOST);
    let pinned = format!("{lender_host}\n[registry]\nspace = \"home-a\"\n");
    let e = load(lender_record, &pinned).expect_err("refused");
    assert!(e.to_string().contains("no [[lend]] row names it"), "{e}");
}

#[test]
fn the_console_name_is_one_of_the_space_s_names() {
    let (record, host) = zone_lender();
    let load = |h: String| Space::load(&record, &h, &offer_(), &|_| None);
    let named = |n: &str| format!("console_name = \"{n}\"\n{host}");
    let s = load(named("rough-pear.example-b.test")).expect("own lease");
    assert_eq!(
        s.console_name().as_deref(),
        Some("rough-pear.example-b.test")
    );
    assert_eq!(
        s.console_names(),
        ["rough-pear.example-b.test", "rough-pear.example.test"]
    );
    assert!(load(named("rough-pear.example.test")).is_ok());
    // The apex of one of its zones is one of its names: listed first, the others after it.
    let s = load(named("example-b.test")).expect("the zone's apex");
    assert_eq!(
        s.console_names(),
        [
            "example-b.test",
            "rough-pear.example.test",
            "rough-pear.example-b.test"
        ]
    );
    // Not a name of the space: a zone it does not name, a name it lends to another, a
    // stranger.
    for n in [
        "example-c.test",
        "soft-plum.example-b.test",
        "blue-fig.example.test",
    ] {
        let e = load(named(n)).expect_err(n);
        assert!(
            e.to_string().contains("not one of the space's names"),
            "{e}"
        );
    }
    // Without a console it names nothing.
    let off = named("rough-pear.example.test").replace("console = true\n", "");
    assert!(load(off).is_err());
}

#[test]
fn a_borrower_pins_a_lender_per_borrowed_name() {
    let (record, host) = by_role();
    let record = format!(
        "{record}\n[[borrow]]\nname = \"rough-pear.example-b.test\"\nfrom = \"tenant-b\"\n"
    );
    // Each `[[borrow]]` needs its entry.
    let e = Space::load(&record, &host, &offer_(), &|_| None).expect_err("refused");
    assert!(e.to_string().contains("pin no [lender]"), "{e}");
    let two = host.replace("[lender]", "[[lender]]")
        + "\n[[lender]]\nspace = \"tenant-b\"\nname = \"rough-pear.example-b.test\"\n\
           for = [\"site\", \"mail\"]\nkey = \"\"\n";
    let s = Space::load(&record, &two, &offer_(), &|_| None).expect("two lenders");
    assert_eq!(s.settings.lenders().len(), 2);
    assert_eq!(s.peers.len(), 2);
    assert_eq!(s.carries(), Carries::Borrower);
    assert_eq!(s.console_name().as_deref(), Some("rough-pear.example.test"));
    assert_eq!(
        s.console_names(),
        ["rough-pear.example.test", "rough-pear.example-b.test"]
    );
    // An entry whose name is not labelled with the record's id.
    let stray = two.replace(
        "name = \"rough-pear.example-b.test\"",
        "name = \"blue-fig.example-b.test\"",
    );
    let e = Space::load(&record, &stray, &offer_(), &|_| None).expect_err("refused");
    assert!(
        e.to_string().contains("the label of the name it borrows"),
        "{e}"
    );
}

#[test]
fn one_lender_table_loads_as_before() {
    let (record, host) = by_role();
    let one = Space::load(&record, &host, &offer_(), &|_| None).expect("table");
    let list = host.replace("[lender]", "[[lender]]");
    let many = Space::load(&record, &list, &offer_(), &|_| None).expect("list of one");
    assert_eq!(one, many);
    assert_eq!(
        one.console_name().as_deref(),
        Some("rough-pear.example.test")
    );
    let lender = Space::load(LENDER, LENDER_HOST, &offer_(), &|_| None).expect("lender");
    assert_eq!(lender.console_name().as_deref(), Some("example.test"));
    assert_eq!(lender.console_names(), ["example.test"]);
}

#[test]
fn a_borrower_s_gate_is_its_lender_s() {
    let (record, host) = by_role();
    // Both at the default: nothing to say.
    let s = Space::load(&record, &host, &offer_(), &|_| None).expect("loads");
    assert!(gate_problems(&s.record, &s.settings).is_empty());
    // Its own elsewhere while the lender's pin says the default.
    let moved = format!("{host}\n[gate]\npath = \"/_pigeon/door/\"\n");
    let e = Space::load(&record, &moved, &offer_(), &|_| None).expect_err("refused");
    assert!(
        e.to_string().contains("a borrower's gate is its lender's"),
        "{e}"
    );
    assert!(e.to_string().contains("spaces.host.gate"), "{e}");
    // The lender's pinned at the same path: held.
    let both = moved.replace("key = \"\"", "key = \"\"\ngate = \"/_pigeon/door/\"");
    Space::load(&record, &both, &offer_(), &|_| None).expect("loads");
    // A lender pinned elsewhere, the borrower at the default: refused.
    let theirs = host.replace("key = \"\"", "key = \"\"\ngate = \"/_pigeon/door/\"");
    assert!(Space::load(&record, &theirs, &offer_(), &|_| None).is_err());
}

#[test]
fn the_gate_s_path_is_never_one_of_the_worker_s_own() {
    let (record, host) = by_role();
    for bad in [
        "/_pigeon/console/",
        "/_pigeon/site/",
        "/_pigeon/federation/x/",
    ] {
        let text = format!(
            "{}\n[gate]\npath = \"{bad}\"\n",
            host.replace("key = \"\"", &format!("key = \"\"\ngate = \"{bad}\""))
        );
        let e = Space::load(&record, &text, &offer_(), &|_| None).expect_err(bad);
        assert!(
            e.to_string().contains("under the Worker's own"),
            "{bad}: {e}"
        );
    }
}

/// Settings shaped as the hosts' own (a lender with a console and a zone it lends under, a
/// headless borrower), names changed to examples: they read with `[buckets] site` and `[gate]`.
#[test]
fn settings_shaped_as_the_hosts_read_with_the_site_bucket_and_the_gate() {
    let lender = r#"
runtime = "0.14.0"
console = true
federation = true
console_name = "home-a.example.test"
account = "00000000000000000000000000000001"
compatibility_date = "2026-11-01"
static_cache = "public, max-age=3600"

[buckets]
site = "home-a-site"
data = "home-a-data"
audit = "home-a-data-audit"

[audit]

[gate]
unsigned = "redirect"

[lender]
space = "registry-a"
name = "home-a.example-registry.test"
for = ["site", "mail"]
key = "bfklvi5CbTurWHNksEg-bLk-hfIH_t5MHI5xW77G3Lg"

[registry]
space = "registry-a"
key = "bfklvi5CbTurWHNksEg-bLk-hfIH_t5MHI5xW77G3Lg"

[leases]
bucket = "home-a-data"
key = "_pigeon/leases.json"

[lend_key]
bucket = "home-a-data"
key = "_pigeon/lend-key.pub"

[lend."tenant-b"]
origin = "https://tenant-b.example-sub.workers.dev"
forward_to = "${FORWARD_TO}"
"#;
    let s = HostSettings::parse("host.toml", lender).expect("the lender's");
    assert_eq!(s.site_bucket(), Some("home-a-site"));
    assert_eq!(s.gate().unsigned, pigeon_spaces::host::Unsigned::Redirect);
    assert_eq!(s.gate().path, pigeon_web_routes::gate::PATH);
    assert!(s.gate().site_link);
    let headless = r#"
runtime = "0.14.0"
console = "headless"
federation = true
console_name = "tenant-b.example.test"
approvers = ["owner:home-a@home-a.example.test"]
account = "00000000000000000000000000000001"
compatibility_date = "2026-11-01"

[buckets]
site = "tenant-b-site"
data = "tenant-b-data"
audit = "tenant-b-data-audit"

[audit]

[gate]
unsigned = "refuse"

[[lender]]
space = "registry-a"
name = "tenant-b.example-registry.test"
for = ["site", "mail"]
key = "bfklvi5CbTurWHNksEg-bLk-hfIH_t5MHI5xW77G3Lg"

[[lender]]
space = "home-a"
name = "tenant-b.example.test"
for = ["site", "mail"]
key = "pnN7dSj7fwaR63t_hRd1qvkRsI7KdjrVN_n5rtFjP8Q"
"#;
    let s = HostSettings::parse("host.toml", headless).expect("the borrower's");
    assert_eq!(s.gate().unsigned, pigeon_spaces::host::Unsigned::Refuse);
    assert_eq!(s.lenders().len(), 2);
    // As they are written now, with the pair: read as `site` = `public` for the step onto this
    // runtime (0.17.1).
    let old = headless.replace(
        "site = \"tenant-b-site\"",
        "public = \"tenant-b-public-site\"\ngated = \"tenant-b-gated-site\"",
    );
    let s = HostSettings::parse("host.toml", &old).expect("the old pair");
    assert_eq!(
        s.buckets.as_ref().expect("buckets").site,
        "tenant-b-public-site"
    );
    // A registry without `[buckets]` reads as before.
    let registry = r#"
runtime = "0.14.0"
console = "headless"
federation = true
approvers = ["owner:home-a@home-a.example.test"]
account = "00000000000000000000000000000002"
mail_bucket = "registry-a-mail"
compatibility_date = "2026-11-01"

[ledger]
bucket = "registry-a-site"
key = "_pigeon/ledger.json"

[manifest]
bucket = "registry-a-site"
key = "_pigeon/site-manifest.json"

[uploads]
bucket = "registry-a-site"
key = "_pigeon/uploads.json"
"#;
    let s = HostSettings::parse("host.toml", registry).expect("the registry's");
    assert_eq!(s.site_bucket(), None);
    assert_eq!(s.gate, None);
}

#[test]
fn a_plan_names_the_paths_a_publish_makes_public() {
    use crate::made_public_note;
    use pigeon_web::publish::{Entry, Manifest};
    let manifest = |keys: &[&str]| Manifest {
        template: "site@1".into(),
        version: "0.2.8".into(),
        output: "sha256:00".into(),
        objects: keys
            .iter()
            .map(|k| {
                (
                    (*k).to_owned(),
                    Entry {
                        sha256: "00".into(),
                        size: 1,
                        content_type: "text/html".into(),
                        cache_control: "no-cache".into(),
                    },
                )
            })
            .collect(),
        bucket: None,
    };
    let before = manifest(&["index.html", "_private/posts/a/index.html"]);
    let same = manifest(&["index.html", "_private/posts/a/index.html"]);
    assert_eq!(made_public_note(Some(&before), &same), None);
    assert_eq!(made_public_note(None, &same), None);
    let opened = manifest(&["index.html", "posts/a/index.html"]);
    let note = made_public_note(Some(&before), &opened).expect("a note");
    assert!(
        note.starts_with("1 path that is private now becomes public"),
        "{note}"
    );
    assert!(note.contains("posts/a/index.html"), "{note}");
}

/// The by-role borrower with its repository in Artifacts (plan.md A1).
fn in_artifacts() -> (String, String) {
    let (record, host) = by_role();
    let record = record.replacen(
        "\n[",
        "\nrepo = { kind = \"artifacts\", namespace = \"rough-pear\", repo = \"rough-pear\" }\n\n[",
        1,
    );
    (record, host)
}

#[test]
fn a_space_in_artifacts_plans_its_repositories_queue_and_subscriptions_once() {
    use pigeon_spaces_plan::artifacts::{SeenArtifacts, SeenQueue, SeenSubscription};
    use pigeon_spaces_plan::host::HostStep;
    let (record, host) = in_artifacts();
    let s = Space::load(&record, &host, &offer_(), &|_| None).expect("loads");
    // Nothing read of Artifacts: the plan stops, so nothing is made blind.
    let mut r = read("00000000000000000000000000000001");
    let p = s
        .plan(
            &r,
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert!(p.stopped, "{:#?}", p.lines);
    // An empty account: everything is made, after the Worker, each its own subject.
    r.account.artifacts = Some(SeenArtifacts::default());
    let p = s
        .plan(
            &r,
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert!(!p.stopped, "{:#?}", p.lines);
    let made: Vec<String> = p
        .steps
        .iter()
        .filter_map(|s| match s {
            HostStep::Artifacts(a) => Some(a.line()),
            _ => None,
        })
        .collect();
    assert_eq!(made.len(), 7, "{made:#?}");
    assert_eq!(made[0], "make Artifacts namespace rough-pear");
    assert!(made.contains(
        &"fork Artifacts repository rough-pear/rough-pear as rough-pear/rough-pear-work".to_owned()
    ));
    let worker = p
        .steps
        .iter()
        .position(|s| s.line().starts_with("upload Worker"))
        .expect("the Worker");
    let first = p
        .steps
        .iter()
        .position(|s| matches!(s, HostStep::Artifacts(_)))
        .expect("artifacts");
    assert!(worker < first, "{:#?}", p.lines);
    let addressed = p
        .approval
        .subjects
        .0
        .iter()
        .filter(|s| s.to.tool_ref().to_string() == "cloud.cloudflare.artifacts")
        .count();
    assert_eq!(addressed, 7);
    // Everything there: adopted as it is, nothing made, nothing to approve for it.
    let all = |ns: &str, repo: &str| SeenSubscription {
        id: format!("s-{repo}"),
        namespace: ns.into(),
        repo: repo.into(),
        events: vec!["pushed".into()],
    };
    r.account.artifacts = Some(SeenArtifacts {
        namespace: true,
        repos: vec!["rough-pear".into(), "rough-pear-work".into()],
        queue: Some(SeenQueue {
            id: "q1".into(),
            consumers: vec!["rough-pear".into()],
        }),
        subscriptions: vec![
            all("rough-pear", "rough-pear"),
            all("rough-pear", "rough-pear-work"),
        ],
    });
    let p = s
        .plan(
            &r,
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert!(!p.stopped, "{:#?}", p.lines);
    assert!(!p.steps.iter().any(|s| matches!(s, HostStep::Artifacts(_))));
}

#[test]
fn settings_with_the_old_bucket_pair_plan_with_a_note() {
    let (record, host) = by_role();
    let host = host.replace(
        "site = \"rough-pear-site\"",
        "public = \"rough-pear-site\"\ngated = \"rough-pear-gated-site\"",
    );
    let s = Space::load(&record, &host, &offer_(), &|_| None).expect("loads");
    assert!(
        s.notes.iter().any(|n| n.contains("names the old pair")
            && n.contains("`gated` (rough-pear-gated-site) is no longer bound")),
        "{:#?}",
        s.notes
    );
}

/// S2, S5: a selection may read one of the space's `[buckets] imported` instead of an S3
/// source: no key, no endpoint. Its plan binds the bucket to the Worker (`IMPORTED_0` at the
/// runtime) and never makes it. A bucket the settings do not import, both sources at once, or
/// `IMPORTED_` as a secret's name, is refused.
#[test]
fn a_selection_may_read_an_imported_bucket() {
    let host = IMPORT_HOST.replace(
        "audit = \"home-a-data-audit\"\n",
        "audit = \"home-a-data-audit\"\nimported = [\"home-a-old-photos\"]\n",
    );
    let mut r2 = String::new();
    let mut options = false;
    for line in import_space().lines() {
        if line.starts_with('[') {
            options = line == "[capabilities.\"buckets.hydrate\".options]";
        }
        let s3 = [
            "source =",
            "endpoint =",
            "region =",
            "bucket =",
            "key_id =",
            "secret =",
        ];
        if options && s3.iter().any(|k| line.starts_with(k)) {
            continue;
        }
        r2.push_str(line);
        r2.push('\n');
        if line == "[capabilities.\"buckets.hydrate\".options]" {
            r2.push_str("imported = \"home-a-old-photos\"\n");
        }
    }
    let s = Space::load(&r2, &host, &offer_with_import(), &|_| None).expect("loads");
    assert!(hydrate_secrets(&s.record).is_empty());
    s.resolve().expect("resolves");
    let account = "00000000000000000000000000000001";
    let mut read = import_read(account);
    read.account.buckets.push("home-a-old-photos".into());
    let p = s
        .plan(
            &read,
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    let pigeon_spaces_plan::Step::UploadWorker { imported, .. } = upload(&p) else {
        unreachable!()
    };
    assert_eq!(imported, ["home-a-old-photos"]);
    assert!(
        !changes(&p)
            .iter()
            .any(|l| l.contains("create bucket home-a-old-photos"))
    );

    let refused = |record: &str, host: &str, says: &str| {
        let e = Space::load(record, host, &offer_with_import(), &|_| None).expect_err(says);
        assert!(e.to_string().contains(says), "{e}");
    };
    refused(&r2, IMPORT_HOST, "need it in [buckets] imported");
    let both = r2.replace(
        "imported = \"home-a-old-photos\"\n",
        "imported = \"home-a-old-photos\"\nbucket = \"home-a-photos\"\n",
    );
    refused(&both, &host, "not both: leave bucket out");
    let reserved = import_space().replace("${SOURCE_SECRET}", "${IMPORTED_KEY}");
    refused(&reserved, IMPORT_HOST, "which the Worker holds for itself");
}

const HOME_A: &str = include_str!("../fixtures/home-a/space.toml");
const HOME_A_HOST: &str = include_str!("../fixtures/home-a/host.toml");

/// The fixture's settings without the console's new keys: its console on its own lease, as
/// before the console moved to the apex.
fn home_a_before() -> String {
    HOME_A_HOST
        .replace(
            "[[moved]]\nfrom = \"home-a.example.test\"\nto = \"https://example.test\"\n",
            "",
        )
        .lines()
        .filter(|l| {
            !l.starts_with("console_path")
                && !l.starts_with("console_host_scripts")
                && !l.starts_with("csp")
        })
        .map(|l| format!("{l}\n"))
        .collect::<String>()
        .replace(
            "console_name = \"example.test\"",
            "console_name = \"home-a.example.test\"",
        )
}

fn home_a_with(host: &str) -> Result<Space, Problems> {
    Space::load(HOME_A, host, &offer_(), &|_| None)
}

/// The errors `validate` finds for the fixture's record with `host`, by code.
fn home_a_errors(record: &str, host: &str) -> Vec<(String, String)> {
    let settings = HostSettings::parse(PATH, host).expect("settings read");
    validate(&parse_record(record).expect("record reads"), &settings)
        .iter()
        .filter(|p| p.is_error())
        .map(|p| (p.code.as_str().to_owned(), p.message.clone()))
        .collect()
}

fn refused_as(errors: &[(String, String)], code: &pigeon_kit::Code, says: &str) -> bool {
    errors
        .iter()
        .any(|(c, m)| c == code.as_str() && m.contains(says))
}

/// home-a: its console, gate and passkeys on its zone's apex, the page under /_pigeon/, its
/// site at every other path; its own lease's name moved to the apex.
#[test]
fn home_a_s_console_is_on_its_zone_s_apex_beside_its_site() {
    let s = home_a_with(HOME_A_HOST).expect("loads");
    assert_eq!(s.console_name().as_deref(), Some("example.test"));
    assert_eq!(s.console_names(), ["example.test", "home-a.example.test"]);
    assert_eq!(s.console_page(), "/_pigeon/");
    assert_eq!(s.console_hosts(), ["example.test"]);
    assert!(
        s.notes.iter().any(
            |n| n.contains("https://static.cloudflareinsights.com shares the console's origin")
        ),
        "{:?}",
        s.notes
    );
    assert_eq!(s.settings.moved.len(), 1);
    // Before: the console on the own lease, at `/console/` (and the lease serves no site).
    let before = home_a_with(&home_a_before()).expect("loads");
    assert_eq!(
        before.console_name().as_deref(),
        Some("home-a.example.test")
    );
    assert_eq!(before.console_page(), CONSOLE_PAGE);
    assert!(before.console_hosts().is_empty());
}

/// A headless console has no page, no sign-in and no session, so its site's outside scripts
/// share no console's origin: an analytics beacon in its `csp` needs no `console_host_scripts`.
#[test]
fn a_headless_console_s_site_may_load_outside_scripts() {
    let s = home_a_with(HOME_A_HOST).expect("loads");
    let mut settings = s.settings.clone();
    settings.console = pigeon_spaces::host::ConsoleMode::Headless;
    settings.console_name = None;
    settings.console_path = None;
    settings.console_host_scripts.clear();
    assert!(console_hosts(&s.record, &settings).is_empty());
    let problems = console_host_problems(&s.record, &settings);
    assert!(problems.is_empty(), "{problems}");
}

/// Where the console is and what it moved from changes no step of a plan: the steps and the
/// approval's bundle are the same with and without the new keys.
#[test]
fn the_console_s_path_and_moved_names_reach_no_plan_step() {
    let plan = |host: &str| {
        home_a_with(host)
            .expect("loads")
            .plan(
                &read("00000000000000000000000000000001"),
                Some(&manifest()),
                Some("bundle-1".into()),
                Day(20_791),
                vec![],
            )
            .expect("plan")
    };
    let (a, b) = (plan(HOME_A_HOST), plan(&home_a_before()));
    assert_eq!(
        serde_json::to_value(&a.steps).unwrap(),
        serde_json::to_value(&b.steps).unwrap()
    );
    assert_eq!(a.approval.bundle, b.approval.bundle);
}

#[test]
fn a_console_name_on_a_zone_the_record_does_not_name_is_refused() {
    let host = HOME_A_HOST.replace(
        "console_name = \"example.test\"",
        "console_name = \"example-c.test\"",
    );
    let e = home_a_errors(HOME_A, &host);
    assert!(
        refused_as(&e, &codes::CONSOLE_NAME, "not one of the space's names"),
        "{e:?}"
    );
}

#[test]
fn the_console_s_path_is_the_worker_s_own_or_outside_it() {
    let with = |p: &str| {
        HOME_A_HOST.replace(
            "console_path = \"/_pigeon/\"",
            &format!("console_path = \"{p}\""),
        )
    };
    for p in ["/_pigeon/", "/admin/", "/a/b/"] {
        assert!(home_a_with(&with(p)).is_ok(), "{p}");
    }
    for (p, says) in [
        ("/_pigeon", "starts and ends with `/`"),
        ("admin/", "starts and ends with `/`"),
        ("/a?b/", "a path alone"),
        ("/a#b/", "a path alone"),
        ("/a//b/", "a path alone"),
        ("/a b/", "a path alone"),
        ("/a/../", "no `.` or `..`"),
        ("/_pigeon/console/", "inside /_pigeon/"),
        ("/_pigeon/gate/", "inside /_pigeon/"),
    ] {
        let e = home_a_errors(HOME_A, &with(p));
        assert!(refused_as(&e, &codes::CONSOLE_PATH, says), "{p}: {e:?}");
    }
    // `/` only on a name that serves no site.
    let e = home_a_errors(HOME_A, &with("/"));
    assert!(
        refused_as(&e, &codes::CONSOLE_PATH, "only on a name that serves"),
        "{e:?}"
    );
    let e = home_a_errors(
        HOME_A,
        &home_a_before().replace("console = true", "console = true\nconsole_path = \"/\""),
    );
    assert!(e.is_empty(), "the own lease serves no site: {e:?}");
    // A page needs a console that serves one.
    let off = with("/admin/").replace("console = true", "console = false");
    let e = home_a_errors(HOME_A, &off);
    assert!(refused_as(&e, &codes::CONSOLE_PATH, "serve none"), "{e:?}");
}

#[test]
fn a_site_route_on_a_console_host_keeps_out_of_the_worker_s_and_the_console_s_paths() {
    let route = |path: &str| {
        format!(
            "{HOME_A}\n[[route]]\nhosts = [\"example.test\"]\npath = \"{path}\"\nsite = \"main\"\n"
        )
    };
    for path in ["/_pigeon/", "/_pigeon/blog/"] {
        let e = home_a_errors(&route(path), HOME_A_HOST);
        assert!(
            refused_as(&e, &codes::CONSOLE_PATH, "everything under /_pigeon/"),
            "{path}: {e:?}"
        );
    }
    let admin = HOME_A_HOST.replace("console_path = \"/_pigeon/\"", "console_path = \"/admin/\"");
    for path in ["/admin/", "/admin/old/"] {
        let e = home_a_errors(&route(path), &admin);
        assert!(
            refused_as(&e, &codes::CONSOLE_PATH, "is the console's page"),
            "{path}: {e:?}"
        );
    }
    // Under `/_pigeon/` the site keeps `/console/`.
    let e = home_a_errors(&route("/console/"), HOME_A_HOST);
    assert!(
        !e.iter().any(|(c, _)| c == codes::CONSOLE_PATH.as_str()),
        "{e:?}"
    );
}

#[test]
fn a_console_host_s_csp_lets_in_only_the_scripts_it_names() {
    let csp = |c: &str| {
        let line = HOME_A_HOST
            .lines()
            .find(|l| l.starts_with("csp = "))
            .unwrap()
            .to_owned();
        HOME_A_HOST.replace(&line, &format!("csp = \"{c}\""))
    };
    let not_named = HOME_A_HOST.replace(
        "console_host_scripts = [\"https://static.cloudflareinsights.com\"]\n",
        "",
    );
    let e = home_a_errors(HOME_A, &not_named);
    assert!(
        refused_as(
            &e,
            &codes::CONSOLE_HOST,
            "script-src lists https://static.cloudflareinsights.com"
        ),
        "{e:?}"
    );
    assert!(
        refused_as(
            &e,
            &codes::CONSOLE_HOST,
            "connect-src lists https://cloudflareinsights.com"
        ),
        "{e:?}"
    );
    for (c, says) in [
        (
            "script-src 'self' 'unsafe-inline'",
            "script-src lists 'unsafe-inline'",
        ),
        (
            "script-src 'self' https://cdn.example.test",
            "lists https://cdn.example.test",
        ),
        (
            "script-src-elem https://cdn.example.test",
            "script-src-elem lists",
        ),
        (
            "default-src 'self' https://cdn.example.test",
            "default-src lists",
        ),
        (
            "script-src 'self'; connect-src https://api.example.test",
            "connect-src lists",
        ),
        ("script-src 'self'; connect-src *", "connect-src lists *"),
    ] {
        let e = home_a_errors(HOME_A, &csp(c));
        assert!(refused_as(&e, &codes::CONSOLE_HOST, says), "{c}: {e:?}");
    }
    for c in [
        "",
        "default-src 'none'",
        "script-src 'self' https://static.cloudflareinsights.com/",
        "default-src 'self'; script-src https://static.cloudflareinsights.com; connect-src 'self' https://cloudflareinsights.com https://static.cloudflareinsights.com",
    ] {
        let e = home_a_errors(HOME_A, &csp(c));
        assert!(e.is_empty(), "{c}: {e:?}");
    }
    let bad = HOME_A_HOST.replace(
        "[\"https://static.cloudflareinsights.com\"]",
        "[\"static.cloudflareinsights.com\"]",
    );
    let e = home_a_errors(HOME_A, &bad);
    assert!(
        refused_as(
            &e,
            &codes::CONSOLE_HOST,
            "https:// and a lowercase host only"
        ),
        "{e:?}"
    );
    // What the site itself loads is named too.
    let s = parse_record(HOME_A).unwrap();
    let settings = HostSettings::parse(PATH, HOME_A_HOST).unwrap();
    let named = [
        "https://static.cloudflareinsights.com",
        "https://cloudflareinsights.com",
    ];
    assert!(!console_host_csp_problems(&s, &settings, &named).has_errors());
    let e = console_host_csp_problems(&s, &settings, &["https://cdn.example.test"]);
    assert!(
        e.to_string()
            .contains("the site loads https://cdn.example.test"),
        "{e}"
    );
    // A space whose console shares no name with its site is not asked: the console on its
    // own lease, or no console.
    let apart = csp("script-src https://cdn.example.test")
        .replace(
            "console_name = \"example.test\"",
            "console_name = \"home-a.example.test\"",
        )
        .replace(
            "[[moved]]\nfrom = \"home-a.example.test\"\nto = \"https://example.test\"\n",
            "",
        )
        .replace("console_path = \"/_pigeon/\"\n", "");
    let e = home_a_errors(HOME_A, &apart);
    assert!(e.is_empty(), "{e:?}");
    let s = home_a_with(&apart).expect("loads");
    assert!(
        s.notes.iter().any(|n| n.contains("are not needed")),
        "{:?}",
        s.notes
    );
}

#[test]
fn a_moved_name_is_the_space_s_own_and_moves_to_its_console_or_zone() {
    let moved = |from: &str, to: &str| {
        HOME_A_HOST.replace(
            "[[moved]]\nfrom = \"home-a.example.test\"\nto = \"https://example.test\"\n",
            &format!("[[moved]]\nfrom = \"{from}\"\nto = \"{to}\"\n"),
        )
    };
    for (from, to) in [
        ("home-a.example.test", "https://example.test"),
        ("old.example.test", "https://example.test/"),
        ("www.example.test", "https://example.test"),
    ] {
        let e = home_a_errors(HOME_A, &moved(from, to));
        assert!(e.is_empty(), "{from} -> {to}: {e:?}");
    }
    for (from, to, says) in [
        (
            "home-b.example.test",
            "https://example.test",
            "lent to another space",
        ),
        (
            "example-c.test",
            "https://example.test",
            "not one of the space's names",
        ),
        ("example.test", "https://example.test", "the console's name"),
        (
            "home-a.example.test",
            "https://example.test/blog/",
            "https:// and a host only",
        ),
        (
            "home-a.example.test",
            "http://example.test",
            "https:// and a host only",
        ),
        (
            "home-a.example.test",
            "https://example-c.test",
            "neither the console's name",
        ),
        (
            "home-a.example.test",
            "https://home-a.example.test",
            "moves to itself",
        ),
    ] {
        let e = home_a_errors(HOME_A, &moved(from, to));
        assert!(refused_as(&e, &codes::MOVED, says), "{from} -> {to}: {e:?}");
    }
    let twice = format!(
        "{HOME_A_HOST}\n[[moved]]\nfrom = \"Home-A.example.test\"\nto = \"https://example.test\"\n"
    );
    let e = home_a_errors(HOME_A, &twice);
    assert!(refused_as(&e, &codes::MOVED, "moved twice"), "{e:?}");
    // A name it borrows is its lender's to answer.
    let (record, host) = zone_lender();
    let host = format!(
        "{host}\n[[moved]]\nfrom = \"rough-pear.example.test\"\nto = \"https://example-b.test\"\n"
    );
    let e = home_a_errors(&record, &host);
    assert!(
        refused_as(&e, &codes::MOVED, "a name the space borrows"),
        "{e:?}"
    );
}

/// 0.8.3: a space that selects `buckets.export` and not `buckets.hydrate` still gets the
/// importer's object, where its runs step; its dependencies are all linked parts; and it asks
/// a console's executor of the host.
#[test]
fn a_space_that_exports_binds_the_importer_and_needs_an_executor() {
    let export = pigeon_buckets_export::declaration();
    for d in &export.depends {
        assert!(
            LINKED_PARTS.contains(&d.name.as_str()),
            "{} is not linked",
            d.name
        );
    }
    let offered = offer(vec![
        Declaration::new(
            "site",
            "The site template.",
            pigeon_kit::Version::new(0, 2, 0),
        ),
        pigeon_email_receive::declaration(),
        export.clone(),
    ]);
    let s = import_space();
    let (head, rest) = s
        .split_once("[capabilities.\"buckets.hydrate\"]")
        .expect("hydrate");
    let (_, tail) = rest.split_once("\n[[zone]]").expect("zones");
    let record = format!(
        "{head}[capabilities.\"buckets.export\"]\npin = \"^0.1\"\nplacement = \"inline\"\n\n\
         [capabilities.\"buckets.export\".options]\naccount = \"backblaze:home-a\"\n\
         region = \"us-west-004\"\nbucket = \"photos-copy-a\"\n\
         key_id = \"${{EXPORT_KEY_ID}}\"\nsecret = \"${{EXPORT_SECRET}}\"\n\n[[zone]]{tail}"
    );
    assert!(
        !record.contains("[capabilities.\"buckets.hydrate"),
        "{record}"
    );
    let s = Space::load(&record, IMPORT_HOST, &offered, &leaky).expect("loads");
    s.resolve().expect("resolves");
    let p = s
        .plan(
            &import_read("00000000000000000000000000000001"),
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert!(!p.stopped, "{:#?}", p.lines);
    assert!(
        upload(&p)
            .line()
            .ends_with("making its importer's Durable Object Importer (migration v2)"),
        "{}",
        upload(&p).line()
    );
    // Without a console's executor to run what is approved, it is refused.
    let flat = IMPORT_HOST.replace("console = true\n", "");
    let settings =
        pigeon_spaces::host::HostSettings::parse(".pigeon/host.toml", &flat).expect("settings");
    let record = pigeon_spaces::parse_file(".pigeon/space.toml", &record).expect("record");
    let problems = export_problems(&record, &settings);
    assert!(
        problems.iter().any(|p| p.code == codes::EXPORT),
        "{problems}"
    );
}

/// A space that selects `media.transcode` plans the class that starts the container and the
/// image the settings name, beside the importer's object; without the image, the buckets or a
/// console's executor it is refused.
#[test]
fn a_space_that_transcodes_plans_its_container_and_needs_an_image() {
    let transcode = pigeon_media_transcode::declaration();
    for d in &transcode.depends {
        assert!(
            LINKED_PARTS.contains(&d.name.as_str()),
            "{} is not linked",
            d.name
        );
    }
    let offered = offer(vec![
        Declaration::new(
            "site",
            "The site template.",
            pigeon_kit::Version::new(0, 2, 0),
        ),
        pigeon_email_receive::declaration(),
        transcode.clone(),
    ]);
    let s = import_space();
    let (head, rest) = s
        .split_once("[capabilities.\"buckets.hydrate\"]")
        .expect("hydrate");
    let (_, tail) = rest.split_once("\n[[zone]]").expect("zones");
    let v = transcode.version;
    let record = format!(
        "{head}[capabilities.\"media.transcode\"]\npin = \"^{}.{}\"\nplacement = \"inline\"\n\n\
         [[zone]]{tail}",
        v.major, v.minor
    );
    let image = format!("sha256:{}", "a".repeat(64));
    let host = format!("{IMPORT_HOST}\n[media]\nimage = \"{image}\"\n");
    let s = Space::load(&record, &host, &offered, &leaky).expect("loads");
    s.resolve().expect("resolves");
    let p = s
        .plan(
            &import_read("00000000000000000000000000000001"),
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert!(!p.stopped, "{:#?}", p.lines);
    let line = upload(&p).line();
    assert!(line.contains("Durable Object Importer"), "{line}");
    assert!(
        line.ends_with(&format!(
            "making its transcoder's Durable Object Transcoder (migration v3), which starts the \
             container image pigeon-media@{image}"
        )),
        "{line}"
    );
    let codes_of = |host: &str| -> usize {
        let settings =
            pigeon_spaces::host::HostSettings::parse(".pigeon/host.toml", host).expect("settings");
        let record = pigeon_spaces::parse_file(".pigeon/space.toml", &record).expect("record");
        transcode_problems(&record, &settings)
            .iter()
            .filter(|p| p.code == codes::TRANSCODE)
            .count()
    };
    assert_eq!(codes_of(&host), 0);
    assert_eq!(codes_of(IMPORT_HOST), 1, "no image");
    assert_eq!(codes_of(&host.replace("console = true\n", "")), 1);
    // The image alone, with nothing selected, plans no container.
    let plain = Space::load(&import_space(), &host, &offer_with_import(), &leaky).expect("loads");
    let p = plain
        .plan(
            &import_read("00000000000000000000000000000001"),
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan");
    assert!(!upload(&p).line().contains("Transcoder"));
}

/// 0.8.4: a space that selects `buckets.dehydrate` beside `buckets.hydrate` plans the importer's
/// object as before (the same binding, class and migration); its dependencies are all linked
/// parts; without the hydrate, a console's executor or with a secret of the Worker's it is
/// refused.
#[test]
fn a_space_that_dehydrates_plans_the_importer_as_before() {
    let dehydrate = pigeon_buckets_dehydrate::declaration();
    for d in &dehydrate.depends {
        assert!(
            LINKED_PARTS.contains(&d.name.as_str()),
            "{} is not linked",
            d.name
        );
    }
    let offered = offer(vec![
        Declaration::new(
            "site",
            "The site template.",
            pigeon_kit::Version::new(0, 2, 0),
        ),
        pigeon_email_receive::declaration(),
        pigeon_buckets_hydrate::declaration(),
        dehydrate.clone(),
    ]);
    let s = import_space();
    let (head, tail) = s.split_once("\n[[zone]]").expect("zones");
    let record = format!(
        "{head}\n[capabilities.\"buckets.dehydrate\"]\npin = \"^0.1\"\n\n\
         [capabilities.\"buckets.dehydrate\".options]\ngrace_days = 14\n\n\
         [[capabilities.\"buckets.dehydrate\".options.sources]]\nfrom_account = \"r2:home-a\"\n\
         from_bucket = \"home-a-temp-photos-a\"\nto_account = \"backblaze:home-a\"\n\
         to_bucket = \"photos-copy-a\"\nto_prefix = \"from-r2/\"\nregion = \"us-west-004\"\n\n\
         [[capabilities.\"buckets.dehydrate\".options.keys]]\naccount = \"backblaze:home-a\"\n\
         read_key_id = \"${{DEHYDRATE_READ_KEY_ID}}\"\nread_secret = \"${{DEHYDRATE_READ_SECRET}}\"\n\n\
         [[zone]]{tail}"
    );
    let plan_of = |text: &str| {
        let s = Space::load(text, IMPORT_HOST, &offered, &leaky).expect("loads");
        s.resolve().expect("resolves");
        // The secrets in `keys` are named, never filled.
        if let Some(sel) = s.record.selection(DEHYDRATE) {
            assert_eq!(
                sel.options["keys"][0]["read_key_id"], "${DEHYDRATE_READ_KEY_ID}",
                "{sel:?}"
            );
        }
        s.plan(
            &import_read("00000000000000000000000000000001"),
            Some(&manifest()),
            Some("bundle-1".into()),
            Day(20_791),
            vec![],
        )
        .expect("plan")
    };
    let with = plan_of(&record);
    let without = plan_of(&s);
    assert!(!with.stopped, "{:#?}", with.lines);
    assert_eq!(
        upload(&with).line(),
        upload(&without).line(),
        "the same importer's object"
    );
    let record_of =
        |text: &str| pigeon_spaces::parse_file(".pigeon/space.toml", text).expect("record");
    let settings = pigeon_spaces::host::HostSettings::parse(".pigeon/host.toml", IMPORT_HOST)
        .expect("settings");
    assert!(dehydrate_problems(&record_of(&record), &settings).is_empty());
    // Without the hydrate, or a console's executor, or with a secret of the Worker's: refused.
    let (h, rest) = record
        .split_once("[capabilities.\"buckets.hydrate\"]")
        .expect("hydrate");
    let (_, r) = rest
        .split_once("[capabilities.\"buckets.dehydrate\"]")
        .expect("dehydrate");
    let alone = format!("{h}[capabilities.\"buckets.dehydrate\"]{r}");
    let p = dehydrate_problems(&record_of(&alone), &settings);
    assert!(
        p.iter()
            .any(|p| p.code == codes::DEHYDRATE && p.message.contains("select buckets.hydrate")),
        "{p}"
    );
    let flat = pigeon_spaces::host::HostSettings::parse(
        ".pigeon/host.toml",
        &IMPORT_HOST.replace("console = true\n", ""),
    )
    .expect("settings");
    assert!(!dehydrate_problems(&record_of(&record), &flat).is_empty());
    let own = record.replace("${DEHYDRATE_READ_SECRET}", "${MINT_KEY}");
    let p = dehydrate_problems(&record_of(&own), &settings);
    assert!(p.iter().any(|p| p.message.contains("MINT_KEY")), "{p}");
}

/// `apps.publish` (0.8.5): its secrets are named, never filled, each its own and none the
/// Worker's; and a release needs the console's executor.
#[test]
fn a_selection_of_apps_publish_names_secrets_of_its_own() {
    let offered = offer(vec![
        Declaration::new(
            "site",
            "The site template.",
            pigeon_kit::Version::new(0, 2, 0),
        ),
        pigeon_email_receive::declaration(),
        pigeon_buckets_hydrate::declaration(),
        pigeon_apps_publish::declaration(),
    ]);
    let s = import_space();
    let at = s.find("\n[[zone]]").expect("zones");
    let record = |asc: &str, token: &str| {
        format!(
            "{}\n[capabilities.\"apps.publish\"]\npin = \"^0.1\"\nplacement = \"inline\"\n\n\
             [capabilities.\"apps.publish\".options]\nbundle_id = \"test.example.app\"\n\
             team_id = \"0000000000\"\nasc_issuer_id = \"00000000-0000-0000-0000-000000000000\"\n\
             asc_key_id = \"0000000000\"\nasc_key = \"${{{asc}}}\"\nbuildkite_org = \"example\"\n\
             buildkite_pipeline = \"ios-release\"\nbuildkite_token = \"${{{token}}}\"\n{}",
            &s[..at],
            &s[at..]
        )
    };
    let load = |r: &str| Space::load(r, IMPORT_HOST, &offered, &leaky);
    let good = load(&record("APPLE_ASC_KEY", "BUILDKITE_TOKEN")).expect("loads");
    let options = &good.record.selection(APPS).expect("selected").options;
    assert_eq!(options["asc_key"], "${APPLE_ASC_KEY}");
    assert_eq!(options["buildkite_token"], "${BUILDKITE_TOKEN}");
    good.resolve().expect("resolves");
    for (asc, token) in [
        ("APPLE_DIST_KEY", "BUILDKITE_TOKEN"),
        ("APPLE_ASC_KEY", "MINT_KEY"),
        ("PIGEON_X", "BUILDKITE_TOKEN"),
        ("SAME", "SAME"),
    ] {
        let e = load(&record(asc, token)).expect_err("refused");
        assert_eq!(e.codes(), ["spaces.host.apps"], "{asc} {token}: {e}");
    }
}
