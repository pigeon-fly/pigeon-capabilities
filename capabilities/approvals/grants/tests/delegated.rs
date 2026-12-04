//! A delegate approves under a grant, end to end through the record, and uses are taken.

use pigeon_approvals::executor::{self, Current, Declared};
use pigeon_approvals::{Proposal, State, Via};
use pigeon_approvals_grants::{Grant, NoRules, Usage, check, revoke, spend, take};
use pigeon_kit::declare::Effect;
use pigeon_kit::{Address, Env, Subject, write};
use serde_json::json;

fn grant() -> Grant {
    serde_json::from_value(json!({
        "id": "grant-1", "person": "person-b", "space": "home-a", "delegate": "ai-agent:executor",
        "created_ms": Env::test().now_ms, "expires_ms": Env::test().now_ms + 86_400_000,
        "uses_left": 1,
        "allow": [{"address": "models.*", "limits": {"spend_usd": {"max": 20, "per_day": true}}}]
    }))
    .expect("a grant")
}

#[test]
fn a_delegate_fills_the_persons_slot_once() {
    let env = Env::test();
    let current = Current {
        policy: pigeon_policy::DEFAULT.into(),
        writes: vec![Declared::new(
            "models",
            write("run")
                .effects(&[Effect::Spend])
                .delegable(&["spend_usd"]),
        )],
        observed: vec![],
        grants: vec![pigeon_approvals::GrantNow {
            id: "grant-1".into(),
            expires_ms: Env::test().now_ms + 86_400_000,
            revoked_ms: None,
        }],
    };
    let proposal = Proposal {
        subjects: vec![Subject::new(
            Address::new("home-a", "models", "run"),
            json!({"model": "example", "spend_usd": 8}),
        )],
        proposer: "ai-agent:planner".into(),
        reason: "summarise the inbox".into(),
        lifetime: Default::default(),
        after: None,
    };
    let mut a = executor::file(&env, &proposal, &current).unwrap();
    let mut g = grant();
    let approver = check(
        &g,
        "ai-agent:executor",
        &a,
        &current,
        &Usage::new(),
        &NoRules,
        env.now_ms,
    )
    .unwrap();
    assert_eq!(approver.via, Via::Grant("grant-1".into()));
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
    assert_eq!(g.uses_left, 0);
    let used = spend(&g, &a, Usage::new());
    assert_eq!(used.get("spend_usd"), Some(&8.0));
    let again = check(
        &g,
        "ai-agent:executor",
        &a,
        &current,
        &used,
        &NoRules,
        env.now_ms,
    );
    assert_eq!(again.unwrap_err().codes(), ["approval.grant"], "used up");
    revoke(&mut g, "person-b", env.now_ms);
    assert!(g.revoked_ms.is_some());
    executor::claim(&mut a, &current, env.now_ms + 900_000).unwrap();
    assert_eq!(a.state, State::Executed);
}
