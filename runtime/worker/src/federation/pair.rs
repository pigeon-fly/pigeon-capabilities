//! Two federating consoles in memory: home-a's owner reads home-b's proposals and account
//! through a token exchange, the reads stop when home-b stops sharing, and every refusal is
//! the one refusal, as for a name never given.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;

use base64::Engine as _;
use pigeon_cloud_cloudflare::{Request, Response};
use pigeon_cloud_tokens::proposal::{Proposal, Status};
use pigeon_spaces_host::Space;
use pigeon_spaces_plan::host::proposal::Inputs;

use super::*;
use crate::console::{Config, at};
use crate::store::memory::Memory;

mod delegations;
mod runs;
mod writes;

const NOW: i64 = 1_796_378_400_000;
const SECRET_A: [u8; 32] = [1; 32];
const SECRET_B: [u8; 32] = [2; 32];
const FORWARD: &str = "user@example.test";

struct NoApi;

impl Http for NoApi {
    async fn send(&self, _: &Request, _: &str) -> Result<Response, String> {
        Err("no API here".into())
    }
}

fn record(me: &str, other: &str, public: &str, rows: &str) -> String {
    format!(
        r#"
id = "{me}"
title = "{me}"
account = {{ kind = "home" }}
worker = "{me}"

[[borrow]]
name = "{me}.example.test"
from = "tenant-a"

[[trust]]
platform = "{other}.example.test"
owner = "{other}"
issuer = "https://{other}.example.test"
keys = [{{ kid = "{kid}", public = "{public}" }}]
{rows}"#,
        kid = pigeon_spaces::trust::key_id(public),
    )
}

fn settings_with(me: &str, extra: &str) -> String {
    format!(
        r#"
{extra}
runtime = "0.3.0"
account = "00000000000000000000000000000001"
compatibility_date = "2026-11-01"
console = true
federation = true

[buckets]
public = "{me}-public-site"
gated = "{me}-gated-site"
data = "{me}-data"
audit = "{me}-data-audit"

[audit]

[lender]
space = "tenant-a"
name = "{me}.example.test"
for = ["site", "mail"]
key = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
"#
    )
}

fn config(me: &str, record: &str, forward_to: Option<&str>) -> Config {
    config_with(me, record, forward_to, "")
}

fn config_with(me: &str, record: &str, forward_to: Option<&str>, extra: &str) -> Config {
    config_of(me, record, forward_to, &settings_with(me, extra))
}

fn config_of(me: &str, record: &str, forward_to: Option<&str>, s: &str) -> Config {
    let space = Space::load(record, s, &crate::space::offer(), &|_| None).expect("space");
    Config::new(
        &space,
        record,
        s,
        forward_to.map(str::to_owned),
        &format!("{me}.example.test"),
    )
    .expect("config")
}

fn public(secret: &[u8]) -> String {
    exchange::public_key(secret).unwrap()
}

const ACCEPT: &str = r#"
[[accept]]
peer = "home-b@home-b.example.test"
person = "owner"
app = "console"
"#;

const SHARE: &str = r#"
[[share]]
peer = "home-a@home-a.example.test"
person = "owner"
app = "console"
tools = ["web.console.proposals", "web.console.account"]
"#;

fn env(seed: u8) -> Env {
    Env {
        now_ms: NOW,
        entropy: [seed; 32],
    }
}

/// home-b's endpoints, reached as `fetch` would: the one refusal is a 404 with no JSON.
struct To<'a> {
    b: &'a Console<'a, Memory, NoApi>,
    calls: RefCell<Vec<String>>,
    serial: RefCell<u8>,
    /// The last exchange's body, to send again.
    exchanged: RefCell<Vec<u8>>,
    /// The last decision's (or proposer key's) body, to send again.
    decided: RefCell<Vec<u8>>,
}

impl<'a> To<'a> {
    fn new(b: &'a Console<'a, Memory, NoApi>) -> Self {
        To {
            b,
            calls: RefCell::default(),
            serial: RefCell::default(),
            exchanged: RefCell::default(),
            decided: RefCell::default(),
        }
    }
}

impl Web for To<'_> {
    async fn post_json(
        &self,
        url: &str,
        bearer: Option<&str>,
        body: &Value,
    ) -> Result<(u16, Value), String> {
        let path = url
            .strip_prefix("https://home-b.example.test")
            .ok_or_else(|| format!("{url}: not home-b"))?;
        self.calls.borrow_mut().push(path.to_owned());
        let body = serde_json::to_vec(body).unwrap();
        if path == fed::TOKEN {
            *self.exchanged.borrow_mut() = body.clone();
        }
        if path == fed::APPROVE || path == fed::PROPOSER {
            *self.decided.borrow_mut() = body.clone();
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
        match self.b.federation(&req, &env(100 + n)).await {
            Some(Federated::Answer(r)) => match r {
                Reply::Json { status, body, .. } => Ok((status, body)),
                other => Err(format!("not JSON: {other:?}")),
            },
            Some(Federated::Refused(_)) => Ok((404, Value::Null)),
            None => Ok((404, Value::Null)),
        }
    }
}

fn proposal(id: &str) -> Proposal {
    Proposal {
        id: id.into(),
        created_ms: NOW - 1_000,
        expires_ms: NOW + 60_000,
        status: Status::Pending,
        by: "proposer-k1".into(),
        inputs: Inputs {
            record: "the record".into(),
            host: "the settings".into(),
            site: None,
            bundle: None,
        },
        digest: "d1".into(),
        lines: vec![format!("forward mail to {FORWARD}")],
        kinds: vec!["add".into()],
        approval_bundle: "b1".into(),
        notes: vec![],
        approval: None,
        outcome: None,
        write: None,
        git_token: None,
    }
}

fn trust_key(secret: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret)
}

#[test]
fn a_trusted_space_s_proposals_are_read_until_it_stops_sharing() {
    pollster::block_on(async {
        let a_cfg = config(
            "home-a",
            &record("home-a", "home-b", &public(&SECRET_B), ACCEPT),
            None,
        );
        let shared = record("home-b", "home-a", &public(&SECRET_A), SHARE);
        let b_cfg = config("home-b", &shared, Some(FORWARD));
        let (a_state, b_state) = (Memory::default(), Memory::default());
        *b_state.now_ms.borrow_mut() = NOW;
        put_json(&b_state, &at::proposal("p1"), &proposal("p1"))
            .await
            .unwrap();

        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        let web = To {
            b: &b,
            calls: RefCell::default(),
            serial: RefCell::default(),
            exchanged: RefCell::default(),
            decided: RefCell::default(),
        };

        let reads = a.peer_reads(&web, &env(1)).await;
        assert_eq!(reads.len(), 1, "{reads:?}");
        let r = &reads[0];
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(
            (r.space.as_str(), r.platform.as_str()),
            ("home-b", "home-b.example.test")
        );
        let ps = r.proposals.as_ref().expect("proposals");
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].id, "p1");
        assert_eq!(ps[0].status, "waiting");
        // The forward address is never shared, nor its inputs, nor who proposed it unless a
        // proposer key did (plan.md I3: "proposer-k1" is no key's id).
        assert_eq!(ps[0].lines, vec![format!("forward mail to {ADDRESS}")]);
        assert_eq!(ps[0].by, None);
        let text = serde_json::to_string(&reads).unwrap();
        assert!(!text.contains(FORWARD) && !text.contains("proposer-k1"));
        assert!(!text.contains("the record"));
        assert!(r.account.is_some());
        assert_eq!(*web.calls.borrow(), vec![fed::TOKEN, fed::CALL, fed::CALL]);

        // home-b kept the token by its hash and the assertion's id as seen.
        assert_eq!(b_state.list(fed::TOKENS).await.unwrap().len(), 1);
        assert_eq!(b_state.list(SEEN).await.unwrap().len(), 1);

        // The same assertion again is refused, as a name never given: seen once.
        let replayed = web.exchanged.borrow().clone();
        let replay = Req {
            method: "POST",
            path: fed::TOKEN,
            cookie: None,
            authorization: None,
            origin: None,
            body: &replayed,
        };
        assert!(matches!(
            b.federation(&replay, &env(90)).await,
            Some(Federated::Refused(_))
        ));
        // A second read, within the token's life, reads with the same token: no exchange.
        web.calls.borrow_mut().clear();
        let again = a.peer_reads(&web, &env(2)).await;
        assert!(again[0].errors.is_empty(), "{:?}", again[0].errors);
        assert_eq!(*web.calls.borrow(), vec![fed::CALL, fed::CALL]);
        assert_eq!(b_state.list(SEEN).await.unwrap().len(), 1);

        // home-b forgets it (its tokens cleared): the reads are refused, and a new assertion
        // is signed and exchanged once, then read with.
        for l in b_state.list(fed::TOKENS).await.unwrap() {
            b_state.delete(&l.key).await.unwrap();
        }
        web.calls.borrow_mut().clear();
        let renewed = a.peer_reads(&web, &env(3)).await;
        assert!(renewed[0].errors.is_empty(), "{:?}", renewed[0].errors);
        assert!(renewed[0].proposals.is_some() && renewed[0].account.is_some());
        assert_eq!(
            *web.calls.borrow(),
            vec![fed::CALL, fed::CALL, fed::TOKEN, fed::CALL, fed::CALL]
        );
        assert_eq!(b_state.list(SEEN).await.unwrap().len(), 2);

        // Near the token's end it is not used: a new one is asked for first (home-b's clock
        // here stays at NOW, so it refuses an assertion from minutes ahead).
        web.calls.borrow_mut().clear();
        let mut later = env(4);
        later.now_ms = NOW + EXCHANGED_TTL_MS - TOKEN_MARGIN_MS + 1;
        a.peer_reads(&web, &later).await;
        assert_eq!(*web.calls.borrow(), vec![fed::TOKEN]);

        // home-b stops sharing: the exchange is refused, as a name never given.
        let unshared = record("home-b", "home-a", &public(&SECRET_A), "");
        let b2_cfg = config("home-b", &unshared, Some(FORWARD));
        let b2 = Console::new(&b2_cfg, &b_state, &b_state, &NoApi);
        let web2 = To {
            b: &b2,
            calls: RefCell::default(),
            serial: RefCell::new(50),
            exchanged: RefCell::default(),
            decided: RefCell::default(),
        };
        let gone = a.peer_reads(&web2, &env(3)).await;
        assert!(gone[0].proposals.is_none() && gone[0].account.is_none());
        assert!(
            gone[0].errors[0].contains("exchange was refused (404)"),
            "{:?}",
            gone[0].errors
        );

        // A token exchanged while it was shared reads nothing once it is not.
        let token_req = Req {
            method: "POST",
            path: fed::CALL,
            cookie: None,
            authorization: Some("Bearer pgn_xt_unknown"),
            origin: None,
            body: br#"{"tool":"web.console.proposals"}"#,
        };
        assert!(matches!(
            b2.federation(&token_req, &env(9)).await,
            Some(Federated::Refused(_))
        ));

        // Tokens and seen ids are cleared once past their time.
        clear_tokens(&b_state, NOW + EXCHANGED_TTL_MS + 1)
            .await
            .unwrap();
        assert!(b_state.list(fed::TOKENS).await.unwrap().is_empty());
        clear(&b_state, NOW + SEEN_KEEP_MS + 1).await.unwrap();
        assert!(b_state.list(SEEN).await.unwrap().is_empty());
    });
}

#[test]
fn a_space_that_does_not_federate_answers_nothing_and_reads_nothing() {
    pollster::block_on(async {
        let rec = record("home-b", "home-a", &public(&SECRET_A), SHARE);
        let mut cfg = config("home-b", &rec, None);
        cfg.settings.federation = false;
        let state = Memory::default();
        let b = Console::new(&cfg, &state, &state, &NoApi);
        let req = Req {
            method: "POST",
            path: fed::TOKEN,
            cookie: None,
            authorization: None,
            origin: None,
            body: b"{}",
        };
        assert!(b.federation(&req, &env(1)).await.is_none());
        let web = To {
            b: &b,
            calls: RefCell::default(),
            serial: RefCell::default(),
            exchanged: RefCell::default(),
            decided: RefCell::default(),
        };
        assert!(b.peer_reads(&web, &env(1)).await.is_empty());
    });
}

#[test]
fn a_bad_body_or_a_get_is_refused_or_not_answered() {
    pollster::block_on(async {
        let rec = record("home-b", "home-a", &public(&SECRET_A), SHARE);
        let cfg = config("home-b", &rec, None);
        let state = Memory::default();
        let b = Console::new(&cfg, &state, &state, &NoApi);
        let mut req = Req {
            method: "POST",
            path: fed::TOKEN,
            cookie: None,
            authorization: None,
            origin: None,
            body: b"not json",
        };
        assert!(matches!(
            b.federation(&req, &env(1)).await,
            Some(Federated::Refused(_))
        ));
        req.method = "GET";
        assert!(b.federation(&req, &env(1)).await.is_none());
    });
}

/// home-a's owner, signed in, with a passkey of home-a's: what the browser would answer.
struct Owner {
    key: p256::ecdsa::SigningKey,
    session: SessionRecord,
}

const ORIGIN_A: &str = "https://home-a.example.test";

impl Owner {
    async fn enrol(state: &Memory) -> Owner {
        let key = p256::ecdsa::SigningKey::from_slice(&[3; 32]).unwrap();
        let point = key.verifying_key().to_encoded_point(false);
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let credential = pigeon_identity_passkeys::Credential {
            id: "cred-a".into(),
            person: "owner".into(),
            rp_id: "home-a.example.test".into(),
            point: b64.encode(point.as_bytes()),
            sign_count: 0,
            origin: ORIGIN_A.into(),
        };
        put_json(
            state,
            &at::passkey(&pigeon_web_console::host::hash("cred-a")),
            &pigeon_web_console::host::Stored {
                credential,
                added_ms: NOW,
                how: "enrolment".into(),
            },
        )
        .await
        .unwrap();
        let session: SessionRecord = serde_json::from_value(json!({
            "person": "owner", "credential": "cred-a", "created_ms": NOW,
            "expires_ms": NOW + 3_600_000, "id_hash": "s1",
        }))
        .unwrap();
        Owner { key, session }
    }

    /// The browser's answer to `options`' challenge, counted `count`.
    fn answer(&self, options: &Value, count: u32) -> Value {
        use p256::ecdsa::signature::Signer;
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let challenge = options["challenge"].as_str().expect("a challenge");
        let client = serde_json::to_vec(&json!({
            "type": "webauthn.get", "challenge": challenge, "origin": ORIGIN_A,
        }))
        .unwrap();
        let mut data = Sha256::digest(b"home-a.example.test").to_vec();
        data.push(0x05); // present, verified
        data.extend_from_slice(&count.to_be_bytes());
        let mut signed = data.clone();
        signed.extend_from_slice(&Sha256::digest(&client));
        let sig: p256::ecdsa::Signature = self.key.sign(&signed);
        json!({
            "id": "cred-a",
            "clientDataJSON": b64.encode(&client),
            "authenticatorData": b64.encode(&data),
            "signature": b64.encode(sig.to_der().as_bytes()),
        })
    }
}

fn post<'a>(path: &'a str, body: &'a [u8]) -> Req<'a> {
    Req {
        method: "POST",
        path,
        cookie: None,
        authorization: None,
        origin: Some(ORIGIN_A),
        body,
    }
}

fn json_of(r: &Reply) -> (u16, Value) {
    match r {
        Reply::Json { status, body, .. } => (*status, body.clone()),
        other => panic!("not JSON: {other:?}"),
    }
}

#[test]
fn the_owner_approves_a_trusted_space_s_proposal_with_their_passkey_here() {
    pollster::block_on(async {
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
        for id in ["00aa", "00bb"] {
            put_json(&b_state, &at::proposal(id), &proposal(id))
                .await
                .unwrap();
        }
        let owner = Owner::enrol(&a_state).await;
        let who = Who::Owner(owner.session.clone());

        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        let web = To {
            b: &b,
            calls: RefCell::default(),
            serial: RefCell::default(),
            exchanged: RefCell::default(),
            decided: RefCell::default(),
        };

        // The read says this space approves there.
        let reads = a.peer_reads(&web, &env(1)).await;
        assert!(reads[0].approver, "{reads:?}");

        // Approve 00aa: the passkey here, the decision there.
        let target = json!({"platform": "home-b.example.test", "space": "home-b", "id": "00aa", "digest": "d1", "kind": "plan"});
        let body = serde_json::to_vec(&target).unwrap();
        let begun = a
            .remote_decision(&who, &post(fed::REMOTE_BEGIN, &body), &web, &env(2))
            .await
            .expect("answered");
        let (status, options) = json_of(&begun);
        assert_eq!(status, 200, "{options}");
        let mut finish = target.clone();
        finish["assertion"] = owner.answer(&options, 1);
        let body = serde_json::to_vec(&finish).unwrap();
        let done = a
            .remote_decision(&who, &post(fed::REMOTE_FINISH, &body), &web, &env(3))
            .await
            .expect("answered");
        let (status, answer) = json_of(&done);
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["status"], "approved, queued");
        let (kept, _) = get_json::<_, Proposal>(&b_state, &at::proposal("00aa"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(kept.status, Status::Approved);
        let approval = kept.approval.clone().unwrap();
        assert_eq!(approval.person, "owner@home-a.example.test");
        assert_eq!(approval.credential, "remote:home-a.example.test");
        // Bound as the executor checks it before it runs.
        assert_eq!(approval.binding, b.binding(&approval.person, &kept).0);
        assert_eq!(b.take_queued(), vec!["00aa".to_owned()]);

        // The same passkey answer again is refused: its challenge was taken.
        let again = a
            .remote_decision(&who, &post(fed::REMOTE_FINISH, &body), &web, &env(4))
            .await
            .unwrap();
        assert_eq!(json_of(&again).0, 403);

        // The signed approval sent again is refused there, as a name never given: seen once.
        let replay = web.decided.borrow().clone();
        let mut req = post(fed::APPROVE, &replay);
        req.origin = None;
        assert!(matches!(
            b.federation(&req, &env(40)).await,
            Some(Federated::Refused(_))
        ));

        // A digest that is not the proposal's is refused there, and says why.
        let stale = json!({"platform": "home-b.example.test", "space": "home-b", "id": "00bb", "digest": "d-old", "kind": "plan"});
        let body = serde_json::to_vec(&stale).unwrap();
        let begun = a
            .remote_decision(&who, &post(fed::REMOTE_BEGIN, &body), &web, &env(5))
            .await
            .unwrap();
        let mut finish = stale.clone();
        finish["assertion"] = owner.answer(&json_of(&begun).1, 2);
        let body = serde_json::to_vec(&finish).unwrap();
        let refused = a
            .remote_decision(&who, &post(fed::REMOTE_FINISH, &body), &web, &env(6))
            .await
            .unwrap();
        let (status, why) = json_of(&refused);
        assert_eq!(status, 409, "{why}");
        assert!(why["error"].as_str().unwrap().contains("digest"), "{why}");

        // Rejecting takes the session alone.
        let reject = json!({"platform": "home-b.example.test", "space": "home-b", "id": "00bb", "digest": "d1", "kind": "plan"});
        let body = serde_json::to_vec(&reject).unwrap();
        let r = a
            .remote_decision(&who, &post(fed::REMOTE_REJECT, &body), &web, &env(7))
            .await
            .unwrap();
        assert_eq!(json_of(&r).0, 200);
        let (kept, _) = get_json::<_, Proposal>(&b_state, &at::proposal("00bb"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(kept.status, Status::Rejected);
        assert!(b.take_queued().is_empty());

        // Not from the console's origin, or not the owner: nothing is sent.
        let mut elsewhere = post(fed::REMOTE_REJECT, &body);
        elsewhere.origin = Some("https://example.test");
        let r = a
            .remote_decision(&who, &elsewhere, &web, &env(8))
            .await
            .unwrap();
        assert_eq!(json_of(&r).0, 403);
        assert!(
            a.remote_decision(
                &Who::Nobody,
                &post(fed::REMOTE_REJECT, &body),
                &web,
                &env(8)
            )
            .await
            .is_none()
        );
    });
}

#[test]
fn a_decision_from_a_space_that_is_not_an_approver_is_refused() {
    pollster::block_on(async {
        let a_cfg = config(
            "home-a",
            &record("home-a", "home-b", &public(&SECRET_B), ACCEPT),
            None,
        );
        // home-b shares its reads, and names no approvers.
        let b_cfg = config(
            "home-b",
            &record("home-b", "home-a", &public(&SECRET_A), SHARE),
            None,
        );
        let (a_state, b_state) = (Memory::default(), Memory::default());
        *a_state.now_ms.borrow_mut() = NOW;
        put_json(&b_state, &at::proposal("00aa"), &proposal("00aa"))
            .await
            .unwrap();
        let owner = Owner::enrol(&a_state).await;
        let who = Who::Owner(owner.session.clone());
        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        let web = To {
            b: &b,
            calls: RefCell::default(),
            serial: RefCell::default(),
            exchanged: RefCell::default(),
            decided: RefCell::default(),
        };
        assert!(!a.peer_reads(&web, &env(1)).await[0].approver);

        let target = json!({"platform": "home-b.example.test", "space": "home-b", "id": "00aa", "digest": "d1", "kind": "plan"});
        let body = serde_json::to_vec(&target).unwrap();
        let begun = a
            .remote_decision(&who, &post(fed::REMOTE_BEGIN, &body), &web, &env(2))
            .await
            .unwrap();
        let mut finish = target.clone();
        finish["assertion"] = owner.answer(&json_of(&begun).1, 1);
        let body = serde_json::to_vec(&finish).unwrap();
        let r = a
            .remote_decision(&who, &post(fed::REMOTE_FINISH, &body), &web, &env(3))
            .await
            .unwrap();
        let (status, why) = json_of(&r);
        assert_eq!(status, 502, "{why}");
        let (kept, _) = get_json::<_, Proposal>(&b_state, &at::proposal("00aa"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(kept.status, Status::Pending);
    });
}

/// home-b headless: no page and no passkeys of its own, home-a's owner its one approver. The
/// remote approval is taken and queued as on a console with a page; home-b's own owner's
/// routes answer nothing.
#[test]
fn a_headless_space_is_approved_from_its_approver_s_console() {
    pollster::block_on(async {
        let a_cfg = config(
            "home-a",
            &record("home-a", "home-b", &public(&SECRET_B), ACCEPT),
            None,
        );
        let shared = record("home-b", "home-a", &public(&SECRET_A), SHARE);
        let headless = settings_with(
            "home-b",
            "approvers = [\"owner:home-a@home-a.example.test\"]",
        )
        .replace("console = true", "console = \"headless\"");
        let b_cfg = config_of("home-b", &shared, Some(FORWARD), &headless);
        assert!(b_cfg.headless());
        let (a_state, b_state) = (Memory::default(), Memory::default());
        *a_state.now_ms.borrow_mut() = NOW;
        *b_state.now_ms.borrow_mut() = NOW;
        put_json(&b_state, &at::proposal("00aa"), &proposal("00aa"))
            .await
            .unwrap();
        let owner = Owner::enrol(&a_state).await;
        let who = Who::Owner(owner.session.clone());
        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        let web = To {
            b: &b,
            calls: RefCell::default(),
            serial: RefCell::default(),
            exchanged: RefCell::default(),
            decided: RefCell::default(),
        };
        let reads = a.peer_reads(&web, &env(1)).await;
        assert!(reads[0].approver, "{reads:?}");

        let target = json!({"platform": "home-b.example.test", "space": "home-b", "id": "00aa", "digest": "d1", "kind": "plan"});
        let body = serde_json::to_vec(&target).unwrap();
        let begun = a
            .remote_decision(&who, &post(fed::REMOTE_BEGIN, &body), &web, &env(2))
            .await
            .expect("answered");
        let mut finish = target.clone();
        finish["assertion"] = owner.answer(&json_of(&begun).1, 1);
        let body = serde_json::to_vec(&finish).unwrap();
        let done = a
            .remote_decision(&who, &post(fed::REMOTE_FINISH, &body), &web, &env(3))
            .await
            .expect("answered");
        let (status, answer) = json_of(&done);
        assert_eq!(status, 200, "{answer}");
        let (kept, _) = get_json::<_, Proposal>(&b_state, &at::proposal("00aa"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(kept.status, Status::Approved);
        assert_eq!(kept.approval.unwrap().person, "owner@home-a.example.test");
        assert_eq!(b.take_queued(), vec!["00aa".to_owned()]);

        // home-b's own owner's routes answer nothing: no page to approve or reject on.
        let r = Req {
            origin: Some("https://home-b.example.test"),
            ..post("/_pigeon/console/reject", br#"{"id":"00aa"}"#)
        };
        assert!(b.route(&who, &r, &env(4)).await.is_none());
    });
}

const ACCEPT_KEYS: &str = r#"
[[accept]]
peer = "home-b@home-b.example.test"
person = "owner"
app = "console"
tools = ["web.console.proposals", "web.console.proposers"]
"#;

const SHARE_KEYS: &str = r#"
[[share]]
peer = "home-a@home-a.example.test"
person = "owner"
app = "console"
tools = ["web.console.proposals", "web.console.account", "web.console.proposers"]
"#;

const APPROVER: &str = "approvers = [\"owner:home-a@home-a.example.test\"]";

/// A proposer key as the command line makes one, from `seed`, and its hash.
fn proposer_key(seed: u8) -> (String, String) {
    let key = format!(
        "{}{}",
        crate::console::auth::PROPOSER_PREFIXES[0],
        pigeon_identity_passkeys::b64url(&[seed; 32])
    );
    let h = pigeon_web_console::host::hash(&key);
    (key, h)
}

/// home-a's console, accepting home-b's proposals and keys, with its trust key.
fn home_a() -> Config {
    config(
        "home-a",
        &record("home-a", "home-b", &public(&SECRET_B), ACCEPT_KEYS),
        None,
    )
}

/// home-b sharing its keys, with `extra` in its settings; headless when they name approvers.
fn home_b(extra: &str) -> Config {
    let shared = record("home-b", "home-a", &public(&SECRET_A), SHARE_KEYS);
    let mut settings = settings_with("home-b", extra);
    if !extra.is_empty() {
        settings = settings.replace("console = true", "console = \"headless\"");
    }
    config_of("home-b", &shared, Some(FORWARD), &settings)
}

/// The owner's ceremony for `body` on home-a: begin, their passkey (counted `count`), finish.
async fn ceremony(
    a: &Console<'_, Memory, NoApi>,
    owner: &Owner,
    web: &To<'_>,
    body: Value,
    count: u32,
) -> (u16, Value) {
    let who = Who::Owner(owner.session.clone());
    let b = serde_json::to_vec(&body).unwrap();
    let begun = a
        .remote_decision(
            &who,
            &post(fed::REMOTE_PROPOSER_BEGIN, &b),
            web,
            &env(10 + 2 * count as u8),
        )
        .await
        .expect("answered");
    let (status, begun) = json_of(&begun);
    if status != 200 {
        return (status, begun);
    }
    let mut finish = body.clone();
    finish["expires_ms"] = begun["expires_ms"].clone();
    finish["assertion"] = owner.answer(&begun["options"], count);
    let f = serde_json::to_vec(&finish).unwrap();
    let done = a
        .remote_decision(
            &who,
            &post(fed::REMOTE_PROPOSER_FINISH, &f),
            web,
            &env(11 + 2 * count as u8),
        )
        .await
        .expect("answered");
    json_of(&done)
}

fn issue_body(h: &str, label: &str) -> Value {
    let request = fed::ProposerRequest::new("home-b", "home-b.example.test", h, label)
        .unwrap()
        .text();
    json!({"platform": "home-b.example.test", "space": "home-b", "request": request})
}

fn revoke_body(id: &str) -> Value {
    json!({"platform": "home-b.example.test", "space": "home-b", "id": id})
}

/// Who `key` is on `b`, and what its status read answers.
async fn as_proposer(b: &Console<'_, Memory, NoApi>, key: &str) -> (Who, Option<u16>) {
    let auth = format!("Bearer {key}");
    let req = Req {
        method: "GET",
        path: crate::console::STATUS,
        cookie: None,
        authorization: Some(&auth),
        origin: None,
        body: b"",
    };
    let who = b.who(&req, NOW + 1).await;
    let status = b.route(&who, &req, &env(60)).await.map(|r| r.status());
    (who, status)
}

/// home-a's owner issues a proposer key to headless home-b, whose one approver they are: only
/// the key's hash crosses, home-b keeps it and the key proposes there; the read lists it by
/// id; revoked by that id, it stops. A replay, or an approval sent as a key, is refused there.
#[test]
fn an_approver_issues_a_proposer_key_to_a_headless_space_and_revokes_it() {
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

        // Before: no keys, and the key is nobody there.
        let (key, h) = proposer_key(9);
        let id = h[..12].to_owned();
        assert_eq!(as_proposer(&b, &key).await, (Who::Nobody, None));
        let reads = a.peer_reads(&web, &env(1)).await;
        assert!(reads[0].errors.is_empty(), "{:?}", reads[0].errors);
        assert_eq!(reads[0].proposers.as_deref(), Some(&[][..]));

        // Issue: the passkey here, the hash there.
        let (status, answer) = ceremony(&a, &owner, &web, issue_body(&h, "laptop"), 1).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            (answer["id"].as_str(), answer["status"].as_str()),
            (Some(id.as_str()), Some("added"))
        );
        let sent = String::from_utf8(web.decided.borrow().clone()).unwrap();
        assert!(!sent.contains(&key));
        let (kept, _) =
            get_json::<_, pigeon_web_console::host::Proposer>(&b_state, &at::proposer(&h))
                .await
                .unwrap()
                .expect("kept by its hash");
        assert_eq!(kept.label, "laptop");
        assert!(!kept.revoked);
        assert_eq!(kept.expires_ms, NOW + crate::console::PROPOSER_TTL_MS);
        assert_eq!(
            as_proposer(&b, &key).await,
            (Who::Proposer { id: id.clone() }, Some(200))
        );
        let audits = b_audit.list("").await.unwrap();
        assert_eq!(audits.len(), 1);
        let (rec, _) = get_json::<_, Value>(&b_audit, &audits[0].key)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rec["kind"], "proposer_key");
        assert_eq!(rec["by"], "owner@home-a.example.test");
        assert_eq!(rec["approve"], true);

        // The read names it by its id, never its hash.
        let reads = a.peer_reads(&web, &env(4)).await;
        assert!(reads[0].errors.is_empty(), "{:?}", reads[0].errors);
        let ks = reads[0].proposers.as_ref().expect("proposers");
        assert_eq!(ks.len(), 1);
        assert_eq!(
            (ks[0].id.as_str(), ks[0].label.as_str(), ks[0].revoked),
            (id.as_str(), "laptop", false)
        );
        let text = serde_json::to_string(&reads).unwrap();
        assert!(!text.contains(&h) && !text.contains(&h[..13]), "{text}");
        assert!(reads[0].account.is_none(), "not accepted");

        // The signed key sent again is refused there, as a name never given: seen once.
        let replay = web.decided.borrow().clone();
        let mut req = post(fed::PROPOSER, &replay);
        req.origin = None;
        assert!(matches!(
            b.federation(&req, &env(40)).await,
            Some(Federated::Refused(_))
        ));

        // An approval, signed with the same trust key, is not a proposer key.
        let decision = approval::Decision {
            person: "owner".into(),
            space: "home-a".into(),
            target: "home-b".into(),
            approval: "00aa".into(),
            digest: "d1".into(),
            approve: true,
            passkey: true,
        };
        let claims =
            approval::Claims::new(&env(41), ORIGIN_A, "https://home-b.example.test", &decision);
        let kid = pigeon_spaces::trust::key_id(&public(&SECRET_A));
        let signed = approval::sign(&SECRET_A, &kid, &claims).unwrap();
        let body = serde_json::to_vec(&fed::Proposer { assertion: signed }).unwrap();
        let mut req = post(fed::PROPOSER, &body);
        req.origin = None;
        assert!(matches!(
            b.federation(&req, &env(42)).await,
            Some(Federated::Refused(_))
        ));

        // Revoke it by its id: the key stops.
        let (status, answer) = ceremony(&a, &owner, &web, revoke_body(&id), 2).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["status"], "revoked");
        let (kept, _) =
            get_json::<_, pigeon_web_console::host::Proposer>(&b_state, &at::proposer(&h))
                .await
                .unwrap()
                .unwrap();
        assert!(kept.revoked);
        assert_eq!(as_proposer(&b, &key).await, (Who::Nobody, None));
        assert_eq!(b_audit.list("").await.unwrap().len(), 2);
        let reads = a.peer_reads(&web, &env(5)).await;
        assert!(reads[0].proposers.as_ref().unwrap()[0].revoked);

        // An id no key has is refused there, and says why.
        let (status, why) = ceremony(&a, &owner, &web, revoke_body("0123456789ab"), 3).await;
        assert_eq!(status, 409, "{why}");
        assert!(
            why["error"].as_str().unwrap().contains("no proposer key"),
            "{why}"
        );

        // A request for another space is refused here, before any passkey.
        let other = fed::ProposerRequest::new("home-c", "home-b.example.test", &h, "")
            .unwrap()
            .text();
        let body = json!({"platform": "home-b.example.test", "space": "home-b", "request": other});
        let (status, _) = ceremony(&a, &owner, &web, body, 4).await;
        assert_eq!(status, 400);
    });
}

/// A space whose settings do not name home-a's owner as an approver refuses its keys, as the
/// gate: home-a's owner hears it was refused there, and nothing is kept.
#[test]
fn a_proposer_key_from_a_space_that_is_not_an_approver_is_refused() {
    pollster::block_on(async {
        let a_state = Memory::default();
        let a_cfg = home_a();
        let b_cfg = home_b("");
        let b_state = Memory::default();
        *a_state.now_ms.borrow_mut() = NOW;
        let owner = Owner::enrol(&a_state).await;
        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        let web = To::new(&b);
        let (key, h) = proposer_key(9);
        let (status, why) = ceremony(&a, &owner, &web, issue_body(&h, "laptop"), 1).await;
        assert_eq!(status, 502, "{why}");
        assert!(b_state.list(at::PROPOSERS).await.unwrap().is_empty());
        assert_eq!(as_proposer(&b, &key).await, (Who::Nobody, None));
    });
}

/// At most [`MAX_PROPOSERS`] keys are live at once: revoked and ended ones do not count, a
/// hash kept already is refused, and one past the cap waits for a revocation.
#[test]
fn a_space_keeps_at_most_so_many_live_proposer_keys() {
    pollster::block_on(async {
        let a_state = Memory::default();
        let a_cfg = home_a();
        let b_cfg = home_b(APPROVER);
        let b_state = Memory::default();
        *a_state.now_ms.borrow_mut() = NOW;
        *b_state.now_ms.borrow_mut() = NOW;
        let kept = |expires_ms: i64, revoked: bool| pigeon_web_console::host::Proposer {
            label: String::new(),
            created_ms: NOW - 10,
            expires_ms,
            revoked,
        };
        for n in 0..MAX_PROPOSERS as u8 - 1 {
            let (_, h) = proposer_key(100 + n);
            put_json(&b_state, &at::proposer(&h), &kept(NOW + 1_000, false))
                .await
                .unwrap();
        }
        let (_, ended) = proposer_key(1);
        put_json(&b_state, &at::proposer(&ended), &kept(NOW, false))
            .await
            .unwrap();
        let (_, revoked) = proposer_key(2);
        put_json(&b_state, &at::proposer(&revoked), &kept(NOW + 1_000, true))
            .await
            .unwrap();
        let owner = Owner::enrol(&a_state).await;
        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        let web = To::new(&b);

        let (_, h1) = proposer_key(9);
        let (status, answer) = ceremony(&a, &owner, &web, issue_body(&h1, "eighth"), 1).await;
        assert_eq!(status, 200, "{answer}");
        let (status, why) = ceremony(&a, &owner, &web, issue_body(&h1, "again"), 2).await;
        assert_eq!(status, 409, "{why}");
        assert!(why["error"].as_str().unwrap().contains("already"), "{why}");
        let (_, h2) = proposer_key(10);
        let (status, why) = ceremony(&a, &owner, &web, issue_body(&h2, "ninth"), 3).await;
        assert_eq!(status, 409, "{why}");
        assert!(
            why["error"].as_str().unwrap().contains("revoke one first"),
            "{why}"
        );
        assert!(
            get_json::<_, Value>(&b_state, &at::proposer(&h2))
                .await
                .unwrap()
                .is_none()
        );

        // One revoked, the next is taken.
        let (status, _) = ceremony(&a, &owner, &web, revoke_body(&h1[..12]), 4).await;
        assert_eq!(status, 200);
        let (status, answer) = ceremony(&a, &owner, &web, issue_body(&h2, "ninth"), 5).await;
        assert_eq!(status, 200, "{answer}");
    });
}

/// A peer that does not share its keys (or runs an older runtime) refuses that read alone:
/// its proposals are still read, and the error names the read.
#[test]
fn a_peer_that_does_not_answer_the_keys_read_still_answers_the_others() {
    pollster::block_on(async {
        let a_cfg = home_a();
        let b_cfg = config(
            "home-b",
            &record("home-b", "home-a", &public(&SECRET_A), SHARE),
            None,
        );
        let (a_state, b_state) = (Memory::default(), Memory::default());
        *b_state.now_ms.borrow_mut() = NOW;
        put_json(&b_state, &at::proposal("p1"), &proposal("p1"))
            .await
            .unwrap();
        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        let web = To::new(&b);
        let reads = a.peer_reads(&web, &env(1)).await;
        let r = &reads[0];
        assert!(r.proposers.is_none());
        assert_eq!(r.proposals.as_ref().map(Vec::len), Some(1));
        assert_eq!(r.errors.len(), 1, "{:?}", r.errors);
        assert!(r.errors[0].starts_with("proposers"), "{:?}", r.errors);
    });
}

/// The owner removes a passkey with another one they keep: the passkey goes, and every
/// session signed in with it; the last one is never removed.
#[test]
fn a_passkey_is_removed_with_another_and_never_the_last() {
    use crate::console::{PASSKEY_REMOVE_BEGIN, PASSKEY_REMOVE_FINISH};
    use pigeon_web_console::host::{Stored, hash};
    pollster::block_on(async {
        let cfg = config(
            "home-a",
            &record("home-a", "home-b", &public(&SECRET_B), ACCEPT),
            None,
        );
        let state = Memory::default();
        let a = Console::new(&cfg, &state, &state, &NoApi);
        let owner = Owner::enrol(&state).await;
        let (mut other, _) = get_json::<_, Stored>(&state, &at::passkey(&hash("cred-a")))
            .await
            .unwrap()
            .unwrap();
        other.credential.id = "cred-b".into();
        put_json(&state, &at::passkey(&hash("cred-b")), &other)
            .await
            .unwrap();
        a.new_session(&env(5), "owner", "cred-b").await.unwrap();
        a.new_session(&env(6), "owner", "cred-a").await.unwrap();
        let who = Who::Owner(owner.session.clone());
        let ask = |id: &str| serde_json::to_vec(&json!({ "id": id })).unwrap();

        let body = ask("cred-b");
        let begun = a
            .route(&who, &post(PASSKEY_REMOVE_BEGIN, &body), &env(7))
            .await
            .expect("answered");
        let (status, options) = json_of(&begun);
        assert_eq!(status, 200, "{options}");
        // An answer to another challenge is refused, and nothing goes.
        let mut wrong = options.clone();
        wrong["challenge"] = json!("AAAA");
        let body =
            serde_json::to_vec(&json!({"id": "cred-b", "assertion": owner.answer(&wrong, 1)}))
                .unwrap();
        let r = a
            .route(&who, &post(PASSKEY_REMOVE_FINISH, &body), &env(8))
            .await
            .unwrap();
        assert_eq!(json_of(&r).0, 403);
        assert!(state.has(&at::passkey(&hash("cred-b"))).await.unwrap());

        let body =
            serde_json::to_vec(&json!({"id": "cred-b", "assertion": owner.answer(&options, 1)}))
                .unwrap();
        let done = a
            .route(&who, &post(PASSKEY_REMOVE_FINISH, &body), &env(9))
            .await
            .unwrap();
        assert_eq!(json_of(&done).0, 200, "{:?}", json_of(&done).1);
        assert!(!state.has(&at::passkey(&hash("cred-b"))).await.unwrap());
        assert_eq!(
            state.list(at::SESSIONS).await.unwrap().len(),
            1,
            "the session signed in with it ended; the other kept"
        );

        // The last one: never. Another person's or no passkey: not found.
        let body = ask("cred-a");
        let r = a
            .route(&who, &post(PASSKEY_REMOVE_BEGIN, &body), &env(10))
            .await
            .unwrap();
        assert_eq!(json_of(&r).0, 409);
        let body = ask("cred-x");
        let r = a
            .route(&who, &post(PASSKEY_REMOVE_BEGIN, &body), &env(11))
            .await
            .unwrap();
        assert_eq!(json_of(&r).0, 404);
        // Not from the console's origin: refused before anything.
        let mut req = post(PASSKEY_REMOVE_BEGIN, &body);
        req.origin = None;
        assert_eq!(
            json_of(&a.route(&who, &req, &env(12)).await.unwrap()).0,
            403
        );
    });
}

mod secrets;
