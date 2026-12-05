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
