//! A platform's alias: an assertion whose `iss` is one of a `[[trust]]` row's `aliases`
//! verifies against the row's keys and is answered as its platform; an `iss` no row names is
//! refused. And the registry's delegations, a shared read like any other.
#![allow(clippy::unwrap_used)]

use pigeon_identity_oauth::exchange::{self, JWT_TYPE, Request};
use pigeon_kit::declare::tool;
use pigeon_kit::{Address, Env};
use pigeon_spaces::{Account, Record, Share, Trust, TrustKey};
use pigeon_spaces_federation::platform::trusted;
use pigeon_spaces_federation::{
    DELEGATIONS, Incoming, Rules, exchange as take, permitted_in, shared_read,
};

const SECRET: &str = "b04ef12b2ea2701da76faf5e777e2ff465d02b712689f248c4ab7d83a405fca4";
const ALIAS: &str = "https://home-b.example-b.test";

fn secret() -> Vec<u8> {
    (0..SECRET.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&SECRET[i..i + 2], 16).unwrap())
        .collect()
}

fn on() -> Rules {
    Rules {
        across_platforms: true,
        ..Rules::default()
    }
}

/// This platform's home trusts platform-b, which also signs as `ALIAS`; tenant-a shares the
/// registry's delegations with B's home-b.
fn here() -> (Record, Record) {
    let mut home = Record::new("home-a", "Home A", Account::Home);
    home.trust.push(Trust {
        platform: "platform-b.example.test".into(),
        owner: "home-b".into(),
        issuer: "https://platform-b.example.test".into(),
        keys: vec![TrustKey {
            kid: "k1".into(),
            public: exchange::public_key(&secret()).unwrap(),
        }],
        aliases: vec![ALIAS.into()],
    });
    let mut dest = Record::new("tenant-a", "Tenant A", Account::Linked { account_id: None });
    dest.share.push(Share {
        peer: "home-b@platform-b.example.test".into(),
        person: "owner".into(),
        app: "console".into(),
        tools: vec![DELEGATIONS.into()],
    });
    (home, dest)
}

fn request(env: &Env, iss: &str) -> Request {
    let claims = exchange::Claims::new(
        env,
        iss,
        "https://example.test",
        "owner",
        "console",
        "home-b",
        "tenant-a",
        &[DELEGATIONS.to_owned()],
    );
    Request {
        subject_token: exchange::sign(&secret(), "k1", &claims).unwrap(),
        subject_token_type: JWT_TYPE.into(),
        audience: Some("https://example.test".into()),
        scope: None,
        requested_token_type: None,
    }
}

fn incoming() -> Incoming {
    Incoming {
        audience: "https://example.test".into(),
        seen: vec![],
    }
}

#[test]
fn an_alias_issuer_is_the_same_platform() {
    let env = Env::test();
    let (home, dest) = here();
    let names: Vec<String> = trusted(&home).into_iter().map(|t| t.issuer).collect();
    assert_eq!(names, ["https://platform-b.example.test", ALIAS]);
    for iss in ["https://platform-b.example.test", ALIAS] {
        let v = take(
            &request(&env, iss),
            &home,
            &dest,
            &incoming(),
            &on(),
            env.now_ms,
        )
        .unwrap();
        assert_eq!(v.platform, "platform-b.example.test");
        let (token, _) = exchange::issue(&env, &v);
        // The registry's delegations: a shared read like any other.
        let call: Address = format!("tenant-a:{DELEGATIONS}").parse().unwrap();
        let spec = tool("delegations").read().shareable();
        permitted_in(&call, &token, &home, &dest, &spec, &on(), env.now_ms).unwrap();
    }
}

#[test]
fn an_unknown_issuer_is_refused() {
    let env = Env::test();
    let (home, dest) = here();
    let e = take(
        &request(&env, "https://home-c.example-b.test"),
        &home,
        &dest,
        &incoming(),
        &on(),
        env.now_ms,
    )
    .unwrap_err();
    assert_eq!(e.codes(), ["identity.oauth.exchange.untrusted"]);
    // The alias dropped: refused at once.
    let mut dropped = home.clone();
    dropped.trust[0].aliases.clear();
    let e = take(
        &request(&env, ALIAS),
        &dropped,
        &dest,
        &incoming(),
        &on(),
        env.now_ms,
    )
    .unwrap_err();
    assert_eq!(e.codes(), ["identity.oauth.exchange.untrusted"]);
}

#[test]
fn the_delegations_are_a_known_shared_read() {
    assert_eq!(shared_read("spaces.names.delegations"), Some(DELEGATIONS));
    assert_eq!(shared_read("spaces.names.generate"), None);
}
