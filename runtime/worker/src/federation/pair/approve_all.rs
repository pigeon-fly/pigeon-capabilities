//! Approve all (0.21.1): one passkey for every proposal the page listed, this space's and a
//! trusted space's, each approved its own way or skipped with why.

use pigeon_web_console::host::approve_all::{APPROVE_ALL_BEGIN, APPROVE_ALL_FINISH, batch_key};

use super::*;

struct Two {
    a_cfg: Config,
    b_cfg: Config,
    a_state: Memory,
    b_state: Memory,
}

async fn two() -> Two {
    let a_cfg = config(
        "home-a",
        &record("home-a", "home-b", &public(&SECRET_B), ACCEPT),
        None,
    );
    let shared = record("home-b", "home-a", &public(&SECRET_A), SHARE);
    let approvers = "approvers = [\"owner:home-a@home-a.example.test\"]";
    let b_cfg = config_with("home-b", &shared, Some(FORWARD), approvers);
    let (a_state, b_state) = (Memory::default(), Memory::default());
    *a_state.now_ms.borrow_mut() = NOW;
    *b_state.now_ms.borrow_mut() = NOW;
    for id in ["00a1", "00a2", "00a3"] {
        put_json(&a_state, &at::proposal(id), &proposal(id))
            .await
            .unwrap();
    }
    put_json(&b_state, &at::proposal("00b1"), &proposal("00b1"))
        .await
        .unwrap();
    Two {
        a_cfg,
        b_cfg,
        a_state,
        b_state,
    }
}

fn ours(id: &str) -> Value {
    json!({"space": "home-a", "id": id, "digest": "d1"})
}

fn theirs(id: &str) -> Value {
    json!({"platform": "home-b.example.test", "space": "home-b", "id": id, "digest": "d1", "kind": "plan"})
}

async fn kept(state: &Memory, id: &str) -> Proposal {
    get_json::<_, Proposal>(state, &at::proposal(id))
        .await
        .unwrap()
        .unwrap()
        .0
}

#[test]
fn one_passkey_approves_every_proposal_listed_each_its_own_way() {
    pollster::block_on(async {
        let t = two().await;
        let owner = Owner::enrol(&t.a_state).await;
        let who = Who::Owner(owner.session.clone());
        let mut a = Console::new(&t.a_cfg, &t.a_state, &t.a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let b = Console::new(&t.b_cfg, &t.b_state, &t.b_state, &NoApi);
        let web = To::new(&b);
        assert!(a.peer_reads(&web, &env(1)).await[0].approver);

        // The page lists three that wait and one that is not there.
        let list = json!({"items": [ours("00a1"), theirs("00b1"), ours("00a2"), ours("00a9")]});
        let body = serde_json::to_vec(&list).unwrap();
        let begun = a
            .approve_all(&who, &post(APPROVE_ALL_BEGIN, &body), &web, &env(2))
            .await
            .expect("answered");
        let (status, begun) = json_of(&begun);
        assert_eq!(status, 200, "{begun}");
        assert_eq!(begun["count"], 3);
        assert_eq!(begun["skipped"][0]["id"], "00a9");
        assert_eq!(begun["skipped"][0]["outcome"], "skipped");
        // Nothing is approved, and nothing sent there, before the passkey.
        assert_eq!(kept(&t.a_state, "00a1").await.status, Status::Pending);
        assert!(!web.calls.borrow().iter().any(|c| c == fed::APPROVE));

        // 00a2 changes after the batch began; 00a3 was never listed.
        let mut changed = kept(&t.a_state, "00a2").await;
        changed.digest = "d2".into();
        put_json(&t.a_state, &at::proposal("00a2"), &changed)
            .await
            .unwrap();

        let batch = begun["batch"].as_str().unwrap().to_owned();
        let finish = json!({"batch": batch, "assertion": owner.answer(&begun["options"], 1)});
        let body = serde_json::to_vec(&finish).unwrap();
        let done = a
            .approve_all(&who, &post(APPROVE_ALL_FINISH, &body), &web, &env(3))
            .await
            .expect("answered");
        let (status, done) = json_of(&done);
        assert_eq!(status, 200, "{done}");
        let outcomes: Vec<(String, String)> = done["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["id"].as_str().unwrap().to_owned(),
                    r["outcome"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        let want = [
            ("00a9", "skipped"),
            ("00a1", "approved"),
            ("00b1", "approved"),
            ("00a2", "skipped"),
        ];
        assert_eq!(
            outcomes,
            want.map(|(i, o)| (i.to_owned(), o.to_owned())).to_vec(),
            "{done}"
        );

        // This space's: approved with the binding the executor checks, and queued.
        let one = kept(&t.a_state, "00a1").await;
        assert_eq!(one.status, Status::Approved);
        let approval = one.approval.clone().unwrap();
        assert_eq!(approval.credential, "cred-a");
        assert_eq!(approval.binding, a.binding("owner", &one).0);
        assert_eq!(a.take_queued(), vec!["00a1".to_owned()]);
        assert_eq!(kept(&t.a_state, "00a2").await.status, Status::Pending);
        assert_eq!(kept(&t.a_state, "00a3").await.status, Status::Pending);

        // The trusted space's: the signed decision, approved there as its own card would.
        let there = kept(&t.b_state, "00b1").await;
        assert_eq!(there.status, Status::Approved);
        let approval = there.approval.clone().unwrap();
        assert_eq!(approval.credential, "remote:home-a.example.test");
        assert_eq!(approval.binding, b.binding(&approval.person, &there).0);

        // The batch is used once.
        let again = a
            .approve_all(&who, &post(APPROVE_ALL_FINISH, &body), &web, &env(4))
            .await
            .unwrap();
        assert_eq!(json_of(&again).0, 409);
    });
}

#[test]
fn a_batch_is_refused_expired_for_another_list_or_not_the_owner_s() {
    pollster::block_on(async {
        let t = two().await;
        let owner = Owner::enrol(&t.a_state).await;
        let who = Who::Owner(owner.session.clone());
        let mut a = Console::new(&t.a_cfg, &t.a_state, &t.a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let b = Console::new(&t.b_cfg, &t.b_state, &t.b_state, &NoApi);
        let web = To::new(&b);
        let begin = |items: Value, seed: u8| {
            let body = serde_json::to_vec(&json!({ "items": items })).unwrap();
            let a = &a;
            let web = &web;
            let who = &who;
            async move {
                json_of(
                    &a.approve_all(who, &post(APPROVE_ALL_BEGIN, &body), web, &env(seed))
                        .await
                        .unwrap(),
                )
            }
        };

        // Nothing listed, one listed twice, or none that waits as listed.
        assert_eq!(begin(json!([]), 2).await.0, 400);
        assert_eq!(begin(json!([ours("00a1"), ours("00a1")]), 2).await.0, 400);
        let mut stale = ours("00a1");
        stale["digest"] = json!("d-old");
        assert_eq!(begin(json!([stale]), 2).await.0, 409);

        // A passkey answer for another batch's list is not one for this batch.
        let (_, one) = begin(json!([ours("00a1")]), 3).await;
        let (_, other) = begin(json!([ours("00a1"), ours("00a2")]), 4).await;
        let finish =
            json!({"batch": one["batch"], "assertion": owner.answer(&other["options"], 1)});
        let body = serde_json::to_vec(&finish).unwrap();
        let r = a
            .approve_all(&who, &post(APPROVE_ALL_FINISH, &body), &web, &env(5))
            .await
            .unwrap();
        assert_eq!(json_of(&r).0, 403, "{:?}", json_of(&r).1);
        assert_eq!(kept(&t.a_state, "00a1").await.status, Status::Pending);

        // Past its five minutes, the batch is refused.
        let finish =
            json!({"batch": other["batch"], "assertion": owner.answer(&other["options"], 2)});
        let body = serde_json::to_vec(&finish).unwrap();
        let mut late = env(6);
        late.now_ms = NOW + 5 * 60 * 1000;
        let r = a
            .approve_all(&who, &post(APPROVE_ALL_FINISH, &body), &web, &late)
            .await
            .unwrap();
        let (status, why) = json_of(&r);
        assert_eq!(status, 409);
        assert!(why["error"].as_str().unwrap().contains("expired"), "{why}");
        assert!(
            t.a_state
                .list("_pigeon/console/approve-all/")
                .await
                .unwrap()
                .len()
                >= 2
        );
        assert!(
            get_json::<_, Value>(&t.a_state, &batch_key(other["batch"].as_str().unwrap()))
                .await
                .unwrap()
                .is_some()
        );

        // Not from the console's origin, or not the owner.
        let body = serde_json::to_vec(&json!({"items": [ours("00a1")]})).unwrap();
        let mut elsewhere = post(APPROVE_ALL_BEGIN, &body);
        elsewhere.origin = Some("https://example.test");
        let r = a
            .approve_all(&who, &elsewhere, &web, &env(7))
            .await
            .unwrap();
        assert_eq!(json_of(&r).0, 403);
        assert!(
            a.approve_all(&Who::Nobody, &post(APPROVE_ALL_BEGIN, &body), &web, &env(7))
                .await
                .is_none()
        );
        assert!(!web.calls.borrow().iter().any(|c| c == fed::APPROVE));
        assert!(a.take_queued().is_empty());
    });
}
