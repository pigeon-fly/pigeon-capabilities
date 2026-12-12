//! Git tokens from the console (plan.md A2), on the console's fakes: a read token and a work
//! write token made at once and audited by id; a canonical write token proposed, approved by
//! the owner's passkey, its run applying nothing, then claimed once by its proposer alone.

use pigeon_runtime_transport::git::TOKEN_PATH;

use super::*;

/// The account's API for git tokens: permission groups, account tokens minted and revoked,
/// repository tokens made in turn.
#[derive(Default)]
pub(super) struct GitApi {
    pub minted: RefCell<u32>,
    pub made: RefCell<Vec<Value>>,
    pub calls: RefCell<Vec<String>>,
}

impl pigeon_runtime_transport::Http for GitApi {
    async fn send(&self, r: &Request, _token: &str) -> Result<Response, String> {
        let acct = format!("/accounts/{ACCOUNT}");
        let path = r.path.replace(&acct, "");
        let what = format!("{} {path}", r.method.as_str());
        self.calls.borrow_mut().push(what.clone());
        Ok(match what.as_str() {
            "GET /tokens/permission_groups" => {
                let names = [group::ARTIFACTS_READ, group::ARTIFACTS_EDIT];
                ok(Value::Array(
                    names
                        .iter()
                        .enumerate()
                        .map(|(i, n)| json!({"id": format!("{:032x}", i + 1), "name": n, "scopes": ["com.cloudflare.api.account"]}))
                        .collect(),
                ))
            }
            "GET /tokens?page=1&per_page=50" => ok(json!([])),
            "POST /tokens" => {
                let mut n = self.minted.borrow_mut();
                *n += 1;
                ok(json!({"id": format!("tok-{n}"), "name": "pigeon:rough-pear:x", "value": format!("value-{n}")}))
            }
            "POST /artifacts/namespaces/rough-pear/tokens" => {
                let Body::Json(b) = &r.body else {
                    panic!("a token's body is JSON");
                };
                self.made.borrow_mut().push(b.clone());
                let n = self.made.borrow().len();
                ok(json!({
                    "id": format!("art-{n}"),
                    "plaintext": format!("art_v1_secret{n}?expires=1796382000"),
                    "scope": b["scope"],
                    "expires_at": "2026-12-12T01:00:00Z",
                }))
            }
            w if w.starts_with("DELETE /tokens/") => ok(json!({})),
            _ => Response::new(
                404,
                json!({"success": false, "errors": [{"code": 7003, "message": "no route"}], "result": null})
                    .to_string(),
            ),
        })
    }
}

/// rough-pear with its repository in Artifacts.
pub(super) fn git_config() -> Config {
    let record = RECORD.replacen(
        "worker = \"space\"\n",
        "worker = \"space\"\nrepo = { kind = \"artifacts\", namespace = \"rough-pear\", repo = \"rough-pear\" }\n",
        1,
    );
    config_of(&record, SETTINGS)
}

fn post<'a>(path: &'a str, body: &'a [u8]) -> Req<'a> {
    Req {
        method: "POST",
        path,
        cookie: None,
        authorization: None,
        origin: None,
        body,
    }
}

fn answer(r: Option<Reply>) -> (u16, Value) {
    match r {
        Some(Reply::Json { status, body, .. }) => (status, body),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_proposer_gets_read_and_work_write_tokens_and_a_canonical_write_only_through_the_owner() {
    let cfg = git_config();
    let (site, mail, audit, api) = (
        Memory::default(),
        Memory::default(),
        Memory::default(),
        GitApi::default(),
    );
    block(put_json(&site, keys::LOCK, &Lock::default())).unwrap();
    let console = Console {
        mint_key: Some("parent".into()),
        audit: Some(&audit),
        ..Console::new(&cfg, &site, &mail, &api)
    };
    let cli = Who::Proposer { id: "cli".into() };
    let ask = |body: &str| {
        answer(block(console.route(
            &cli,
            &post(TOKEN_PATH, body.as_bytes()),
            &env(),
        )))
    };

    // A write token for the work fork, at once: its value to the asker alone.
    let (status, body) = ask(r#"{"repo":"work","scope":"write","ttl":600}"#);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["token"], "art_v1_secret1?expires=1796382000");
    assert_eq!(
        body["remote"],
        format!("https://{ACCOUNT}.artifacts.cloudflare.net/git/rough-pear/rough-pear-work.git")
    );
    assert_eq!(
        api.made.borrow()[0],
        json!({"repo": "rough-pear-work", "scope": "write", "ttl": 600})
    );
    // On an account token minted for it and revoked; recorded, audited, never the value.
    assert!(
        api.calls
            .borrow()
            .iter()
            .any(|c| c == "DELETE /tokens/tok-1")
    );
    assert!(block(console.tokens()).unwrap().iter().all(|t| t.revoked));
    let audited = audit.objects.borrow();
    assert_eq!(audited.len(), 1);
    let (bytes, ..) = audited.values().next().unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(
        text.contains("art-1") && text.contains("rough-pear-work"),
        "{text}"
    );
    assert!(!text.contains("secret1"), "{text}");
    drop(audited);

    // A read token for canonical, with the work fork's remote beside it.
    let (status, body) = ask(r#"{"repo":"canonical","scope":"read","ttl":86400}"#);
    assert_eq!(status, 200, "{body}");
    assert!(
        body["work_remote"]
            .as_str()
            .unwrap()
            .ends_with("/rough-pear-work.git")
    );

    // Too long, or a write to canonical made at once: never.
    let (status, _) = ask(r#"{"repo":"work","scope":"write","ttl":7200}"#);
    assert_eq!(status, 422);
    let made = api.made.borrow().len();

    // A canonical write is proposed, and waits for the owner.
    let (status, body) = ask(r#"{"repo":"canonical","scope":"write","ttl":600}"#);
    assert_eq!(status, 202, "{body}");
    assert_eq!(
        api.made.borrow().len(),
        made,
        "nothing is made before approval"
    );
    let id = body["proposal"].as_str().unwrap().to_owned();
    let claim = format!(r#"{{"repo":"canonical","scope":"write","proposal":"{id}"}}"#);
    let (status, body) = ask(&claim);
    assert_eq!((status, body["status"].as_str()), (202, Some("waiting")));

    // The owner approves it with the passkey; its run applies nothing.
    let (mut p, _) = block(get_json::<_, Proposal>(&site, &at::proposal(&id)))
        .unwrap()
        .unwrap();
    assert!(
        p.lines[0].contains("rough-pear/rough-pear"),
        "{:?}",
        p.lines
    );
    p.status = Status::Approved;
    p.approval = Some(Approval {
        person: "owner".into(),
        credential: "cred".into(),
        at_ms: NOW,
        binding: console.binding("owner", &p).0,
    });
    block(put_json(&site, &at::proposal(&id), &p)).unwrap();
    let o = block(console.run_approved(&env(), &id))
        .unwrap()
        .expect("it ran");
    assert_eq!(
        o.status,
        pigeon_cloud_tokens::Status::Applied,
        "{:?}",
        o.reason
    );
    assert_eq!(api.made.borrow().len(), made, "the run makes no token");

    // Another proposer can't claim it; its own proposer does, once.
    let other = Who::Proposer { id: "other".into() };
    let (status, _) = answer(block(console.route(
        &other,
        &post(TOKEN_PATH, claim.as_bytes()),
        &env(),
    )));
    assert_eq!(status, 403);
    let (status, body) = ask(&claim);
    assert_eq!(status, 200, "{body}");
    assert!(body["token"].as_str().unwrap().starts_with("art_v1_"));
    assert_eq!(
        api.made.borrow().last().unwrap(),
        &json!({"repo": "rough-pear", "scope": "write", "ttl": 600})
    );
    let (status, _) = ask(&claim);
    assert_eq!(status, 409, "claimed once");
    let (kept, _) = block(get_json::<_, Proposal>(&site, &at::proposal(&id)))
        .unwrap()
        .unwrap();
    let g = kept.git_token.unwrap();
    assert_eq!(g.claimed_ms, Some(NOW));
    assert!(g.token_id.is_some());
}

#[test]
fn a_space_whose_repository_is_not_in_artifacts_makes_no_git_token() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), GitApi::default());
    let console = Console {
        mint_key: Some("parent".into()),
        ..Console::new(&cfg, &site, &mail, &api)
    };
    let req = post(TOKEN_PATH, br#"{"repo":"work","scope":"read"}"#);
    let (status, _) = answer(block(console.route(
        &Who::Proposer { id: "cli".into() },
        &req,
        &env(),
    )));
    assert_eq!(status, 409);
    // Nobody is answered nothing.
    assert!(block(console.route(&Who::Nobody, &req, &env())).is_none());
    assert!(api.calls.borrow().is_empty());
}
