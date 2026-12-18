//! `content.browse`: what a space holds, as rows its host stores (design.md, "Domains and roles").
//!
//! - [`index_rows`]: the dedupe index rows a manifest part adds (blobs, sightings, hints).
//! - [`project_lines`]: the browse tree's nodes and entries (accounts, buckets or mailboxes,
//!   folders, archives, files), only from lines that prove bytes are stored.
//! - [`part_history`] and [`page`]: a run's history, every line, paged and filtered.
//! - [`run_view`]: a run by its source paths, one folder at a time, a zip's members inside
//!   it.
//! - [`tree_csv`] and [`tree_part`]: a run's tree as CSV, each source path beside its blob,
//!   one part beside each manifest part (`trees/{run}/`).
//!
//! The rows are typed; the host's storage (SQLite, D1) holds them, each insert idempotent.
#![forbid(unsafe_code)]

pub mod codes;
pub mod history;
pub mod index;
pub mod paths;
pub mod tree;
pub mod view;

pub use history::{
    Cursor, MAX_PAGE, PartHistory, Query, RunEntry, entry, page, part_history, replay_frame,
    verdict_name,
};
pub use index::{BlobRow, HintRow, IndexRows, SightingRow, index_rows, proves_stored};
pub use paths::{TREE_HEADER, TREES, blob_of, tree_csv, tree_key, tree_part, tree_prefix};
pub use tree::{
    BANDS, Entry, Node, NodeKind, Projected, Projection, ROOT, account_id, bucket_id, folder_id,
    occurrence, project, project_lines,
};
pub use view::{File, Folder, IN_ZIP, MAX_VIEW, RunView, path, run_view, valid_dir};

use pigeon_content_manifest::{ManifestLine, valid_run};
use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// What `content.browse` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let lines = json!({
        "type": "object",
        "required": ["run", "lines"],
        "properties": {
            "run": { "type": "string" },
            "lines": { "type": "array", "items": { "type": "object" } },
            "dry_run": { "type": "boolean" }
        }
    });
    let mut d = Declaration::new(
        "content.browse",
        "What a space holds, as a tree: index rows, browse nodes and entries, and run history.",
        pigeon_kit::version!(),
    )
    .depends("content", "^0.1")
    .depends("content.archive", "^0.1")
    .depends("content.manifest", "^0.1")
    .tool(
        tool("index")
            .read()
            .describe("The dedupe index rows a manifest part adds.")
            .input(lines.clone()),
    )
    .tool(
        tool("tree")
            .read()
            .describe("The browse tree's nodes and entries a manifest part adds.")
            .input(lines),
    )
    .tool(
        tool("history")
            .read()
            .describe("A page of a run's history from one manifest part's text.")
            .input(json!({
                "type": "object",
                "required": ["query", "text"],
                "properties": {
                    "query": { "type": "object" },
                    "text": { "type": "string" },
                    "dry_run": { "type": "boolean" }
                }
            })),
    )
    .tool(
        tool("run_view")
            .read()
            .describe("One folder of a run by its source paths: sub-folders, then files.")
            .input(json!({
                "type": "object",
                "required": ["lines"],
                "properties": {
                    "lines": { "type": "array", "items": { "type": "object" } },
                    "dir": { "type": "string" },
                    "dry_run": { "type": "boolean" }
                }
            })),
    )
    .tool(
        tool("tree_csv")
            .read()
            .describe("A run's tree as CSV: each line's source path beside its blob.")
            .input(json!({
                "type": "object",
                "required": ["lines"],
                "properties": {
                    "lines": { "type": "array", "items": { "type": "object" } }
                }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `content.browse`'s tools.
pub struct Browse;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinesArgs {
    run: String,
    lines: Vec<ManifestLine>,
    #[serde(default)]
    dry_run: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ViewArgs {
    lines: Vec<ManifestLine>,
    #[serde(default)]
    dir: String,
    #[serde(default)]
    dry_run: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CsvArgs {
    lines: Vec<ManifestLine>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryArgs {
    query: Query,
    text: String,
    #[serde(default)]
    dry_run: bool,
}

fn query_problem(why: &str, at: &str) -> Problems {
    Problems::one(Problem::error(codes::QUERY, why).at_path(at))
}

impl Pure for Browse {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "index" | "tree" => {
                let a: LinesArgs = args(input)?;
                if !valid_run(&a.run) {
                    return Err(query_problem("not a run id", "run"));
                }
                Ok(if tool == "index" {
                    json!(index_rows(&a.run, &a.lines, a.dry_run))
                } else {
                    json!(project_lines(&a.lines, a.dry_run))
                })
            }
            "history" => {
                let a: HistoryArgs = args(input)?;
                if !a.query.valid() {
                    return Err(query_problem(
                        "a run id, a cursor within bounds, a known verdict, a reason of \
                         `a-z_` and a limit of 1 to 50",
                        "query",
                    ));
                }
                match part_history(a.query.cursor.part, &a.text, a.dry_run) {
                    Some(h) => {
                        let (entries, next) = page(&a.query, &h);
                        Ok(json!({
                            "entries": entries,
                            "next": next,
                            "lines": h.lines,
                            "invalid": h.invalid
                        }))
                    }
                    None => Ok(json!({ "too_large": true })),
                }
            }
            "run_view" => {
                let a: ViewArgs = args(input)?;
                if !valid_dir(&a.dir) {
                    return Err(query_problem("empty, or a folder ending in /", "dir"));
                }
                Ok(json!(run_view(&a.lines, &a.dir, a.dry_run)))
            }
            "tree_csv" => {
                let a: CsvArgs = args(input)?;
                Ok(json!({ "csv": tree_csv(&a.lines) }))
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
