//! Delegation end to end: the grant approved with the person's passkey, a delegate approving
//! within it, held, checked again and run; over its limits; revoked mid-hold.

use pigeon_approvals::executor::{self, Current, Declared};
use pigeon_approvals::{Approval, Approver, Proposal, State, Via};
use pigeon_approvals_grants::{
    Grant, Grants, NoRules, Usage, check, proposal, recheck, revoke, spend, take,
};
use pigeon_kit::declare::Effect;
use pigeon_kit::machine::Pure;
use pigeon_kit::{Address, Env, SpaceRef, Subject, write};
use serde_json::json;

const HOLD: i64 = 15 * 60_000;

fn grant() -> Grant {
    serde_json::from_value(json!({
        "id": "grant-1", "person": "person-b", "space": "home-a", "delegate": "ai-agent:executor",
        "created_ms": Env::test().now_ms, "expires_ms": Env::test().now_ms + 86_400_000,
        "uses_left": 2,
        "allow": [{"address": "models.*", "limits": {"spend_usd": {"max": 20, "per_day": true}}}],
        "rules": {"proposers": ["ai-agent:planner"], "hold": "15m"}
    }))
    .expect("a grant")
}

fn current(g: &Grant) -> Current {
    Current {
        policy: pigeon_policy::DEFAULT.into(),
        writes: vec![
            Declared::new(
                "models",
                write("run")
                    .effects(&[Effect::Spend])
                    .delegable(&["spend_usd"]),
            ),
            Declared::new(
                "approvals.grants",
                pigeon_approvals_grants::declaration()
                    .find_write("grant")
                    .cloned()
                    .expect("the grant write"),
            ),
        ],
        observed: vec![],
        grants: vec![g.now()],
    }
}

fn run(spend_usd: u32) -> Proposal {
    Proposal {
        subjects: vec![Subject::new(
            Address::new("home-a", "models", "run"),
            json!({"model": "example", "spend_usd": spend_usd}),
        )],
        proposer: "ai-agent:planner".into(),
        reason: "summarise the inbox".into(),
        lifetime: Default::default(),
        after: None,
    }
}

#[test]
fn the_grant_itself_waits_for_the_persons_passkey() {
    let env = Env::test();
    let g = grant();
    let p = proposal(&g, "ai-agent:planner");
    let mut a = executor::file(&env, &p, &current(&g)).unwrap();
    assert_eq!(a.rule.as_deref(), Some("policy-is-yours"));
    assert!(
        a.floor
            .as_ref()
            .unwrap()
            .iter()
            .any(|b| b.why == pigeon_approvals::Why::Trust),
        "a grant is a trust change"
    );
    // Another grant's delegate cannot approve a grant: no widening its own power.
    let other = check(
        &g,
        "ai-agent:executor",
        &a,
        &current(&g),
        &Usage::new(),
        &NoRules,
        env.now_ms,
    )
    .unwrap_err();
    assert!(other.codes().contains(&"approval.floor"), "{other}");
    let person = Approver::owner("person-b", &SpaceRef::local("home-a"));
    a.decide(&person, true, &a.digest.to_string(), "", env.now_ms)
        .unwrap();
    let orders = executor::claim(&mut a, &current(&g), env.now_ms).unwrap();
    let kept = Grants::call(&env, "grant", &orders[0].subject.change).unwrap();
    assert_eq!(kept["id"], "grant-1");
    assert_eq!(kept["rules"]["hold"], json!("15m"));
}

#[test]
fn a_delegate_approves_within_limits_and_it_runs_after_the_hold() {
    let env = Env::test();
    let mut g = grant();
    let now = current(&g);
    let mut a = executor::file(&env, &run(8), &now).unwrap();
    let approver = check(
        &g,
        "ai-agent:executor",
        &a,
        &now,
        &Usage::new(),
        &NoRules,
        env.now_ms,
    )
    .unwrap();
    assert_eq!(approver.via, Via::Grant("grant-1".into()));
    assert_eq!(approver.hold_ms, Some(HOLD));
    a.decide(
        &approver,
        true,
        &a.digest.to_string(),
        "within the day's budget",
        env.now_ms,
    )
    .unwrap();
    assert_eq!(a.state, State::Approved);
    take(&mut g, &a.id, env.now_ms).unwrap();
    assert_eq!((g.uses_left, g.used_ms.len()), (1, 1));
    let later = env.now_ms + HOLD;
    assert_eq!(
        executor::claim(&mut a.clone(), &current(&g), env.now_ms)
            .unwrap_err()
            .codes(),
        ["approvals.held"]
    );
    recheck(
        &g,
        "ai-agent:executor",
        &a,
        &current(&g),
        &Usage::new(),
        later,
    )
    .unwrap();
    executor::claim(&mut a, &current(&g), later).unwrap();
    assert_eq!(a.state, State::Executed);
    let used = spend(&g, &a, Usage::new());
    assert_eq!(used.get("spend_usd"), Some(&8.0));

    // Over the day's limit: 8 today already, 15 more is 23 > 20.
    let over = executor::file(&env, &run(15), &current(&g)).unwrap();
    let refused = check(
        &g,
        "ai-agent:executor",
        &over,
        &current(&g),
        &used,
        &NoRules,
        later,
    )
    .unwrap_err();
    assert_eq!(refused.codes(), ["approval.grant"]);
    assert_eq!(refused.iter().next().unwrap().data["why"], "limit");
}

#[test]
fn revoked_mid_hold_it_never_runs() {
    let env = Env::test();
    let mut g = grant();
    let mut a: Approval = executor::file(&env, &run(5), &current(&g)).unwrap();
    let approver = check(
        &g,
        "ai-agent:executor",
        &a,
        &current(&g),
        &Usage::new(),
        &NoRules,
        env.now_ms,
    )
    .unwrap();
    a.decide(&approver, true, &a.digest.to_string(), "cheap", env.now_ms)
        .unwrap();
    take(&mut g, &a.id, env.now_ms).unwrap();
    assert!(
        revoke(&mut g, "ai-agent:executor", env.now_ms).is_err(),
        "only the person"
    );
    revoke(&mut g, "person-b", env.now_ms + 60_000).unwrap();
    let later = env.now_ms + HOLD;
    assert_eq!(
        recheck(
            &g,
            "ai-agent:executor",
            &a,
            &current(&g),
            &Usage::new(),
            later
        )
        .unwrap_err()
        .codes(),
        ["approval.revoked"]
    );
    assert_eq!(
        executor::claim(&mut a, &current(&g), later)
            .unwrap_err()
            .codes(),
        ["approval.revoked"]
    );
    assert_eq!(a.state, State::Denied);
}

#[test]
fn agents_check_each_other() {
    let env = Env::test();
    let g = grant();
    let mut own = run(5);
    own.proposer = "ai-agent:executor".into();
    let a = executor::file(&env, &own, &current(&g)).unwrap();
    let refused = check(
        &g,
        "ai-agent:executor",
        &a,
        &current(&g),
        &Usage::new(),
        &NoRules,
        env.now_ms,
    )
    .unwrap_err();
    let whys: Vec<_> = refused.iter().map(|p| p.data["why"].clone()).collect();
    assert_eq!(whys, [json!("self_approve"), json!("proposer")]);
}
