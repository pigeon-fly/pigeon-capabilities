//! architecture.scan: the model of the platform and what is read from its sources. The model's
//! types and its allow-listed public view ([`model`]), the routes' declared checks and the
//! calls between Workers' MCP tools ([`scan`]), read from source texts with small helpers
//! ([`text`]). The host reads the files, the Workers' configuration and the records.
#![forbid(unsafe_code)]

pub mod model;
pub mod scan;
pub mod text;

use std::collections::BTreeMap;

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

pub use model::{Model, Source};
pub use scan::{ROUTE_KINDS, RouteKind, ToolCall, UNGUARDED};

/// The problem codes of `architecture.scan`.
pub mod codes {
    use pigeon_kit::Code;

    /// An input is not what the tool takes.
    pub const INVALID: Code = Code::new("architecture.scan.invalid");
}

fn invalid(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::INVALID, message))
}

/// What `architecture.scan` is: its tools and problems. It only reads.
pub fn declaration() -> Declaration {
    let sources = json!({
        "type": "array",
        "items": {
            "type": "object",
            "properties": {"path": {"type": "string"}, "text": {"type": "string"}},
            "required": ["path", "text"]
        }
    });
    Declaration::new(
        "architecture.scan",
        "The platform's model: routes' declared checks, Worker-to-Worker tool calls, the public view.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("routes")
            .read()
            .describe("Every `// route: <kind>` declaration in the sources, with unknown kinds.")
            .input(json!({
                "type": "object",
                "properties": {"sources": sources},
                "required": ["sources"]
            })),
    )
    .tool(
        tool("tool_calls")
            .read()
            .describe(
                "Calls from one Worker to another's MCP tools, at `dispatch(..)` sites with a \
                 literal tool, grouped by caller and host.",
            )
            .input(json!({
                "type": "object",
                "properties": {
                    "sources": sources,
                    "workers": {"type": "array", "items": {"type": "array", "items": {"type": "string"}}},
                    "hosts": {"type": "object"}
                },
                "required": ["sources", "workers"]
            })),
    )
    .tool(
        tool("public")
            .read()
            .shareable()
            .describe("The model fit for the public apex: an allow-list of its fields.")
            .input(json!({
                "type": "object",
                "properties": {"model": {"type": "object"}, "drawable": {"type": "boolean"}},
                "required": ["model"]
            })),
    )
    .problem(code(codes::INVALID).summary("an input is not what the tool takes"))
    .placement(Placement::Inline)
}

/// The pure tools of `architecture.scan`.
pub struct Scan;

#[derive(Deserialize)]
struct RoutesArgs {
    sources: Vec<Source>,
}

#[derive(Deserialize)]
struct CallsArgs {
    sources: Vec<Source>,
    /// (path prefix, Worker): a file belongs to the Worker of its longest matching prefix.
    workers: Vec<(String, String)>,
    #[serde(default)]
    hosts: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct PublicArgs {
    model: Model,
    #[serde(default)]
    drawable: bool,
}

fn sorted(sources: &[Source]) -> Vec<&Source> {
    let mut s: Vec<&Source> = sources.iter().collect();
    s.sort_by(|a, b| a.path.cmp(&b.path));
    s
}

/// The Worker a file belongs to: the one of its longest matching path prefix.
pub fn worker_of<'a>(workers: &'a [(String, String)], path: &str) -> Option<&'a str> {
    workers
        .iter()
        .filter(|(prefix, _)| path.starts_with(prefix.as_str()))
        .max_by_key(|(prefix, _)| prefix.len())
        .map(|(_, w)| w.as_str())
}

impl Pure for Scan {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "routes" => {
                let a: RoutesArgs = args(input)?;
                let found = scan::declared(&sorted(&a.sources));
                let unknown: Vec<String> = found
                    .iter()
                    .filter(|d| !ROUTE_KINDS.contains(&d.kind.as_str()))
                    .map(|d| format!("{}:{}", d.file, d.line))
                    .collect();
                output(&json!({"routes": found, "unknown_kinds": unknown}))
            }
            "tool_calls" => {
                let a: CallsArgs = args(input)?;
                if a.workers.is_empty() {
                    return Err(invalid(
                        "`workers` names at least one path prefix and Worker",
                    ));
                }
                let sites = scan::dispatch_sites(&sorted(&a.sources));
                let attributed: Vec<(String, &scan::Site)> = sites
                    .iter()
                    .filter_map(|s| worker_of(&a.workers, &s.file).map(|w| (w.to_string(), s)))
                    .collect();
                let calls = scan::group(&attributed, |tool| a.hosts.get(tool).cloned());
                output(&json!({"sites": sites.len(), "calls": calls}))
            }
            "public" => {
                let a: PublicArgs = args(input)?;
                let shown = if a.drawable {
                    model::public_drawable(&a.model)
                } else {
                    model::public(&a.model)
                };
                output(&shown)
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
