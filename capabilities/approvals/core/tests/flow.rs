//! The flow across a resume, the bridge for machines, and admission.

use pigeon_approvals::{
    Approval, Approver, Current, Declared, Flow, Outcome, Proposal, State, machine, record,
};
use pigeon_kit::declare::Effect as Does;
use pigeon_kit::machine::{Common, Reply, Run, Step};
use pigeon_kit::{Address, Env, Subject, write};
use pigeon_policy::ApproverSet;
use serde_json::json;

fn proposal() -> Proposal {
    Proposal {
        subjects: vec![Subject::new(
            Address::new("home-a", "email.backfill", "start"),
            json!({"mailboxes": "all"}),
        )],
        proposer: "machine:email.backfill".into(),
        reason: String::new(),
        lifetime: Default::default(),
        after: None,
    }
}

fn current() -> Current {
    Current {
        policy: pigeon_policy::DEFAULT.into(),
        writes: vec![Declared::new(
            "email.backfill",
            write("start").effects(&[Does::Create]),
        )],
        observed: vec![],
        grants: vec![],
    }
}

#[test]
fn a_resumed_flow_asks_again_under_the_same_keys() {
    let env = Env::test();
    let mut run = Run::start(Flow::new(proposal()), "flow-1", &env);
    let Step::Do(first) = run.step(&env, None) else {
        panic!("asks what is so")
    };
    let Step::Do(save) = run.step(&env, Some(Outcome::Current(current()))) else {
        panic!("files it")
    };
    let snapshot = run.snapshot();
    let mut resumed = Run::<Flow>::resume(snapshot).expect("resumes");
    let Step::Do(again) = resumed.step(&env, None) else {
        panic!("asks again")
    };
    assert_eq!(again, save, "the same effects, under the same keys");
    assert_ne!(first[0].key, again[0].key);
    assert!(matches!(
        resumed.step(&env, Some(Outcome::Done)),
        Step::Wait
    ));
    assert!(
        matches!(resumed.step(&env, None), Step::Wait),
        "waiting is not pending"
    );
}

#[test]
fn machines_wait_on_an_approval_as_an_effect() {
    let env = Env::test();
    let subject = proposal().subjects.remove(0);
    let p = machine::proposal_for(&Common::Approve(subject), "email.backfill", "run-1")
        .expect("an approve effect files a proposal");
    assert_eq!(p.proposer, "machine:email.backfill");
    assert!(machine::proposal_for(&Common::Checkpoint, "email.backfill", "run-1").is_none());

    let space = p.subjects[0].to.space.clone();
    let mut a = Approval::new(&env, p, ApproverSet::person(&space), None, vec![]);
    assert_eq!(machine::answer(&a), None, "still waiting");
    a.decide(
        &Approver::owner("person-b", &space),
        true,
        &a.digest.to_string(),
        "",
        env.now_ms,
    )
    .unwrap();
    assert_eq!(machine::answer(&a), None, "approved, not yet checked again");
    pigeon_approvals::executor::claim(&mut a, &current(), env.now_ms).unwrap();
    assert_eq!(
        machine::answer(&a),
        Some(Reply::Approved {
            digest: a.digest.to_string()
        })
    );

    let mut late = Approval::new(&env, proposal(), ApproverSet::person(&space), None, vec![]);
    late.expire(env.now_ms + record::CALL_TTL_MS);
    let Some(Reply::Declined { problems }) = machine::answer(&late) else {
        panic!("declined")
    };
    assert_eq!(problems.codes(), ["approval.expired"]);
}

#[test]
fn a_delegate_answers_a_waiting_machine_after_the_hold() {
    let env = Env::test();
    let subject = proposal().subjects.remove(0);
    let p = machine::proposal_for(&Common::Approve(subject), "email.backfill", "run-1").unwrap();
    let mut a = pigeon_approvals::executor::file(&env, &p, &current()).unwrap();
    assert_eq!(a.floor, Some(vec![]), "a create passes the floor");
    let delegate = Approver {
        id: "ai-agent:executor".into(),
        holds: vec![pigeon_policy::Party::Owner(pigeon_kit::SpaceRef::local(
            "home-a",
        ))],
        via: pigeon_approvals::Via::Grant("grant-1".into()),
        hold_ms: None,
        waives: vec![],
    };
    a.decide(
        &delegate,
        true,
        &a.digest.to_string(),
        "the night's import",
        env.now_ms,
    )
    .unwrap();
    let until = env.now_ms + record::DEFAULT_HOLD_MS;
    assert_eq!(a.held_until_ms, Some(until), "held 15 minutes by default");
    assert!(matches!(
        machine::waiting(&a, env.now_ms),
        machine::Waiting::Held { ref grant, .. } if grant == "grant-1"
    ));
    let mut now = current();
    now.grants = vec![pigeon_approvals::GrantNow {
        id: "grant-1".into(),
        expires_ms: until + 1,
        revoked_ms: None,
    }];
    let early = pigeon_approvals::executor::claim(&mut a, &now, env.now_ms).unwrap_err();
    assert_eq!(early.codes(), ["approvals.held"]);
    assert_eq!(machine::answer(&a), None, "held: the machine still waits");
    pigeon_approvals::executor::claim(&mut a, &now, until).unwrap();
    assert_eq!(
        machine::answer(&a),
        Some(Reply::Approved {
            digest: a.digest.to_string()
        })
    );
    assert_eq!(machine::waiting(&a, until), machine::Waiting::Ended);
}

#[test]
fn admission() {
    let env = Env::test();
    let space = pigeon_kit::SpaceRef::local("home-a");
    let kept: Vec<Approval> = (0..record::MAX_PENDING_PER_PROPOSER)
        .map(|i| {
            Approval::new(
                &env.with_now(env.now_ms + i as i64),
                proposal(),
                ApproverSet::person(&space),
                None,
                vec![],
            )
        })
        .collect();
    let refused = record::admit(&kept, &proposal(), env.now_ms).unwrap_err();
    assert_eq!(refused.codes(), ["approvals.too_many"]);
    let later = env.now_ms + record::CALL_TTL_MS + 10;
    assert!(
        record::admit(&kept, &proposal(), later).is_ok(),
        "expired ones do not count"
    );
    let mut empty = proposal();
    empty.subjects.clear();
    assert_eq!(
        record::admit(&[], &empty, env.now_ms).unwrap_err().codes(),
        ["approvals.bundle"]
    );
    assert_eq!(kept[0].state, State::Proposed);
    assert!(kept[0].purpose().starts_with("approvals:apr-"));
    assert!(Flow::new(proposal()).approval().is_none());
}

#[test]
fn an_unexpected_outcome_asks_again() {
    let env = Env::test();
    let mut run = Run::start(Flow::new(proposal()), "flow-2", &env);
    let _ = run.step(&env, None);
    let Step::Do(save) = run.step(&env, Some(Outcome::Current(current()))) else {
        panic!("files it")
    };
    let early = Outcome::Decided {
        approver: Approver::owner("person-b", &pigeon_kit::SpaceRef::local("home-a")),
        approve: true,
        digest: String::new(),
        reason: String::new(),
    };
    let Step::Do(again) = run.step(&env, Some(early)) else {
        panic!("asks again")
    };
    assert_eq!(
        again.iter().map(|k| &k.effect).collect::<Vec<_>>(),
        save.iter().map(|k| &k.effect).collect::<Vec<_>>()
    );
    assert!(matches!(run.step(&env, Some(Outcome::Done)), Step::Wait));
}
