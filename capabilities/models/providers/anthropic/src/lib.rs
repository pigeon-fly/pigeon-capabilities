//! models.anthropic: Anthropic as a model provider. A Messages request shaped for the model it
//! names by the capability table, removing only what the model would answer with a 400
//! ([`request`]). Pure: JSON in, JSON out.
#![forbid(unsafe_code)]

pub mod request;

use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// What `models.anthropic` is: its tools.
pub fn declaration() -> Declaration {
    Declaration::new(
        "models.anthropic",
        "Anthropic as a model provider: Messages requests shaped for the model they name.",
        pigeon_kit::version!(),
    )
    .depends("models", "^0.1")
    .tool(
        tool("request")
            .read()
            .shareable()
            .describe("Shape a checked Messages request for its model: tool choices it takes, its largest output, no trailing thinking.")
            .input(json!({
                "type": "object",
                "properties": {"body": {"type": "object"}},
                "required": ["body"]
            })),
    )
    .placement(Placement::Inline)
}

/// `models.anthropic` as a pure capability.
pub struct Anthropic;

#[derive(Deserialize)]
struct RequestArgs {
    body: Value,
}

impl Pure for Anthropic {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "request" => {
                let a: RequestArgs = args(input)?;
                output(&json!({ "body": request::request(&a.body) }))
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
