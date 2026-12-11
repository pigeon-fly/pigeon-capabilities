//! Delegations signed, verified, replaced, and checked against a zone lender's rows; the
//! lease table kept to them; the registry's labels in a zone lender's [`Taken`]; and the pair
//! of rows for a new name.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::generate::{Taken, Why, check};
use crate::lease::register_pair;
use crate::plan::{Forwarding, LeaseTable, MailForwarding};
use crate::{Ledger, lender_plan};
use pigeon_kit::Day;
use pigeon_web_routes::{Face, Use};
use serde_json::json;

const SEED: [u8; 32] = [9; 32];
const NOW: i64 = 1_796_000_000_000;

fn public() -> String {
    Lender::from_seed(SEED).public()
}

fn d(label: &str, to: &str, lender: &str, zone: &str, uses: &[&str], iat: u64) -> Delegation {
    Delegation {
        label: label.into(),
        to: to.into(),
        lender: lender.into(),
        zone: zone.into(),
        uses: uses.iter().map(|u| (*u).to_owned()).collect(),
        iat_ms: iat,
    }
}

fn record(v: serde_json::Value) -> Record {
    serde_json::from_value(v).unwrap()
}

/// The registry: `rough-pear` registered to `rough-pear`, served nowhere by itself, delegated
/// to `home-b` under `example-b.test` for site and mail.
fn registry() -> Record {
    record(json!({
        "id": "home-a", "title": "Home A", "account": {"kind": "home"},
        "zone": [{"name": "example.test", "primary": true}],
        "lend": [
            {"name": "rough-pear", "to": "rough-pear", "for": [],
             "delegate": [{"lender": "home-b", "zone": "example-b.test", "for": ["mail", "site"]}]},
            {"name": "soft-car", "to": "tenant-c", "for": ["site"]},
        ],
    }))
}

/// The zone lender: lends `rough-pear` under its zone, and its own id to itself.
fn zone_lender(uses: &[&str]) -> Record {
    record(json!({
        "id": "home-b", "title": "Home B", "account": {"kind": "linked"},
        "worker": "example-b",
        "zone": [{"name": "example-b.test", "primary": true}],
        "lend": [
            {"name": "rough-pear", "zone": "example-b.test", "to": "rough-pear", "for": uses,
             "registry": "home-a"},
            {"name": "home-b", "to": "home-b", "for": ["site", "mail"], "registry": "home-a"},
        ],
    }))
}

fn statements(iat: u64) -> Vec<Delegation> {
    let mut s = statements_for(&registry(), iat);
    s.push(d(
        "home-b",
        "home-b",
        "home-b",
        "example-b.test",
        &["mail", "site"],
        iat,
    ));
    s
}

#[test]
fn a_signed_delegation_verifies_and_a_tampered_one_does_not() {
    let one = d(
        "rough-pear",
        "rough-pear",
        "home-b",
        "example-b.test",
        &["site"],
        5,
    );
    let signed = sign(SEED, &one);
    assert_eq!(verify(&public(), &signed).unwrap(), one);
    // Through the Worker's key, the same signature.
    assert_eq!(sign_with(&Lender::from_seed(SEED), &one), signed);
    for tamper in [
        |s: &mut Signed| s.delegation.uses.push("mail".into()),
        |s: &mut Signed| s.delegation.to = "tenant-b".into(),
        |s: &mut Signed| s.delegation.iat_ms += 1,
        |s: &mut Signed| s.delegation.zone = "example.test".into(),
    ] {
        let mut t = signed.clone();
        tamper(&mut t);
        let e = verify(&public(), &t).unwrap_err();
        assert!(e.has(codes::DELEGATION_SIGNATURE.as_str()), "{e}");
    }
    // Another key, an unread key, a mangled signature: refused.
    let other = Lender::from_seed([1; 32]).public();
    assert!(verify(&other, &signed).is_err());
    assert!(verify("", &signed).is_err());
    let mut bad = signed.clone();
    bad.sig = "x".into();
    assert!(verify(&public(), &bad).is_err());
}

#[test]
fn the_signed_bytes_are_the_version_and_sorted_json() {
    let one = d(
        "rough-pear",
        "rough-pear",
        "home-b",
        "example-b.test",
        &["mail", "site"],
        7,
    );
    assert_eq!(
        String::from_utf8(one.canonical()).unwrap(),
        "pigeon-delegation:v1\n{\"for\":[\"mail\",\"site\"],\"iat_ms\":7,\"label\":\"rough-pear\",\
         \"lender\":\"home-b\",\"to\":\"rough-pear\",\"zone\":\"example-b.test\"}"
    );
}

#[test]
fn statements_verify_all_or_nothing_and_a_lender_reads_only_its_own() {
    let mut all = statements_for(&registry(), 5);
    all.push(d(
        "soft-car",
        "tenant-c",
        "home-c",
        "example-c.test",
        &["site"],
        5,
    ));
    let signed = Statements::sign(&Lender::from_seed(SEED), &all);
    assert_eq!(signed.verify(&public()).unwrap(), all);
    let mine = signed.only_for("home-b");
    assert_eq!(mine.statements.len(), 1);
    let back: Statements = serde_json::from_str(&serde_json::to_string(&mine).unwrap()).unwrap();
    assert_eq!(back, mine);
    let mut forged = signed.clone();
    forged.statements[0].delegation.uses.push("console".into());
    assert!(forged.verify(&public()).is_err());
}

#[test]
fn a_registration_promises_one_statement_per_delegate_row() {
    assert_eq!(
        statements_for(&registry(), 5),
        vec![d(
            "rough-pear",
            "rough-pear",
            "home-b",
            "example-b.test",
            &["mail", "site"],
            5
        )]
    );
    // A zone lender's own rows promise nothing: it does not re-delegate.
    assert!(statements_for(&zone_lender(&["site"]), 5).is_empty());
}

#[test]
fn a_delegated_row_checks() {
    let l = zone_lender(&["site", "mail"]);
    assert!(check_record(&l, &statements(5)).is_empty());
    // Narrower than its delegation is within it.
    let l = zone_lender(&["site"]);
    assert!(check_record(&l, &statements(5)).is_empty());
    // A row with no registry needs none.
    let reg = registry();
    assert!(check_delegated(&reg.lend[1], &reg, &[]).is_ok());
}

#[test]
fn a_row_past_its_delegation_is_refused() {
    let s = statements(5);
    let l = zone_lender(&["site", "mail", "console"]);
    let e = check_delegated(&l.lend[0], &l, &s).unwrap_err();
    assert!(e.has(codes::DELEGATION_FOR.as_str()), "{e}");
    // Under another zone.
    let mut l = zone_lender(&["site"]);
    l.zones
        .push(serde_json::from_value(json!({"name": "example-c.test"})).unwrap());
    l.lend[0].zone = Some("example-c.test".into());
    let e = check_delegated(&l.lend[0], &l, &s).unwrap_err();
    assert!(e.has(codes::DELEGATION_MISSING.as_str()), "{e}");
    // To another space than the label is registered to.
    let mut l = zone_lender(&["site"]);
    l.lend[0].to = "tenant-b".into();
    let e = check_delegated(&l.lend[0], &l, &s).unwrap_err();
    assert!(e.has(codes::DELEGATION_TO.as_str()), "{e}");
    // By another lender: the statement names home-b.
    let mut other = zone_lender(&["site"]);
    other.id = "home-c".into();
    let e = check_delegated(&other.lend[0], &other, &s).unwrap_err();
    assert!(e.has(codes::DELEGATION_MISSING.as_str()), "{e}");
    // A label never delegated (the own lease of another id included).
    let mut l = zone_lender(&["site"]);
    l.lend[0].name = "blue-night".into();
    assert!(check_delegated(&l.lend[0], &l, &s).is_err());
    let e = check_record(&zone_lender(&["site"]), &statements_for(&registry(), 5));
    assert_eq!(e.iter().count(), 1, "{e}");
    assert!(e.to_string().contains("lend.1"), "{e}");
}

#[test]
fn a_newer_narrower_statement_narrows_and_a_withdrawn_one_refuses() {
    let l = zone_lender(&["site", "mail"]);
    let mut s = statements(5);
    s.push(d(
        "rough-pear",
        "rough-pear",
        "home-b",
        "example-b.test",
        &["site"],
        9,
    ));
    let e = check_delegated(&l.lend[0], &l, &s).unwrap_err();
    assert!(e.has(codes::DELEGATION_FOR.as_str()), "{e}");
    assert!(check_delegated(&zone_lender(&["site"]).lend[0], &l, &s).is_ok());
    // An older wider one does not undo it, whatever the order.
    s.push(d(
        "rough-pear",
        "rough-pear",
        "home-b",
        "example-b.test",
        &["mail", "site"],
        3,
    ));
    s.reverse();
    assert!(check_delegated(&l.lend[0], &l, &s).is_err());
    // Withdrawn: the registration no longer names home-b, or a later statement for nothing.
    let mut reg = registry();
    reg.lend[0].delegate.clear();
    let gone = statements_for(&reg, 10);
    let e = check_delegated(&l.lend[0], &l, &gone).unwrap_err();
    assert!(e.has(codes::DELEGATION_MISSING.as_str()), "{e}");
    let mut s = statements(5);
    s.push(d(
        "rough-pear",
        "rough-pear",
        "home-b",
        "example-b.test",
        &[],
        9,
    ));
    let e = check_delegated(&zone_lender(&["site"]).lend[0], &l, &s).unwrap_err();
    assert!(e.has(codes::DELEGATION_MISSING.as_str()), "{e}");
}

#[test]
fn the_lease_table_keeps_only_delegated_rows_and_serves_the_own_lease_in_process() {
    let lender = zone_lender(&["site", "mail"]);
    let borrower = record(json!({
        "id": "rough-pear", "title": "Rough Pear", "account": {"kind": "linked"},
        "borrow": [{"name": "rough-pear.example-b.test", "from": "home-b"}],
    }));
    let plan = lender_plan(&lender, &[borrower], &[], Day::from_ymd(2027, 1, 1)).unwrap();
    assert!(plan.notes.is_empty(), "{}", plan.notes);
    let own = plan.table.rows.get("home-b.example-b.test").unwrap();
    assert!(own.own && own.to == "home-b");
    let table = plan.table.delegated("home-b", &statements(5));
    assert_eq!(table, plan.table);
    let get = |t: &LeaseTable, host: &str| t.forward(host, "GET", "/", true, NOW);
    assert_eq!(get(&table, "home-b.example-b.test"), Forwarding::Own);
    assert!(table.is_own("HOME-B.example-b.test", NOW));
    assert!(!table.is_own("rough-pear.example-b.test", NOW));
    assert!(matches!(
        get(&table, "rough-pear.example-b.test"),
        Forwarding::Forward { .. }
    ));
    assert_eq!(
        table.forward_mail("mail+a@home-b.example-b.test", NOW),
        MailForwarding::Own {
            domain: "home-b.example-b.test".into(),
            address: "mail@home-b.example-b.test".into(),
            recipient: "mail+a@home-b.example-b.test".into(),
        }
    );
    assert_eq!(
        table.forward_mail("hello@home-b.example-b.test", NOW),
        MailForwarding::NotFound
    );
    // The own lease never reaches a forward through the lend protocol.
    let leases = crate::lend::Leases {
        table: table.clone(),
        origins: Default::default(),
    };
    assert_eq!(
        crate::lend::answer(&leases, "home-b.example-b.test", "GET", "/", "", NOW),
        crate::lend::Answer::Refused
    );
    assert!(crate::lend::mail(&leases, "mail@home-b.example-b.test", NOW).is_none());
    // Withdrawn: the row answers and refuses mail as a name never given.
    let narrowed = {
        let mut s = statements(5);
        s.push(d(
            "rough-pear",
            "rough-pear",
            "home-b",
            "example-b.test",
            &["site"],
            9,
        ));
        s
    };
    let t = plan.table.delegated("home-b", &narrowed);
    assert!(!t.rows.contains_key("rough-pear.example-b.test"));
    assert!(t.rows.contains_key("home-b.example-b.test"));
    let never = LeaseTable::default();
    for (method, path) in [
        ("GET", "/"),
        ("POST", "/_pigeon/gate/verify"),
        ("GET", "/_pigeon/gate/"),
    ] {
        assert_eq!(
            t.forward("rough-pear.example-b.test", method, path, true, NOW),
            never.forward("rough-pear.example-b.test", method, path, true, NOW),
        );
    }
    assert_eq!(
        t.forward_mail("mail@rough-pear.example-b.test", NOW),
        MailForwarding::NotFound
    );
    assert!(plan.table.delegated("home-b", &[]).rows.is_empty());
}

#[test]
fn a_registration_for_nothing_forwards_nothing() {
    let reg = registry();
    let borrower = record(json!({
        "id": "rough-pear", "title": "Rough Pear", "account": {"kind": "linked"},
        "borrow": [{"name": "rough-pear.example.test", "from": "home-a"}],
    }));
    let mut lender = reg.clone();
    lender.worker = Some("example-a".into());
    lender.lend.truncate(1);
    let plan = lender_plan(&lender, &[borrower], &[], Day::from_ymd(2027, 1, 1)).unwrap();
    assert!(plan.wildcards.is_empty() && plan.mail.is_empty() && plan.mirrors.is_empty());
    assert!(plan.notes.is_empty(), "{}", plan.notes);
    assert_eq!(plan.table, LeaseTable::default());
    // Even a row in a table, `for` empty, answers as never given.
    let t: LeaseTable = serde_json::from_value(json!({"rows": {
        "rough-pear.example.test": {"to": "rough-pear", "for": []}
    }}))
    .unwrap();
    let never = LeaseTable::default();
    for (method, path, session) in [
        ("GET", "/", true),
        ("GET", "/", false),
        ("POST", "/_pigeon/gate/challenge", false),
        ("POST", "/_pigeon/federation/token", false),
        ("HEAD", "/_pigeon/gate/", false),
    ] {
        assert_eq!(
            t.forward("rough-pear.example.test", method, path, session, NOW),
            never.forward("rough-pear.example.test", method, path, session, NOW),
        );
    }
    assert_eq!(
        t.forward_mail("mail@rough-pear.example.test", NOW),
        never.forward_mail("mail@rough-pear.example.test", NOW),
    );
}

#[test]
fn a_label_taken_in_the_registry_is_refused_though_free_in_the_zone() {
    let lender = zone_lender(&["site"]);
    let today = Day::from_ymd(2027, 1, 1);
    let zone = Taken::of("example-b.test", &lender, &Ledger::default(), &[], today);
    assert!(check("blue-night", &zone).is_ok());
    let taken = zone.with_registry(["Blue-Night", "soft-car"]);
    assert_eq!(taken.why("blue-night"), Some(Why::Registered));
    let e = check("blue-night", &taken).unwrap_err();
    assert!(e.has(codes::REGISTERED.as_str()), "{e}");
    // Generation goes against both: one seed, a name free in each.
    let env = pigeon_kit::Env::test();
    let name = crate::generate(&env, &taken, &crate::Words::builtin()).unwrap();
    assert!(taken.why(&name).is_none());
    let all = Taken::new("example-b.test", today).with_registry([name.as_str()]);
    let again = crate::generate(&env, &all, &crate::Words::builtin()).unwrap();
    assert_ne!(again, name);
}

#[test]
fn a_new_name_is_a_registration_for_nothing_and_the_zone_lenders_row() {
    let lender = zone_lender(&["site"]);
    let pair = register_pair(
        &lender,
        "home-a",
        "blue-night",
        "example-b.test",
        "blue-night",
        &[Use::Site, Use::Mail],
        Face::Gate,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&pair.registration).unwrap(),
        json!({"name": "blue-night", "to": "blue-night", "for": [],
               "delegate": [{"lender": "home-b", "zone": "example-b.test", "for": ["site", "mail"]}]})
    );
    assert_eq!(
        serde_json::to_value(&pair.lend).unwrap(),
        json!({"name": "blue-night", "to": "blue-night", "for": ["site", "mail"], "registry": "home-a"})
    );
    // The registration's statement covers the zone lender's row.
    let mut reg = registry();
    reg.lend.push(pair.registration.clone());
    let mut l = lender.clone();
    l.lend.push(pair.lend.clone());
    assert!(check_delegated(&pair.lend, &l, &statements_for(&reg, 5)).is_ok());
    // The own lease is the one lend to itself.
    assert!(
        register_pair(
            &lender,
            "home-a",
            "home-b",
            "example-b.test",
            "home-b",
            &[Use::Site],
            Face::Gate
        )
        .is_ok()
    );
    for (label, zone, to, uses, registry) in [
        (
            "blue-night",
            "example-b.test",
            "home-b",
            &[Use::Site][..],
            "home-a",
        ),
        (
            "blue-night",
            "example-c.test",
            "blue-night",
            &[Use::Site][..],
            "home-a",
        ),
        (
            "blue-night",
            "example-b.test",
            "blue-night",
            &[][..],
            "home-a",
        ),
        (
            "blue-night",
            "example-b.test",
            "blue-night",
            &[Use::Site][..],
            "home-b",
        ),
        (
            "Blue Night",
            "example-b.test",
            "blue-night",
            &[Use::Site][..],
            "home-a",
        ),
    ] {
        assert!(
            register_pair(&lender, registry, label, zone, to, uses, Face::Gate).is_err(),
            "{label} {zone} {to} {registry}"
        );
    }
}
