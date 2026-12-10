//! `web.charts`: charts drawn from rows at build time, for a post's ```` ```chart ```` fence and
//! for a page's chart block.
//!
//! - [`parse`] reads a fence's body (TOML) into a [`Spec`]; [`check`] reads its rows (inline
//!   `data`, or the CSV file `source` names under `content/`, which the caller looks up) into a
//!   [`Chart`]; [`render`] draws it as [`Rendered`]: the figure's HTML, the rules the page's own
//!   stylesheet needs, the feed's form and the text for search. [`fence`] does all three.
//! - A caller with its rows already builds [`Spec::new`] and [`Chart::new`].
//! - [`STYLESHEET`] is the crate's CSS, theme tokens only, for the site's stylesheet.
//!
//! Pure: text in, HTML and CSS out; no script, no `style` attribute, and the same input always
//! draws the same bytes.
#![forbid(unsafe_code)]

pub mod codes;
pub mod format;
pub mod render;
pub mod rows;
pub mod scale;
pub mod spec;

pub use format::Format;
pub use render::{Rendered, feed, plain, render};
pub use rows::{Chart, MAX_ROWS, Point, check, csv};
pub use spec::{Headline, Kind, Marker, Rows, Spec, parse};

use std::collections::BTreeMap;

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, unknown_tool};
use pigeon_kit::problem::{Location, Problems};
use pigeon_kit::{Declaration, Env, Placement, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The crate's stylesheet: every chart's look, in the theme's custom properties, so dark mode
/// and the theme's accent apply. A site appends it to its stylesheet once.
pub const STYLESHEET: &str = include_str!("../assets/charts.css");

/// Parses, checks and draws one fence's body: `index` is the chart's place among the page's
/// charts, `file` gives a source file's text by its repository path (`content/charts/…`).
/// With problems, `html`, `css`, `feed` and `plain` are empty.
pub fn fence<'a>(body: &str, index: usize, file: impl Fn(&str) -> Option<&'a str>) -> Rendered {
    match parse(body).and_then(|spec| check(&spec, file)) {
        Ok(chart) => render(&chart, index),
        Err(problems) => Rendered {
            problems,
            ..Rendered::default()
        },
    }
}

/// Moves problems at a fence's body (a file location with an empty path) into the file that
/// holds it: `path`, and `first_line` the line of the body's first line there. Problems in a
/// source file, or elsewhere, are kept as they are.
pub fn relocate(problems: Problems, path: &str, first_line: u32) -> Problems {
    problems
        .into_iter()
        .map(|mut p| {
            if let Some(Location::File {
                path: at,
                line,
                col,
            }) = &p.at
            {
                if at.is_empty() {
                    let line = if *line == 0 {
                        first_line
                    } else {
                        first_line + line - 1
                    };
                    p.at = Some(Location::file(path, line, *col));
                }
            }
            p
        })
        .collect()
}

/// What `web.charts` is: its tool and problem codes.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "web.charts",
        "Charts drawn from rows at build time: a fenced spec checked and rendered to HTML, an SVG and the page's own rules.",
        pigeon_kit::version!(),
    )
    .depends("web", "^0.4")
    .tool(
        tool("render")
            .read()
            .describe("Parses, checks and draws a chart fence's body, with the source files it reads.")
            .input(json!({ "type": "object", "required": ["body"] })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `web.charts`' tool.
pub struct Charts;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenderArgs {
    /// The fence's body.
    body: String,
    /// The chart's place among the page's charts.
    #[serde(default)]
    index: usize,
    /// Source files' text, by repository path (`content/charts/…`).
    #[serde(default)]
    files: BTreeMap<String, String>,
}

impl Pure for Charts {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "render" => {
                let a: RenderArgs = args(input)?;
                let r = fence(&a.body, a.index, |path| {
                    a.files.get(path).map(String::as_str)
                });
                r.problems.check()?;
                Ok(json!({
                    "html": r.html,
                    "css": r.css,
                    "feed": r.feed,
                    "plain": r.plain,
                }))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&super::declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn problems_move_into_the_post() {
        let r = fence("title = 1\n", 0, |_| None);
        let moved = relocate(r.problems, "content/posts/a.md", 10);
        assert_eq!(
            moved.iter().next().and_then(|p| p.at.clone()),
            Some(Location::file("content/posts/a.md", 10, 0))
        );
    }
}
