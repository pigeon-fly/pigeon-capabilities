//! `content.renditions`: ties a source blob to the lighter rendition made of it, both ways.
//!
//! - **Addresses**: a rendition's bytes at [`rendition_key`], out of a dehydrate's reach; a
//!   source's records under [`links_prefix`], one a recipe ([`record_key`]).
//! - **Records**: a [`Record`] names its source, recipe, container image and [`Outcome`]. It is
//!   canonical JSON and checked whenever it is made or read. The records are the truth: an
//!   index's [`Row`]s are rebuilt from them.
//! - **Rules**: [`next()`] keeps the first record, and refuses a recipe changed without a new
//!   version; [`replaced`] says when a rendition stands in for its source.
#![forbid(unsafe_code)]

pub mod address;
pub mod codes;
pub mod record;
pub mod rules;

pub use address::{
    LINKS, RENDITIONS, links_prefix, parse_record_key, record_key, rendition_key, rendition_sha256,
};
pub use record::{Blob, FORMAT, Outcome, RecipeRef, Record, Row, Verified, record_id};
pub use rules::{Next, Stored, next, replaced};

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// What `content.renditions` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "content.renditions",
        "Ties a source blob to its lighter rendition, both ways: record, addresses, and when a source is replaced.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("record")
            .read()
            .describe("The record of what a recipe made of a source, its key and its index row.")
            .input(json!({
                "type": "object",
                "required": ["source", "recipe", "image", "result", "run"],
                "properties": {
                    "source": { "type": "object" },
                    "recipe": { "type": "object" },
                    "image": { "type": "string" },
                    "result": { "type": "object" },
                    "run": { "type": "string" }
                }
            })),
    )
    .tool(
        tool("next")
            .read()
            .describe("Whether a source's rendition is to be made, or the record held stands.")
            .input(json!({
                "type": "object",
                "required": ["recipe"],
                "properties": { "recipe": { "type": "object" }, "held": { "type": "object" } }
            })),
    )
    .tool(
        tool("replaced")
            .read()
            .describe("Whether a source is replaced by its rendition, as the bucket holds it.")
            .input(json!({
                "type": "object",
                "required": ["record", "sha256"],
                "properties": {
                    "record": { "type": "object" },
                    "sha256": { "type": "string" },
                    "stored": { "type": "object" }
                }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `content.renditions`' tools.
pub struct Renditions;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordArgs {
    source: Blob,
    recipe: RecipeRef,
    image: String,
    result: Outcome,
    run: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NextArgs {
    recipe: RecipeRef,
    #[serde(default)]
    held: Option<Record>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplacedArgs {
    record: Record,
    sha256: String,
    #[serde(default)]
    stored: Option<Stored>,
}

impl Pure for Renditions {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "record" => {
                let a: RecordArgs = args(input)?;
                let r = Record::new(a.source, a.recipe, a.image, a.result, a.run)?;
                Ok(json!({
                    "key": r.key()?,
                    "output_key": r.output_key()?,
                    "row": output(&r.row())?,
                    "record": output(&r)?,
                }))
            }
            "next" => {
                let a: NextArgs = args(input)?;
                if let Some(held) = &a.held {
                    held.check()?;
                }
                Ok(json!({ "next": output(&next(&a.recipe, a.held.as_ref())?)? }))
            }
            "replaced" => {
                let a: ReplacedArgs = args(input)?;
                replaced(&a.record, &a.sha256, a.stored.as_ref())?;
                Ok(json!({ "replaced": true }))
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
