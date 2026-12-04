//! models: calling language models through a gateway, in a common shape. The dialects providers
//! speak and their request bodies and answers ([`dialect`]), a whole turn checked before it is
//! queued ([`turn`]), a streamed answer read as it arrives ([`stream`]), what each model takes
//! ([`capabilities`]) and a model job's states and limits ([`jobs`]). Pure: the host sends the
//! requests and keeps the jobs.
#![forbid(unsafe_code)]

pub mod capabilities;
pub mod dialect;
pub mod jobs;
pub mod stream;
pub mod turn;

use pigeon_kit::declare::{Effect, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

pub use dialect::{Ask, Dialect, ModelIds, Reply};

/// The problem codes `models` answers with.
pub mod codes {
    use pigeon_kit::Code;

    /// A model id breaks its provider's rule.
    pub const MODEL: Code = Code::new("models.model");
    /// The gateway refuses a turn: the same turn would be refused again.
    pub const REFUSED: Code = Code::new("models.refused");
    /// A provider's answer is not in its dialect's shape.
    pub const ANSWER: Code = Code::new("models.answer");
    /// A job cannot be submitted, cancelled or limited as asked.
    pub const JOB: Code = Code::new("models.job");
}

pub(crate) fn refused(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::REFUSED, message))
}

pub(crate) fn job(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::JOB, message))
}

/// What `models` is: its tools, writes and problems.
pub fn declaration() -> Declaration {
    Declaration::new(
        "models",
        "Language model calls in a common shape: turns checked, requests built, answers and streams read.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("turn")
            .read()
            .describe("Check a whole Messages request as a turn: the body to send, its model and its betas header; or why it is refused.")
            .input(json!({
                "type": "object",
                "properties": {
                    "request": {"type": "object"},
                    "betas": {"type": "array", "items": {"type": "string"}},
                    "default_model": {"type": "string"},
                    "dialect": {"type": "string", "enum": ["anthropic", "openai"]},
                    "ids": {"type": "string", "enum": ["claude", "plain", "workers_ai"]}
                },
                "required": ["request", "default_model", "dialect", "ids"]
            })),
    )
    .tool(
        tool("body")
            .read()
            .shareable()
            .describe("A request in the common shape as a dialect's body, with its path and headers.")
            .input(json!({
                "type": "object",
                "properties": {
                    "dialect": {"type": "string"},
                    "ask": {"type": "object"}
                },
                "required": ["dialect", "ask"]
            })),
    )
    .tool(
        tool("reply")
            .read()
            .shareable()
            .describe("A provider's whole answer in the common shape.")
            .input(json!({
                "type": "object",
                "properties": {
                    "dialect": {"type": "string"},
                    "answer": {"type": "object"}
                },
                "required": ["dialect", "answer"]
            })),
    )
    .tool(
        tool("stream")
            .read()
            .shareable()
            .describe("A streamed answer's server-sent events, folded into the reply, its content blocks and usage.")
            .input(json!({
                "type": "object",
                "properties": {
                    "dialect": {"type": "string"},
                    "events": {"type": "string"}
                },
                "required": ["dialect", "events"]
            })),
    )
    .tool(
        tool("capabilities")
            .read()
            .shareable()
            .describe("What a model takes: tools, effort, endpoint and tool choices.")
            .input(json!({
                "type": "object",
                "properties": {"model": {"type": "string"}},
                "required": ["model"]
            })),
    )
    .tool(
        tool("submit")
            .write()
            .describe("Queue a model job: a checked turn sent to a provider, spending tokens.")
            .input(json!({"type": "object"})),
    )
    .tool(
        tool("cancel")
            .write()
            .describe("Cancel a model job that has not ended.")
            .input(json!({
                "type": "object",
                "properties": {"job": {"type": "string"}},
                "required": ["job"]
            })),
    )
    .write(
        write("submit")
            .summary("Send a turn to a model provider as a job, spending tokens.")
            .change(json!({
                "type": "object",
                "properties": {
                    "provider": {"type": "string"},
                    "model": {"type": "string"},
                    "max_tokens": {"type": "integer"},
                    "lane": {"type": "string"}
                },
                "required": ["provider", "model", "max_tokens"]
            }))
            .effects(&[Effect::Create, Effect::Spend])
            .delegable(&["provider", "model", "lane"]),
    )
    .write(
        write("cancel")
            .summary("Stop a model job before it ends.")
            .effects(&[Effect::Update])
            .delegable(&["job"]),
    )
    .problem(code(codes::MODEL).summary("a model id breaks its provider's rule"))
    .problem(code(codes::REFUSED).summary("the gateway refuses the turn"))
    .problem(code(codes::ANSWER).summary("a provider's answer is not in its dialect's shape"))
    .problem(code(codes::JOB).summary("a job cannot be submitted, cancelled or limited as asked"))
    .placement(Placement::Inline)
}

/// `models` as a pure capability.
pub struct Models;

#[derive(Deserialize)]
struct TurnArgs {
    request: Value,
    #[serde(default)]
    betas: Value,
    default_model: String,
    dialect: Dialect,
    ids: ModelIds,
}

#[derive(Deserialize)]
struct BodyArgs {
    dialect: Dialect,
    ask: Ask,
}

#[derive(Deserialize)]
struct ReplyArgs {
    dialect: Dialect,
    answer: Value,
}

#[derive(Deserialize)]
struct StreamArgs {
    dialect: Dialect,
    events: String,
}

#[derive(Deserialize)]
struct CapsArgs {
    model: String,
}

impl Pure for Models {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "turn" => {
                let a: TurnArgs = args(input)?;
                let t = turn::turn(&a.request, &a.betas, &a.default_model, a.dialect, a.ids)?;
                output(&json!({ "body": t.body, "model": t.model, "beta": t.beta }))
            }
            "body" => {
                let a: BodyArgs = args(input)?;
                let body = a.dialect.body(&a.ask);
                let headers: serde_json::Map<String, Value> = a
                    .dialect
                    .headers()
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), json!(v)))
                    .collect();
                output(&json!({
                    "path": a.dialect.path_for(&body),
                    "headers": headers,
                    "body": body,
                }))
            }
            "reply" => {
                let a: ReplyArgs = args(input)?;
                output(&a.dialect.reply(&a.answer)?)
            }
            "stream" => {
                let a: StreamArgs = args(input)?;
                let mut r = stream::Reading::default();
                r.feed(a.dialect, a.events.as_bytes());
                r.end(a.dialect);
                output(&json!({
                    "reply": r.reply(),
                    "content": r.content(),
                    "usage": r.usage(),
                    "error": r.error,
                    "done": r.done,
                }))
            }
            "capabilities" => {
                let a: CapsArgs = args(input)?;
                output(&capabilities::of(&a.model))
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
