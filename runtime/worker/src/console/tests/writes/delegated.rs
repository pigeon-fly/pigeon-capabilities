//! Delegated starts (plan.md B7), on the console's fakes: the owner makes a grant with the
//! passkey naming two proposer keys, a planner and an executor; the planner proposes a
//! `buckets.hydrate` start, the executor approves it under the grant, it is held, and after
//! the hold the executor's alarm dispatches it once. Stopped in its hold, or under a revoked or
//! expired grant, it never runs; the grant's rules, limits, uses and expiry are enforced;
//! making or widening a grant takes the passkey, revoking only the session.

use super::*;
use crate::console::grants::{
    GRANT_BEGIN, GRANT_FINISH, GRANT_REVOKE, GRANTS, Kept, PROPOSAL_STOP, approve_delegated_path,
    grant_key,
};
use crate::console::writes::RunBudget;

const GB: u64 = 1_000_000_000;
const HOLD_MS: i64 = 15 * 60_000;

/// The world of one test: rough-pear's console carrying `buckets.hydrate`, its owner with a
/// passkey, and an audit bucket.
struct World {
    cfg: Config,
    site: Memory,
    mail: Memory,
    api: Api,
    audit: Memory,
    owner: Owner,
    count: std::cell::Cell<u32>,
}

impl World {
    fn new() -> World {
        let site = Memory::default();
        let owner = Owner::enrol(&site);
        World {
            cfg: import_config(),
            site,
            mail: Memory::default(),
            api: Api::default(),
            audit: Memory::default(),
            owner,
            count: std::cell::Cell::new(0),
        }
    }

    fn console(&self) -> Console<'_, Memory, Api> {
        Console {
            audit: Some(&self.audit),
            ..Console::new(&self.cfg, &self.site, &self.mail, &self.api)
        }
    }

    /// The owner, signed in, posts `body` to `path` at `env`.
    fn owner_post(&self, path: &str, body: Value, env: &Env) -> (u16, Value) {
        let bytes = body.to_string().into_bytes();
        json_of(block(self.console().route(
            &Who::Owner(owner_session()),
            &post(&self.cfg, path, &bytes),
            env,
        )))
    }

    /// Proposer key `key` posts `body` to `path` at `env`.
    fn key_post(&self, key: &str, path: &str, body: Value, env: &Env) -> (u16, Value) {
        let bytes = body.to_string().into_bytes();
        json_of(block(self.console().route(
            &Who::Proposer { id: key.into() },
            &proposer_post(path, &bytes),
            env,
        )))
    }

    /// A proposer key, made by the owner: its id.
    fn key(&self, label: &str, n: u8) -> String {
        let (status, made) = self.owner_post(
            "/_pigeon/console/proposers",
            json!({ "label": label }),
            &Env {
                now_ms: NOW,
                entropy: [n; 32],
            },
        );
        assert_eq!(status, 200, "{made}");
        made["id"].as_str().unwrap().to_owned()
    }

    /// The owner makes (or renews, or widens) `grant` naming `keys`, with the passkey.
    fn grant(&self, grant: Value, keys: Value, env: &Env) -> (u16, Value) {
        let (status, begun) =
            self.owner_post(GRANT_BEGIN, json!({"grant": grant, "keys": keys}), env);
        if status != 200 {
            return (status, begun);
        }
        self.count.set(self.count.get() + 1);
        let assertion = self.owner.answer(&begun["options"], self.count.get());
        self.owner_post(
            GRANT_FINISH,
            json!({"grant": begun["grant"], "keys": begun["keys"], "assertion": assertion}),
            env,
        )
    }

    /// Key `key` proposes `job`'s start: the proposal's id.
    fn propose(&self, key: &str, job: &JobSpec, n: u8) -> String {
        let (status, answer) = self.key_post(
            key,
            WRITE_PATH,
            serde_json::to_value(WriteSubmission {
                subject: start(job),
                reason: "copy the photos".into(),
                also: Vec::new(),
            })
            .unwrap(),
            &Env {
                now_ms: NOW,
                entropy: [n; 32],
            },
        );
        assert_eq!(status, 200, "{answer}");
        answer["id"].as_str().unwrap().to_owned()
    }

    /// Key `key` approves proposal `id` under `grant` at `env`.
    fn approve(&self, key: &str, id: &str, grant: &str, env: &Env) -> (u16, Value) {
        self.key_post(
            key,
            &approve_delegated_path(id),
            json!({"grant": grant, "reason": "within today's 10 GB"}),
            env,
        )
    }

    fn kept_grant(&self, id: &str) -> Kept {
        block(get_json::<_, Kept>(&self.site, &grant_key(id)))
            .unwrap()
            .unwrap()
            .0
    }

    fn audited(&self) -> Vec<Value> {
        self.audit
            .objects
            .borrow()
            .values()
            .map(|(b, ..)| serde_json::from_slice(b).unwrap())
            .collect()
    }
}

/// A job of `bytes` budget for run `run`.
fn sized(run: &str, bytes: u64) -> JobSpec {
    JobSpec {
        max_bytes: Some(bytes),
        ..job(run)
    }
}

/// grant-1: the executor approves starts from `photos-a`, within 10 GB a day and two hours a
/// run, three times in a day, proposed by the planner; held 15 minutes.
fn grant_one() -> Value {
    json!({
        "id": "grant-1", "person": "owner", "space": "rough-pear",
        "delegate": "ai-agent:executor",
        "allow": [{
            "address": "buckets.hydrate.start",
            "limits": {
                "source.bucket": {"equals": "photos-a"},
                "max_bytes": {"max": "10 GB", "per_day": true},
                "max_minutes": {"max": 120},
            },
        }],
        "created_ms": 0, "expires_ms": NOW + 86_400_000, "uses_left": 3,
        "rules": {"proposers": ["ai-agent:planner"]},
    })
}

/// The world with grant-1 made, and the planner's and the executor's keys.
fn granted() -> (World, String, String) {
    let w = World::new();
    let planner = w.key("planner", 1);
    let executor = w.key("executor", 2);
    let (status, made) = w.grant(
        grant_one(),
        json!({ &planner: "ai-agent:planner", &executor: "ai-agent:executor" }),
        &env(),
    );
    assert_eq!(status, 200, "{made}");
    (w, planner, executor)
}

#[test]
fn a_planner_proposes_an_executor_approves_and_after_the_hold_it_runs_once() {
    let (w, planner, executor) = granted();
    let console = w.console();
    assert!(
        w.kept_grant("grant-1").binding.starts_with("v1:"),
        "bound to the passkey"
    );

    // The planner's key proposes as the planner.
    let id = w.propose(&planner, &sized("run-1", 4 * GB), 30);
    let p = kept(&w.site, &id);
    assert_eq!(p.by, "ai-agent:planner");
    assert_eq!(p.write.as_ref().unwrap().proposer, "ai-agent:planner");

    // The executor approves it for the owner: held for 15 minutes, a use taken.
    let (status, answer) = w.approve(&executor, &id, "grant-1", &env());
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["by"], "ai-agent:executor");
    assert_eq!(answer["held_until_ms"], NOW + HOLD_MS);
    let p = kept(&w.site, &id);
    assert_eq!(p.status, Status::Approved);
    assert!(p.approval.is_none(), "no passkey approved it");
    let a = p.write.clone().unwrap();
    assert!(a.is_held(NOW + 60_000));
    assert_eq!(w.kept_grant("grant-1").grant.uses_left, 2);

    // It shows as held: the status, the page and the next wake.
    let mut req = post(&w.cfg, STATUS, b"");
    req.method = "GET";
    let (_, st) = json_of(block(console.route(
        &Who::Proposer {
            id: planner.clone(),
        },
        &req,
        &at_min(1),
    )));
    assert_eq!(st["proposals"][0]["word"], "held");
    assert_eq!(
        st["proposals"][0]["held"]["words"],
        "approved for you by ai-agent:executor under grant grant-1; runs in 14 min"
    );
    assert_eq!(st["grants"][0]["uses_left"], 2);
    assert!(
        st["features"]
            .as_array()
            .unwrap()
            .contains(&json!("delegated"))
    );
    let page = match block(console.route(
        &Who::Owner(owner_session()),
        &owner_get(&w.cfg, w.cfg.page.as_deref().unwrap(), ""),
        &at_min(1),
    )) {
        Some(Reply::Html { body, .. }) => body,
        other => panic!("not the page: {other:?}"),
    };
    assert!(
        page.contains("Approved for you by ai-agent:executor under grant grant-1"),
        "{page}"
    );
    assert!(page.contains(&format!("data-stop=\"{id}\"")));
    assert_eq!(block(console.next_wake(NOW + 60_000)), Some(NOW + HOLD_MS));

    // The executor's alarm during the hold: nothing runs, it waits.
    let said = block(console.alarm(&at_min(1), std::slice::from_ref(&id)));
    assert!(runs(&w.site).is_empty(), "{said:?}");
    assert_eq!(kept(&w.site, &id).status, Status::Approved);

    // After the hold: checked again and handed on, once, with the grant's budget.
    let said = block(console.alarm(&at_min(16), &[]));
    assert!(
        said.iter().any(|l| l == &format!("proposal {id}: Applied")),
        "{said:?}"
    );
    assert_eq!(runs(&w.site), vec![run_key("run-1")]);
    let (q, _) = block(get_json::<_, Queued>(&w.site, &run_key("run-1")))
        .unwrap()
        .unwrap();
    assert_eq!(q.approved_by, "ai-agent:executor");
    assert_eq!(q.budget.bytes, Some(4 * GB));
    assert_eq!(q.budget.minutes, Some(60));
    let p = kept(&w.site, &id);
    assert_eq!(p.status, Status::Applied);
    assert_eq!(
        p.write.as_ref().unwrap().state,
        pigeon_approvals::State::Executed
    );
    assert_eq!(block(console.next_wake(NOW + 16 * 60_000)), None);
    block(console.alarm(&at_min(17), std::slice::from_ref(&id)));
    assert_eq!(runs(&w.site), vec![run_key("run-1")]);

    // On the record: the grant made, decided for you under it and held, ran.
    let records = w.audited();
    let line = |kind: &str, has: &str| {
        records
            .iter()
            .any(|r| r["kind"] == kind && r["line"].as_str().unwrap().contains(has))
    };
    assert!(line("decision", "owner made grant grant-1"), "{records:?}");
    assert!(
        line(
            "decision",
            "ai-agent:executor approved rough-pear:buckets.hydrate.start for you, under grant grant-1"
        ),
        "{records:?}"
    );
    assert!(
        line("run", "decided for you under grant grant-1"),
        "{records:?}"
    );
}

#[test]
fn the_owner_stops_one_in_its_hold_and_it_never_runs() {
    let (w, planner, executor) = granted();
    let console = w.console();
    let id = w.propose(&planner, &sized("run-1", GB), 30);
    let (status, answer) = w.approve(&executor, &id, "grant-1", &env());
    assert_eq!(status, 200, "{answer}");

    // Signed in is enough: no passkey.
    let (status, answer) = w.owner_post(
        PROPOSAL_STOP,
        json!({"id": id, "reason": "not tonight"}),
        &at_min(5),
    );
    assert_eq!(status, 200, "{answer}");
    let p = kept(&w.site, &id);
    assert_eq!(p.status, Status::Rejected);
    let a = p.write.unwrap();
    assert_eq!(a.state, pigeon_approvals::State::Denied);
    assert_eq!(
        a.decisions.last().unwrap().via,
        pigeon_approvals::Via::Session
    );

    // Nothing runs, then or after the hold; stopping again is refused.
    block(console.alarm(&at_min(16), std::slice::from_ref(&id)));
    assert!(runs(&w.site).is_empty());
    let (status, _) = w.owner_post(PROPOSAL_STOP, json!({"id": id}), &at_min(6));
    assert_eq!(status, 409);
    // A proposer key cannot stop it.
    let body = json!({"id": id}).to_string().into_bytes();
    assert!(
        block(console.route(
            &Who::Proposer { id: planner },
            &proposer_post(PROPOSAL_STOP, &body),
            &env()
        ))
        .is_none()
    );
    assert!(
        w.audited().iter().any(|r| r["kind"] == "stopped"
            && r["line"]
                .as_str()
                .unwrap()
                .contains("during its hold, before it ran: not tonight")),
        "{:?}",
        w.audited()
    );
}

#[test]
fn a_revoked_or_expired_grant_runs_nothing() {
    let (w, planner, executor) = granted();
    let console = w.console();

    // Revoked in the hold, from the console, signed in: ended at once.
    let first = w.propose(&planner, &sized("run-1", GB), 30);
    assert_eq!(w.approve(&executor, &first, "grant-1", &env()).0, 200);
    let (status, answer) = w.owner_post(GRANT_REVOKE, json!({"id": "grant-1"}), &at_min(2));
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["ended"], json!([first]));
    let p = kept(&w.site, &first);
    assert_eq!(p.status, Status::Refused);
    assert_eq!(
        p.write.unwrap().ended.unwrap().code.to_string(),
        "approval.revoked"
    );
    assert!(w.kept_grant("grant-1").grant.revoked_ms.is_some());
    // Revoking again changes nothing; approving under it is refused.
    assert_eq!(
        w.owner_post(GRANT_REVOKE, json!({"id": "grant-1"}), &at_min(3))
            .0,
        200
    );
    let second = w.propose(&planner, &sized("run-2", GB), 31);
    let (status, answer) = w.approve(&executor, &second, "grant-1", &at_min(3));
    assert_eq!(status, 403, "{answer}");
    // Once revoked, the keys act as themselves again.
    let p = kept(&w.site, &second);
    assert_eq!(p.by, planner);
    block(console.alarm(&at_min(20), &[first.clone(), second.clone()]));
    assert!(runs(&w.site).is_empty());
    let records = w.audited();
    assert!(records.iter().any(|r| r["kind"] == "revoked"));
    assert!(
        records.iter().any(|r| r["kind"] == "ended"
            && r["codes"] == json!(["approval.revoked"])
            && r["grant"] == "grant-1"),
        "{records:?}"
    );
    // A grant revoked is never made again under its id.
    let (status, answer) = w.grant(
        grant_one(),
        json!({ &executor: "ai-agent:executor" }),
        &at_min(4),
    );
    assert_eq!(status, 409, "{answer}");

    // Revoked where the console did not see it end anything (a revoke the executor finds):
    // the claim refuses it.
    let (w, planner, executor) = granted();
    let console = w.console();
    let id = w.propose(&planner, &sized("run-3", GB), 30);
    assert_eq!(w.approve(&executor, &id, "grant-1", &env()).0, 200);
    block(update(&w.site, &grant_key("grant-1"), |k: &mut Kept| {
        k.grant.revoked_ms = Some(NOW + 60_000);
        Ok(true)
    }))
    .unwrap();
    block(console.alarm(&at_min(16), std::slice::from_ref(&id)));
    let p = kept(&w.site, &id);
    assert_eq!(p.status, Status::Refused);
    assert!(
        p.outcome
            .unwrap()
            .reason
            .unwrap()
            .contains("approval.revoked"),
        "refused as revoked"
    );
    assert!(runs(&w.site).is_empty());

    // Expired during the hold: refused when it would run.
    let w = World::new();
    let planner = w.key("planner", 1);
    let executor = w.key("executor", 2);
    let mut short = grant_one();
    short["expires_ms"] = json!(NOW + 10 * 60_000);
    let keys = json!({ &planner: "ai-agent:planner", &executor: "ai-agent:executor" });
    assert_eq!(w.grant(short, keys, &env()).0, 200);
    let id = w.propose(&planner, &sized("run-4", GB), 30);
    assert_eq!(w.approve(&executor, &id, "grant-1", &env()).0, 200);
    block(w.console().alarm(&at_min(16), std::slice::from_ref(&id)));
    let p = kept(&w.site, &id);
    assert_eq!(p.status, Status::Refused);
    assert!(p.outcome.unwrap().reason.unwrap().contains("expired"));
    assert!(runs(&w.site).is_empty());
}

#[test]
fn self_approval_rules_limits_uses_and_expiry_are_enforced() {
    let (w, planner, executor) = granted();
    let refused = |key: &str, id: &str, env: &Env, why: &str| {
        let (status, answer) = w.approve(key, id, "grant-1", env);
        assert_eq!(status, 403, "{answer}");
        let e = answer["error"].as_str().unwrap();
        assert!(e.contains(why), "{why}: {e}");
        assert_eq!(kept(&w.site, id).status, Status::Pending, "still waits");
    };

    // The executor's own proposal: no self-approval.
    let own = w.propose(&executor, &sized("run-own", GB), 30);
    assert_eq!(kept(&w.site, &own).by, "ai-agent:executor");
    refused(&executor, &own, &env(), "itself");
    // The planner is not the grant's delegate.
    let id = w.propose(&planner, &sized("run-1", GB), 31);
    refused(&planner, &id, &env(), "not grant grant-1's delegate");
    // Outside its limits: another bucket, no byte budget, over the day's 10 GB.
    let mut other = sized("run-2", GB);
    if let SourceSpec::S3(s) = &mut other.source {
        s.bucket = "photos-b".into();
    }
    let other = w.propose(&planner, &other, 32);
    refused(&executor, &other, &env(), "not the granted value");
    let unbounded = w.propose(&planner, &job("run-3"), 33);
    refused(&executor, &unbounded, &env(), "not set to a number");
    let six = w.propose(&planner, &sized("run-4", 6 * GB), 34);
    assert_eq!(w.approve(&executor, &six, "grant-1", &env()).0, 200);
    let again = w.propose(&planner, &sized("run-5", 6 * GB), 35);
    refused(&executor, &again, &env(), "today");
    // Within what is left of the day, until its uses are gone (three, one taken).
    let a = w.propose(&planner, &sized("run-6", 2 * GB), 36);
    assert_eq!(w.approve(&executor, &a, "grant-1", &env()).0, 200);
    let b = w.propose(&planner, &sized("run-7", GB), 37);
    assert_eq!(w.approve(&executor, &b, "grant-1", &env()).0, 200);
    let c = w.propose(&planner, &sized("run-8", GB), 38);
    refused(&executor, &c, &env(), "used up");
    assert_eq!(w.kept_grant("grant-1").grant.uses_left, 0);

    // Expired: a day later, refused.
    let w2 = World::new();
    let planner = w2.key("planner", 1);
    let executor = w2.key("executor", 2);
    let keys = json!({ &planner: "ai-agent:planner", &executor: "ai-agent:executor" });
    let mut short = grant_one();
    short["expires_ms"] = json!(NOW + 60 * 60_000);
    assert_eq!(w2.grant(short, keys, &env()).0, 200);
    let id = w2.propose(&planner, &sized("run-1", GB), 30);
    let (status, answer) = w2.approve(&executor, &id, "grant-1", &at_min(61));
    assert_eq!(status, 403, "{answer}");
    assert!(answer["error"].as_str().unwrap().contains("expired"));
}

#[test]
fn making_or_widening_a_grant_takes_the_passkey_and_revoking_the_session() {
    let w = World::new();
    let console = w.console();
    let planner = w.key("planner", 1);
    let executor = w.key("executor", 2);
    let keys = json!({ &planner: "ai-agent:planner", &executor: "ai-agent:executor" });

    // A proposer key cannot make one.
    let body = json!({"grant": grant_one(), "keys": keys})
        .to_string()
        .into_bytes();
    for path in [GRANT_BEGIN, GRANT_FINISH, GRANT_REVOKE] {
        assert!(
            block(console.route(
                &Who::Proposer {
                    id: executor.clone()
                },
                &proposer_post(path, &body),
                &env()
            ))
            .is_none(),
            "{path}"
        );
    }

    // The card: what is allowed and, apart, what never is.
    let (status, begun) = w.owner_post(
        GRANT_BEGIN,
        json!({"grant": grant_one(), "keys": keys}),
        &env(),
    );
    assert_eq!(status, 200, "{begun}");
    let lines: Vec<String> = serde_json::from_value(begun["lines"].clone()).unwrap();
    assert!(
        lines[0].contains("Let ai-agent:executor approve"),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("Never, whatever this grant says"))
    );

    // Widened behind the passkey's back: the assertion is for the grant read, not this one.
    let mut wider = begun["grant"].clone();
    wider["uses_left"] = json!(30);
    let assertion = w.owner.answer(&begun["options"], 1);
    let (status, answer) = w.owner_post(
        GRANT_FINISH,
        json!({"grant": wider, "keys": keys, "assertion": assertion}),
        &env(),
    );
    assert_eq!(status, 403, "{answer}");
    assert!(
        block(get_json::<_, Kept>(&w.site, &grant_key("grant-1")))
            .unwrap()
            .is_none()
    );
    w.count.set(1);

    // Refused as asked: too long, covering the grants, a key that is not one, no delegate key.
    let mut long = grant_one();
    long["expires_ms"] = json!(NOW + 31 * 86_400_000);
    let mut trust = grant_one();
    trust["allow"][0]["address"] = json!("approvals.*");
    for (grant, keys, why) in [
        (long, keys.clone(), "at most 30 days"),
        (trust, keys.clone(), "never covers the policy"),
        (
            grant_one(),
            json!({"0123456789ab": "ai-agent:executor"}),
            "not a live proposer key",
        ),
        (
            grant_one(),
            json!({ &planner: "ai-agent:planner" }),
            "name the proposer key",
        ),
        (
            grant_one(),
            json!({ &planner: "ai-agent:other" }),
            "neither the grant's delegate",
        ),
    ] {
        let (status, answer) = w.grant(grant, keys, &env());
        assert!(status == 422, "{why}: {answer}");
        assert!(answer["error"].as_str().unwrap().contains(why), "{answer}");
    }

    // Made, then renewed and widened with the passkey again: its uses taken kept.
    assert_eq!(w.grant(grant_one(), keys.clone(), &env()).0, 200);
    let id = w.propose(&planner, &sized("run-1", GB), 30);
    assert_eq!(w.approve(&executor, &id, "grant-1", &env()).0, 200);
    let mut widened = grant_one();
    widened["uses_left"] = json!(5);
    widened["allow"][0]["limits"]["max_bytes"]["max"] = json!("20 GB");
    let (status, answer) = w.grant(widened, keys.clone(), &at_min(1));
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["renewed"], true);
    let k = w.kept_grant("grant-1");
    assert_eq!(k.grant.uses_left, 5);
    assert_eq!(k.grant.used.len(), 1);
    assert!(k.renewed_ms.is_some());

    // Listed for the command line, never a key's hash.
    let mut req = post(&w.cfg, GRANTS, b"");
    req.method = "GET";
    let (status, listed) = json_of(block(console.route(
        &Who::Proposer {
            id: planner.clone(),
        },
        &req,
        &env(),
    )));
    assert_eq!(status, 200);
    assert_eq!(listed["grants"][0]["id"], "grant-1");
    assert_eq!(listed["grants"][0]["keys"][&executor], "ai-agent:executor");

    // Revoked with the session alone, and on the record as such.
    let (status, _) = w.owner_post(GRANT_REVOKE, json!({"id": "grant-1"}), &at_min(2));
    assert_eq!(status, 200);
    let revoked = w
        .audited()
        .into_iter()
        .find(|r| r["kind"] == "revoked")
        .unwrap();
    assert_eq!(revoked["via"], "session");
    assert_eq!(revoked["grant"], "grant-1");
    assert_eq!(
        w.owner_post(GRANT_REVOKE, json!({"id": "grant-9"}), &at_min(2))
            .0,
        404
    );
}

#[test]
fn the_digitalocean_preset_is_a_starting_point() {
    let w = World::new();
    let executor = w.key("executor", 2);
    let preset = json!({
        "preset": "digitalocean_import", "id": "do-1", "person": "owner",
        "space": "rough-pear", "delegate": "ai-agent:executor", "region": "nyc3",
        "bucket": "example-source", "account": "digitalocean:home-a",
        "keys": ["example/b.zip", "example/a.zip"], "max_bytes": "500 GB",
        "uses": 3, "expires_ms": NOW + 3_600_000,
    });
    let (status, begun) = w.owner_post(
        GRANT_BEGIN,
        json!({"grant": preset, "keys": { &executor: "ai-agent:executor" }}),
        &env(),
    );
    assert_eq!(status, 200, "{begun}");
    assert_eq!(begun["grant"]["uses_left"], 3);
    assert_eq!(
        begun["grant"]["allow"][0]["limits"]["source.endpoint"]["equals"],
        "https://nyc3.digitaloceanspaces.com"
    );
    // Over the preset's own bounds: refused before the passkey.
    let mut over = preset_over();
    over["uses"] = json!(4);
    let (status, answer) = w.owner_post(
        GRANT_BEGIN,
        json!({"grant": over, "keys": { &executor: "ai-agent:executor" }}),
        &env(),
    );
    assert_eq!(status, 422, "{answer}");
}

fn preset_over() -> Value {
    json!({
        "preset": "digitalocean_import", "id": "do-2", "person": "owner",
        "space": "rough-pear", "delegate": "ai-agent:executor", "region": "nyc3",
        "bucket": "example-source", "account": "digitalocean:home-a",
        "keys": ["example/a.zip"], "max_bytes": "500 GB", "expires_ms": NOW + 3_600_000,
    })
}

#[test]
fn a_run_s_budget_is_its_job_s_and_under_a_grant_no_more_than_the_grant_s() {
    let a: pigeon_approvals::Approval = serde_json::from_value(json!({
        "id": "apr-1", "bundle": [], "digest": format!("v1:{}", "0".repeat(64)), "approvers": [], "proposer": "p",
        "state": "approved", "created_ms": 0, "expires_ms": 1,
    }))
    .unwrap();
    // With the passkey: the job's own; a job without bytes or writes bounds none, as before.
    let b = RunBudget::of(&a, &job("run-1"), None);
    assert_eq!((b.writes, b.bytes, b.minutes), (None, None, Some(60)));
    let mut j = sized("run-1", 4 * GB);
    j.max_writes = Some(100);
    let b = RunBudget::of(&a, &j, None);
    assert_eq!(
        (b.writes, b.bytes, b.minutes),
        (Some(100), Some(4 * GB), Some(60))
    );
    // Under a grant: the smaller of the job's and the grant's.
    let mut g: pigeon_approvals_grants::Grant = serde_json::from_value(grant_one()).unwrap();
    g.allow[0].limits.insert(
        "max_writes".into(),
        serde_json::from_value(json!({"max": 50})).unwrap(),
    );
    let b = RunBudget::of(&a, &j, Some(&g));
    assert_eq!(
        (b.writes, b.bytes, b.minutes),
        (Some(50), Some(4 * GB), Some(60))
    );
    let b = RunBudget::of(&a, &job("run-1"), Some(&g));
    assert_eq!(
        (b.writes, b.bytes, b.minutes),
        (Some(50), Some(10 * GB), Some(60))
    );
}
