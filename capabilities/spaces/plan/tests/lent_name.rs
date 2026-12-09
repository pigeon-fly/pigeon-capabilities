//! A space whose identity is a lent name, end to end (plan.md, "Rollout 2"): the lender
//! generates a name and creates the space with it in one step with the lease; the new space,
//! in an account of its own, is planned with the borrowed name as its only zone and its steps
//! name no zone; the lender's steps stay in the lender's account; the lender's Worker forwards
//! the web and mail of the name, and answers an unknown, expired or never-given name and
//! address alike; then the space adds a zone of its own and its id stays.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use pigeon_kit::Env;
use pigeon_spaces::{Record, Rules, change_problems, validate};
use pigeon_spaces_names::{
    Forwarding, Ledger, MailForwarding, NewSpace, Offer, Words, create, lender_plan,
};
use pigeon_spaces_plan::{Inputs, Plan, Step, plan};
use pigeon_web_routes::{Face, Use, gate};
use serde_json::json;

const LENDER_ACCOUNT: &str = "00000000000000000000000000000001";
const BORROWER_ACCOUNT: &str = "00000000000000000000000000000002";

fn lender() -> Record {
    pigeon_spaces::parse(
        r#"
id = "tenant-a"
title = "Tenant A"
account = { kind = "linked", account_id = "00000000000000000000000000000001" }
worker = "example"
zone = [{ name = "example.test", primary = true }]
"#,
    )
    .unwrap()
}

fn inputs(record: &Record, peers: &[Record], account: serde_json::Value) -> Inputs {
    serde_json::from_value(json!({
        "record": record,
        "resolved": {"space": record.id, "home": false, "entries": []},
        "peers": peers,
        "account": account,
    }))
    .unwrap()
}

fn zone_ids(p: &Plan) -> Vec<String> {
    p.steps
        .iter()
        .filter_map(|s| {
            serde_json::to_value(s).unwrap()["zone_id"]
                .as_str()
                .map(str::to_owned)
        })
        .collect()
}

#[test]
fn a_space_named_by_its_lent_name() {
    let env = Env::test();
    let today = env.day_utc();
    let home = lender();

    // Generate and create, in one step with the grant.
    let offer = Offer {
        zone: None,
        uses: vec![Use::Site, Use::Mail],
        until: None,
        replaces: None,
    };
    let space = NewSpace {
        title: "Tenant B".into(),
        face: Face::Gate,
        account: pigeon_spaces::Account::Linked {
            account_id: Some(BORROWER_ACCOUNT.into()),
        },
    };
    let ids = vec!["tenant-a".to_owned()];
    let made = create(
        &env,
        &home,
        &space,
        &Ledger::default(),
        &offer,
        &[],
        &ids,
        &Words::builtin(),
    )
    .unwrap();
    let name = made.lease.name.clone();
    let host = made.lease.host();
    assert_eq!(made.borrower.id, name, "the space's id is its lent name");
    assert!(made.borrower.zones.is_empty(), "it owns no zone");
    assert_eq!(made.borrower.lent_name().unwrap().name, host);
    let (home, mut borrower) = (made.lender, made.borrower);

    // The borrower serves its site at the name (its one Worker named, as `worker_for` derives
    // it, after the space) and receives mail at mail@ the name.
    borrower.worker = pigeon_spaces::check::worker_for(&borrower);
    assert_eq!(borrower.worker.as_deref(), Some(name.as_str()));
    let bucket = pigeon_spaces::check::bucket_for(&borrower).unwrap();
    assert_eq!(bucket, format!("{name}-site"));
    borrower
        .sites
        .push(serde_json::from_value(json!({"name": "main", "bucket": bucket})).unwrap());
    borrower
        .routes
        .push(serde_json::from_value(json!({"hosts": [host], "site": "main"})).unwrap());
    borrower.capabilities.insert(
        "email.receive".into(),
        serde_json::from_value(json!({"options": {"addresses": ["mail"]}})).unwrap(),
    );
    let both = [home.clone(), borrower.clone()];
    for r in &both {
        let found = validate(r, &both, &Rules::default());
        assert!(!found.has_errors(), "{}: {found}", r.id);
    }

    // The borrower's plan, in its own account: the borrowed name is its primary, and no step
    // names a zone (no custom domain, no Email Routing: those are the lender's).
    let b_account = json!({"account_id": BORROWER_ACCOUNT, "workers_dev": "example-sub"});
    let bp = plan(
        &inputs(&borrower, std::slice::from_ref(&home), b_account.clone()),
        today,
    )
    .unwrap();
    assert!(!bp.stopped(), "{:?}", bp.lines());
    assert_eq!(bp.account_id.as_deref(), Some(BORROWER_ACCOUNT));
    assert!(zone_ids(&bp).is_empty(), "{:?}", bp.lines());
    assert!(bp.steps.iter().all(|s| !matches!(
        s,
        Step::AttachDomain { .. }
            | Step::EnableEmailRouting { .. }
            | Step::SetMailRule { .. }
            | Step::AddDns { .. }
    )));
    assert!(
        bp.steps
            .iter()
            .any(|s| matches!(s, Step::EnableWorkersDev { .. }))
    );
    let routes = &bp.tables.as_ref().unwrap().routes;
    assert_eq!(routes.primary, host);

    // The lender's plan, in its own account: the wildcard, the name's own record, Email
    // Routing for the name, its one rule to the lender's Worker, the mirrors; all in its zone.
    let l_account = json!({
        "account_id": LENDER_ACCOUNT, "workers_dev": "example-sub-a",
        "zones": [{"name": "example.test", "id": "zone-a", "active": true}],
    });
    let lp = plan(
        &inputs(&home, std::slice::from_ref(&borrower), l_account),
        today,
    )
    .unwrap();
    assert!(!lp.stopped(), "{:?}", lp.lines());
    let ids = zone_ids(&lp);
    assert!(
        !ids.is_empty() && ids.iter().all(|z| z == "zone-a"),
        "{ids:?}"
    );
    let has = |f: &dyn Fn(&Step) -> bool| lp.steps.iter().any(f);
    assert!(has(
        &|s| matches!(s, Step::EnableEmailRouting { zone, .. } if *zone == host)
    ));
    assert!(has(
        &|s| matches!(s, Step::SetMailRule { matches, worker, .. }
        if *matches == format!("mail@{host}") && worker == "example")
    ));
    assert!(has(
        &|s| matches!(s, Step::AddDns { name, kind, .. } if *name == host && kind == "AAAA")
    ));
    assert!(has(
        &|s| matches!(s, Step::AddDns { name, kind, .. } if name == "*.example.test" && kind == "MX")
    ));
    assert!(has(
        &|s| matches!(s, Step::AddRoute { pattern, .. } if pattern == "*.example.test/*")
    ));

    // The lender's Worker: the web and mail of the name go to the borrower.
    let table = lender_plan(&home, std::slice::from_ref(&borrower), &[], today)
        .unwrap()
        .table;
    let now = env.now_ms;
    // Its face is the gate: without a session the lender refuses it, exactly as an unknown
    // name; the sign-in page is at its one path; the gate's endpoints go to the borrower; with
    // a session, the site.
    for method in ["GET", "HEAD"] {
        assert_eq!(
            table.forward(&host, method, "/", false, now),
            Forwarding::Refused
        );
        assert_eq!(
            table.forward(&host, method, gate::PATH, false, now),
            Forwarding::Gate
        );
    }
    assert!(matches!(
        table.forward(&host, "POST", gate::CHALLENGE, false, now),
        Forwarding::GateEndpoint { to, .. } if to == name
    ));
    for path in [gate::ENROL_OPTIONS, gate::ENROL] {
        assert!(matches!(
            table.forward(&host, "POST", path, false, now),
            Forwarding::GateEndpoint { to, .. } if to == name
        ));
    }
    assert!(matches!(
        table.forward(&host, "GET", "/", true, now),
        Forwarding::Forward { to, .. } if to == name
    ));
    // The page and its assets are the lender's own, with a session or without; a GET of an
    // endpoint is refused.
    for session in [false, true] {
        for asset in [gate::PATH, gate::JS, gate::CSS] {
            assert_eq!(
                table.forward(&host, "HEAD", asset, session, now),
                Forwarding::Gate
            );
        }
    }
    assert_eq!(
        table.forward(&host, "GET", gate::ENROL, false, now),
        Forwarding::Refused
    );
    assert!(matches!(
        table.forward_mail(&format!("mail+news@{host}"), now),
        MailForwarding::Forward { to, .. } if to == name
    ));

    // Unknown, never given and expired answer alike, on the web and for mail.
    let mut ended = home.clone();
    ended.lend[0].until = Some(today.to_string());
    let expired = lender_plan(&ended, std::slice::from_ref(&borrower), &[], today.next())
        .unwrap()
        .table;
    let expired_raw = {
        let mut t = table.clone();
        t.rows.get_mut(&host).unwrap().until = Some(today);
        t
    };
    for (t, h) in [
        (&table, "never-given.example.test"),
        (&expired, host.as_str()),
        (&expired_raw, host.as_str()),
    ] {
        for session in [false, true] {
            for method in ["GET", "HEAD", "POST", "PUT"] {
                assert_eq!(t.forward(h, method, "/", session, now), Forwarding::Refused);
                assert_eq!(
                    t.forward(h, method, "/console/", session, now),
                    Forwarding::Refused
                );
            }
            assert_eq!(
                t.forward(h, "POST", "/_pigeon/federation/token", session, now),
                Forwarding::Refused
            );
        }
        assert_eq!(
            t.forward(h, "POST", gate::CHALLENGE, false, now),
            Forwarding::GateDecoy {
                endpoint: "challenge".into()
            }
        );
        // Enrolment on a name never given: the lender's one refusal, as a borrower answers a
        // wrong, expired or used code.
        for (path, e) in [
            (gate::ENROL_OPTIONS, "enrol_options"),
            (gate::ENROL, "enrol"),
        ] {
            assert_eq!(
                t.forward(h, "POST", path, false, now),
                Forwarding::GateDecoy { endpoint: e.into() }
            );
        }
        // The page and its assets: the lender's own, for every host.
        for session in [false, true] {
            for asset in [gate::PATH, gate::JS, gate::CSS] {
                assert_eq!(t.forward(h, "GET", asset, session, now), Forwarding::Gate);
            }
        }
        assert_eq!(
            t.forward_mail(&format!("mail@{h}"), now),
            MailForwarding::NotFound
        );
    }
    for other in [
        format!("hello@{host}"),
        format!("{name}@example.test"),
        "mail@example.test".to_owned(),
    ] {
        assert_eq!(table.forward_mail(&other, now), MailForwarding::NotFound);
    }

    // The gate page is one page, the same from the lender and the borrower, for every host;
    // so are its assets, the refusal every failed enrolment answers, and the one empty 404
    // for everything else.
    for (method, path) in [
        ("GET", "/"),
        ("GET", gate::PATH),
        ("GET", gate::JS),
        ("HEAD", gate::CSS),
        ("POST", "/x"),
    ] {
        let p = gate::page_for(method, path);
        assert_eq!(p, gate::page_for(method, path));
        assert!(!p.body.contains(&name) && !p.body.contains("example.test"));
    }
    assert_eq!(gate::page_for("GET", gate::PATH), gate::page());
    assert_eq!(gate::page_for("GET", "/"), gate::refused_page());
    assert_eq!(gate::page_for("HEAD", "/"), gate::refused_page());
    assert_eq!(gate::page_for("GET", gate::JS), gate::script());
    assert_eq!(gate::page_for("GET", gate::CSS), gate::style());
    assert_eq!(gate::refused(), gate::refused());

    // The lease may show the site instead: its face, which both rows carry. Then the name shows
    // that it exists, and is forwarded without a session.
    let mut shown = borrower.clone();
    shown.borrow[0].face = pigeon_spaces::Face::Site;
    let mut open_home = home.clone();
    open_home.lend[0].face = pigeon_spaces::Face::Site;
    // A borrower's row that says another face than the lease's is not its half.
    let half = lender_plan(&home, std::slice::from_ref(&shown), &[], today)
        .unwrap()
        .table;
    assert_eq!(
        half.forward(&host, "GET", "/", false, now),
        Forwarding::Refused
    );
    let open = lender_plan(&open_home, std::slice::from_ref(&shown), &[], today)
        .unwrap()
        .table;
    assert!(matches!(
        open.forward(&host, "GET", "/", false, now),
        Forwarding::Forward { .. }
    ));

    // Later, the space adopts a zone of its own: its id, Worker and bucket stay; the zone is
    // primary; the borrowed name stays served.
    let mut grown = borrower.clone();
    grown
        .zones
        .push(serde_json::from_value(json!({"name": "example-b.test", "primary": true})).unwrap());
    grown.routes.push(
        serde_json::from_value(json!({"hosts": ["example-b.test"], "site": "main"})).unwrap(),
    );
    grown
        .capabilities
        .get_mut("email.receive")
        .unwrap()
        .options
        .insert("domain".into(), json!(host));
    assert!(change_problems(Some(&borrower), &grown).is_empty());
    let both = [home.clone(), grown.clone()];
    let found = validate(&grown, &both, &Rules::default());
    assert!(!found.has_errors(), "{found}");
    assert_eq!(grown.id, name);
    assert_eq!(
        pigeon_spaces::check::worker_for(&grown),
        pigeon_spaces::check::worker_for(&borrower)
    );
    let mut account = b_account;
    account["zones"] = json!([{"name": "example-b.test", "id": "zone-b", "active": true}]);
    let gp = plan(&inputs(&grown, std::slice::from_ref(&home), account), today).unwrap();
    assert!(!gp.stopped(), "{:?}", gp.lines());
    let routes = &gp.tables.as_ref().unwrap().routes;
    assert_eq!(routes.primary, "example-b.test");
    assert!(routes.hosts.contains_key(&host));
    assert!(zone_ids(&gp).iter().all(|z| z == "zone-b"));
    // A zone never becomes its id.
    let mut renamed = grown.clone();
    renamed.id = "example-b.test".into();
    assert!(change_problems(Some(&grown), &renamed).has_errors());
}
