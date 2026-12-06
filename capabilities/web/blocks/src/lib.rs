//! `web.blocks`: the blocks a page is built from (design.md, "Web: one template, built from
//! blocks"), each a typed shape, a renderer and its CSS.
//!
//! - **Content blocks** ([`Block`]): `hero`, `prose`, `tiles`, `steps`, `posts`, `timeline`,
//!   `links`, and the site-wide [`chrome::header`] and [`chrome::footer`]; [`content::article`]
//!   renders one entry of a collection.
//! - **Sections** from `fly` ([`sections`]): `quotes`, `checklist`, `story`, `closing`,
//!   `events`, and `columns` to set blocks side by side.
//! - **Data blocks**: `stat`, `table`, `list`, `status`, `keyvalue`, `diff`, `chart`. On a
//!   public site their data is written in the page; in the console it is a read tool's answer
//!   ([`data::render_console`] draws a [`pigeon_kit::console::Block`]).
//! - **Forms** for the console's passkey-bound writes: [`forms::secret_form`] and
//!   [`forms::approval_card`].
//!
//! Pure: blocks render to HTML strings, and the few rules a page needs of its own ([`css`]) to a
//! string the site writes to a stylesheet; no inline script or style. Scripts are per block and
//! off where the site says so.
//! Ported from the platform's `branding` (hero, tiles, steps), `landing` (prose, links, the
//! example table), `blog` (posts, article) and `timeline` (the timeline, its file and checks).
#![forbid(unsafe_code)]

pub mod assets;
pub mod chrome;
pub mod codes;
pub mod content;
pub mod data;
pub mod forms;
pub mod hero;
pub mod rng;
pub mod sections;
pub mod timeline;
pub mod timeline_chart;
pub mod typing;
pub mod visuals;
pub mod walks;

use std::collections::BTreeMap;

pub use content::{
    Action, Block, Context, DateFormat, HeroStyle, MarkFit, PostsFilter, PostsGroup, Step,
    StepsStyle, TagPages, Tile, article, check, css, render, tag_name,
};
pub use visuals::Visual;

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use pigeon_web::Entry;
use serde::Deserialize;
use serde_json::{Value, json};

/// What `web.blocks` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let object = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        "web.blocks",
        "Blocks a page is built from: content and data blocks, and the console's forms, as HTML.",
        pigeon_kit::version!(),
    )
    .depends("web", "^0.3")
    .tool(
        tool("render")
            .read()
            .describe("Checks and renders one block, with the collections and timelines it reads.")
            .input(object(&["block"])),
    )
    .tool(
        tool("render_data")
            .read()
            .describe("Renders a console schema's data block from its read tool's answer.")
            .input(object(&["block", "answer"])),
    )
    .tool(
        tool("secret_form")
            .read()
            .describe("The form to enter a secret into a capability's slot.")
            .input(object(&["space", "capability", "slot"])),
    )
    .tool(
        tool("approval_card")
            .read()
            .describe("An approval card, to approve or refuse with a passkey.")
            .input(object(&["id", "space", "title", "digest"])),
    )
    .tool(
        tool("timeline")
            .read()
            .describe("Parses and checks a timeline file.")
            .input(object(&["file", "text"])),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `web.blocks`' tools.
pub struct Blocks;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenderArgs {
    block: Block,
    #[serde(default = "root")]
    page_path: String,
    #[serde(default = "yes")]
    scripts: bool,
    #[serde(default)]
    collections: BTreeMap<String, Vec<Entry>>,
    /// Timeline files' text, by repository path.
    #[serde(default)]
    timelines: BTreeMap<String, String>,
    #[serde(default)]
    now_ms: Option<i64>,
    /// The page's seed.
    #[serde(default)]
    seed: u64,
    /// The block's place on its page.
    #[serde(default)]
    index: usize,
    /// Each collection's tag pages, for `filter = "tags"`.
    #[serde(default)]
    tag_pages: BTreeMap<String, TagPages>,
    /// Whether links that leave the site end in `↗` (`[theme] external_arrow`).
    #[serde(default)]
    external_arrow: bool,
    /// Links drawn with a picture (`[[mark_links]]`).
    #[serde(default)]
    mark_links: Vec<pigeon_web::MarkLink>,
}

fn root() -> String {
    "/".into()
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DataArgs {
    block: pigeon_kit::console::Block,
    answer: Value,
    #[serde(default)]
    now_ms: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TimelineArgs {
    file: String,
    text: String,
}

impl Pure for Blocks {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "render" => {
                let a: RenderArgs = args(input)?;
                check(&a.block).check()?;
                let mut timelines = BTreeMap::new();
                let mut problems = Problems::new();
                for (file, text) in &a.timelines {
                    match timeline::parse(file, text) {
                        Ok(t) => {
                            timelines.insert(file.clone(), t);
                        }
                        Err(p) => problems.extend(p),
                    }
                }
                problems.check()?;
                let ctx = Context {
                    page_path: &a.page_path,
                    scripts: a.scripts,
                    collections: Some(&a.collections),
                    timelines: Some(&timelines),
                    now_ms: a.now_ms,
                    seed: a.seed,
                    index: a.index,
                    tags: Some(&a.tag_pages),
                    links: pigeon_web::html::LinkStyle {
                        external_arrow: a.external_arrow,
                        marks: &a.mark_links,
                    },
                };
                let html = render(&a.block, &ctx)?;
                Ok(json!({
                    "html": html,
                    "css": css(&a.block, &ctx),
                    "script": a.block.script(a.scripts),
                }))
            }
            "render_data" => {
                let a: DataArgs = args(input)?;
                Ok(json!({ "html": data::render_console(&a.block, &a.answer, a.now_ms) }))
            }
            "secret_form" => {
                let f: forms::SecretForm = args(input)?;
                Ok(json!({ "html": forms::secret_form(&f) }))
            }
            "approval_card" => {
                let c: forms::ApprovalCard = args(input)?;
                Ok(json!({ "html": forms::approval_card(&c) }))
            }
            "timeline" => {
                let a: TimelineArgs = args(input)?;
                output(&timeline::parse(&a.file, &a.text)?)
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

    #[test]
    fn every_block_type_is_named() {
        for name in super::Block::TYPES {
            let e = serde_json::from_value::<super::Block>(serde_json::json!({ "type": name }))
                .err()
                .map(|e| e.to_string())
                .unwrap_or_default();
            assert!(!e.contains("unknown variant"), "{name}: {e}");
        }
        let e = serde_json::from_value::<super::Block>(serde_json::json!({ "type": "nope" }))
            .expect_err("unknown")
            .to_string();
        let listed = e.matches('`').count() / 2 - 1;
        assert_eq!(listed, super::Block::TYPES.len(), "{e}");
    }
}
