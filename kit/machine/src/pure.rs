//! Pure capabilities: a tool call answered from its arguments and an [`Env`].

use pigeon_kit_declare::Declaration;
use pigeon_kit_env::Env;
use pigeon_kit_problem::{Problem, Problems, codes};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// A capability whose tools are functions of their arguments and the [`Env`].
pub trait Pure {
    /// Its declaration, tools included.
    fn declaration() -> Declaration;

    /// Runs `tool`, deterministic given `env` and `args`. An unknown tool answers
    /// [`unknown_tool`].
    fn call(env: &Env, tool: &str, args: &Value) -> Result<Value, Problems>;
}

/// `wire.unknown_tool`, naming the tools `declaration` has.
pub fn unknown_tool(declaration: &Declaration, tool: &str) -> Problems {
    let known: Vec<&str> = declaration.tools.iter().map(|t| t.name.as_str()).collect();
    Problems::one(
        Problem::error(
            codes::wire::UNKNOWN_TOOL,
            format!("{} has no tool named {tool}", declaration.name),
        )
        .at_path("tool")
        .with("known", known),
    )
}

/// The arguments as `T`, or `wire.bad_request` at `args`.
pub fn args<T: DeserializeOwned>(args: &Value) -> Result<T, Problems> {
    serde_json::from_value(args.clone()).map_err(|e| {
        Problems::one(
            Problem::error(
                codes::wire::BAD_REQUEST,
                format!("the arguments do not fit: {e}"),
            )
            .at_path("args"),
        )
    })
}

/// A typed result as a JSON value, or `wire.failed`.
pub fn output<T: Serialize>(value: &T) -> Result<Value, Problems> {
    serde_json::to_value(value).map_err(|e| {
        Problems::one(Problem::error(
            codes::wire::FAILED,
            format!("the result does not encode: {e}"),
        ))
    })
}
