//! A change waiting here, approved by the owner of a space on another platform
//! (`Approval::decide_remote`): the lender run from the borrower's console, in placeholders.

use pigeon_approvals::{Approval, Approver, Proposal, Remote, State, Via};
use pigeon_kit::{Address, Env, SpaceRef, Subject};
use pigeon_policy::{ApproverSet, Party};
use serde_json::json;

const THERE: &str = "platform-b.example.test";

fn owner_there() -> Party {
    Party::Owner(SpaceRef::remote(THERE, "home-b"))
}

fn approval(env: &Env) -> Approval {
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
    Approval::new(env, p, ApproverSet::of([owner_there()]), None, vec![])
}

fn remote(a: &Approval) -> Remote {
    Remote {
        platform: THERE.into(),
        person: "person-b".into(),
        space: "home-b".into(),
        target: "tenant-a".into(),
        approval: a.id.clone(),
        digest: a.digest.to_string(),
        approve: true,
        passkey: true,
    }
}

fn codes(e: pigeon_kit::Problems) -> Vec<String> {
    e.codes().into_iter().map(|c| c.to_string()).collect()
}

#[test]
fn the_owner_there_approves_with_their_passkey() {
    let env = Env::test();
    let mut a = approval(&env);
    let r = remote(&a);
    a.decide_remote(&r, "", env.now_ms).expect("approved");
    assert_eq!(a.state, State::Approved);
    let d = &a.decisions[0];
    assert_eq!(d.party, Some(owner_there()));
    assert_eq!(
        d.via,
        Via::Remote {
            platform: THERE.into(),
            passkey: true
        }
    );
}

#[test]
fn without_a_passkey_they_may_only_refuse() {
    let env = Env::test();
    let mut a = approval(&env);
    let mut r = remote(&a);
    r.passkey = false;
    assert_eq!(
        codes(a.decide_remote(&r, "", env.now_ms).expect_err("refused")),
        ["approval.approver"]
    );
    r.approve = false;
    a.decide_remote(&r, "not now", env.now_ms)
        .expect("a refusal");
    assert_eq!(a.state, State::Denied);
}

#[test]
fn another_approval_digest_space_or_owner_is_refused() {
    let env = Env::test();
    let a = approval(&env);

    let mut r = remote(&a);
    r.approval = "another".into();
    assert_eq!(
        codes(
            a.clone()
                .decide_remote(&r, "", env.now_ms)
                .expect_err("refused")
        ),
        ["approval.approver"]
    );

    let mut r = remote(&a);
    r.target = "tenant-c".into();
    assert_eq!(
        codes(
            a.clone()
                .decide_remote(&r, "", env.now_ms)
                .expect_err("refused")
        ),
        ["approval.approver"]
    );

    let mut r = remote(&a);
    r.digest = "v1:00".into();
    assert_eq!(
        codes(
            a.clone()
                .decide_remote(&r, "", env.now_ms)
                .expect_err("refused")
        ),
        ["approval.digest"]
    );

    // The owner of another space there, or of the same space on a third platform, holds no
    // party of the set.
    let mut r = remote(&a);
    r.space = "home-c".into();
    assert_eq!(
        codes(
            a.clone()
                .decide_remote(&r, "", env.now_ms)
                .expect_err("refused")
        ),
        ["approval.approver"]
    );
    let mut r = remote(&a);
    r.platform = "platform-c.example.test".into();
    assert_eq!(
        codes(
            a.clone()
                .decide_remote(&r, "", env.now_ms)
                .expect_err("refused")
        ),
        ["approval.approver"]
    );
}

#[test]
fn a_local_owner_does_not_fill_the_remote_slot() {
    let env = Env::test();
    let mut a = approval(&env);
    let here = Approver::owner("person-b", &SpaceRef::local("home-b"));
    let digest = a.digest.to_string();
    assert_eq!(
        codes(
            a.decide(&here, true, &digest, "", env.now_ms)
                .expect_err("refused")
        ),
        ["approval.approver"]
    );
}

/// A write on a space with no page (a headless space, plan.md F0): filed for its one
/// approver, approved over federation, and claimed only while the host's settings still name
/// them as the person's stand-in.
#[test]
fn a_headless_space_s_write_is_filed_for_its_approver_and_claimed_through_them() {
    use pigeon_approvals::{Current, Declared, executor};
    use pigeon_kit::declare::Effect;
    use pigeon_policy::StandIn;

    let env = Env::test();
    let current = Current {
        policy: pigeon_policy::DEFAULT.into(),
        writes: vec![Declared::new(
            "buckets.hydrate",
            pigeon_kit::write("start").effects(&[Effect::Create, Effect::Spend]),
        )],
        observed: vec![],
        grants: vec![],
    };
    let filed = Proposal {
        subjects: vec![Subject::new(
            Address::new("tenant-a", "buckets.hydrate", "start"),
            json!({"run": "r1"}),
        )],
        proposer: "person:proposer".into(),
        reason: String::new(),
        lifetime: Default::default(),
        after: None,
    };
    let here = SpaceRef::local("tenant-a");
    let stand_in = StandIn::new(&here, &[owner_there()]).unwrap();
    let mut a = executor::file_through(&env, &filed, &current, Some(&stand_in)).unwrap();
    assert_eq!(a.approvers, ApproverSet::of([owner_there()]));
    // Without a stand-in, it is the person's, as before.
    let local = executor::file(&env, &filed, &current).unwrap();
    assert_eq!(local.approvers, ApproverSet::person(&here));

    let r = remote(&a);
    a.decide_remote(&r, "", env.now_ms).expect("approved");
    assert_eq!(a.state, State::Approved);
    // Claimed with no stand-in (the space has a page again), or another: the person's slot
    // is not filled, and it is denied.
    let other = StandIn::new(&here, &[Party::Owner(SpaceRef::remote(THERE, "home-c"))]).unwrap();
    for wrong in [None, Some(&other)] {
        let e = executor::check_through(&a, &current, wrong, env.now_ms).unwrap_err();
        assert_eq!(codes(e), ["policy.needs_approval"]);
    }
    let orders = executor::claim_through(&mut a, &current, Some(&stand_in), env.now_ms)
        .expect("claimed once");
    assert_eq!((orders.len(), a.state), (1, State::Executed));
    assert!(executor::claim_through(&mut a, &current, Some(&stand_in), env.now_ms).is_err());
}
