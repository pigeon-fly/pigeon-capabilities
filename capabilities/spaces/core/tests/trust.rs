//! Trusting another platform: a two-party trust write, never delegable, that the owners of
//! both platforms approve (design.md, open question 10).
#![allow(clippy::unwrap_used)]

use pigeon_kit::declare::Effect;
use pigeon_policy::{Party, Policy, Request, Verdict};
use pigeon_spaces::{Account, Record, Trust, TrustKey, propose, trust_peers, writes_for};

const K1: &str =
    "BJqZivj_I0AisOMo6Zvfju7ZHcwg1yTw35QgJkA1tdyH_DHAjCq4SfEDmFZi4F6jLSJRSnPJnX1ib0OWg4zRpiY";
const K2: &str =
    "BJon1hSt02Zs2NdaKmOYCAAZiDhHHYEc5h3lkVBmyGAkK_k3ESLyvp3aG3uim98AyaCSmYKM7L0RpdM0k8_s1mw";

fn home() -> Record {
    Record::new("home-a", "Home A", Account::Home)
}

fn trust(keys: &[(&str, &str)]) -> Trust {
    Trust {
        platform: "platform-b.example.test".into(),
        owner: "home-b".into(),
        issuer: "https://platform-b.example.test".into(),
        keys: keys
            .iter()
            .map(|(kid, public)| TrustKey {
                kid: (*kid).into(),
                public: (*public).into(),
            })
            .collect(),
        aliases: Vec::new(),
    }
}

#[test]
fn the_trust_write_is_two_party_and_never_delegable() {
    let d = pigeon_spaces::declaration();
    let w = d.writes.iter().find(|w| w.name == "trust").unwrap();
    assert!(w.trust);
    assert!(!w.delegable_at_all());
    assert!(w.effects.contains(&Effect::Expose));

    let mut next = home();
    next.trust.push(trust(&[("k1", K1)]));
    assert_eq!(writes_for(Some(&home()), &next), ["trust"]);
    let subjects = propose(Some(&home()), &next).unwrap();
    assert_eq!(subjects.len(), 1);
    assert_eq!(subjects[0].change["peer"], "home-b@platform-b.example.test");

    // The default policy: the person's passkey for a trust write, and both platforms' owners
    // for its declared approvers.
    let decision = Policy::default_policy().decide(&Request::subject("person:a", &subjects[0], w));
    assert_eq!(decision.verdict, Verdict::Approve);
    assert_eq!(
        decision.approvers.words(),
        "the owner of home-a and the owner of home-b@platform-b.example.test"
    );
    let me = Party::parse("owner:home-a").unwrap();
    let them = Party::parse("owner:home-b@platform-b.example.test").unwrap();
    assert!(!decision.approvers.met_by(std::slice::from_ref(&me)));
    assert!(decision.approvers.met_by(&[me, them]));
}

#[test]
fn rotating_a_key_is_a_trust_change_and_reordering_is_not() {
    let mut before = home();
    before.trust.push(trust(&[("k1", K1), ("k2", K2)]));
    let mut reordered = home();
    reordered.trust.push(trust(&[("k2", K2), ("k1", K1)]));
    assert!(trust_peers(Some(&before), &reordered).is_empty());
    assert_eq!(writes_for(Some(&before), &reordered), ["set"]);
    assert_eq!(
        pigeon_spaces::digest(&before).unwrap(),
        pigeon_spaces::digest(&reordered).unwrap()
    );
    let mut rotated = home();
    rotated.trust.push(trust(&[("k2", K2)]));
    assert_eq!(
        trust_peers(Some(&before), &rotated),
        ["home-b@platform-b.example.test"]
    );
    // Stopping is the same write.
    assert_eq!(writes_for(Some(&before), &home()), ["trust"]);
}

#[test]
fn a_record_without_trust_keeps_its_digest() {
    let text = include_str!("../fixtures/migrated/home-a.toml");
    let r = pigeon_spaces::parse(text).unwrap();
    assert!(r.trust.is_empty());
    let v = serde_json::to_value(&r).unwrap();
    assert!(v.get("trust").is_none(), "no trust rows, no field");
}

#[test]
fn a_trust_key_s_id_follows_from_the_key_alone() {
    use pigeon_spaces::trust::key_id;
    let a = format!("BA{}", "A".repeat(85));
    let b = format!("BB{}", "A".repeat(85));
    let id = key_id(&a);
    assert_eq!(id.len(), 16);
    assert!(
        id.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "{id}"
    );
    assert_eq!(key_id(&a), id, "the same key, the same id");
    assert_ne!(key_id(&b), id, "a new key, a new id");
}

#[test]
fn aliases_are_other_https_origins_once_each() {
    let mut r = home();
    let mut t = trust(&[("k1", K1)]);
    t.aliases = vec!["https://platform-c.example.test".into()];
    assert!(t.issues_as("https://platform-b.example.test"));
    assert!(t.issues_as("https://platform-c.example.test"));
    assert!(!t.issues_as("https://platform-d.example.test"));
    assert!(!t.issues_as("https://Platform-c.example.test"));
    r.trust.push(t.clone());
    let p = pigeon_spaces::validate(&r, &[], &Default::default());
    assert!(!p.has_errors(), "{p}");
    // Adding an alias is a trust change.
    let mut before = home();
    before.trust.push(trust(&[("k1", K1)]));
    assert_eq!(trust_peers(Some(&before), &r).len(), 1);
    for bad in [
        vec!["http://platform-c.example.test".to_owned()],
        vec!["https://platform-b.example.test".to_owned()],
        vec![
            "https://platform-c.example.test".to_owned(),
            "https://platform-c.example.test".to_owned(),
        ],
    ] {
        let mut r = home();
        let mut t = t.clone();
        t.aliases = bad;
        r.trust.push(t);
        assert!(
            pigeon_spaces::validate(&r, &[], &Default::default()).has_errors(),
            "{:?}",
            r.trust[0].aliases
        );
    }
}
