//! Two federating consoles in memory: home-a's owner reads home-b's proposals and account
//! through a token exchange, the reads stop when home-b stops sharing, and every refusal is
//! answered as the gate.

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

fn settings(me: &str) -> String {
    format!(
        r#"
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
    let s = settings(me);
    let space = Space::load(record, &s, &crate::space::offer(), &|_| None).expect("space");
    Config::new(
        &space,
        record,
        &s,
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

/// home-b's endpoints, reached as `fetch` would: the gate's refusal is a 404 with no JSON.
struct To<'a> {
    b: &'a Console<'a, Memory, NoApi>,
    calls: RefCell<Vec<String>>,
    serial: RefCell<u8>,
    /// The last exchange's body, to send again.
    exchanged: RefCell<Vec<u8>>,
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
            Some(Federated::AsTheGate(_)) => Ok((404, Value::Null)),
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
        // The forward address is never shared, nor who proposed it or its inputs.
        assert_eq!(ps[0].lines, vec![format!("forward mail to {ADDRESS}")]);
        let text = serde_json::to_string(&reads).unwrap();
        assert!(!text.contains(FORWARD) && !text.contains("proposer-k1"));
        assert!(!text.contains("the record"));
        assert!(r.account.is_some());
        assert_eq!(*web.calls.borrow(), vec![fed::TOKEN, fed::CALL, fed::CALL]);

        // home-b kept the token by its hash and the assertion's id as seen.
        assert_eq!(b_state.list(fed::TOKENS).await.unwrap().len(), 1);
        assert_eq!(b_state.list(SEEN).await.unwrap().len(), 1);

        // The same assertion again is refused, as the gate: seen once.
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
            Some(Federated::AsTheGate(_))
        ));
        // A second read signs a new one, and is answered.
        let again = a.peer_reads(&web, &env(2)).await;
        assert!(again[0].errors.is_empty(), "{:?}", again[0].errors);
        assert_eq!(b_state.list(SEEN).await.unwrap().len(), 2);

        // home-b stops sharing: the exchange is refused, as the gate.
        let unshared = record("home-b", "home-a", &public(&SECRET_A), "");
        let b2_cfg = config("home-b", &unshared, Some(FORWARD));
        let b2 = Console::new(&b2_cfg, &b_state, &b_state, &NoApi);
        let web2 = To {
            b: &b2,
            calls: RefCell::default(),
            serial: RefCell::new(50),
            exchanged: RefCell::default(),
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
            Some(Federated::AsTheGate(_))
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
        };
        assert!(b.peer_reads(&web, &env(1)).await.is_empty());
    });
}

#[test]
fn a_bad_body_or_a_get_is_refused_as_the_gate_or_not_answered() {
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
            Some(Federated::AsTheGate(_))
        ));
        req.method = "GET";
        assert!(b.federation(&req, &env(1)).await.is_none());
    });
}
