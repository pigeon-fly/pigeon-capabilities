//! A capability's console schema (design.md, "The console: each capability's schema, built by
//! `site`").
//!
//! Each capability owns a `console.toml` beside its code: panels in areas, each a list of data
//! blocks bound to the capability's own **read** tools, and the secret slots it needs filled.
//! It is data, not code; `site`'s `console` variant draws it. [`check`] holds a schema to what
//! its capability declares, so a schema can only show what the capability's own reads answer.
//!
//! ```
//! use pigeon_kit_console::{check, parse};
//! use pigeon_kit_declare::{Declaration, tool};
//! use pigeon_kit_version::Version;
//!
//! let schema = parse("console.toml", r#"
//! [[panel]]
//! area  = "email"
//! title = "Imports"
//!
//!   [[panel.block]]
//!   type    = "table"
//!   source  = { tool = "email.import.runs" }
//!   columns = [{ field = "source", label = "From" }, { field = "bytes", format = "bytes" }]
//!   empty   = "No imports yet."
//! "#).unwrap();
//! let d = Declaration::new("email.import", "Import mail", Version::new(1, 0, 0))
//!     .tool(tool("runs").read());
//! assert!(check(&schema, &d).is_empty());
//! ```
#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use pigeon_kit_address::ToolRef;
use pigeon_kit_declare::{Access, Declaration};
use pigeon_kit_problem::{Problem, Problems, codes};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A console area: one item of the console's navigation. Ids are stable once shipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Area {
    pub id: &'static str,
    pub title: &'static str,
}

const fn area(id: &'static str, title: &'static str) -> Area {
    Area { id, title }
}

/// The known areas, in the navigation's order: an overview, the approvals the person answers,
/// one per domain, and the settings and timeline every space has.
pub const AREAS: &[Area] = &[
    area("overview", "Overview"),
    area("approvals", "Approvals"),
    area("spaces", "Spaces"),
    area("web", "Site"),
    area("email", "Email"),
    area("buckets", "Buckets"),
    area("content", "Content"),
    area("transfer", "Transfers"),
    area("git", "Code"),
    area("ci", "CI"),
    area("models", "Models"),
    area("agents", "Agents"),
    area("cloud", "Cloud"),
    area("apps", "Apps"),
    area("architecture", "Architecture"),
    area("identity", "Access"),
    area("policy", "Policy"),
    area("settings", "Settings"),
    area("timeline", "Timeline"),
];

/// The area with id `id`.
pub fn find_area(id: &str) -> Option<&'static Area> {
    AREAS.iter().find(|a| a.id == id)
}

/// A capability's console schema: its `console.toml`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsoleSchema {
    #[serde(default, rename = "panel", skip_serializing_if = "Vec::is_empty")]
    pub panels: Vec<Panel>,
    #[serde(default, rename = "secret", skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<SecretSlot>,
}

/// A panel: blocks under a title, in an area.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    /// A known area's id ([`AREAS`]).
    pub area: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The command or MCP tool that proposes a change here, shown ready to copy. The console
    /// never edits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub propose: Option<String>,
    #[serde(default, rename = "block")]
    pub blocks: Vec<Block>,
}

/// Where a block's data comes from: one of the capability's read tools, by its full name
/// (`email.import.runs`), with fixed arguments. The space is the console's, at run time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub tool: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub args: Map<String, Value>,
}

/// How a value is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    #[default]
    Text,
    /// A whole number, grouped.
    Count,
    /// A size, in the largest whole unit.
    Bytes,
    /// Milliseconds, as `1h30m`.
    Duration,
    /// UTC milliseconds or RFC 3339, as a time.
    Time,
    /// As a date.
    Date,
    /// As a time relative to now ("12 min ago").
    Ago,
    /// A state word, with its colour.
    State,
    /// An amount of money (USD).
    Money,
    Percent,
    /// Monospace.
    Code,
    /// A link (a site path or an http(s) URL).
    Link,
    Bool,
}

/// A table column, or a key-value row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Column {
    /// A dotted path in each row (or in the answer, for a key-value block).
    pub field: String,
    /// Its heading; the field when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<Format>,
}

/// A chart's kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    #[default]
    Line,
    Bar,
}

/// A data block. On the wire, `type` names it: `stat`, `table`, `list`, `status`, `keyvalue`,
/// `diff`, `chart`, `timeline`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Block {
    /// One number or word, large.
    Stat {
        source: Source,
        field: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<Format>,
    },
    /// Rows under columns.
    Table {
        source: Source,
        /// Where the rows are in the answer; the answer itself when empty.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        rows: String,
        columns: Vec<Column>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        empty: String,
    },
    /// Items, each a title and an optional detail line.
    List {
        source: Source,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        items: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        empty: String,
    },
    /// A state word with its colour, and a line.
    Status {
        source: Source,
        field: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Labelled values from one answer.
    #[serde(rename = "keyvalue")]
    KeyValue { source: Source, rows: Vec<Column> },
    /// Two values side by side, before and after.
    Diff {
        source: Source,
        before: String,
        after: String,
    },
    /// A series over time or categories.
    Chart {
        source: Source,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        series: String,
        x: String,
        y: String,
        #[serde(default)]
        kind: ChartKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<Format>,
    },
    /// Dated events on one spine (the `timeline` block, live).
    Timeline {
        source: Source,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        items: String,
    },
}

impl Block {
    /// Its type's name.
    pub fn type_name(&self) -> &'static str {
        match self {
            Block::Stat { .. } => "stat",
            Block::Table { .. } => "table",
            Block::List { .. } => "list",
            Block::Status { .. } => "status",
            Block::KeyValue { .. } => "keyvalue",
            Block::Diff { .. } => "diff",
            Block::Chart { .. } => "chart",
            Block::Timeline { .. } => "timeline",
        }
    }

    /// Where its data comes from.
    pub fn source(&self) -> &Source {
        match self {
            Block::Stat { source, .. }
            | Block::Table { source, .. }
            | Block::List { source, .. }
            | Block::Status { source, .. }
            | Block::KeyValue { source, .. }
            | Block::Diff { source, .. }
            | Block::Chart { source, .. }
            | Block::Timeline { source, .. } => source,
        }
    }

    /// The fields it reads: `(where the items are, or "" for the answer itself, field)`.
    pub fn fields(&self) -> Vec<(&str, &str)> {
        match self {
            Block::Stat { field, .. } => vec![("", field.as_str())],
            Block::Status { field, detail, .. } => {
                let mut v = vec![("", field.as_str())];
                if let Some(d) = detail {
                    v.push(("", d.as_str()));
                }
                v
            }
            Block::Table { rows, columns, .. } => columns
                .iter()
                .map(|c| (rows.as_str(), c.field.as_str()))
                .collect(),
            Block::List {
                items,
                title,
                detail,
                ..
            } => {
                let mut v = vec![(items.as_str(), title.as_str())];
                if let Some(d) = detail {
                    v.push((items.as_str(), d.as_str()));
                }
                v
            }
            Block::KeyValue { rows, .. } => rows.iter().map(|c| ("", c.field.as_str())).collect(),
            Block::Diff { before, after, .. } => vec![("", before.as_str()), ("", after.as_str())],
            Block::Chart { series, x, y, .. } => {
                vec![(series.as_str(), x.as_str()), (series.as_str(), y.as_str())]
            }
            Block::Timeline { .. } => Vec::new(),
        }
    }
}

/// A secret a person enters in the console. Its value never comes back: the console shows only
/// the state words its `state` tool answers (`set`, `missing`, `expires_soon`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretSlot {
    /// A secret the capability declares.
    pub name: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// The read tool that answers the slot's state, never its value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<Source>,
}

/// Parses a `console.toml`; `file` names it in problems (`console.parse`, at the line).
pub fn parse(file: &str, text: &str) -> Result<ConsoleSchema, Problems> {
    toml::from_str(text).map_err(|e| {
        let (line, col) = e.span().map_or((0, 0), |s| line_col(text, s.start));
        Problems::one(
            Problem::error(
                codes::console::PARSE,
                format!("the console schema does not parse: {}", e.message()),
            )
            .at_file(file, line, col),
        )
    })
}

fn line_col(text: &str, offset: usize) -> (u32, u32) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (
        u32::try_from(line).unwrap_or(u32::MAX),
        u32::try_from(col).unwrap_or(u32::MAX),
    )
}

/// Checks a source: a full tool name of `d` (`<d.name>.<tool>`), declared, and a read.
fn check_source(source: &Source, d: &Declaration, at: &str, out: &mut Problems) {
    let at = format!("{at}.tool");
    let Some(tool) = d.find_full_tool(&source.tool) else {
        out.push(
            Problem::error(
                codes::console::SOURCE,
                format!(
                    "`{}` is not a tool of {}: a schema shows only its own capability's reads",
                    source.tool, d.name
                ),
            )
            .at_path(at)
            .with("tool", source.tool.as_str()),
        );
        return;
    };
    if tool.access != Access::Read {
        out.push(
            Problem::error(
                codes::console::NOT_READ,
                format!(
                    "`{}` is not a read tool: the console only reads",
                    source.tool
                ),
            )
            .at_path(at)
            .with("tool", source.tool.as_str()),
        );
    }
}

/// What is wrong with `schema` for the capability `d` declares: unknown areas, empty titles,
/// sources that are not `d`'s read tools, blocks missing their fields, and secret slots `d`
/// does not declare (or declares twice). Each problem is at its dotted path
/// (`panel.0.block.2.source.tool`).
pub fn check(schema: &ConsoleSchema, d: &Declaration) -> Problems {
    let mut out = Problems::new();
    for (i, panel) in schema.panels.iter().enumerate() {
        let at = format!("panel.{i}");
        if find_area(&panel.area).is_none() {
            out.push(
                Problem::error(
                    codes::console::AREA,
                    format!("`{}` is not a console area", panel.area),
                )
                .at_path(format!("{at}.area"))
                .with("areas", AREAS.iter().map(|a| a.id).collect::<Vec<_>>()),
            );
        }
        if panel.title.trim().is_empty() {
            out.push(
                Problem::error(codes::console::BLOCK, "a panel has a title")
                    .at_path(format!("{at}.title")),
            );
        }
        if panel.blocks.is_empty() {
            out.push(
                Problem::error(
                    codes::console::BLOCK,
                    format!("the panel {} has no blocks", panel.title),
                )
                .at_path(at.clone()),
            );
        }
        for (j, block) in panel.blocks.iter().enumerate() {
            let at = format!("{at}.block.{j}");
            check_source(block.source(), d, &format!("{at}.source"), &mut out);
            let empty_field = block.fields().iter().any(|(_, f)| f.trim().is_empty());
            let no_columns = match block {
                Block::Table { columns, .. } => columns.is_empty(),
                Block::KeyValue { rows, .. } => rows.is_empty(),
                _ => false,
            };
            if empty_field || no_columns {
                out.push(
                    Problem::error(
                        codes::console::BLOCK,
                        format!("a {} block names the fields it shows", block.type_name()),
                    )
                    .at_path(at),
                );
            }
        }
    }
    let mut seen = BTreeSet::new();
    for (i, slot) in schema.secrets.iter().enumerate() {
        let at = format!("secret.{i}");
        if !d.secrets.iter().any(|s| s.name == slot.name) {
            out.push(
                Problem::error(
                    codes::console::SECRET,
                    format!("{} declares no secret `{}`", d.name, slot.name),
                )
                .at_path(format!("{at}.name")),
            );
        }
        if !seen.insert(slot.name.as_str()) {
            out.push(
                Problem::error(
                    codes::console::SECRET,
                    format!("the slot `{}` appears twice", slot.name),
                )
                .at_path(format!("{at}.name")),
            );
        }
        if let Some(state) = &slot.state {
            check_source(state, d, &format!("{at}.state"), &mut out);
        }
    }
    out
}

/// The read tools a schema references, once each, in order: the console's read list is
/// derived from these, not kept by hand.
pub fn sources(schema: &ConsoleSchema) -> Vec<ToolRef> {
    let mut out: Vec<ToolRef> = Vec::new();
    let all = schema
        .panels
        .iter()
        .flat_map(|p| p.blocks.iter().map(Block::source))
        .chain(schema.secrets.iter().filter_map(|s| s.state.as_ref()));
    for s in all {
        if let Ok(t) = ToolRef::parse(&s.tool)
            && !out.contains(&t)
        {
            out.push(t);
        }
    }
    out
}

fn at<'a>(v: &'a Value, path: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    if path.is_empty() {
        return v;
    }
    path.split('.')
        .try_fold(v, |v, key| match v {
            Value::Object(o) => o.get(key),
            Value::Array(a) => key.parse::<usize>().ok().and_then(|i| a.get(i)),
            _ => None,
        })
        .unwrap_or(&NULL)
}

/// Checks every field a block reads against sample answers of its tool (a read tool's fixture
/// outputs), by full tool name: a field must be present in the answer, or in the first item
/// where a block reads items. Tools with no sample are not checked.
pub fn check_fields(schema: &ConsoleSchema, samples: &BTreeMap<String, Value>) -> Problems {
    let mut out = Problems::new();
    for (i, panel) in schema.panels.iter().enumerate() {
        for (j, block) in panel.blocks.iter().enumerate() {
            let Some(sample) = samples.get(&block.source().tool) else {
                continue;
            };
            for (items, field) in block.fields() {
                let base = at(sample, items);
                let holder = match base {
                    Value::Array(a) => match a.first() {
                        Some(first) => first,
                        None => continue,
                    },
                    other => other,
                };
                if at(holder, field).is_null() {
                    out.push(
                        Problem::error(
                            codes::console::BLOCK,
                            format!("`{field}` is not in what {} answers", block.source().tool),
                        )
                        .at_path(format!("panel.{i}.block.{j}"))
                        .with("field", field),
                    );
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_kit_declare::{Effect, secret, tool, write};
    use pigeon_kit_version::Version;
    use serde_json::json;

    fn declaration() -> Declaration {
        Declaration::new("email.import", "Import mail", Version::new(1, 0, 0))
            .tool(tool("runs").read())
            .tool(tool("status").read())
            .tool(tool("key_state").read())
            .tool(tool("start").write())
            .write(write("start").effects(&[Effect::Create]))
            .secret(secret("application_key"))
    }

    #[test]
    fn the_design_examples_check() {
        let schema = parse("console.toml", include_str!("../fixtures/good.toml")).unwrap();
        let d = declaration();
        assert!(check(&schema, &d).is_empty(), "{}", check(&schema, &d));
        assert_eq!(schema.panels[0].blocks.len(), 8, "every block type");
        let reads: Vec<String> = sources(&schema).iter().map(ToString::to_string).collect();
        assert_eq!(
            reads,
            [
                "email.import.runs",
                "email.import.status",
                "email.import.key_state"
            ]
        );
        let json = serde_json::to_value(&schema).unwrap();
        assert_eq!(json["panel"][0]["block"][0]["type"], "table");
        assert_eq!(
            serde_json::from_value::<ConsoleSchema>(json).unwrap(),
            schema
        );
    }

    #[test]
    fn bad_schemas() {
        let schema = parse("console.toml", include_str!("../fixtures/bad.toml")).unwrap();
        let p = check(&schema, &declaration());
        assert_eq!(
            p.codes(),
            [
                "console.area",
                "console.source",
                "console.not_read",
                "console.block",
                "console.secret",
                "console.secret",
            ],
            "{p}"
        );
        assert_eq!(
            p.iter().nth(2).unwrap().at,
            Some(pigeon_kit_problem::Location::path(
                "panel.0.block.1.source.tool"
            ))
        );
    }

    #[test]
    fn parse_errors_have_a_line() {
        let p = parse(
            "console.toml",
            "[[panel]]\narea = \"email\"\ntitel = \"x\"\n",
        )
        .unwrap_err();
        assert_eq!(p.codes(), ["console.parse"]);
        assert!(matches!(
            &p.iter().next().unwrap().at,
            Some(pigeon_kit_problem::Location::File { path, line: 1.., .. }) if path == "console.toml"
        ));
        let p = parse("console.toml", "[[panel.block]]\ntype = \"pie\"\n").unwrap_err();
        assert_eq!(p.codes(), ["console.parse"]);
    }

    #[test]
    fn fields_against_samples() {
        let schema = parse("console.toml", include_str!("../fixtures/good.toml")).unwrap();
        let mut samples = BTreeMap::new();
        samples.insert(
            "email.import.runs".to_string(),
            json!([{"source": "imap", "state": "done", "messages": 3, "bytes": 10}]),
        );
        samples.insert("email.import.status".to_string(), json!({"pending": 2}));
        let p = check_fields(&schema, &samples);
        assert!(p.iter().all(|p| p.code == "console.block"));
        assert!(p.iter().any(|p| p.data["field"] == "last.error"), "{p}");
        samples.insert("email.import.runs".to_string(), json!([]));
        assert!(
            !check_fields(&schema, &samples)
                .iter()
                .any(|p| p.message.contains("runs"))
        );
    }
}
