//! git.rebase: a branch's changed paths laid onto a main that moved, one whole path at a time.
//!
//! Ported from the platform's `pigeon_core::rebase`. There is no content merge here
//! (`git.merge` does text); a path both sides changed is the caller's to refuse or merge. The
//! Lander (`git.land`) uses it to rebase a landing.
#![forbid(unsafe_code)]

pub mod rebase;

use std::collections::HashMap;

use base64::Engine as _;
use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

pub use rebase::{Change, apply, changes, commit, merge_base, parents, tree};

/// The problem codes of `git.rebase`.
pub mod codes {
    use pigeon_kit::Code;
    /// A tree or commit that cannot be rebuilt: a bad name, mode or id, a path under a file.
    pub const INVALID: Code = Code::new("git.rebase.invalid");
    /// A commit or tree the rebase needs is not in the objects given.
    pub const MISSING: Code = Code::new("git.rebase.missing");
}

/// A `git.rebase.invalid` problem.
pub fn invalid(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::INVALID, message))
}

/// A `git.rebase.missing` problem.
pub fn missing(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::MISSING, message))
}

/// `problems` with `prefix` before each message.
pub fn prefixed(prefix: &str, problems: Problems) -> Problems {
    problems
        .into_iter()
        .map(|mut p| {
            p.message = format!("{prefix}{}", p.message);
            p
        })
        .collect()
}

/// What `git.rebase` is.
pub fn declaration() -> Declaration {
    Declaration::new(
        "git.rebase",
        "A branch's changed paths laid onto a main that moved, one whole path at a time.",
        pigeon_kit::version!(),
    )
    .depends("git", "^0.1")
    .tool(
        tool("merge_base")
            .read()
            .describe("The nearest common ancestor of two commits, from known parents.")
            .input(json!({
                "type": "object",
                "properties": {
                    "parents": {"type": "object"},
                    "a": {"type": "string"},
                    "b": {"type": "string"}
                },
                "required": ["parents", "a", "b"]
            })),
    )
    .tool(
        tool("changes")
            .read()
            .describe("The file paths that differ between two commits of a pack (base64).")
            .input(json!({
                "type": "object",
                "properties": {
                    "pack": {"type": "string"},
                    "from": {"type": "string"},
                    "to": {"type": "string"}
                },
                "required": ["pack", "from", "to"]
            })),
    )
    .problem(code(codes::INVALID).summary("a tree or commit that cannot be rebuilt"))
    .problem(code(codes::MISSING).summary("a commit or tree is not at hand"))
    .placement(Placement::Inline)
}

/// The pure tools of `git.rebase`.
pub struct Rebase;

#[derive(Deserialize)]
struct BaseArgs {
    parents: HashMap<String, Vec<String>>,
    a: String,
    b: String,
}

#[derive(Deserialize)]
struct ChangesArgs {
    pack: String,
    from: String,
    to: String,
}

impl Pure for Rebase {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "merge_base" => {
                let a: BaseArgs = args(input)?;
                Ok(json!({ "base": merge_base(&a.parents, &a.a, &a.b) }))
            }
            "changes" => {
                let a: ChangesArgs = args(input)?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(a.pack.as_bytes())
                    .map_err(|_| {
                        Problems::one(
                            Problem::error(
                                pigeon_kit::codes::wire::BAD_REQUEST,
                                "`pack` is not base64",
                            )
                            .at_path("args.pack"),
                        )
                    })?;
                let objects = pigeon_git::pack::objects(&bytes)?;
                let found = changes(&objects, &a.from, &a.to)?;
                let list: Vec<Value> = found
                    .into_iter()
                    .map(|(path, c)| match c {
                        Some((mode, id)) => json!({"path": path, "mode": mode, "id": id}),
                        None => json!({"path": path, "deleted": true}),
                    })
                    .collect();
                output(&json!({ "changes": list }))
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
