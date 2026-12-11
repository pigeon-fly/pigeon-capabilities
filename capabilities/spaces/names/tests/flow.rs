//! A lease from proposal to reuse: both owners approve one subject, the records gain their
//! rows, the lender's Worker forwards the name, the borrower releases it, it is kept aside, and
//! after 180 days the same seed may draw it again.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use pigeon_approvals::{Approval, Approver, Proposal, State};
use pigeon_kit::address::SpaceRef;
use pigeon_kit::env::{DAY_MS, seed_of};
use pigeon_kit::{Day, Env};
use pigeon_policy::{ApproverSet, Party, Request};
use pigeon_spaces::{Record, Rules, validate};
use pigeon_spaces_names::{
    Ending, Forwarding, LeaseChange, Ledger, Offer, REUSE_DAYS, Taken, Words, borrower_plan,
    check_borrower, declaration, finish, generate, grant, lender_plan, lookup, propose,
    propose_end,
};
use pigeon_web_routes::Use;

fn lender() -> Record {
    pigeon_spaces::parse(
        r#"
id = "home-a"
title = "Home A"
account = { kind = "home" }
worker = "example"
zone = [{ name = "example.test", primary = true }]
"#,
    )
    .unwrap()
}

fn borrower() -> Record {
    pigeon_spaces::parse(
        r#"
id = "tenant-a"
title = "Tenant A"
account = { kind = "linked" }
"#,
    )
    .unwrap()
}

#[test]
fn a_lease_from_proposal_to_reuse() {
    let env = Env::test();
    let words = Words::builtin();
    let (home, tenant, ledger) = (lender(), borrower(), Ledger::default());
    let offer = Offer {
        zone: None,
        uses: vec![Use::Site, Use::Console],
        until: None,
        replaces: None,
    };
    let proposed = propose(&env, &home, &tenant, &ledger, &offer, &[], &words).unwrap();
    let host = proposed.lease.host();

    // The policy reads the write's approvers and the change's peer: both owners.
    let spec = declaration()
        .writes
        .into_iter()
        .find(|w| w.name == "lease")
        .unwrap();
    let request = Request::subject("person:person-b", &proposed.subject, &spec);
    let home_ref = SpaceRef::local("home-a");
    let tenant_ref = SpaceRef::local("tenant-a");
    assert_eq!(request.peer, Some(tenant_ref.clone()));
    let set =
        ApproverSet::declared(request.approvers, &request.to.space, request.peer.as_ref()).unwrap();
    assert_eq!(
        set.parties(),
        [
            Party::Owner(home_ref.clone()),
            Party::Owner(tenant_ref.clone())
        ]
    );

    // One approval, two parties: the lender's passkey alone does not approve it.
    let proposal = Proposal {
        subjects: vec![proposed.subject.clone()],
        proposer: "person:person-b".into(),
        reason: String::new(),
        lifetime: Default::default(),
        after: None,
    };
    let mut approval = Approval::new(&env, proposal, set, None, vec![]);
    let digest = approval.digest.to_string();
    approval
        .decide(
            &Approver::owner("person-b", &home_ref),
            true,
            &digest,
            "",
            env.now_ms,
        )
        .unwrap();
    assert_eq!(approval.state, State::Proposed);
    assert_eq!(approval.missing(), [Party::Owner(tenant_ref.clone())]);
    approval
        .decide(
            &Approver::owner("person-c", &tenant_ref),
            true,
            &digest,
            "",
            env.now_ms,
        )
        .unwrap();
    assert_eq!(approval.state, State::Approved);

    // The executor's pure part: both rows written, both records still valid.
    let change: LeaseChange = approval.bundle.0[0].change_as().unwrap();
    let today = env.day_utc();
    let (home, tenant, ledger) = grant(&change, &home, &tenant, &ledger, &[], today).unwrap();
    let both = [home.clone(), tenant.clone()];
    for r in &both {
        let p = validate(r, &both, &Rules::default());
        assert!(!p.has_errors(), "{p}");
    }
    assert!(tenant.borrows(&host));

    // The lender forwards it; the borrower serves it within its limits.
    let plan = lender_plan(&home, &both, &[], today).unwrap();
    assert_eq!(plan.wildcards[0].dns.name, "*.example.test");
    // Its face is the gate: without a session the lender refuses it, as any name; the
    // sign-in page is at its one path.
    assert_eq!(
        plan.table.forward(&host, "GET", "/", false, env.now_ms),
        Forwarding::Refused
    );
    assert_eq!(
        plan.table
            .forward(&host, "GET", "/_pigeon/gate/", false, env.now_ms),
        Forwarding::Gate
    );
    match plan.table.forward(&host, "GET", "/", true, env.now_ms) {
        Forwarding::Forward { to, .. } => assert_eq!(to, "tenant-a"),
        other => panic!("{host} is not forwarded: {other:?}"),
    }
    let bplan = borrower_plan(&tenant, &both, today);
    assert_eq!(bplan.zones[0].name, host);
    assert!(check_borrower(&tenant, &bplan.limits).is_empty());
    assert_eq!(
        lookup("tenant-a", &host, &both, today).unwrap().lender,
        "home-a"
    );

    // The borrower releases it with one passkey; it goes aside.
    let release = propose_end(Ending::Release, "tenant-a", &host, &home, &tenant).unwrap();
    assert_eq!(release.to.space, tenant_ref);
    let request = Request::subject("person:person-c", &release, &spec);
    assert_eq!(request.peer, None);
    let later = env.after(pigeon_kit::Duration::days(30));
    let (home, tenant, ledger) = finish(&host, &home, &tenant, &ledger, later.day_utc()).unwrap();
    assert!(home.lend.is_empty() && tenant.borrow.is_empty());
    let both = [home.clone(), tenant.clone()];
    assert!(lookup("tenant-a", &host, &both, later.day_utc()).is_err());
    let plan = lender_plan(&home, &both, &[], later.day_utc()).unwrap();
    assert_eq!(
        plan.table.forward(&host, "GET", "/", true, later.now_ms),
        Forwarding::Refused
    );

    // Kept aside: the seed that drew it draws another; after 180 days, it again.
    let name = &change.lease.name;
    let taken = Taken::of("example.test", &home, &ledger, &[], later.day_utc());
    assert_ne!(
        &generate(&env.with_now(later.now_ms), &taken, &words).unwrap(),
        name
    );
    let free = Day(later.day_utc().0 + REUSE_DAYS);
    let after = env.with_now(free.start_ms());
    let taken = Taken::of("example.test", &home, &ledger, &[], free);
    assert_eq!(&generate(&after, &taken, &words).unwrap(), name);
}

#[test]
fn an_expired_lease_forwards_nothing_from_its_end_day() {
    let env = Env::test();
    let until = Day(env.day_utc().0 + 10);
    let offer = Offer {
        zone: None,
        uses: vec![Use::Site],
        until: Some(until),
        replaces: None,
    };
    let (home, tenant, ledger) = (lender(), borrower(), Ledger::default());
    let p = propose(
        &env,
        &home,
        &tenant,
        &ledger,
        &offer,
        &[],
        &Words::builtin(),
    )
    .unwrap();
    let change: LeaseChange = p.subject.change_as().unwrap();
    let (home, tenant, ledger) =
        grant(&change, &home, &tenant, &ledger, &[], env.day_utc()).unwrap();
    let both = [home.clone(), tenant.clone()];
    let host = p.lease.host();
    let plan = lender_plan(&home, &both, &[], env.day_utc()).unwrap();
    let last = until.start_ms() - 1;
    assert!(matches!(
        plan.table.forward(&host, "GET", "/", true, last),
        Forwarding::Forward { .. }
    ));
    assert_eq!(
        plan.table
            .forward(&host, "GET", "/", true, until.start_ms()),
        Forwarding::Refused
    );
    assert!(lookup("home-a", &host, &both, until).is_err());

    // The host ends what has expired, the name aside from its end day.
    let ended = pigeon_spaces_names::expired(&home, until);
    assert_eq!(ended.len(), 1);
    let (home, _, ledger) = finish(&host, &home, &tenant, &ledger, ended[0].1).unwrap();
    assert!(home.lend.is_empty());
    assert_eq!(ledger.kept(&host, until), Some(Day(until.0 + REUSE_DAYS)));
}

#[test]
fn a_name_is_granted_once_even_if_two_leases_drew_it() {
    let env = Env::test();
    let offer = Offer {
        zone: None,
        uses: vec![Use::Site],
        until: None,
        replaces: None,
    };
    let (home, tenant, ledger) = (lender(), borrower(), Ledger::default());
    let other = pigeon_spaces::parse(
        "id = \"tenant-b\"\ntitle = \"Tenant B\"\naccount = { kind = \"linked\" }\n",
    )
    .unwrap();
    let a = propose(
        &env,
        &home,
        &tenant,
        &ledger,
        &offer,
        &[],
        &Words::builtin(),
    )
    .unwrap();
    let b = propose(&env, &home, &other, &ledger, &offer, &[], &Words::builtin()).unwrap();
    assert_eq!(a.lease.name, b.lease.name);
    let ca: LeaseChange = a.subject.change_as().unwrap();
    let cb: LeaseChange = b.subject.change_as().unwrap();
    let (home, _, ledger) = grant(&ca, &home, &tenant, &ledger, &[], env.day_utc()).unwrap();
    let refused = grant(&cb, &home, &other, &ledger, &[], env.day_utc()).unwrap_err();
    assert!(refused.has("spaces.names.leased"), "{refused}");
}

#[test]
fn generation_is_deterministic_per_seed_and_spread() {
    let words = Words::builtin();
    let taken = Taken::new("example.test", Env::test().day_utc());
    let mut names = std::collections::BTreeSet::new();
    for n in 1..=200u64 {
        let env = Env::new(Env::test().now_ms, seed_of(n));
        let a = generate(&env, &taken, &words).unwrap();
        assert_eq!(a, generate(&env, &taken, &words).unwrap());
        assert!(words.made_of(&a) && a.len() <= 11, "{a}");
        names.insert(a);
    }
    assert!(names.len() > 190, "{}", names.len());
}

#[test]
fn a_crowded_zone_gets_a_third_word() {
    let words = Words {
        first: vec!["soft".into(), "blue".into()],
        second: vec!["pear".into()],
        refused: vec![],
    };
    let mut home = lender();
    home.lend.push(pigeon_spaces::Lend {
        name: "soft-pear".into(),
        zone: None,
        to: "tenant-a".into(),
        uses: vec!["site".into()],
        until: None,
        face: Default::default(),
        registry: None,
        delegate: Vec::new(),
    });
    let taken = Taken::of(
        "example.test",
        &home,
        &Ledger::default(),
        &[],
        Env::test().day_utc(),
    );
    let name = generate(&Env::test(), &taken, &words).unwrap();
    assert_eq!(name.matches('-').count(), 2, "{name}");
    assert!(words.made_of(&name));
}

#[test]
fn strangers_and_names_never_given_are_answered_alike() {
    let env = Env::at(Env::test().now_ms + DAY_MS);
    let offer = Offer {
        zone: None,
        uses: vec![Use::Site],
        until: None,
        replaces: None,
    };
    let (home, tenant, ledger) = (lender(), borrower(), Ledger::default());
    let p = propose(
        &env,
        &home,
        &tenant,
        &ledger,
        &offer,
        &[],
        &Words::builtin(),
    )
    .unwrap();
    let change: LeaseChange = p.subject.change_as().unwrap();
    let (home, tenant, _) = grant(&change, &home, &tenant, &ledger, &[], env.day_utc()).unwrap();
    let both = [home, tenant];
    let host = p.lease.host();
    let stranger = lookup("tenant-b", &host, &both, env.day_utc()).unwrap_err();
    let never = lookup("tenant-b", "dim-jar.example.test", &both, env.day_utc()).unwrap_err();
    let text = |p: &pigeon_kit::Problems, h: &str| p.to_string().replace(h, "<host>");
    assert_eq!(text(&stranger, &host), text(&never, "dim-jar.example.test"));
    assert!(pigeon_spaces_names::leases_for("tenant-b", &both).is_empty());
}

#[test]
fn cookies_stay_apart() {
    use pigeon_spaces_names::plan::{request_cookies, set_cookie_passes};
    assert_eq!(
        request_cookies("zone_hint=1; __Host-s=2; theme=dark", &["zone_hint".into()]),
        "__Host-s=2; theme=dark"
    );
    assert!(set_cookie_passes("__Host-s=2; Path=/; Secure; HttpOnly"));
    assert!(!set_cookie_passes("s=2; Domain=example.test; Path=/"));
    assert!(!set_cookie_passes("s=2; path=/; domain=.example.test"));
}
