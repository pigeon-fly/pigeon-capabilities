//! A host of one space plans with stand-ins for the other side of each lease: they make the
//! same lender and borrower plans as the real records would.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use pigeon_kit::Day;
use pigeon_spaces::Record;
use pigeon_spaces_names::{borrower_plan, lender_plan, stand_in};

fn lender() -> Record {
    pigeon_spaces::parse(
        r#"
id = "tenant-a"
title = "Tenant A"
account = { kind = "home" }

[[zone]]
name = "example.test"
primary = true

[[lend]]
name = "lent-a"
to = "lent-a"
for = ["site", "mail"]

[[lend]]
name = "lent-b"
to = "tenant-c"
for = ["site"]
"#,
    )
    .unwrap()
}

fn borrower() -> Record {
    pigeon_spaces::parse(
        r#"
id = "lent-a"
title = "Lent A"
account = { kind = "linked" }

[[borrow]]
name = "lent-a.example.test"
from = "tenant-a"
"#,
    )
    .unwrap()
}

#[test]
fn a_lenders_stand_ins_hold_the_leases_it_says_are_held() {
    let l = lender();
    let held = stand_in::borrowers(&l, &|name, _| name == "lent-a").unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].id, "lent-a");
    assert_eq!(held[0].borrow[0].name, "lent-a.example.test");
    let plan = lender_plan(&l, &held, &[], Day(20_000)).unwrap();
    assert!(plan.table.rows.contains_key("lent-a.example.test"));
    assert!(!plan.table.rows.contains_key("lent-b.example.test"));
    assert!(stand_in::borrowers(&l, &|_, _| false).unwrap().is_empty());
}

#[test]
fn a_borrowers_stand_in_lends_it_the_one_name() {
    let b = borrower();
    let l = stand_in::lender(
        &b,
        "tenant-a",
        "lent-a.example.test",
        &["site".into(), "mail".into()],
    )
    .unwrap();
    assert_eq!(l.primary_zone(), Some("example.test"));
    assert_eq!(l.lend[0].to, "lent-a");
    let plan = borrower_plan(&b, std::slice::from_ref(&l), Day(0));
    assert_eq!(plan.zones.len(), 1);
    assert_eq!(plan.zones[0].name, "lent-a.example.test");
    let e = stand_in::lender(&b, "tenant-a", "example", &[]).unwrap_err();
    assert_eq!(
        e.codes()
            .into_iter()
            .map(|c| c.to_string())
            .collect::<Vec<_>>(),
        ["spaces.names.peer"]
    );
}

#[test]
fn the_lease_table_holds_the_leases_held_with_their_origins() {
    use pigeon_spaces_names::lend::{Leases, Origin, leases};
    let l = lender();
    let held = stand_in::borrowers(&l, &|name, _| name == "lent-a").unwrap();
    let origin = |name: &str, _zone: &str| {
        (name == "lent-a" || name == "lent-b").then(|| Origin {
            origin: format!("https://{name}.example-sub.workers.dev/"),
            forward_to: None,
        })
    };
    let t = leases(&l, &held, Day(20_000), &origin).unwrap();
    assert!(t.table.rows.contains_key("lent-a.example.test"));
    // lent-b's borrower does not hold it: no row, so no origin either.
    assert_eq!(t.origins.len(), 1);
    assert_eq!(
        t.origins["lent-a.example.test"].origin,
        "https://lent-a.example-sub.workers.dev"
    );
    // A record that lends nothing writes an empty table.
    let b = borrower();
    assert_eq!(
        leases(&b, &[], Day(20_000), &origin).unwrap(),
        Leases::default()
    );
}
