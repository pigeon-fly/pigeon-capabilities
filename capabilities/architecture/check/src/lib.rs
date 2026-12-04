//! architecture.check: what the drawing depends on that the model may lack. Findings an agent
//! or a test can act on before the drawing shows something missing or misplaced ([`rules`]):
//! outside services with no place, caller or known path, Workers nothing reaches, tool calls
//! no Worker hosts, and routes with no or an unknown declared kind.
#![forbid(unsafe_code)]

pub mod rules;

use pigeon_architecture_scan::Model;
use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

pub use rules::{Finding, check};

/// The problem codes of `architecture.check`.
pub mod codes {
    use pigeon_kit::Code;

    /// The model has findings, when the caller asked for none.
    pub const FINDINGS: Code = Code::new("architecture.check.findings");
}

/// What `architecture.check` is: its tools and problems. It only reads.
pub fn declaration() -> Declaration {
    Declaration::new(
        "architecture.check",
        "Findings about the platform model that the drawing would show missing or misplaced.",
        pigeon_kit::version!(),
    )
    .depends("architecture.scan", "^0.1")
    .tool(
        tool("check")
            .read()
            .shareable()
            .describe(
                "The model's findings in a stable order; with `strict`, findings are problems.",
            )
            .input(json!({
                "type": "object",
                "properties": {"model": {"type": "object"}, "strict": {"type": "boolean"}},
                "required": ["model"]
            })),
    )
    .problem(code(codes::FINDINGS).summary("the model has findings"))
    .placement(Placement::Inline)
}

/// The pure tools of `architecture.check`.
pub struct Check;

#[derive(Deserialize)]
struct CheckArgs {
    model: Model,
    #[serde(default)]
    strict: bool,
}

impl Pure for Check {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "check" => {
                let a: CheckArgs = args(input)?;
                let findings = check(&a.model);
                if a.strict && !findings.is_empty() {
                    return Err(findings
                        .iter()
                        .map(|f| {
                            Problem::error(codes::FINDINGS, f.message.clone())
                                .with("rule", f.rule)
                                .with("subject", f.subject.as_str())
                        })
                        .collect());
                }
                output(&json!({"findings": findings}))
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
