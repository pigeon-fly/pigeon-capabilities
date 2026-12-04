//! `site`: the one site template (design.md, "Web: one template, built from blocks"). A site is
//! pages of blocks and collections of Markdown entries, described by `.pigeon/site.toml`
//! (`template = "site@1"`).
//!
//! - [`build`]: the `public` variant. Pages, entries at their permalinks
//!   (`/blog/posts/:slug/`), Atom and RSS feeds, the sitemap, `robots.txt`, the 404 page and
//!   `search.json`. Pages under a private path (from the space's `[[access]]`, through
//!   `web.routes`) are written apart, `noindex`, and named in no public file.
//! - [`convert`]: a repository of `blog@1`, `blog@2`, `branding@1`, `fly@1`, `landing@1` or
//!   `timeline@1` as `site@1`'s, keeping its URLs.
//!
//! - [`console`]: the `console` variant (`variant = "console"`). The console page of every
//!   capability the space runs, from each one's `console.toml` and declaration (given as
//!   `options.console.catalogue`), with its one runtime script. What it may read and write,
//!   where it is served and which spaces it shows are `web.console`'s.
//!
//! Pure: the repository comes in as text, the files go out as data.
#![forbid(unsafe_code)]

pub mod build;
pub mod codes;
pub mod console;
pub mod convert;
pub mod feeds;

pub use build::{Built, Options, PageFile, build};
pub use convert::{Converted, convert};

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use pigeon_web::Repo;
use serde::Deserialize;
use serde_json::{Value, json};

/// What `site` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let repo = json!({
        "type": "object",
        "properties": {
            "files": { "type": "object", "additionalProperties": { "type": "string" } },
            "statics": { "type": "array", "items": { "type": "string" } }
        }
    });
    let mut d = Declaration::new(
        "site",
        "The one site template: pages from blocks, collections, permalinks, feeds and the sitemap, with private pages kept out.",
        pigeon_kit::version!(),
    )
    .depends("web", "^0.1")
    .depends("web.blocks", "^0.1")
    .depends("web.routes", "^0.1")
    .depends("web.console", "^0.1")
    .tool(
        tool("build")
            .read()
            .describe("Builds a site@1 repository: the public variant's files, public and private, or the console variant's from the space's catalogue.")
            .input(json!({
                "type": "object",
                "required": ["repo"],
                "properties": {
                    "repo": repo,
                    "options": {
                        "type": "object",
                        "properties": {
                            "canonical": { "type": "string" },
                            "private": { "type": "array" },
                            "console": {
                                "type": "object",
                                "properties": { "catalogue": { "type": "array" } }
                            }
                        }
                    }
                }
            })),
    )
    .tool(
        tool("convert")
            .read()
            .describe("Converts an old template's repository to site@1, noting what is left out.")
            .input(json!({ "type": "object", "required": ["repo"], "properties": { "repo": repo } })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `site`'s tools.
pub struct Site;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BuildArgs {
    repo: Repo,
    #[serde(default)]
    options: Options,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConvertArgs {
    repo: Repo,
}

impl Pure for Site {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "build" => {
                let a: BuildArgs = args(input)?;
                output(&build(&a.repo, &a.options)?)
            }
            "convert" => {
                let a: ConvertArgs = args(input)?;
                output(&convert(&a.repo)?)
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
