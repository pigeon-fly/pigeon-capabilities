//! `web`: the shared site model every web crate uses (design.md, "Web: one template, built from
//! blocks"): `.pigeon/site.toml` and its collections, Markdown, safe links, escaping, front
//! matter, dates, the document shell and theme tokens, and a built site as data ([`Output`]),
//! with its digest; how a bucket holds it ([`publish`]) and serves it ([`serve`]).
//!
//! Ported from the platform's templates (`blog`: `markdown.rs`, `content.rs`, `site.rs`, the
//! `Date`; `landing` and `timeline`: `safe_link`). One rule is new: raw HTML in Markdown is
//! shown as text.
//!
//! Pure: no I/O, no clock. Static files are seen by path only.
#![forbid(unsafe_code)]

pub mod codes;
pub mod config;
pub mod date;
pub mod front;
pub mod html;
pub mod look;
pub mod markdown;
pub mod model;
pub mod publish;
pub mod serve;
pub mod shell;

pub use config::{
    ArticleAlign, Backdrop, Collection, Density, Font, Footer, FooterLayout, FooterStyle, Link,
    MarkLink, Permalink, SiteConfig, SiteName, TagPermalink, TemplateRef, Theme, Variant,
};
pub use date::Date;
pub use model::{Entry, File, Output, PRIVATE_PREFIX, Repo};

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// What `web` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "web",
        "The web's shared model: site.toml, Markdown, safe links and built sites as data.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("site_toml")
            .read()
            .describe("Parses and checks a .pigeon/site.toml for a template and its majors.")
            .input(json!({
                "type": "object",
                "required": ["text"],
                "properties": {
                    "text": { "type": "string" },
                    "template": { "type": "string" },
                    "majors": { "type": "array", "items": { "type": "integer" } }
                }
            })),
    )
    .tool(
        tool("markdown")
            .read()
            .describe("Renders Markdown as every site does, and lists its unsafe links.")
            .input(json!({
                "type": "object",
                "required": ["text"],
                "properties": { "text": { "type": "string" }, "path": { "type": "string" } }
            })),
    )
    .tool(
        tool("safe_link")
            .read()
            .describe("Whether a link may be written in a page.")
            .input(json!({
                "type": "object",
                "required": ["link"],
                "properties": { "link": { "type": "string" } }
            })),
    )
    .tool(
        tool("front_matter")
            .read()
            .describe("Parses a Markdown file's +++ front matter.")
            .input(json!({
                "type": "object",
                "required": ["file", "text"],
                "properties": { "file": { "type": "string" }, "text": { "type": "string" } }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `web`'s tools.
pub struct Web;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SiteTomlArgs {
    text: String,
    #[serde(default = "site_name")]
    template: String,
    #[serde(default = "first_major")]
    majors: Vec<u64>,
}

fn site_name() -> String {
    config::TEMPLATE.into()
}

fn first_major() -> Vec<u64> {
    vec![1]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MarkdownArgs {
    text: String,
    #[serde(default = "root")]
    path: String,
}

fn root() -> String {
    "/".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkArgs {
    link: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FrontArgs {
    file: String,
    text: String,
}

impl Pure for Web {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "site_toml" => {
                let a: SiteTomlArgs = args(input)?;
                let c = config::parse_site(
                    &a.text,
                    (&a.template, &a.majors),
                    &[Variant::Public, Variant::Console],
                )?;
                output(&c)
            }
            "markdown" => {
                let a: MarkdownArgs = args(input)?;
                let unsafe_links: Vec<Value> = markdown::unsafe_links(&a.text)
                    .into_iter()
                    .map(|(line, link)| json!({ "line": line, "link": link }))
                    .collect();
                Ok(json!({
                    "html": markdown::render(&a.text, &a.path),
                    "unsafe_links": unsafe_links,
                }))
            }
            "safe_link" => {
                let a: LinkArgs = args(input)?;
                Ok(json!({ "safe": html::safe_link(&a.link) }))
            }
            "front_matter" => {
                let a: FrontArgs = args(input)?;
                let p = front::parse(&a.file, &a.text)?;
                Ok(json!({ "front": p.front, "body": p.body, "body_line": p.body_line }))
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
