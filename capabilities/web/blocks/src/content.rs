//! Content blocks: what a page is built from (design.md, "Web: one template, built from
//! blocks"). Each is a typed shape a page's `content/*.toml` writes as `[[block]]`, checked when
//! the site is built and rendered to HTML.
//!
//! | Block | What it holds |
//! |---|---|
//! | `hero` | the masthead: dots or walks, typed words, a pill, actions, a picture and a bio |
//! | `prose` | Markdown |
//! | `tiles`, `steps` | cards with small pictures, and numbered steps |
//! | `posts`, `article` | a blog's list of posts, and one post |
//! | `timeline` | dated events and spans |
//! | `links` | a list of links |
//! | `quotes`, `checklist`, `story`, `closing`, `events`, `columns` | a landing page's sections ([`sections`]) |
//! | `stat`, `table`, `list`, `status`, `keyvalue`, `diff`, `chart` | the console's data blocks |
//!
//! Every content block but the hero takes a `label`, a small line above its title.

use std::collections::BTreeMap;

use pigeon_kit::console::{ChartKind, Column, Format};
use pigeon_kit::{Problem, Problems};
use pigeon_web::html::{LinkStyle, anchor, esc, external, href, safe_link};
use pigeon_web::markdown::{self, Fenced, Fences};
use pigeon_web::{Collection, Entry, MetaLabels, MetaLayout};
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
    /// A field of dots.
    Dots,
    /// Walking paths through the dots.
    Walks,
}

/// How a hero's `mark` sits in its tile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkFit {
    /// Scaled a touch and cropped by the frame, as an app icon (today's look).
    #[default]
    Crop,
    /// Filling the tile, cropped to cover it: for a photo.
    Cover,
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
    /// ("What you get").
    List,
    /// Side by side, their numbers in accent circles on a line joining them; wide steps on
    /// rows of their own first.
    Connected,
}

/// How a `posts` block groups its entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostsGroup {
    /// Under a heading per year, newest first; undated entries last, under `Undated`.
    Year,
}

/// How a `posts` block writes each entry's date.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DateFormat {
    /// `2026 Sep 10` ([`pigeon_web::Date::short`]), before the title, in a row of two columns.
    #[serde(rename = "YYYY Mon D")]
    Short,
}

/// What a `posts` block lets the reader switch between.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostsFilter {
    /// The collection's tags: a menu beside the title linking its list page and each tag's
    /// page ([`TagPages`]). The collection needs `tag_pages = true`.
    Tags,
}

/// A collection's tag pages, for a `posts` block's `filter = "tags"`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagPages {
    /// The collection's list page, the menu's `All categories`.
    pub list: String,
    /// Each tag the page may link to, and its page's site path.
    pub tags: BTreeMap<String, String>,
}

/// A tag's display name: its words (split at `-`) capitalised and joined with spaces, but
/// `and` after the first word kept lowercase: `press-and-interviews` is `Press and Interviews`.
pub fn tag_name(tag: &str) -> String {
    tag.split(['-', ' '])
        .filter(|w| !w.is_empty())
        .enumerate()
        .map(|(i, w)| {
            if i > 0 && w == "and" {
                return w.to_owned();
            }
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        })
        .collect::<Vec<String>>()
        .join(" ")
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
        /// `crop` (the default: the art scaled and cropped as an app icon) or `cover` (the
        /// picture fills the tile).
        #[serde(default, skip_serializing_if = "is_default")]
        mark_fit: MarkFit,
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
        /// Whether the lede runs the full width of the column (`true`) rather than the usual
        /// reading width.
        #[serde(default, skip_serializing_if = "is_default")]
        lede_wide: bool,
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
        /// `plain` (the default), `list` (outcomes: numbers in soft accent circles) or `connected`.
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
        /// `year`: the entries under a heading per year.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<PostsGroup>,
        /// `YYYY Mon D`: each row the short date, then the title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        date_format: Option<DateFormat>,
        /// `tags`: a menu of the collection's tag pages beside the title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<PostsFilter>,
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
    /// Every block type's name, as `type` writes it ([`Block::type_name`]).
    pub const TYPES: [&'static str; 20] = [
        "hero",
        "prose",
        "tiles",
        "steps",
        "posts",
        "timeline",
        "links",
        "quotes",
        "checklist",
        "story",
        "closing",
        "events",
        "columns",
        "stat",
        "table",
        "list",
        "status",
        "keyvalue",
        "diff",
        "chart",
    ];

    /// Whether it, or a block it holds, is of the type named `name`.
    pub fn holds(&self, name: &str) -> bool {
        self.parts().iter().any(|b| b.type_name() == name)
    }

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
    /// Each collection's tag pages this page may link to, for `filter = "tags"`. A public page
    /// is given only public tag pages.
    pub tags: Option<&'a BTreeMap<String, TagPages>>,
    /// How the site draws links in Markdown (`[theme] external_arrow`, `[[mark_links]]`);
    /// plain by default.
    pub links: LinkStyle<'a>,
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

/// One item of an article's meta block ([`article_with`]), in the order the collection's
/// `meta` lists them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Meta<'a> {
    /// The entry's tags, `Category`: each named as the tag menu names it ([`tag_name`]) and
    /// linked to its page when `pages` has one.
    Tags(Option<&'a TagPages>),
    /// `Place`: the place timeline's span covering the entry's date, with its flag.
    Place(Option<MetaValue>),
    /// `Name`: the name timeline's span covering the entry's date.
    Name(Option<MetaValue>),
}

/// A place or a name in the meta block: the span covering the entry's date, and the page it
/// links to, if it has one (`meta_pages`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetaValue {
    pub covered: timeline::Covered,
    /// The site path of the value's page; `None`: plain text.
    pub href: Option<String>,
}

impl From<timeline::Covered> for MetaValue {
    /// The value with no page.
    fn from(covered: timeline::Covered) -> MetaValue {
        MetaValue {
            covered,
            href: None,
        }
    }
}

/// `article`: one entry, whole, with no meta block.
pub fn article(e: &Entry) -> String {
    article_with(e, &[], MetaLayout::Row, &MetaLabels::default())
}

/// `article` with a meta block after the text: `<dl class="post-meta">` (with the class
/// `stacked` when `layout` is [`MetaLayout::Stacked`]), one `<div>` of a `<dt>` and a `<dd>`
/// per item of `meta` that has something (no tags, or no span covering the date: left out;
/// nothing at all: no block). Each `<dt>` is the item's label in `labels`. With
/// [`Meta::Tags`] the block holds the tags in place of the plain list of them.
pub fn article_with(e: &Entry, meta: &[Meta], layout: MetaLayout, labels: &MetaLabels) -> String {
    let mut o = String::from("<article class=\"block article\">\n<header>");
    o.push_str(&format!("<h1>{}</h1>", esc(&e.title)));
    let date = dateline(e);
    if !date.is_empty() {
        o.push_str(&format!("<p class=\"muted\">{date}</p>"));
    }
    o.push_str("</header>\n<div class=\"prose\">\n");
    o.push_str(&e.html);
    o.push_str("</div>\n");
    let tags_in_row = meta.iter().any(|m| matches!(m, Meta::Tags(_)));
    if !e.tags.is_empty() && !tags_in_row {
        o.push_str("<ul class=\"tags\">");
        for t in &e.tags {
            o.push_str(&format!("<li>{}</li>", esc(t)));
        }
        o.push_str("</ul>\n");
    }
    o.push_str(&meta_block(e, meta, layout, labels));
    o.push_str("</article>");
    o
}

/// An article's meta block, or nothing when no item has anything.
fn meta_block(e: &Entry, meta: &[Meta], layout: MetaLayout, labels: &MetaLabels) -> String {
    // The flag and the label (its redaction bars and "redacted" for screen readers included),
    // inside the link when there is one.
    let value = |v: &MetaValue| {
        let c = &v.covered;
        let shown = match &c.flag {
            Some(f) => format!("{}{}", timeline_chart::flag_img(f), c.label),
            None => c.label.clone(),
        };
        match &v.href {
            Some(path) => format!("<a href=\"{}\">{shown}</a>", href(path)),
            None => shown,
        }
    };
    let mut items = String::new();
    for m in meta {
        let (item, shown) = match m {
            Meta::Tags(_) if e.tags.is_empty() => continue,
            Meta::Tags(pages) => {
                let tags: Vec<String> = e
                    .tags
                    .iter()
                    .map(|t| {
                        let name = esc(&tag_name(t));
                        match pages.and_then(|p| p.tags.get(t)) {
                            Some(path) => format!("<a href=\"{}\">{name}</a>", href(path)),
                            None => name,
                        }
                    })
                    .collect();
                ("tags", tags.join(", "))
            }
            Meta::Place(Some(v)) => ("place", value(v)),
            Meta::Name(Some(v)) => ("name", value(v)),
            Meta::Place(None) | Meta::Name(None) => continue,
        };
        items.push_str(&format!(
            "<div><dt>{}</dt><dd>{shown}</dd></div>",
            esc(labels.of(item))
        ));
    }
    if items.is_empty() {
        return items;
    }
    let class = match layout {
        MetaLayout::Row => "post-meta",
        MetaLayout::Stacked => "post-meta stacked",
    };
    format!("<dl class=\"{class}\">{items}</dl>\n")
}

/// The meta block's styles beyond the row's: the stacked layout (`meta_layout = "stacked"`),
/// two columns, label then value, one row per item, the label above its value on a phone; and
/// a linked value's redaction bar (`meta_pages`), in the link's colour.
pub const META_CSS: &str = include_str!("../assets/meta.css");

/// [`META_CSS`] when any of `collections` has a stacked meta block or `meta_pages`, else
/// nothing, so a site with neither is served the same bytes.
pub fn meta_css<'c>(collections: impl IntoIterator<Item = &'c Collection>) -> &'static str {
    if collections
        .into_iter()
        .any(|c| c.meta_layout == MetaLayout::Stacked || !c.meta_pages.is_empty())
    {
        META_CSS
    } else {
        ""
    }
}

/// One entry's row of a `posts` block.
fn post_row(e: &Entry, date_format: Option<DateFormat>, summaries: bool) -> String {
    let link = format!("<a href=\"{}\">{}</a>", href(&e.path), esc(&e.title));
    let mut o = match date_format {
        None => format!("<li>{link} {}", dateline(e)),
        Some(DateFormat::Short) => match &e.date {
            Some(d) => format!(
                "<li class=\"prow\"><time datetime=\"{}\">{}</time> {link}",
                esc(&d.lastmod()),
                esc(&d.short())
            ),
            None => format!("<li class=\"prow\"><span></span> {link}"),
        },
    };
    let summary = e.description.as_deref().unwrap_or(&e.summary);
    if summaries && !summary.is_empty() {
        o.push_str(&format!("<p class=\"muted\">{}</p>", esc(summary)));
    }
    o.push_str("</li>\n");
    o
}

/// The heading row of a `posts` block with `filter = "tags"`: its title, and a menu (a
/// `<details>`, no script) of the collection's list page and each tag's page, the current one
/// marked as the page when it is this page.
fn tag_menu(
    collection: &str,
    title: &Option<String>,
    tag: Option<&str>,
    ctx: &Context,
) -> Result<String, Problems> {
    let pages = ctx.tags.and_then(|t| t.get(collection)).ok_or_else(|| {
        Problems::one(Problem::error(
            codes::MISSING,
            format!(
                "posts: filter = \"tags\" needs collection `{collection}` to have tag_pages = true"
            ),
        ))
    })?;
    const ALL: &str = "All categories";
    let current = tag.map_or_else(|| ALL.to_owned(), tag_name);
    let item = |path: &str, name: &str, here: bool| {
        format!(
            "<li><a href=\"{}\"{}>{}</a></li>",
            href(path),
            if here && path == ctx.page_path {
                " aria-current=\"page\""
            } else {
                ""
            },
            esc(name)
        )
    };
    let mut o = String::from("<div class=\"phead\">");
    if let Some(t) = title {
        o.push_str(&format!("<h2>{}</h2>", esc(t)));
    }
    o.push_str(&format!(
        "<details class=\"tagmenu\"><summary>{}</summary><ul>",
        esc(&current)
    ));
    o.push_str(&item(&pages.list, ALL, tag.is_none()));
    for (t, path) in &pages.tags {
        o.push_str(&item(path, &tag_name(t), tag == Some(t.as_str())));
    }
    o.push_str("</ul></details></div>");
    Ok(o)
}

/// `posts`: a collection's entries, newest first.
fn posts(block: &Block, ctx: &Context) -> Result<String, Problems> {
    posts_with(block, ctx, None)
}

/// A `posts` block (with no `filter`) whose heading is `heading`, HTML as given, in place of
/// its `label` and `title`: a place's or a name's page ([`meta_title`]). Anything but a
/// `posts` block: nothing.
pub fn posts_headed(block: &Block, ctx: &Context, heading: &str) -> Result<String, Problems> {
    posts_with(block, ctx, Some(heading))
}

/// The heading of the page of a place or a name (`meta_pages`): `label`, then the value as the
/// meta block draws it (a place's flag; a hidden text as its bar, with "redacted" for screen
/// readers), as `<h2 class="meta-title">`. Its bars' widths are `value.widths`
/// ([`timeline::bar_css`] with the scope `.meta-title`).
pub fn meta_title(label: &str, value: &timeline::Covered) -> String {
    let flag = value
        .flag
        .as_deref()
        .map(timeline_chart::flag_img)
        .unwrap_or_default();
    format!(
        "<h2 class=\"meta-title\">{} {flag}{}</h2>",
        esc(label),
        value.label
    )
}

fn posts_with(block: &Block, ctx: &Context, headed: Option<&str>) -> Result<String, Problems> {
    let Block::Posts {
        collection,
        label,
        title,
        limit,
        tag,
        empty,
        summaries,
        group,
        date_format,
        filter,
    } = block
    else {
        return Ok(String::new());
    };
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
    let mut o = match filter {
        Some(PostsFilter::Tags) => format!(
            "<section class=\"block posts\">{}{}\n",
            heading(label, &None),
            tag_menu(collection, title, tag.as_deref(), ctx)?
        ),
        None => format!(
            "<section class=\"block posts\">{}\n",
            headed.map_or_else(|| heading(label, title), str::to_owned)
        ),
    };
    if shown.is_empty() {
        o.push_str(&format!(
            "<p class=\"empty muted\">{}</p>\n",
            esc(empty.as_deref().unwrap_or("Nothing here yet."))
        ));
    } else if *group == Some(PostsGroup::Year) {
        // Entries come newest first, so each year's are together; undated ones last.
        let mut years: Vec<(Option<u16>, Vec<&Entry>)> = Vec::new();
        for e in shown {
            let y = e.date.as_ref().map(pigeon_web::Date::year);
            match years.iter_mut().find(|(k, _)| *k == y) {
                Some((_, es)) => es.push(e),
                None => years.push((y, vec![e])),
            }
        }
        years.sort_by_key(|(y, _)| std::cmp::Reverse(y.map_or(-1, i32::from)));
        for (y, es) in years {
            let name = y.map_or_else(|| "Undated".to_owned(), |y| y.to_string());
            o.push_str(&format!(
                "<section class=\"pyear\"><h3>{name}</h3><ol class=\"post-list\">\n"
            ));
            for e in es {
                o.push_str(&post_row(e, *date_format, *summaries));
            }
            o.push_str("</ol></section>\n");
        }
    } else {
        o.push_str("<ol class=\"post-list\">\n");
        for e in shown {
            o.push_str(&post_row(e, *date_format, *summaries));
        }
        o.push_str("</ol>\n");
    }
    o.push_str("</section>");
    Ok(o)
}

/// A block rendered with [`Fences`]: what [`render_with_fences`] gives.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FencedBlock {
    /// The HTML.
    pub html: String,
    /// The answered fences' rules for the page's own stylesheet, in order, each once.
    pub css: Vec<String>,
    /// The answered fences' problems, by the prose part they are in: its index in
    /// [`Block::parts`], and its [`Fenced`] (only `problems` set), whose lines are those of the
    /// part's Markdown ([`Fenced::problems_in`] puts them in a file).
    pub problems: Vec<(usize, Fenced)>,
}

/// A `prose` block's HTML, its Markdown's fences answered by `fences`; `part` is its index in
/// its parent's [`Block::parts`], for the problems kept in `out`.
fn prose(
    block: &Block,
    ctx: &Context,
    fences: &dyn Fences,
    part: usize,
    out: &mut FencedBlock,
) -> String {
    let Block::Prose {
        label,
        title,
        markdown: md,
        ..
    } = block
    else {
        return String::new();
    };
    let mut o = String::from("<section class=\"block prose\">\n");
    let h = heading(label, title);
    if !h.is_empty() {
        o.push_str(&h);
        o.push('\n');
    }
    let fenced = markdown::render_with_fences(md, ctx.page_path, &ctx.links, fences);
    o.push_str(&fenced.html);
    o.push_str("</section>");
    for rule in fenced.css {
        if !out.css.contains(&rule) {
            out.css.push(rule);
        }
    }
    if !fenced.problems.is_empty() {
        out.problems.push((
            part,
            Fenced {
                problems: fenced.problems,
                ..Fenced::default()
            },
        ));
    }
    o
}

/// [`render`], each fenced block in a `prose` block's Markdown (a column's too) that `fences`
/// answers drawn as it gives for a page ([`markdown::render_with_fences`]). Every other block,
/// and Markdown with no answered fence, renders as [`render`] draws it, byte for byte.
pub fn render_with_fences(
    block: &Block,
    ctx: &Context,
    fences: &dyn Fences,
) -> Result<FencedBlock, Problems> {
    let mut out = FencedBlock::default();
    out.html = match block {
        Block::Prose { .. } => prose(block, ctx, fences, 0, &mut out),
        Block::Columns { .. } => sections::columns(block, ctx, |k, b, ctx| match b {
            Block::Prose { .. } => Ok(prose(b, ctx, fences, k + 1, &mut out)),
            _ => render(b, ctx),
        })?,
        _ => render(block, ctx)?,
    };
    Ok(out)
}

/// Renders `block` (checked with [`check`]) to HTML.
pub fn render(block: &Block, ctx: &Context) -> Result<String, Problems> {
    let now = ctx.now_ms;
    Ok(match block {
        Block::Hero { .. } => hero::render(block, ctx),
        Block::Prose { .. } => prose(
            block,
            ctx,
            &markdown::NoFences,
            0,
            &mut FencedBlock::default(),
        ),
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
        Block::Posts { .. } => posts(block, ctx)?,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_names() {
        assert_eq!(tag_name("press-and-interviews"), "Press and Interviews");
        assert_eq!(tag_name("and-more"), "And More");
        assert_eq!(tag_name("notes"), "Notes");
        assert_eq!(tag_name("year-2026"), "Year 2026");
    }

    fn dated(slug: &str, date: &str, tags: &[&str]) -> Entry {
        let mut e: Entry = serde_json::from_value(serde_json::json!({
            "collection": "posts",
            "file": format!("content/posts/{slug}.md"),
            "slug": slug,
            "path": format!("/posts/{slug}/"),
            "title": slug,
            "html": "<p>Text.</p>\n",
            "summary": "",
            "tags": tags,
        }))
        .expect("an entry");
        e.date = pigeon_web::Date::parse(date);
        e
    }

    #[test]
    fn an_article_draws_its_meta_row() {
        let e = dated(
            "a",
            "2015-06-10",
            &["personal-essays", "press-and-interviews"],
        );
        let pages = TagPages {
            list: "/blog/".into(),
            tags: [(
                "personal-essays".to_owned(),
                "/blog/tags/personal-essays/".to_owned(),
            )]
            .into(),
        };
        let place = timeline::Covered {
            label: "Example City".into(),
            flag: Some("/flags/aa.png".into()),
            widths: vec![],
        };
        let name = timeline::Covered {
            label: timeline::redacted("Person Hidden", &[("Hidden", Some(6))]),
            flag: None,
            widths: vec![6],
        };
        let html = row(
            &e,
            &[
                Meta::Tags(Some(&pages)),
                Meta::Place(Some(place.into())),
                Meta::Name(Some(name.into())),
            ],
        );
        assert!(html.contains(
            "</div>\n<dl class=\"post-meta\"><div><dt>Category</dt><dd><a href=\"/blog/tags/personal-essays/\">Personal Essays</a>, Press and Interviews</dd></div><div><dt>Place</dt><dd><img class=\"tflag\" src=\"/flags/aa.png\" alt=\"\" width=\"18\" height=\"12\">Example City</dd></div><div><dt>Name</dt><dd>Person <span class=\"tl-redact tl-rw-6\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span></dd></div></dl>\n</article>"
        ), "{html}");
        assert!(!html.contains("Hidden"));
        assert!(
            !html.contains("<ul class=\"tags\">"),
            "the row holds the tags"
        );
    }

    #[test]
    fn an_article_without_meta_is_as_it_was() {
        let e = dated("a", "2015-06-10", &["personal-essays"]);
        let html = article(&e);
        assert_eq!(html, row(&e, &[]));
        assert!(html.ends_with(
            "<div class=\"prose\">\n<p>Text.</p>\n</div>\n<ul class=\"tags\"><li>personal-essays</li></ul>\n</article>"
        ), "{html}");
        assert!(!html.contains("post-meta"));
        // Items with nothing to show: no row, and the plain tags stay without `tags` in it.
        let html = row(&e, &[Meta::Place(None), Meta::Name(None)]);
        assert!(!html.contains("post-meta"));
        assert!(html.contains("<ul class=\"tags\">"));
        // `tags` listed but the entry has none: no row.
        let html = row(&dated("b", "2015-06-10", &[]), &[Meta::Tags(None)]);
        assert!(!html.contains("post-meta") && !html.contains("class=\"tags\""));
    }

    #[test]
    fn an_article_with_tags_only() {
        let e = dated("a", "2015-06-10", &["field-notes"]);
        let html = row(&e, &[Meta::Tags(None)]);
        assert!(
            html.contains(
                "<dl class=\"post-meta\"><div><dt>Category</dt><dd>Field Notes</dd></div></dl>\n"
            ),
            "{html}"
        );
        assert!(!html.contains("<ul class=\"tags\">"));
    }

    /// `article_with` in the row layout with the default labels: what a site without the
    /// new keys draws.
    fn row(e: &Entry, meta: &[Meta]) -> String {
        article_with(e, meta, MetaLayout::Row, &MetaLabels::default())
    }

    fn example_city() -> timeline::Covered {
        timeline::Covered {
            label: "Example City".into(),
            flag: Some("/flags/aa.png".into()),
            widths: vec![],
        }
    }

    fn redacted_name() -> timeline::Covered {
        timeline::Covered {
            label: timeline::redacted("Hidden Person", &[("Hidden", Some(7))]),
            flag: None,
            widths: vec![7],
        }
    }

    #[test]
    fn a_stacked_meta_block_with_labels() {
        let e = dated("a", "2015-06-10", &["field-notes"]);
        let labels = MetaLabels {
            tags: Some("Category".into()),
            place: Some("Published from".into()),
            name: Some("Published as & <then>".into()),
        };
        let meta = [
            Meta::Tags(None),
            Meta::Place(Some(example_city().into())),
            Meta::Name(Some(redacted_name().into())),
        ];
        let html = article_with(&e, &meta, MetaLayout::Stacked, &labels);
        assert!(html.contains(
            "<dl class=\"post-meta stacked\"><div><dt>Category</dt><dd>Field Notes</dd></div><div><dt>Published from</dt><dd><img class=\"tflag\" src=\"/flags/aa.png\" alt=\"\" width=\"18\" height=\"12\">Example City</dd></div><div><dt>Published as &amp; &lt;then&gt;</dt><dd><span class=\"tl-redact tl-rw-7\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span> Person</dd></div></dl>\n"
        ), "{html}");
        // The same labels in a row: only the class differs.
        let in_row = article_with(&e, &meta, MetaLayout::Row, &labels);
        assert_eq!(
            in_row,
            html.replace("post-meta stacked", "post-meta"),
            "{in_row}"
        );
        assert!(!html.contains("Hidden"));
    }

    #[test]
    fn a_linked_place_keeps_its_flag_in_the_link() {
        let e = dated("a", "2015-06-10", &[]);
        let place = MetaValue {
            covered: example_city(),
            href: Some("/places/example-city/".into()),
        };
        let html = row(&e, &[Meta::Place(Some(place))]);
        assert!(html.contains(
            "<dl class=\"post-meta\"><div><dt>Place</dt><dd><a href=\"/places/example-city/\"><img class=\"tflag\" src=\"/flags/aa.png\" alt=\"\" width=\"18\" height=\"12\">Example City</a></dd></div></dl>\n"
        ), "{html}");
    }

    #[test]
    fn a_linked_redacted_name_keeps_its_bar_in_the_link() {
        let e = dated("a", "2015-06-10", &[]);
        let name = MetaValue {
            covered: redacted_name(),
            href: Some("/names/person-a/".into()),
        };
        let html = article_with(
            &e,
            &[Meta::Name(Some(name))],
            MetaLayout::Stacked,
            &MetaLabels::default(),
        );
        assert!(html.contains(
            "<dl class=\"post-meta stacked\"><div><dt>Name</dt><dd><a href=\"/names/person-a/\"><span class=\"tl-redact tl-rw-7\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span> Person</a></dd></div></dl>\n"
        ), "{html}");
        assert!(!html.contains("Hidden"), "no hidden text: {html}");
    }

    #[test]
    fn the_meta_styles_only_when_used() {
        let site = |extra: &str| {
            pigeon_web::config::parse_site(
                &format!(
                    "template = \"site@1\"\ntitle = \"x\"\n\n[collections.posts]\npath = \"content/posts\"\npermalink = \"/blog/posts/:slug/\"\nmeta = [\"tags\", \"place\", \"name\"]\nmeta_tracks = {{ place = \"places\", name = \"names\" }}\n{extra}\n[collections.notes]\npath = \"content/notes\"\npermalink = \"/notes/:slug/\"\n"
                ),
                ("site", &[1]),
                &[pigeon_web::Variant::Public],
            )
            .expect("a site")
        };
        let plain = site("meta_labels = { place = \"From\" }\n");
        assert_eq!(meta_css(plain.collections.values()), "");
        let stacked = site("meta_layout = \"stacked\"\n");
        assert_eq!(meta_css(stacked.collections.values()), META_CSS);
        let linked = site("meta_pages = { name = \"/names/:slug/\" }\n");
        assert_eq!(meta_css(linked.collections.values()), META_CSS);
        assert!(META_CSS.contains(".post-meta.stacked") && META_CSS.contains("max-width: 520px"));
        // Colours come from the site's tokens alone, so dark mode needs nothing of its own.
        assert!(!META_CSS.contains('#'));
    }

    #[test]
    fn undated_entries_group_last() {
        let entry = |slug: &str, date: Option<&str>| -> Entry {
            let mut e: Entry = serde_json::from_value(serde_json::json!({
                "collection": "posts",
                "file": format!("content/posts/{slug}.md"),
                "slug": slug,
                "path": format!("/posts/{slug}/"),
                "title": slug,
                "html": "",
                "summary": "",
            }))
            .expect("an entry");
            e.date = date.and_then(pigeon_web::Date::parse);
            e
        };
        let mut c = BTreeMap::new();
        c.insert(
            "posts".to_owned(),
            vec![
                entry("b", Some("2026-01-05")),
                entry("a", Some("2024-03-01")),
                entry("z", None),
            ],
        );
        let block: Block = toml::from_str(
            "type = \"posts\"\ncollection = \"posts\"\ngroup = \"year\"\ndate_format = \"YYYY Mon D\"\n",
        )
        .expect("a block");
        let ctx = Context {
            collections: Some(&c),
            ..Context::default()
        };
        let html = render(&block, &ctx).expect("renders");
        let at = |s: &str| html.find(s).expect(s);
        assert!(at("<h3>2026</h3>") < at("<h3>2024</h3>"));
        assert!(at("<h3>2024</h3>") < at("<h3>Undated</h3>"));
        assert!(html.contains("<li class=\"prow\"><span></span> <a href=\"/posts/z/\">z</a></li>"));
    }
}
