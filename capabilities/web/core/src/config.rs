//! `.pigeon/site.toml`: the template a site pins, its variant, its name and look, its nav and
//! footer, whether its blocks may run scripts, and its collections (design.md, "How a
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

use pigeon_kit::{Problem, Problems};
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
pub const TOKENS: [&str; 22] = [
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
];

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
    /// A second wording the line shows instead when pressed (with scripts); static otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternate: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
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
    /// Whether blocks with a script (the timeline's switches) may use it.
    /// A site that shares the console's origin sets `false`: every block renders its static
    /// fallback.
    #[serde(default = "yes")]
    pub scripts: bool,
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
    for (what, path) in config
        .icons
        .iter()
        .flat_map(|i| [("favicon", &i.favicon), ("touch", &i.touch)])
    {
        if let Some(p) = path {
            if !p.starts_with('/') || p.starts_with("//") || !safe_link(p) {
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
    let links = config.nav.iter().map(|l| ("nav", l)).chain(
        config
            .footer
            .iter()
            .flat_map(|f| f.links.iter().map(|l| ("footer.links", l))),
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
}
