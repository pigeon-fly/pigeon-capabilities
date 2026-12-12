//! The record and its digest, on the fixtures (`fixtures/README.md`).
#![allow(clippy::unwrap_used)]

use pigeon_spaces::{Record, Rules, diff, digest, parse, to_toml, validate, writes_for};
use serde_json::{Value, json};

const RECORDS: &[(&str, &str)] = &[
    ("home-a", include_str!("../fixtures/migrated/home-a.toml")),
    (
        "tenant-a",
        include_str!("../fixtures/migrated/tenant-a.toml"),
    ),
    (
        "incumbent-a",
        include_str!("../fixtures/migrated/incumbent-a.toml"),
    ),
    (
        "tenant-b",
        include_str!("../fixtures/migrated/tenant-b.toml"),
    ),
];
const TENANT_C: &str = include_str!("../fixtures/records/tenant-c.toml");

fn rules() -> Rules {
    Rules {
        platform_zone: "example.test".into(),
        reserved_labels: vec![
            "www".into(),
            "platform".into(),
            "mcp".into(),
            "proxy".into(),
        ],
        reserved_workers: vec!["platform-a".into()],
        platform_worker: "platform-a".into(),
    }
}

fn records() -> Vec<Record> {
    RECORDS.iter().map(|(_, t)| parse(t).unwrap()).collect()
}

#[test]
fn the_records_are_valid_together() {
    let all = records();
    for r in &all {
        let p = validate(r, &all, &rules());
        assert!(p.is_empty(), "{}: {p}", r.id);
    }
    let c = parse(TENANT_C).unwrap();
    let p = validate(&c, &all, &rules());
    assert!(p.is_empty(), "{p}");
}

#[test]
fn the_digest_is_over_meaning() {
    let r = parse(TENANT_C).unwrap();
    let d = digest(&r).unwrap();
    // Order of rows and of hosts means nothing; nor does the version, nor a default written out.
    let mut same = r.clone();
    same.routes.reverse();
    same.zones.reverse();
    same.routes[0].hosts.reverse();
    same.version += 5;
    assert_eq!(digest(&same).unwrap(), d);
    let written = TENANT_C.replace(
        "redirect = { to = \"https://example-d.test\" }",
        "path = \"/\"\nredirect = { to = \"https://example-d.test\", keep_path = true, status = 301 }",
    );
    assert_ne!(written, TENANT_C);
    assert_eq!(digest(&parse(&written).unwrap()).unwrap(), d);
    // A change of meaning is a new digest.
    let mut other = r.clone();
    other.share[0]
        .tools
        .push("cloud.digitalocean.droplet_status".into());
    assert_ne!(digest(&other).unwrap(), d);
    let changes = diff(Some(&r), &other).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "share.0.tools.1");
    assert_eq!(writes_for(Some(&r), &other), ["share"]);
    let mut leased = r.clone();
    leased.lend.clear();
    assert_eq!(writes_for(Some(&r), &leased), ["lease"]);
    assert!(diff(Some(&r), &same).unwrap().is_empty());
}

#[test]
fn records_read_back_from_toml() {
    for r in records().into_iter().chain([parse(TENANT_C).unwrap()]) {
        let text = to_toml(&r).unwrap();
        assert_eq!(parse(&text).unwrap(), r, "{}", r.id);
    }
    let bad = parse("id = \"x\"\ntitle = \"x\"\naccount = { kind = \"home\" }\nzones = []\n");
    let p = bad.unwrap_err();
    assert_eq!(p.codes(), ["spaces.parse"]);
    assert!(p.to_string().contains("record.toml:4"), "{p}");
}

fn problems_of(r: &Record) -> Vec<String> {
    let all = records();
    validate(r, &all, &rules())
        .codes()
        .iter()
        .map(|c| (*c).to_owned())
        .collect()
}

#[test]
fn the_record_refuses_what_cannot_hold() {
    let c = parse(TENANT_C).unwrap();
    let with = |f: &dyn Fn(&mut Record)| {
        let mut r = c.clone();
        f(&mut r);
        problems_of(&r)
    };
    assert_eq!(
        with(&|r| r.routes[2].hosts = vec!["example-z.test".into()]),
        ["routes.zone"]
    );
    assert_eq!(
        with(&|r| r.routes[2].site = Some("nope".into())),
        ["spaces.route"]
    );
    assert_eq!(
        with(&|r| r.routes[0].redirect.as_mut().unwrap().to = "https://example-e.test/x".into()),
        ["spaces.route"]
    );
    assert_eq!(with(&|r| r.zones[1].primary = true), ["spaces.zone"]);
    assert_eq!(
        with(&|r| r.share[0].tools = vec!["jobs".into()]),
        ["spaces.share"]
    );
    assert_eq!(
        with(&|r| r.share[0].peer = "tenant-c".into()),
        ["spaces.share"]
    );
    assert_eq!(
        with(&|r| r.lend[0].uses = vec!["post".into()]),
        ["spaces.lend"]
    );
    assert_eq!(
        with(&|r| r.access[0].allow = vec!["everyone".into()]),
        ["spaces.access"]
    );
    assert_eq!(
        with(&|r| r.worker = Some("example-x".into())),
        ["spaces.worker", "spaces.bucket"]
    );
    assert_eq!(
        with(&|r| r.account = pigeon_spaces::Account::Home),
        ["spaces.home_twice"]
    );
    // An Artifacts repository is the space's own: its id in a namespace of its id.
    let artifacts = |namespace: &'static str, repo: &'static str| {
        move |r: &mut Record| {
            r.repo = Some(pigeon_spaces::Repo::Artifacts {
                namespace: namespace.into(),
                repo: repo.into(),
            })
        }
    };
    assert!(with(&artifacts("tenant-c", "tenant-c")).is_empty());
    assert_eq!(with(&artifacts("tenant-c", "other")), ["spaces.repo"]);
    assert_eq!(with(&artifacts("home-a", "tenant-c")), ["spaces.repo"]);
    assert_eq!(
        with(&|r| r.capabilities.get_mut("buckets.hydrate").unwrap().pin = Some("two".into())),
        ["version.requirement"]
    );
    // A redirect on a path of the served host: a file or a directory, never a whole host, so
    // the redirects to that host do not loop; a path that is none is refused.
    let on_path = |path: &'static str| {
        move |r: &mut Record| {
            let mut red = r.routes[1].clone();
            red.hosts = vec!["example-d.test".into()];
            red.path = path.into();
            red.redirect.as_mut().unwrap().to = "https://example-d.test/feed.xml".into();
            r.routes.push(red);
        }
    };
    assert!(with(&on_path("/posts/posts_feed.xml")).is_empty());
    assert!(with(&on_path("/old/")).is_empty());
    assert_eq!(with(&on_path("/old//x")), ["spaces.route"]);
    assert_eq!(with(&on_path("feed.xml")), ["spaces.route"]);
    // Claims against the other spaces.
    assert_eq!(
        with(&|r| r.sites[0].bucket = "example-b-site".into()),
        ["spaces.taken", "spaces.bucket"]
    );
    assert_eq!(
        with(&|r| r.borrow.push(pigeon_spaces::Borrow {
            name: "example-b.example.test".into(),
            from: "home-a".into(),
            face: pigeon_spaces::Face::Gate,
        })),
        ["spaces.taken"]
    );
}

#[test]
fn the_console_is_data_of_the_record() {
    let c = parse(TENANT_C).unwrap();
    let mount = pigeon_spaces::console(&c).unwrap().unwrap();
    assert_eq!(
        mount.place(&c),
        Some(("console.example-d.test".to_owned(), "/".to_owned()))
    );
    let set = |options: Value| {
        let mut r = c.clone();
        r.capabilities.get_mut("web.console").unwrap().options =
            options.as_object().unwrap().clone();
        problems_of(&r)
    };
    assert!(set(json!({"mount": "path", "path": "/console/"})).is_empty());
    assert_eq!(
        set(json!({"mount": "path", "path": "/"})),
        ["console.path_taken"]
    );
    assert_eq!(
        set(json!({"mount": "subdomain", "subdomain": "console", "zone": "example-z.test"})),
        ["console.zone"]
    );
    assert_eq!(set(json!({"mount": "elsewhere"})), ["options.type"]);
    let mut off = c.clone();
    off.capabilities.remove("web.console");
    assert_eq!(pigeon_spaces::console(&off).unwrap(), None);
}

#[test]
fn a_zone_holds_at_most_thirty_mail_domains_its_apex_included() {
    let mut home = parse(
        r#"
id = "home-a"
title = "Home A"
account = { kind = "home" }
zone = [{ name = "example.test", primary = true }]

[capabilities."email.receive"]
options = { addresses = ["hello"] }
"#,
    )
    .unwrap();
    for i in 0..29 {
        home.lend.push(pigeon_spaces::Lend {
            name: format!("name-{i}"),
            zone: None,
            to: format!("tenant-{i}"),
            uses: vec!["mail".into()],
            until: None,
            face: Default::default(),
            registry: None,
            delegate: Vec::new(),
        });
    }
    assert_eq!(home.mail_domains("example.test"), 30);
    let ok = |r: &Record| !validate(r, &[], &Rules::default()).has_errors();
    assert!(ok(&home), "{}", validate(&home, &[], &Rules::default()));
    let mut over = home.clone();
    over.lend[0].name = "name-x".into();
    over.lend.push(home.lend[0].clone());
    assert!(!ok(&over));
    over.capabilities.clear();
    assert!(ok(&over));
}

#[test]
fn placeholders_fill_from_the_hosts_variables_and_a_lend_names_its_host() {
    let mut r = pigeon_spaces::parse(
        r#"
id = "tenant-a"
title = "Tenant A"
account = { kind = "home" }

[[zone]]
name = "Example.test"
primary = true

[[lend]]
name = "lent-a"
to = "tenant-b"
for = ["site"]

[capabilities."email.receive"]
pin = "^0.1"
placement = "inline"

[capabilities."email.receive".options]
forward_to = "${FORWARD_TO}"
copy_to = "${COPY_TO}"
catch_all = true
"#,
    )
    .expect("record");
    assert_eq!(
        r.lent_host(&r.lend[0]).as_deref(),
        Some("lent-a.example.test")
    );
    let unset = r.substitute(&|v| (v == "FORWARD_TO").then(|| " someone@example.test ".into()));
    assert_eq!(
        unset,
        ["capabilities.email.receive.options.copy_to (${COPY_TO})"]
    );
    let o = &r.capabilities["email.receive"].options;
    assert_eq!(o["forward_to"], "someone@example.test");
    assert!(!o.contains_key("copy_to"));
    assert_eq!(o["catch_all"], true);
    assert_eq!(
        pigeon_spaces::placeholder(&serde_json::json!("${A_B}")),
        Some("A_B")
    );
    assert_eq!(pigeon_spaces::placeholder(&serde_json::json!("${a}")), None);
    assert_eq!(
        pigeon_spaces::placeholder(&serde_json::json!("x${A}")),
        None
    );
}

/// plan.md M: with `domains`, the space receives mail at the apex of each zone they name, and
/// only those; without them, at `domain` or the primary zone.
#[test]
fn mail_at_apex_follows_domains() {
    let r: Record = parse(
        r#"
id = "home"
title = "Home"
account = { kind = "home" }
worker = "home"

[[zone]]
name = "example.test"
primary = true

[[zone]]
name = "example-b.test"

[[zone]]
name = "example-c.test"

[capabilities."email.receive".options]
catch_all = true

[capabilities."email.receive".options.domains."Example-B.test."]

[capabilities."email.receive".options.domains."example-c.test"]
forward_to = "owner@example.org"
"#,
    )
    .unwrap();
    assert!(!r.mail_at_apex("example.test"));
    assert!(r.mail_at_apex("example-b.test"));
    assert!(r.mail_at_apex("example-c.test"));
    assert_eq!(r.mail_domains("example-c.test"), 1);
    let mut flat = r.clone();
    flat.capabilities
        .get_mut("email.receive")
        .unwrap()
        .options
        .remove("domains");
    assert!(flat.mail_at_apex("example.test"));
    assert!(!flat.mail_at_apex("example-b.test"));
}

/// A zone lender that also borrows its own name from the registry: two rows on its own zone,
/// one of them its own lease.
const ZONE_LENDER: &str = r#"
id = "rough-pear"
title = "Rough Pear"
account = { kind = "linked" }

[[zone]]
name = "example-b.test"
primary = true

[[borrow]]
name = "rough-pear.example.test"
from = "home-a"

[[lend]]
name = "soft-plum"
zone = "example-b.test"
to = "soft-plum"
for = ["site", "mail"]
registry = "home-a"

[[lend]]
name = "rough-pear"
zone = "example-b.test"
to = "rough-pear"
for = ["site", "mail"]
registry = "home-a"
"#;

/// The registry: a registration that serves nothing itself and delegates to the zone lender.
const REGISTRY: &str = r#"
id = "home-a"
title = "Home A"
account = { kind = "home" }

[[zone]]
name = "example.test"
primary = true

[[lend]]
name = "soft-plum"
to = "soft-plum"
for = []
delegate = [{ lender = "rough-pear", zone = "example-b.test", for = ["site", "mail"] }]
"#;

fn errors_at(r: &Record) -> Vec<String> {
    validate(r, &[], &Rules::default())
        .iter()
        .filter(|p| p.is_error())
        .map(|p| p.to_string())
        .collect()
}

#[test]
fn a_zone_lender_lends_while_it_borrows_and_leases_its_own_id_under_a_registry() {
    let r = parse(ZONE_LENDER).unwrap();
    assert!(errors_at(&r).is_empty(), "{:?}", errors_at(&r));
    assert!(r.lend[1].own_lease(&r.id));
    assert!(!r.lend[0].own_lease(&r.id));
    let again = parse(&to_toml(&r).unwrap()).unwrap();
    assert_eq!(again, r);
}

#[test]
fn a_space_leases_itself_only_its_own_id_under_a_registry() {
    let mut other = parse(ZONE_LENDER).unwrap();
    other.lend[0].to = "rough-pear".into();
    let e = errors_at(&other);
    assert!(e.iter().any(|p| p.contains("lend.0.to")), "{e:?}");
    let mut unregistered = parse(ZONE_LENDER).unwrap();
    unregistered.lend[1].registry = None;
    let e = errors_at(&unregistered);
    assert!(e.iter().any(|p| p.contains("lend.1.to")), "{e:?}");
}

#[test]
fn a_registration_serves_nothing_and_delegates() {
    let r = parse(REGISTRY).unwrap();
    assert!(errors_at(&r).is_empty(), "{:?}", errors_at(&r));
    assert!(r.lend[0].uses.is_empty());
    assert_eq!(r.lend[0].delegate[0].lender, "rough-pear");
    let again = parse(&to_toml(&r).unwrap()).unwrap();
    assert_eq!(again, r);
}

#[test]
fn a_delegation_is_to_another_space_under_a_zone_for_some_uses_once() {
    let bad = |edit: &dyn Fn(&mut Record)| {
        let mut r = parse(REGISTRY).unwrap();
        edit(&mut r);
        errors_at(&r)
    };
    assert!(!bad(&|r| r.lend[0].delegate[0].lender = "home-a".into()).is_empty());
    assert!(!bad(&|r| r.lend[0].delegate[0].lender = "Not An Id".into()).is_empty());
    assert!(!bad(&|r| r.lend[0].delegate[0].zone = "Example-B".into()).is_empty());
    assert!(!bad(&|r| r.lend[0].delegate[0].uses.clear()).is_empty());
    assert!(!bad(&|r| r.lend[0].delegate[0].uses = vec!["files".into()]).is_empty());
    assert!(
        !bad(&|r| {
            let d = r.lend[0].delegate[0].clone();
            r.lend[0].delegate.push(d);
        })
        .is_empty()
    );
    // A zone lender's row does not delegate onward.
    assert!(!bad(&|r| r.lend[0].registry = Some("home-b".into())).is_empty());
    let mut zl = parse(ZONE_LENDER).unwrap();
    zl.lend[0].delegate = parse(REGISTRY).unwrap().lend[0].delegate.clone();
    zl.lend[0].delegate[0].lender = "tenant-b".into();
    assert!(!errors_at(&zl).is_empty());
}
