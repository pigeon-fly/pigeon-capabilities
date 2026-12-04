//! git: objects, packs, bundles and tarballs, read and written without a git binary.
//!
//! Ported from the platform's `pigeon_core::{gitobj, pack, bundle, tarball}`. Everything here is
//! untrusted input made safe: anything malformed is a `git.malformed` problem naming what,
//! never a panic, and inflating is capped ([`pack::INFLATED_MAX`], [`tarball::MAX_INFLATED`]).
//! The host fetches and stores bytes; this crate reads and writes them.
#![forbid(unsafe_code)]

pub mod bundle;
pub mod object;
pub mod pack;
pub mod tarball;

use std::collections::{BTreeMap, HashMap};

use base64::Engine as _;
use pigeon_kit::declare::{CodeSpec, code};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use object::{Kind, Object};
pub use pack::{Commits, Entry, Objects, Walk};

/// The domain's problem codes.
pub mod codes {
    use pigeon_kit::Code;
    /// Bytes that are not what they claim to be: a pack, a bundle, an object, an archive.
    pub const MALFORMED: Code = Code::new("git.malformed");
    /// Bigger than this crate takes.
    pub const TOO_LARGE: Code = Code::new("git.too_large");
    /// A bundle whose refs point at different commits: which to push would be a guess.
    pub const AMBIGUOUS_TIP: Code = Code::new("git.ambiguous_tip");
    /// An object, tree or commit that the given objects do not hold.
    pub const MISSING: Code = Code::new("git.missing");
}

/// A `git.malformed` problem.
pub fn malformed(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::MALFORMED, message))
}

/// Whether `s` is a full lowercase hex object id.
pub fn is_id(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Lowercase hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    pack::hex(bytes)
}

fn codes_declared() -> Vec<CodeSpec> {
    vec![
        code(codes::MALFORMED).summary("the bytes are not a valid pack, bundle, object or archive"),
        code(codes::TOO_LARGE).summary("larger than the crate takes"),
        code(codes::AMBIGUOUS_TIP).summary("the bundle's refs point at different commits"),
        code(codes::MISSING).summary("an object the read needs is not at hand"),
    ]
}

/// What `git` is: its tools and problems.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "git",
        "Git objects, packs, bundles and tarballs, read and written without a git binary.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("bundle_inspect")
            .read()
            .describe(
                "A bundle (base64): its prerequisites, refs, tip and the commits its pack holds.",
            )
            .input(json!({
                "type": "object",
                "properties": {"bundle": {"type": "string"}},
                "required": ["bundle"]
            })),
    )
    .tool(
        tool("object_id")
            .read()
            .describe("The id of a blob (text), or of a tree of files (name to blob id).")
            .input(json!({
                "type": "object",
                "properties": {
                    "blob": {"type": "string"},
                    "tree": {"type": "object"}
                }
            })),
    )
    .tool(
        tool("walk")
            .read()
            .describe("Whether `new` descends from `old`, through known parents.")
            .input(json!({
                "type": "object",
                "properties": {
                    "old": {"type": "string"},
                    "new": {"type": "string"},
                    "known": {"type": "object"},
                    "last": {"type": "boolean"}
                },
                "required": ["old", "new", "known"]
            })),
    )
    .placement(Placement::Inline);
    for c in codes_declared() {
        d = d.problem(c);
    }
    d
}

/// One commit of an inspected bundle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitParents {
    pub id: String,
    pub parents: Vec<String>,
}

/// What `bundle_inspect` answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inspected {
    pub prerequisites: Vec<String>,
    pub refs: Vec<(String, String)>,
    pub tip: String,
    /// The commits whose deltas resolved within the pack, by id.
    pub commits: Vec<CommitParents>,
    /// Deltas on objects outside the pack (a thin pack).
    pub unresolved: usize,
}

/// A bundle, base64, inspected: parsed, its tip, and its commits.
pub fn inspect_bundle(base64_text: &str) -> Result<Inspected, Problems> {
    let data = bundle::decode(base64_text)?;
    let b = bundle::parse(&data)?;
    let tip = b.tip()?;
    let commits = pack::commit_parents(b.pack)?;
    let mut list: Vec<CommitParents> = commits
        .parents
        .into_iter()
        .map(|(id, parents)| CommitParents { id, parents })
        .collect();
    list.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(Inspected {
        prerequisites: b.prerequisites,
        refs: b.refs,
        tip,
        commits: list,
        unresolved: commits.unresolved,
    })
}

/// The pure tools of `git`.
pub struct Git;

#[derive(Deserialize)]
struct BundleArgs {
    bundle: String,
}

#[derive(Deserialize)]
struct IdArgs {
    #[serde(default)]
    blob: Option<String>,
    #[serde(default)]
    tree: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize)]
struct WalkArgs {
    old: String,
    new: String,
    known: HashMap<String, Vec<String>>,
    #[serde(default)]
    last: bool,
}

impl Pure for Git {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "bundle_inspect" => {
                let a: BundleArgs = args(input)?;
                output(&inspect_bundle(&a.bundle)?)
            }
            "object_id" => {
                let a: IdArgs = args(input)?;
                let o = match (a.blob, a.tree) {
                    (Some(text), None) => Object::blob(text.as_bytes()),
                    (None, Some(entries)) => {
                        let entries: Vec<(String, String)> = entries.into_iter().collect();
                        Object::tree(&entries)?
                    }
                    _ => {
                        return Err(Problems::one(
                            Problem::error(
                                pigeon_kit::codes::wire::BAD_REQUEST,
                                "give one of `blob` or `tree`",
                            )
                            .at_path("args"),
                        ));
                    }
                };
                Ok(json!({"id": o.id()}))
            }
            "walk" => {
                let a: WalkArgs = args(input)?;
                Ok(match pack::walk(&a.old, &a.new, &a.known, a.last) {
                    Walk::Forward => json!({"walk": "forward"}),
                    Walk::NotForward => json!({"walk": "not_forward"}),
                    Walk::Need(ids) => json!({"walk": "need", "need": ids}),
                })
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

/// Standard base64 of `bytes`, for answers that carry bytes.
pub fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&super::declaration());
        assert!(problems.is_empty(), "{problems}");
    }
}
