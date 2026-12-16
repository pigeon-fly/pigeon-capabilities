//! `content.archive`: archives opened safely (design.md, "Domains and roles"). The host reads the
//! zip; this crate says what to open, what to keep whole and why, before a byte is inflated.
//!
//! - [`Limits`] and [`Budget`]: what one archive and the archives nested in it may cost
//!   (entries, member size, ratio, total); [`Flag`]: why a file or member was treated
//!   specially.
//! - [`safe_path`]: a stored member name made a safe relative path, flagged when it was not.
//! - [`classify`]: document and package formats ([`Container`]) kept whole, by content.
//! - [`plan`]: a zip's directory turned into a [`Walk`]: each member read or skipped, and the
//!   flags on the zip's own line.
//! - [`directory`] and [`zip::member`]: a zip held in memory read, its directory as entries
//!   and one member inflated under a bound, its CRC-32 checked.
//! - [`tail`], [`end64`], [`entries`], [`data_at`] and [`Inflate`]: a zip of any size read by
//!   ranges (plan.md X): its end (ZIP64 too), its directory a page at a time, and each member
//!   inflated as a stream (stored, deflate, Deflate64); [`plan_page`] walks a page and
//!   [`Signs`] classifies a directory read in pages.
//! - [`fate`] and [`holds`]: whether a decided file is opened, kept whole or waits on its
//!   members.
#![forbid(unsafe_code)]

pub mod codes;
pub mod container;
pub mod fate;
pub mod limits;
pub mod walk;
pub mod zip;

pub use container::{
    Classified, Container, NotOpened, NotOpenedReason, Signs, classify, extension,
};
pub use fate::{Facts, Fate, fate, holds, zip_fate};
pub use limits::{Budget, EXPANSION_FACTOR, Entry, Flag, Limits, escape_name, safe_path};
pub use walk::{Member, Raw, Walk, entry, largest_member, over_scratch, plan, plan_page};
pub use zip::{
    Directory, End, Inflate, Located, Summing, Tail, crc32, crc32_update, data_at, directory,
    end64, entries, mimetype_of, tail,
};

use pigeon_content::Verdict;
use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// What `content.archive` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "content.archive",
        "Archives opened safely: limits, flags, member paths, document containers and each file's fate.",
        pigeon_kit::version!(),
    )
    .depends("content", "^0.1")
    .tool(
        tool("safe_path")
            .read()
            .describe("A stored member name as a safe relative path, and whether it was unsafe.")
            .input(json!({
                "type": "object",
                "required": ["name"],
                "properties": { "name": { "type": "string" } }
            })),
    )
    .tool(
        tool("classify")
            .read()
            .describe("Whether a zip is a document or package format, kept whole.")
            .input(json!({
                "type": "object",
                "required": ["name", "names"],
                "properties": {
                    "name": { "type": "string" },
                    "names": { "type": "array", "items": { "type": "string" } },
                    "mimetype": { "type": "string" }
                }
            })),
    )
    .tool(
        tool("walk")
            .read()
            .describe("A zip's directory as members to read or skip, under the limits.")
            .input(json!({
                "type": "object",
                "required": ["own", "entries", "capacity"],
                "properties": {
                    "own": { "type": "integer", "minimum": 0 },
                    "entries": { "type": "array", "items": { "type": "object" } },
                    "capacity": { "type": "integer", "minimum": 0 },
                    "limits": { "type": "object" },
                    "hides": { "type": "boolean" },
                    "keep_archives": { "type": "boolean" }
                }
            })),
    )
    .tool(
        tool("fate")
            .read()
            .describe("Whether a decided file is opened, kept whole, or waits on its members.")
            .input(json!({
                "type": "object",
                "required": ["facts", "verdict", "depth"],
                "properties": {
                    "facts": { "type": "object" },
                    "verdict": { "type": "string" },
                    "depth": { "type": "integer", "minimum": 0 },
                    "max_depth": { "type": "integer", "minimum": 0 },
                    "redo": { "type": "boolean" },
                    "keep_archives": { "type": "boolean" }
                }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `content.archive`'s tools.
pub struct Archive;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SafePathArgs {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClassifyArgs {
    name: String,
    names: Vec<String>,
    #[serde(default)]
    mimetype: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WalkArgs {
    own: u64,
    entries: Vec<Raw>,
    capacity: u64,
    #[serde(default)]
    limits: Option<Limits>,
    #[serde(default)]
    hides: bool,
    #[serde(default)]
    keep_archives: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FateArgs {
    facts: Facts,
    verdict: Verdict,
    depth: u32,
    #[serde(default)]
    max_depth: Option<u32>,
    #[serde(default)]
    redo: bool,
    #[serde(default)]
    keep_archives: bool,
}

impl Pure for Archive {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "safe_path" => {
                let a: SafePathArgs = args(input)?;
                let (path, unsafe_path) = safe_path(&a.name);
                Ok(json!({ "path": path, "unsafe": unsafe_path, "raw_name": escape_name(&a.name) }))
            }
            "classify" => {
                let a: ClassifyArgs = args(input)?;
                Ok(match classify(&a.name, &a.names, a.mimetype.as_deref()) {
                    Some(c) => json!({ "kept_whole": true, "container": c }),
                    None => json!({ "kept_whole": false }),
                })
            }
            "walk" => {
                let a: WalkArgs = args(input)?;
                let limits = a.limits.unwrap_or_default();
                limits.check().into_result(())?;
                let mut budget = Budget::new(limits.for_archive(a.own, a.capacity));
                let w = plan(
                    a.own,
                    &a.entries,
                    a.capacity,
                    &mut budget,
                    a.hides,
                    a.keep_archives,
                );
                Ok(json!({ "complete": w.complete(), "walk": w, "budget": budget }))
            }
            "fate" => {
                let a: FateArgs = args(input)?;
                let max_depth = a.max_depth.unwrap_or(Limits::default().max_depth);
                let f = fate(&a.facts, a.verdict, a.depth, max_depth, a.redo);
                let held = holds(
                    a.keep_archives,
                    &a.facts,
                    a.verdict,
                    a.depth,
                    max_depth,
                    a.redo,
                );
                Ok(json!({ "fate": f, "holds": held }))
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
