//! `.pigeon/site.toml`: the template a site pins, its variant, its name and look, its nav and
//! footer, whether its blocks may run scripts, its analytics, and its collections (design.md, "How a
//! repository describes itself"). Unknown keys are refused, with their line.
//!
//! ```toml
//! template = "site@1"
//! title = "Example blog"
//! theme = { accent = "#3b5bdb", font = "serif" }
//! nav = [{ label = "About", href = "/about/" }]
//!
//! [collections.posts]
//! path = "content/posts"
//! permalink = "/blog/posts/:slug/"
//! feed = true
//! ```

use std::collections::BTreeMap;

use pigeon_kit::{Code, Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::html::safe_link;

/// Where the file lives in a site's repository.
pub const FILE: &str = ".pigeon/site.toml";

/// The one template's name (open question 11, decided: `site`).
pub const TEMPLATE: &str = "site";

/// What a site pins: `site@1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateRef {
    pub name: String,
    pub major: u64,
}

impl TemplateRef {
    /// Parses `name@N`, `N` written plainly (no sign, no leading zero).
    pub fn parse(s: &str) -> Option<TemplateRef> {
        let (name, n) = s.split_once('@')?;
        let plain = !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
            && (n.len() == 1 || !n.starts_with('0'));
        let valid_name = !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        (plain && valid_name).then(|| TemplateRef {
            name: name.to_owned(),
            major: n.parse().unwrap_or(0),
        })
    }
}

impl std::fmt::Display for TemplateRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}@{}", self.name, self.major)
    }
}

/// Which of the template's variants builds the site.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Variant {
    /// A public site, built from the repository's files.
    #[default]
    Public,
    /// The console, built from capabilities' schemas (P4).
    Console,
}

/// A link: its text and where it goes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub label: String,
    /// A site path, a `#fragment`, or an `http(s)` or `mailto` URL.
    pub href: String,
}

/// The font family a theme sets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Font {
    #[default]
    Sans,
    Serif,
    Mono,
}

/// The colour tokens a theme may set, light and dark (`[theme.light]`, `[theme.dark]`), as
/// written and as the CSS custom property each sets (`line_strong` is `--line-strong`).
pub const TOKENS: [&str; 27] = [
    "bg",
    "sunk",
    "card",
    "raised",
    "hover",
    "line",
    "line_strong",
    "fg",
    "fg_2",
    "muted",
    "accent",
    "accent_ink",
    "accent_soft",
    "accent_line",
    "dot",
    "ok",
    "warn",
    "bad",
    "info",
    "doubt_1",
    "doubt_2",
    "doubt_3",
    // The pictures' colours (`web.blocks`' visuals): two hues beside the accent, and one per
    // excuse in the excuses chart.
    "orange",
    "green",
    "ex1",
    "ex2",
    "ex3",
];

/// How dense the page is: section spacing, labels and headings, buttons and chips.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Density {
    /// Today's look: roomy, in `rem`.
    #[default]
    Comfortable,
    /// Tight, small type, as `branding`'s pages were: 64px between sections, 11px labels,
    /// 24px headings, 32px buttons and 22px chips.
    Compact,
}

/// The design tokens a site sets; everything else is the template's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Theme {
    /// `#rgb` or `#rrggbb`, in light and dark alike unless `[theme.dark]` sets its own.
    pub accent: String,
    pub font: Font,
    /// A font stack for the text, in place of `font`'s (`Inter, system-ui, sans-serif`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    /// A font stack for code and figures.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mono_family: Option<String>,
    /// Colour tokens ([`TOKENS`]) in light mode.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub light: BTreeMap<String, String>,
    /// Colour tokens ([`TOKENS`]) in dark mode.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub dark: BTreeMap<String, String>,
    /// The widest the page's content, header and footer get, padding included: a length in
    /// `px`, `rem` or `em` (`1072px`). Default `64rem`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<String>,
    /// The body text's size, a length (`13px`). Default the browser's (`1rem`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_size: Option<String>,
    /// The body text's line height, a plain number from 1 to 3 (`1.5`). Default `1.55`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_height: Option<String>,
    /// The corners of cards and frames, a length (`6px`). Default `10px`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radius: Option<String>,
    /// The corners of buttons and small tags, a length (`3px`). Default `radius`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radius_small: Option<String>,
    /// `comfortable` (the default) or `compact`.
    #[serde(skip_serializing_if = "is_default")]
    pub density: Density,
    /// Whether every link that leaves the site (in the header, the footer and Markdown) ends
    /// in a small `↗`, not underlined. Default `false`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub external_arrow: bool,
    /// What is drawn behind the page: `none` (the default) or `dots`.
    #[serde(skip_serializing_if = "is_default")]
    pub backdrop: Backdrop,
    /// A block type (`posts`): only pages holding a block of this type get the backdrop, and
    /// it stops just above the first one; that block and all after it sit on the plain
    /// background. Unset: the backdrop covers every page whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backdrop_end: Option<String>,
    /// Where an entry's article sits in the page's column: `left` (the default) or `centred`
    /// (one column the text's measure wide, in the middle).
    #[serde(skip_serializing_if = "is_default")]
    pub article: ArticleAlign,
    /// How the header draws the site's name: `plain` (the default) or `link` (in the accent
    /// colour and underlined, as a link, on every page but the home page).
    #[serde(skip_serializing_if = "is_default")]
    pub site_name: SiteName,
    /// A picture drawn in a small rounded tile before the site's name in the header, on every
    /// page, for the eye only: a site path of a file under `static/` (`/marks/site.png`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site_mark: Option<String>,
}

/// Where an entry's article sits (`[theme] article`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArticleAlign {
    /// At the left of the page's column.
    #[default]
    Left,
    /// In the middle, as wide as the text's measure.
    Centred,
}

/// How the header draws the site's name (`[theme] site_name`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiteName {
    /// In the text's colour, not underlined.
    #[default]
    Plain,
    /// As a link (accent, underlined) off the home page; on it, as `plain`.
    Link,
}

/// What is drawn behind the whole page (`[theme] backdrop`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backdrop {
    /// The plain background.
    #[default]
    None,
    /// A full-width field of small dots, from the very top of the page.
    Dots,
}

fn is_default<T: Default + PartialEq>(t: &T) -> bool {
    *t == T::default()
}

/// A CSS length the theme may set: a plain number then `px`, `rem` or `em` (`1072px`, `4.5rem`),
/// and nothing CSS could read as more.
pub fn is_length(s: &str) -> bool {
    let num = s
        .strip_suffix("rem")
        .or_else(|| s.strip_suffix("px"))
        .or_else(|| s.strip_suffix("em"));
    num.is_some_and(plain_number)
}

/// A plain number: digits, with at most one `.` between digits.
fn plain_number(n: &str) -> bool {
    let mut parts = n.split('.');
    let whole = parts.next().unwrap_or("");
    let frac = parts.next();
    parts.next().is_none()
        && !whole.is_empty()
        && whole.bytes().all(|b| b.is_ascii_digit())
        && frac.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
}

/// A line height the theme may set: a plain number from 1 to 3.
pub fn is_line_height(s: &str) -> bool {
    plain_number(s) && s.parse::<f64>().is_ok_and(|v| (1.0..=3.0).contains(&v))
}

impl Default for Theme {
    fn default() -> Self {
        Theme {
            accent: "#3b5bdb".into(),
            font: Font::Sans,
            font_family: None,
            mono_family: None,
            light: BTreeMap::new(),
            dark: BTreeMap::new(),
            width: None,
            text_size: None,
            line_height: None,
            radius: None,
            radius_small: None,
            density: Density::Comfortable,
            external_arrow: false,
            backdrop: Backdrop::None,
            backdrop_end: None,
            article: ArticleAlign::Left,
            site_name: SiteName::Plain,
            site_mark: None,
        }
    }
}

/// The site's icons, site paths of files under `static/`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Icons {
    /// A PNG, 32 by 32 (`/favicon-32.png`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favicon: Option<String>,
    /// A PNG, 180 by 180, for a phone's home screen (`/apple-touch-icon.png`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touch: Option<String>,
}

/// The footer, on every page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Footer {
    /// A line, such as a copyright.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// A second wording: behind a disclosure, or (`style = "swap"`) in the line's place when
    /// the line is pressed, and back. No script either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternate: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    /// `details` (the default: the alternate behind a disclosure, the links in a row under the
    /// line) or `swap` (one line: the wording that swaps when pressed, then the links, `↗` on
    /// those that leave the site).
    #[serde(default, skip_serializing_if = "is_default")]
    pub style: FooterStyle,
    /// A credit, small and to the right: inline Markdown, of which only links are kept
    /// (`Icons by [Example](https://icons.example.test)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<String>,
    /// A link after the footer's line (`Powered by Example`), drawn as every other link: with
    /// its mark ([`MarkLink`]) and its `↗` when the theme sets them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub powered_by: Option<Link>,
    /// The words before `powered_by`'s link (`Powered by`), in the `split` layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub powered_text: Option<String>,
    /// `stacked` (the default: one column) or `split` (two: the feeds and the line at the
    /// left; `powered_text` and `powered_by`, the links and the credit at the right).
    #[serde(default, skip_serializing_if = "is_default")]
    pub layout: FooterLayout,
    /// In the `split` layout, what the start column holds, in order: any of [`FOOTER_ITEMS`]
    /// (`["line", "feeds"]`). Unset: `feeds`, then `line`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Vec<String>>,
    /// In the `split` layout, what the end column holds, in order: any of [`FOOTER_ITEMS`]
    /// (`["powered", "credit"]`). Unset: `powered`, `links`, then `credit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<Vec<String>>,
    /// In the `split` layout, a mark such as `•`: each column is one line, its items joined by
    /// it, all at one text size. Unset: each item on its own line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub separator: Option<String>,
    /// The credit's first words (`Flag icons`), drawn as a label that shows the rest of the
    /// credit (` by Example`) when pressed, and hides it again. No script. `credit` must begin
    /// with them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit_short: Option<String>,
}

/// What a column of the split footer may hold (`[footer] start` and `end`): the powered-by
/// line, the footer's line (`text`), the site's feeds, the footer's links, the credit.
pub const FOOTER_ITEMS: [&str; 5] = ["powered", "line", "feeds", "links", "credit"];

impl Footer {
    /// Whether the split footer's columns are chosen (`start`, `end` or `separator` set): it is
    /// then drawn with the class `rows`.
    pub fn rows(&self) -> bool {
        self.start.is_some() || self.end.is_some() || self.separator.is_some()
    }

    /// The start column's items: `start`, or `feeds` then `line`.
    pub fn start_items(&self) -> Vec<&str> {
        match &self.start {
            Some(items) => items.iter().map(String::as_str).collect(),
            None => vec!["feeds", "line"],
        }
    }

    /// The end column's items: `end`, or `powered`, `links` then `credit`.
    pub fn end_items(&self) -> Vec<&str> {
        match &self.end {
            Some(items) => items.iter().map(String::as_str).collect(),
            None => vec!["powered", "links", "credit"],
        }
    }

    /// Whether the footer sets anything that needs the footer's extra styles: `start`, `end`,
    /// `separator`, `credit_short`, or `style = "swap"` in the split layout.
    pub fn needs_extra_css(&self) -> bool {
        self.rows()
            || self.credit_short.is_some()
            || (self.layout == FooterLayout::Split && self.style == FooterStyle::Swap)
    }
}

/// A link drawn with a small picture: every link whose `href` is this one's (in the header,
/// the footer and Markdown) gets `image` in a rounded tile before its text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarkLink {
    /// The link, as written where it appears: a site path, a `#fragment`, or an `http(s)` or
    /// `mailto` URL.
    pub href: String,
    /// The picture, a site path of a file under `static/` (`/marks/example.webp`).
    pub image: String,
}

/// How the footer draws its line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FooterStyle {
    #[default]
    Details,
    Swap,
}

/// How the footer lays out its parts (`[footer] layout`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FooterLayout {
    /// One column, as `style` draws it.
    #[default]
    Stacked,
    /// Two columns: the feeds then the line at the start; the powered-by line, the links and
    /// the credit at the end. One column on a phone.
    Split,
}

/// The site's analytics (`[analytics]`): a beacon on every public page, never on a private
/// one, the 404 page or the console.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Analytics {
    /// Cloudflare's Web Analytics beacon (`cloudflare = { token = "…" }`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloudflare: Option<Cloudflare>,
}

/// Cloudflare's Web Analytics: the site's token, from the Web Analytics page of the account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cloudflare {
    /// Letters and digits, 16 to 64 of them ([`is_beacon_token`]).
    pub token: String,
}

/// Where Cloudflare's beacon script is loaded from (the page's `script-src` must allow it).
pub const CLOUDFLARE_SCRIPT_ORIGIN: &str = "https://static.cloudflareinsights.com";
/// Where Cloudflare's beacon reports to (the page's `connect-src` must allow it).
pub const CLOUDFLARE_CONNECT_ORIGIN: &str = "https://cloudflareinsights.com";
/// The beacon script itself.
pub const CLOUDFLARE_BEACON: &str = "https://static.cloudflareinsights.com/beacon.min.js";

/// Whether `s` is a beacon token: 16 to 64 ASCII letters and digits.
pub fn is_beacon_token(s: &str) -> bool {
    (16..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl Cloudflare {
    /// The beacon's tag, for the end of a public page's body. The token is checked
    /// ([`is_beacon_token`]) and escaped all the same.
    pub fn tag(&self) -> String {
        format!(
            "<script defer src=\"{CLOUDFLARE_BEACON}\" data-cf-beacon='{{\"token\": \"{}\"}}'></script>\n",
            crate::html::esc(&self.token)
        )
    }
}

/// The origins outside the site that its public pages load scripts from and connect to, by the
/// CSP directive that must allow them. Both empty for a site without `[analytics]`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutsideOrigins {
    /// For `script-src`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub script: Vec<String>,
    /// For `connect-src`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connect: Vec<String>,
}

impl OutsideOrigins {
    /// Whether the pages load nothing from outside the site.
    pub fn is_empty(&self) -> bool {
        self.script.is_empty() && self.connect.is_empty()
    }
}

/// A collection: a folder of Markdown entries with a permalink pattern.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Collection {
    /// The folder, such as `content/posts`.
    pub path: String,
    /// Such as `/blog/posts/:slug/`: `:slug`, `:year`, `:month`, `:day`.
    pub permalink: String,
    /// Whether it has an Atom and an RSS feed.
    #[serde(default)]
    pub feed: bool,
    /// Its name, in feeds and lists; the collection's key when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Whether every entry needs a `date` (feeds need one). Default: whether it has a feed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dated: Option<bool>,
    /// Whether each tag its entries use gets a page listing them, at `tag_permalink`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tag_pages: bool,
    /// Where a tag's page goes, such as `/blog/tags/:tag/`: literal segments and `:tag` once.
    /// Required with `tag_pages`, refused without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_permalink: Option<String>,
    /// What a row at the end of each entry shows, in order: any of [`META_ITEMS`] (`tags`,
    /// `place`, `name`). Empty (the default): no row, and the entry's tags as a plain list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meta: Vec<String>,
    /// The timeline tracks `place` and `name` in `meta` read, by track `id`.
    #[serde(default, skip_serializing_if = "MetaTracks::is_empty")]
    pub meta_tracks: MetaTracks,
    /// How the meta block lays out its items: `row` (the default), or `stacked`.
    #[serde(default, skip_serializing_if = "MetaLayout::is_row")]
    pub meta_layout: MetaLayout,
    /// Each item's label in the meta block, for items `meta` lists. Unset: `Category`, `Place`,
    /// `Name`.
    #[serde(default, skip_serializing_if = "MetaLabels::is_empty")]
    pub meta_labels: MetaLabels,
    /// Where the page of each `place` and `name` value goes, such as `/places/:slug/`, for
    /// items `meta` lists. Unset: the value is plain text.
    #[serde(default, skip_serializing_if = "MetaPages::is_empty")]
    pub meta_pages: MetaPages,
    /// Each tag's audience, by tag: a `private` tag makes every entry that uses it private,
    /// and its page is built only for the private view. Unset: public.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tag_access: BTreeMap<String, Access>,
    /// How a public entry's meta row shows a private timeline value: `omit` (the default) or
    /// `redact`.
    #[serde(default, skip_serializing_if = "PublicView::is_omit")]
    pub public_view: PublicView,
}

/// Who may read something: an entry (`access` in its front matter), a tag (`tag_access`) or a
/// timeline track or value (`access`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    /// Anyone: written to the public files.
    #[default]
    Public,
    /// Only a signed-in reader: written to `Output::private` and named in no public file.
    Private,
}

impl Access {
    /// Whether it is [`Access::Private`].
    pub fn is_private(self) -> bool {
        self == Access::Private
    }
}

/// How a public entry's meta row shows a timeline value that is private (`public_view`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicView {
    /// The item is left out of the row.
    #[default]
    Omit,
    /// The item is drawn as the timeline's redaction bar, with no text, flag or link.
    Redact,
}

impl PublicView {
    fn is_omit(&self) -> bool {
        *self == PublicView::Omit
    }
}

/// The items a collection's `meta` may list.
pub const META_ITEMS: [&str; 3] = ["tags", "place", "name"];

/// A collection's `meta_tracks`: the timeline track each of `place` and `name` reads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetaTracks {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl MetaTracks {
    fn is_empty(&self) -> bool {
        self.place.is_none() && self.name.is_none()
    }

    /// The track `item` (`place` or `name`) reads, if set.
    pub fn of(&self, item: &str) -> Option<&str> {
        match item {
            "place" => self.place.as_deref(),
            "name" => self.name.as_deref(),
            _ => None,
        }
    }
}

/// How a collection's meta block lays out its items (`meta_layout`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetaLayout {
    /// One line, the items separated by `·`; one item a line on a phone.
    #[default]
    Row,
    /// Two columns, label then value, one row per item; the label above its value on a phone.
    Stacked,
}

impl MetaLayout {
    fn is_row(&self) -> bool {
        *self == MetaLayout::Row
    }
}

/// A collection's `meta_labels`: each item's label in the meta block, when set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetaLabels {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl MetaLabels {
    fn is_empty(&self) -> bool {
        self.set().next().is_none()
    }

    /// The items whose label is set, with it, in [`META_ITEMS`] order.
    pub fn set(&self) -> impl Iterator<Item = (&'static str, &str)> {
        [
            ("tags", &self.tags),
            ("place", &self.place),
            ("name", &self.name),
        ]
        .into_iter()
        .filter_map(|(item, l)| Some((item, l.as_deref()?)))
    }

    /// The label of `item` (`tags`, `place` or `name`): the one set, else `Category`, `Place`
    /// or `Name`. Empty for anything else.
    pub fn of(&self, item: &str) -> &str {
        match item {
            "tags" => self.tags.as_deref().unwrap_or("Category"),
            "place" => self.place.as_deref().unwrap_or("Place"),
            "name" => self.name.as_deref().unwrap_or("Name"),
            _ => "",
        }
    }
}

/// A collection's `meta_pages`: the pattern of the page each `place` and `name` value gets,
/// such as `/places/:slug/` ([`SlugPermalink`]). A tag's page is `tag_permalink`'s, so `tags`
/// is refused here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetaPages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Read only to refuse it, naming `tag_permalink`.
    #[serde(default, skip_serializing)]
    tags: Option<String>,
}

impl MetaPages {
    /// Whether neither `place` nor `name` has a page.
    pub fn is_empty(&self) -> bool {
        self.place.is_none() && self.name.is_none()
    }

    /// The pattern `item` (`place` or `name`) has, if set.
    pub fn of(&self, item: &str) -> Option<&str> {
        match item {
            "place" => self.place.as_deref(),
            "name" => self.name.as_deref(),
            _ => None,
        }
    }

    /// The site path of `item`'s value whose slug is `slug`, such as `/places/example-city/`;
    /// `None` when `item` has no page, its pattern does not parse, or `slug` is not a slug
    /// ([`is_slug`]).
    pub fn path(&self, item: &str, slug: &str) -> Option<String> {
        SlugPermalink::parse_why(self.of(item)?).ok()?.expand(slug)
    }
}

impl Collection {
    /// Whether every entry needs a date.
    pub fn needs_date(&self) -> bool {
        self.dated.unwrap_or(self.feed)
    }
}

/// `.pigeon/site.toml`, checked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteConfig {
    /// `site@1`, as written.
    pub template: String,
    #[serde(default)]
    pub variant: Variant,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "english")]
    pub language: String,
    #[serde(default)]
    pub theme: Theme,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nav: Vec<Link>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<Footer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icons: Option<Icons>,
    /// Links drawn with a picture before their text (`[[mark_links]]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mark_links: Vec<MarkLink>,
    /// Whether pages have the header bar (the site's name and nav). `false` keeps only the
    /// skip link, for a page whose hero names the site.
    #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
    pub header: bool,
    /// Whether blocks with a script (the timeline's switches) may use it.
    /// A site that shares the console's origin sets `false`: every block renders its static
    /// fallback.
    #[serde(default = "yes")]
    pub scripts: bool,
    /// Analytics on the public pages (`[analytics]`). Unset: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analytics: Option<Analytics>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub collections: BTreeMap<String, Collection>,
}

fn english() -> String {
    "en".into()
}

fn yes() -> bool {
    true
}

impl SiteConfig {
    /// The pinned template.
    pub fn template_ref(&self) -> Option<TemplateRef> {
        TemplateRef::parse(&self.template)
    }

    /// Cloudflare's beacon, when `[analytics]` sets it.
    pub fn cloudflare(&self) -> Option<&Cloudflare> {
        self.analytics.as_ref()?.cloudflare.as_ref()
    }

    /// What the public pages load from outside the site: with Cloudflare's beacon, its script
    /// origin and the origin it reports to. A host's `csp` must allow them.
    pub fn outside_origins(&self) -> OutsideOrigins {
        match (self.variant, self.cloudflare()) {
            (Variant::Public, Some(_)) => OutsideOrigins {
                script: vec![CLOUDFLARE_SCRIPT_ORIGIN.into()],
                connect: vec![CLOUDFLARE_CONNECT_ORIGIN.into()],
            },
            _ => OutsideOrigins::default(),
        }
    }
}

/// A problem at `file`, at the line of byte `at` when known.
pub fn at_file(problem: Problem, file: &str, text: &str, at: Option<usize>) -> Problem {
    let line = at.map_or(0, |at| crate::markdown::line_of(text, at));
    problem.at_file(file, line, 0)
}

/// Parses TOML into `T`, or `web.parse` at the file and line.
pub fn parse_toml<T: serde::de::DeserializeOwned>(file: &str, text: &str) -> Result<T, Problems> {
    toml::from_str(text).map_err(|e| {
        Problems::one(at_file(
            Problem::error(
                codes::PARSE,
                format!("{file} does not parse: {}", e.message().trim()),
            ),
            file,
            text,
            e.span().map(|s| s.start),
        ))
    })
}

/// The line, from 1, where `needle` first appears in `text`, or 0.
fn line_with(text: &str, needle: &str) -> u32 {
    text.find(needle)
        .map_or(0, |at| crate::markdown::line_of(text, at))
}

/// A font stack: names, quoted or not, separated by commas, and nothing CSS could read as more.
fn font_stack(s: &str) -> bool {
    !s.trim().is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || " ,-_\"'.".contains(c))
}

fn hex_colour(s: &str) -> bool {
    s.strip_prefix('#')
        .is_some_and(|h| (h.len() == 3 || h.len() == 6) && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A site path of a file: `/x`, not `//x`, and a safe link.
fn site_path(p: &str) -> bool {
    p.starts_with('/') && !p.starts_with("//") && safe_link(p)
}

/// Whether `s` is a slug: lowercase letters and digits, single dashes between them.
pub fn is_slug(s: &str) -> bool {
    !s.is_empty()
        && s.split('-').all(|w| {
            !w.is_empty()
                && w.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

/// Parses and checks `.pigeon/site.toml`. `carried` is the template's name and the majors this
/// build carries; `variants` the variants it builds now.
pub fn parse_site(
    text: &str,
    carried: (&str, &[u64]),
    variants: &[Variant],
) -> Result<SiteConfig, Problems> {
    let config: SiteConfig = parse_toml(FILE, text)?;
    let mut out = Problems::new();
    let line = |needle: &str| line_with(text, needle);
    let (name, majors) = carried;
    match config.template_ref() {
        Some(t) if t.name == name && majors.contains(&t.major) => {}
        _ => out.push(
            Problem::error(
                codes::TEMPLATE,
                format!(
                    "template is `{}`; this build carries {}",
                    config.template,
                    majors
                        .iter()
                        .map(|m| format!("{name}@{m}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
            .at_file(FILE, line("template"), 0)
            .with("template", config.template.as_str()),
        ),
    }
    if !variants.contains(&config.variant) {
        out.push(
            Problem::error(
                codes::TEMPLATE,
                format!("variant `{:?}` is not built here yet", config.variant).to_lowercase(),
            )
            .at_file(FILE, line("variant"), 0),
        );
    }
    if config.title.trim().is_empty() {
        out.push(Problem::error(codes::EMPTY, "title is empty").at_file(FILE, line("title"), 0));
    }
    if !hex_colour(&config.theme.accent) {
        out.push(
            Problem::error(
                codes::PARSE,
                format!(
                    "theme.accent `{}` is not a colour such as #3b5bdb",
                    config.theme.accent
                ),
            )
            .at_file(FILE, line("accent"), 0),
        );
    }
    for (mode, tokens) in [("light", &config.theme.light), ("dark", &config.theme.dark)] {
        for (token, colour) in tokens {
            if !TOKENS.contains(&token.as_str()) {
                out.push(
                    Problem::error(
                        codes::PARSE,
                        format!(
                            "theme.{mode}.{token} is not a token: use one of {}",
                            TOKENS.join(", ")
                        ),
                    )
                    .at_file(FILE, line(token), 0),
                );
            } else if !hex_colour(colour) {
                out.push(
                    Problem::error(
                        codes::PARSE,
                        format!("theme.{mode}.{token} `{colour}` is not a colour such as #3b5bdb"),
                    )
                    .at_file(FILE, line(token), 0),
                );
            }
        }
    }
    if config.theme.light.contains_key("accent") && config.theme.accent != Theme::default().accent {
        out.push(
            Problem::error(
                codes::PARSE,
                "theme.accent and theme.light.accent are both set: keep one",
            )
            .at_file(FILE, line("accent"), 0),
        );
    }
    for (what, stack) in [
        ("font_family", &config.theme.font_family),
        ("mono_family", &config.theme.mono_family),
    ] {
        if let Some(stack) = stack {
            if !font_stack(stack) {
                out.push(
                    Problem::error(
                        codes::PARSE,
                        format!("theme.{what} `{stack}` is not a font stack such as `Inter, system-ui, sans-serif`"),
                    )
                    .at_file(FILE, line(what), 0),
                );
            }
        }
    }
    for (what, value, ok, example) in [
        (
            "width",
            &config.theme.width,
            is_length as fn(&str) -> bool,
            "1072px",
        ),
        ("text_size", &config.theme.text_size, is_length, "13px"),
        (
            "line_height",
            &config.theme.line_height,
            is_line_height,
            "1.5",
        ),
        ("radius", &config.theme.radius, is_length, "6px"),
        ("radius_small", &config.theme.radius_small, is_length, "3px"),
    ] {
        if let Some(v) = value {
            if !ok(v) {
                out.push(
                    Problem::error(
                        codes::PARSE,
                        format!("theme.{what} `{v}` is not such as `{example}`"),
                    )
                    .at_file(FILE, line(what), 0),
                );
            }
        }
    }
    for (what, path) in config
        .icons
        .iter()
        .flat_map(|i| [("favicon", &i.favicon), ("touch", &i.touch)])
    {
        if let Some(p) = path {
            if !site_path(p) {
                out.push(
                    Problem::error(
                        codes::LINK,
                        format!("icons.{what} `{p}` is not a site path such as /favicon-32.png"),
                    )
                    .at_file(FILE, line(what), 0),
                );
            }
        }
    }
    let links = config
        .nav
        .iter()
        .map(|l| ("nav", l))
        .chain(
            config
                .footer
                .iter()
                .flat_map(|f| f.links.iter().map(|l| ("footer.links", l))),
        )
        .chain(
            config
                .footer
                .iter()
                .flat_map(|f| f.powered_by.iter().map(|l| ("footer.powered_by", l))),
        );
    for (what, l) in links {
        if !safe_link(&l.href) {
            out.push(
                Problem::error(
                    codes::LINK,
                    format!(
                        "{what} `{}` links to `{}`: use a site path, a #fragment, or an http(s) or mailto URL",
                        l.label, l.href
                    ),
                )
                .at_file(FILE, line(&l.href), 0),
            );
        }
    }
    if let Some(credit) = config.footer.as_ref().and_then(|f| f.credit.as_deref()) {
        for (_, link) in crate::markdown::unsafe_links(credit) {
            out.push(
                Problem::error(
                    codes::LINK,
                    format!(
                        "footer.credit links to `{link}`: use a site path, a #fragment, or an http(s) or mailto URL"
                    ),
                )
                .at_file(FILE, line("credit"), 0),
            );
        }
    }
    for m in &config.mark_links {
        if !safe_link(&m.href) {
            out.push(
                Problem::error(
                    codes::LINK,
                    format!(
                        "mark_links `{}`: use a site path, a #fragment, or an http(s) or mailto URL",
                        m.href
                    ),
                )
                .at_file(FILE, line(&m.href), 0),
            );
        }
        if !site_path(&m.image) {
            out.push(
                Problem::error(
                    codes::LINK,
                    format!(
                        "mark_links `{}`: image `{}` is not a site path such as /marks/example.webp",
                        m.href, m.image
                    ),
                )
                .at_file(FILE, line(&m.image), 0),
            );
        }
    }
    if let Some(mark) = &config.theme.site_mark {
        if !site_path(mark) {
            out.push(
                Problem::error(
                    codes::LINK,
                    format!("theme.site_mark `{mark}` is not a site path such as /marks/site.png"),
                )
                .at_file(FILE, line("site_mark"), 0),
            );
        }
    }
    if let Some(f) = &config.footer {
        let feeds = config.collections.values().any(|c| c.feed);
        for (why, key) in footer_problems(f, feeds) {
            out.push(Problem::error(codes::PARSE, why).at_file(FILE, line(key), 0));
        }
    }
    if let Some(a) = &config.analytics {
        if config.variant == Variant::Console {
            out.push(
                Problem::error(
                    codes::ANALYTICS,
                    "analytics is for a public site: the console variant draws no beacon",
                )
                .at_file(FILE, line("[analytics]"), 0),
            );
        }
        match &a.cloudflare {
            None => out.push(
                Problem::error(
                    codes::ANALYTICS,
                    "analytics names no service: set analytics.cloudflare = { token = \"…\" }",
                )
                .at_file(FILE, line("[analytics]"), 0),
            ),
            Some(c) if !is_beacon_token(&c.token) => out.push(
                Problem::error(
                    codes::ANALYTICS,
                    "analytics.cloudflare.token is not a Web Analytics token: 16 to 64 letters and digits",
                )
                .at_file(FILE, line("token"), 0),
            ),
            Some(_) => {}
        }
    }
    if config.theme.backdrop_end.is_some() && config.theme.backdrop == Backdrop::None {
        out.push(
            Problem::error(
                codes::PARSE,
                "theme.backdrop_end needs a backdrop: set theme.backdrop = \"dots\"",
            )
            .at_file(FILE, line("backdrop_end"), 0),
        );
    }
    for (key, c) in &config.collections {
        if !is_slug(key) {
            out.push(
                Problem::error(
                    codes::SLUG,
                    format!("collection `{key}`: name it in lowercase letters, digits and dashes"),
                )
                .at_file(FILE, line(key), 0),
            );
        }
        let folder = c.path.trim_end_matches('/');
        if !folder.starts_with("content/")
            || folder
                .split('/')
                .any(|s| s.is_empty() || s == "." || s == "..")
        {
            out.push(
                Problem::error(
                    codes::PARSE,
                    format!(
                        "collection `{key}`: path `{}` must be a folder under content/",
                        c.path
                    ),
                )
                .at_file(FILE, line(&c.path), 0),
            );
        }
        if let Err(why) = Permalink::parse_why(&c.permalink) {
            out.push(
                Problem::error(
                    codes::PERMALINK,
                    format!("collection `{key}`: permalink `{}` {why}", c.permalink),
                )
                .at_file(FILE, line(&c.permalink), 0),
            );
        }
        match (&c.tag_permalink, c.tag_pages) {
            (Some(t), true) => {
                if let Err(why) = TagPermalink::parse_why(t) {
                    out.push(
                        Problem::error(
                            codes::PERMALINK,
                            format!("collection `{key}`: tag_permalink `{t}` {why}"),
                        )
                        .at_file(FILE, line(t), 0),
                    );
                }
            }
            (None, true) => out.push(
                Problem::error(
                    codes::PERMALINK,
                    format!(
                        "collection `{key}`: tag_pages needs a tag_permalink such as `/blog/tags/:tag/`"
                    ),
                )
                .at_file(FILE, line("tag_pages"), 0),
            ),
            (Some(t), false) => out.push(
                Problem::error(
                    codes::PERMALINK,
                    format!(
                        "collection `{key}`: tag_permalink `{t}` is set without tag_pages = true"
                    ),
                )
                .at_file(FILE, line(t), 0),
            ),
            (None, false) => {}
        }
        for (i, m) in c.meta.iter().enumerate() {
            if !META_ITEMS.contains(&m.as_str()) {
                out.push(
                    Problem::error(
                        codes::PARSE,
                        format!(
                            "collection `{key}`: meta `{m}` is not an item: use {}",
                            META_ITEMS.join(", ")
                        ),
                    )
                    .at_file(FILE, line("meta"), 0),
                );
            } else if c.meta[..i].contains(m) {
                out.push(
                    Problem::error(
                        codes::PARSE,
                        format!("collection `{key}`: meta lists `{m}` twice"),
                    )
                    .at_file(FILE, line("meta"), 0),
                );
            } else if m != "tags" && c.meta_tracks.of(m).is_none_or(str::is_empty) {
                out.push(
                    Problem::error(
                        codes::PARSE,
                        format!(
                            "collection `{key}`: meta `{m}` needs its timeline track: set meta_tracks = {{ {m} = \"<track id>\" }}"
                        ),
                    )
                    .at_file(FILE, line("meta"), 0),
                );
            }
        }
        for (code, why, needle) in meta_problems(key, c) {
            out.push(Problem::error(code, why).at_file(FILE, line(needle), 0));
        }
        for tag in c.tag_access.keys().filter(|t| !is_slug(t)) {
            out.push(
                Problem::error(
                    codes::PARSE,
                    format!(
                        "collection `{key}`: tag_access names `{tag}`, which is not a slug: use lowercase letters, digits and single dashes"
                    ),
                )
                .at_file(FILE, line("tag_access"), 0),
            );
        }
    }
    let mut folders: BTreeMap<&str, &str> = BTreeMap::new();
    for (key, c) in &config.collections {
        if let Some(other) = folders.insert(c.path.trim_end_matches('/'), key) {
            out.push(
                Problem::error(
                    codes::PARSE,
                    format!("collections `{other}` and `{key}` read the same folder"),
                )
                .at_file(FILE, line(&c.path), 0),
            );
        }
    }
    out.into_result(config)
}

/// What is wrong with collection `key`'s `meta_labels` and `meta_pages`: each with its code
/// and the text whose line it is on.
fn meta_problems<'c>(key: &str, c: &'c Collection) -> Vec<(Code, String, &'c str)> {
    let mut out = Vec::new();
    let listed = |item: &str| c.meta.iter().any(|m| m == item);
    for (item, label) in c.meta_labels.set() {
        if !listed(item) {
            out.push((
                codes::PARSE,
                format!("collection `{key}`: meta_labels names `{item}`, which meta does not list"),
                "meta_labels",
            ));
        } else if label.trim().is_empty() {
            out.push((
                codes::PARSE,
                format!("collection `{key}`: meta_labels `{item}` is empty"),
                "meta_labels",
            ));
        }
    }
    if c.meta_pages.tags.is_some() {
        out.push((
            codes::PARSE,
            format!(
                "collection `{key}`: meta_pages names `tags`: a tag's page is set by tag_pages and tag_permalink"
            ),
            "meta_pages",
        ));
    }
    for item in ["place", "name"] {
        let Some(pattern) = c.meta_pages.of(item) else {
            continue;
        };
        if !listed(item) {
            out.push((
                codes::PARSE,
                format!("collection `{key}`: meta_pages names `{item}`, which meta does not list"),
                "meta_pages",
            ));
        } else if let Err(why) = SlugPermalink::parse_why(pattern) {
            out.push((
                codes::PERMALINK,
                format!("collection `{key}`: meta_pages `{item}` `{pattern}` {why}"),
                pattern,
            ));
        }
    }
    out
}

/// What is wrong with the footer's columns, separator and credit label, each with the key whose
/// line it is on. `feeds`: whether any collection has a feed.
fn footer_problems(f: &Footer, feeds: bool) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    let split = f.layout == FooterLayout::Split;
    for (key, set) in [
        ("start", f.start.is_some()),
        ("end", f.end.is_some()),
        ("separator", f.separator.is_some()),
    ] {
        if set && !split {
            out.push((
                format!("footer.{key} needs the split layout: set footer.layout = \"split\""),
                key,
            ));
        }
    }
    if f.separator.as_deref().is_some_and(|s| s.trim().is_empty()) {
        out.push((
            "footer.separator is empty: use a mark such as \"•\"".into(),
            "separator",
        ));
    }
    if split && f.rows() {
        let mut seen: Vec<&str> = Vec::new();
        for (key, chosen, items) in [
            ("start", f.start.is_some(), f.start_items()),
            ("end", f.end.is_some(), f.end_items()),
        ] {
            for item in items {
                if !FOOTER_ITEMS.contains(&item) {
                    out.push((
                        format!(
                            "footer.{key} `{item}` is not an item: use {}",
                            FOOTER_ITEMS.join(", ")
                        ),
                        key,
                    ));
                    continue;
                }
                if seen.contains(&item) {
                    out.push((
                        format!(
                            "footer.{key} lists `{item}` again: an item goes in one column, once"
                        ),
                        key,
                    ));
                    continue;
                }
                seen.push(item);
                // A column left to its default may name what the site does not set (it is
                // then left out, as today); a chosen one may not.
                let missing = match item {
                    "powered" => (f.powered_by.is_none() && f.powered_text.is_none())
                        .then_some("footer.powered_by or footer.powered_text"),
                    "line" => f.text.is_none().then_some("footer.text"),
                    "links" => f.links.is_empty().then_some("footer.links"),
                    "credit" => f.credit.is_none().then_some("footer.credit"),
                    _ => (!feeds).then_some("collection with feed = true"),
                };
                if let (true, Some(what)) = (chosen, missing) {
                    out.push((
                        format!("footer.{key} lists `{item}`, but there is no {what}"),
                        key,
                    ));
                }
            }
        }
    }
    if let Some(short) = &f.credit_short {
        match &f.credit {
            None => out.push((
                "footer.credit_short needs footer.credit, the whole credit it opens".into(),
                "credit_short",
            )),
            Some(c)
                if short.trim().is_empty()
                    || short.contains(['[', ']', '(', ')'])
                    || !c.starts_with(short.as_str())
                    || c.len() == short.len() =>
            {
                out.push((
                    format!(
                        "footer.credit_short `{short}` must be the first words of footer.credit, plain (no link), with more after them"
                    ),
                    "credit_short",
                ));
            }
            Some(_) => {}
        }
    }
    out
}

/// A permalink pattern: `/blog/posts/:slug/`. Segments are literal (lowercase letters,
/// digits, `-`, `_`, `.`) or one of `:slug`, `:year`, `:month`, `:day`; `:slug` appears once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permalink {
    segments: Vec<String>,
}

impl Permalink {
    /// Parses a pattern, or `web.permalink` saying what is wrong with it.
    pub fn parse(s: &str) -> Result<Permalink, Problems> {
        Self::parse_why(s).map_err(|why| {
            Problems::one(
                Problem::error(codes::PERMALINK, format!("permalink `{s}` {why}"))
                    .with("permalink", s),
            )
        })
    }

    fn parse_why(s: &str) -> Result<Permalink, String> {
        let Some(inner) = s.strip_prefix('/').and_then(|r| r.strip_suffix('/')) else {
            return Err("must start and end with /".into());
        };
        let segments: Vec<String> = inner.split('/').map(str::to_owned).collect();
        let mut slugs = 0;
        for seg in &segments {
            match seg.as_str() {
                ":slug" => slugs += 1,
                ":year" | ":month" | ":day" => {}
                t if t.starts_with(':') => {
                    return Err(format!("has `{t}`: use :slug, :year, :month or :day"));
                }
                lit if lit.is_empty()
                    || !lit.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b)
                    }) =>
                {
                    return Err(format!(
                        "has the segment `{lit}`: use lowercase letters, digits, - _ and ."
                    ));
                }
                _ => {}
            }
        }
        if slugs != 1 {
            return Err("must have :slug exactly once".into());
        }
        Ok(Permalink { segments })
    }

    /// Whether it needs a date (`:year`, `:month`, `:day`).
    pub fn dated(&self) -> bool {
        self.segments
            .iter()
            .any(|s| matches!(s.as_str(), ":year" | ":month" | ":day"))
    }

    /// The site path of the entry `slug` dated `date`; `None` when it needs a date and has none.
    pub fn expand(&self, slug: &str, date: Option<&crate::Date>) -> Option<String> {
        let mut out = String::from("/");
        for seg in &self.segments {
            let part = match seg.as_str() {
                ":slug" => slug.to_owned(),
                ":year" => format!("{:04}", date?.ymdhms.0),
                ":month" => format!("{:02}", date?.ymdhms.1),
                ":day" => format!("{:02}", date?.ymdhms.2),
                lit => lit.to_owned(),
            };
            out.push_str(&part);
            out.push('/');
        }
        Some(out)
    }

    /// The literal part before the first token, such as `/blog/posts/`: where the collection's
    /// feeds go. `None` when the pattern starts with a token.
    pub fn prefix(&self) -> Option<String> {
        let lits: Vec<&str> = self
            .segments
            .iter()
            .take_while(|s| !s.starts_with(':'))
            .map(String::as_str)
            .collect();
        (!lits.is_empty()).then(|| format!("/{}/", lits.join("/")))
    }
}

/// A tag page's pattern: `/blog/tags/:tag/`. Segments are literal (lowercase letters, digits,
/// `-`, `_`, `.`) or `:tag`, which appears once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagPermalink {
    segments: Vec<String>,
}

impl TagPermalink {
    /// Parses a pattern, or `web.permalink` saying what is wrong with it.
    pub fn parse(s: &str) -> Result<TagPermalink, Problems> {
        Self::parse_why(s).map_err(|why| {
            Problems::one(
                Problem::error(codes::PERMALINK, format!("tag_permalink `{s}` {why}"))
                    .with("permalink", s),
            )
        })
    }

    fn parse_why(s: &str) -> Result<TagPermalink, String> {
        one_token_segments(s, ":tag").map(|segments| TagPermalink { segments })
    }

    /// The site path of `tag`'s page; `None` when `tag` is not a slug ([`is_slug`]).
    pub fn expand(&self, tag: &str) -> Option<String> {
        expand_token(&self.segments, ":tag", tag)
    }
}

/// A meta value's page pattern (`meta_pages`): `/places/:slug/`. Segments are literal
/// (lowercase letters, digits, `-`, `_`, `.`) or `:slug`, which appears once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlugPermalink {
    segments: Vec<String>,
}

impl SlugPermalink {
    /// Parses a pattern, or `web.permalink` saying what is wrong with it.
    pub fn parse(s: &str) -> Result<SlugPermalink, Problems> {
        Self::parse_why(s).map_err(|why| {
            Problems::one(
                Problem::error(codes::PERMALINK, format!("meta_pages `{s}` {why}"))
                    .with("permalink", s),
            )
        })
    }

    fn parse_why(s: &str) -> Result<SlugPermalink, String> {
        one_token_segments(s, ":slug").map(|segments| SlugPermalink { segments })
    }

    /// The site path of the value whose slug is `slug`; `None` when `slug` is not a slug
    /// ([`is_slug`]).
    pub fn expand(&self, slug: &str) -> Option<String> {
        expand_token(&self.segments, ":slug", slug)
    }
}

/// The segments of a pattern of literal segments (lowercase letters, digits, `-`, `_`, `.`)
/// and `token` once, between a leading and a trailing `/`; or what is wrong with it.
fn one_token_segments(s: &str, token: &str) -> Result<Vec<String>, String> {
    let Some(inner) = s.strip_prefix('/').and_then(|r| r.strip_suffix('/')) else {
        return Err("must start and end with /".into());
    };
    let segments: Vec<String> = inner.split('/').map(str::to_owned).collect();
    let mut found = 0;
    for seg in &segments {
        match seg.as_str() {
            t if t == token => found += 1,
            t if t.starts_with(':') => return Err(format!("has `{t}`: use {token}")),
            lit if lit.is_empty()
                || !lit.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b)
                }) =>
            {
                return Err(format!(
                    "has the segment `{lit}`: use lowercase letters, digits, - _ and ."
                ));
            }
            _ => {}
        }
    }
    if found != 1 {
        return Err(format!("must have {token} exactly once"));
    }
    Ok(segments)
}

/// `segments` with `token` as `value`, as a site path; `None` when `value` is not a slug.
fn expand_token(segments: &[String], token: &str, value: &str) -> Option<String> {
    if !is_slug(value) {
        return None;
    }
    let mut out = String::from("/");
    for seg in segments {
        out.push_str(if seg == token { value } else { seg });
        out.push('/');
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARRIED: (&str, &[u64]) = ("site", &[1]);

    #[test]
    fn parses_a_blog() {
        let c = parse_site(
            "template = \"site@1\"\ntitle = \"Example blog\"\n\n[collections.posts]\npath = \"content/posts\"\npermalink = \"/blog/posts/:slug/\"\nfeed = true\n",
            CARRIED,
            &[Variant::Public],
        )
        .expect("a site");
        assert_eq!(c.collections["posts"].permalink, "/blog/posts/:slug/");
        assert!(c.scripts);
        assert!(c.header);
        assert_eq!(c.theme.accent, "#3b5bdb");
    }

    #[test]
    fn refuses_with_lines() {
        let p = parse_site(
            "template = \"blog@2\"\ntitle = \"\"\nnav = [{ label = \"x\", href = \"javascript:1\" }]\n",
            CARRIED,
            &[Variant::Public],
        )
        .expect_err("problems");
        assert_eq!(p.codes(), ["web.template", "web.empty", "web.link"]);
        let p = parse_site(
            "template = \"site@1\"\ntitle = \"x\"\nnope = 1\n",
            CARRIED,
            &[],
        )
        .expect_err("unknown key");
        assert_eq!(p.codes(), ["web.parse"]);
    }

    #[test]
    fn the_look_is_checked() {
        let p = parse_site(
            "template = \"site@1\"\ntitle = \"x\"\nheader = false\n\n[theme]\nwidth = \"1072px\"\ntext_size = \"13px\"\nline_height = \"1.5\"\nradius = \"6px\"\nradius_small = \"3px\"\ndensity = \"compact\"\n",
            CARRIED,
            &[Variant::Public],
        )
        .expect("a site");
        assert!(!p.header);
        assert_eq!(p.theme.density, Density::Compact);
        let p = parse_site(
            "template = \"site@1\"\ntitle = \"x\"\n\n[theme]\nwidth = \"calc(100% - 1px)\"\ntext_size = \"13\"\nline_height = \"9\"\nradius = \"1.px\"\n",
            CARRIED,
            &[Variant::Public],
        )
        .expect_err("refused");
        assert_eq!(p.codes(), ["web.parse"; 4]);
        assert!(is_length("4.5rem") && is_length("0px") && !is_length("px") && !is_length("1e3px"));
    }

    #[test]
    fn links_marks_and_the_backdrop() {
        let text = "template = \"site@1\"\ntitle = \"x\"\n\n[[mark_links]]\nhref = \"https://brand.example.test\"\nimage = \"/marks/brand.webp\"\n\n[theme]\nexternal_arrow = true\nbackdrop = \"dots\"\nbackdrop_end = \"posts\"\n\n[footer]\ntext = \"Person A\"\ncredit = \"Icons by [Example](https://icons.example.test)\"\npowered_by = { label = \"Powered by Brand\", href = \"https://brand.example.test\" }\n";
        let c = parse_site(text, CARRIED, &[Variant::Public]).expect("a site");
        assert!(c.theme.external_arrow);
        assert_eq!(c.theme.backdrop, Backdrop::Dots);
        assert_eq!(c.theme.backdrop_end.as_deref(), Some("posts"));
        assert_eq!(c.mark_links[0].image, "/marks/brand.webp");
        let f = c.footer.as_ref().expect("a footer");
        assert_eq!(
            f.powered_by.as_ref().map(|l| l.href.as_str()),
            Some("https://brand.example.test")
        );
        // It round-trips, and a site without the new keys writes none of them.
        let again: SiteConfig = toml::from_str(&toml::to_string(&c).expect("TOML")).expect("back");
        assert_eq!(again, c);
        let plain = parse_site(
            "template = \"site@1\"\ntitle = \"x\"\n",
            CARRIED,
            &[Variant::Public],
        )
        .expect("a site");
        let written = toml::to_string(&plain).expect("TOML");
        for key in [
            "mark_links",
            "external_arrow",
            "backdrop",
            "credit",
            "powered_by",
        ] {
            assert!(!written.contains(key), "{written}");
        }
    }

    #[test]
    fn the_article_the_site_name_and_the_split_footer() {
        let text = "template = \"site@1\"\ntitle = \"x\"\n\n[theme]\narticle = \"centred\"\nsite_name = \"link\"\n\n[footer]\nlayout = \"split\"\npowered_text = \"Powered by\"\n";
        let c = parse_site(text, CARRIED, &[Variant::Public]).expect("a site");
        assert_eq!(c.theme.article, ArticleAlign::Centred);
        assert_eq!(c.theme.site_name, SiteName::Link);
        let f = c.footer.as_ref().expect("a footer");
        assert_eq!(f.layout, FooterLayout::Split);
        assert_eq!(f.powered_text.as_deref(), Some("Powered by"));
        let again: SiteConfig = toml::from_str(&toml::to_string(&c).expect("TOML")).expect("back");
        assert_eq!(again, c);
        // The defaults are today's look, and are not written.
        let plain = parse_site(
            "template = \"site@1\"\ntitle = \"x\"\n\n[footer]\ntext = \"y\"\n",
            CARRIED,
            &[Variant::Public],
        )
        .expect("a site");
        assert_eq!(plain.theme.article, ArticleAlign::Left);
        assert_eq!(plain.theme.site_name, SiteName::Plain);
        assert_eq!(
            plain.footer.as_ref().map(|f| f.layout),
            Some(FooterLayout::Stacked)
        );
        let written = toml::to_string(&plain).expect("TOML");
        for key in ["article", "site_name", "layout", "powered_text"] {
            assert!(!written.contains(key), "{written}");
        }
        // Unknown values are refused.
        let p = parse_site(
            "template = \"site@1\"\ntitle = \"x\"\n\n[theme]\narticle = \"middle\"\n",
            CARRIED,
            &[Variant::Public],
        )
        .expect_err("refused");
        assert_eq!(p.codes(), ["web.parse"]);
    }

    const ROWS_HEAD: &str = "template = \"site@1\"\ntitle = \"x\"\n\n[theme]\nsite_mark = \"/marks/site.png\"\n\n[footer]\nlayout = \"split\"\ntext = \"© Person A\"\npowered_text = \"Powered by\"\npowered_by = { label = \"Brand\", href = \"https://brand.example.test\" }\ncredit = \"Icons by [Example](https://icons.example.test)\"\n";
    const ROWS_FEED: &str = "\n[collections.posts]\npath = \"content/posts\"\npermalink = \"/posts/:slug/\"\nfeed = true\n";

    #[test]
    fn the_split_footer_takes_rows_a_separator_and_a_short_credit() {
        let text = format!(
            "{ROWS_HEAD}start = [\"line\", \"feeds\"]\nend = [\"powered\", \"credit\"]\nseparator = \"•\"\ncredit_short = \"Icons\"\nstyle = \"swap\"\nalternate = \"© Person A (Person B)\"\n{ROWS_FEED}"
        );
        let c = parse_site(&text, CARRIED, &[Variant::Public]).expect("a site");
        assert_eq!(c.theme.site_mark.as_deref(), Some("/marks/site.png"));
        let f = c.footer.as_ref().expect("a footer");
        assert!(f.rows() && f.needs_extra_css());
        assert_eq!(f.start_items(), ["line", "feeds"]);
        assert_eq!(f.end_items(), ["powered", "credit"]);
        assert_eq!(f.separator.as_deref(), Some("•"));
        assert_eq!(f.credit_short.as_deref(), Some("Icons"));
        let again: SiteConfig = toml::from_str(&toml::to_string(&c).expect("TOML")).expect("back");
        assert_eq!(again, c);
        // Unset, the columns are today's and nothing new is written.
        let plain = parse_site(ROWS_HEAD, CARRIED, &[Variant::Public]).expect("a site");
        let f = plain.footer.as_ref().expect("a footer");
        assert!(!f.rows() && !f.needs_extra_css());
        assert_eq!(f.start_items(), ["feeds", "line"]);
        assert_eq!(f.end_items(), ["powered", "links", "credit"]);
        let written = toml::to_string(&plain).expect("TOML");
        for key in ["start", "end", "separator", "credit_short"] {
            assert!(!written.contains(&format!("{key} =")), "{written}");
        }
        // Only `end` chosen: the start column keeps its default.
        let end_only = parse_site(
            &format!("{ROWS_HEAD}end = [\"credit\", \"powered\"]\n"),
            CARRIED,
            &[Variant::Public],
        )
        .expect("a site");
        assert!(end_only.footer.as_ref().is_some_and(Footer::rows));
    }

    #[test]
    fn bad_footer_rows_and_marks_are_refused() {
        for (bad, why) in [
            (
                "start = [\"line\", \"weather\"]\n",
                "footer.start `weather` is not an item: use powered, line, feeds, links, credit",
            ),
            (
                "start = [\"line\", \"line\"]\n",
                "footer.start lists `line` again",
            ),
            (
                "start = [\"line\", \"credit\"]\n",
                "footer.end lists `credit` again",
            ),
            (
                "end = [\"links\"]\n",
                "footer.end lists `links`, but there is no footer.links",
            ),
            (
                "start = [\"feeds\"]\n",
                "footer.start lists `feeds`, but there is no collection with feed = true",
            ),
            ("separator = \" \"\n", "footer.separator is empty"),
            (
                "credit_short = \"Logos\"\n",
                "footer.credit_short `Logos` must be the first words of footer.credit",
            ),
            ("credit_short = \"Icons by [Example\"\n", "plain (no link)"),
        ] {
            let p = parse_site(&format!("{ROWS_HEAD}{bad}"), CARRIED, &[Variant::Public])
                .expect_err("refused");
            assert_eq!(p.codes(), ["web.parse"], "{bad}");
            let m = &p.iter().next().expect("one").message;
            assert!(m.contains(why), "{m}");
            assert!(p.iter().next().is_some_and(|p| p.at.is_some()));
        }
        let p = parse_site(
            "template = \"site@1\"\ntitle = \"x\"\n\n[footer]\ntext = \"y\"\nstart = [\"line\"]\nseparator = \"•\"\ncredit_short = \"y\"\n",
            CARRIED,
            &[Variant::Public],
        )
        .expect_err("refused");
        let text = p.to_string();
        assert!(
            text.contains("footer.start needs the split layout")
                && text.contains("footer.separator needs the split layout")
                && text.contains("footer.credit_short needs footer.credit"),
            "{text}"
        );
        let p = parse_site(
            "template = \"site@1\"\ntitle = \"x\"\n\n[theme]\nsite_mark = \"marks/site.png\"\n",
            CARRIED,
            &[Variant::Public],
        )
        .expect_err("refused");
        assert_eq!(p.codes(), ["web.link"]);
        assert!(
            p.to_string()
                .contains("theme.site_mark `marks/site.png` is not a site path")
        );
    }

    #[test]
    fn bad_marks_credits_and_backdrops_are_refused() {
        let p = parse_site(
            "template = \"site@1\"\ntitle = \"x\"\n\n[[mark_links]]\nhref = \"javascript:1\"\nimage = \"marks/brand.webp\"\n\n[theme]\nbackdrop_end = \"posts\"\n\n[footer]\ncredit = \"[x](javascript:2)\"\npowered_by = { label = \"y\", href = \"data:z\" }\n",
            CARRIED,
            &[Variant::Public],
        )
        .expect_err("refused");
        assert_eq!(
            p.codes(),
            ["web.link", "web.link", "web.link", "web.link", "web.parse"],
            "{p}"
        );
        let text = p.to_string();
        assert!(
            text.contains("footer.powered_by `y` links to `data:z`"),
            "{text}"
        );
        assert!(
            text.contains("footer.credit links to `javascript:2`"),
            "{text}"
        );
        assert!(
            text.contains("mark_links `javascript:1`: use a site path"),
            "{text}"
        );
        assert!(
            text.contains("image `marks/brand.webp` is not a site path"),
            "{text}"
        );
        assert!(
            text.contains("theme.backdrop_end needs a backdrop"),
            "{text}"
        );
        let p = parse_site(
            "template = \"site@1\"\ntitle = \"x\"\n\n[theme]\nbackdrop = \"stripes\"\n",
            CARRIED,
            &[Variant::Public],
        )
        .expect_err("refused");
        assert_eq!(p.codes(), ["web.parse"]);
    }

    #[test]
    fn analytics_is_checked() {
        let site = |extra: &str, variants: &[Variant]| {
            parse_site(
                &format!("template = \"site@1\"\ntitle = \"x\"\n{extra}"),
                CARRIED,
                variants,
            )
        };
        let public = [Variant::Public];
        let c = site(
            "\n[analytics]\ncloudflare = { token = \"0123456789abcdefABCDEF0123456789\" }\n",
            &public,
        )
        .expect("a good token");
        assert_eq!(
            c.cloudflare().map(Cloudflare::tag).as_deref(),
            Some(
                "<script defer src=\"https://static.cloudflareinsights.com/beacon.min.js\" data-cf-beacon='{\"token\": \"0123456789abcdefABCDEF0123456789\"}'></script>\n"
            )
        );
        let origins = c.outside_origins();
        assert_eq!(origins.script, [CLOUDFLARE_SCRIPT_ORIGIN]);
        assert_eq!(origins.connect, [CLOUDFLARE_CONNECT_ORIGIN]);
        // Without `[analytics]`: nothing from outside, and nothing serialised.
        let plain = site("", &public).expect("plain");
        assert!(plain.outside_origins().is_empty());
        assert!(
            !serde_json::to_string(&plain)
                .expect("json")
                .contains("analytics")
        );
        for (extra, why) in [
            (
                "\n[analytics]\ncloudflare = { token = \"short\" }\n",
                "not a Web Analytics token",
            ),
            (
                "\n[analytics]\ncloudflare = { token = \"0123456789abcdef'><script>\" }\n",
                "not a Web Analytics token",
            ),
            ("\n[analytics]\n", "names no service"),
        ] {
            let p = site(extra, &public).expect_err(extra);
            assert_eq!(p.codes(), ["web.analytics"], "{p}");
            assert!(p.to_string().contains(why), "{p}");
        }
        let p = site(
            "variant = \"console\"\n[analytics]\ncloudflare = { token = \"0123456789abcdef\" }\n",
            &[Variant::Public, Variant::Console],
        )
        .expect_err("the console");
        assert_eq!(p.codes(), ["web.analytics"], "{p}");
        let p =
            site("\n[analytics]\ngoogle = { id = \"x\" }\n", &public).expect_err("unknown service");
        assert_eq!(p.codes(), ["web.parse"], "{p}");
    }

    #[test]
    fn permalinks() {
        let p = Permalink::parse("/:year/:slug/").expect("ok");
        let d = crate::Date::parse("2025-03-04").expect("date");
        assert_eq!(p.expand("hi", Some(&d)).as_deref(), Some("/2025/hi/"));
        assert_eq!(p.expand("hi", None), None);
        assert_eq!(p.prefix(), None);
        let b = Permalink::parse("/blog/posts/:slug/").expect("ok");
        assert_eq!(b.prefix().as_deref(), Some("/blog/posts/"));
        assert!(Permalink::parse("/blog/").is_err());
        assert!(Permalink::parse("blog/:slug/").is_err());
        assert!(Permalink::parse("/:slug/:id/").is_err());
    }

    #[test]
    fn tag_permalinks() {
        let t = TagPermalink::parse("/blog/tags/:tag/").expect("ok");
        assert_eq!(
            t.expand("field-notes").as_deref(),
            Some("/blog/tags/field-notes/")
        );
        assert_eq!(t.expand("Not A Slug"), None);
        assert!(TagPermalink::parse("/blog/tags/").is_err());
        assert!(TagPermalink::parse("/:tag/:tag/").is_err());
        assert!(TagPermalink::parse("/:slug/").is_err());
        assert!(TagPermalink::parse("blog/:tag").is_err());
    }

    #[test]
    fn tag_access_and_public_view_are_checked() {
        let head = "template = \"site@1\"\ntitle = \"x\"\n\n[collections.posts]\npath = \"content/posts\"\npermalink = \"/blog/posts/:slug/\"\n";
        let plain = parse_site(head, CARRIED, &[Variant::Public]).expect("a site");
        let c = &plain.collections["posts"];
        assert!(c.tag_access.is_empty() && c.public_view == PublicView::Omit);
        // Unset, nothing new is written back.
        let back = toml::to_string(&plain).expect("written");
        assert!(
            !back.contains("tag_access") && !back.contains("public_view"),
            "{back}"
        );
        let set = parse_site(
            &format!(
                "{head}public_view = \"redact\"\n\n[collections.posts.tag_access]\nfoobar = \"private\"\nopen-notes = \"public\"\n"
            ),
            CARRIED,
            &[Variant::Public],
        )
        .expect("a site");
        let c = &set.collections["posts"];
        assert_eq!(c.public_view, PublicView::Redact);
        assert_eq!(c.tag_access["foobar"], Access::Private);
        assert!(!c.tag_access["open-notes"].is_private());
        for bad in [
            "public_view = \"blur\"\n",
            "\n[collections.posts.tag_access]\nfoobar = \"members\"\n",
            "\n[collections.posts.tag_access]\n\"Foo Bar\" = \"private\"\n",
        ] {
            let p =
                parse_site(&format!("{head}{bad}"), CARRIED, &[Variant::Public]).expect_err(bad);
            assert_eq!(p.codes(), ["web.parse"], "{bad}");
        }
    }

    #[test]
    fn tag_pages_are_checked() {
        let head = "template = \"site@1\"\ntitle = \"x\"\n\n[collections.posts]\npath = \"content/posts\"\npermalink = \"/blog/posts/:slug/\"\n";
        let ok = parse_site(
            &format!("{head}tag_pages = true\ntag_permalink = \"/blog/tags/:tag/\"\n"),
            CARRIED,
            &[Variant::Public],
        )
        .expect("a site");
        assert!(ok.collections["posts"].tag_pages);
        for bad in [
            "tag_pages = true\n",
            "tag_permalink = \"/blog/tags/:tag/\"\n",
            "tag_pages = true\ntag_permalink = \"/blog/tags/\"\n",
        ] {
            let p = parse_site(&format!("{head}{bad}"), CARRIED, &[Variant::Public])
                .expect_err("refused");
            assert_eq!(p.codes(), ["web.permalink"], "{bad}");
        }
        let plain = parse_site(head, CARRIED, &[Variant::Public]).expect("a site");
        assert!(!plain.collections["posts"].tag_pages);
        assert!(plain.collections["posts"].tag_permalink.is_none());
    }

    #[test]
    fn meta_is_checked() {
        let head = "template = \"site@1\"\ntitle = \"x\"\n\n[collections.posts]\npath = \"content/posts\"\npermalink = \"/blog/posts/:slug/\"\n";
        let ok = parse_site(
            &format!(
                "{head}meta = [\"tags\", \"place\", \"name\"]\nmeta_tracks = {{ place = \"places\", name = \"names\" }}\n"
            ),
            CARRIED,
            &[Variant::Public],
        )
        .expect("a site");
        let c = &ok.collections["posts"];
        assert_eq!(c.meta, ["tags", "place", "name"]);
        assert_eq!(c.meta_tracks.of("place"), Some("places"));
        assert_eq!(c.meta_tracks.of("name"), Some("names"));
        let plain = parse_site(head, CARRIED, &[Variant::Public]).expect("a site");
        assert!(plain.collections["posts"].meta.is_empty());
        for (bad, why) in [
            ("meta = [\"weather\"]\n", "meta `weather` is not an item"),
            ("meta = [\"tags\", \"tags\"]\n", "meta lists `tags` twice"),
            (
                "meta = [\"place\"]\n",
                "meta `place` needs its timeline track",
            ),
            (
                "meta = [\"name\"]\nmeta_tracks = { place = \"places\" }\n",
                "meta `name` needs its timeline track",
            ),
        ] {
            let p = parse_site(&format!("{head}{bad}"), CARRIED, &[Variant::Public])
                .expect_err("refused");
            assert_eq!(p.codes(), ["web.parse"], "{bad}");
            let m = &p.iter().next().expect("one").message;
            assert!(m.contains("collection `posts`") && m.contains(why), "{m}");
        }
        let p = parse_site(
            &format!("{head}meta_tracks = {{ weather = \"w\" }}\n"),
            CARRIED,
            &[Variant::Public],
        )
        .expect_err("refused");
        assert_eq!(p.codes(), ["web.parse"]);
    }

    #[test]
    fn meta_layout_labels_and_pages() {
        let head = "template = \"site@1\"\ntitle = \"x\"\n\n[collections.posts]\npath = \"content/posts\"\npermalink = \"/blog/posts/:slug/\"\nmeta = [\"tags\", \"place\", \"name\"]\nmeta_tracks = { place = \"places\", name = \"names\" }\n";
        let plain = parse_site(head, CARRIED, &[Variant::Public]).expect("a site");
        let c = &plain.collections["posts"];
        assert_eq!(c.meta_layout, MetaLayout::Row);
        assert_eq!(
            META_ITEMS.map(|m| c.meta_labels.of(m)),
            ["Category", "Place", "Name"]
        );
        assert_eq!(c.meta_pages.path("place", "example-city"), None);
        let written = toml::to_string(&plain).expect("TOML");
        assert!(!written.contains("meta_layout") && !written.contains("meta_labels"));
        assert!(!written.contains("meta_pages"), "{written}");

        let ok = parse_site(
            &format!(
                "{head}meta_layout = \"stacked\"\nmeta_labels = {{ tags = \"Topics\", place = \"Published from\", name = \"Published as\" }}\nmeta_pages = {{ place = \"/places/:slug/\", name = \"/names/:slug/\" }}\n"
            ),
            CARRIED,
            &[Variant::Public],
        )
        .expect("a site");
        let c = &ok.collections["posts"];
        assert_eq!(c.meta_layout, MetaLayout::Stacked);
        assert_eq!(
            META_ITEMS.map(|m| c.meta_labels.of(m)),
            ["Topics", "Published from", "Published as"]
        );
        assert_eq!(
            c.meta_pages.path("place", "example-city").as_deref(),
            Some("/places/example-city/")
        );
        assert_eq!(
            c.meta_pages.path("name", "person-a").as_deref(),
            Some("/names/person-a/")
        );
        assert_eq!(c.meta_pages.path("name", "Person A"), None);
        assert_eq!(c.meta_pages.path("tags", "x"), None);
        let again: SiteConfig = toml::from_str(&toml::to_string(&ok).expect("TOML")).expect("back");
        assert_eq!(again, ok);
        // One label alone keeps the others' defaults.
        let one = parse_site(
            &format!("{head}meta_labels = {{ place = \"From\" }}\n"),
            CARRIED,
            &[Variant::Public],
        )
        .expect("a site");
        assert_eq!(
            META_ITEMS.map(|m| one.collections["posts"].meta_labels.of(m)),
            ["Category", "From", "Name"]
        );

        let only_tags = "template = \"site@1\"\ntitle = \"x\"\n\n[collections.posts]\npath = \"content/posts\"\npermalink = \"/blog/posts/:slug/\"\nmeta = [\"tags\"]\n";
        for (base, bad, code, why, at) in [
            (
                head,
                "meta_layout = \"grid\"\n",
                "web.parse",
                "unknown variant `grid`",
                9,
            ),
            (
                head,
                "meta_labels = { weather = \"W\" }\n",
                "web.parse",
                "unknown field `weather`",
                9,
            ),
            (
                only_tags,
                "meta_labels = { place = \"From\" }\n",
                "web.parse",
                "meta_labels names `place`, which meta does not list",
                8,
            ),
            (
                head,
                "meta_labels = { name = \" \" }\n",
                "web.parse",
                "meta_labels `name` is empty",
                9,
            ),
            (
                head,
                "meta_pages = { tags = \"/t/:slug/\" }\n",
                "web.parse",
                "meta_pages names `tags`: a tag's page is set by tag_pages and tag_permalink",
                9,
            ),
            (
                only_tags,
                "meta_pages = { name = \"/names/:slug/\" }\n",
                "web.parse",
                "meta_pages names `name`, which meta does not list",
                8,
            ),
            (
                head,
                "meta_pages = { weather = \"/w/:slug/\" }\n",
                "web.parse",
                "unknown field `weather`",
                9,
            ),
            (
                head,
                "meta_pages = { place = \"/places/\" }\n",
                "web.permalink",
                "meta_pages `place` `/places/` must have :slug exactly once",
                9,
            ),
            (
                head,
                "meta_pages = { place = \"/places/:tag/\" }\n",
                "web.permalink",
                "has `:tag`: use :slug",
                9,
            ),
            (
                head,
                "meta_pages = { name = \"names/:slug\" }\n",
                "web.permalink",
                "must start and end with /",
                9,
            ),
            (
                head,
                "meta_pages = { name = \"/Names/:slug/\" }\n",
                "web.permalink",
                "has the segment `Names`",
                9,
            ),
            (
                head,
                "meta_pages = { name = \"https://example.test/:slug/\" }\n",
                "web.permalink",
                "must start and end with /",
                9,
            ),
        ] {
            let p = parse_site(&format!("{base}{bad}"), CARRIED, &[Variant::Public])
                .expect_err("refused");
            assert_eq!(p.codes(), [code], "{bad}");
            let problem = p.iter().next().expect("one");
            assert!(problem.message.contains(why), "{}", problem.message);
            assert_eq!(
                problem.at.as_ref().map(ToString::to_string),
                Some(format!("{FILE}:{at}")),
                "{bad}"
            );
        }
    }

    #[test]
    fn slug_permalinks() {
        let s = SlugPermalink::parse("/places/:slug/").expect("ok");
        assert_eq!(
            s.expand("example-city").as_deref(),
            Some("/places/example-city/")
        );
        assert_eq!(s.expand("Example City"), None);
        assert!(SlugPermalink::parse("/places/").is_err());
        assert!(SlugPermalink::parse("/:slug/:slug/").is_err());
        assert!(SlugPermalink::parse("/:tag/").is_err());
        assert!(SlugPermalink::parse("//:slug/").is_err());
    }
}
