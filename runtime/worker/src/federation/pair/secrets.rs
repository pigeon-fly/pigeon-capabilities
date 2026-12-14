//! Secrets for a headless space (plan.md F2), two consoles in memory: home-b is headless, its
//! one approver home-a's owner. The command line proposes a value's hash on home-b, home-a's
//! owner approves it with the passkey there, the command line puts the value on home-b, and
//! the slot is set; home-a's owner clears it, signed in. The value is in the API's request on
//! home-b and nowhere else: not in any request to or from home-a, an object, an audit record
//! or a log line.

use pigeon_cloud_cloudflare::Body;
use pigeon_cloud_tokens::group;
use pigeon_web_console::host::secrets::{
    self as hs, FEDERATION_SECRET, FEDERATION_SECRET_CLEAR, REMOTE_SECRET_BEGIN,
    REMOTE_SECRET_CLEAR, REMOTE_SECRET_FINISH, SECRET_WAIT_MS, SecretWaiting,
};

use super::*;
use crate::console::secrets::{SECRET_PROPOSE, SECRET_PUT};

/// The value the command line holds: it must reach home-b's API alone.
const VALUE: &str = "value-of-the-example-source-key";

const ACCEPT_SECRETS: &str = r#"
[[accept]]
peer = "home-b@home-b.example.test"
person = "owner"
app = "console"
tools = ["web.console.proposals", "web.console.secrets"]
"#;

const SHARE_SECRETS: &str = r#"
[[share]]
peer = "home-a@home-a.example.test"
person = "owner"
app = "console"
tools = ["web.console.proposals", "web.console.secrets"]
"#;

/// The selection that names the slots, as damp-jazz's will.
const SELECTION: &str = r#"
[capabilities."buckets.hydrate"]
placement = "inline"

[capabilities."buckets.hydrate".options]
key_id = "${SOURCE_KEY_ID}"
secret = "${SOURCE_SECRET}"
"#;

/// home-b's account API in memory: tokens minted in turn, and every request kept whole.
#[derive(Default)]
struct Api {
    minted: RefCell<u32>,
    /// `METHOD path` and the body, as text.
    calls: RefCell<Vec<(String, String)>>,
}

impl Http for Api {
    async fn send(&self, r: &Request, _token: &str) -> Result<Response, String> {
        let path = r
            .path
            .replace("/accounts/00000000000000000000000000000001", "");
        let what = format!("{} {path}", r.method.as_str());
        let body = match &r.body {
            Body::Json(v) => v.to_string(),
            _ => String::new(),
        };
        self.calls.borrow_mut().push((what.clone(), body));
        let ok = |result: Value| {
            Response::new(
                200,
                json!({"success": true, "errors": [], "messages": [], "result": result})
                    .to_string(),
            )
        };
        Ok(match what.as_str() {
            "GET /tokens/permission_groups" => ok(groups()),
            "GET /tokens?page=1&per_page=50" => ok(json!([])),
            "POST /tokens" => {
                let mut n = self.minted.borrow_mut();
                *n += 1;
                ok(
                    json!({"id": format!("tok-{n}"), "name": "pigeon:home-b:secret", "value": format!("token-{n}")}),
                )
            }
            w if w.starts_with("DELETE /tokens/") => ok(json!({})),
            "PUT /workers/scripts/home-b/secrets" => ok(json!({"name": "x"})),
            w if w.starts_with("DELETE /workers/scripts/home-b/secrets/") => ok(json!(null)),
            _ => Response::new(
                404,
                json!({"success": false, "errors": [{"code": 7003, "message": "no route"}], "result": null})
                    .to_string(),
            ),
        })
    }
}

fn groups() -> Value {
    let names = [group::WORKERS_SCRIPTS_READ, group::WORKERS_SCRIPTS_WRITE];
    Value::Array(
        names
            .iter()
            .enumerate()
            .map(|(i, n)| json!({"id": format!("{:032x}", i + 1), "name": n, "scopes": ["com.cloudflare.api.account"]}))
            .collect(),
    )
}

/// home-b, headless, sharing its secrets with home-a, its approvers `approvers`.
fn home_b_secrets(approvers: &str) -> Config {
    let shared = record("home-b", "home-a", &public(&SECRET_A), SHARE_SECRETS);
    let settings =
        settings_with("home-b", approvers).replace("console = true", "console = \"headless\"");
    let mut cfg = config_of("home-b", &shared, Some(FORWARD), &settings);
    cfg.record_text.push_str(SELECTION);
    cfg
}

/// home-b's endpoints, reached as `fetch` would; every body sent and answered is kept.
struct Wire<'a> {
    b: &'a Console<'a, Memory, Api>,
    serial: RefCell<u8>,
    /// Each body sent to home-b and each answer, as text.
    traffic: RefCell<Vec<String>>,
    /// The last body sent to a secret's path, to send again.
    last: RefCell<Vec<u8>>,
}

impl Web for Wire<'_> {
    async fn post_json(
        &self,
        url: &str,
        bearer: Option<&str>,
        body: &Value,
    ) -> Result<(u16, Value), String> {
        let path = url
            .strip_prefix("https://home-b.example.test")
            .ok_or_else(|| format!("{url}: not home-b"))?;
        let body = serde_json::to_vec(body).unwrap();
        self.traffic
            .borrow_mut()
            .push(String::from_utf8_lossy(&body).into_owned());
        if path == FEDERATION_SECRET || path == FEDERATION_SECRET_CLEAR {
            *self.last.borrow_mut() = body.clone();
        }
        let auth = bearer.map(|t| format!("Bearer {t}"));
        let req = Req {
            method: "POST",
            path,
            cookie: None,
            authorization: auth.as_deref(),
            origin: None,
            body: &body,
        };
        let n = {
            let mut n = self.serial.borrow_mut();
            *n += 1;
            *n
        };
        let answer = match self.b.federation(&req, &env(100 + n)).await {
            Some(Federated::Answer(Reply::Json { status, body, .. })) => Ok((status, body)),
            Some(Federated::Answer(other)) => Err(format!("not JSON: {other:?}")),
            Some(Federated::Refused(_)) | None => Ok((404, Value::Null)),
        };
        if let Ok((_, v)) = &answer {
            self.traffic.borrow_mut().push(v.to_string());
        }
        answer
    }
}

/// What the command line asks of home-b on its proposer key.
async fn cli(b: &Console<'_, Memory, Api>, path: &str, body: Value) -> (u16, Value) {
    let bytes = body.to_string().into_bytes();
    let req = Req {
        method: "POST",
        path,
        cookie: None,
        authorization: None,
        origin: None,
        body: &bytes,
    };
    let who = Who::Proposer {
        id: "cli-key".into(),
    };
    json_of(&b.route(&who, &req, &env(70)).await.expect("answered"))
}

/// What home-a's owner asks of their console, signed in; the bodies sent are kept.
async fn ask(
    a: &Console<'_, Memory, NoApi>,
    owner: &Owner,
    web: &Wire<'_>,
    path: &str,
    body: &Value,
    seed: u8,
) -> (u16, Value) {
    let bytes = serde_json::to_vec(body).unwrap();
    web.traffic.borrow_mut().push(body.to_string());
    let who = Who::Owner(owner.session.clone());
    let r = json_of(
        &a.remote_secret(&who, &post(path, &bytes), web, &env(seed))
            .await
            .expect("answered"),
    );
    web.traffic.borrow_mut().push(r.1.to_string());
    r
}

/// The owner's ceremony on home-a for `target`: begin, the passkey (counted `count`), finish.
async fn approve(
    a: &Console<'_, Memory, NoApi>,
    owner: &Owner,
    web: &Wire<'_>,
    target: &Value,
    count: u32,
) -> (u16, Value) {
    let seed = 20 + 2 * count as u8;
    let (status, options) = ask(a, owner, web, REMOTE_SECRET_BEGIN, target, seed).await;
    assert_eq!(status, 200, "{options}");
    let mut finish = target.clone();
    finish["assertion"] = owner.answer(&options, count);
    ask(a, owner, web, REMOTE_SECRET_FINISH, &finish, seed + 1).await
}

fn target(id: &str, hash: &str) -> Value {
    json!({"platform": "home-b.example.test", "space": "home-b", "id": id,
        "capability": "buckets.hydrate", "slot": "SOURCE_SECRET", "hash": hash})
}

/// An approval assertion signed with home-a's trust key, as its console would sign one.
fn signed(approval_id: &str, digest: &str, approve: bool, at: Env) -> Vec<u8> {
    let decision = approval::Decision {
        person: "owner".into(),
        space: "home-a".into(),
        target: "home-b".into(),
        approval: approval_id.into(),
        digest: digest.into(),
        approve,
        passkey: approve,
    };
    let claims = approval::Claims::new(&at, ORIGIN_A, "https://home-b.example.test", &decision);
    let kid = pigeon_spaces::trust::key_id(&public(&SECRET_A));
    let signed = approval::sign(&SECRET_A, &kid, &claims).unwrap();
    serde_json::to_vec(&json!({"assertion": signed})).unwrap()
}

/// What home-b answers `body` at `path`, at `now_ms`: the status, or none for the one refusal.
async fn at_b(b: &Console<'_, Memory, Api>, path: &str, body: &[u8], now_ms: i64) -> Option<u16> {
    let mut req = post(path, body);
    req.origin = None;
    let e = Env {
        now_ms,
        entropy: [99; 32],
    };
    match b.federation(&req, &e).await {
        Some(Federated::Answer(r)) => Some(r.status()),
        _ => None,
    }
}

fn all_text(m: &Memory) -> String {
    m.objects
        .borrow()
        .iter()
        .map(|(k, (b, _, _))| format!("{k}: {}\n", String::from_utf8_lossy(b)))
        .collect()
}

#[test]
fn a_headless_space_s_secret_is_approved_by_its_approver_and_the_value_stays_on_the_wire_to_it() {
    pollster::block_on(async {
        crate::LOGGED.with(|l| l.borrow_mut().clear());
        let a_cfg = config(
            "home-a",
            &record("home-a", "home-b", &public(&SECRET_B), ACCEPT_SECRETS),
            None,
        );
        let b_cfg = home_b_secrets(APPROVER);
        assert!(b_cfg.headless());
        let (a_state, b_state, b_audit, api) = (
            Memory::default(),
            Memory::default(),
            Memory::default(),
            Api::default(),
        );
        *a_state.now_ms.borrow_mut() = NOW;
        *b_state.now_ms.borrow_mut() = NOW;
        let owner = Owner::enrol(&a_state).await;
        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let mut b = Console::new(&b_cfg, &b_state, &b_state, &api);
        b.mint_key = Some("parent".into());
        b.audit = Some(&b_audit);
        let web = Wire {
            b: &b,
            serial: RefCell::default(),
            traffic: RefCell::default(),
            last: RefCell::default(),
        };

        // Before: both slots shared as not set, nothing waits.
        let reads = a.peer_reads(&web, &env(1)).await;
        assert!(reads[0].errors.is_empty(), "{:?}", reads[0].errors);
        let s = reads[0].secrets.as_ref().expect("secrets");
        assert_eq!(s.slots.len(), 2);
        assert!(s.slots.iter().all(|x| !x.set) && s.waiting.is_empty());

        // The command line proposes the value's hash on its proposer key: headless answers.
        let hash = pigeon_identity_passkeys::value_hash(VALUE);
        let (status, proposed) = cli(
            &b,
            SECRET_PROPOSE,
            json!({"capability": "buckets.hydrate", "slot": "SOURCE_SECRET", "hash": hash}),
        )
        .await;
        assert_eq!(status, 200, "{proposed}");
        let id = proposed["id"].as_str().unwrap().to_owned();
        assert!(crate::console::proposer_path(SECRET_PROPOSE));
        assert!(crate::serve::headless_path(SECRET_PUT));
        // Not before an approver approves it.
        let early = cli(&b, SECRET_PUT, json!({"id": id, "value": VALUE})).await;
        assert_eq!(early.0, 409, "{}", early.1);

        // home-a's owner sees it waiting, with its hash, and approves it with the passkey.
        let reads = a.peer_reads(&web, &env(2)).await;
        let s = reads[0].secrets.as_ref().unwrap();
        assert_eq!(s.waiting.len(), 1);
        assert_eq!(
            (s.waiting[0].id.as_str(), s.waiting[0].hash.as_str()),
            (id.as_str(), hash.as_str())
        );
        let page = pigeon_web_console::host::secrets::peer_secrets(&reads[0], NOW);
        assert!(page.contains("data-remote-secret-approve"), "{page}");

        // A hash other than the one waiting: the passkey binds it here, home-b refuses it.
        let other = pigeon_identity_passkeys::value_hash("another-value");
        let (status, why) = approve(&a, &owner, &web, &target(&id, &other), 1).await;
        assert_eq!(status, 409, "{why}");
        assert!(why["error"].as_str().unwrap().contains("digest"), "{why}");

        let (status, done) = approve(&a, &owner, &web, &target(&id, &hash), 2).await;
        assert_eq!(status, 200, "{done}");
        assert_eq!(done["status"], "approved");
        let (w, _) = get_json::<_, SecretWaiting>(&b_state, &hs::at::waiting(&id))
            .await
            .unwrap()
            .unwrap();
        let approval = w.approved.clone().expect("approved");
        assert_eq!(approval.person, "owner@home-a.example.test");
        assert_eq!(approval.credential, "remote:home-a.example.test");
        assert!(
            api.calls.borrow().is_empty(),
            "approving sends nothing to the account"
        );

        // The signed approval sent again is refused there, as a name never given: seen once.
        let replay = web.last.borrow().clone();
        assert_eq!(at_b(&b, FEDERATION_SECRET, &replay, NOW).await, None);

        // The command line puts the value: set, once.
        let (status, set) = cli(&b, SECRET_PUT, json!({"id": id, "value": VALUE})).await;
        assert_eq!(status, 200, "{set}");
        let puts: Vec<(String, String)> = api
            .calls
            .borrow()
            .iter()
            .filter(|(w, _)| w == "PUT /workers/scripts/home-b/secrets")
            .cloned()
            .collect();
        assert_eq!(puts.len(), 1);
        assert!(puts[0].1.contains(VALUE) && puts[0].1.contains("SOURCE_SECRET"));

        // home-a's console reads it set, by the approver.
        let reads = a.peer_reads(&web, &env(3)).await;
        let s = reads[0].secrets.as_ref().unwrap();
        let slot = s.slots.iter().find(|x| x.slot == "SOURCE_SECRET").unwrap();
        assert!(slot.set);
        assert_eq!(slot.by.as_deref(), Some("owner@home-a.example.test"));
        assert!(s.waiting.is_empty());

        // The approval is audited as the remote person's, by passkey.
        let audit = all_text(&b_audit);
        assert!(
            audit.contains(
                "secret SOURCE_SECRET of buckets.hydrate approved by owner@home-a.example.test"
            ),
            "{audit}"
        );
        assert!(audit.contains("\"passkey\":true"), "{audit}");

        // home-a's owner clears the slot, signed in: deleted on its own token, audited.
        let clear = json!({"platform": "home-b.example.test", "space": "home-b",
            "capability": "buckets.hydrate", "slot": "SOURCE_SECRET"});
        let (status, cleared) = ask(&a, &owner, &web, REMOTE_SECRET_CLEAR, &clear, 40).await;
        assert_eq!(status, 200, "{cleared}");
        assert_eq!(cleared["status"], "cleared");
        assert!(
            api.calls
                .borrow()
                .iter()
                .any(|(w, _)| w == "DELETE /workers/scripts/home-b/secrets/SOURCE_SECRET")
        );
        assert!(!b_state.has(&hs::at::secret("SOURCE_SECRET")).await.unwrap());
        let reads = a.peer_reads(&web, &env(4)).await;
        assert!(
            reads[0]
                .secrets
                .as_ref()
                .unwrap()
                .slots
                .iter()
                .all(|x| !x.set)
        );
        let audit = all_text(&b_audit);
        assert!(
            audit.contains(
                "secret SOURCE_SECRET of buckets.hydrate cleared by owner@home-a.example.test"
            ),
            "{audit}"
        );
        // The clear sent again is refused: seen once.
        let replay = web.last.borrow().clone();
        assert_eq!(at_b(&b, FEDERATION_SECRET_CLEAR, &replay, NOW).await, None);

        // The value is in home-b's one API request and nowhere else.
        let api_text: Vec<String> = api
            .calls
            .borrow()
            .iter()
            .map(|(w, b)| format!("{w} {b}"))
            .collect();
        assert_eq!(api_text.iter().filter(|t| t.contains(VALUE)).count(), 1);
        let logged = crate::LOGGED.with(|l| l.borrow().join("\n"));
        for (what, text) in [
            ("to and from home-a", web.traffic.borrow().join("\n")),
            ("home-a's objects", all_text(&a_state)),
            ("home-b's objects", all_text(&b_state)),
            ("home-b's audit", all_text(&b_audit)),
            ("the log", logged.clone()),
        ] {
            assert!(!text.contains(VALUE), "the value is in {what}: {text}");
        }
        assert!(
            logged.contains("approved by owner@home-a.example.test"),
            "{logged}"
        );
    });
}

/// What home-b refuses at the secrets' paths: a proposal's approval, a secret's approval at
/// the proposal's path, a clear at the approval's path and the reverse, and an approval that
/// arrives after the secret ended unless it was given while the secret waited.
#[test]
fn each_path_takes_only_its_own_and_an_approval_counts_when_it_was_given() {
    pollster::block_on(async {
        let b_cfg = home_b_secrets(APPROVER);
        let (b_state, api) = (Memory::default(), Api::default());
        *b_state.now_ms.borrow_mut() = NOW;
        let mut b = Console::new(&b_cfg, &b_state, &b_state, &api);
        b.mint_key = Some("parent".into());
        put_json(&b_state, &at::proposal("00aa"), &proposal("00aa"))
            .await
            .unwrap();
        let hash = pigeon_identity_passkeys::value_hash(VALUE);
        let wait = |id: &str, created_ms: i64| SecretWaiting {
            id: id.into(),
            capability: "buckets.hydrate".into(),
            slot: "SOURCE_SECRET".into(),
            hash: hash.clone(),
            by: "cli-key".into(),
            created_ms,
            expires_ms: created_ms + SECRET_WAIT_MS,
            approved: None,
            used: false,
        };
        put_json(&b_state, &hs::at::waiting("00bb"), &wait("00bb", NOW))
            .await
            .unwrap();
        let digest = hs::approval_digest("home-b", "buckets.hydrate", "SOURCE_SECRET", &hash);
        let mut n = 0u8;
        let mut at = |now_ms: i64| {
            n += 1;
            Env {
                now_ms,
                entropy: [n; 32],
            }
        };

        // A proposal's approval, at the secret's path: no secret waits by that id; nor does
        // the proposal's digest match a waiting secret's.
        let body = signed("00aa", "d1", true, at(NOW));
        assert_eq!(at_b(&b, FEDERATION_SECRET, &body, NOW).await, Some(409));
        let body = signed("00bb", "d1", true, at(NOW));
        assert_eq!(at_b(&b, FEDERATION_SECRET, &body, NOW).await, Some(409));
        // The secret's approval at the proposal's path: no proposal is that one.
        let body = signed("00bb", &digest, true, at(NOW));
        assert_eq!(at_b(&b, fed::APPROVE, &body, NOW).await, Some(409));
        let (p, _) = get_json::<_, Proposal>(&b_state, &at::proposal("00aa"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(p.status, Status::Pending);
        // A refusal-shaped assertion at the approval's path approves nothing; an approval at
        // the clear's path clears nothing.
        let body = signed("00bb", &digest, false, at(NOW));
        assert_eq!(at_b(&b, FEDERATION_SECRET, &body, NOW).await, Some(409));
        let clear = hs::clear_digest("home-b", "buckets.hydrate", "SOURCE_SECRET");
        let body = signed("SOURCE_SECRET", &clear, true, at(NOW));
        assert_eq!(
            at_b(&b, FEDERATION_SECRET_CLEAR, &body, NOW).await,
            Some(409)
        );
        // A clear for another space's slot names none here.
        let elsewhere = hs::clear_digest("home-c", "buckets.hydrate", "SOURCE_SECRET");
        let body = signed("SOURCE_SECRET", &elsewhere, false, at(NOW));
        assert_eq!(
            at_b(&b, FEDERATION_SECRET_CLEAR, &body, NOW).await,
            Some(409)
        );
        assert!(api.calls.borrow().is_empty(), "nothing reached the account");
        let (w, _) = get_json::<_, SecretWaiting>(&b_state, &hs::at::waiting("00bb"))
            .await
            .unwrap()
            .unwrap();
        assert!(w.approved.is_none());

        // Given while it waited, arriving after it ended: approved, and the command line has
        // time to put the value.
        let late = NOW + 2 * SECRET_WAIT_MS;
        put_json(
            &b_state,
            &hs::at::waiting("00cc"),
            &wait("00cc", late - SECRET_WAIT_MS + 30_000),
        )
        .await
        .unwrap();
        let body = signed("00cc", &digest, true, at(late));
        assert_eq!(
            at_b(&b, FEDERATION_SECRET, &body, late + 120_000).await,
            Some(200)
        );
        let (w, _) = get_json::<_, SecretWaiting>(&b_state, &hs::at::waiting("00cc"))
            .await
            .unwrap()
            .unwrap();
        assert!(w.approved.is_some() && w.open(late + 120_000));
        // Given after it ended: refused.
        put_json(
            &b_state,
            &hs::at::waiting("00dd"),
            &wait("00dd", late - SECRET_WAIT_MS - 30_000),
        )
        .await
        .unwrap();
        let body = signed("00dd", &digest, true, at(late));
        assert_eq!(at_b(&b, FEDERATION_SECRET, &body, late).await, Some(409));
    });
}

/// An approval or a clear from a space that is not one of home-b's approvers is refused, as a
/// name never given, and changes nothing.
#[test]
fn a_secret_from_a_space_that_is_not_an_approver_is_refused() {
    pollster::block_on(async {
        // home-b's approver is the owner of a space on another platform than home-a's.
        let mut b_cfg = home_b_secrets(APPROVER);
        b_cfg.settings.approvers = vec!["owner:home-c@home-c.example.test".into()];
        let (b_state, api) = (Memory::default(), Api::default());
        *b_state.now_ms.borrow_mut() = NOW;
        let mut b = Console::new(&b_cfg, &b_state, &b_state, &api);
        b.mint_key = Some("parent".into());
        let hash = pigeon_identity_passkeys::value_hash(VALUE);
        let (status, proposed) = cli(
            &b,
            SECRET_PROPOSE,
            json!({"capability": "buckets.hydrate", "slot": "SOURCE_SECRET", "hash": hash}),
        )
        .await;
        assert_eq!(status, 200, "{proposed}");
        let id = proposed["id"].as_str().unwrap();
        let digest = hs::approval_digest("home-b", "buckets.hydrate", "SOURCE_SECRET", &hash);
        let body = signed(id, &digest, true, env(1));
        assert_eq!(at_b(&b, FEDERATION_SECRET, &body, NOW).await, None);
        let clear = hs::clear_digest("home-b", "buckets.hydrate", "SOURCE_SECRET");
        let body = signed("SOURCE_SECRET", &clear, false, env(2));
        assert_eq!(at_b(&b, FEDERATION_SECRET_CLEAR, &body, NOW).await, None);
        let (w, _) = get_json::<_, SecretWaiting>(&b_state, &hs::at::waiting(id))
            .await
            .unwrap()
            .unwrap();
        assert!(w.approved.is_none());
        assert!(api.calls.borrow().is_empty());
    });
}
