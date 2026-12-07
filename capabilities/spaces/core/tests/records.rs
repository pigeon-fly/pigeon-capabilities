//! The record, its digest and its migration, on the fixtures (`fixtures/README.md`).
#![allow(clippy::unwrap_used)]

use pigeon_spaces::migrate::{legacy_digest, migrate};
use pigeon_spaces::{
    Context, Record, Rules, diff, digest, migrate_all, parse, proposal, to_toml, validate,
    writes_for,
};
use serde_json::{Value, json};

const HOME_FLAT: &str = include_str!("../fixtures/layouts/home-a.flat.json");
const HOME_RESHAPED: &str = include_str!("../fixtures/layouts/home-a.reshaped.json");
const TENANT_A: &str = include_str!("../fixtures/layouts/tenant-a.reshaped.json");
const INCUMBENT_A: &str = include_str!("../fixtures/layouts/incumbent-a.flat.json");
const TENANT_B: &str = include_str!("../fixtures/layouts/tenant-b.reshaped.json");

const MIGRATED: &[(&str, &str)] = &[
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

fn ctx() -> Context {
    Context {
        platform_zone: "example.test".into(),
        home: "home-a".into(),
    }
}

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

fn stored() -> Vec<(String, String)> {
    [
        ("home-a", HOME_FLAT),
        ("tenant-a", TENANT_A),
        ("incumbent-a", INCUMBENT_A),
        ("tenant-b", TENANT_B),
    ]
    .iter()
    .map(|(id, t)| ((*id).to_owned(), (*t).to_owned()))
    .collect()
}

fn migrated() -> Vec<Record> {
    MIGRATED.iter().map(|(_, t)| parse(t).unwrap()).collect()
}

#[test]
fn todays_layouts_migrate_to_the_fixtures() {
    let m = migrate_all(&stored(), &ctx());
    assert!(m.failed.is_empty(), "{:?}", m.failed);
    assert!(m.unchanged.is_empty());
    assert_eq!(m.done.len(), 4);
    for (id, text) in MIGRATED {
        let want = parse(text).unwrap();
        let got = m.done.iter().find(|d| d.id == *id).unwrap();
        assert_eq!(got.record, want, "{id}");
        assert_eq!(got.after, digest(&want).unwrap(), "{id}");
    }
    // Each is bound to the digest the platform bound approvals to.
    let home = m.done.iter().find(|d| d.id == "home-a").unwrap();
    assert_eq!(home.before, legacy_digest(HOME_FLAT));
    // What was left out on purpose is said, as notes.
    let notes: Vec<(&str, usize)> = m
        .done
        .iter()
        .map(|d| (d.id.as_str(), d.notes.len()))
        .collect();
    assert_eq!(
        notes,
        [
            ("home-a", 0),
            ("tenant-a", 0),
            ("incumbent-a", 2),
            ("tenant-b", 1)
        ]
    );
    assert!(m.done.iter().flat_map(|d| &d.notes).all(|n| !n.is_error()));
}

#[test]
fn both_layouts_of_one_record_migrate_alike() {
    let flat = migrate(HOME_FLAT, &ctx()).unwrap().unwrap();
    let reshaped = migrate(HOME_RESHAPED, &ctx()).unwrap().unwrap();
    assert_eq!(flat.record, reshaped.record);
    assert_eq!(flat.after, reshaped.after);
    assert_ne!(flat.before, reshaped.before, "the stored texts differ");
}

#[test]
fn the_migrated_records_are_valid_together() {
    let all = migrated();
    for r in &all {
        let p = validate(r, &all, &rules());
        assert!(p.is_empty(), "{}: {p}", r.id);
    }
    let c = parse(TENANT_C).unwrap();
    let p = validate(&c, &all, &rules());
    assert!(p.is_empty(), "{p}");
}

#[test]
fn the_migration_runs_once() {
    let ctx = ctx();
    for r in migrated() {
        let text = serde_json::to_string(&r).unwrap();
        assert!(migrate(&text, &ctx).unwrap().is_none(), "{}", r.id);
    }
    let tomb = json!({ "renamed_to": "home-a" }).to_string();
    assert!(migrate(&tomb, &ctx).unwrap().is_none());
    // The home space already of the new form still lends what linked spaces borrowed.
    let mut again = stored();
    let mut home = parse(MIGRATED[0].1).unwrap();
    home.lend.clear();
    again[0].1 = serde_json::to_string(&home).unwrap();
    let m = migrate_all(&again, &ctx);
    let lent = &m
        .done
        .iter()
        .find(|d| d.id == "home-a")
        .unwrap()
        .record
        .lend;
    assert_eq!(lent.len(), 2);
    // Without the home space's record, the leases cannot be made: said, never half done.
    let m = migrate_all(&stored()[1..], &ctx);
    assert_eq!(m.failed.len(), 1);
    assert_eq!(m.failed[0].problems.codes(), ["spaces.migrate.no_home"]);
}

#[test]
fn the_migration_is_one_approval() {
    let m = migrate_all(&stored(), &ctx());
    let bundle = proposal(&m).unwrap();
    assert_eq!(bundle.len(), 4);
    for (s, d) in bundle.0.iter().zip(&m.done) {
        assert_eq!(s.to.to_string(), format!("{}:spaces.migrate", d.id));
        assert_eq!(s.basis[0].digest, d.before);
    }
    assert_eq!(bundle.digest(), proposal(&m).unwrap().digest());
}

fn refused(base: &str, patch: impl Fn(&mut Value), code: &str) {
    let mut v: Value = serde_json::from_str(base).unwrap();
    patch(&mut v);
    let e = migrate(&v.to_string(), &ctx()).unwrap_err();
    assert_eq!(e.codes(), [code], "{e}");
}

#[test]
fn what_cannot_be_read_is_refused() {
    refused(
        HOME_RESHAPED,
        |v| v["publishing"] = json!({ "state": "disabled" }),
        "spaces.migrate.both",
    );
    refused(
        HOME_RESHAPED,
        |v| v["capabilities"] = json!({ "email": {} }),
        "spaces.migrate.both",
    );
    refused(
        TENANT_B,
        |v| v["cloud"]["other"] = json!({}),
        "spaces.migrate.unknown_field",
    );
    refused(
        TENANT_B,
        |v| v["data"]["colour"] = json!("blue"),
        "spaces.migrate.unknown_field",
    );
    refused(
        HOME_FLAT,
        |v| v["extra"] = json!(1),
        "spaces.migrate.unknown_field",
    );
    refused(
        TENANT_B,
        |v| v["site"]["passkeys"]["nope"] = json!({ "allow": [] }),
        "spaces.migrate.invalid",
    );
    refused(
        TENANT_A,
        |v| v["source"] = json!({ "state": "enabled" }),
        "spaces.migrate.both",
    );
    refused(
        INCUMBENT_A,
        |v| v["storage"] = json!({ "state": "disabled" }),
        "spaces.migrate.invalid",
    );
    refused(
        INCUMBENT_A,
        |v| v["ingest"] = json!({ "state": "enabled" }),
        "spaces.migrate.obsolete",
    );
    refused(
        TENANT_A,
        |v| {
            v["data"]["email"]["recipient_mailboxes"] = json!(true);
        },
        "spaces.migrate.obsolete",
    );
    refused(
        INCUMBENT_A,
        |v| v["capabilities"]["mcp-federation"]["federation"][0]["tools"] = json!(["secrets_list"]),
        "spaces.migrate.tool",
    );
    refused(
        INCUMBENT_A,
        |v| v["sites"][0]["auth"] = json!("password"),
        "spaces.migrate.invalid",
    );
    assert_eq!(
        migrate("not json", &ctx()).unwrap_err().codes(),
        ["spaces.migrate.invalid"]
    );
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
    for r in migrated().into_iter().chain([parse(TENANT_C).unwrap()]) {
        let text = to_toml(&r).unwrap();
        assert_eq!(parse(&text).unwrap(), r, "{}", r.id);
    }
    let bad = parse("id = \"x\"\ntitle = \"x\"\naccount = { kind = \"home\" }\nzones = []\n");
    let p = bad.unwrap_err();
    assert_eq!(p.codes(), ["spaces.parse"]);
    assert!(p.to_string().contains("record.toml:4"), "{p}");
}

fn problems_of(r: &Record) -> Vec<String> {
    let all = migrated();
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
    assert_eq!(
        with(&|r| r.capabilities.get_mut("buckets.import").unwrap().pin = Some("two".into())),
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
