//! The common shapes of a model call: the dialects providers speak, the rules for model ids,
//! a request and an answer in the common shape, and each dialect's request body and answer.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::codes;
use crate::stream;

fn bad(why: &str) -> Problems {
    Problems::one(Problem::error(codes::ANSWER, why))
}

/// How a provider's requests and answers are shaped.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dialect {
    /// The Claude Platform's Messages API.
    Anthropic,
    /// OpenAI's Chat Completions API.
    #[serde(rename = "openai")]
    OpenAi,
}

/// What a model id looks like for one provider. A refusal names the rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelIds {
    /// A Claude id: `claude-` and a name.
    Claude,
    /// A plain id: letters, digits, `.`, `-`, `_` and `:`, 100 characters at most.
    Plain,
    /// A Workers AI id: exactly `@cf/<org>/<model>`, each part of letters, digits, `.`, `-`, `_`.
    WorkersAi,
}

impl ModelIds {
    /// Whether `name` is an id this rule takes. The error names the rule.
    pub fn check(self, name: &str) -> Result<(), Problems> {
        let part = |s: &str| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        };
        let ok = match self {
            ModelIds::Claude => name.starts_with("claude-"),
            ModelIds::Plain => {
                !name.is_empty()
                    && name.len() <= 100
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
            }
            ModelIds::WorkersAi => {
                let mut parts = name.strip_prefix("@cf/").unwrap_or("").split('/');
                name.len() <= 100
                    && matches!(
                        (parts.next(), parts.next(), parts.next()),
                        (Some(org), Some(model), None) if part(org) && part(model)
                    )
            }
        };
        if ok {
            Ok(())
        } else {
            Err(Problems::one(
                Problem::error(codes::MODEL, self.rule()).at_path("model"),
            ))
        }
    }

    /// The rule in words, as a refusal says it.
    pub fn rule(self) -> &'static str {
        match self {
            ModelIds::Claude => "`model` must name a Claude model, such as claude-sonnet-5-5",
            ModelIds::Plain => {
                "`model` must be a plain model id: letters, digits, `.`, `-`, `_` and `:`, \
                 100 characters at most"
            }
            ModelIds::WorkersAi => {
                "`model` must be a Workers AI model id, exactly `@cf/<org>/<model>`, each part \
                 of letters, digits, `.`, `-` and `_`, 100 characters at most"
            }
        }
    }
}

/// A request in the common shape.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    /// The model asked.
    pub model: String,
    /// The system prompt, when any.
    pub system: Option<String>,
    /// `[{role, content}]`, as the providers take them.
    pub messages: Value,
    /// The most tokens the answer may take.
    pub max_tokens: u64,
}

/// An answer in the common shape.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Reply {
    /// The model that answered.
    pub model: String,
    /// The answer's text.
    pub text: String,
    /// Why the answer stopped, as the provider says.
    pub stop_reason: Option<String>,
    /// The tokens read.
    pub tokens_in: Option<u64>,
    /// The tokens written.
    pub tokens_out: Option<u64>,
}

impl Dialect {
    /// The provider's path for a request, under the gateway's.
    pub fn path(self) -> &'static str {
        match self {
            Dialect::Anthropic => "v1/messages",
            Dialect::OpenAi => "chat/completions",
        }
    }

    /// The provider's path for a request with this `body`: OpenAI's `responses` for a body in
    /// the Responses shape (`input`, no `messages`), else [`Dialect::path`].
    pub fn path_for(self, body: &Value) -> &'static str {
        if self == Dialect::OpenAi && body.get("input").is_some() && body.get("messages").is_none()
        {
            "responses"
        } else {
            self.path()
        }
    }

    /// Headers a request needs beside the gateway's.
    pub fn headers(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Dialect::Anthropic => &[("anthropic-version", "2023-06-01")],
            Dialect::OpenAi => &[],
        }
    }

    /// `ask` as the provider's request body.
    pub fn body(self, ask: &Ask) -> Value {
        match self {
            Dialect::Anthropic => {
                let mut b = json!({
                    "model": ask.model,
                    "max_tokens": ask.max_tokens,
                    "messages": ask.messages,
                });
                if let Some(s) = &ask.system {
                    b["system"] = json!(s);
                }
                b
            }
            Dialect::OpenAi => {
                let mut messages = Vec::new();
                if let Some(s) = &ask.system {
                    messages.push(json!({ "role": "system", "content": s }));
                }
                if let Some(list) = ask.messages.as_array() {
                    messages.extend(list.iter().cloned());
                }
                json!({
                    "model": ask.model,
                    "max_completion_tokens": ask.max_tokens,
                    "messages": messages,
                })
            }
        }
    }

    /// The provider's answer in the common shape.
    pub fn reply(self, v: &Value) -> Result<Reply, Problems> {
        match self {
            Dialect::Anthropic => {
                let blocks = v["content"]
                    .as_array()
                    .ok_or_else(|| bad("not a Messages answer: it has no `content` list"))?;
                let text = blocks
                    .iter()
                    .filter(|b| b["type"] == "text")
                    .filter_map(|b| b["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("");
                Ok(Reply {
                    model: v["model"].as_str().unwrap_or_default().into(),
                    text,
                    stop_reason: v["stop_reason"].as_str().map(String::from),
                    tokens_in: v["usage"]["input_tokens"].as_u64(),
                    tokens_out: v["usage"]["output_tokens"].as_u64(),
                })
            }
            Dialect::OpenAi => {
                if v["output"].is_array() {
                    return Ok(responses_reply(v));
                }
                let choice = v["choices"]
                    .get(0)
                    .ok_or_else(|| bad("not a Chat Completions answer: it has no choice"))?;
                let finish = choice["finish_reason"].as_str().map(|r| {
                    match r {
                        "stop" => "end_turn",
                        "tool_calls" => "tool_use",
                        "length" => "max_tokens",
                        "content_filter" => "refusal",
                        other => other,
                    }
                    .to_string()
                });
                Ok(Reply {
                    model: v["model"].as_str().unwrap_or_default().into(),
                    text: choice["message"]["content"]
                        .as_str()
                        .unwrap_or_default()
                        .into(),
                    stop_reason: finish,
                    tokens_in: v["usage"]["prompt_tokens"].as_u64(),
                    tokens_out: v["usage"]["completion_tokens"].as_u64(),
                })
            }
        }
    }
}

/// A whole (not streamed) Responses API answer in the common shape. Its `output_tokens` already
/// include the reasoning tokens.
pub fn responses_reply(v: &Value) -> Reply {
    let items = v["output"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let text = items
        .iter()
        .filter(|i| i["type"] == "message")
        .flat_map(|i| i["content"].as_array().into_iter().flatten())
        .filter(|c| c["type"] == "output_text")
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("");
    let calls = items.iter().any(|i| i["type"] == "function_call");
    Reply {
        model: v["model"].as_str().unwrap_or_default().into(),
        text,
        stop_reason: stream::responses_stop(v, calls),
        tokens_in: v["usage"]["input_tokens"].as_u64(),
        tokens_out: v["usage"]["output_tokens"].as_u64(),
    }
}
