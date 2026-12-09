//! The contract between Workers, as declarations (design.md, "`kit::wire`").
//!
//! Contract 2: a Worker's [`Manifest`] is a list of [`Declaration`]s; a [`Call`] is addressed
//! to a tool in a space; a [`Propose`] files subjects for approval; an [`Answer`] is a value or
//! [`Problems`]. Every request carries its signed caller ([`Signed`]) inside the message,
//! HMAC-bound to the operation and the whole canonical message, good for a minute.
//!
//! Contract 1 (the platform's `pigeon-contract`) is still accepted while Workers move: [`v1`]
//! holds its header signing (`X-Pigeon-Caller`), its answers and its manifests, read into the
//! contract 2 shapes where they map.
//!
//! The rule: fields are only added, unknown fields are ignored, and this contract and the one
//! before it are accepted ([`accepts`]). Golden JSON fixtures of every message, both
//! contracts, are parsed in this crate's tests.
//!
//! ```
//! use pigeon_kit_address::Address;
//! use pigeon_kit_env::Env;
//! use pigeon_kit_wire::{Call, open, seal};
//! use serde_json::json;
//!
//! let key = b"example-caller-key";
//! let env = Env::test();
//! let mut call = Call::new(Address::new("home-a", "email.backfill", "runs"), json!({"limit": 5}));
//! seal(key, &env, json!({"person": "person-b"}), None, &mut call);
//! assert!(open(key, &call, env.now_ms + 1_000, None).is_ok());
//! call.args = json!({"limit": 500});
//! assert_eq!(open(key, &call, env.now_ms, None).unwrap_err().codes(), ["wire.bad_signature"]);
//! ```
#![forbid(unsafe_code)]

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use pigeon_kit_address::Address;
use pigeon_kit_change::{Subject, canonical};
use pigeon_kit_declare::Declaration;
use pigeon_kit_env::Env;
use pigeon_kit_problem::{Problem, Problems, codes};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};
use sha2::Sha256;

pub mod v1;

/// The contract version this build speaks. 2: manifests are declarations.
pub const CONTRACT: u32 = 2;

/// How long a signed caller stays good, in milliseconds.
pub const MAX_AGE_MS: i64 = 60_000;

/// How far ahead of this clock a signature may be dated, in milliseconds.
pub const SKEW_MS: i64 = 5_000;

/// The version of the signed Worker context.
pub const WORKER_CONTEXT_VERSION: u32 = 1;

/// Whether a peer speaking `version` is understood: this contract or the one before it.
pub fn accepts(version: u32) -> bool {
    (CONTRACT.saturating_sub(1)..=CONTRACT).contains(&version)
}

/// What a Worker offers: the contract it speaks, its build, and its capabilities'
/// declarations. The host adds them to its offer with `Placement::Remote`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub contract: u32,
    /// The Worker's script name.
    pub worker: String,
    /// The commit it was built from.
    #[serde(default)]
    pub commit: String,
    #[serde(default)]
    pub declarations: Vec<Declaration>,
}

impl Manifest {
    /// A manifest of this contract.
    pub fn new(
        worker: impl Into<String>,
        commit: impl Into<String>,
        declarations: Vec<Declaration>,
    ) -> Self {
        Manifest {
            contract: CONTRACT,
            worker: worker.into(),
            commit: commit.into(),
            declarations,
        }
    }
}

/// The authenticated destination of a call, and the space it is bound to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerContext {
    pub version: u32,
    /// The receiver's Worker name.
    pub recipient: String,
    /// The space the call is bound to, when the sender selected one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<String>,
}

impl WorkerContext {
    pub fn new(recipient: &str, space: Option<&str>) -> Self {
        WorkerContext {
            version: WORKER_CONTEXT_VERSION,
            recipient: recipient.into(),
            space: space.map(str::to_owned),
        }
    }
}

/// The signed caller a request carries: who is calling, when, a nonce, the optional Worker
/// context, and the tag over the whole message.
///
/// The nonce makes each signature unique; it is not a replay defence. Signed requests travel
/// over private service bindings and expire [`MAX_AGE_MS`] after signing; a party able to
/// replay one within that window already holds the key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Signed {
    /// Who is calling, as the host serializes its caller (person, app); null for none.
    #[serde(default)]
    pub caller: Value,
    /// When it was signed, UTC milliseconds.
    #[serde(default)]
    pub iat: i64,
    /// When it stops being good.
    #[serde(default)]
    pub exp: i64,
    #[serde(default)]
    pub nonce: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<WorkerContext>,
    /// base64url(HMAC-SHA256) over the operation and the canonical message with this field
    /// empty.
    #[serde(default)]
    pub tag: String,
}

impl Signed {
    /// The space the signed context binds, when present.
    pub fn space(&self) -> Option<&str> {
        self.context.as_ref().and_then(|c| c.space.as_deref())
    }

    /// Refuses a request whose space differs from the signed one (when one is signed).
    pub fn check_space(&self, space: Option<&str>) -> Result<(), Problems> {
        match self.space() {
            Some(expected) if space != Some(expected) => Err(space_mismatch()),
            _ => Ok(()),
        }
    }

    /// Refuses unless the signed context binds exactly `space`.
    pub fn require_space(&self, space: &str) -> Result<(), Problems> {
        if self.space() == Some(space) {
            Ok(())
        } else {
            Err(space_mismatch())
        }
    }
}

fn space_mismatch() -> Problems {
    refused(
        codes::wire::SPACE_MISMATCH,
        "the request does not match the signed space",
    )
}

pub(crate) fn refused(code: pigeon_kit_problem::Code, message: &str) -> Problems {
    Problems::one(Problem::error(code, message))
}

/// A request to run a tool.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub to: Address,
    #[serde(default)]
    pub args: Value,
    #[serde(default)]
    pub caller: Signed,
}

impl Call {
    /// An unsigned call; [`seal`] signs it.
    pub fn new(to: Address, args: Value) -> Self {
        Call {
            to,
            args,
            caller: Signed::default(),
        }
    }
}

/// A request to file subjects for approval (was contract 1's `approval` op).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Propose {
    pub subjects: Vec<Subject>,
    #[serde(default)]
    pub caller: Signed,
}

impl Propose {
    /// An unsigned proposal; [`seal`] signs it.
    pub fn new(subjects: Vec<Subject>) -> Self {
        Propose {
            subjects,
            caller: Signed::default(),
        }
    }
}

/// A signed request: what [`seal`] and [`open`] work on.
pub trait Message: Serialize {
    /// The operation it is: part of what the tag covers, so a call cannot pass as a proposal.
    const OP: &'static str;
    fn caller(&self) -> &Signed;
    fn caller_mut(&mut self) -> &mut Signed;
}

impl Message for Call {
    const OP: &'static str = "call";
    fn caller(&self) -> &Signed {
        &self.caller
    }
    fn caller_mut(&mut self) -> &mut Signed {
        &mut self.caller
    }
}

impl Message for Propose {
    const OP: &'static str = "propose";
    fn caller(&self) -> &Signed {
        &self.caller
    }
    fn caller_mut(&mut self) -> &mut Signed {
        &mut self.caller
    }
}

fn mac<M: Message>(key: &[u8], msg: &M) -> Hmac<Sha256> {
    let mut v = serde_json::to_value(msg).unwrap_or(Value::Null);
    if let Some(c) = v.get_mut("caller").and_then(Value::as_object_mut) {
        c.insert("tag".into(), Value::String(String::new()));
    }
    // HMAC takes a key of any length.
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key)
        .unwrap_or_else(|_| <Hmac<Sha256> as Mac>::new(&Default::default()));
    m.update(b"pigeon-wire-v2\n");
    m.update(M::OP.as_bytes());
    m.update(b"\n");
    m.update(canonical(&v).as_bytes());
    m
}

/// Signs `msg` as `caller`, at `env.now_ms`, with a nonce from `env` and an optional Worker
/// context; good for [`MAX_AGE_MS`].
pub fn seal<M: Message>(
    key: &[u8],
    env: &Env,
    caller: Value,
    context: Option<WorkerContext>,
    msg: &mut M,
) {
    *msg.caller_mut() = Signed {
        caller,
        iat: env.now_ms,
        exp: env.now_ms.saturating_add(MAX_AGE_MS),
        nonce: hex::encode(env.bytes::<16>("kit.wire.nonce")),
        context,
        tag: String::new(),
    };
    let tag = mac(key, msg).finalize().into_bytes();
    msg.caller_mut().tag = URL_SAFE_NO_PAD.encode(tag);
}

/// Checks `msg`'s signed caller at `now_ms`: the tag over the operation and the message, the
/// time window, and the Worker context. A receiver that knows its own Worker name passes it as
/// `recipient`; one that does not refuses any message with a context (it cannot check the
/// audience). Refusals are `wire.*` problems.
pub fn open<'m, M: Message>(
    key: &[u8],
    msg: &'m M,
    now_ms: i64,
    recipient: Option<&str>,
) -> Result<&'m Signed, Problems> {
    let signed = msg.caller();
    if signed.tag.is_empty() {
        return Err(refused(
            codes::wire::MISSING,
            "the request carries no signed caller",
        ));
    }
    let tag = URL_SAFE_NO_PAD.decode(&signed.tag).map_err(|_| {
        refused(
            codes::wire::MALFORMED,
            "the signed caller's tag is malformed",
        )
    })?;
    mac(key, msg)
        .verify_slice(&tag)
        .map_err(|_| refused(codes::wire::BAD_SIGNATURE, "the caller's signature is bad"))?;
    check_window(signed.iat, signed.exp, now_ms)?;
    match (&signed.context, recipient) {
        (None, _) => {}
        (Some(_), None) => {
            return Err(refused(
                codes::wire::WRONG_RECIPIENT,
                "the request is bound to a recipient this receiver cannot check",
            ));
        }
        (Some(c), Some(me)) => {
            if c.version != WORKER_CONTEXT_VERSION
                || c.recipient.is_empty()
                || c.space
                    .as_deref()
                    .is_some_and(|s| !pigeon_kit_address::valid_space_id(s))
                || (c.space.is_some() && signed.caller.is_null())
            {
                return Err(refused(
                    codes::wire::BAD_CONTEXT,
                    "the signed Worker context is invalid",
                ));
            }
            if me.is_empty() || c.recipient != me {
                return Err(refused(
                    codes::wire::WRONG_RECIPIENT,
                    "the signed recipient does not match this Worker",
                ));
            }
        }
    }
    Ok(signed)
}

/// The time rules both contracts share.
pub(crate) fn check_window(iat: i64, exp: i64, now_ms: i64) -> Result<(), Problems> {
    if now_ms < iat.saturating_sub(SKEW_MS) {
        return Err(refused(
            codes::wire::FROM_THE_FUTURE,
            "the caller's signature is dated in the future",
        ));
    }
    if now_ms > exp || exp.saturating_sub(iat) > MAX_AGE_MS {
        return Err(refused(
            codes::wire::EXPIRED,
            "the caller's signature has expired",
        ));
    }
    Ok(())
}

/// An answer: a value, or the problems that refused it.
///
/// On the wire: `{"ok": value}` or `{"problems": [...]}`.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub result: Result<Value, Problems>,
}

impl Answer {
    pub fn ok(value: Value) -> Self {
        Answer { result: Ok(value) }
    }

    pub fn refused(problems: Problems) -> Self {
        Answer {
            result: Err(problems),
        }
    }

    /// The value, decoded as `T`; problems pass through, and a value that does not decode is
    /// `wire.bad_request`.
    pub fn decode<T: DeserializeOwned>(self) -> Result<T, Problems> {
        let v = self.result?;
        serde_json::from_value(v).map_err(|e| {
            refused(
                codes::wire::BAD_REQUEST,
                &format!("the answer does not decode: {e}"),
            )
        })
    }
}

impl From<Result<Value, Problems>> for Answer {
    fn from(result: Result<Value, Problems>) -> Self {
        Answer { result }
    }
}

impl Serialize for Answer {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match &self.result {
            Ok(v) => json!({ "ok": v }).serialize(s),
            Err(p) => json!({ "problems": p }).serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for Answer {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        if let Some(p) = v.get("problems") {
            let problems: Problems =
                serde_json::from_value(p.clone()).map_err(serde::de::Error::custom)?;
            return Ok(Answer::refused(problems));
        }
        match v.get("ok") {
            Some(ok) => Ok(Answer::ok(ok.clone())),
            None => Err(serde::de::Error::custom("an answer has `ok` or `problems`")),
        }
    }
}

/// A manifest from a peer of either accepted contract.
#[derive(Clone, Debug, PartialEq)]
pub enum AnyManifest {
    V1(v1::Manifest),
    V2(Manifest),
}

impl AnyManifest {
    /// Reads a manifest, refusing a contract this build does not accept (`wire.contract`).
    pub fn parse(v: &Value) -> Result<Self, Problems> {
        let contract = v
            .get("contract")
            .and_then(Value::as_u64)
            .and_then(|c| u32::try_from(c).ok())
            .ok_or_else(|| refused(codes::wire::BAD_REQUEST, "a manifest names its contract"))?;
        if !accepts(contract) {
            return Err(Problems::one(
                Problem::error(
                    codes::wire::CONTRACT,
                    format!(
                        "contract {contract} is not accepted: this build speaks {CONTRACT} and {}",
                        CONTRACT - 1
                    ),
                )
                .with("contract", contract)
                .with("speaks", CONTRACT),
            ));
        }
        let bad = |e: serde_json::Error| {
            refused(
                codes::wire::BAD_REQUEST,
                &format!("the manifest does not parse: {e}"),
            )
        };
        if contract == CONTRACT {
            serde_json::from_value(v.clone())
                .map(AnyManifest::V2)
                .map_err(bad)
        } else {
            serde_json::from_value(v.clone())
                .map(AnyManifest::V1)
                .map_err(bad)
        }
    }

    /// The Worker's name.
    pub fn worker(&self) -> &str {
        match self {
            AnyManifest::V1(m) => &m.worker,
            AnyManifest::V2(m) => &m.worker,
        }
    }
}

/// Whether `event` matches `pattern`: every key of the pattern object equals the event's. A
/// pattern that is not an object matches nothing; an empty object matches everything.
pub fn wants(pattern: &Value, event: &Value) -> bool {
    match pattern.as_object() {
        Some(map) => map.iter().all(|(key, value)| event.get(key) == Some(value)),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_kit_env::TEST_NOW_MS;

    const KEY: &[u8] = b"example-caller-key";

    fn call() -> Call {
        let mut c = Call::new(
            Address::new("home-a", "email.backfill", "runs"),
            json!({"limit": 5}),
        );
        seal(
            KEY,
            &Env::test(),
            json!({"person": "person-b"}),
            None,
            &mut c,
        );
        c
    }

    #[test]
    fn contracts() {
        assert!(accepts(2) && accepts(1));
        assert!(!accepts(0) && !accepts(3));
    }

    #[test]
    fn seal_and_open() {
        let c = call();
        let ok = open(KEY, &c, TEST_NOW_MS, None).unwrap();
        assert_eq!(ok.caller["person"], "person-b");
        let code = |r: Result<&Signed, Problems>| r.unwrap_err().codes()[0].to_owned();
        assert_eq!(
            code(open(b"other", &c, TEST_NOW_MS, None)),
            "wire.bad_signature"
        );
        assert_eq!(
            code(open(KEY, &c, TEST_NOW_MS + MAX_AGE_MS + 1, None)),
            "wire.expired"
        );
        assert_eq!(
            code(open(KEY, &c, TEST_NOW_MS - SKEW_MS - 1, None)),
            "wire.from_the_future"
        );
        let mut moved = c.clone();
        moved.to.space.id = "tenant-a".into();
        assert_eq!(
            code(open(KEY, &moved, TEST_NOW_MS, None)),
            "wire.bad_signature"
        );
        let mut stretched = c.clone();
        stretched.caller.exp += 1;
        assert_eq!(
            code(open(KEY, &stretched, TEST_NOW_MS, None)),
            "wire.bad_signature"
        );
        let mut bare = c.clone();
        bare.caller.tag.clear();
        assert_eq!(code(open(KEY, &bare, TEST_NOW_MS, None)), "wire.missing");
        bare.caller.tag = "!!".into();
        assert_eq!(code(open(KEY, &bare, TEST_NOW_MS, None)), "wire.malformed");
        // A call's tag does not pass as a proposal's.
        let mut p = Propose::new(vec![]);
        p.caller = c.caller.clone();
        assert_eq!(code(open(KEY, &p, TEST_NOW_MS, None)), "wire.bad_signature");
    }

    #[test]
    fn contexts() {
        let mut c = Call::new(Address::new("home-a", "site", "render"), json!({}));
        let ctx = WorkerContext::new("example-sites", Some("home-a"));
        seal(
            KEY,
            &Env::test(),
            json!({"person": "person-b"}),
            Some(ctx),
            &mut c,
        );
        let code = |r: Result<&Signed, Problems>| r.unwrap_err().codes()[0].to_owned();
        let s = open(KEY, &c, TEST_NOW_MS, Some("example-sites")).unwrap();
        assert!(s.check_space(Some("home-a")).is_ok());
        assert_eq!(
            s.check_space(Some("tenant-a")).unwrap_err().codes(),
            ["wire.space_mismatch"]
        );
        assert!(s.require_space("home-a").is_ok());
        assert_eq!(
            code(open(KEY, &c, TEST_NOW_MS, Some("other"))),
            "wire.wrong_recipient"
        );
        assert_eq!(
            code(open(KEY, &c, TEST_NOW_MS, None)),
            "wire.wrong_recipient"
        );
        let mut nobody = Call::new(Address::new("home-a", "site", "render"), json!({}));
        let ctx = WorkerContext::new("example-sites", Some("home-a"));
        seal(KEY, &Env::test(), Value::Null, Some(ctx), &mut nobody);
        assert_eq!(
            code(open(KEY, &nobody, TEST_NOW_MS, Some("example-sites"))),
            "wire.bad_context"
        );
    }

    #[test]
    fn answers() {
        let ok = Answer::ok(json!([1]));
        assert_eq!(serde_json::to_value(&ok).unwrap(), json!({"ok": [1]}));
        let no = Answer::refused(Problems::one(Problem::error(
            "wire.unknown_tool",
            "no such tool",
        )));
        let v = serde_json::to_value(&no).unwrap();
        assert_eq!(v["problems"][0]["code"], "wire.unknown_tool");
        assert_eq!(serde_json::from_value::<Answer>(v).unwrap(), no);
        assert!(serde_json::from_value::<Answer>(json!({"neither": 1})).is_err());
        assert_eq!(Answer::ok(json!(3)).decode::<u32>().unwrap(), 3);
        assert_eq!(
            Answer::ok(json!("x")).decode::<u32>().unwrap_err().codes(),
            ["wire.bad_request"]
        );
    }

    #[test]
    fn manifests_and_wants() {
        let m = Manifest::new("example-sites", "0000000", vec![]);
        let v = serde_json::to_value(&m).unwrap();
        assert!(matches!(
            AnyManifest::parse(&v).unwrap(),
            AnyManifest::V2(_)
        ));
        let old = json!({"contract": 1, "worker": "example-sites", "capabilities": []});
        assert_eq!(AnyManifest::parse(&old).unwrap().worker(), "example-sites");
        let p = AnyManifest::parse(&json!({"contract": 3, "worker": "x"})).unwrap_err();
        assert_eq!(p.codes(), ["wire.contract"]);
        assert!(wants(
            &json!({"kind": "mail"}),
            &json!({"kind": "mail", "id": 1})
        ));
        assert!(!wants(&json!({"kind": "mail"}), &json!({"kind": "push"})));
        assert!(wants(&json!({}), &json!({"x": 1})));
        assert!(!wants(&json!([]), &json!({})));
    }
}
