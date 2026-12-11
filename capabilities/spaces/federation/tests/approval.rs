//! Across platforms, an approval: the owner of home-b on platform B approves, with their
//! passkey there, a change to tenant-a here, whose approver set names them. Pure, end to end:
//! B's side finds the audience and signs; this side checks it against its trust and decides.
//! The key is a fixture's (the SHA-256 of `fixture platform-b k1`).
#![allow(clippy::unwrap_used)]

use pigeon_approvals::{Approval, Proposal, State};
use pigeon_identity_oauth::approval::{self, Decision};
use pigeon_identity_oauth::exchange;
use pigeon_kit::{Address, Env, SpaceRef, Subject};
use pigeon_policy::{ApproverSet, Party};
use pigeon_spaces::{Account, Record, Trust, TrustKey};
use pigeon_spaces_federation::{Incoming, Rules, approval_in, approval_out};
use serde_json::json;

const SECRET: &str = "b04ef12b2ea2701da76faf5e777e2ff465d02b712689f248c4ab7d83a405fca4";
const B: &str = "platform-b.example.test";

fn secret() -> Vec<u8> {
    (0..SECRET.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&SECRET[i..i + 2], 16).unwrap())
        .collect()
}

fn trust(platform: &str, owner: &str) -> Trust {
    Trust {
        platform: platform.into(),
        owner: owner.into(),
        issuer: format!("https://{platform}"),
        keys: vec![TrustKey {
            kid: "k1".into(),
            public: exchange::public_key(&secret()).unwrap(),
        }],
        aliases: Vec::new(),
    }
}

fn on() -> Rules {
    Rules {
        across_platforms: true,
        ..Rules::default()
    }
}

fn waiting(env: &Env) -> Approval {
    let p = Proposal {
        subjects: vec![Subject::new(
            Address::new("tenant-a", "spaces.plan", "apply"),
            json!({"steps": 1}),
        )],
        proposer: "person:person-b".into(),
        reason: String::new(),
        lifetime: Default::default(),
        after: None,
    };
    let set = ApproverSet::of([Party::parse(&format!("owner:home-b@{B}")).unwrap()]);
    Approval::new(env, p, set, None, vec![])
}

/// B's side: the approval for `a`, signed for this platform.
fn signed(env: &Env, a: &Approval, approve: bool, passkey: bool) -> String {
    let mut b_home = Record::new("home-b", "Home B", Account::Home);
    b_home.trust.push(trust("example.test", "home-a"));
    let audience = approval_out(&b_home, "example.test", &on()).unwrap();
    let claims = approval::Claims::new(
        env,
        &format!("https://{B}"),
        &audience,
        &Decision {
            person: "person-b".into(),
            space: "home-b".into(),
            target: "tenant-a".into(),
            approval: a.id.clone(),
            digest: a.digest.to_string(),
            approve,
            passkey,
        },
    );
    approval::sign(&secret(), "k1", &claims).unwrap()
}

fn home_a() -> Record {
    let mut home = Record::new("home-a", "Home A", Account::Home);
    home.trust.push(trust(B, "home-b"));
    home
}

fn incoming() -> Incoming {
    Incoming {
        audience: "https://example.test".into(),
        seen: Vec::new(),
    }
}

#[test]
fn an_approval_from_the_owner_there_fills_its_slot() {
    let env = Env::test();
    let mut a = waiting(&env);
    let jwt = signed(&env, &a, true, true);
    let (remote, v) = approval_in(&jwt, &home_a(), &incoming(), &on(), env.now_ms).unwrap();
    assert_eq!(remote.platform, B);
    assert!(!v.jti.is_empty());
    a.decide_remote(&remote, "", env.now_ms).unwrap();
    assert_eq!(a.state, State::Approved);
    assert_eq!(
        a.decisions[0].party,
        Some(Party::Owner(SpaceRef::remote(B, "home-b")))
    );
}

#[test]
fn off_untrusted_or_seen_is_refused() {
    let env = Env::test();
    let a = waiting(&env);
    let jwt = signed(&env, &a, true, true);
    let codes = |r: Result<_, pigeon_kit::Problems>| -> Vec<String> {
        r.map(|_: (pigeon_approvals::Remote, approval::Verified)| ())
            .unwrap_err()
            .codes()
            .into_iter()
            .map(|c| c.to_string())
            .collect()
    };
    assert_eq!(
        codes(approval_in(
            &jwt,
            &home_a(),
            &incoming(),
            &Rules::default(),
            env.now_ms
        )),
        ["federation.platform"]
    );
    let mut untrusting = home_a();
    untrusting.trust.clear();
    assert_eq!(
        codes(approval_in(
            &jwt,
            &untrusting,
            &incoming(),
            &on(),
            env.now_ms
        )),
        ["identity.oauth.exchange.untrusted"]
    );
    let (_, v) = approval_in(&jwt, &home_a(), &incoming(), &on(), env.now_ms).unwrap();
    let seen = Incoming {
        seen: vec![v.jti],
        ..incoming()
    };
    assert_eq!(
        codes(approval_in(&jwt, &home_a(), &seen, &on(), env.now_ms)),
        ["identity.oauth.exchange.replayed"]
    );
    let mut b_home = Record::new("home-b", "Home B", Account::Home);
    b_home.trust.push(trust("example.test", "home-a"));
    assert_eq!(
        approval_out(&b_home, "platform-c.example.test", &on())
            .unwrap_err()
            .codes()
            .into_iter()
            .map(|c| c.to_string())
            .collect::<Vec<_>>(),
        ["federation.platform"]
    );
}

#[test]
fn a_refusal_signed_in_ends_it() {
    let env = Env::test();
    let mut a = waiting(&env);
    let jwt = signed(&env, &a, false, false);
    let (remote, _) = approval_in(&jwt, &home_a(), &incoming(), &on(), env.now_ms).unwrap();
    a.decide_remote(&remote, "not this one", env.now_ms)
        .unwrap();
    assert_eq!(a.state, State::Denied);
}
