use pigeon_kit::{Digest, Env};
use pigeon_spaces_plan::Step;
use pigeon_spaces_plan::account::SeenZone;
use serde_json::{Value, json};

use super::*;
use crate::group::*;

const ACCOUNT: &str = "00000000000000000000000000000001";
const Z1: &str = "00000000000000000000000000000002";
const Z2: &str = "00000000000000000000000000000003";

fn step(v: Value) -> Step {
    serde_json::from_value(v).expect("a step")
}

fn zones() -> Vec<SeenZone> {
    vec![
        SeenZone {
            name: "example.test".into(),
            id: Z1.into(),
            active: true,
        },
        SeenZone {
            name: "mail.example.test".into(),
            id: Z2.into(),
            active: true,
        },
    ]
}

/// One of every step, with what it needs: account groups, zone groups, and its zone.
/// A step, its account groups, its zone groups and its zone.
type Row = (
    Step,
    &'static [&'static str],
    &'static [&'static str],
    Option<&'static str>,
);

fn table() -> Vec<Row> {
    let w = "space";
    vec![
        (
            step(json!({"step": "ok", "what": "Worker", "name": w})),
            &[],
            &[],
            None,
        ),
        (
            step(json!({"step": "keep", "what": "Worker", "name": w, "why": "x"})),
            &[],
            &[],
            None,
        ),
        (
            step(json!({"step": "conflict", "what": "Worker", "name": w, "why": "x"})),
            &[],
            &[],
            None,
        ),
        (step(json!({"step": "blocked", "why": "x"})), &[], &[], None),
        (
            step(
                json!({"step": "pending", "what": "destination", "name": "user@example.test", "why": "x"}),
            ),
            &[],
            &[],
            None,
        ),
        (
            step(json!({"step": "adopt", "what": "worker", "name": w})),
            &[],
            &[],
            None,
        ),
        (
            step(json!({"step": "create_bucket", "name": "example-source-bucket"})),
            &[R2_WRITE],
            &[],
            None,
        ),
        (
            step(
                json!({"step": "upload_worker", "name": w, "module": "m", "replaces": false, "routes": "r"}),
            ),
            &[WORKERS_SCRIPTS_WRITE],
            &[],
            None,
        ),
        (
            step(
                json!({"step": "upload_capability_worker", "capability": "c", "version": "1.0.0", "name": "space-c", "module": "m", "replaces": true}),
            ),
            &[WORKERS_SCRIPTS_WRITE],
            &[],
            None,
        ),
        (
            step(json!({"step": "enable_workers_dev", "name": w})),
            &[WORKERS_SCRIPTS_WRITE],
            &[],
            None,
        ),
        (
            step(json!({"step": "disable_workers_dev", "name": w})),
            &[WORKERS_SCRIPTS_WRITE],
            &[],
            None,
        ),
        (
            step(
                json!({"step": "attach_domain", "hostname": "example.test", "zone_id": Z1, "worker": w}),
            ),
            &[WORKERS_SCRIPTS_WRITE],
            &[ROUTES_WRITE, DNS_WRITE],
            Some(Z1),
        ),
        (
            step(
                json!({"step": "detach_domain", "hostname": "www.mail.example.test", "worker": w}),
            ),
            &[WORKERS_SCRIPTS_WRITE],
            &[ROUTES_WRITE, DNS_WRITE],
            Some(Z2),
        ),
        (
            step(
                json!({"step": "add_dns", "zone_id": Z1, "name": "*.example.test", "type": "AAAA", "content": "100::", "proxied": true}),
            ),
            &[],
            &[DNS_WRITE],
            Some(Z1),
        ),
        (
            step(json!({"step": "remove_dns", "zone_id": Z1, "name": "a.example.test"})),
            &[],
            &[DNS_WRITE],
            Some(Z1),
        ),
        (
            step(
                json!({"step": "add_route", "zone_id": Z1, "pattern": "*.example.test/*", "worker": w}),
            ),
            &[],
            &[ROUTES_WRITE],
            Some(Z1),
        ),
        (
            step(json!({"step": "remove_route", "pattern": "*.example.test/*", "worker": w})),
            &[],
            &[ROUTES_WRITE],
            Some(Z1),
        ),
        (
            step(
                json!({"step": "register_client", "origin": "https://example.test", "client_name": "c", "redirect_uri": "https://example.test/cb"}),
            ),
            &[],
            &[],
            None,
        ),
        (
            step(
                json!({"step": "remove_client", "redirect_uri": "https://example.test/cb", "client_id": "c"}),
            ),
            &[],
            &[],
            None,
        ),
        (
            step(
                json!({"step": "add_relying_party", "party": {"id": "example.test", "origins": ["https://example.test"]}, "replaces": false}),
            ),
            &[],
            &[],
            None,
        ),
        (
            step(json!({"step": "remove_relying_party", "id": "example.test"})),
            &[],
            &[],
            None,
        ),
        (
            step(json!({"step": "enable_email_routing", "zone": "example.test", "zone_id": Z1})),
            &[],
            &[ZONE_SETTINGS_WRITE, DNS_WRITE],
            Some(Z1),
        ),
        (
            step(
                json!({"step": "disable_email_routing", "zone": "rough-pear.example.test", "zone_id": Z1}),
            ),
            &[],
            &[ZONE_SETTINGS_WRITE, DNS_WRITE],
            Some(Z1),
        ),
        (
            step(
                json!({"step": "set_mail_rule", "zone_id": Z1, "matches": "*@example.test", "worker": w, "replaces": false}),
            ),
            &[],
            &[MAIL_RULES_WRITE],
            Some(Z1),
        ),
        (
            step(
                json!({"step": "remove_mail_rule", "zone_id": Z1, "matches": "mail@example.test", "action": "worker"}),
            ),
            &[],
            &[MAIL_RULES_WRITE],
            Some(Z1),
        ),
        (
            step(json!({"step": "add_destination", "email": "user@example.test"})),
            &[MAIL_ADDRESSES_WRITE],
            &[],
            None,
        ),
        (
            step(json!({"step": "remove_destination", "email": "user@example.test"})),
            &[MAIL_ADDRESSES_WRITE],
            &[],
            None,
        ),
    ]
}

#[test]
fn its_declaration_checks() {
    let problems = pigeon_kit::declare::check(&declaration());
    assert!(problems.is_empty(), "{problems}");
}

#[test]
fn the_table_covers_every_step() {
    let t = table();
    let names: std::collections::BTreeSet<&str> = t.iter().map(|(s, ..)| s.name()).collect();
    assert_eq!(names.len(), 27, "one of each step");
    assert_eq!(t.len(), 27);
}

#[test]
fn each_step_needs_what_the_table_says() {
    for (s, account, zone, at) in table() {
        let n = needs(std::slice::from_ref(&s), ACCOUNT, &zones()).expect("needs");
        let want: std::collections::BTreeSet<String> =
            account.iter().map(|g| (*g).to_owned()).collect();
        assert_eq!(n.account_groups, want, "{}", s.name());
        match at {
            None => assert!(n.zones.is_empty(), "{}", s.name()),
            Some(id) => {
                let mut want: std::collections::BTreeSet<String> =
                    zone.iter().map(|g| (*g).to_owned()).collect();
                want.insert(ZONE_READ.into());
                assert_eq!(n.zones.len(), 1, "{}", s.name());
                assert_eq!(n.zones[id], want, "{}", s.name());
            }
        }
        // A step that changes nothing in Cloudflare needs nothing.
        if account.is_empty() && zone.is_empty() {
            assert!(n.is_empty(), "{}", s.name());
        }
    }
}

#[test]
fn the_union_of_a_plan() {
    let steps: Vec<Step> = table().into_iter().map(|(s, ..)| s).collect();
    let n = needs(&steps, ACCOUNT, &zones()).expect("needs");
    assert_eq!(
        n.account_groups
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec![MAIL_ADDRESSES_WRITE, R2_WRITE, WORKERS_SCRIPTS_WRITE]
    );
    assert_eq!(n.zones.len(), 2);
    assert!(n.zones[Z1].contains(MAIL_RULES_WRITE));
    assert!(!n.zones[Z2].contains(MAIL_RULES_WRITE));
}

#[test]
fn a_host_on_no_zone_is_refused() {
    let s = step(json!({"step": "remove_route", "pattern": "other.test/*", "worker": "w"}));
    let e = needs(&[s], ACCOUNT, &zones()).expect_err("no zone");
    assert!(e.iter().any(|p| p.code == codes::ZONE), "{e}");
    // A name that only ends in a zone's name is not on it.
    assert_eq!(needs::zone_for("badexample.test/*", &zones()), None);
    assert_eq!(needs::zone_for("*.mail.example.test/*", &zones()), Some(Z2));
    assert_eq!(needs::zone_for("example.test", &zones()), Some(Z1));
}

#[test]
fn ids_cannot_widen() {
    let s = step(
        json!({"step": "add_dns", "zone_id": "*", "name": "a", "type": "A", "content": "1", "proxied": false}),
    );
    let e = needs(&[s], ACCOUNT, &zones()).expect_err("a wildcard zone");
    assert!(e.iter().any(|p| p.code == codes::INVALID), "{e}");
    let e = needs(&[], "acct.*", &[]).expect_err("a bad account");
    assert!(e.iter().any(|p| p.code == codes::INVALID), "{e}");
}

#[test]
fn reading_for_a_re_plan() {
    let s = step(json!({"step": "create_bucket", "name": "b"}));
    let n = needs(&[s], ACCOUNT, &zones()).expect("needs");
    let r = n.read();
    assert_eq!(r.account_groups.len(), needs::READ_ACCOUNT.len());
    assert!(r.account_groups.contains(ACCOUNT_SETTINGS_READ));
    assert!(r.zones.is_empty());
    let r = Needs::read_for(ACCOUNT, [Z1]);
    assert!(r.zones[Z1].contains(DNS_READ));
    assert!(
        r.account_groups
            .iter()
            .chain(r.zones.values().flatten())
            .all(|g| g.ends_with(" Read"))
    );
}

fn groups() -> PermissionGroups {
    let acc = Scope::Account.key();
    let zone = Scope::Zone.key();
    PermissionGroups::parse(&json!({"result": [
        {"id": "g1", "name": WORKERS_SCRIPTS_WRITE, "scopes": [acc]},
        {"id": "g2", "name": R2_WRITE, "scopes": [acc]},
        {"id": "g3", "name": DNS_WRITE, "scopes": [zone]},
        {"id": "g4", "name": ZONE_READ, "scopes": [zone]},
        {"id": "g5", "name": ROUTES_WRITE, "scopes": [zone]},
        {"id": "g6", "name": "DNS Read", "scopes": [acc]}
    ]}))
    .expect("groups")
}

fn plan_digest() -> Digest {
    Digest::of("plan", &json!({"steps": []}))
}

#[test]
fn a_mint_body() {
    let steps = [
        step(
            json!({"step": "upload_worker", "name": "space", "module": "m", "replaces": false, "routes": "r"}),
        ),
        step(
            json!({"step": "add_dns", "zone_id": Z1, "name": "a.example.test", "type": "AAAA", "content": "100::", "proxied": true}),
        ),
        step(
            json!({"step": "add_dns", "zone_id": Z2, "name": "b.mail.example.test", "type": "AAAA", "content": "100::", "proxied": true}),
        ),
        step(
            json!({"step": "add_route", "zone_id": Z2, "pattern": "*.mail.example.test/*", "worker": "space"}),
        ),
    ];
    let n = needs(&steps, ACCOUNT, &[]).expect("needs");
    let env = Env::test().with_now(Env::test().now_ms + 250);
    let d = plan_digest();
    let body = mint_body(&n, &groups(), "home-a", &d, 10 * 60_000, &env).expect("a body");
    assert_eq!(
        body["name"],
        format!("pigeon:home-a:{}:2026-12-04T10:00:00Z", &d.hex()[..12])
    );
    assert_eq!(body["not_before"], "2026-12-04T10:00:00Z");
    assert_eq!(body["expires_on"], "2026-12-04T10:10:00Z");
    let p = body["policies"].as_array().expect("policies");
    assert_eq!(p.len(), 3);
    assert_eq!(p[0]["permission_groups"], json!([{"id": "g1"}]));
    assert_eq!(
        p[0]["resources"],
        json!({ format!("com.cloudflare.api.account.{ACCOUNT}"): "*" })
    );
    // Zone 1 needs DNS; zone 2 DNS and routes: two policies, each on its own zone.
    let on = |z: &str| {
        p.iter()
            .find(|x| {
                x["resources"] == json!({ format!("com.cloudflare.api.account.zone.{z}"): "*" })
            })
            .expect("a policy on the zone")
    };
    assert_eq!(
        on(Z1)["permission_groups"],
        json!([{"id": "g3"}, {"id": "g4"}])
    );
    assert_eq!(
        on(Z2)["permission_groups"],
        json!([{"id": "g3"}, {"id": "g5"}, {"id": "g4"}])
    );
    assert_eq!(
        parse(body["name"].as_str().expect("name"))
            .expect("ours")
            .space,
        "home-a"
    );
}

#[test]
fn zones_needing_the_same_share_a_policy() {
    let steps = [
        step(json!({"step": "remove_dns", "zone_id": Z1, "name": "a.example.test"})),
        step(json!({"step": "remove_dns", "zone_id": Z2, "name": "b.mail.example.test"})),
    ];
    let n = needs(&steps, ACCOUNT, &[]).expect("needs");
    let body = mint_body(
        &n,
        &groups(),
        "home-a",
        &plan_digest(),
        60_000,
        &Env::test(),
    )
    .expect("body");
    let p = body["policies"].as_array().expect("policies");
    assert_eq!(p.len(), 1);
    assert_eq!(p[0]["resources"].as_object().expect("zones").len(), 2);
}

#[test]
fn a_group_not_found_is_refused_not_widened() {
    let mut n = Needs::new(ACCOUNT);
    n.zones
        .entry(Z1.into())
        .or_default()
        .insert(MAIL_RULES_WRITE.into());
    // `DNS Read` is listed only at account scope: not found on a zone.
    n.zones
        .entry(Z1.into())
        .or_default()
        .insert(DNS_READ.into());
    let e = mint_body(
        &n,
        &groups(),
        "home-a",
        &plan_digest(),
        60_000,
        &Env::test(),
    )
    .expect_err("refused");
    let missing: Vec<_> = e
        .iter()
        .filter(|p| p.code == codes::GROUP)
        .map(|p| p.data["group"].clone())
        .collect();
    assert_eq!(missing, vec![json!(DNS_READ), json!(MAIL_RULES_WRITE)]);
}

#[test]
fn ttl_space_and_emptiness_are_checked() {
    let s = step(json!({"step": "create_bucket", "name": "b"}));
    let n = needs(&[s], ACCOUNT, &[]).expect("needs");
    let d = plan_digest();
    let env = Env::test();
    for ttl in [0, 59_999, TTL_MAX_MS + 1] {
        let e = mint_body(&n, &groups(), "home-a", &d, ttl, &env).expect_err("ttl");
        assert!(e.iter().any(|p| p.code == codes::TTL), "{ttl}: {e}");
    }
    assert!(mint_body(&n, &groups(), "home-a", &d, TTL_MAX_MS, &env).is_ok());
    let e = mint_body(&n, &groups(), "a:b", &d, 60_000, &env).expect_err("space");
    assert!(e.iter().any(|p| p.code == codes::INVALID), "{e}");
    let e =
        mint_body(&Needs::new(ACCOUNT), &groups(), "home-a", &d, 60_000, &env).expect_err("empty");
    assert!(e.iter().any(|p| p.code == codes::EMPTY), "{e}");
}

#[test]
fn names_round_trip_and_others_are_not_ours() {
    let d = plan_digest();
    let n = name("tenant-a", &d, Env::test().now_ms).expect("a name");
    let m = parse(&n).expect("ours");
    assert_eq!(m.space, "tenant-a");
    assert_eq!(m.digest, &d.hex()[..12]);
    assert_eq!(m.at_ms, Env::test().now_ms);
    for other in [
        "pigeon:worker-ci:2026-12-04T10:00:00Z",
        "pigeon:tenant-a:0123456789ab:2026-12-04T10:00:00",
        "pigeon:tenant-a:0123456789AB:2026-12-04T10:00:00Z",
        "pigeon::0123456789ab:2026-12-04T10:00:00Z",
        "pigeon:a:b:0123456789ab:2026-12-04T10:00:00Z",
        "parent",
        "Person B's token",
    ] {
        assert_eq!(parse(other), None, "{other}");
    }
}

fn listed_at(id: &str, name: &str, expires: Option<&str>, status: &str) -> Listed {
    Listed {
        id: id.into(),
        name: name.into(),
        expires_on: expires.map(String::from),
        status: status.into(),
    }
}

#[test]
fn the_sweep() {
    let now = Env::test().now_ms; // 10:00
    let ours = |at: &str| format!("pigeon:tenant-a:0123456789ab:2026-12-04T{at}Z");
    let tokens = [
        listed_at(
            "live",
            &ours("09:55:00"),
            Some("2026-12-04T10:05:00Z"),
            "active",
        ),
        listed_at(
            "past",
            &ours("09:40:00"),
            Some("2026-12-04T09:50:00Z"),
            "active",
        ),
        listed_at("status", &ours("09:59:00"), None, "expired"),
        listed_at(
            "old",
            &ours("09:30:00"),
            Some("2026-12-05T00:00:00Z"),
            "active",
        ),
        listed_at("never", &ours("09:59:00"), None, "active"),
        listed_at("person", "deploy", Some("2026-01-01T00:00:00Z"), "expired"),
    ];
    assert_eq!(sweep(&tokens, now), vec!["past", "status", "old"]);
}

#[test]
fn the_ceiling() {
    let now = Env::test().now_ms;
    let tokens: Vec<Listed> = (0..3)
        .map(|i| listed_at(&format!("t{i}"), "other", None, "active"))
        .chain([listed_at(
            "gone",
            "pigeon:tenant-a:0123456789ab:2026-12-04T09:00:00Z",
            None,
            "active",
        )])
        .collect();
    let room = ceiling(&tokens, now, 4).expect("room");
    assert_eq!((room.held, room.minted, room.left), (3, 0, 1));
    let e = ceiling(&tokens, now, 3).expect_err("full");
    assert!(e.iter().any(|p| p.code == codes::CEILING), "{e}");
}

#[test]
fn a_used_token_is_kept_without_its_value_and_a_parent_key_must_be_set() {
    let t = TokenUse {
        id: "token-a".into(),
        name: "pigeon:tenant-a:000000000000:2026-01-01T00:00:00Z".into(),
        purpose: "read".into(),
        expires_on: None,
        minted_ms: 1,
        revoked: false,
        proposal: None,
    };
    assert!(left_behind(std::slice::from_ref(&t)));
    let done = TokenUse {
        revoked: true,
        ..t.clone()
    };
    assert!(!left_behind(&[done]));
    let v = serde_json::to_value(&t).unwrap();
    assert_eq!(v["purpose"], "read");
    assert!(v.get("value").is_none());

    assert_eq!(parent_key(Some(" key ".into()), "MINT_KEY").unwrap(), "key");
    let e = parent_key(Some("  ".into()), "MINT_KEY").unwrap_err();
    assert!(e.to_string().contains("no MINT_KEY yet"), "{e}");
    assert!(parent_key(None, "MINT_KEY").is_err());

    let env = Env {
        now_ms: 10_000,
        entropy: [0; 32],
    };
    assert_eq!(skewed(&env).now_ms, 10_000 - MINT_SKEW_MS);
    assert!((TTL_MIN_MS..=TTL_MAX_MS).contains(&READ_TTL_MS));
    assert!((TTL_MIN_MS..=TTL_MAX_MS).contains(&WRITE_TTL_MS));
}
