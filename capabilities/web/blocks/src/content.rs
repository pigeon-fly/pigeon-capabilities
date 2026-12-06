//! Content blocks: what a page is built from (design.md, "Web: one template, built from
//! blocks"). Each is a typed shape a page's `content/*.toml` writes as `[[block]]`, checked when
//! the site is built and rendered to HTML.
//!
//! | Block | Comes from |
//! |---|---|
//! | `hero` | `branding` (`dots`, typing), `fly` (`walks`), `landing` (pill, actions), `blog@2` (picture, bio) |
//!
//! Every content block but the hero takes a `label`, a small line above its title.
//! | `prose` | `landing`, `blog` |
//! | `tiles`, `steps` | `branding` |
//! | `posts`, `article` | `blog` |
//! | `timeline` | `timeline` |
//! | `links` | `landing` |
//! | `quotes`, `checklist`, `story`, `closing`, `events`, `columns` | `fly` ([`sections`](crate::sections)) |
//! | `stat`, `table`, `list`, `status`, `keyvalue`, `diff`, `chart` | the console's data blocks |

use std::collections::BTreeMap;

use pigeon_kit::console::{ChartKind, Column, Format};
use pigeon_kit::{Problem, Problems};
use pigeon_web::Entry;
use pigeon_web::html::{anchor, esc, external, href, safe_link};
use pigeon_web::markdown;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hero::{Contact, Shuffle};
use crate::sections::{self, Event, Layout, Photo, Point};
use crate::visuals::{self, Visual};
use crate::walks::Walks;
use crate::{codes, data, hero, timeline, timeline_chart};

/// How a hero draws behind its headline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeroStyle {
    #[default]
    Plain,
    /// `branding`'s field of dots.
    Dots,
    /// `fly`'s walking paths.
    Walks,
}

/// A button or link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub label: String,
    pub href: String,
    /// `primary` or `ghost`; plain when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
}

/// A tile of a grid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tile {
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
    /// A picture above the title ([`visuals`]): `{ kind = "search", … }`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<Visual>,
}

/// A numbered step: a line, or a title and a body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Step {
    Line(String),
    Full {
        title: String,
        #[serde(default)]
        body: String,
        /// Its own number or label, in place of its place in the list.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        number: Option<String>,
        /// On a row of its own, its text beside its picture; wide steps come first.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        wide: bool,
        /// A picture ([`visuals`]): `{ kind = "chat", … }`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        visual: Option<Visual>,
    },
}

/// How a timeline is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineStyle {
    /// Every item on one spine, newest first.
    #[default]
    List,
    /// Bands on a time axis, a row per track, then the years and the posts
    /// ([`timeline_chart`]).
    Chart,
}

/// How steps are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepsStyle {
    /// A numbered list.
    #[default]
    Plain,
    /// A list of outcomes: each number in a soft accent circle beside its title and body
    /// (`fly@1`'s "What you get").
    List,
    /// Side by side, their numbers in accent circles on a line joining them; wide steps on
    /// rows of their own first.
    Connected,
}

/// A block, as a page's `[[block]]` writes it; `type` names it.
// The hero is the largest by far; blocks are read once per page, so its size does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Block {
    /// Mark, wordmark, headline; the headline's last words may type themselves.
    Hero {
        #[serde(default)]
        style: HeroStyle,
        /// A small label above the headline.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pill: Option<String>,
        /// An image, a site path.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mark: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mark_alt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wordmark: Option<String>,
        /// Drawn right after the wordmark, in the accent (such as `.test`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wordmark_accent: Option<String>,
        /// The headline, one line; or `lines`.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        headline: String,
        /// The headline's lines, in place of `headline`: the first kept whole, the typed words
        /// after the last (on a line of their own on narrow screens).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        lines: Vec<String>,
        /// Words typed after the headline, one after another, in a cycle, in CSS alone (no
        /// script). The first is what screen readers and reduced motion get.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        typed: Vec<String>,
        /// The typed words' order: as written, or shuffled from the page's seed.
        #[serde(default, skip_serializing_if = "Shuffle::is_none")]
        shuffle: Shuffle,
        /// Markdown under the headline.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lede: Option<String>,
        /// Paragraphs under the headline; a newline is a line break wide screens keep.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        intro: Vec<String>,
        /// A status chip before the contact button, such as `In development`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        /// An email button that shows its address.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        contact: Option<Contact>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        actions: Vec<Action>,
        /// How the walks move, with `style = "walks"`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        walks: Option<Walks>,
    },
    /// Markdown, raw HTML shown as text: written here, or read from `source`.
    Prose {
        /// A small label above the title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        markdown: String,
        /// A Markdown file of the repository (`content/about.md`); the site reads it in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
    },
    /// A grid of feature tiles.
    Tiles {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        tiles: Vec<Tile>,
    },
    /// Numbered steps.
    Steps {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        steps: Vec<Step>,
        /// `plain` (the default), `list` (`fly`'s outcomes: numbers in soft accent circles) or
        /// `connected`.
        #[serde(default, skip_serializing_if = "is_default")]
        style: StepsStyle,
    },
    /// A collection's entries, newest first.
    Posts {
        collection: String,
        /// A small label above the title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,

        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
        /// Only entries with this tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        empty: Option<String>,
        /// Show each entry's summary.
        #[serde(default = "yes")]
        summaries: bool,
    },
    /// Dated events, spans and groups on one spine: from `source` (a timeline file), and the
    /// entries of `collection` as an events track.
    Timeline {
        /// A small label above the title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        collection: Option<String>,
        /// `list` (the default) or `chart`.
        #[serde(default, skip_serializing_if = "is_default")]
        style: TimelineStyle,
        /// The chart's name for its years row in the key under it (`Years`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        years_label: Option<String>,
        /// The chart's name for its posts row in the key under it (`Posts`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        posts_label: Option<String>,
    },
    /// Buttons and link rows.
    Links {
        /// A small label above the title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        links: Vec<Action>,
    },
    /// Quotes a reader may recognise, three to a row, and a note under them.
    Quotes {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        quotes: Vec<String>,
        /// The note's first words, in bold.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note_lead: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Points to read before starting, in a card with a green edge.
    Checklist {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        items: Vec<Point>,
    },
    /// A first-person story: paragraphs, a photo floated in one, a signature.
    Story {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        paragraphs: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        photo: Option<Photo>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
    /// A closing invitation in a soft accent card: a line, an email button and a note.
    Closing {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        contact: Option<Contact>,
        /// After the button, past a `•`, muted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// A sample timeline card: dated events on a spine, with source and flag chips.
    Events {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// The card's own heading, such as `Your timeline`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
        /// At the right of the caption, such as `example`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        events: Vec<Event>,
    },
    /// Blocks side by side (any but `hero` and `columns`), stacked on narrow screens.
    Columns {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default)]
        layout: Layout,
        blocks: Vec<Block>,
    },
    /// One value, large, from `data`.
    Stat {
        data: Value,
        #[serde(default)]
        field: String,
        #[serde(default)]
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<Format>,
    },
    /// Rows under columns, from `data`.
    Table {
        data: Value,
        #[serde(default)]
        rows: String,
        columns: Vec<Column>,
        #[serde(default)]
        empty: String,
    },
    /// Items with a title and a detail line, from `data`.
    List {
        data: Value,
        #[serde(default)]
        items: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        #[serde(default)]
        empty: String,
    },
    /// A state word with its colour, and a line, from `data`.
    Status {
        data: Value,
        field: String,
        #[serde(default)]
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Labelled values, from `data`.
    #[serde(rename = "keyvalue")]
    KeyValue { data: Value, rows: Vec<Column> },
    /// Before and after, from `data`.
    Diff {
        data: Value,
        before: String,
        after: String,
    },
    /// A series, from `data`.
    Chart {
        data: Value,
        #[serde(default)]
        series: String,
        x: String,
        y: String,
        #[serde(default)]
        kind: ChartKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<Format>,
    },
}

fn yes() -> bool {
    true
}

fn is_default<T: Default + PartialEq>(t: &T) -> bool {
    *t == T::default()
}

impl Block {
    /// Its type's name.
    pub fn type_name(&self) -> &'static str {
        match self {
            Block::Hero { .. } => "hero",
            Block::Prose { .. } => "prose",
            Block::Tiles { .. } => "tiles",
            Block::Steps { .. } => "steps",
            Block::Posts { .. } => "posts",
            Block::Timeline { .. } => "timeline",
            Block::Links { .. } => "links",
            Block::Quotes { .. } => "quotes",
            Block::Checklist { .. } => "checklist",
            Block::Story { .. } => "story",
            Block::Closing { .. } => "closing",
            Block::Events { .. } => "events",
            Block::Columns { .. } => "columns",
            Block::Stat { .. } => "stat",
            Block::Table { .. } => "table",
            Block::List { .. } => "list",
            Block::Status { .. } => "status",
            Block::KeyValue { .. } => "keyvalue",
            Block::Diff { .. } => "diff",
            Block::Chart { .. } => "chart",
        }
    }

    /// The script it runs when scripts are allowed: the timeline's switches. (The hero's typing
    /// is CSS, [`css`].)
    pub fn script(&self, scripts: bool) -> Option<&'static str> {
        if !scripts {
            return None;
        }
        match self {
            Block::Timeline {
                style: TimelineStyle::List,
                ..
            } => Some(crate::assets::TIMELINE_JS_PATH),
            Block::Columns { blocks, .. } => blocks.iter().find_map(|b| b.script(scripts)),
            _ => None,
        }
    }

    /// The files it reads: a prose or timeline `source`.
    pub fn source(&self) -> Option<&str> {
        match self {
            Block::Prose { source, .. } | Block::Timeline { source, .. } => source.as_deref(),
            _ => None,
        }
    }

    /// The collection it lists, if any.
    pub fn collection(&self) -> Option<&str> {
        match self {
            Block::Posts { collection, .. } => Some(collection),
            Block::Timeline { collection, .. } => collection.as_deref(),
            Block::Columns { blocks, .. } => blocks.iter().find_map(Block::collection),
            _ => None,
        }
    }

    /// Every link it writes, as written (for safe-link and private-path checks).
    pub fn links(&self) -> Vec<&str> {
        match self {
            Block::Hero { mark, actions, .. } => mark
                .iter()
                .map(String::as_str)
                .chain(actions.iter().map(|a| a.href.as_str()))
                .collect(),
            Block::Tiles { tiles, .. } => tiles
                .iter()
                .flat_map(|t| [t.href.as_deref(), t.visual.as_ref().and_then(Visual::link)])
                .flatten()
                .collect(),
            Block::Links { links, .. } => links.iter().map(|a| a.href.as_str()).collect(),
            Block::Checklist { items, .. } => items
                .iter()
                .filter_map(|p| p.link.as_ref().map(|l| l.url.as_str()))
                .collect(),
            Block::Story { photo, .. } => photo.iter().map(|p| p.src.as_str()).collect(),
            Block::Columns { blocks, .. } => blocks.iter().flat_map(Block::links).collect(),
            _ => Vec::new(),
        }
    }

    /// It and the blocks it holds (a `columns`' blocks), for what reads each one's `source`.
    pub fn parts(&self) -> Vec<&Block> {
        match self {
            Block::Columns { blocks, .. } => std::iter::once(self).chain(blocks).collect(),
            _ => vec![self],
        }
    }
}

/// What a block reads besides itself.
#[derive(Clone, Debug, Default)]
pub struct Context<'a> {
    /// The page's site path, for `#anchor` links.
    pub page_path: &'a str,
    /// Whether blocks may run their scripts.
    pub scripts: bool,
    /// Each collection's entries this page may list, newest first. A public page is given only
    /// public entries, so nothing private reaches a public file.
    pub collections: Option<&'a BTreeMap<String, Vec<Entry>>>,
    /// Timeline files, by repository path, already parsed.
    pub timelines: Option<&'a BTreeMap<String, timeline::Timeline>>,
    /// The time, for `ago`; none on a static site.
    pub now_ms: Option<i64>,
    /// The page's seed, for what is drawn at random but must render the same bytes for the
    /// same content and commit (`pigeon_site`: sha256 over the page's file and the commit).
    pub seed: u64,
    /// The block's place on its page, from 0: names what it writes to the page's stylesheet.
    pub index: usize,
}

/// The rules `block` adds to its page's own stylesheet (the hero's typed words), if any. A
/// page carries no inline style, so its host writes these to a file the page links.
pub fn css(block: &Block, ctx: &Context) -> Option<String> {
    match block {
        Block::Hero { .. } => hero::css(block, ctx),
        Block::Timeline {
            source,
            style: TimelineStyle::List,
            ..
        } => timeline::width_css(&timeline_file(source, ctx).ok()?),
        Block::Timeline { .. } => Some(chart(block, ctx).ok()?.1).filter(|c| !c.is_empty()),
        Block::Columns { blocks, .. } => {
            let all: String = blocks
                .iter()
                .enumerate()
                .filter_map(|(k, b)| css(b, &sections::child_ctx(ctx, k)))
                .collect();
            (!all.is_empty()).then_some(all)
        }
        _ => None,
    }
}

/// What is wrong with `block` before it renders: unsafe links (`web.blocks.link`), and what it
/// must have (`web.blocks.empty`). `at` names it in problems (`content/index.toml`, block 2).
pub fn check(block: &Block) -> Problems {
    let mut out = visuals::check(block);
    // A `columns`' links are its blocks', checked with them.
    let own = match block {
        Block::Columns { .. } => Vec::new(),
        _ => block.links(),
    };
    for l in own {
        if !safe_link(l) {
            out.push(
                Problem::error(
                    codes::LINK,
                    format!(
                        "{}: `{l}` is not a site path, a #fragment, or an http(s) or mailto URL",
                        block.type_name()
                    ),
                )
                .with("link", l),
            );
        }
    }
    let empty =
        |what: &str| Problem::error(codes::EMPTY, format!("{} has no {what}", block.type_name()));
    match block {
        Block::Hero { .. } => out.extend(hero::check(block)),
        Block::Prose {
            markdown, source, ..
        } => {
            if markdown.trim().is_empty() && source.is_none() {
                out.push(empty("markdown or source"));
            }
            for (line, link) in markdown::unsafe_links(markdown) {
                out.push(
                    Problem::error(
                        codes::LINK,
                        format!("prose links to `{link}`: use a site path, a #fragment, or an http(s) or mailto URL"),
                    )
                    .with("line", line)
                    .with("link", link),
                );
            }
        }
        Block::Tiles { tiles, .. } if tiles.is_empty() => out.push(empty("tiles")),
        Block::Steps { steps, .. } if steps.is_empty() => out.push(empty("steps")),
        Block::Links { links, .. } if links.is_empty() => out.push(empty("links")),
        Block::Timeline {
            source, collection, ..
        } if source.is_none() && collection.is_none() => {
            out.push(empty("source or collection"));
        }
        Block::Table { columns, .. } if columns.is_empty() => out.push(empty("columns")),
        Block::KeyValue { rows, .. } if rows.is_empty() => out.push(empty("rows")),
        _ => {}
    }
    for style in match block {
        Block::Hero { actions, .. } | Block::Links { links: actions, .. } => actions
            .iter()
            .filter_map(|a| a.style.as_deref())
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    } {
        if !["primary", "ghost"].contains(&style) {
            out.push(Problem::error(
                codes::EMPTY,
                format!("style `{style}`: use primary or ghost"),
            ));
        }
    }
    sections::problems(block, &mut out);
    out
}

/// A timeline block's file, parsed (none: an empty timeline).
fn timeline_file(source: &Option<String>, ctx: &Context) -> Result<timeline::Timeline, Problems> {
    match source {
        Some(s) => ctx
            .timelines
            .and_then(|ts| ts.get(s))
            .cloned()
            .ok_or_else(|| {
                Problems::one(Problem::error(
                    codes::MISSING,
                    format!("timeline: the file {s} is not in the repository"),
                ))
            }),
        None => Ok(timeline::Timeline::default()),
    }
}

/// A timeline block's collection's entries.
fn timeline_entries<'a>(c: &str, ctx: &Context<'a>) -> Result<&'a Vec<Entry>, Problems> {
    ctx.collections.and_then(|cs| cs.get(c)).ok_or_else(|| {
        Problems::one(Problem::error(
            codes::MISSING,
            format!("timeline: there is no collection `{c}`"),
        ))
    })
}

/// A `style = "chart"` timeline: its HTML and its page rules.
fn chart(block: &Block, ctx: &Context) -> Result<(String, String), Problems> {
    let Block::Timeline {
        label,
        title,
        source,
        collection,
        years_label,
        posts_label,
        ..
    } = block
    else {
        return Ok((String::new(), String::new()));
    };
    let t = timeline_file(source, ctx)?;
    let posts: Option<Vec<timeline::When>> = match collection {
        Some(c) => Some(
            timeline_entries(c, ctx)?
                .iter()
                .filter_map(|e| e.date.as_ref())
                .filter_map(|d| timeline::When::parse(&d.ymd()))
                .collect(),
        ),
        None => None,
    };
    let words = timeline_chart::Words {
        label: label.as_deref(),
        title: title.as_deref(),
        years: years_label.as_deref().unwrap_or("Years"),
        posts: posts_label.as_deref().unwrap_or("Posts"),
    };
    Ok(timeline_chart::draw(
        &t,
        posts.as_deref(),
        &words,
        ctx.index,
        timeline_chart::CONTENT_WIDTH,
    ))
}

pub(crate) fn heading(label: &Option<String>, title: &Option<String>) -> String {
    let mut o = String::new();
    if let Some(l) = label {
        o.push_str(&format!("<p class=\"label\">{}</p>", esc(l)));
    }
    if let Some(t) = title {
        o.push_str(&format!("<h2>{}</h2>", esc(t)));
    }
    o
}

pub(crate) fn action(a: &Action) -> String {
    let class = match a.style.as_deref() {
        Some(s) => format!("button button-{s}"),
        None => "button".into(),
    };
    anchor(&a.href, &a.label, Some(&class))
}

/// The date line of an entry.
pub fn dateline(e: &Entry) -> String {
    match &e.date {
        Some(d) => format!(
            "<time datetime=\"{}\">{}</time>",
            esc(&d.lastmod()),
            esc(&d.long())
        ),
        None => String::new(),
    }
}

/// `article`: one entry, whole.
pub fn article(e: &Entry) -> String {
    let mut o = String::from("<article class=\"block article\">\n<header>");
    o.push_str(&format!("<h1>{}</h1>", esc(&e.title)));
    let date = dateline(e);
    if !date.is_empty() {
        o.push_str(&format!("<p class=\"muted\">{date}</p>"));
    }
    o.push_str("</header>\n<div class=\"prose\">\n");
    o.push_str(&e.html);
    o.push_str("</div>\n");
    if !e.tags.is_empty() {
        o.push_str("<ul class=\"tags\">");
        for t in &e.tags {
            o.push_str(&format!("<li>{}</li>", esc(t)));
        }
        o.push_str("</ul>\n");
    }
    o.push_str("</article>");
    o
}

/// Renders `block` (checked with [`check`]) to HTML.
pub fn render(block: &Block, ctx: &Context) -> Result<String, Problems> {
    let now = ctx.now_ms;
    Ok(match block {
        Block::Hero { .. } => hero::render(block, ctx),
        Block::Prose {
            label,
            title,
            markdown: md,
            ..
        } => {
            let mut o = String::from("<section class=\"block prose\">\n");
            let h = heading(label, title);
            if !h.is_empty() {
                o.push_str(&h);
                o.push('\n');
            }
            o.push_str(&markdown::render(md, ctx.page_path));
            o.push_str("</section>");
            o
        }
        Block::Tiles {
            label,
            title,
            tiles,
        } if tiles.iter().any(|t| t.visual.is_some()) => visuals::tiles(label, title, tiles),
        Block::Tiles {
            label,
            title,
            tiles,
        } => {
            let mut o = format!(
                "<section class=\"block tiles\">{}\n<ul class=\"tile-grid\">\n",
                heading(label, title)
            );
            for t in tiles {
                let name = match &t.href {
                    Some(h) => anchor(h, &t.title, None),
                    None => esc(&t.title),
                };
                o.push_str(&format!(
                    "<li class=\"tile\"><h3>{name}</h3><p>{}</p></li>\n",
                    esc(&t.body)
                ));
            }
            o.push_str("</ul>\n</section>");
            o
        }
        Block::Steps {
            label,
            title,
            steps,
            style,
        } if visuals::fancy(*style, steps) => visuals::steps(label, title, *style, steps),
        Block::Steps {
            label,
            title,
            steps,
            style,
        } => {
            let look = if *style == StepsStyle::List {
                " steps-list"
            } else {
                ""
            };
            let mut o = format!(
                "<section class=\"block steps{look}\">{}\n<ol class=\"step-list\">\n",
                heading(label, title)
            );
            for s in steps {
                match s {
                    Step::Line(l) => o.push_str(&format!("<li>{}</li>\n", esc(l))),
                    Step::Full { title, body, .. } => o.push_str(&format!(
                        "<li><h3>{}</h3><p>{}</p></li>\n",
                        esc(title),
                        esc(body)
                    )),
                }
            }
            o.push_str("</ol>\n</section>");
            o
        }
        Block::Posts {
            collection,
            label,
            title,
            limit,
            tag,
            empty,
            summaries,
        } => {
            let entries = ctx
                .collections
                .and_then(|c| c.get(collection))
                .ok_or_else(|| {
                    Problems::one(Problem::error(
                        codes::MISSING,
                        format!("posts: there is no collection `{collection}`"),
                    ))
                })?;
            let shown: Vec<&Entry> = entries
                .iter()
                .filter(|e| tag.as_ref().is_none_or(|t| e.tags.contains(t)))
                .take(limit.unwrap_or(usize::MAX))
                .collect();
            let mut o = format!("<section class=\"block posts\">{}\n", heading(label, title));
            if shown.is_empty() {
                o.push_str(&format!(
                    "<p class=\"empty muted\">{}</p>\n",
                    esc(empty.as_deref().unwrap_or("Nothing here yet."))
                ));
            } else {
                o.push_str("<ol class=\"post-list\">\n");
                for e in shown {
                    o.push_str(&format!(
                        "<li><a href=\"{}\">{}</a> {}",
                        href(&e.path),
                        esc(&e.title),
                        dateline(e)
                    ));
                    let summary = e.description.as_deref().unwrap_or(&e.summary);
                    if *summaries && !summary.is_empty() {
                        o.push_str(&format!("<p class=\"muted\">{}</p>", esc(summary)));
                    }
                    o.push_str("</li>\n");
                }
                o.push_str("</ol>\n");
            }
            o.push_str("</section>");
            o
        }
        Block::Timeline {
            style: TimelineStyle::Chart,
            ..
        } => chart(block, ctx)?.0,
        Block::Timeline {
            label,
            title,
            source,
            collection,
            ..
        } => {
            let mut t = timeline_file(source, ctx)?;
            if let Some(c) = collection {
                let entries = timeline_entries(c, ctx)?;
                t.tracks.insert(
                    0,
                    timeline::Track {
                        id: c.clone(),
                        label: c.clone(),
                        colour: "accent".into(),
                        toggle: "fixed".into(),
                        ..timeline::Track::default()
                    },
                );
                for e in entries {
                    let Some(d) = &e.date else { continue };
                    t.items.push(timeline::Item {
                        track: c.clone(),
                        colour: "accent".into(),
                        label: e.title.clone(),
                        sublabel: None,
                        from: timeline::When::parse(&d.ymd()),
                        to: None,
                        span: false,
                        href: Some(e.path.clone()),
                        hide_month: false,
                        redact: None,
                        ..timeline::Item::default()
                    });
                }
            }
            timeline::render(&t, label.as_deref(), title.as_deref(), ctx.scripts)
        }
        Block::Links {
            label,
            title,
            links,
        } => {
            let mut o = format!(
                "<section class=\"block links\">{}\n<ul class=\"link-row\">",
                heading(label, title)
            );
            for l in links {
                let arrow = if external(&l.href) { " ↗" } else { "" };
                o.push_str(&format!("<li>{}{arrow}</li>", action(l)));
            }
            o.push_str("</ul>\n</section>");
            o
        }
        Block::Stat {
            data: d,
            field,
            label,
            format,
        } => data::stat(d, field, label, *format, now),
        Block::Table {
            data: d,
            rows,
            columns,
            empty,
        } => data::table(d, rows, columns, empty, now),
        Block::List {
            data: d,
            items,
            title,
            detail,
            empty,
        } => data::list(d, items, title, detail.as_deref(), empty),
        Block::Status {
            data: d,
            field,
            label,
            detail,
        } => data::status(d, field, label, detail.as_deref()),
        Block::KeyValue { data: d, rows } => data::keyvalue(d, rows, now),
        Block::Diff {
            data: d,
            before,
            after,
        } => data::diff(d, before, after),
        Block::Chart {
            data: d,
            series,
            x,
            y,
            kind,
            format,
        } => data::chart(d, series, x, y, *kind, *format),
        Block::Quotes { .. }
        | Block::Checklist { .. }
        | Block::Story { .. }
        | Block::Closing { .. }
        | Block::Events { .. }
        | Block::Columns { .. } => sections::render(block, ctx)?,
    })
}
