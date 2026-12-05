//! `web.routes`: a space's zones and its one table of what answers at each host and path, and
//! who may enter (design.md, "Zones and routes: several domains, one table").
//!
//! [`compile`] checks a [`Table`] (the record's `[[zone]]`, `[[route]]`, `[[access]]`,
//! `[[lend]]` and the console's mount) and answers a [`Compiled`] table, the data the plan
//! installs with the space's Worker; [`resolve`] answers one request: an [`Answer`] (a site's
//! file, a redirect, the console, a lent name forwarded, the Worker's own paths, or nothing)
//! and an [`Access`] (public, or a passkey for someone `allow` names).
//!
//! - **The longest path wins**; two routes may not take the same host and path; a host either
//!   redirects or is served.
//! - **A second zone answers 404** until a route says otherwise (open question 21, decided);
//!   [`compile`] notes each zone with no route.
//! - **A private path admits** the space's members, invited visitors and named groups (open
//!   question 22, decided); people of a federated space are invited as visitors.
//!
//! Ported from the platform's `instances/redirects.rs` (the redirect map and its answer),
//! `record.rs` (`redirect_target`, the redirect checks) and `site_mount.rs` (path mounts).
#![forbid(unsafe_code)]

pub mod codes;
pub mod compile;
pub mod gate;
pub mod names;
pub mod resolve;
pub mod table;

use std::collections::BTreeSet;

pub use compile::{Compiled, Host, Mount, Target, compile};
pub use names::Who;
pub use resolve::{Access, Answer, Resolved, SitePrivate, canonical, private_paths, resolve};
pub use table::{AccessRule, ConsoleMount, Face, Lend, Redirect, Route, Table, Use, Zone};

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, codes as kit_codes, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// A console mounted on a path shares its host's origin, so every site on that host must be
/// script-free (`console.shared_origin_scripts`). `scripted` names the sites whose builds use
/// a script.
pub fn shared_origin(table: &Compiled, scripted: &BTreeSet<String>) -> Problems {
    let mut out = Problems::new();
    for (host, h) in &table.hosts {
        let Host::Served { mounts, .. } = h else {
            continue;
        };
        let console_on_path = mounts
            .iter()
            .any(|m| m.target == Target::Console && m.path != "/");
        if !console_on_path {
            continue;
        }
        for m in mounts {
            if let Target::Site(site) = &m.target
                && scripted.contains(site)
            {
                out.push(
                    Problem::error(
                        kit_codes::console::SHARED_ORIGIN_SCRIPTS,
                        format!(
                            "the console shares {host} with the site {site}, which runs scripts: set `scripts = false` in its site.toml, or mount the console on a subdomain"
                        ),
                    )
                    .with("site", site.as_str())
                    .with("host", host.as_str()),
                );
            }
        }
    }
    out
}

fn table_schema() -> Value {
    json!({ "type": "object", "description": "The record's zone, route, access and lend rows, and the console's mount." })
}

/// What `web.routes` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "web.routes",
        "Zones and routes: what answers at each host and path, and who may enter.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("check")
            .read()
            .describe("Checks a space's table and answers it compiled, with its notes.")
            .input(json!({ "type": "object", "required": ["table"], "properties": { "table": table_schema() } })),
    )
    .tool(
        tool("resolve")
            .read()
            .describe("What answers a host and path, and who may enter.")
            .input(json!({
                "type": "object",
                "required": ["table", "host", "path"],
                "properties": {
                    "table": table_schema(),
                    "host": { "type": "string" },
                    "path": { "type": "string" }
                }
            })),
    )
    .tool(
        tool("site_paths")
            .read()
            .describe("A site's canonical base URL and its private paths, for its build.")
            .input(json!({
                "type": "object",
                "required": ["table", "site"],
                "properties": { "table": table_schema(), "site": { "type": "string" } }
            })),
    )
    .tool(
        tool("shared_origin")
            .read()
            .describe("Whether a path-mounted console shares a host with a site that runs scripts.")
            .input(json!({
                "type": "object",
                "required": ["table", "scripted"],
                "properties": {
                    "table": table_schema(),
                    "scripted": { "type": "array", "items": { "type": "string" } }
                }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `web.routes`' tools.
pub struct Routes;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckArgs {
    table: Table,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveArgs {
    table: Table,
    host: String,
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SiteArgs {
    table: Table,
    site: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SharedArgs {
    table: Table,
    scripted: BTreeSet<String>,
}

impl Pure for Routes {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "check" => {
                let a: CheckArgs = args(input)?;
                let c = compile(&a.table)?;
                output(&c)
            }
            "resolve" => {
                let a: ResolveArgs = args(input)?;
                let c = compile(&a.table)?;
                output(&resolve(&c, &a.host, &a.path))
            }
            "site_paths" => {
                let a: SiteArgs = args(input)?;
                let c = compile(&a.table)?;
                Ok(json!({
                    "canonical": canonical(&c, &a.site),
                    "private": private_paths(&c, &a.site),
                }))
            }
            "shared_origin" => {
                let a: SharedArgs = args(input)?;
                let c = compile(&a.table)?;
                shared_origin(&c, &a.scripted).into_result(json!({ "ok": true }))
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
