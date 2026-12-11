//! Across platforms, end to end and pure: platform B's side allows the call and signs the
//! claims, this platform exchanges them and decides each call; revoking the trust or the share
//! ends it at once. The key is a fixture's (the SHA-256 of `fixture platform-b k1`).
#![allow(clippy::unwrap_used)]

use pigeon_identity_membership::{Access, Role};
use pigeon_identity_oauth::exchange::{self, JWT_TYPE, Request};
use pigeon_kit::declare::tool;
use pigeon_kit::{Address, Env};
use pigeon_spaces::{Accept, Account, Record, Share, Trust, TrustKey};
use pigeon_spaces_federation::{
    Caller, Incoming, Rules, Via, exchange as take, permitted_in, permitted_out,
};

const SECRET: &str = "b04ef12b2ea2701da76faf5e777e2ff465d02b712689f248c4ab7d83a405fca4";
const JOBS: &str = "cloud.digitalocean.droplet_jobs";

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

#[test]
fn a_call_across_platforms_and_its_revokes() {
    let env = Env::test();
    // Platform B (platform-b.example.test): its home space trusts this platform, and its
    // space tenant-b accepts tenant-a here for person-b's app-a.
    let mut b_home = Record::new("home-b", "Home B", Account::Home);
    b_home.trust.push(trust("example.test", "home-a"));
    let mut b_source = Record::new("tenant-b", "Tenant B", Account::Linked { account_id: None });
    b_source.accept.push(Accept {
        peer: "tenant-a@example.test".into(),
        person: "person-b".into(),
        app: "app-a".into(),
        tools: None,
    });
    let access = Access::new("person-b", Some("home-b"))
        .space("home-b", Some(Role::Owner))
        .space("tenant-b", Some(Role::Viewer));
    let call_there: Address = format!("tenant-a@example.test:{JOBS}").parse().unwrap();
    let caller = Caller::new("person-b", "app-a", true);
    let out = permitted_out(&call_there, &caller, &b_source, &b_home, &access, &on()).unwrap();
    assert_eq!(out.audience, "https://example.test");
    let claims = out.claims(&env, "https://platform-b.example.test");
    let jwt = exchange::sign(&secret(), "k1", &claims).unwrap();

    // This platform (example.test): its home space trusts B, and tenant-a shares with B's
    // tenant-b, for person-b as B names them, through app-a.
    let mut home = Record::new("home-a", "Home A", Account::Home);
    home.trust.push(trust("platform-b.example.test", "home-b"));
    let mut dest = Record::new("tenant-a", "Tenant A", Account::Linked { account_id: None });
    dest.share.push(Share {
        peer: "tenant-b@platform-b.example.test".into(),
        person: "person-b".into(),
        app: "app-a".into(),
        tools: vec![JOBS.into()],
    });
    let request = Request {
        subject_token: jwt,
        subject_token_type: JWT_TYPE.into(),
        audience: Some("https://example.test".into()),
        scope: None,
        requested_token_type: None,
    };
    let incoming = Incoming {
        audience: "https://example.test".into(),
        seen: vec![],
    };
    let v = take(&request, &home, &dest, &incoming, &on(), env.now_ms).unwrap();
    let (token, _answer) = exchange::issue(&env, &v);
    // Once only.
    let again = Incoming {
        seen: vec![v.jti.clone()],
        ..incoming.clone()
    };
    assert_eq!(
        take(&request, &home, &dest, &again, &on(), env.now_ms)
            .unwrap_err()
            .codes(),
        ["identity.oauth.exchange.replayed"]
    );

    let call_here: Address = format!("tenant-a:{JOBS}").parse().unwrap();
    let spec = tool("droplet_jobs").read().shareable();
    let p = permitted_in(&call_here, &token, &home, &dest, &spec, &on(), env.now_ms).unwrap();
    assert_eq!(p.via, Via::Platform);
    assert_eq!(p.source, "tenant-b@platform-b.example.test");

    // Off, nothing crosses.
    assert_eq!(
        permitted_in(
            &call_here,
            &token,
            &home,
            &dest,
            &spec,
            &Rules::default(),
            env.now_ms
        )
        .unwrap_err()
        .codes(),
        ["federation.platform"]
    );
    // The trust revoked: refused at once.
    let mut untrusting = home.clone();
    untrusting.trust.clear();
    assert_eq!(
        permitted_in(
            &call_here,
            &token,
            &untrusting,
            &dest,
            &spec,
            &on(),
            env.now_ms
        )
        .unwrap_err()
        .codes(),
        ["federation.platform"]
    );
    // The share revoked: refused at once.
    let mut unshared = dest.clone();
    unshared.share.clear();
    assert_eq!(
        permitted_in(
            &call_here,
            &token,
            &home,
            &unshared,
            &spec,
            &on(),
            env.now_ms
        )
        .unwrap_err()
        .codes(),
        ["federation.not_granted"]
    );
}

#[test]
fn calls_across_platforms_are_on_only_for_a_federating_home_that_trusts() {
    use pigeon_spaces_federation::platform::rules_for;
    let mut home = Record::new("home-a", "Home A", Account::Home);
    assert!(!rules_for(&home, true).across_platforms, "no trust row");
    home.trust.push(trust("platform-b.example.test", "home-b"));
    assert!(rules_for(&home, true).across_platforms);
    assert!(!rules_for(&home, false).across_platforms, "no trust key");
    let mut linked = home.clone();
    linked.account = Account::Linked { account_id: None };
    assert!(
        !rules_for(&linked, true).across_platforms,
        "not the home space"
    );
    assert_eq!(rules_for(&home, true).direction, Rules::default().direction);
}
