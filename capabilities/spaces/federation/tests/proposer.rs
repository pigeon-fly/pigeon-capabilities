//! Across platforms, a proposer key: the owner of home-b on platform B issues, with their
//! passkey there, a proposer key for tenant-a here. Only the key's hash crosses. Pure, end to
//! end: B's side finds the audience and signs; this side checks it against its trust. The key
//! is a fixture's (the SHA-256 of `fixture platform-b k1`).
#![allow(clippy::unwrap_used)]

use pigeon_identity_oauth::exchange;
use pigeon_identity_oauth::proposer::{self, Decision, MAX_TTL_MS};
use pigeon_kit::{Env, Problems};
use pigeon_spaces::{Account, Record, Trust, TrustKey};
use pigeon_spaces_federation::{Incoming, Rules, proposer_in, proposer_out};

const SECRET: &str = "b04ef12b2ea2701da76faf5e777e2ff465d02b712689f248c4ab7d83a405fca4";
const B: &str = "platform-b.example.test";
/// A placeholder key hash, never a real key's.
const HASH: &str = "3f1c0e6b2a9d4e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d1e0f9a8b7c6d5e4f";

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

fn b_home() -> Record {
    let mut b = Record::new("home-b", "Home B", Account::Home);
    b.trust.push(trust("example.test", "home-a"));
    b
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

/// B's side: a key for tenant-a, or its revocation, signed for this platform.
fn signed(env: &Env, revoke: bool) -> String {
    let audience = proposer_out(&b_home(), "example.test", &on()).unwrap();
    let claims = proposer::Claims::new(
        env,
        &format!("https://{B}"),
        &audience,
        &Decision {
            person: "person-b".into(),
            space: "home-b".into(),
            target: "tenant-a".into(),
            key_hash: if revoke {
                proposer::key_id(HASH).into()
            } else {
                HASH.into()
            },
            label: "laptop".into(),
            expires_ms: if revoke { 0 } else { env.now_ms + MAX_TTL_MS },
            revoke,
            passkey: true,
        },
    );
    proposer::sign(&secret(), "k1", &claims).unwrap()
}

fn codes<T>(r: Result<T, Problems>) -> Vec<String> {
    r.map(|_| ())
        .unwrap_err()
        .codes()
        .into_iter()
        .map(|c| c.to_string())
        .collect()
}

#[test]
fn a_key_from_the_owner_there_is_checked_here() {
    let env = Env::test();
    let v = proposer_in(
        &signed(&env, false),
        &home_a(),
        &incoming(),
        &on(),
        env.now_ms,
    )
    .unwrap();
    assert_eq!(v.platform, B);
    assert_eq!(
        (v.space.as_str(), v.target.as_str()),
        ("home-b", "tenant-a")
    );
    assert_eq!(v.key_hash, HASH);
    assert!(!v.revoke);
    let v = proposer_in(
        &signed(&env, true),
        &home_a(),
        &incoming(),
        &on(),
        env.now_ms,
    )
    .unwrap();
    assert!(v.revoke);
    assert_eq!(v.id(), &HASH[..12]);
}

#[test]
fn off_untrusted_seen_or_not_home_is_refused() {
    let env = Env::test();
    let jwt = signed(&env, false);
    assert_eq!(
        codes(proposer_in(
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
        codes(proposer_in(
            &jwt,
            &untrusting,
            &incoming(),
            &on(),
            env.now_ms
        )),
        ["identity.oauth.exchange.untrusted"]
    );
    let v = proposer_in(&jwt, &home_a(), &incoming(), &on(), env.now_ms).unwrap();
    let seen = Incoming {
        seen: vec![v.jti],
        ..incoming()
    };
    assert_eq!(
        codes(proposer_in(&jwt, &home_a(), &seen, &on(), env.now_ms)),
        ["identity.oauth.exchange.replayed"]
    );
    let mut tenant = home_a();
    tenant.id = "tenant-a".into();
    tenant.account = Account::Linked { account_id: None };
    assert_eq!(
        codes(proposer_in(&jwt, &tenant, &incoming(), &on(), env.now_ms)),
        ["federation.platform"]
    );
    assert_eq!(
        codes(proposer_out(&b_home(), "platform-c.example.test", &on())),
        ["federation.platform"]
    );
    assert_eq!(
        codes(proposer_out(&b_home(), "example.test", &Rules::default())),
        ["federation.platform"]
    );
}

#[test]
fn an_approval_is_not_a_proposer_key() {
    let env = Env::test();
    let audience = proposer_out(&b_home(), "example.test", &on()).unwrap();
    let approval = pigeon_identity_oauth::approval::sign(
        &secret(),
        "k1",
        &pigeon_identity_oauth::approval::Claims::new(
            &env,
            &format!("https://{B}"),
            &audience,
            &pigeon_identity_oauth::approval::Decision {
                person: "person-b".into(),
                space: "home-b".into(),
                target: "tenant-a".into(),
                approval: "a1b2c3".into(),
                digest: "v1:00ff".into(),
                approve: true,
                passkey: true,
            },
        ),
    )
    .unwrap();
    assert_eq!(
        codes(proposer_in(
            &approval,
            &home_a(),
            &incoming(),
            &on(),
            env.now_ms
        )),
        ["identity.oauth.proposer.malformed"]
    );
    assert_eq!(
        codes(pigeon_spaces_federation::approval_in(
            &signed(&env, false),
            &home_a(),
            &incoming(),
            &on(),
            env.now_ms
        )),
        ["identity.oauth.approval.malformed"]
    );
}
