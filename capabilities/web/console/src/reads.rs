//! The console's reads (design.md, "How it is built"): the browser may call exactly the read
//! tools some schema references, in a space that lets it, and nothing else. `ops.rs`'s
//! hand-kept list goes.
//!
//! A block's source names one of its capability's read tools and its arguments. An argument
//! written `"$name"` is filled by the host from the space the console shows ([`CONTEXT`]), so a
//! pure capability's read is answered over the space's own state: `{ record = "$record" }`
//! reads the space's record. Every required input of the tool must be given, literally or from
//! the context ([`check_sources`], `web.console.context`).

use std::collections::BTreeSet;

use pigeon_kit::address::ToolRef;
use pigeon_kit::console::{Block, ConsoleSchema, Source, sources};
use pigeon_kit::{Address, Declaration, Problem, Problems};
use serde_json::{Map, Value};

use crate::codes;
use crate::spaces::Choice;

/// What the host fills an argument `"$name"` with, from the space a panel shows.
pub const CONTEXT: &[(&str, &str)] = &[
    ("space", "the space's id"),
    ("person", "the signed-in person's id"),
    ("record", "the space's record"),
    ("records", "the records of the other spaces the person sees"),
    (
        "table",
        "the space's zones, routes, access and lends (web.routes' table)",
    ),
    (
        "site_toml",
        "the .pigeon/site.toml of the space's site at its primary zone's root",
    ),
    ("access", "the person's memberships, as they are now"),
    ("caller", "the person and the console's app"),
    ("source", "the console's own space's record"),
    ("offer", "what the host carries (the catalogue)"),
    ("offers", "what each space runs"),
    (
        "current",
        "what the approvals executor checks against: the writes carried and the policy",
    ),
    ("proposal", "the proposal a card shows"),
    ("approval", "the approval a card shows"),
    ("options", "the capability's own options in the record"),
    ("primary_zone", "the space's primary zone"),
    (
        "destinations",
        "the mail provider's verified addresses, as last read",
    ),
];

/// The context names `source`'s arguments use.
pub fn context_refs(source: &Source) -> Vec<&str> {
    source
        .args
        .values()
        .filter_map(Value::as_str)
        .filter_map(|s| s.strip_prefix('$'))
        .collect()
}

/// Every source of `schema` against `d`'s tools: each `$name` a known context, and every
/// required input given. Each problem is at its dotted path.
pub fn check_sources(schema: &ConsoleSchema, d: &Declaration) -> Problems {
    let mut out = Problems::new();
    let mut check = |source: &Source, at: String| {
        for name in context_refs(source) {
            if !CONTEXT.iter().any(|(n, _)| *n == name) {
                out.push(
                    Problem::error(
                        codes::CONTEXT,
                        format!("`${name}` is not something the host fills"),
                    )
                    .at_path(format!("{at}.args"))
                    .with(
                        "context",
                        CONTEXT.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
                    ),
                );
            }
        }
        let Some(tool) = d.find_full_tool(&source.tool) else {
            return;
        };
        let required = tool.input_schema["required"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for r in required.iter().filter_map(Value::as_str) {
            if !source.args.contains_key(r) {
                out.push(
                    Problem::error(
                        codes::CONTEXT,
                        format!(
                            "{} needs `{r}`: give it, or `\"$name\"` from the space",
                            source.tool
                        ),
                    )
                    .at_path(format!("{at}.args"))
                    .with("input", r),
                );
            }
        }
    };
    for (i, p) in schema.panels.iter().enumerate() {
        for (j, b) in p.blocks.iter().enumerate() {
            check(b.source(), format!("panel.{i}.block.{j}.source"));
        }
    }
    for (i, s) in schema.secrets.iter().enumerate() {
        if let Some(state) = &s.state {
            check(state, format!("secret.{i}.state"));
        }
    }
    out
}

/// A source's arguments with each `"$name"` filled from `context`.
pub fn bind_args(source: &Source, context: &Map<String, Value>) -> Result<Value, Problems> {
    let mut out = Map::new();
    for (k, v) in &source.args {
        let value = match v.as_str().and_then(|s| s.strip_prefix('$')) {
            Some(name) => context.get(name).cloned().ok_or_else(|| {
                Problems::one(
                    Problem::error(
                        codes::CONTEXT,
                        format!("the host has no `{name}` for this space"),
                    )
                    .with("context", name),
                )
            })?,
            None => v.clone(),
        };
        out.insert(k.clone(), value);
    }
    Ok(Value::Object(out))
}

/// The read list: every read tool a schema of the catalogue references, once, in order.
pub fn read_list(catalogue: &[(Declaration, ConsoleSchema)]) -> Vec<ToolRef> {
    let mut out: Vec<ToolRef> = Vec::new();
    for (_, s) in catalogue {
        for t in sources(s) {
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

/// Whether the browser may make this read: the tool is on the read list, and the space it
/// addresses is one the console shows and reads it there. The host still asks `permitted`.
pub fn allowed(call: &Address, list: &[ToolRef], choices: &[Choice]) -> Result<(), Problems> {
    let name = format!("{}.{}", call.capability, call.tool);
    let listed = list.iter().any(|t| t.to_string() == name);
    let here = choices
        .iter()
        .any(|c| c.space == call.space.id && c.reads(&name));
    if listed && here && call.space.is_local() {
        Ok(())
    } else {
        Err(Problems::one(
            Problem::error(
                codes::READ,
                format!("the console does not read {name} in {}", call.space.id),
            )
            .with("tool", name.as_str()),
        ))
    }
}

/// One block drawn from its read's answer (`web.blocks`' data blocks), or the read's problems
/// in words.
pub fn render(block: &Block, answer: Result<&Value, &Problems>, now_ms: i64) -> String {
    match answer {
        Ok(v) => pigeon_web_blocks::data::render_console(block, v, Some(now_ms)),
        Err(p) => problems_html(p.iter().map(|x| (x.code.as_str(), x.message.as_str()))),
    }
}

/// Problems, by code and message, in a block's place.
pub(crate) fn problems_html<'a>(items: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    use pigeon_web::html::esc;
    let mut o = String::from("<div class=\"block data problems\"><ul>");
    for (code, message) in items {
        o.push_str(&format!(
            "<li><code>{}</code> {}</li>",
            esc(code),
            esc(message)
        ));
    }
    o.push_str("</ul></div>");
    o
}

/// Every check of a catalogue's schemas: `kit::console::check` and [`check_sources`] for each,
/// each problem under the capability's name.
pub fn check_catalogue(catalogue: &[(Declaration, ConsoleSchema)]) -> Problems {
    let mut out = Problems::new();
    let mut seen = BTreeSet::new();
    for (d, s) in catalogue {
        if !seen.insert(d.name.as_str()) {
            out.push(Problem::error(
                pigeon_kit::codes::declare::DUPLICATE,
                format!("{} has two console schemas", d.name),
            ));
        }
        let mut p = pigeon_kit::console::check(s, d);
        p.extend(check_sources(s, d));
        out.extend(p.under(&d.name));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_kit::console::parse;
    use pigeon_kit::{Version, tool};
    use serde_json::json;

    fn d() -> Declaration {
        Declaration::new("spaces", "S", Version::new(1, 0, 0)).tool(
            tool("digest")
                .read()
                .input(json!({"type": "object", "required": ["record"]})),
        )
    }

    #[test]
    fn context_is_named_and_required_inputs_given() {
        let good = parse(
            "c",
            "[[panel]]\narea=\"spaces\"\ntitle=\"R\"\n[[panel.block]]\ntype=\"stat\"\nfield=\"digest\"\nsource={tool=\"spaces.digest\", args={record=\"$record\"}}\n",
        )
        .unwrap();
        assert!(check_sources(&good, &d()).is_empty());
        let bad = parse(
            "c",
            "[[panel]]\narea=\"spaces\"\ntitle=\"R\"\n[[panel.block]]\ntype=\"stat\"\nfield=\"digest\"\nsource={tool=\"spaces.digest\", args={other=\"$nope\"}}\n",
        )
        .unwrap();
        assert_eq!(
            check_sources(&bad, &d()).codes(),
            ["web.console.context", "web.console.context"]
        );
        let src = good.panels[0].blocks[0].source();
        let ctx = json!({"record": {"id": "home-a"}});
        assert_eq!(
            bind_args(src, ctx.as_object().unwrap()).unwrap(),
            json!({"record": {"id": "home-a"}})
        );
        assert_eq!(
            bind_args(src, &Map::new()).unwrap_err().codes(),
            ["web.console.context"]
        );
    }
}
