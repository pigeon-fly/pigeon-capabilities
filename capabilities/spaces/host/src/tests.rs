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
