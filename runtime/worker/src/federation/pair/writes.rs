//! A capability write on a headless space, approved over federation (plan.md F0, F1): home-b
//! has no page and names home-a's owner as its one approver; a `buckets.hydrate` start proposed
//! there is filed for them, approved on home-a's console with their passkey, and queued once.
//! A plan's ceremony taken for a write, a stale digest, a seen `jti` and an expired assertion
//! run nothing; an approval is judged when it was decided, not when it arrives.

use pigeon_approvals::State;
use pigeon_buckets_hydrate::{DestSpec, JobSpec, SourceSpec};
use pigeon_kit::change::Subject;
use pigeon_runtime_transport::console::{WRITE_PATH, WriteSubmission};

use super::*;
use crate::console::writes::{RUNS, import_start::Queued, run_key};

/// A start of run `run` into home-b, with a budget.
pub(super) fn job(run: &str) -> JobSpec {
    JobSpec {
        run: run.into(),
        space: "home-b".into(),
        source: serde_json::from_value::<SourceSpec>(json!({
            "kind": "s3",
            "account": "backblaze:home-b",
            "endpoint": "https://s3.us-west-004.example.test",
            "region": "us-west-004",
            "bucket": "photos-b",
            "prefix": "",
        }))
        .unwrap(),
        dest: DestSpec {
            endpoint: "https://00000000000000000000000000000001.r2.cloudflarestorage.com".into(),
            bucket: "home-b-data".into(),
        },
        max_minutes: Some(60),
        max_bytes: Some(1_000_000),
        ..JobSpec::default()
    }
}

/// Proposes `job`'s start on `b` with a proposer key: the proposal's id and digest.
async fn propose(b: &Console<'_, Memory, NoApi>, job: &JobSpec, seed: u8) -> (String, String) {
    let subject =
        Subject::typed(Address::new(&job.space, "buckets.hydrate", "start"), job).unwrap();
    let body = serde_json::to_vec(&WriteSubmission {
        subject,
        reason: "copy the photos".into(),
        also: Vec::new(),
    })
    .unwrap();
    let req = Req {
        method: "POST",
        path: WRITE_PATH,
        cookie: None,
        authorization: None,
        origin: None,
        body: &body,
    };
    let r = b
        .route(&Who::Proposer { id: "cli".into() }, &req, &env(seed))
        .await
        .expect("answered");
    let (status, v) = json_of(&r);
    assert_eq!(status, 200, "{v}");
    (
        v["id"].as_str().unwrap().to_owned(),
        v["digest"].as_str().unwrap().to_owned(),
    )
}

pub(super) async fn kept(state: &Memory, id: &str) -> Proposal {
    get_json::<_, Proposal>(state, &at::proposal(id))
        .await
        .unwrap()
        .unwrap()
        .0
}

pub(super) fn runs(state: &Memory) -> Vec<String> {
    state
        .objects
        .borrow()
        .keys()
        .filter(|k| k.starts_with(RUNS))
        .cloned()
        .collect()
}

/// home-a's owner's remote ceremony for `target` on home-a: begin, passkey, finish.
pub(super) async fn approve(
    a: &Console<'_, Memory, NoApi>,
    owner: &Owner,
    web: &To<'_>,
    target: &Value,
    count: u32,
) -> (u16, Value) {
    let who = Who::Owner(owner.session.clone());
    let body = serde_json::to_vec(target).unwrap();
    let begun = a
        .remote_decision(
            &who,
            &post(fed::REMOTE_BEGIN, &body),
            web,
            &env(20 + count as u8),
        )
        .await
        .expect("answered");
    let (status, options) = json_of(&begun);
    assert_eq!(status, 200, "{options}");
    let mut finish = target.clone();
    finish["assertion"] = owner.answer(&options, count);
    let body = serde_json::to_vec(&finish).unwrap();
    let done = a
        .remote_decision(
            &who,
            &post(fed::REMOTE_FINISH, &body),
            web,
            &env(40 + count as u8),
        )
        .await
        .expect("answered");
    json_of(&done)
}

pub(super) fn target(id: &str, digest: &str, kind: &str) -> Value {
    json!({"platform": "home-b.example.test", "space": "home-b", "id": id, "digest": digest, "kind": kind})
}

/// An approval assertion home-a signs for proposal `id` with `digest`, issued at `iat_ms`.
fn assertion(id: &str, digest: &str, iat_ms: i64, seed: u8) -> Vec<u8> {
    let decision = approval::Decision {
        person: "owner".into(),
        space: "home-a".into(),
        target: "home-b".into(),
        approval: id.into(),
        digest: digest.into(),
        approve: true,
        passkey: true,
    };
    let at = Env {
        now_ms: iat_ms,
        entropy: [seed; 32],
    };
    let claims = approval::Claims::new(
        &at,
        "https://home-a.example.test",
        "https://home-b.example.test",
        &decision,
    );
    let kid = pigeon_spaces::trust::key_id(&public(&SECRET_A));
    let signed = approval::sign(&SECRET_A, &kid, &claims).unwrap();
    serde_json::to_vec(&fed::Approve { assertion: signed }).unwrap()
}

/// `body` posted to home-b's approval endpoint at `now_ms`.
async fn arrive(b: &Console<'_, Memory, NoApi>, body: &[u8], now_ms: i64) -> Option<Federated> {
    let req = Req {
        method: "POST",
        path: fed::APPROVE,
        cookie: None,
        authorization: None,
        origin: None,
        body,
    };
    b.federation(
        &req,
        &Env {
            now_ms,
            entropy: [77; 32],
        },
    )
    .await
}

#[test]
fn a_start_proposed_on_a_headless_space_is_approved_on_its_approver_s_console_and_queued_once() {
    pollster::block_on(async {
        let a_state = Memory::default();
        let a_cfg = home_a();
        let b_cfg = home_b(APPROVER);
        assert!(b_cfg.headless());
        let (b_state, b_audit) = (Memory::default(), Memory::default());
        *a_state.now_ms.borrow_mut() = NOW;
        *b_state.now_ms.borrow_mut() = NOW;
        let owner = Owner::enrol(&a_state).await;
        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let mut b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        b.audit = Some(&b_audit);
        let web = To::new(&b);

        // F0: filed for home-a's owner, standing in for home-b's, who has no passkey here.
        let (id, digest) = propose(&b, &job("r1"), 1).await;
        let p = kept(&b_state, &id).await;
        let w = p.write.as_ref().unwrap();
        assert_eq!(
            w.approvers.parties(),
            [pigeon_policy::Party::parse("owner:home-a@home-a.example.test").unwrap()]
        );
        assert_eq!(digest, w.digest.to_string());

        // home-a's console shows it as a write, with its card's lines.
        let reads = a.peer_reads(&web, &env(1)).await;
        assert!(reads[0].errors.is_empty(), "{:?}", reads[0].errors);
        let shared = &reads[0].proposals.as_ref().unwrap()[0];
        assert_eq!(shared.write.as_deref(), Some("buckets.hydrate.start"));
        assert_eq!(shared.kind(), fed::RemoteKind::Write);
        assert_eq!(shared.lines, p.lines);
        assert!(
            shared.lines.iter().any(|l| l.contains("max_bytes")),
            "{:?}",
            shared.lines
        );
        assert!(
            shared.lines.iter().any(|l| l.contains("home-a")),
            "{:?}",
            shared.lines
        );

        // A plan's ceremony is not a write's: the passkey's answer for one is refused for the
        // other, and nothing is sent.
        let who = Who::Owner(owner.session.clone());
        let as_plan = serde_json::to_vec(&target(&id, &digest, "plan")).unwrap();
        let begun = a
            .remote_decision(&who, &post(fed::REMOTE_BEGIN, &as_plan), &web, &env(2))
            .await
            .unwrap();
        let mut finish = target(&id, &digest, "write");
        finish["assertion"] = owner.answer(&json_of(&begun).1, 1);
        let body = serde_json::to_vec(&finish).unwrap();
        web.calls.borrow_mut().clear();
        let r = a
            .remote_decision(&who, &post(fed::REMOTE_FINISH, &body), &web, &env(3))
            .await
            .unwrap();
        assert_eq!(json_of(&r).0, 403);
        assert!(web.calls.borrow().is_empty());
        assert_eq!(kept(&b_state, &id).await.status, Status::Pending);

        // A stale digest: refused there, and says why; nothing moves.
        let (status, why) = approve(&a, &owner, &web, &target(&id, "v1:0000", "write"), 2).await;
        assert_eq!(status, 409, "{why}");
        assert!(why["error"].as_str().unwrap().contains("digest"), "{why}");
        assert_eq!(kept(&b_state, &id).await.status, Status::Pending);

        // Approved with the passkey, as a write.
        let (status, answer) = approve(&a, &owner, &web, &target(&id, &digest, "write"), 3).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["status"], "approved, queued");
        let p = kept(&b_state, &id).await;
        assert_eq!(p.status, Status::Approved);
        let w = p.write.as_ref().unwrap();
        assert_eq!(w.state, State::Approved);
        let d = &w.decisions[0];
        assert_eq!(d.by, "owner");
        assert_eq!(
            d.via,
            pigeon_approvals::Via::Remote {
                platform: "home-a.example.test".into(),
                passkey: true
            }
        );
        assert_eq!(b.take_queued(), vec![id.clone()]);

        // The signed approval sent again: seen once, refused as a name never given.
        let replay = web.decided.borrow().clone();
        assert!(matches!(
            arrive(&b, &replay, NOW).await,
            Some(Federated::Refused(_))
        ));

        // Run: claimed and queued for the Importer once; a second run takes nothing.
        put_json(
            &b_state,
            crate::keys::LOCK,
            &pigeon_cloud_tokens::proposal::Lock::default(),
        )
        .await
        .unwrap();
        let ran = b.run_approved(&env(60), &id).await.unwrap().expect("ran");
        assert_eq!(ran.status, pigeon_cloud_tokens::Status::Applied, "{ran:?}");
        assert_eq!(runs(&b_state), vec![run_key("r1")]);
        let (q, _) = get_json::<_, Queued>(&b_state, &run_key("r1"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(q.approved_by, "owner");
        assert_eq!(q.budget.bytes, Some(1_000_000));
        assert!(b.run_approved(&env(61), &id).await.unwrap().is_none());
        assert_eq!(runs(&b_state).len(), 1);
        let p = kept(&b_state, &id).await;
        assert_eq!(p.status, Status::Applied);
        assert_eq!(p.write.unwrap().state, State::Executed);
    });
}

#[test]
fn a_write_approval_is_judged_when_it_was_decided_not_when_it_arrives() {
    pollster::block_on(async {
        let b_cfg = home_b(APPROVER);
        let b_state = Memory::default();
        *b_state.now_ms.borrow_mut() = NOW;
        let b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        let (early, early_digest) = propose(&b, &job("r1"), 1).await;
        let (late, late_digest) = propose(&b, &job("r2"), 2).await;
        let expires = kept(&b_state, &early).await.expires_ms;
        assert_eq!(expires, kept(&b_state, &late).await.expires_ms);
        let now = expires + 60_000;
        *b_state.now_ms.borrow_mut() = now;

        // Decided ten seconds after it expired: refused, though the assertion is in time.
        let after = assertion(&late, &late_digest, expires + 10_000, 1);
        match arrive(&b, &after, now).await {
            Some(Federated::Answer(r)) => {
                let (status, why) = json_of(&r);
                assert_eq!(status, 409, "{why}");
                assert!(why["error"].as_str().unwrap().contains("no longer waits"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(kept(&b_state, &late).await.status, Status::Pending);

        // Decided ten seconds before it expired, arriving a minute after: approved, and the
        // executor takes it as one approved here.
        let before = assertion(&early, &early_digest, expires - 10_000, 2);
        match arrive(&b, &before, now).await {
            Some(Federated::Answer(r)) => assert_eq!(json_of(&r).0, 200, "{r:?}"),
            other => panic!("{other:?}"),
        }
        let p = kept(&b_state, &early).await;
        assert_eq!(p.status, Status::Approved);
        assert_eq!(p.approval.as_ref().unwrap().at_ms, expires - 10_000);
        put_json(
            &b_state,
            crate::keys::LOCK,
            &pigeon_cloud_tokens::proposal::Lock::default(),
        )
        .await
        .unwrap();
        let ran = b
            .run_approved(
                &Env {
                    now_ms: now,
                    entropy: [9; 32],
                },
                &early,
            )
            .await
            .unwrap()
            .expect("ran");
        assert_eq!(ran.status, pigeon_cloud_tokens::Status::Applied, "{ran:?}");
        assert_eq!(runs(&b_state), vec![run_key("r1")]);

        // The cron keeps a proposal waiting while an approval for it could be in flight, and
        // then marks it expired.
        b.clear(now).await.unwrap();
        assert_eq!(kept(&b_state, &late).await.status, Status::Pending);
        b.clear(expires + IN_FLIGHT_MS).await.unwrap();
        assert_eq!(kept(&b_state, &late).await.status, Status::Expired);
    });
}

#[test]
fn an_expired_or_forged_ahead_write_approval_runs_nothing() {
    pollster::block_on(async {
        let b_cfg = home_b(APPROVER);
        let b_state = Memory::default();
        *b_state.now_ms.borrow_mut() = NOW;
        let b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        let (id, digest) = propose(&b, &job("r1"), 1).await;

        // Its time past: refused as a name never given.
        let old = assertion(&id, &digest, NOW - (MAX_LIFETIME_S + 1) * 1000, 1);
        assert!(matches!(
            arrive(&b, &old, NOW).await,
            Some(Federated::Refused(_))
        ));
        // Issued ahead, beyond the skew allowed: refused, so it never widens when it is
        // judged.
        let ahead = assertion(&id, &digest, NOW + (SKEW_S + 60) * 1000, 2);
        assert!(matches!(
            arrive(&b, &ahead, NOW).await,
            Some(Federated::Refused(_))
        ));
        let p = kept(&b_state, &id).await;
        assert_eq!(p.status, Status::Pending);
        assert_eq!(p.write.unwrap().state, State::Proposed);
        assert!(b.take_queued().is_empty());
        assert!(runs(&b_state).is_empty());

        // The same assertion, in time, approves it once; sent again, it is seen.
        let good = assertion(&id, &digest, NOW, 3);
        assert!(matches!(
            arrive(&b, &good, NOW).await,
            Some(Federated::Answer(_))
        ));
        assert!(matches!(
            arrive(&b, &good, NOW).await,
            Some(Federated::Refused(_))
        ));
        assert_eq!(b.take_queued(), vec![id]);
    });
}

#[test]
fn a_space_with_a_page_files_a_write_for_its_owner_as_before_and_refuses_it_remotely() {
    pollster::block_on(async {
        // home-b with a page, naming home-a's owner as an approver of its plans.
        let b_cfg = config_with(
            "home-b",
            &record("home-b", "home-a", &public(&SECRET_A), SHARE_KEYS),
            Some(FORWARD),
            APPROVER,
        );
        assert!(!b_cfg.headless());
        let b_state = Memory::default();
        *b_state.now_ms.borrow_mut() = NOW;
        let b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        let (id, digest) = propose(&b, &job("r1"), 1).await;
        let w = kept(&b_state, &id).await.write.unwrap();
        assert_eq!(
            w.approvers.parties(),
            [pigeon_policy::Party::parse("owner:home-b").unwrap()]
        );
        // home-a's owner holds no slot of it: not approved.
        match arrive(&b, &assertion(&id, &digest, NOW, 1), NOW).await {
            Some(Federated::Answer(r)) => {
                let (status, why) = json_of(&r);
                assert_eq!(status, 409, "{why}");
                assert!(
                    why["error"].as_str().unwrap().contains("not approved"),
                    "{why}"
                );
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(kept(&b_state, &id).await.status, Status::Pending);
        assert!(b.take_queued().is_empty());
    });
}
