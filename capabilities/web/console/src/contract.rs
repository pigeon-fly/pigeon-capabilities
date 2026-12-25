//! The contract: the console's reads for a client that is not the page (docs/apps.md, "One
//! contract, two clients"). A panel's block with its values put into words is a [`Drawn`]; the
//! words are `web.blocks`' own ([`pigeon_web_blocks::data::resolve`]), so a value reads the same
//! in an app as on the page, and [`html`] draws a [`Drawn`] with the page's own markup.
//!
//! The JSON here is version [`VERSION`]. `contract.toml`, beside this crate's sources, describes
//! it as data for the generator of the Swift types (`cargo xtask swift`), and `tests/shapes.rs`
//! holds it to the types here: a field added to one and not the other fails.

use pigeon_kit::console::Block;
use pigeon_kit::{Problem, Problems};
use pigeon_web::html::{external, safe_link};
use pigeon_web_blocks::data::{self, Heading, Point, Resolved, Shown};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

pub use pigeon_kit::console::ChartKind;

/// The contract's version, in its paths (`/v1/`) and in [`Manifest::contract`].
pub const VERSION: u32 = 1;

/// Every answer: what was asked for, or what is wrong with asking.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer<T> {
    Ok(T),
    Problems(Vec<Said>),
}

impl<T> Answer<T> {
    pub fn problems(p: &Problems) -> Answer<T> {
        Answer::Problems(said(p))
    }
}

/// A problem as a client is told it: its code to look up, its message for people.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Said {
    pub code: String,
    pub message: String,
}

impl From<&Problem> for Said {
    fn from(p: &Problem) -> Said {
        Said {
            code: p.code.as_str().to_owned(),
            message: p.message.clone(),
        }
    }
}

/// `p`'s problems as a client is told them.
pub fn said(p: &Problems) -> Vec<Said> {
    p.iter().map(Said::from).collect()
}

/// What a client may show this person in this space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// [`VERSION`].
    pub contract: u32,
    pub space: SpaceRef,
    /// The spaces this console serves the person: this one alone, in version 1.
    pub spaces: Vec<SpaceEntry>,
    /// The areas with a panel, in the console's order.
    pub areas: Vec<Area>,
    /// The proposals waiting for a passkey.
    pub waiting: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpaceRef {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpaceEntry {
    pub id: String,
    pub title: String,
    /// How this console reaches it, in words.
    pub via: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Area {
    pub id: String,
    pub title: String,
    pub panels: Vec<PanelRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelRef {
    /// What `read` takes: [`panel_id`].
    pub id: String,
    pub title: String,
    pub description: String,
    /// The write the panel's button proposes on the page: named, never offered, in an app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub propose: Option<String>,
}

/// A panel's id: its capability and its title's words (`spaces/the-record`).
pub fn panel_id(capability: &str, title: &str) -> String {
    let mut slug = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    format!("{capability}/{}", slug.trim_end_matches('-'))
}

/// A panel, read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelRead {
    pub space: String,
    pub panel: String,
    pub at_ms: i64,
    pub blocks: Vec<Drawn>,
}

/// A value put into words, and what a client may do with it beside show it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Value {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
    /// An `http(s)` address, or a path of the console's own site: nothing else is ever here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
    /// The moment `text` says, in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<i64>,
    /// An id, a digest, a command: set in the monospace face.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub code: bool,
}

/// How a value is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    Ok,
    Warn,
    Bad,
    Info,
    /// A state with no colour of its own, or a value that is not there.
    Muted,
}

impl Tone {
    pub const ALL: [Tone; 5] = [Tone::Ok, Tone::Warn, Tone::Bad, Tone::Info, Tone::Muted];

    pub fn as_str(self) -> &'static str {
        match self {
            Tone::Ok => "ok",
            Tone::Warn => "warn",
            Tone::Bad => "bad",
            Tone::Info => "info",
            Tone::Muted => "muted",
        }
    }

    /// `web.blocks`' tone word ([`data::tone`]).
    fn of(word: &str) -> Tone {
        Tone::ALL
            .into_iter()
            .find(|t| t.as_str() == word)
            .unwrap_or(Tone::Muted)
    }

    fn page(self) -> &'static str {
        match self {
            Tone::Muted => "neutral",
            t => t.as_str(),
        }
    }
}

/// A block, drawn: its values in words, its look the client's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Drawn {
    Stat(Stat),
    Status(Status),
    Table(Table),
    List(List),
    KeyValue(KeyValue),
    Diff(Diff),
    Chart(Chart),
    Timeline(Timeline),
    Problems(ProblemList),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stat {
    pub label: String,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub label: String,
    pub value: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    pub columns: Vec<TableColumn>,
    pub rows: Vec<Vec<Value>>,
    /// What to say when there are no rows.
    pub empty: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableColumn {
    pub label: String,
    pub numeric: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct List {
    pub items: Vec<ListItem>,
    pub empty: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListItem {
    pub title: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyValue {
    pub rows: Vec<KeyValueRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyValueRow {
    pub label: String,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diff {
    pub before: String,
    pub after: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chart {
    /// `line` or `bar`.
    pub kind: ChartKind,
    pub points: Vec<ChartPoint>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChartPoint {
    pub x: String,
    pub y: f64,
    /// `y` in words.
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timeline {
    pub items: Vec<TimelineItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<i64>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProblemList {
    pub items: Vec<Said>,
}

/// A proposal as a client shows it: the page's card, in words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    pub id: String,
    pub space: String,
    pub title: String,
    /// The plan's lines, a change each.
    pub lines: Vec<String>,
    /// What an approval is bound to.
    pub digest: String,
    pub status: String,
    pub asked_by: String,
    pub asked_ms: i64,
    pub expires_ms: i64,
}

/// `approvals`' answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cards {
    pub cards: Vec<Card>,
}

/// `approvals/begin`'s answer: what the passkey signs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalBegin {
    pub challenge: String,
    pub rp_id: String,
    /// The passkeys that may sign it, by credential id.
    pub allow: Vec<String>,
    /// The digest the assertion approves: the shown card's, or the client stops.
    pub digest: String,
}

/// `approvals/finish`'s and `approvals/reject`'s answer: the proposal's status now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decided {
    pub status: String,
}

/// `devices`' and `devices/remove`'s answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registered {
    pub registered: bool,
}

/// `block` with `answer`'s values in it, for a client.
pub fn draw(block: &Block, answer: &Json, now_ms: i64) -> Drawn {
    match data::resolve(block, answer, Some(now_ms)) {
        Resolved::Stat { label, value } => Drawn::Stat(Stat {
            label,
            value: value.into(),
        }),
        Resolved::Status {
            label,
            value,
            detail,
        } => Drawn::Status(Status {
            label,
            value: value.into(),
            detail: detail.map(plain),
        }),
        Resolved::Table {
            columns,
            rows,
            empty,
        } => Drawn::Table(Table {
            columns: columns
                .into_iter()
                .map(|c| TableColumn {
                    label: c.label,
                    numeric: c.numeric,
                })
                .collect(),
            rows: rows
                .into_iter()
                .map(|r| r.into_iter().map(Value::from).collect())
                .collect(),
            empty,
        }),
        Resolved::List { items, empty } => Drawn::List(List {
            items: items
                .into_iter()
                .map(|(title, detail)| ListItem {
                    title: title.into(),
                    detail: detail.map(Value::from),
                })
                .collect(),
            empty,
        }),
        Resolved::KeyValue { rows } => Drawn::KeyValue(KeyValue {
            rows: rows
                .into_iter()
                .map(|(label, value)| KeyValueRow {
                    label,
                    value: value.into(),
                })
                .collect(),
        }),
        Resolved::Diff { before, after } => Drawn::Diff(Diff { before, after }),
        Resolved::Chart { kind, points } => Drawn::Chart(Chart {
            kind,
            points: points
                .into_iter()
                .map(|p| ChartPoint {
                    x: p.x,
                    y: p.y,
                    label: p.label,
                })
                .collect(),
        }),
        Resolved::Timeline { items } => Drawn::Timeline(Timeline {
            items: items
                .into_iter()
                .map(|e| TimelineItem {
                    at_ms: e.at_ms,
                    title: e.title,
                    detail: e.detail,
                })
                .collect(),
        }),
    }
}

/// A read's problems, in the place of its block.
pub fn drawn_problems(p: &Problems) -> Drawn {
    Drawn::Problems(ProblemList { items: said(p) })
}

fn plain(text: String) -> Value {
    Value {
        text,
        ..Value::default()
    }
}

/// Whether a client may follow `link`: an `http(s)` address or a path of the site.
fn followed(link: &str) -> bool {
    safe_link(link) && (external(link) || link.starts_with('/'))
}

impl From<Shown> for Value {
    fn from(s: Shown) -> Value {
        let mut v = plain(s.text().to_owned());
        match s {
            Shown::Missing => v.tone = Some(Tone::Muted),
            Shown::Text(_) => {}
            Shown::Time { ms, .. } => v.at_ms = Some(ms),
            Shown::State { tone, .. } => v.tone = Some(Tone::of(tone)),
            Shown::Code(_) => v.code = true,
            Shown::Link(l) => v.href = followed(&l).then_some(l),
        }
        v
    }
}

/// A value back to what the page draws: every field of [`Value`] comes from one kind.
fn shown(v: &Value) -> Shown {
    let text = v.text.clone();
    match v {
        Value { href: Some(h), .. } if followed(h) => Shown::Link(h.clone()),
        Value { code: true, .. } => Shown::Code(text),
        Value {
            at_ms: Some(ms), ..
        } => Shown::Time { ms: *ms, text },
        Value {
            tone: Some(Tone::Muted),
            ..
        } if text == Shown::Missing.text() => Shown::Missing,
        Value { tone: Some(t), .. } => Shown::State {
            text,
            tone: t.page(),
        },
        _ => Shown::Text(text),
    }
}

/// A drawn block as the console page's HTML: the same markup as
/// [`data::render_console`]'s, from the same values an app gets.
pub fn html(d: &Drawn) -> String {
    let resolved = match d {
        Drawn::Stat(s) => Resolved::Stat {
            label: s.label.clone(),
            value: shown(&s.value),
        },
        Drawn::Status(s) => Resolved::Status {
            label: s.label.clone(),
            value: shown(&s.value),
            detail: s.detail.as_ref().map(|d| d.text.clone()),
        },
        Drawn::Table(t) => Resolved::Table {
            columns: t
                .columns
                .iter()
                .map(|c| Heading {
                    label: c.label.clone(),
                    numeric: c.numeric,
                })
                .collect(),
            rows: t
                .rows
                .iter()
                .map(|r| r.iter().map(shown).collect())
                .collect(),
            empty: t.empty.clone(),
        },
        Drawn::List(l) => Resolved::List {
            items: l
                .items
                .iter()
                .map(|i| (shown(&i.title), i.detail.as_ref().map(shown)))
                .collect(),
            empty: l.empty.clone(),
        },
        Drawn::KeyValue(k) => Resolved::KeyValue {
            rows: k
                .rows
                .iter()
                .map(|r| (r.label.clone(), shown(&r.value)))
                .collect(),
        },
        Drawn::Diff(d) => Resolved::Diff {
            before: d.before.clone(),
            after: d.after.clone(),
        },
        Drawn::Chart(c) => Resolved::Chart {
            kind: c.kind,
            points: c
                .points
                .iter()
                .map(|p| Point {
                    x: p.x.clone(),
                    y: p.y,
                    label: p.label.clone(),
                })
                .collect(),
        },
        Drawn::Timeline(t) => Resolved::Timeline {
            items: t
                .items
                .iter()
                .map(|i| pigeon_web_blocks::timeline::Event {
                    at_ms: i.at_ms,
                    title: i.title.clone(),
                    detail: i.detail.clone(),
                })
                .collect(),
        },
        Drawn::Problems(p) => {
            return crate::reads::problems_html(
                p.items
                    .iter()
                    .map(|s| (s.code.as_str(), s.message.as_str())),
            );
        }
    };
    resolved.html()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_link_is_followed_only_to_the_web_or_the_site() {
        let href = |l: &str| {
            Value::from(data::shown(
                Some(&json!(l)),
                pigeon_kit::console::Format::Link,
                None,
            ))
            .href
        };
        assert_eq!(
            href("https://example.test/a").as_deref(),
            Some("https://example.test/a")
        );
        assert_eq!(href("/a/").as_deref(), Some("/a/"));
        for l in [
            "javascript:alert(1)",
            "//example.test/",
            "/\\example.test/",
            "mailto:user@example.test",
            "#a",
            "tel:1",
            "",
        ] {
            assert_eq!(href(l), None, "{l}");
        }
        // One that arrives on the wire is not trusted either.
        let forged = Drawn::Stat(Stat {
            label: "a".into(),
            value: Value {
                href: Some("javascript:alert(1)".into()),
                ..plain("<b>".into())
            },
        });
        assert!(html(&forged).contains("&lt;b&gt;") && !html(&forged).contains("href"));
    }

    #[test]
    fn a_panels_id_is_its_capability_and_title() {
        assert_eq!(panel_id("spaces", "The record"), "spaces/the-record");
        assert_eq!(
            panel_id("web.routes", " Routes & more! "),
            "web.routes/routes-more"
        );
    }
}
