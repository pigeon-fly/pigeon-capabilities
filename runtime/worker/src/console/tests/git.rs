//! Git tokens from the console (plan.md A2), on the console's fakes: a read token and a work
//! write token made at once and audited by id; a canonical write token proposed, approved by
//! the owner's passkey, its run applying nothing, then claimed once by its proposer alone.
//! And landings (plan.md A5) against `git.core`'s captures of `git http-backend`: a branch on
//! `main` lands by fast-forward and is kept and audited; a diverged one, or one whose push
//! finds `main` moved, is behind. And push events (plan.md A4): each audited, a move of
//! `main` no landing explains noticed once, and a lost one found by the reconcile.

use pigeon_git::protocol::ZERO;
use pigeon_runtime_transport::git::{LAND_PATH, TOKEN_PATH};

use super::super::land::MAIN_REF;

use super::*;

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!(
            "../../../../../capabilities/git/core/fixtures/protocol/",
            $name
        ))
        .as_slice()
    };
}

/// The captures' commits: canonical `main` is B; the work fork's `feature` is C, on B, and
/// `diverged` D, on A.
const B: &str = "9de77fcd9d282ce8894a7e7801b34464ac5d09c9";
const C: &str = "3e0e1a12635b9d56343595f026e564fcba747863";

/// The account's API for git tokens: permission groups, account tokens minted and revoked,
/// repository tokens made in turn.
#[derive(Default)]
pub(super) struct GitApi {
    pub minted: RefCell<u32>,
    pub made: RefCell<Vec<Value>>,
    pub calls: RefCell<Vec<String>>,
    /// The git remotes' answers: `git.core`'s captures of `git http-backend`, the canonical
    /// repository's push refused as stale when set.
    pub stale: bool,
    /// The bodies the git remotes were sent.
    pub sent: RefCell<Vec<(String, Vec<u8>)>>,
    /// canonical `main`'s tip, as its REST log reads it.
    pub tip: RefCell<String>,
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
            "GET /artifacts/namespaces/rough-pear/repos/rough-pear/log?ref=main&limit=1" => {
                ok(json!([{"hash": self.tip.borrow().clone(), "parents": [], "message": "x"}]))
            }
            w if w.starts_with("DELETE /tokens/") => ok(json!({})),
            _ => Response::new(
                404,
                json!({"success": false, "errors": [{"code": 7003, "message": "no route"}], "result": null})
                    .to_string(),
            ),
        })
    }

    async fn send_to(
        &self,
        method: pigeon_cloud_cloudflare::Method,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
        _max: usize,
    ) -> Result<Response, String> {
        assert!(
            headers
                .iter()
                .any(|(k, v)| *k == "authorization" && v.starts_with("Bearer art_v1_")),
            "{headers:?}"
        );
        let git = format!("https://{ACCOUNT}.artifacts.cloudflare.net/git/rough-pear/");
        let what = format!(
            "{} {}",
            method.as_str(),
            url.strip_prefix(&git).expect("a remote of the space's")
        );
        self.sent
            .borrow_mut()
            .push((what.clone(), body.unwrap_or_default().to_vec()));
        let answer: &[u8] = match what.as_str() {
            "GET rough-pear.git/info/refs?service=git-receive-pack" => {
                fixture!("canonical-info-refs.bin")
            }
            "GET rough-pear-work.git/info/refs?service=git-upload-pack" => {
                fixture!("work-info-refs.bin")
            }
            "POST rough-pear-work.git/git-upload-pack" => {
                if body == Some(fixture!("upload-feature-request.bin")) {
                    fixture!("upload-feature-response.bin")
                } else if body == Some(fixture!("upload-diverged-request.bin")) {
                    fixture!("upload-diverged-response.bin")
                } else {
                    panic!("an upload-pack request no capture answers");
                }
            }
            "POST rough-pear.git/git-receive-pack" if self.stale => {
                fixture!("receive-stale-response.bin")
            }
            "POST rough-pear.git/git-receive-pack" => {
                assert_eq!(body, Some(fixture!("receive-ok-request.bin")));
                fixture!("receive-ok-response.bin")
            }
            other => panic!("no git answer for {other}"),
        };
        Ok(Response::new(200, answer.to_vec()))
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

#[test]
fn a_branch_on_main_lands_by_fast_forward_and_a_diverged_or_stale_one_is_behind() {
    let cfg = git_config();
    let (site, mail, audit) = (Memory::default(), Memory::default(), Memory::default());
    let api = GitApi::default();
    let console = Console {
        mint_key: Some("parent".into()),
        audit: Some(&audit),
        ..Console::new(&cfg, &site, &mail, &api)
    };
    let cli = Who::Proposer { id: "cli".into() };
    let land = |c: &Console<'_, Memory, GitApi>, branch: &str| {
        let body = json!({ "branch": branch }).to_string();
        answer(block(c.route(
            &cli,
            &post(LAND_PATH, body.as_bytes()),
            &env(),
        )))
    };

    let (status, body) = land(&console, "feature");
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body,
        json!({"status": "landed", "branch": "feature", "before": B, "after": C, "main": C})
    );
    // A read token for the work fork and a write token for canonical, on one account token.
    assert_eq!(
        *api.made.borrow(),
        [
            json!({"repo": "rough-pear-work", "scope": "read", "ttl": 300}),
            json!({"repo": "rough-pear", "scope": "write", "ttl": 300}),
        ]
    );
    let l = block(console.landing(C))
        .unwrap()
        .expect("the landing is kept");
    assert_eq!((l.before.as_str(), l.by.as_str()), (B, "cli"));
    assert_eq!(block(console.main_seen()).unwrap().unwrap().tip, C);
    assert!(
        audit
            .objects
            .borrow()
            .values()
            .any(|(b, ..)| String::from_utf8_lossy(b).contains("landed feature on main")),
    );

    // A branch not on main: behind, main's tip to rebase on, nothing pushed.
    let pushes = |a: &GitApi| {
        a.sent
            .borrow()
            .iter()
            .filter(|(w, _)| w.starts_with("POST") && w.ends_with("git-receive-pack"))
            .count()
    };
    let before = pushes(&api);
    let (status, body) = land(&console, "diverged");
    assert_eq!(
        (status, body["status"].as_str()),
        (200, Some("behind")),
        "{body}"
    );
    assert_eq!(body["main"], B);
    assert_eq!(pushes(&api), before);

    // No such branch, or main itself: refused.
    assert_eq!(land(&console, "nope").0, 404);
    assert_eq!(land(&console, "main").0, 422);

    // main moved while it landed: git refuses the push's old value, and it is behind.
    let stale = GitApi {
        stale: true,
        ..GitApi::default()
    };
    let site2 = Memory::default();
    let console = Console {
        mint_key: Some("parent".into()),
        ..Console::new(&cfg, &site2, &mail, &stale)
    };
    let (status, body) = land(&console, "feature");
    assert_eq!(
        (status, body["status"].as_str()),
        (200, Some("behind")),
        "{body}"
    );
    assert!(block(console.landing(C)).unwrap().is_none());
}

fn push(repo: &str, refname: &str, before: &str, after: &str) -> Value {
    json!({
        "type": "cf.artifacts.repo.pushed",
        "source": {"type": "artifacts.repo", "namespace": "rough-pear", "repoName": repo},
        "payload": {
            "ref": refname, "before": before, "after": after,
            "commits": [{"id": after, "message": "x"}], "totalCommitsCount": 1,
            "commitsTruncated": false,
        },
        "metadata": {"accountId": ACCOUNT, "eventSchemaVersion": 1},
    })
}

#[test]
fn every_push_is_audited_and_a_move_of_main_no_landing_explains_is_noticed() {
    let cfg = git_config();
    let (site, mail, audit) = (Memory::default(), Memory::default(), Memory::default());
    let api = GitApi::default();
    let console = Console {
        mint_key: Some("parent".into()),
        audit: Some(&audit),
        ..Console::new(&cfg, &site, &mail, &api)
    };
    // A landing moves main to C: its push event is no notice.
    let (status, _) = answer(block(console.route(
        &Who::Proposer { id: "cli".into() },
        &post(LAND_PATH, br#"{"branch":"feature"}"#),
        &env(),
    )));
    assert_eq!(status, 200);
    let said = block(console.push_event(&push("rough-pear", MAIN_REF, B, C), &env()));
    assert!(said.contains(C), "{said}");
    // A push to the work fork: audited, nothing else.
    block(console.push_event(&push("rough-pear-work", "refs/heads/x", ZERO, C), &env()));
    assert!(block(console.notices()).unwrap().is_empty());
    let audited = || {
        audit
            .objects
            .borrow()
            .values()
            .map(|(b, ..)| String::from_utf8_lossy(b).into_owned())
            .collect::<Vec<_>>()
    };
    assert!(
        audited()
            .iter()
            .any(|t| t.contains("push to rough-pear/rough-pear-work refs/heads/x"))
    );

    // main moved by a push no landing made: a notice, once.
    let other = "1111111111111111111111111111111111111111";
    let said = block(console.push_event(&push("rough-pear", MAIN_REF, C, other), &env()));
    assert!(said.contains("by no landing"), "{said}");
    block(console.push_event(&push("rough-pear", MAIN_REF, C, other), &env()));
    let notices = block(console.notices()).unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(
        (notices[0].before.as_str(), notices[0].after.as_str()),
        (C, other)
    );
    // The status lists it.
    let mut req = post(super::super::STATUS, b"");
    req.method = "GET";
    let (_, body) = answer(block(console.route(
        &Who::Proposer { id: "cli".into() },
        &req,
        &env(),
    )));
    assert_eq!(body["git"]["main"]["tip"], other);
    assert_eq!(body["git"]["notices"][0]["after"], other);

    // An event lost: the reconcile reads main by the REST log and notices the move.
    let lost = "2222222222222222222222222222222222222222";
    *api.tip.borrow_mut() = lost.into();
    let said = block(console.reconcile_main(&env()));
    assert!(
        said[0].contains("by no landing") && said[0].contains(lost),
        "{said:?}"
    );
    assert_eq!(block(console.notices()).unwrap().len(), 2);
    // Within the hour it does not read again.
    assert!(block(console.reconcile_main(&env())).is_empty());
}
