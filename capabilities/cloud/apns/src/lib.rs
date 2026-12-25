//! cloud.apns: Apple push notifications, the pure parts. Provider token input and reuse,
//! hosts, headers, payloads, what to do with each answer and the send rate limit ([`apns`]);
//! the provider token signed and one push whole, a card waiting ([`waiting`]). The host holds
//! the key and the devices, and sends.
#![forbid(unsafe_code)]

pub mod apns;
pub mod waiting;

use pigeon_kit::declare::{Effect, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

pub use apns::{Action, Limited, PushType};

/// The problem codes of `cloud.apns`.
pub mod codes {
    use pigeon_kit::Code;

    /// The send is refused: its app, payload, headers or device token are not what APNs takes.
    pub const REFUSED: Code = Code::new("cloud.apns.refused");
    /// The person and app sent too many pushes in the last minute or day.
    pub const LIMITED: Code = Code::new("cloud.apns.limited");
    /// The signing key, its id or the team is not one a provider token is made with.
    pub const KEY: Code = Code::new("cloud.apns.key");
}

pub(crate) fn refused(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::REFUSED, message))
}

/// What `cloud.apns` is: its tools, writes and problems.
pub fn declaration() -> Declaration {
    let apps = json!({"type": "array", "items": {"type": "array", "items": {"type": "string"}}});
    Declaration::new(
        "cloud.apns",
        "Apple push notifications: tokens, hosts, headers, payloads, answers and the rate limit.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("token")
            .read()
            .describe(
                "Whether the cached provider token may be reused, and the text a new one signs.",
            )
            .input(json!({
                "type": "object",
                "properties": {
                    "key_id": {"type": "string"},
                    "team_id": {"type": "string"},
                    "cached_issued_at": {"type": "integer"},
                    "same_key": {"type": "boolean"},
                    "forced": {"type": "boolean"}
                },
                "required": ["key_id", "team_id"]
            })),
    )
    .tool(
        tool("send_plan")
            .read()
            .describe("The host, headers and payload of one push, or why it may not go.")
            .input(json!({
                "type": "object",
                "properties": {
                    "apps": apps,
                    "app": {"type": "string"},
                    "environment": {"type": "string"},
                    "device_token": {"type": "string"},
                    "push_type": {"enum": ["alert", "background"]},
                    "title": {"type": "string"},
                    "body": {"type": "string"},
                    "data": {"type": "object"},
                    "collapse_id": {"type": "string"},
                    "past_sends": {"type": "array", "items": {"type": "integer"}}
                },
                "required": ["apps", "app", "environment", "device_token", "push_type"]
            })),
    )
    .tool(
        tool("answer")
            .read()
            .shareable()
            .describe("What to do with an APNs answer, and whether a gone device's row goes.")
            .input(json!({
                "type": "object",
                "properties": {
                    "status": {"type": "integer"},
                    "reason": {"type": "string"},
                    "apns_timestamp_ms": {"type": "integer"},
                    "created_at_ms": {"type": "integer"}
                },
                "required": ["status"]
            })),
    )
    .tool(
        tool("register")
            .write()
            .describe("Register a device token for a person and app.")
            .input(json!({"type": "object"})),
    )
    .tool(
        tool("unregister")
            .write()
            .describe("Remove a device token.")
            .input(json!({"type": "object"})),
    )
    .tool(
        tool("send")
            .write()
            .describe("Send a push to a person's devices for an app.")
            .input(json!({"type": "object"})),
    )
    .write(
        write("register")
            .summary("Keep a device token so pushes reach it.")
            .effects(&[Effect::Create])
            .delegable(&["app"]),
    )
    .write(
        write("unregister")
            .summary("Forget a device token.")
            .effects(&[Effect::Delete]),
    )
    .write(
        write("send")
            .summary("Push a notification to a person's devices.")
            .change(json!({
                "type": "object",
                "properties": {
                    "app": {"type": "string"},
                    "person": {"type": "string"},
                    "push_type": {"enum": ["alert", "background"]},
                    "title": {"type": "string"},
                    "body": {"type": "string"}
                },
                "required": ["app", "person", "push_type"]
            }))
            .effects(&[Effect::Create])
            .delegable(&["app", "push_type"]),
    )
    .problem(code(codes::REFUSED).summary("the push is not one APNs takes"))
    .problem(code(codes::LIMITED).summary("too many pushes for the person and app"))
    .problem(code(codes::KEY).summary("the APNs key, its id or the team does not read"))
    .placement(Placement::Inline)
}

/// The pure tools of `cloud.apns`.
pub struct Apns;

#[derive(Deserialize)]
struct TokenArgs {
    key_id: String,
    team_id: String,
    #[serde(default)]
    cached_issued_at: Option<u64>,
    #[serde(default)]
    same_key: bool,
    #[serde(default)]
    forced: bool,
}

#[derive(Deserialize)]
struct SendArgs {
    apps: Vec<(String, String)>,
    app: String,
    environment: String,
    device_token: String,
    push_type: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    data: Option<Value>,
    #[serde(default)]
    collapse_id: Option<String>,
    #[serde(default)]
    past_sends: Vec<u64>,
}

#[derive(Deserialize)]
struct AnswerArgs {
    status: u16,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    apns_timestamp_ms: Option<u64>,
    #[serde(default)]
    created_at_ms: u64,
}

fn now_secs(env: &Env) -> u64 {
    u64::try_from(env.now_ms / 1000).unwrap_or(0)
}

fn send_plan(env: &Env, a: SendArgs) -> Result<Value, Problems> {
    let push_type = PushType::parse(&a.push_type)
        .ok_or_else(|| refused(format!("no push type `{}`", a.push_type)))?;
    let host = apns::host(&a.environment)
        .ok_or_else(|| refused(format!("no APNs environment `{}`", a.environment)))?;
    if !apns::is_device_token(&a.device_token) {
        return Err(refused("the device token is not 64 to 200 hex characters"));
    }
    if let Err(limited) = apns::rate_limit(&a.past_sends, now_secs(env)) {
        let why = match limited {
            Limited::Minute => format!("over {} pushes in a minute", apns::PER_MINUTE),
            Limited::Day => format!("over {} pushes in a day", apns::PER_DAY),
        };
        return Err(Problems::one(Problem::error(codes::LIMITED, why).with(
            "limit",
            serde_json::to_value(limited).unwrap_or(Value::Null),
        )));
    }
    let alert = match (&a.title, &a.body) {
        (Some(t), Some(b)) => Some((t.as_str(), b.as_str())),
        _ => None,
    };
    let payload = apns::payload(push_type, alert, a.data.as_ref())?;
    let headers = apns::headers(&a.apps, &a.app, push_type, a.collapse_id.as_deref())?;
    let headers: Vec<Value> = headers.into_iter().map(|(k, v)| json!([k, v])).collect();
    output(&json!({
        "url": format!("https://{host}/3/device/{}", a.device_token),
        "headers": headers,
        "payload": payload,
    }))
}

impl Pure for Apns {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "token" => {
                let a: TokenArgs = args(input)?;
                let now = now_secs(env);
                let reuse = apns::reuse_token(a.cached_issued_at, a.same_key, now, a.forced);
                let may_refresh = a
                    .cached_issued_at
                    .is_none_or(|at| apns::may_refresh(at, now));
                let signing_input = (!reuse && may_refresh)
                    .then(|| apns::signing_input(&a.key_id, &a.team_id, now));
                output(&json!({
                    "reuse": reuse,
                    "may_refresh": may_refresh,
                    "signing_input": signing_input,
                    "issued_at": now,
                }))
            }
            "send_plan" => send_plan(env, args(input)?),
            "answer" => {
                let a: AnswerArgs = args(input)?;
                let action = apns::action(a.status, &a.reason);
                let drop = matches!(action, Action::DeleteIfNewer)
                    && apns::drop_on_gone(a.apns_timestamp_ms, a.created_at_ms);
                output(&json!({"action": action, "drop": drop}))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&super::declaration());
        assert!(problems.is_empty(), "{problems}");
    }
}
