//! git.merge: line-level three-way merges of text, and a branch as one patch.
//!
//! Ported from the platform's `pigeon_core::{merge3, patch}`. A merge never guesses: anything
//! ambiguous is a [`merge3::Conflict`], as a problem `git.merge.overlap`,
//! `git.merge.duplicate` or `git.merge.too_large`. A patch never carries secrets, binaries,
//! submodules or symlinks; it names what it left out.
#![forbid(unsafe_code)]

pub mod merge3;
pub mod patch;

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

pub use merge3::{Conflict, Options, merge, try_merge, try_merge_with};

/// The problem codes of `git.merge`.
pub mod codes {
    use pigeon_kit::Code;
    /// Both sides changed the same place in different ways.
    pub const OVERLAP: Code = Code::new("git.merge.overlap");
    /// Both sides inserted the same run of lines at different places.
    pub const DUPLICATE: Code = Code::new("git.merge.duplicate");
    /// A diff or patch larger than the crate takes.
    pub const TOO_LARGE: Code = Code::new("git.merge.too_large");
    /// A branch name git would not take.
    pub const BRANCH_NAME: Code = Code::new("git.merge.branch_name");
}

/// What `git.merge` is: its tools and problems.
pub fn declaration() -> Declaration {
    Declaration::new(
        "git.merge",
        "Three-way merges of text that never guess, and a branch as one patch.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("merge3")
            .read()
            .describe("Merge `ours` and `theirs`, both edited from `base`, or name the conflict.")
            .input(json!({
                "type": "object",
                "properties": {
                    "base": {"type": "string"},
                    "ours": {"type": "string"},
                    "theirs": {"type": "string"},
                    "union_insertions": {"type": "boolean"}
                },
                "required": ["base", "ours", "theirs"]
            })),
    )
    .tool(
        tool("patch")
            .read()
            .describe("Changed files as one unified patch `git apply --3way` takes; files that must not travel are named, not sent.")
            .input(json!({
                "type": "object",
                "properties": {"files": {"type": "array"}},
                "required": ["files"]
            })),
    )
    .tool(
        tool("branch_ref")
            .read()
            .describe("The full ref of a branch name, or why git would refuse it.")
            .input(json!({
                "type": "object",
                "properties": {"branch": {"type": "string"}},
                "required": ["branch"]
            })),
    )
    .problem(code(codes::OVERLAP).summary("both sides changed the same place"))
    .problem(code(codes::DUPLICATE).summary("both sides inserted the same lines"))
    .problem(code(codes::TOO_LARGE).summary("too large to diff or patch"))
    .problem(code(codes::BRANCH_NAME).summary("not a branch name git takes"))
    .placement(Placement::Inline)
}

/// The pure tools of `git.merge`.
pub struct Merge;

#[derive(Deserialize)]
struct MergeArgs {
    base: String,
    ours: String,
    theirs: String,
    #[serde(default)]
    union_insertions: bool,
}

#[derive(Deserialize)]
struct SideArgs {
    #[serde(default = "regular")]
    mode: String,
    #[serde(default)]
    id: String,
    text: String,
}

fn side(s: &Option<SideArgs>) -> Option<patch::Side<'_>> {
    s.as_ref().map(|s| patch::Side {
        mode: &s.mode,
        id: &s.id,
        data: s.text.as_bytes(),
    })
}

fn regular() -> String {
    "100644".into()
}

#[derive(Deserialize)]
struct FileArgs {
    path: String,
    #[serde(default)]
    old: Option<SideArgs>,
    #[serde(default)]
    new: Option<SideArgs>,
}

#[derive(Deserialize)]
struct PatchArgs {
    files: Vec<FileArgs>,
}

#[derive(Deserialize)]
struct BranchArgs {
    branch: String,
}

impl Pure for Merge {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "merge3" => {
                let a: MergeArgs = args(input)?;
                let merged = try_merge_with(
                    &a.base,
                    &a.ours,
                    &a.theirs,
                    Options {
                        union_insertions: a.union_insertions,
                    },
                )?;
                Ok(json!({ "merged": merged }))
            }
            "patch" => {
                let a: PatchArgs = args(input)?;
                let files: Vec<patch::File<'_>> = a
                    .files
                    .iter()
                    .map(|f| patch::File {
                        path: &f.path,
                        old: side(&f.old),
                        new: side(&f.new),
                    })
                    .collect();
                output(&patch::assemble(&files)?)
            }
            "branch_ref" => {
                let a: BranchArgs = args(input)?;
                Ok(json!({ "ref": patch::branch_ref(&a.branch)? }))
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
