//! Contract 1, as the platform's `pigeon-contract` speaks it, kept while Workers move to 2.
//!
//! - The signed caller travels in the `X-Pigeon-Caller` header: base64url(JSON of
//!   [`Signed`]), a dot, and base64url(HMAC-SHA256 over the op, a newline, hex(sha256(body)), a
//!   newline and the first part). A contextual header starts `wc1.` and its MAC starts with a
//!   domain line. Ported from `caller.rs`, with [`Env`] for time and the nonce, and `wire.*`
//!   problems in place of `Refused` (each carrying the old machine-readable `reason`).
//! - Answers are `{"ok": value}` or `{"error": {message, kind, reason}}`; [`into_answer`] reads
//!   one as a contract 2 [`Answer`](crate::Answer).
//! - Manifests list `capabilities` (hand-written declarations for the wire), read as data.

use base64::Engine as _;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use hmac::{Hmac, Mac};
use pigeon_kit_env::Env;
use pigeon_kit_problem::{Code, Problem, Problems, codes};
use pigeon_kit_version::Component;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::{MAX_AGE_MS, WORKER_CONTEXT_VERSION, check_window, refused};

/// The contract number.
pub const CONTRACT: u32 = 1;

/// The header that carries the signed caller.
pub const HEADER: &str = "X-Pigeon-Caller";

/// A contextual header's prefix: an older receiver fails it closed.
pub const CONTEXT_PREFIX: &str = "wc1.";

const B64: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// The ops a capability Worker answered; the op was the request path.
pub const OPS: [&str; 5] = ["manifest", "call", "fetch", "events", "secret"];

/// An authenticated destination and optional approved instance (contract 1's names).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerContext {
    pub version: u32,
    pub recipient: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
}

impl WorkerContext {
    pub fn new(recipient: &str, instance: Option<&str>) -> Self {
        WorkerContext {
            version: WORKER_CONTEXT_VERSION,
            recipient: recipient.into(),
            instance: instance.map(str::to_owned),
        }
    }
}

/// The caller context contract 1 signs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Signed {
    #[serde(default)]
    pub caller: Value,
    pub iat: i64,
    pub exp: i64,
    pub nonce: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<WorkerContext>,
}

/// The header for `caller` calling `op` with `body`, signed at `env.now_ms` with a nonce from
/// `env`.
pub fn sign(key: &[u8], env: &Env, caller: &Value, op: &str, body: &[u8]) -> String {
    let nonce = hex::encode(env.bytes::<16>("kit.wire.v1.nonce"));
    sign_at(key, caller, op, body, env.now_ms, &nonce, None)
}

/// [`sign`] with a Worker context.
pub fn sign_with_context(
    key: &[u8],
    env: &Env,
    caller: &Value,
    op: &str,
    body: &[u8],
    context: &WorkerContext,
) -> String {
    let nonce = hex::encode(env.bytes::<16>("kit.wire.v1.nonce"));
    sign_at(key, caller, op, body, env.now_ms, &nonce, Some(context))
}

/// The header exactly as the platform signs it, at `now_ms` with `nonce`.
pub fn sign_at(
    key: &[u8],
    caller: &Value,
    op: &str,
    body: &[u8],
    now_ms: i64,
    nonce: &str,
    context: Option<&WorkerContext>,
) -> String {
    let signed = Signed {
        caller: caller.clone(),
        iat: now_ms,
        exp: now_ms.saturating_add(MAX_AGE_MS),
        nonce: nonce.to_string(),
        context: context.cloned(),
    };
    let json = serde_json::to_vec(&signed).unwrap_or_default();
    let first = B64.encode(json);
    let tag = mac(key, op, body, &first, context.is_some())
        .finalize()
        .into_bytes();
    let prefix = if context.is_some() {
        CONTEXT_PREFIX
    } else {
        ""
    };
    format!("{prefix}{first}.{}", B64.encode(tag))
}

fn mac(key: &[u8], op: &str, body: &[u8], first: &str, contextual: bool) -> Hmac<Sha256> {
    let domain = if contextual {
        "pigeon-worker-context-v1\n"
    } else {
        ""
    };
    let digest = hex::encode(Sha256::digest(body));
    let message = format!("{domain}{op}\n{digest}\n{first}");
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key)
        .unwrap_or_else(|_| <Hmac<Sha256> as Mac>::new(&Default::default()));
    m.update(message.as_bytes());
    m
}

/// The contract 1 refusal reason a `wire.*` code had, carried in a problem's `data.reason`.
fn reason(code: &Code) -> &'static str {
    match code.as_str() {
        "wire.missing" => "missing_authorization",
        "wire.malformed" => "malformed_authorization",
        "wire.bad_signature" => "token_invalid",
        "wire.expired" => "token_expired",
        "wire.from_the_future" => "token_not_yet_valid",
        "wire.bad_context" => "worker_context_invalid",
        "wire.wrong_recipient" => "worker_recipient_mismatch",
        "wire.space_mismatch" => "worker_instance_mismatch",
        _ => "failed",
    }
}

fn with_reason(p: Problems) -> Problems {
    p.into_iter()
        .map(|p| {
            let r = reason(&p.code);
            p.with("reason", r)
        })
        .collect()
}

/// Verifies a header with no Worker context; a contextual header is refused (this receiver
/// cannot check its audience). Use [`verify_for`] when the receiver knows its name.
pub fn verify(
    key: &[u8],
    header: Option<&str>,
    op: &str,
    body: &[u8],
    now_ms: i64,
) -> Result<Signed, Problems> {
    let signed = verify_inner(key, header, op, body, now_ms)?;
    if signed.context.is_some() {
        return Err(with_reason(refused(
            codes::wire::WRONG_RECIPIENT,
            "the signed recipient cannot be checked here",
        )));
    }
    Ok(signed)
}

/// Verifies a header, with or without a Worker context, for the receiver named `recipient`.
pub fn verify_for(
    key: &[u8],
    header: Option<&str>,
    op: &str,
    body: &[u8],
    now_ms: i64,
    recipient: &str,
) -> Result<Signed, Problems> {
    let signed = verify_inner(key, header, op, body, now_ms)?;
    if let Some(context) = &signed.context {
        if context.version != WORKER_CONTEXT_VERSION
            || context.recipient.is_empty()
            || context
                .instance
                .as_deref()
                .is_some_and(|id| !pigeon_kit_address::valid_space_id(id))
            || (context.instance.is_some() && signed.caller.is_null())
        {
            return Err(with_reason(refused(
                codes::wire::BAD_CONTEXT,
                "the signed Worker context is invalid",
            )));
        }
        if recipient.is_empty() || context.recipient != recipient {
            return Err(with_reason(refused(
                codes::wire::WRONG_RECIPIENT,
                "the signed recipient does not match this Worker",
            )));
        }
    }
    Ok(signed)
}

fn verify_inner(
    key: &[u8],
    header: Option<&str>,
    op: &str,
    body: &[u8],
    now_ms: i64,
) -> Result<Signed, Problems> {
    let malformed = || with_reason(refused(codes::wire::MALFORMED, "the caller is malformed"));
    let header = header
        .ok_or_else(|| with_reason(refused(codes::wire::MISSING, "the caller is missing")))?;
    let contextual = header.starts_with(CONTEXT_PREFIX);
    let header = header.strip_prefix(CONTEXT_PREFIX).unwrap_or(header);
    let (first, tag) = header.split_once('.').ok_or_else(malformed)?;
    let tag = B64.decode(tag).map_err(|_| malformed())?;
    mac(key, op, body, first, contextual)
        .verify_slice(&tag)
        .map_err(|_| {
            with_reason(refused(
                codes::wire::BAD_SIGNATURE,
                "the caller's signature is bad",
            ))
        })?;
    let json = B64.decode(first).map_err(|_| malformed())?;
    let signed: Signed = serde_json::from_slice(&json).map_err(|_| malformed())?;
    if contextual != signed.context.is_some() {
        return Err(with_reason(refused(
            codes::wire::BAD_CONTEXT,
            "the signed Worker context is invalid",
        )));
    }
    check_window(signed.iat, signed.exp, now_ms).map_err(with_reason)?;
    Ok(signed)
}

/// A capability Worker's manifest in contract 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub contract: u32,
    pub worker: String,
    #[serde(default)]
    pub commit: String,
    #[serde(default)]
    pub capabilities: Vec<CapabilityManifest>,
}

/// One capability, as contract 1 wrote it out for the wire.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CapabilityManifest {
    pub name: String,
    #[serde(default)]
    pub tools: Vec<ToolSpec>,
    /// Console sections, read as data (they become each capability's `console.toml`).
    #[serde(default)]
    pub sections: Vec<Value>,
    #[serde(default)]
    pub routes: Vec<String>,
    #[serde(default)]
    pub footprint: Value,
    /// Secret slots, read as data (`{name, purpose, scopes}`).
    #[serde(default)]
    pub secrets: Vec<Value>,
    #[serde(default)]
    pub wants: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<Component>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Value>,
}

/// A tool as contract 1 declared it: no access, no shareable flag.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, rename = "inputSchema")]
    pub input_schema: Value,
}

/// A request to run a tool, in contract 1.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CallRequest {
    #[serde(default)]
    pub capability: Option<String>,
    pub tool: String,
    #[serde(default)]
    pub args: Value,
}

/// An answer in contract 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Ok(Value),
    Error(Failure),
}

/// Why an op did not work, in contract 1.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Failure {
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub kind: FailureKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The kinds of failure; a kind from a newer peer reads as `Failed`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    UnknownOp,
    UnknownTool,
    Unauthorized,
    BadRequest,
    #[default]
    #[serde(other)]
    Failed,
}

/// A contract 1 answer as a contract 2 one: an error becomes one `wire.*` problem (an
/// `unauthorized` one by its reason, where the reason is known), with the reason in `data`.
pub fn into_answer(answer: Answer) -> crate::Answer {
    match answer {
        Answer::Ok(v) => crate::Answer::ok(v),
        Answer::Error(f) => {
            let code = match (f.kind, f.reason.as_deref()) {
                (FailureKind::UnknownOp, _) => codes::wire::UNKNOWN_OP,
                (FailureKind::UnknownTool, _) => codes::wire::UNKNOWN_TOOL,
                (FailureKind::BadRequest, _) => codes::wire::BAD_REQUEST,
                (FailureKind::Unauthorized, Some(r)) => match r {
                    "missing_authorization" => codes::wire::MISSING,
                    "malformed_authorization" => codes::wire::MALFORMED,
                    "token_invalid" => codes::wire::BAD_SIGNATURE,
                    "token_expired" => codes::wire::EXPIRED,
                    "token_not_yet_valid" => codes::wire::FROM_THE_FUTURE,
                    "worker_context_invalid" => codes::wire::BAD_CONTEXT,
                    "worker_recipient_mismatch" => codes::wire::WRONG_RECIPIENT,
                    "worker_instance_mismatch" => codes::wire::SPACE_MISMATCH,
                    _ => codes::wire::UNAUTHORIZED,
                },
                (FailureKind::Unauthorized, None) => codes::wire::UNAUTHORIZED,
                (FailureKind::Failed, _) => codes::wire::FAILED,
            };
            let mut p = Problem::error(code, f.message);
            if let Some(r) = f.reason {
                p = p.with("reason", r);
            }
            crate::Answer::refused(Problems::one(p))
        }
    }
}
