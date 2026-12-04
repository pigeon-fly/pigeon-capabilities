//! The `timeline` block: dated events, spans and groups of spans on one spine, in tracks
//! (from the platform's `timeline` template: its file format `content/timeline.toml`, its
//! checks, its date rules and its redactions, now a block any page can hold).
//!
//! Dates are strings, `"YYYY"`, `"YYYY-MM"` or `"YYYY-MM-DD"`, keeping the precision written. A
//! span's `to` is when the next thing began (exclusive); a span with no `to` is ongoing.
//!
//! The page reads in order with no script: the newest first, each item with its track's colour
//! class. With scripts, the key's switches show and hide tracks (`TIMELINE_JS`); without, the
//! key is a static legend and every track that is not `off` is shown.
//!
//! A `redact` text is never written: it is drawn as a bar, with "redacted" for screen readers.

use pigeon_kit::{Problem, Problems};
use pigeon_web::html::{esc, href, safe_link};
use pigeon_web::markdown::line_of;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use toml::Spanned;

use crate::codes;

/// A date as written: a year, and maybe a month, and maybe a day.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct When {
    pub year: u16,
    pub month: Option<u8>,
    pub day: Option<u8>,
}

const SHORT: [&str; 12] = [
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

/// One item on the spine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
}

/// A track, for the key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub label: String,
    pub colour: String,
    /// `fixed`, `on` or `off`.
    pub toggle: String,
}

/// A whole timeline: its tracks and every item.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    pub tracks: Vec<Track>,
    pub items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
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
    span: Vec<Spanned<RawSpan>>,
}

/// Parses a timeline file (`timeline@1`'s format) and checks it: the timeline, or every problem,
/// each at `file` and its line (`web.blocks.timeline`).
pub fn parse(file: &str, text: &str) -> Result<Timeline, Problems> {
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
    let mut ids = std::collections::BTreeSet::new();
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
        let _ = (&t.inside, &t.group_label, &t.child_label);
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
        timeline.tracks.push(Track {
            id: t.id.clone(),
            label: t.label.clone(),
            colour: t.colour.clone(),
            toggle,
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
        let span_of = |raw: &Spanned<RawSpan>, push: &mut dyn FnMut(usize, String)| {
            let at = raw.span().start;
            let r = raw.get_ref();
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
            }
        };
        for e in &t.event {
            let at = e.span().start;
            let r = e.get_ref();
            link(at, &r.href, &mut push);
            if let Some(d) = date(at, "date", &Some(r.date.clone()), &mut push) {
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
                    children: Vec::new(),
                });
            }
        }
        for s in &t.span {
            let item = span_of(s, &mut push);
            timeline.items.push(item);
        }
        for g in &t.group {
            let at = g.span().start;
            let r = g.get_ref();
            let from = date(at, "from", &r.from, &mut push);
            let to = date(at, "to", &r.to, &mut push);
            let _ = &r.gap_label;
            let children: Vec<Item> = r.span.iter().map(|s| span_of(s, &mut push)).collect();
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
            });
        }
    }
    out.into_result(timeline)
}

/// Text with every occurrence of `redact` drawn as a bar; the text itself is never written.
fn text(s: &str, redact: &Option<String>) -> String {
    const REDACTED: &str =
        "<span class=\"tl-redact\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span>";
    match redact.as_deref().filter(|r| !r.is_empty()) {
        Some(r) => s.split(r).map(esc).collect::<Vec<_>>().join(REDACTED),
        None => esc(s),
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
    let label = text(&i.label, &i.redact);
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
            text(sub, &i.redact)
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
pub fn render_items(items: &Value, scripts: bool) -> String {
    let items: Vec<Item> = serde_json::from_value(items.clone()).unwrap_or_default();
    let mut tracks: Vec<Track> = Vec::new();
    for i in &items {
        if !tracks.iter().any(|t| t.id == i.track) {
            tracks.push(Track {
                id: i.track.clone(),
                label: i.track.clone(),
                colour: i.colour.clone(),
                toggle: "fixed".into(),
            });
        }
    }
    render(&Timeline { tracks, items }, None, None, scripts)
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
