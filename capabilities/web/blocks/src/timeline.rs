//! The `timeline` block: dated events, spans and groups of spans on one spine, in tracks: its
//! file format `content/timeline.toml`, its checks, its date rules and its redactions, a block
//! any page can hold.
//!
//! Dates are strings, `"YYYY"`, `"YYYY-MM"` or `"YYYY-MM-DD"`, keeping the precision written. A
//! span's `to` is when the next thing began (exclusive); a span with no `to` is ongoing.
//!
//! The page reads in order with no script: the newest first, each item with its track's colour
//! class. With scripts, the key's switches show and hide tracks (`TIMELINE_JS`); without, the
//! key is a static legend and every track that is not `off` is shown.
//!
//! A `redact` text is never written: it is drawn as a bar, with "redacted" for screen readers.
//! `redacted_width` (on a span or group: 1 to 40) sets that bar's width in characters (`ch`);
//! set alone, without `redact`, the item draws a bar of that width, a space, then its `label`.
//! So a file can hold only the part of a label that may be shown (`label = "Name B"`,
//! `redacted_width = 6`) and leave the hidden text out of the repository altogether.
//!
//! For the chart ([`crate::timeline_chart`], the block's `style = "chart"`), a span (also a
//! group's span) may take `country` (ISO 3166-1 alpha-2, in capitals, with an image in the
//! top-level `[flags]` table: `AA = "/flags/aa.png"`, a site path under `static/`), `area` (spans
//! of one area, back to back, draw as one band named after it) and `prominent` (its band names
//! itself beside its flag when both fit). A `groups` track may take `lane = "merged"`: its
//! groups' spans are drawn over their group on one row, the group named in the gaps.

use std::collections::BTreeMap;

use pigeon_kit::{Problem, Problems};
use pigeon_web::Access;
use pigeon_web::config::is_slug;
use pigeon_web::html::{esc, href, safe_link};
use pigeon_web::markdown::{line_of, slugify};
use serde::{Deserialize, Serialize};

use toml::Spanned;

use crate::codes;

/// A date as written: a year, and maybe a month, and maybe a day.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct When {
    pub year: u16,
    pub month: Option<u8>,
    pub day: Option<u8>,
}

pub(crate) const SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn short(m: u8) -> &'static str {
    SHORT
        .get(usize::from(m).wrapping_sub(1))
        .copied()
        .unwrap_or("?")
}

impl When {
    /// Parses `YYYY`, `YYYY-MM` or `YYYY-MM-DD`, with only days the month has.
    pub fn parse(s: &str) -> Option<When> {
        let parts: Vec<&str> = s.split('-').collect();
        let num = |p: &str, len: usize| {
            (p.len() == len && p.bytes().all(|b| b.is_ascii_digit()))
                .then(|| p.parse::<u16>().ok())
                .flatten()
        };
        if parts.is_empty() || parts.len() > 3 {
            return None;
        }
        let year = num(parts[0], 4).filter(|y| *y >= 1)?;
        let month = match parts.get(1) {
            Some(p) => Some(
                u8::try_from(num(p, 2)?)
                    .ok()
                    .filter(|m| (1..=12).contains(m))?,
            ),
            None => None,
        };
        let day = match parts.get(2) {
            Some(p) => Some(u8::try_from(num(p, 2)?).ok()?),
            None => None,
        };
        if let (Some(m), Some(d)) = (month, day) {
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            let days = match m {
                2 if leap => 29,
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            if d < 1 || d > days {
                return None;
            }
        }
        Some(When { year, month, day })
    }

    /// An order key: a year alone is its 1 January, a month its first day.
    pub fn key(self) -> i64 {
        (i64::from(self.year) * 12 + i64::from(self.month.unwrap_or(1)) - 1) * 31
            + i64::from(self.day.unwrap_or(1))
            - 1
    }

    /// As written (`2019-03`), or only the year when `hide_month`.
    pub fn iso(self, hide_month: bool) -> String {
        match (self.month, self.day) {
            (Some(m), Some(d)) if !hide_month => format!("{:04}-{m:02}-{d:02}", self.year),
            (Some(m), None) if !hide_month => format!("{:04}-{m:02}", self.year),
            _ => format!("{:04}", self.year),
        }
    }

    /// For people: `14 Mar 2019`, `Mar 2019` or `2019`.
    pub fn text(self, hide_month: bool) -> String {
        match (self.month, self.day) {
            (Some(m), Some(d)) if !hide_month => format!("{d} {} {}", short(m), self.year),
            (Some(m), _) if !hide_month => format!("{} {}", short(m), self.year),
            _ => self.year.to_string(),
        }
    }
}

/// The colour roles a track may take.
pub const COLOURS: [&str; 6] = ["accent", "orange", "green", "blue", "pink", "grey"];

fn is_false(b: &bool) -> bool {
    !*b
}

/// One item on the spine.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// The track's id and colour.
    pub track: String,
    pub colour: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sublabel: Option<String>,
    /// For an event, its date; for a span, its start (none: from the start of time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<When>,
    /// For a span, its end (exclusive); none: ongoing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<When>,
    /// Whether it is a span (`from`–`to`) or an event (`from` alone).
    #[serde(default)]
    pub span: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
    #[serde(default)]
    pub hide_month: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redact: Option<String>,
    /// A group's spans, inside it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Item>,
    /// The width of the redaction bar, in characters; without `redact`, a bar of this width is
    /// drawn before the label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redacted_width: Option<u8>,
    /// A span's country (ISO 3166-1 alpha-2, in capitals), for its flag in the chart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    /// A span's area: back-to-back spans of one area are one band in the chart, named after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<String>,
    /// Whether the chart names the span's band beside its flag (when both fit).
    #[serde(default, skip_serializing_if = "is_false")]
    pub prominent: bool,
    /// A span's or group's slug, as the file set it; without one, [`slug`] makes it from the
    /// label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    /// `access = "private"` on it, its group or its track: only a private page shows it
    /// ([`public_view`]).
    #[serde(default, skip_serializing_if = "is_false")]
    pub private: bool,
}

/// A track, for the key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub label: String,
    pub colour: String,
    /// `fixed`, `on` or `off`.
    pub toggle: String,
    /// `events`, `spans` or `groups`, as the file wrote it (none: a collection's events).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// `merged` (a `groups` track): its groups and their spans on one row of the chart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<String>,
    /// What a group is called in a child's hover card (`{group_label}: {group}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_label: Option<String>,
    /// `access = "private"`: the track and every item on it are only on private pages.
    #[serde(default, skip_serializing_if = "is_false")]
    pub private: bool,
}

/// A whole timeline: its tracks and every item.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    pub tracks: Vec<Track>,
    pub items: Vec<Item>,
    /// Each country's flag: a site path of an image (`/flags/aa.png`), by country code.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub flags: BTreeMap<String, String>,
    /// The `redact` texts of items [`public_view`] took out, with their bars' widths: still
    /// drawn as bars wherever another label holds them, never written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withheld: Vec<(String, Option<u8>)>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[serde(default)]
    flags: Option<Spanned<BTreeMap<String, String>>>,
    #[serde(default)]
    track: Vec<Spanned<RawTrack>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTrack {
    id: String,
    label: String,
    kind: String,
    colour: String,
    #[serde(default)]
    toggle: Option<String>,
    #[serde(default)]
    inside: Option<String>,
    #[serde(default)]
    group_label: Option<String>,
    #[serde(default)]
    child_label: Option<String>,
    #[serde(default)]
    lane: Option<String>,
    #[serde(default)]
    access: Option<Access>,
    #[serde(default)]
    event: Vec<Spanned<RawEvent>>,
    #[serde(default)]
    span: Vec<Spanned<RawSpan>>,
    #[serde(default)]
    group: Vec<Spanned<RawGroup>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEvent {
    title: String,
    date: String,
    #[serde(default)]
    href: Option<String>,
    #[serde(default)]
    hide_month: bool,
    #[serde(default)]
    redact: Option<String>,
    #[serde(default)]
    access: Option<Access>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSpan {
    label: String,
    #[serde(default)]
    sublabel: Option<String>,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    hide_month: bool,
    #[serde(default)]
    redact: Option<String>,
    #[serde(default)]
    redacted_width: Option<toml::Value>,
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    area: Option<String>,
    #[serde(default)]
    prominent: bool,
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    access: Option<Access>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGroup {
    label: String,
    #[serde(default)]
    sublabel: Option<String>,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    hide_month: bool,
    #[serde(default)]
    redact: Option<String>,
    #[serde(default)]
    gap_label: Option<String>,
    #[serde(default)]
    redacted_width: Option<toml::Value>,
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    access: Option<Access>,
    #[serde(default)]
    span: Vec<Spanned<RawSpan>>,
}

/// Parses a timeline file (`timeline@1`'s format) and checks it: the timeline, or every problem,
/// each at `file` and its line (`web.blocks.timeline`).
pub fn parse(file: &str, text: &str) -> Result<Timeline, Problems> {
    parse_at(file, text).map(|(t, _)| t)
}

/// [`parse`], with where each item is in `text` (a byte offset), in [`all_items`]' order.
fn parse_at(file: &str, text: &str) -> Result<(Timeline, Vec<usize>), Problems> {
    let raw: RawFile = toml::from_str(text).map_err(|e| {
        Problems::one(
            Problem::error(
                codes::TIMELINE,
                format!("{file} does not parse: {}", e.message().trim()),
            )
            .at_file(file, e.span().map_or(0, |s| line_of(text, s.start)), 0),
        )
    })?;
    let mut out = Problems::new();
    let mut push = |at: usize, message: String| {
        out.push(Problem::error(codes::TIMELINE, message).at_file(file, line_of(text, at), 0));
    };
    let mut timeline = Timeline::default();
    // Where each item is in the file, in [`all_items`]' order.
    let mut ats: Vec<usize> = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    if let Some(flags) = &raw.flags {
        let at = flags.span().start;
        for (code, path) in flags.get_ref() {
            if !is_country(code) {
                push(
                    at,
                    format!(
                        "[flags]: `{code}` is not a country code: write two capital letters (ISO 3166-1 alpha-2)"
                    ),
                );
            }
            if !is_site_path(path) {
                push(
                    at,
                    format!(
                        "[flags] `{code}`: `{path}` is not a site path: write the image's path under static/, such as `/flags/aa.png`"
                    ),
                );
            }
        }
        timeline.flags = flags.get_ref().clone();
    }
    let flags = timeline.flags.clone();
    for raw in &raw.track {
        let at = raw.span().start;
        let t = raw.get_ref();
        if !ids.insert(t.id.clone()) {
            push(at, format!("track `{}` is listed twice", t.id));
        }
        if !COLOURS.contains(&t.colour.as_str()) {
            push(
                at,
                format!(
                    "track `{}`: colour `{}` is not a role: use {}",
                    t.id,
                    t.colour,
                    COLOURS.join(", ")
                ),
            );
        }
        let toggle = t.toggle.clone().unwrap_or_else(|| "on".into());
        if !["fixed", "on", "off"].contains(&toggle.as_str()) {
            push(
                at,
                format!("track `{}`: toggle `{toggle}`: use fixed, on or off", t.id),
            );
        }
        let _ = (&t.inside, &t.child_label);
        if let Some(lane) = &t.lane {
            if lane != "merged" {
                push(at, format!("track `{}`: lane `{lane}`: use merged", t.id));
            }
            if t.kind != "groups" {
                push(
                    at,
                    format!(
                        "track `{}`: lane is only for a track of kind = \"groups\"",
                        t.id
                    ),
                );
            }
        }
        let (events, spans, groups) =
            (!t.event.is_empty(), !t.span.is_empty(), !t.group.is_empty());
        let fits = match t.kind.as_str() {
            "events" => !spans && !groups,
            "spans" => !events && !groups,
            "groups" => !events && !spans,
            _ => {
                push(
                    at,
                    format!(
                        "track `{}`: kind `{}`: use events, spans or groups",
                        t.id, t.kind
                    ),
                );
                true
            }
        };
        if !fits {
            push(
                at,
                format!(
                    "track `{}` is kind `{}`, so it lists only [[track.{}]]",
                    t.id,
                    t.kind,
                    t.kind.trim_end_matches('s')
                ),
            );
        }
        let track_private = t.access.is_some_and(Access::is_private);
        timeline.tracks.push(Track {
            id: t.id.clone(),
            label: t.label.clone(),
            colour: t.colour.clone(),
            toggle,
            kind: Some(t.kind.clone()),
            lane: t.lane.clone(),
            group_label: t.group_label.clone(),
            private: track_private,
        });
        let date = |at: usize,
                    what: &str,
                    s: &Option<String>,
                    push: &mut dyn FnMut(usize, String)| {
            s.as_deref().and_then(|s| {
                let d = When::parse(s);
                if d.is_none() {
                    push(
                        at,
                        format!("`{what}`: `{s}` is not a date: write \"YYYY\", \"YYYY-MM\" or \"YYYY-MM-DD\""),
                    );
                }
                d
            })
        };
        let link = |at: usize, h: &Option<String>, push: &mut dyn FnMut(usize, String)| {
            if let Some(h) = h
                && !safe_link(h)
            {
                push(
                    at,
                    format!(
                        "`href` `{h}`: use a site path, a #fragment, or an http(s) or mailto URL"
                    ),
                );
            }
        };
        let width = |at: usize,
                     v: &Option<toml::Value>,
                     push: &mut dyn FnMut(usize, String)|
         -> Option<u8> {
            let v = v.as_ref()?;
            match v.as_integer() {
                Some(n) if (1..=40).contains(&n) => u8::try_from(n).ok(),
                _ => {
                    push(
                        at,
                        format!(
                            "track `{}`: redacted_width `{v}`: write a whole number of characters from 1 to 40",
                            t.id
                        ),
                    );
                    None
                }
            }
        };
        let slug = |at: usize, s: &Option<String>, push: &mut dyn FnMut(usize, String)| {
            if let Some(s) = s
                && !is_slug(s)
            {
                push(
                    at,
                    format!(
                        "track `{}`: slug `{s}` is not a slug: write lowercase letters and digits, with single hyphens between them",
                        t.id
                    ),
                );
            }
        };
        let span_of = |raw: &Spanned<RawSpan>,
                       inside_private: bool,
                       push: &mut dyn FnMut(usize, String)| {
            let at = raw.span().start;
            let r = raw.get_ref();
            slug(at, &r.slug, push);
            if let Some(c) = &r.country {
                if !is_country(c) {
                    push(
                        at,
                        format!(
                            "track `{}`: country `{c}`: write two capital letters (ISO 3166-1 alpha-2)",
                            t.id
                        ),
                    );
                } else if !flags.contains_key(c) {
                    push(
                        at,
                        format!(
                            "track `{}`: country `{c}` has no flag: add `{c} = \"/flags/….png\"` to [flags]",
                            t.id
                        ),
                    );
                }
            }
            let redacted_width = width(at, &r.redacted_width, push);
            let from = date(at, "from", &r.from, push);
            let to = date(at, "to", &r.to, push);
            if let (Some(f), Some(e)) = (from, to)
                && f.key() >= e.key()
            {
                push(
                    at,
                    format!(
                        "track `{}`: a span ends (`to`) before it begins (`from`); `to` is when the next thing began",
                        t.id
                    ),
                );
            }
            Item {
                track: t.id.clone(),
                colour: t.colour.clone(),
                label: r.label.clone(),
                sublabel: r.sublabel.clone(),
                from,
                to,
                span: true,
                href: None,
                hide_month: r.hide_month,
                redact: r.redact.clone(),
                children: Vec::new(),
                redacted_width,
                country: r.country.clone(),
                area: r.area.clone(),
                prominent: r.prominent,
                slug: r.slug.clone(),
                private: inside_private || r.access.is_some_and(Access::is_private),
            }
        };
        for e in &t.event {
            let at = e.span().start;
            let r = e.get_ref();
            link(at, &r.href, &mut push);
            if let Some(d) = date(at, "date", &Some(r.date.clone()), &mut push) {
                ats.push(at);
                timeline.items.push(Item {
                    track: t.id.clone(),
                    colour: t.colour.clone(),
                    label: r.title.clone(),
                    sublabel: None,
                    from: Some(d),
                    to: None,
                    span: false,
                    href: r.href.clone(),
                    hide_month: r.hide_month,
                    redact: r.redact.clone(),
                    private: track_private || r.access.is_some_and(Access::is_private),
                    ..Item::default()
                });
            }
        }
        let spans: Vec<Item> = t
            .span
            .iter()
            .map(|s| span_of(s, track_private, &mut push))
            .collect();
        ats.extend(t.span.iter().map(|s| s.span().start));
        timeline.items.extend(spans);
        for g in &t.group {
            let at = g.span().start;
            let r = g.get_ref();
            let from = date(at, "from", &r.from, &mut push);
            let to = date(at, "to", &r.to, &mut push);
            let _ = &r.gap_label;
            let redacted_width = width(at, &r.redacted_width, &mut push);
            slug(at, &r.slug, &mut push);
            let private = track_private || r.access.is_some_and(Access::is_private);
            let children: Vec<Item> = r
                .span
                .iter()
                .map(|s| span_of(s, private, &mut push))
                .collect();
            ats.push(at);
            ats.extend(r.span.iter().map(|s| s.span().start));
            timeline.items.push(Item {
                track: t.id.clone(),
                colour: t.colour.clone(),
                label: r.label.clone(),
                sublabel: r.sublabel.clone(),
                from,
                to,
                span: true,
                href: None,
                hide_month: r.hide_month,
                redact: r.redact.clone(),
                children,
                redacted_width,
                slug: r.slug.clone(),
                private,
                ..Item::default()
            });
        }
    }
    // One slug, one value: two spans or groups of a track with different labels may not share
    // a slug, as they would share a page.
    let hide = hidden(&timeline);
    let mut slugs: BTreeMap<(&str, String), (&Item, usize)> = BTreeMap::new();
    for (i, &at) in all_items(&timeline).zip(&ats).filter(|(i, _)| i.span) {
        let Some(s) = slug_with(i, &hide).filter(|s| is_slug(s)) else {
            continue;
        };
        match slugs.get(&(i.track.as_str(), s.clone())) {
            None => {
                slugs.insert((i.track.as_str(), s), (i, at));
            }
            Some((first, first_at)) => {
                let same = first.label == i.label
                    && shown(&timeline, first, &hide).label == shown(&timeline, i, &hide).label;
                if !same {
                    push(
                        at,
                        format!(
                            "track `{}`: slug `{s}` is also the slug of the item on line {}, which has another label: give one its own `slug`",
                            i.track,
                            line_of(text, *first_at)
                        ),
                    );
                }
            }
        }
    }
    out.into_result((timeline, ats))
}

/// Two capital letters: an ISO 3166-1 alpha-2 code's shape.
fn is_country(s: &str) -> bool {
    s.len() == 2 && s.bytes().all(|b| b.is_ascii_uppercase())
}

/// A site path a page may load an image from: `/…`, not `//…`, nothing to escape a folder.
fn is_site_path(s: &str) -> bool {
    s.starts_with('/')
        && !s.starts_with("//")
        && !s.split('/').any(|p| p == "..")
        && safe_link(s)
        && !s
            .chars()
            .any(|c| c.is_whitespace() || c == '"' || c == '\'' || c == '\\')
}

/// A redaction bar, `width` characters wide when given, with "redacted" for screen readers.
pub(crate) fn bar(width: Option<u8>) -> String {
    match width {
        Some(w) => format!(
            "<span class=\"tl-redact tl-rw-{w}\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span>"
        ),
        None => {
            "<span class=\"tl-redact\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span>"
                .into()
        }
    }
}

/// The longest `hide` text `rest` starts with (the first listed of equal length).
fn longest<'h>(rest: &str, hide: &'h [(&str, Option<u8>)]) -> Option<&'h (&'h str, Option<u8>)> {
    let mut best: Option<&(&str, Option<u8>)> = None;
    for h in hide {
        if !h.0.is_empty() && rest.starts_with(h.0) && best.is_none_or(|b| h.0.len() > b.0.len()) {
            best = Some(h);
        }
    }
    best
}

/// `s`, escaped, with every occurrence of each `hide` text (the longest first where two start at
/// one place) drawn as a bar of its width; the hidden text itself is never written.
pub(crate) fn redacted(s: &str, hide: &[(&str, Option<u8>)]) -> String {
    let mut out = String::new();
    let mut plain = 0;
    let mut at = 0;
    while at < s.len() {
        let hit = longest(&s[at..], hide);
        if let Some((h, w)) = hit {
            out.push_str(&esc(&s[plain..at]));
            out.push_str(&bar(*w));
            at += h.len();
            plain = at;
        } else {
            at += s[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out.push_str(&esc(&s[plain..]));
    out
}

/// How many characters `s` takes once [`redacted`]: a bar counts as its width (6 unless given).
pub(crate) fn shown_len(s: &str, hide: &[(&str, Option<u8>)]) -> usize {
    let mut n = 0;
    let mut at = 0;
    while at < s.len() {
        let hit = longest(&s[at..], hide);
        if let Some((h, w)) = hit {
            n += usize::from(w.unwrap_or(DEFAULT_BAR));
            at += h.len();
        } else {
            n += 1;
            at += s[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    n
}

/// A bar's width in the chart, in characters, when `redacted_width` does not give one.
pub(crate) const DEFAULT_BAR: u8 = 6;

/// Text with every occurrence of `redact` drawn as a bar; the text itself is never written.
fn text(s: &str, redact: &Option<String>, width: Option<u8>) -> String {
    match redact.as_deref() {
        Some(r) => redacted(s, &[(r, width)]),
        None => esc(s),
    }
}

/// An item's label: with `redacted_width` and no `redact`, a bar of that width, a space, then
/// the label; else the label with its `redact` drawn as a bar.
fn label_text(i: &Item) -> String {
    match (i.redacted_width, &i.redact) {
        (Some(w), None) => format!("{} {}", bar(Some(w)), esc(i.label.trim_start())),
        _ => text(&i.label, &i.redact, i.redacted_width),
    }
}

/// A span's dates for people: `Mar 2015 – Jan 2016`, `2012 – now`, `until 2006`.
fn range(i: &Item) -> String {
    match (i.from, i.to) {
        (Some(f), Some(t)) => format!("{} – {}", f.text(i.hide_month), t.text(i.hide_month)),
        (Some(f), None) => format!("{} – now", f.text(i.hide_month)),
        (None, Some(t)) => format!("until {}", t.text(i.hide_month)),
        (None, None) => "always".into(),
    }
}

fn item_html(i: &Item, out: &mut String) {
    let when = if i.span {
        range(i)
    } else {
        i.from.map(|d| d.text(i.hide_month)).unwrap_or_default()
    };
    let datetime = i.from.map(|d| d.iso(i.hide_month)).unwrap_or_default();
    let label = label_text(i);
    let label = match &i.href {
        Some(h) if safe_link(h) => format!("<a href=\"{}\">{label}</a>", href(h)),
        _ => label,
    };
    out.push_str(&format!(
        "<li class=\"tl-item tl-c-{} {}\" data-track=\"{}\"><time datetime=\"{}\">{}</time> <span class=\"tl-label\">{label}</span>",
        esc(&i.colour),
        if i.span { "tl-span" } else { "tl-event" },
        esc(&i.track),
        esc(&datetime),
        esc(&when)
    ));
    if let Some(sub) = &i.sublabel {
        out.push_str(&format!(
            " <span class=\"tl-sub muted\">{}</span>",
            text(sub, &i.redact, i.redacted_width)
        ));
    }
    if !i.children.is_empty() {
        out.push_str("<ol class=\"tl-children\">");
        let mut kids = i.children.clone();
        sort(&mut kids);
        for c in &kids {
            item_html(c, out);
        }
        out.push_str("</ol>");
    }
    out.push_str("</li>\n");
}

fn sort(items: &mut [Item]) {
    items.sort_by(|a, b| {
        let k = |i: &Item| i.from.map_or(i64::MIN, When::key);
        k(b).cmp(&k(a)).then_with(|| a.label.cmp(&b.label))
    });
}

/// Draws a timeline: the key, then every shown item, newest first. With `scripts`, the key's
/// tracks are switches; tracks that start `off` are drawn hidden.
pub fn render(t: &Timeline, label: Option<&str>, title: Option<&str>, scripts: bool) -> String {
    let mut o = String::from("<section class=\"block timeline tl\">\n");
    if let Some(label) = label {
        o.push_str(&format!("<p class=\"label\">{}</p>\n", esc(label)));
    }
    if let Some(title) = title {
        o.push_str(&format!("<h2>{}</h2>\n", esc(title)));
    }
    o.push_str("<ul class=\"tl-key\">");
    for tr in &t.tracks {
        if scripts && tr.toggle != "fixed" {
            o.push_str(&format!(
                "<li><button type=\"button\" class=\"tl-switch tl-c-{}\" data-tracks=\"{}\" aria-pressed=\"{}\">{}</button></li>",
                esc(&tr.colour),
                esc(&tr.id),
                tr.toggle != "off",
                esc(&tr.label)
            ));
        } else if tr.toggle != "off" {
            o.push_str(&format!(
                "<li class=\"tl-c-{}\">{}</li>",
                esc(&tr.colour),
                esc(&tr.label)
            ));
        }
    }
    o.push_str("</ul>\n<ol class=\"tl-spine\">\n");
    let mut items = t.items.clone();
    sort(&mut items);
    let hidden: Vec<&str> = t
        .tracks
        .iter()
        .filter(|tr| tr.toggle == "off")
        .map(|tr| tr.id.as_str())
        .collect();
    for i in &items {
        if hidden.contains(&i.track.as_str()) {
            if scripts {
                let mut li = String::new();
                item_html(i, &mut li);
                o.push_str(&li.replacen("<li ", "<li hidden ", 1));
            }
            continue;
        }
        item_html(i, &mut o);
    }
    o.push_str("</ol>\n</section>");
    o
}

/// A console's live timeline: the answer's items (each an [`Item`]), with no switches.
pub fn render_items(items: &serde_json::Value, scripts: bool) -> String {
    let items: Vec<Item> = serde_json::from_value(items.clone()).unwrap_or_default();
    let mut tracks: Vec<Track> = Vec::new();
    for i in &items {
        if !tracks.iter().any(|t| t.id == i.track) {
            tracks.push(Track {
                id: i.track.clone(),
                label: i.track.clone(),
                colour: i.colour.clone(),
                toggle: "fixed".into(),
                ..Track::default()
            });
        }
    }
    render(
        &Timeline {
            tracks,
            items,
            ..Timeline::default()
        },
        None,
        None,
        scripts,
    )
}

/// An item of a live timeline in words, for a client that draws its own ([`events`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// Its day (UTC midnight, Unix milliseconds), when the item names one.
    pub at_ms: Option<i64>,
    pub title: String,
    /// Its date in words where [`Event::at_ms`] does not say it (a span, a month, a year),
    /// and its second line.
    pub detail: Option<String>,
}

/// The same items [`render_items`] draws, in words and newest first, a group's spans after it.
/// Hidden text is written `(redacted)`, never as itself.
pub fn events(items: &serde_json::Value) -> Vec<Event> {
    let items: Vec<Item> = serde_json::from_value(items.clone()).unwrap_or_default();
    let mut t = Timeline {
        items,
        ..Timeline::default()
    };
    sort(&mut t.items);
    for i in &mut t.items {
        sort(&mut i.children);
    }
    let hidden = hidden(&t);
    all_items(&t)
        .map(|i| {
            let hide = own_first(i, &hidden);
            let day = i
                .from
                .filter(|_| !i.span && !i.hide_month)
                .filter(|d| d.month.is_some() && d.day.is_some());
            let when = match (day, i.span) {
                (Some(_), _) => None,
                (None, true) => Some(range(i)),
                (None, false) => i.from.map(|d| d.text(i.hide_month)),
            };
            let detail: Vec<String> = when
                .into_iter()
                .chain(i.sublabel.as_deref().map(|s| plain_text(s, &hide)))
                .filter(|s| !s.is_empty())
                .collect();
            Event {
                at_ms: day.and_then(|d| {
                    pigeon_kit::env::parse_time(&format!("{}T00:00:00Z", d.iso(false))).ok()
                }),
                title: value(&t, i, &hidden).plain,
                detail: (!detail.is_empty()).then(|| detail.join(" · ")),
            }
        })
        .collect()
}

/// Every item, and every group's spans, in file order.
pub(crate) fn all_items(t: &Timeline) -> impl Iterator<Item = &Item> {
    t.items
        .iter()
        .flat_map(|i| std::iter::once(i).chain(i.children.iter()))
}

/// Every `redact` text in `t`, with its bar's width.
pub(crate) fn hidden(t: &Timeline) -> Vec<(String, Option<u8>)> {
    let mut out: Vec<(String, Option<u8>)> = Vec::new();
    let texts = all_items(t)
        .filter_map(|i| i.redact.as_deref().map(|r| (r, i.redacted_width)))
        .chain(t.withheld.iter().map(|(r, w)| (r.as_str(), *w)));
    for (r, w) in texts.filter(|(r, _)| !r.is_empty()) {
        if !out.iter().any(|(h, _)| h == r) {
            out.push((r.to_owned(), w));
        }
    }
    out
}

/// The timeline a public page may draw: `t` without its private tracks and private items (a
/// private group with its spans), and without the flags only those used. Their `redact` texts
/// stay hidden ([`Timeline::withheld`]), so a public label that holds one still draws a bar.
/// Nothing else of a private item is in it: its label, dates, country, area or slug.
pub fn public_view(t: &Timeline) -> Timeline {
    let items: Vec<Item> = t
        .items
        .iter()
        .filter(|i| !i.private)
        .map(|i| Item {
            children: i.children.iter().filter(|c| !c.private).cloned().collect(),
            ..i.clone()
        })
        .collect();
    let used: std::collections::BTreeSet<&str> = items
        .iter()
        .flat_map(|i| std::iter::once(i).chain(i.children.iter()))
        .filter_map(|i| i.country.as_deref())
        .collect();
    Timeline {
        tracks: t.tracks.iter().filter(|tr| !tr.private).cloned().collect(),
        flags: t
            .flags
            .iter()
            .filter(|(c, _)| used.contains(c.as_str()))
            .map(|(c, p)| (c.clone(), p.clone()))
            .collect(),
        withheld: hidden(t),
        items,
    }
}

/// Whether `t` has anything private: a track or an item.
pub fn has_private(t: &Timeline) -> bool {
    t.tracks.iter().any(|tr| tr.private) || all_items(t).any(|i| i.private)
}

/// How a public page shows a private value with `public_view = "redact"`: the redaction bar
/// alone, at its default width, with "redacted" for screen readers; no text, flag or width of
/// its own.
pub fn withheld_value() -> Covered {
    Covered {
        label: bar(None),
        flag: None,
        widths: Vec::new(),
    }
}

/// The page rules for the bars' widths `t` sets (`redacted_width`), if any: `.tl-rw-N` is `N`
/// characters wide.
pub fn width_css(t: &Timeline) -> Option<String> {
    bar_css(".tl", all_items(t).filter_map(|i| i.redacted_width))
}

/// The page rules for bars of these widths inside `scope` (a selector), if any.
pub fn bar_css(scope: &str, widths: impl IntoIterator<Item = u8>) -> Option<String> {
    let widths: std::collections::BTreeSet<u8> = widths.into_iter().collect();
    let css: String = widths
        .iter()
        .map(|w| format!("{scope} .tl-redact.tl-rw-{w} {{ width: {w}ch; }}\n"))
        .collect();
    (!css.is_empty()).then_some(css)
}

/// What a track shows on a date ([`covering`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Covered {
    /// The label as HTML: escaped, with every hidden text (`redact`, and a `redacted_width`'s
    /// bar) drawn as the timeline draws it, a bar with "redacted" for screen readers. The hidden
    /// text itself is never in it.
    pub label: String,
    /// The flag's site path (from `[flags]`), when the span has a `country`.
    pub flag: Option<String>,
    /// The widths the label's bars take (for [`bar_css`]).
    pub widths: Vec<u8>,
}

/// The month a date falls in, counted from year 0: the chart's unit.
fn month_of(d: When) -> i64 {
    i64::from(d.year) * 12 + i64::from(d.month.unwrap_or(1)) - 1
}

/// Whether span `i` holds the month of `d`, by the chart's rules: from the month of `from` (no
/// `from`: since the start) up to, not including, the month of `to` (the month the next thing
/// began; no `to`: now).
fn covers(i: &Item, d: When) -> bool {
    let m = month_of(d);
    i.from.is_none_or(|f| month_of(f) <= m) && i.to.is_none_or(|t| m < month_of(t))
}

/// The span of `track` in `t` that covers `date`, as [`Covered`]: [`value_on`]'s `display`.
pub fn covering(t: &Timeline, track: &str, date: When) -> Option<Covered> {
    value_on(t, track, date).map(|v| v.display)
}

/// One value of a track: a span, or a group, as an entry's meta row shows it and as its page
/// names it ([`value_on`], [`values`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Value {
    /// Its label as HTML with every hidden text drawn as a bar, its flag, its bars' widths.
    pub display: Covered,
    /// Its label as plain text, each hidden text written `(redacted)`: for a `<title>` or a
    /// sitemap entry. The hidden text itself is never in it.
    pub plain: String,
    /// Its country (`country`), when it has one.
    pub country: Option<String>,
    /// Its slug ([`slug`]): none for a redacted item with no `slug`, or a label with no letter
    /// or digit to make one from.
    pub slug: Option<String>,
    /// Whether any of its label is hidden: it has `redact` or `redacted_width`, or its label
    /// holds another item's `redact` text.
    pub redacted: bool,
    /// Whether it is private (`access = "private"` on it, its group or its track): only a
    /// private page may show it.
    pub private: bool,
}

/// The value `track` in `t` shows on `date`, by the chart's rules (a span holds the months from
/// that of its `from` up to, not including, that of its `to`; no `from`: since the start; no
/// `to`: ongoing): the span that holds the date's month; in a `groups` track a group's span that
/// holds it before the group itself (the most specific). Two that both hold it: the first in
/// the file. None when none does, or the track is not in `t`.
pub fn value_on(t: &Timeline, track: &str, date: When) -> Option<Value> {
    item_on(t, track, date).map(|i| value(t, i, &hidden(t)))
}

/// The item [`value_on`] answers.
fn item_on<'t>(t: &'t Timeline, track: &str, date: When) -> Option<&'t Item> {
    let mut group = None;
    for i in t.items.iter().filter(|i| i.track == track && i.span) {
        if let Some(c) = i.children.iter().find(|c| covers(c, date)) {
            return Some(c);
        }
        if group.is_none() && covers(i, date) {
            group = Some(i);
        }
    }
    group
}

/// The line (from 1) in `text`, the timeline file `file`, of the item [`value_on`] answers for
/// `track` and `date`: for a problem about that value. None when `text` does not parse, or no
/// item holds the date.
pub fn line_on(file: &str, text: &str, track: &str, date: When) -> Option<u32> {
    let (t, ats) = parse_at(file, text).ok()?;
    let found = item_on(&t, track, date)?;
    let at = all_items(&t)
        .zip(&ats)
        .find(|(i, _)| std::ptr::eq(*i, found))
        .map(|(_, at)| *at)?;
    Some(line_of(text, at))
}

/// Every distinct value of `track` in `t` that has a slug, by slug: one per slug, not per
/// stint (items that share a label share a slug); the first in the file ([`all_items`]' order,
/// a group before its spans) names it. Empty when the track is not in `t`.
pub fn values(t: &Timeline, track: &str) -> BTreeMap<String, Value> {
    let hide = hidden(t);
    let mut out = BTreeMap::new();
    for i in all_items(t).filter(|i| i.track == track && i.span) {
        let v = value(t, i, &hide);
        if let Some(s) = &v.slug {
            out.entry(s.clone()).or_insert(v);
        }
    }
    out
}

/// A span's or group's slug in `t`: its `slug`; else, unless it is redacted ([`Value`]'s
/// `redacted`), its label made a slug as a tag's is ([`slugify`]), when that leaves something.
pub fn slug(t: &Timeline, i: &Item) -> Option<String> {
    slug_with(i, &hidden(t))
}

fn slug_with(i: &Item, hidden: &[(String, Option<u8>)]) -> Option<String> {
    if let Some(s) = &i.slug {
        return Some(s.clone());
    }
    if is_redacted(i, hidden) {
        return None;
    }
    Some(slugify(&i.label)).filter(|s| !s.is_empty())
}

fn is_redacted(i: &Item, hidden: &[(String, Option<u8>)]) -> bool {
    i.redacted_width.is_some()
        || i.redact.as_deref().is_some_and(|r| !r.is_empty())
        || hidden.iter().any(|(h, _)| i.label.contains(h.as_str()))
}

/// An item as [`value_on`] and [`values`] answer it.
fn value(t: &Timeline, i: &Item, hidden: &[(String, Option<u8>)]) -> Value {
    let hide: Vec<(&str, Option<u8>)> = own_first(i, hidden);
    let plain = match (i.redacted_width, &i.redact) {
        (Some(_), None) => format!("(redacted) {}", plain_text(i.label.trim_start(), &hide)),
        _ => plain_text(&i.label, &hide),
    };
    Value {
        display: shown(t, i, hidden),
        plain,
        country: i.country.clone(),
        slug: slug_with(i, hidden),
        redacted: is_redacted(i, hidden),
        private: i.private,
    }
}

/// `s` with every `hide` text (the longest first) written `(redacted)`.
fn plain_text(s: &str, hide: &[(&str, Option<u8>)]) -> String {
    let mut out = String::new();
    let mut at = 0;
    while at < s.len() {
        if let Some((h, _)) = longest(&s[at..], hide) {
            out.push_str("(redacted)");
            at += h.len();
        } else {
            let n = s[at..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&s[at..at + n]);
            at += n;
        }
    }
    out
}

/// The texts to hide in `i`'s label: its own `redact` first, then every other.
fn own_first<'a>(i: &'a Item, hidden: &'a [(String, Option<u8>)]) -> Vec<(&'a str, Option<u8>)> {
    i.redact
        .as_deref()
        .filter(|r| !r.is_empty())
        .map(|r| (r, i.redacted_width))
        .into_iter()
        .chain(hidden.iter().map(|(h, w)| (h.as_str(), *w)))
        .collect()
}

/// An item's [`Covered`]: its label as the timeline draws it, and its flag.
fn shown(t: &Timeline, i: &Item, hidden: &[(String, Option<u8>)]) -> Covered {
    let hide = own_first(i, hidden);
    let mut widths = Vec::new();
    let label = match (i.redacted_width, &i.redact) {
        (Some(w), None) => {
            widths.push(w);
            let rest = i.label.trim_start();
            format!("{} {}", bar(Some(w)), redacted(rest, &hide))
        }
        _ => redacted(&i.label, &hide),
    };
    for (h, w) in &hide {
        if let Some(w) = w
            && i.label.contains(h)
        {
            widths.push(*w);
        }
    }
    widths.sort_unstable();
    widths.dedup();
    Covered {
        label,
        flag: i.country.as_ref().and_then(|c| t.flags.get(c)).cloned(),
        widths,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
[[track]]
id = "work"
label = "Work"
kind = "spans"
colour = "green"

  [[track.span]]
  label = "Example Co"
  from = "2015-03"
  to = "2016-01"

[[track]]
id = "moves"
label = "Moves"
kind = "events"
colour = "orange"
toggle = "off"

  [[track.event]]
  title = "Moved to the old flat"
  date = "2014-06-02"
  redact = "old flat"
"#;

    #[test]
    fn a_live_timeline_in_words_hides_what_it_hides() {
        let e = events(&serde_json::json!([
            {"track": "a", "colour": "accent", "label": "Made", "from": {"year": 2024}},
            {"track": "a", "colour": "accent", "label": "Moved to Hamlet", "redact": "Hamlet",
             "sublabel": "near Hamlet", "from": {"year": 2026, "month": 12, "day": 4}},
        ]));
        assert_eq!(
            e,
            [
                Event {
                    at_ms: Some(1_796_342_400_000),
                    title: "Moved to (redacted)".into(),
                    detail: Some("near (redacted)".into()),
                },
                Event {
                    at_ms: None,
                    title: "Made".into(),
                    detail: Some("2024".into()),
                },
            ]
        );
        assert!(events(&serde_json::Value::Null).is_empty());
    }

    #[test]
    fn parses_and_draws() {
        let t = parse("content/timeline.toml", FILE).expect("parses");
        assert_eq!(t.items.len(), 2);
        let html = render(&t, None, None, false);
        assert!(html.contains("Mar 2015 – Jan 2016"));
        assert!(
            !html.contains("Moved"),
            "an off track is not drawn without scripts"
        );
        let html = render(&t, None, None, true);
        assert!(html.contains("<li hidden "));
        assert!(!html.contains("old flat"));
        assert!(html.contains("tl-redact"));
    }

    const ACCESS: &str = r#"
[flags]
AA = "/flags/aa.png"
BB = "/flags/bb.png"

[[track]]
id = "places"
label = "Places"
kind = "spans"
colour = "grey"

  [[track.span]]
  label = "Example City"
  country = "AA"
  from = "2010"
  to = "2015"

  [[track.span]]
  label = "Hamlet Zeta"
  redact = "Zeta"
  country = "BB"
  access = "private"
  from = "2015"
  to = "2018"

  [[track.span]]
  label = "Zeta Road"
  from = "2018"

[[track]]
id = "names"
label = "Names"
kind = "groups"
colour = "accent"

  [[track.group]]
  label = "Name Open"
  from = "2010"

    [[track.group.span]]
    label = "Nick Quill"
    access = "private"
    from = "2012"
    to = "2013"

  [[track.group]]
  label = "Name Shut"
  access = "private"
  from = "2000"
  to = "2010"

    [[track.group.span]]
    label = "Nick Inner"
    access = "public"
    from = "2001"
    to = "2002"

[[track]]
id = "moves"
label = "Hidden Moves"
kind = "events"
colour = "orange"
access = "private"

  [[track.event]]
  title = "Moved to Hollow Lane"
  date = "2014-06"
"#;

    #[test]
    fn a_public_view_holds_nothing_private() {
        let t = parse("t.toml", ACCESS).expect("parses");
        assert!(has_private(&t));
        // A group's spans and a track's items take its access; private wins.
        let inner = all_items(&t).find(|i| i.label == "Nick Inner").expect("x");
        assert!(inner.private);
        assert!(t.tracks.iter().any(|tr| tr.id == "moves" && tr.private));
        let when = |s| When::parse(s).expect("a date");
        let v = value_on(&t, "places", when("2016-01")).expect("a value");
        assert!(v.private && v.redacted);
        assert!(!value_on(&t, "places", when("2011")).expect("x").private);

        let p = public_view(&t);
        assert!(!has_private(&p));
        let text = serde_json::to_string(&p).expect("json");
        for needle in [
            "Hamlet",
            "Quill",
            "Name Shut",
            "Inner",
            "Hollow",
            "Hidden Moves",
            "BB",
        ] {
            assert!(!text.contains(needle), "the public view holds {needle}");
        }
        assert_eq!(p.flags.keys().collect::<Vec<_>>(), ["AA"]);
        assert_eq!(value_on(&p, "places", when("2016-01")), None);
        // The group shows where its private span was.
        assert_eq!(
            value_on(&p, "names", when("2012-06")).map(|v| v.plain),
            Some("Name Open".into())
        );
        // A public label holding a private item's redact text still draws it as a bar where
        // every redact text is hidden (the chart, a value), as with the whole file. (The list
        // hides each item's own.)
        let html = render(&p, None, None, false);
        assert!(
            !html.contains("Hamlet") && !html.contains("Hollow"),
            "{html}"
        );
        assert_eq!(
            value_on(&p, "places", when("2019")).map(|v| v.plain),
            Some("(redacted) Road".into())
        );
        let chart = crate::timeline_chart::draw(
            &p,
            None,
            &crate::timeline_chart::Words {
                label: None,
                title: None,
                years: "Years",
                posts: "Posts",
            },
            0,
            crate::timeline_chart::CONTENT_WIDTH,
        );
        for needle in ["Hamlet", "Zeta", "Quill", "Name Shut", "Hollow", "bb.png"] {
            assert!(
                !chart.0.contains(needle) && !chart.1.contains(needle),
                "{needle}"
            );
        }
        assert!(chart.0.contains("tl-redact"));
        // The bar a public page draws for a private value has no text and no width of its own.
        let w = withheld_value();
        assert!(w.label.contains("tl-redact") && w.flag.is_none() && w.widths.is_empty());

        for bad in ["access = \"members\"", "access = true"] {
            let text = ACCESS.replacen("access = \"private\"", bad, 1);
            assert_eq!(
                parse("t.toml", &text).expect_err(bad).codes(),
                ["web.blocks.timeline"]
            );
        }
    }

    #[test]
    fn refuses_with_lines() {
        let p = parse(
            "t.toml",
            "[[track]]\nid = \"a\"\nlabel = \"A\"\nkind = \"events\"\ncolour = \"red\"\n\n  [[track.event]]\n  title = \"x\"\n  date = \"2019-02-30\"\n  href = \"javascript:1\"\n",
        )
        .expect_err("problems");
        assert_eq!(p.len(), 3);
        assert!(p.codes().iter().all(|c| *c == "web.blocks.timeline"));
    }

    fn problems(text: &str) -> Vec<String> {
        parse("t.toml", text)
            .expect_err("problems")
            .iter()
            .map(|p| p.message.clone())
            .collect()
    }

    const PLACES: &str =
        "[[track]]\nid = \"p\"\nlabel = \"Places\"\nkind = \"spans\"\ncolour = \"grey\"\n";

    #[test]
    fn checks_flags_areas_lanes_and_widths() {
        let p = problems(&format!(
            "{PLACES}\n  [[track.span]]\n  label = \"City C\"\n  country = \"AA\"\n  from = \"2010\"\n"
        ));
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].contains("country `AA` has no flag"), "{p:?}");

        let p = problems(&format!(
            "[flags]\naa = \"flags/aa.png\"\n\n{PLACES}\n  [[track.span]]\n  label = \"City C\"\n  country = \"Aa\"\n"
        ));
        assert_eq!(p.len(), 3, "{p:?}");

        // An area may come back: each back-to-back run of it is its own band, so a gap or
        // another span between an area's spans is no problem.
        parse(
            "t.toml",
            &format!(
                "{PLACES}
  [[track.span]]
  label = \"Town D\"
  area = \"Region R\"
  from = \"2010\"
  to = \"2011\"

  [[track.span]]
  label = \"Town E\"
  area = \"Region R\"
  from = \"2012\"
  to = \"2013\"

  [[track.span]]
  label = \"Town F\"
  area = \"Region S\"
  from = \"2013\"
  to = \"2014\"

  [[track.span]]
  label = \"Town G\"
  from = \"2014\"
  to = \"2015\"

  [[track.span]]
  label = \"Town H\"
  area = \"Region S\"
  from = \"2015\"
"
            ),
        )
        .expect("an area may come back");

        let p = problems(&format!("{PLACES}lane = \"merged\"\n"));
        assert!(
            p[0].contains("lane is only for a track of kind = \"groups\""),
            "{p:?}"
        );
        let p = problems(
            "[[track]]\nid = \"n\"\nlabel = \"Name\"\nkind = \"groups\"\ncolour = \"accent\"\nlane = \"side\"\n",
        );
        assert!(p[0].contains("lane `side`: use merged"), "{p:?}");

        for bad in ["0", "41", "6.5", "\"6\"", "-1"] {
            let p = problems(&format!(
                "{PLACES}\n  [[track.span]]\n  label = \"B\"\n  redacted_width = {bad}\n"
            ));
            assert_eq!(p.len(), 1, "{bad}: {p:?}");
            assert!(p[0].contains("redacted_width"), "{p:?}");
        }
    }

    #[test]
    fn reads_the_chart_keys() {
        let t = parse(
            "t.toml",
            &format!(
                "[flags]\nAA = \"/flags/aa.png\"\n\n{PLACES}
  [[track.span]]
  label = \"Town D\"
  area = \"Region R\"
  country = \"AA\"
  prominent = true
  from = \"2010\"
  to = \"2011\"

  [[track.span]]
  label = \"Town E\"
  area = \"Region R\"
  from = \"2011\"

[[track]]
id = \"n\"
label = \"Name\"
kind = \"groups\"
colour = \"accent\"
lane = \"merged\"
group_label = \"Name\"

  [[track.group]]
  label = \"B\"
  redacted_width = 40
  from = \"2010\"
"
            ),
        )
        .expect("parses");
        assert_eq!(t.flags.get("AA").map(String::as_str), Some("/flags/aa.png"));
        assert_eq!(t.items[0].country.as_deref(), Some("AA"));
        assert_eq!(t.items[0].area.as_deref(), Some("Region R"));
        assert!(t.items[0].prominent && !t.items[1].prominent);
        assert_eq!(t.tracks[1].lane.as_deref(), Some("merged"));
        assert_eq!(t.items[2].redacted_width, Some(40));
    }

    #[test]
    fn a_redacted_width_sets_the_bar_and_draws_one_alone() {
        let t = parse(
            "t.toml",
            "[[track]]\nid = \"n\"\nlabel = \"Name\"\nkind = \"spans\"\ncolour = \"accent\"\n
  [[track.span]]
  label = \"Name B\"
  redacted_width = 6
  from = \"2010\"
  to = \"2011\"

  [[track.span]]
  label = \"Person Hidden A\"
  redact = \"Hidden\"
  redacted_width = 9
  from = \"2011\"
",
        )
        .expect("parses");
        let html = render(&t, None, None, false);
        assert!(html.contains(
            "<span class=\"tl-label\"><span class=\"tl-redact tl-rw-6\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span> Name B</span>"
        ));
        assert!(html.contains(
            "<span class=\"tl-label\">Person <span class=\"tl-redact tl-rw-9\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span> A</span>"
        ));
        assert!(!html.contains("Hidden"));
        assert_eq!(
            width_css(&t).as_deref(),
            Some(
                ".tl .tl-redact.tl-rw-6 { width: 6ch; }\n.tl .tl-redact.tl-rw-9 { width: 9ch; }\n"
            )
        );
        assert_eq!(width_css(&Timeline::default()), None);
    }

    #[test]
    fn redacts_the_longest_text_first_and_counts_bars() {
        let hide = [("Na", None), ("Name", Some(3))];
        assert_eq!(
            redacted("A Name & Na", &hide),
            format!("A {} &amp; {}", bar(Some(3)), bar(None))
        );
        assert_eq!(shown_len("A Name & Na", &hide), 2 + 3 + 3 + 6);
        assert_eq!(
            redacted("Ünïcode", &[("ï", None)]),
            format!("Ün{}code", bar(None))
        );
    }

    const LIFE: &str = r#"
[flags]
AA = "/flags/aa.png"

[[track]]
id = "places"
label = "Places"
kind = "spans"
colour = "grey"

  [[track.span]]
  label = "Example Town"
  from = "2010-03"
  to = "2014-06"

  [[track.span]]
  label = "Example City"
  country = "AA"
  from = "2014-06"

[[track]]
id = "names"
label = "Names"
kind = "groups"
colour = "accent"

  [[track.group]]
  label = "Name A"
  redacted_width = 7
  to = "2012"

  [[track.group]]
  label = "Example Name"
  from = "2012"
  to = "2030"

    [[track.group.span]]
    label = "Example Nick"
    from = "2015-01"
    to = "2016-01"

  [[track.group]]
  label = "Person Secret B"
  redact = "Secret"
  from = "2030"
"#;

    fn on(t: &Timeline, track: &str, d: &str) -> Option<Covered> {
        covering(t, track, When::parse(d).expect("a date"))
    }

    #[test]
    fn covering_finds_the_span_by_the_charts_rules() {
        let t = parse("t.toml", LIFE).expect("parses");
        // A span's first day, and its first month on any day of it.
        let c = on(&t, "places", "2010-03-01").expect("covered");
        assert_eq!(c.label, "Example Town");
        assert_eq!(c.flag, None);
        assert_eq!(
            on(&t, "places", "2010-03-31").map(|c| c.label).as_deref(),
            Some("Example Town")
        );
        // `to` is the month the next span began: that month is the next span's.
        let c = on(&t, "places", "2014-06-01").expect("covered");
        assert_eq!(c.label, "Example City");
        assert_eq!(c.flag.as_deref(), Some("/flags/aa.png"));
        assert_eq!(
            on(&t, "places", "2014-05-31").map(|c| c.label).as_deref(),
            Some("Example Town")
        );
        // Before every span: nothing.
        assert_eq!(on(&t, "places", "2010-02-28"), None);
        // No `to`: still covering now, and later.
        assert_eq!(
            on(&t, "places", "2099-12-31").map(|c| c.label).as_deref(),
            Some("Example City")
        );
        // An unknown track covers nothing.
        assert_eq!(on(&t, "nowhere", "2015-01-01"), None);
    }

    #[test]
    fn covering_prefers_a_groups_span_to_the_group() {
        let t = parse("t.toml", LIFE).expect("parses");
        assert_eq!(
            on(&t, "names", "2015-06-10").map(|c| c.label).as_deref(),
            Some("Example Nick")
        );
        assert_eq!(
            on(&t, "names", "2016-01-01").map(|c| c.label).as_deref(),
            Some("Example Name")
        );
        assert_eq!(
            on(&t, "names", "2012-01-01").map(|c| c.label).as_deref(),
            Some("Example Name")
        );
    }

    #[test]
    fn covering_never_writes_a_hidden_name() {
        let t = parse("t.toml", LIFE).expect("parses");
        // No `from`: since the start. Its `redacted_width` draws the bar, then the label.
        let c = on(&t, "names", "1999-01-01").expect("covered");
        assert_eq!(c.label, format!("{} Name A", bar(Some(7))));
        assert_eq!(c.widths, [7]);
        // A `redact` text is drawn as a bar, never written.
        let c = on(&t, "names", "2031-01-01").expect("covered");
        assert!(!c.label.contains("Secret"), "{}", c.label);
        assert_eq!(c.label, format!("Person {} B", bar(None)));
        assert!(c.widths.is_empty());
        assert_eq!(
            bar_css(".post-meta", c.widths.iter().copied().chain([7])),
            Some(".post-meta .tl-redact.tl-rw-7 { width: 7ch; }\n".into())
        );
    }

    const STINTS: &str = r#"
[flags]
AA = "/flags/aa.png"

[[track]]
id = "places"
label = "Places"
kind = "spans"
colour = "grey"

  [[track.span]]
  label = "Example City"
  country = "AA"
  from = "2010-01"
  to = "2012-05"

  [[track.span]]
  label = "Example Town"
  from = "2012-05"
  to = "2014-01"

  [[track.span]]
  label = "Example City"
  country = "AA"
  from = "2014-01"
  to = "2015"

  [[track.span]]
  label = "Example Town"
  sublabel = "the other one"
  slug = "example-town-2"
  from = "2015"

[[track]]
id = "names"
label = "Names"
kind = "groups"
colour = "accent"
group_label = "Legal name"

  [[track.group]]
  label = "Name A"
  redacted_width = 7
  slug = "person-name-a"
  to = "2012-05"

    [[track.group.span]]
    label = "Nick A"
    from = "2011-03"
    to = "2011-09"

  [[track.group]]
  label = "Person Secret B"
  redact = "Secret"
  from = "2012-05"
  to = "2016"

    [[track.group.span]]
    label = "Nick A"
    from = "2013"
    to = "2014"

  [[track.group]]
  label = "Name C"
  redacted_width = 4
  from = "2016"
"#;

    fn value(t: &Timeline, track: &str, d: &str) -> Option<Value> {
        value_on(t, track, When::parse(d).expect("a date"))
    }

    #[test]
    fn the_line_of_the_value_on_a_date() {
        let line = |track: &str, d: &str| {
            line_on("t.toml", STINTS, track, When::parse(d).expect("a date"))
        };
        let of = |needle: &str| {
            let at = STINTS.find(needle).expect("in the file");
            u32::try_from(STINTS[..at].matches('\n').count()).expect("a line")
        };
        // A span's line is that of its table's header, the line before its label.
        assert_eq!(
            line("places", "2014-06"),
            Some(of(
                "label = \"Example City\"\n  country = \"AA\"\n  from = \"2014-01\""
            ))
        );
        assert_eq!(
            line("names", "2011-05"),
            Some(of("label = \"Nick A\"\n    from = \"2011-03\""))
        );
        assert_eq!(line("names", "2010-05"), Some(of("label = \"Name A\"")));
        assert_eq!(line("names", "2009-05"), Some(of("label = \"Name A\"")));
        assert_eq!(line("nothing", "2011-05"), None);
        assert_eq!(
            line_on(
                "t.toml",
                "not toml [",
                "names",
                When::parse("2011").expect("a date")
            ),
            None
        );
    }

    #[test]
    fn a_slug_must_be_a_slug() {
        for bad in ["Example-City", "example city", "-x", "x-", "a--b", "", "é"] {
            let p = problems(&format!(
                "{PLACES}\n  [[track.span]]\n  label = \"C\"\n  slug = \"{bad}\"\n"
            ));
            assert_eq!(p.len(), 1, "{bad}: {p:?}");
            assert!(p[0].contains("is not a slug"), "{p:?}");
        }
        let p = problems(
            "[[track]]\nid = \"n\"\nlabel = \"Name\"\nkind = \"groups\"\ncolour = \"accent\"\n\n  [[track.group]]\n  label = \"G\"\n  slug = \"G\"\n",
        );
        assert!(p[0].contains("slug `G` is not a slug"), "{p:?}");
        let p = problems(
            "[[track]]\nid = \"e\"\nlabel = \"E\"\nkind = \"events\"\ncolour = \"grey\"\n\n  [[track.event]]\n  title = \"x\"\n  date = \"2010\"\n  slug = \"x\"\n",
        );
        assert!(
            p[0].contains("does not parse"),
            "an event has no slug: {p:?}"
        );
        let t = parse("t.toml", STINTS).expect("parses");
        assert_eq!(t.items[3].slug.as_deref(), Some("example-town-2"));
    }

    #[test]
    fn two_labels_may_not_share_a_slug() {
        let p = parse(
            "t.toml",
            &format!(
                "{PLACES}\n  [[track.span]]\n  label = \"Example City\"\n  from = \"2010\"\n  to = \"2011\"\n\n  [[track.span]]\n  label = \"Example-City!\"\n  from = \"2011\"\n"
            ),
        )
        .expect_err("a clash");
        assert_eq!(p.len(), 1, "{p}");
        let only = p.iter().next().expect("one");
        assert_eq!(only.code, "web.blocks.timeline");
        assert_eq!(
            only.message,
            "track `p`: slug `example-city` is also the slug of the item on line 7, which has another label: give one its own `slug`"
        );
        // A set slug clashes too, with a group's span or a group.
        let p = problems(&STINTS.replace("slug = \"example-town-2\"", "slug = \"example-city\""));
        assert_eq!(p.len(), 1, "{p:?}");
        // The group first in the file holds the slug: each "Nick A" clashes with it.
        let p = problems(&STINTS.replace("slug = \"person-name-a\"", "slug = \"nick-a\""));
        assert_eq!(p.len(), 2, "{p:?}");
        // One slug in two tracks is two values: no clash.
        parse(
            "t.toml",
            &format!(
                "{PLACES}\n  [[track.span]]\n  label = \"Example\"\n\n[[track]]\nid = \"q\"\nlabel = \"Q\"\nkind = \"spans\"\ncolour = \"grey\"\n\n  [[track.span]]\n  label = \"Example!\"\n"
            ),
        )
        .expect("per track");
    }

    #[test]
    fn one_label_is_one_value_however_many_stints() {
        let t = parse("t.toml", STINTS).expect("parses");
        let places = values(&t, "places");
        assert_eq!(
            places.keys().map(String::as_str).collect::<Vec<_>>(),
            ["example-city", "example-town", "example-town-2"]
        );
        let city = &places["example-city"];
        assert_eq!(city.display.label, "Example City");
        assert_eq!(city.display.flag.as_deref(), Some("/flags/aa.png"));
        assert_eq!(city.country.as_deref(), Some("AA"));
        assert!(!city.redacted);
        // Both stints of the city give its one slug.
        for d in ["2010-01-01", "2014-06-30"] {
            assert_eq!(
                value(&t, "places", d).and_then(|v| v.slug).as_deref(),
                Some("example-city")
            );
        }
        // "Nick A" under two groups is one name; the redacted group with no slug has none.
        let names = values(&t, "names");
        assert_eq!(
            names.keys().map(String::as_str).collect::<Vec<_>>(),
            ["nick-a", "person-name-a"]
        );
        assert_eq!(slug(&t, &t.items[4]), Some("person-name-a".into()));
        assert_eq!(slug(&t, &t.items[5]), None);
        assert_eq!(slug(&t, &t.items[6]), None);
    }

    #[test]
    fn a_redacted_item_has_no_slug_unless_set() {
        let t = parse("t.toml", STINTS).expect("parses");
        // `redact`: no slug, redacted, and the hidden text nowhere.
        let b = value(&t, "names", "2012-06-01").expect("covered");
        assert_eq!(b.slug, None);
        assert!(b.redacted);
        assert_eq!(b.plain, "Person (redacted) B");
        assert_eq!(b.display.label, format!("Person {} B", bar(None)));
        // `redacted_width` alone: no slug of its own.
        let c = value(&t, "names", "2020-01-01").expect("covered");
        assert_eq!((c.slug, c.redacted), (None, true));
        assert_eq!(c.plain, "(redacted) Name C");
        assert_eq!(c.display.widths, [4]);
        // A set slug is kept, redacted or not.
        let a = value(&t, "names", "2010-01-01").expect("covered");
        assert_eq!(a.slug.as_deref(), Some("person-name-a"));
        assert!(a.redacted);
        // A label holding another item's `redact` text is redacted too: no slug from it.
        let t = parse(
            "t.toml",
            &format!("{STINTS}\n[[track]]\nid = \"q\"\nlabel = \"Q\"\nkind = \"spans\"\ncolour = \"grey\"\n\n  [[track.span]]\n  label = \"Secret Lake\"\n"),
        )
        .expect("parses");
        let q = value(&t, "q", "2010").expect("covered");
        assert_eq!((q.slug, q.redacted), (None, true));
        assert_eq!(q.plain, "(redacted) Lake");
        assert!(values(&t, "q").is_empty());
    }

    #[test]
    fn the_value_on_a_date_by_the_charts_rules() {
        let t = parse("t.toml", STINTS).expect("parses");
        let slug_on = |track, d| value(&t, track, d).and_then(|v| v.slug);
        // The month one span ends (`to`) is the next one's, from its first day.
        assert_eq!(
            slug_on("places", "2012-04-30").as_deref(),
            Some("example-city")
        );
        assert_eq!(
            slug_on("places", "2012-05-01").as_deref(),
            Some("example-town")
        );
        // A year `to` ends with the year before; an ongoing span runs on.
        assert_eq!(
            slug_on("places", "2014-12-31").as_deref(),
            Some("example-city")
        );
        assert_eq!(
            slug_on("places", "2015-01-01").as_deref(),
            Some("example-town-2")
        );
        assert_eq!(
            slug_on("places", "2040-01-01").as_deref(),
            Some("example-town-2")
        );
        // Before the first span: nothing. An unknown track: nothing.
        assert_eq!(value(&t, "places", "2009-12-31"), None);
        assert_eq!(value(&t, "nowhere", "2012-01-01"), None);
        // A group's span before the group, from its first month up to its `to`.
        assert_eq!(
            slug_on("names", "2011-02-28").as_deref(),
            Some("person-name-a")
        );
        assert_eq!(slug_on("names", "2011-03-01").as_deref(), Some("nick-a"));
        assert_eq!(slug_on("names", "2011-08-31").as_deref(), Some("nick-a"));
        assert_eq!(
            slug_on("names", "2011-09-01").as_deref(),
            Some("person-name-a")
        );
        // The group with no `from` runs from the start.
        assert_eq!(
            slug_on("names", "1990-01-01").as_deref(),
            Some("person-name-a")
        );
        // Inside the second group: its span, then the group (no slug) again.
        assert_eq!(slug_on("names", "2013-01-01").as_deref(), Some("nick-a"));
        let g = value(&t, "names", "2014-01-01").expect("covered");
        assert_eq!((g.slug, g.redacted), (None, true));
        // The meta row's `covering` is the value's display.
        let d = When::parse("2011-05").expect("a date");
        assert_eq!(
            covering(&t, "names", d),
            value_on(&t, "names", d).map(|v| v.display)
        );
    }

    #[test]
    fn dates() {
        assert_eq!(
            When::parse("2019-03").map(|d| d.text(false)),
            Some("Mar 2019".into())
        );
        assert!(When::parse("2019-13").is_none());
        assert!(When::parse("19").is_none());
    }
}
