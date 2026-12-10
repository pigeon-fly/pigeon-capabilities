//! A chart's spec: the TOML body of a ```` ```chart ```` fence, parsed ([`parse`]).
//!
//! Every problem it reports is at a line of the body, counted from 1, in a file with an empty
//! path; [`crate::relocate`] moves them into the post.

use pigeon_kit::problem::{Problem, Problems};
use pigeon_web::markdown::line_of;
use serde::{Deserialize, Serialize};
use toml::Spanned;

use crate::codes;
use crate::format::Format;

/// What a chart draws its rows as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A line through the points, each point a dot.
    #[default]
    Line,
    /// The points as dots, with a trace of smaller dots between them.
    Dots,
}

/// The big number over the plot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Headline {
    /// The change from row `from` to row `to` (named by `x`), drawn as an arrow beside the plot.
    Delta {
        from: String,
        to: String,
        /// A line under the number; may be empty.
        note: String,
    },
    /// A value of the reader's (an average, say), drawn as a dotted line across the plot.
    Value { label: String, value: f64 },
}

/// A labelled dashed line at one row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    /// The row's `x`.
    pub at: String,
    pub label: String,
}

/// Where a chart's rows come from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rows {
    /// A CSV file, by its path under `content/` (`charts/visits.csv`).
    Source(String),
    /// CSV written in the spec.
    Data(String),
}

/// The lines of the body a spec's parts were written on (0: not written), so later problems
/// can point at them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Lines {
    pub x: u32,
    pub y: u32,
    pub headline: u32,
    pub markers: Vec<u32>,
    pub zones: u32,
    pub ticks: u32,
    pub source: u32,
    /// The line of the body the first line of `data` is on.
    pub data: u32,
}

/// A chart, as written: what to draw and from which rows.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub title: String,
    pub kind: Kind,
    /// The column the rows are named by, left to right.
    pub x: String,
    /// The column of values.
    pub y: String,
    pub format: Format,
    /// After each value (`BPM`, `points`); may be empty.
    pub unit: String,
    /// The y axis' bounds; unset, from zero (or the lowest value, if below) to the highest.
    pub range: Option<(f64, f64)>,
    pub headline: Option<Headline>,
    pub markers: Vec<Marker>,
    /// Up to four ascending thresholds: a value at or over the k-th is in zone k + 1. The top
    /// zone is the full accent, each lower one fainter.
    pub zones: Vec<f64>,
    /// Whether the highest point is labelled.
    pub peak: bool,
    /// The rows (by `x`) named under the plot; none, no x labels.
    pub ticks: Vec<String>,
    /// Under the chart; may be empty.
    pub caption: String,
    pub rows: Rows,
    pub(crate) lines: Lines,
}

impl Spec {
    /// A spec with nothing but its title, kind and columns, and empty inline rows: for a caller
    /// that has its rows already ([`crate::Chart::new`]).
    pub fn new(
        title: impl Into<String>,
        kind: Kind,
        x: impl Into<String>,
        y: impl Into<String>,
    ) -> Spec {
        Spec {
            title: title.into(),
            kind,
            x: x.into(),
            y: y.into(),
            format: Format::Count,
            unit: String::new(),
            range: None,
            headline: None,
            markers: Vec::new(),
            zones: Vec::new(),
            peak: false,
            ticks: Vec::new(),
            caption: String::new(),
            rows: Rows::Data(String::new()),
            lines: Lines::default(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    title: String,
    kind: Kind,
    x: Spanned<String>,
    y: Spanned<String>,
    #[serde(default)]
    format: Format,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    range: Option<Spanned<Vec<f64>>>,
    #[serde(default)]
    headline: Option<Spanned<RawHeadline>>,
    #[serde(default)]
    markers: Vec<Spanned<Marker>>,
    #[serde(default)]
    zones: Option<Spanned<Vec<f64>>>,
    #[serde(default)]
    peak: bool,
    #[serde(default)]
    ticks: Option<Spanned<Vec<String>>>,
    #[serde(default)]
    caption: String,
    #[serde(default)]
    source: Option<Spanned<String>>,
    #[serde(default)]
    data: Option<Spanned<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHeadline {
    #[serde(default)]
    delta: Option<Vec<String>>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    value: Option<f64>,
}

/// Parses a fence's body. Problems: `web.charts.parse` (not TOML, an unknown key or kind, a
/// `range` that is not `[min, max]` with min below max, a `headline` that is neither
/// `{ delta = ["a", "b"], note? }` nor `{ label?, value }`) and `web.charts.source` (both
/// `source` and `data`, or neither).
pub fn parse(body: &str) -> Result<Spec, Problems> {
    let raw: Raw = toml::from_str(body).map_err(|e| {
        Problems::one(
            Problem::error(
                codes::PARSE,
                format!("the chart does not parse: {}", e.message().trim()),
            )
            .at_file("", e.span().map_or(0, |s| line_of(body, s.start)), 0),
        )
    })?;
    let mut problems = Problems::new();
    let line = |at: usize| line_of(body, at);
    let mut lines = Lines {
        x: line(raw.x.span().start),
        y: line(raw.y.span().start),
        ..Lines::default()
    };

    let range = match &raw.range {
        None => None,
        Some(r) => match r.get_ref().as_slice() {
            [lo, hi] if lo.is_finite() && hi.is_finite() && lo < hi => Some((*lo, *hi)),
            _ => {
                problems.push(
                    Problem::error(
                        codes::PARSE,
                        "range is `[min, max]`, two numbers, the first the smaller",
                    )
                    .at_file("", line(r.span().start), 0),
                );
                None
            }
        },
    };

    let headline = match &raw.headline {
        None => None,
        Some(h) => {
            lines.headline = line(h.span().start);
            let at = lines.headline;
            let h = h.get_ref();
            let mut wrong = |message: &str| {
                problems.push(Problem::error(codes::PARSE, message).at_file("", at, 0));
                None
            };
            match (&h.delta, h.value) {
                (Some(_), Some(_)) => wrong("headline is a `delta` or a `value`, not both"),
                (Some(d), None) => {
                    if h.label.is_some() {
                        wrong("a delta headline takes `note`, not `label`")
                    } else if let [from, to] = d.as_slice() {
                        Some(Headline::Delta {
                            from: from.clone(),
                            to: to.clone(),
                            note: h.note.clone().unwrap_or_default(),
                        })
                    } else {
                        wrong("delta is `[\"<x from>\", \"<x to>\"]`, two rows")
                    }
                }
                (None, Some(value)) => {
                    if h.note.is_some() {
                        wrong("a value headline takes `label`, not `note`")
                    } else if !value.is_finite() {
                        wrong("the headline's value is not a number")
                    } else {
                        Some(Headline::Value {
                            label: h.label.clone().unwrap_or_default(),
                            value,
                        })
                    }
                }
                (None, None) => wrong(
                    "headline is `{ delta = [\"<x from>\", \"<x to>\"] }` or `{ label = \"…\", value = N }`",
                ),
            }
        }
    };

    lines.markers = raw.markers.iter().map(|m| line(m.span().start)).collect();
    lines.zones = raw.zones.as_ref().map_or(0, |z| line(z.span().start));
    lines.ticks = raw.ticks.as_ref().map_or(0, |t| line(t.span().start));

    let rows = match (&raw.source, &raw.data) {
        (Some(s), None) => {
            lines.source = line(s.span().start);
            Some(Rows::Source(s.get_ref().clone()))
        }
        (None, Some(d)) => {
            let start = d.span().start;
            // A multi-line string drops the newline right after its opening quotes.
            let rest = body.get(start..).unwrap_or("");
            let skipped = ["\"\"\"\n", "\"\"\"\r\n", "'''\n", "'''\r\n"]
                .iter()
                .any(|q| rest.starts_with(q));
            lines.data = line(start) + u32::from(skipped);
            Some(Rows::Data(d.get_ref().clone()))
        }
        (Some(s), Some(_)) => {
            problems.push(
                Problem::error(
                    codes::SOURCE,
                    "a chart takes its rows from `source` or `data`, not both",
                )
                .at_file("", line(s.span().start), 0),
            );
            None
        }
        (None, None) => {
            problems.push(
                Problem::error(
                    codes::SOURCE,
                    "a chart needs its rows: `source = \"charts/<name>.csv\"` (under content/) or `data = \"\"\"<csv>\"\"\"`",
                )
                .at_file("", 1, 0),
            );
            None
        }
    };

    let Some(rows) = rows else {
        return Err(problems);
    };
    problems.check()?;
    Ok(Spec {
        title: raw.title,
        kind: raw.kind,
        x: raw.x.into_inner(),
        y: raw.y.into_inner(),
        format: raw.format,
        unit: raw.unit,
        range,
        headline,
        markers: raw.markers.into_iter().map(Spanned::into_inner).collect(),
        zones: raw.zones.map(Spanned::into_inner).unwrap_or_default(),
        peak: raw.peak,
        ticks: raw.ticks.map(Spanned::into_inner).unwrap_or_default(),
        caption: raw.caption,
        rows,
        lines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = "title = \"Visits per month\"\nkind = \"line\"\nx = \"month\"\ny = \"visits\"\ndata = \"\"\"\nmonth,visits\nJan,3\n\"\"\"\n";

    fn first_line(p: &Problems) -> u32 {
        match p.iter().next().and_then(|p| p.at.clone()) {
            Some(pigeon_kit::problem::Location::File { line, .. }) => line,
            _ => 0,
        }
    }

    #[test]
    fn a_spec_parses() {
        let s = parse(BODY).expect("parses");
        assert_eq!(s.kind, Kind::Line);
        assert_eq!(s.rows, Rows::Data("month,visits\nJan,3\n".into()));
        assert_eq!(s.lines.data, 6);
        assert_eq!(s.lines.y, 4);
    }

    #[test]
    fn an_unknown_key_or_kind_is_a_parse_problem_at_its_line() {
        let p = parse(&format!("{BODY}colour = \"red\"\n")).expect_err("unknown key");
        assert!(p.has("web.charts.parse"), "{p}");
        assert_eq!(first_line(&p), 9, "{p}");
        let p = parse(&BODY.replace("\"line\"", "\"bars\"")).expect_err("unknown kind");
        assert!(p.has("web.charts.parse"), "{p}");
        assert_eq!(first_line(&p), 2, "{p}");
    }

    #[test]
    fn headlines_and_ranges_are_checked() {
        let p = parse(&format!("{BODY}headline = {{ delta = [\"Jan\"] }}\n")).expect_err("one");
        assert!(p.has("web.charts.parse"), "{p}");
        let p = parse(&format!("{BODY}range = [5, 1]\n")).expect_err("backwards");
        assert!(p.has("web.charts.parse"), "{p}");
        let s = parse(&format!(
            "{BODY}headline = {{ label = \"Avg.\", value = 2 }}\n"
        ))
        .expect("value");
        assert_eq!(
            s.headline,
            Some(Headline::Value {
                label: "Avg.".into(),
                value: 2.0
            })
        );
    }

    #[test]
    fn rows_come_from_one_place() {
        let p = parse(&format!("{BODY}source = \"charts/a.csv\"\n")).expect_err("both");
        assert!(p.has("web.charts.source"), "{p}");
        let p = parse("title = \"T\"\nkind = \"dots\"\nx = \"a\"\ny = \"b\"\n").expect_err("none");
        assert!(p.has("web.charts.source"), "{p}");
    }
}
