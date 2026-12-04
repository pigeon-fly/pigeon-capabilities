//! models.openai: OpenAI as a model provider. An agent's Messages turn translated to a streamed
//! Chat Completions request, or to a Responses API request when the model's row says so and the
//! turn has tools and asks for reasoning ([`request`]). Pure: JSON in, JSON out.
#![forbid(unsafe_code)]

pub mod request;

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The problem codes `models.openai` answers with.
pub mod codes {
    use pigeon_kit::Code;

    /// The turn cannot be translated: the gateway refuses it, and would again.
    pub const REFUSED: Code = Code::new("models.openai.refused");
}

/// A refusal of a turn, its message beginning as every turn's refusal does
/// (`pigeon_models::turn::REFUSED`).
pub(crate) fn refused(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(
        codes::REFUSED,
        format!("{} {}", pigeon_models::turn::REFUSED, message.into()),
    ))
}

/// What `models.openai` is: its tools and problems.
pub fn declaration() -> Declaration {
    Declaration::new(
        "models.openai",
        "OpenAI as a model provider: Messages turns translated to Chat Completions or Responses requests.",
        pigeon_kit::version!(),
    )
    .depends("models", "^0.1")
    .tool(
        tool("request")
            .read()
            .shareable()
            .describe("Translate a checked Messages request to OpenAI's streamed request, and say which endpoint it goes to.")
            .input(json!({
                "type": "object",
                "properties": {"body": {"type": "object"}},
                "required": ["body"]
            })),
    )
    .problem(code(codes::REFUSED).summary("the turn cannot be translated for OpenAI"))
    .placement(Placement::Inline)
}

/// `models.openai` as a pure capability.
pub struct OpenAi;

#[derive(Deserialize)]
struct RequestArgs {
    body: Value,
}

impl Pure for OpenAi {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "request" => {
                let a: RequestArgs = args(input)?;
                let endpoint = if request::wants_responses(&a.body) {
                    "responses"
                } else {
                    "chat"
                };
                let body = request::request(&a.body)?;
                output(&json!({ "endpoint": endpoint, "body": body }))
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
