//! The registry's delegations across federation (plan.md L4), two consoles in memory: home-b
//! is the registry, its registrations delegating labels to home-a (a zone lender) and to
//! home-c; it shares `spaces.names.delegations` with home-a. home-a fetches the statements
//! with its trust key, verifies them against the registry's key it pins and keeps them. It is
//! told of its own delegations only; when home-b stops sharing, has no lending key, or answers
//! with statements its key did not sign, home-a keeps the last good set.

use pigeon_spaces::host::RegistryPin;
use pigeon_spaces_names::lend::Lender;

use super::*;
use crate::delegations::{self, Kept};

const ACCEPT_D: &str = r#"
[[accept]]
peer = "home-b@home-b.example.test"
person = "owner"
app = "console"
tools = ["spaces.names.delegations"]
"#;

const SHARE_D: &str = r#"
[[share]]
peer = "home-a@home-a.example.test"
person = "owner"
app = "console"
tools = ["spaces.names.delegations"]
"#;

fn registry_key() -> Lender {
    Lender::from_seed([9; 32])
}

/// home-b's registrations: `home-a` and `soft-plum` delegated to home-a under
/// `example-b.test`, `soft-plum` also to home-c under `example-c.test`.
fn registrations() -> Vec<pigeon_spaces::Lend> {
    serde_json::from_value(json!([
        {"name": "home-a", "to": "home-a", "for": [],
         "delegate": [{"lender": "home-a", "zone": "example-b.test", "for": ["site", "mail"]}]},
        {"name": "soft-plum", "to": "soft-plum", "for": ["site"],
         "delegate": [
             {"lender": "home-a", "zone": "example-b.test", "for": ["mail"]},
             {"lender": "home-c", "zone": "example-c.test", "for": ["site"]},
         ]},
    ]))
    .unwrap()
}

fn registry(shares: &str) -> Config {
    let mut cfg = config(
        "home-b",
        &record("home-b", "home-a", &public(&SECRET_A), shares),
        None,
    );
    cfg.record.lend = registrations();
    cfg
}

fn lender(key: &str) -> Config {
    let mut cfg = config(
        "home-a",
        &record("home-a", "home-b", &public(&SECRET_B), ACCEPT_D),
        None,
    );
    cfg.settings.registry = Some(RegistryPin {
        space: "home-b".into(),
        key: key.into(),
    });
    cfg
}

fn kept(state: &Memory) -> Kept {
    pollster::block_on(delegations::read(state)).unwrap()
}

#[test]
fn the_registry_answers_each_zone_lender_its_own_delegations() {
    pollster::block_on(async {
        let key = registry_key();
        let a_cfg = lender(&key.public());
        let b_cfg = registry(SHARE_D);
        let (a_state, b_state) = (Memory::default(), Memory::default());
        *b_state.now_ms.borrow_mut() = NOW;
        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let mut b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        b.lend_key = Some(key.secret());
        let web = To::new(&b);

        let said = a.fetch_delegations(&web, &env(1)).await;
        assert_eq!(said, ["delegations: 2 in force from home-b"], "{said:?}");
        assert_eq!(*web.calls.borrow(), vec![fed::TOKEN, fed::CALL]);
        let k = kept(&a_state);
        assert_eq!(k.fetched_ms, Some(NOW));
        assert_eq!(k.error, None);
        let ds = k.delegations(&key.public());
        assert_eq!(ds.len(), 2);
        // Told of its own delegations only: never home-c's.
        assert!(ds.iter().all(|d| d.lender == "home-a"), "{ds:?}");
        let text = serde_json::to_string(&k).unwrap();
        assert!(!text.contains("home-c") && !text.contains("example-c.test"));
        let soft = ds.iter().find(|d| d.label == "soft-plum").unwrap();
        assert_eq!(soft.uses, ["mail"]);
        assert_eq!(soft.zone, "example-b.test");

        // A space the share does not name (home-c's trust row names home-a's platform, so it
        // reads as home-a would; here: the share is for another space) is refused.
        let other = registry(&SHARE_D.replace("home-a@home-a", "home-c@home-a"));
        let mut b2 = Console::new(&other, &b_state, &b_state, &NoApi);
        b2.lend_key = Some(key.secret());
        let web2 = To::new(&b2);
        *web2.serial.borrow_mut() = 40;
        let said = a.fetch_delegations(&web2, &env(2)).await;
        assert!(
            said[0].starts_with("delegations: kept the last good set"),
            "{said:?}"
        );
        let after = kept(&a_state);
        assert_eq!(after.statements, k.statements);
        assert!(after.error.is_some());

        // A registry without its lending key answers the one refusal.
        let b3 = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        let web3 = To::new(&b3);
        *web3.serial.borrow_mut() = 60;
        a.fetch_delegations(&web3, &env(3)).await;
        assert_eq!(kept(&a_state).statements, k.statements);

        // Statements signed with another key than the one pinned: refused whole.
        let wrong = lender(&Lender::from_seed([10; 32]).public());
        let mut a2 = Console::new(&wrong, &a_state, &a_state, &NoApi);
        a2.trust_key = Some(trust_key(&SECRET_A));
        *web.serial.borrow_mut() = 80;
        let said = a2.fetch_delegations(&web, &env(4)).await;
        assert!(said[0].contains("do not verify"), "{said:?}");
        assert_eq!(kept(&a_state).statements, k.statements);
    });
}

#[test]
fn the_registry_signs_what_its_record_promises_now() {
    pollster::block_on(async {
        let key = registry_key();
        let a_cfg = lender(&key.public());
        let mut b_cfg = registry(SHARE_D);
        let (a_state, b_state) = (Memory::default(), Memory::default());
        *b_state.now_ms.borrow_mut() = NOW;
        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        {
            let mut b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
            b.lend_key = Some(key.secret());
            a.fetch_delegations(&To::new(&b), &env(1)).await;
        }
        assert_eq!(kept(&a_state).in_force(&key.public(), "home-a"), 2);
        // The registration drops home-a's delegate: the next fetch has one in force.
        b_cfg.record.lend[1].delegate.remove(0);
        let mut b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        b.lend_key = Some(key.secret());
        let web = To::new(&b);
        *web.serial.borrow_mut() = 20;
        let said = a.fetch_delegations(&web, &env(2)).await;
        assert_eq!(said, ["delegations: 1 in force from home-b"], "{said:?}");
        let k = kept(&a_state);
        assert_eq!(k.in_force(&key.public(), "home-a"), 1);
        let labels: Vec<&str> = k
            .statements
            .statements
            .iter()
            .map(|s| s.delegation.label.as_str())
            .collect();
        assert_eq!(labels, ["home-a"]);
    });
}

#[test]
fn a_space_without_a_registry_fetches_nothing() {
    pollster::block_on(async {
        let cfg = config(
            "home-a",
            &record("home-a", "home-b", &public(&SECRET_B), ACCEPT_D),
            None,
        );
        let state = Memory::default();
        let a = Console::new(&cfg, &state, &state, &NoApi);
        let b_cfg = registry(SHARE_D);
        let b = Console::new(&b_cfg, &state, &state, &NoApi);
        let web = To::new(&b);
        assert!(a.fetch_delegations(&web, &env(1)).await.is_empty());
        assert!(web.calls.borrow().is_empty());
        assert!(state.keys("").is_empty());
    });
}
