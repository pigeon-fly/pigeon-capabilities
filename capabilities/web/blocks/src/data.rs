//! Data blocks: `stat`, `table`, `list`, `status`, `keyvalue`, `diff` and `chart` (design.md,
//! "How it is built": "Data blocks are site blocks with a live source"). The same renderers
//! draw a public site's block, whose data is written in its content file, and a console
//! panel's block ([`pigeon_kit::console::Block`]), whose data is a read tool's answer.
//!
//! Script-free: a chart is an inline SVG with a table for screen readers. A field the answer
//! lacks renders as a muted dash, never as a problem: the answer is data, not the site's code.

use pigeon_kit::console::{Block as ConsoleBlock, ChartKind, Column, Format};
use pigeon_kit::env::{DAY_MS, HOUR_MS, MINUTE_MS, SECOND_MS, format_time, parse_time};
use pigeon_web::html::{anchor, esc, safe_link};
use serde_json::Value;

/// A dotted path in a value: `a.b`, `rows.0.name`; empty is the value itself.
pub fn field<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return Some(v);
    }
    path.split('.').try_fold(v, |v, part| match v {
        Value::Object(m) => m.get(part),
        Value::Array(a) => part.parse::<usize>().ok().and_then(|i| a.get(i)),
        _ => None,
    })
}

const DASH: &str = "–";

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// `1234567` as `1,234,567`.
pub fn grouped(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// A size in the largest unit it fills: `1.5 GiB`, `512 B`.
pub fn bytes(n: f64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut v = n.abs();
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    let sign = if n < 0.0 { "-" } else { "" };
    if u == 0 || v >= 10.0 {
        format!("{sign}{} {}", v.round(), UNITS[u])
    } else {
        format!("{sign}{:.1} {}", v, UNITS[u])
    }
}

/// Milliseconds as `2d3h`, `1h30m`, `45s`, `120ms`.
pub fn duration(ms: i64) -> String {
    let ms = ms.max(0);
    if ms < SECOND_MS {
        return format!("{ms}ms");
    }
    let parts = [
        (ms / DAY_MS, "d"),
        (ms % DAY_MS / HOUR_MS, "h"),
        (ms % HOUR_MS / MINUTE_MS, "m"),
        (ms % MINUTE_MS / SECOND_MS, "s"),
    ];
    let first = parts.iter().position(|(n, _)| *n > 0).unwrap_or(3);
    parts[first..]
        .iter()
        .take(2)
        .filter(|(n, _)| *n > 0)
        .map(|(n, u)| format!("{n}{u}"))
        .collect()
}

fn time_ms(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => parse_time(s).ok(),
        _ => None,
    }
}

/// A state word's tone: `ok`, `info`, `warn`, `bad`, or `neutral`.
pub fn tone(word: &str) -> &'static str {
    match word {
        "ok" | "done" | "succeeded" | "success" | "set" | "active" | "approved" | "landed"
        | "on" | "healthy" | "complete" | "completed" => "ok",
        "running" | "pending" | "waiting" | "queued" | "started" | "info" | "proposed" => "info",
        "warn" | "warning" | "expires_soon" | "stale" | "paused" | "held" | "degraded" => "warn",
        "failed" | "error" | "missing" | "refused" | "denied" | "expired" | "revoked" | "bad"
        | "off" => "bad",
        _ => "neutral",
    }
}

/// One value as it is shown: its words, and what they are. The one place a value is put into
/// words ([`shown`]): the page's HTML ([`Shown::html`]) and a console's contract for other
/// clients (`web.console::contract`) both come from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    /// The answer has nothing here: a dash.
    Missing,
    Text(String),
    /// A moment, in Unix milliseconds, and its words.
    Time {
        ms: i64,
        text: String,
    },
    /// A state word in words, with its [`tone`].
    State {
        text: String,
        tone: &'static str,
    },
    Code(String),
    /// A link that is safe to write ([`safe_link`]); one that is not is [`Shown::Text`].
    Link(String),
}

impl Shown {
    /// Its words.
    pub fn text(&self) -> &str {
        match self {
            Shown::Missing => DASH,
            Shown::Text(t) | Shown::Code(t) | Shown::Link(t) => t,
            Shown::Time { text, .. } | Shown::State { text, .. } => text,
        }
    }

    /// As HTML, escaped.
    pub fn html(&self) -> String {
        let text = esc(self.text());
        match self {
            Shown::Missing => format!("<span class=\"muted\">{text}</span>"),
            Shown::Text(_) => text,
            Shown::Time { ms, .. } => {
                format!(
                    "<time datetime=\"{}\">{text}</time>",
                    esc(&format_time(*ms))
                )
            }
            Shown::State { tone, .. } => {
                format!("<span class=\"state state-{tone}\">{text}</span>")
            }
            Shown::Code(_) => format!("<code>{text}</code>"),
            Shown::Link(l) => anchor(l, l, None),
        }
    }
}

/// One value in `format`. `now_ms` lets `ago` say "12 min ago"; without it, `ago` shows the
/// time (a public site is static, so it has no now).
pub fn shown(v: Option<&Value>, format: Format, now_ms: Option<i64>) -> Shown {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return Shown::Missing;
    };
    let numeric = |f: &dyn Fn(f64) -> String| Shown::Text(number(v).map_or_else(|| text_of(v), f));
    match format {
        Format::Text => Shown::Text(text_of(v)),
        Format::Count => numeric(&|n| grouped(n.round() as i64)),
        Format::Bytes => numeric(&bytes),
        Format::Duration => numeric(&|n| duration(n.round() as i64)),
        Format::Time | Format::Date | Format::Ago => match time_ms(v) {
            None => Shown::Text(text_of(v)),
            Some(ms) => {
                let iso = format_time(ms);
                let text = match format {
                    Format::Date => iso.get(..10).unwrap_or(&iso).to_owned(),
                    Format::Ago if now_ms.is_some() => {
                        let d = now_ms.unwrap_or(ms).saturating_sub(ms);
                        if d < 0 {
                            format!("in {}", duration(d.saturating_neg()))
                        } else if d < MINUTE_MS {
                            "just now".into()
                        } else {
                            format!("{} ago", duration(d))
                        }
                    }
                    _ => iso
                        .get(..16)
                        .map_or_else(|| iso.clone(), |s| format!("{} UTC", s.replace('T', " "))),
                };
                Shown::Time { ms, text }
            }
        },
        Format::State => {
            let word = text_of(v);
            Shown::State {
                tone: tone(&word),
                text: word.replace('_', " "),
            }
        }
        Format::Money => numeric(&|n| {
            let cents = (n * 100.0).round() as i64;
            let sign = if cents < 0 { "-" } else { "" };
            format!(
                "{sign}${}.{:02}",
                grouped((cents / 100).abs()),
                (cents % 100).abs()
            )
        }),
        Format::Percent => numeric(&|n| format!("{}%", (n * 10.0).round() / 10.0)),
        Format::Code => Shown::Code(text_of(v)),
        Format::Link => {
            let t = text_of(v);
            if safe_link(&t) {
                Shown::Link(t)
            } else {
                Shown::Text(t)
            }
        }
        Format::Bool => Shown::Text(match v {
            Value::Bool(true) => "yes".into(),
            Value::Bool(false) => "no".into(),
            other => text_of(other),
        }),
    }
}

/// One value as HTML, in `format` ([`shown`]).
pub fn format_value(v: Option<&Value>, format: Format, now_ms: Option<i64>) -> String {
    shown(v, format, now_ms).html()
}

/// Whether a column in `format` holds figures, set flush right.
pub fn numeric(format: Format) -> bool {
    matches!(
        format,
        Format::Count | Format::Bytes | Format::Duration | Format::Money | Format::Percent
    )
}

fn label_of(c: &Column) -> String {
    c.label.clone().unwrap_or_else(|| c.field.clone())
}

fn items<'a>(answer: &'a Value, at: &str) -> Vec<&'a Value> {
    match field(answer, at) {
        Some(Value::Array(a)) => a.iter().collect(),
        _ => Vec::new(),
    }
}

/// What an empty block says: its own words, or "Nothing yet.".
pub fn empty_words(empty: &str) -> &str {
    if empty.is_empty() {
        "Nothing yet."
    } else {
        empty
    }
}

fn empty_line(empty: &str) -> String {
    format!("<p class=\"empty muted\">{}</p>", esc(empty_words(empty)))
}

/// A console panel's block with its values put into words ([`shown`]), before it is HTML or a
/// client's: what [`render_console`] draws for every block but `timeline`, whose HTML is
/// [`crate::timeline`]'s own.
#[derive(Clone, Debug, PartialEq)]
pub enum Resolved {
    Stat {
        label: String,
        value: Shown,
    },
    Status {
        label: String,
        value: Shown,
        detail: Option<String>,
    },
    Table {
        columns: Vec<Heading>,
        rows: Vec<Vec<Shown>>,
        empty: String,
    },
    List {
        /// Each item's title and its detail line, when the block has one.
        items: Vec<(Shown, Option<Shown>)>,
        empty: String,
    },
    KeyValue {
        rows: Vec<(String, Shown)>,
    },
    Diff {
        before: String,
        after: String,
    },
    Chart {
        kind: ChartKind,
        points: Vec<Point>,
    },
    Timeline {
        items: Vec<crate::timeline::Event>,
    },
}

/// A table column's heading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heading {
    pub label: String,
    /// Its values are figures ([`numeric`]).
    pub numeric: bool,
}

/// A chart's point: its label under the axis, its value, and the value in words.
#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    pub x: String,
    pub y: f64,
    pub label: String,
}

/// `block` with `answer`'s values in it, in words.
pub fn resolve(block: &ConsoleBlock, answer: &Value, now: Option<i64>) -> Resolved {
    match block {
        ConsoleBlock::Stat {
            field: f,
            label,
            format,
            ..
        } => resolve_stat(answer, f, label, *format, now),
        ConsoleBlock::Table {
            rows,
            columns,
            empty,
            ..
        } => resolve_table(answer, rows, columns, empty, now),
        ConsoleBlock::List {
            items,
            title,
            detail,
            empty,
            ..
        } => resolve_list(answer, items, title, detail.as_deref(), empty),
        ConsoleBlock::Status {
            field: f,
            label,
            detail,
            ..
        } => resolve_status(answer, f, label, detail.as_deref()),
        ConsoleBlock::KeyValue { rows, .. } => resolve_keyvalue(answer, rows, now),
        ConsoleBlock::Diff { before, after, .. } => resolve_diff(answer, before, after),
        ConsoleBlock::Chart {
            series,
            x,
            y,
            kind,
            format,
            ..
        } => resolve_chart(answer, series, x, y, *kind, *format),
        ConsoleBlock::Timeline { items, .. } => Resolved::Timeline {
            items: crate::timeline::events(field(answer, items).unwrap_or(&Value::Null)),
        },
    }
}

fn resolve_stat(
    answer: &Value,
    path: &str,
    label: &str,
    format: Option<Format>,
    now: Option<i64>,
) -> Resolved {
    Resolved::Stat {
        label: label.to_owned(),
        value: shown(field(answer, path), format.unwrap_or(Format::Count), now),
    }
}

fn resolve_table(
    answer: &Value,
    rows: &str,
    columns: &[Column],
    empty: &str,
    now: Option<i64>,
) -> Resolved {
    Resolved::Table {
        columns: columns
            .iter()
            .map(|c| Heading {
                label: label_of(c),
                numeric: numeric(c.format.unwrap_or_default()),
            })
            .collect(),
        rows: items(answer, rows)
            .into_iter()
            .map(|r| {
                columns
                    .iter()
                    .map(|c| shown(field(r, &c.field), c.format.unwrap_or_default(), now))
                    .collect()
            })
            .collect(),
        empty: empty_words(empty).to_owned(),
    }
}

fn resolve_list(
    answer: &Value,
    at: &str,
    title: &str,
    detail: Option<&str>,
    empty: &str,
) -> Resolved {
    Resolved::List {
        items: items(answer, at)
            .into_iter()
            .map(|r| {
                (
                    shown(field(r, title), Format::Text, None),
                    detail.map(|d| shown(field(r, d), Format::Text, None)),
                )
            })
            .collect(),
        empty: empty_words(empty).to_owned(),
    }
}

fn resolve_status(answer: &Value, path: &str, label: &str, detail: Option<&str>) -> Resolved {
    Resolved::Status {
        label: label.to_owned(),
        value: shown(field(answer, path), Format::State, None),
        detail: detail
            .and_then(|d| field(answer, d))
            .filter(|v| !v.is_null())
            .map(text_of),
    }
}

fn resolve_keyvalue(answer: &Value, rows: &[Column], now: Option<i64>) -> Resolved {
    Resolved::KeyValue {
        rows: rows
            .iter()
            .map(|c| {
                (
                    label_of(c),
                    shown(field(answer, &c.field), c.format.unwrap_or_default(), now),
                )
            })
            .collect(),
    }
}

fn resolve_diff(answer: &Value, before: &str, after: &str) -> Resolved {
    Resolved::Diff {
        before: pretty(field(answer, before)),
        after: pretty(field(answer, after)),
    }
}

fn resolve_chart(
    answer: &Value,
    series: &str,
    x: &str,
    y: &str,
    kind: ChartKind,
    format: Option<Format>,
) -> Resolved {
    Resolved::Chart {
        kind,
        points: items(answer, series)
            .into_iter()
            .filter_map(|p| {
                let y = number(field(p, y)?).filter(|y| y.is_finite())?;
                Some(Point {
                    x: text_of(field(p, x)?),
                    y,
                    label: shown(Some(&Value::from(y)), format.unwrap_or(Format::Count), None)
                        .text()
                        .to_owned(),
                })
            })
            .collect(),
    }
}

impl Resolved {
    /// As HTML: what a console panel and a public page's data block both draw. A timeline is
    /// drawn by [`crate::timeline::render_items`], from its items; here, its words alone.
    pub fn html(&self) -> String {
        match self {
            Resolved::Stat { label, value } => format!(
                "<div class=\"block stat\"><span class=\"stat-value\">{}</span>{}</div>",
                value.html(),
                if label.is_empty() {
                    String::new()
                } else {
                    format!("<span class=\"stat-label\">{}</span>", esc(label))
                }
            ),
            Resolved::Status {
                label,
                value,
                detail,
            } => {
                let mut o = String::from("<div class=\"block status\">");
                if !label.is_empty() {
                    o.push_str(&format!(
                        "<span class=\"status-label\">{}</span> ",
                        esc(label)
                    ));
                }
                o.push_str(&value.html());
                if let Some(d) = detail {
                    o.push_str(&format!("<p class=\"status-detail muted\">{}</p>", esc(d)));
                }
                o.push_str("</div>");
                o
            }
            Resolved::Table {
                columns,
                rows,
                empty,
            } => table_html(columns, rows, empty),
            Resolved::List { items, empty } => list_html(items, empty),
            Resolved::KeyValue { rows } => {
                let mut o = String::from("<dl class=\"block keyvalue\">\n");
                for (label, value) in rows {
                    o.push_str(&format!(
                        "<dt>{}</dt><dd>{}</dd>\n",
                        esc(label),
                        value.html()
                    ));
                }
                o.push_str("</dl>");
                o
            }
            Resolved::Diff { before, after } => {
                let changed = if after == before { "same" } else { "changed" };
                format!(
                    "<div class=\"block diff diff-{changed}\"><div class=\"diff-before\"><span class=\"diff-label\">Before</span><pre>{}</pre></div><div class=\"diff-after\"><span class=\"diff-label\">After</span><pre>{}</pre></div></div>",
                    esc(before),
                    esc(after)
                )
            }
            Resolved::Chart { kind, points } => chart_html(*kind, points),
            Resolved::Timeline { items } => {
                let rows: Vec<(Shown, Option<Shown>)> = items
                    .iter()
                    .map(|e| {
                        (
                            Shown::Text(e.title.clone()),
                            e.detail.clone().map(Shown::Text),
                        )
                    })
                    .collect();
                list_html(&rows, empty_words(""))
            }
        }
    }
}

fn table_html(columns: &[Heading], rows: &[Vec<Shown>], empty: &str) -> String {
    if rows.is_empty() {
        return format!("<div class=\"block table\">{}</div>", empty_line(empty));
    }
    let mut o = String::from("<div class=\"block table\"><table>\n<thead><tr>");
    for c in columns {
        o.push_str(&format!("<th scope=\"col\">{}</th>", esc(&c.label)));
    }
    o.push_str("</tr></thead>\n<tbody>\n");
    for r in rows {
        o.push_str("<tr>");
        for v in r {
            o.push_str(&format!("<td>{}</td>", v.html()));
        }
        o.push_str("</tr>\n");
    }
    o.push_str("</tbody></table></div>");
    o
}

fn list_html(items: &[(Shown, Option<Shown>)], empty: &str) -> String {
    if items.is_empty() {
        return format!("<div class=\"block list\">{}</div>", empty_line(empty));
    }
    let mut o = String::from("<ul class=\"block list\">\n");
    for (title, detail) in items {
        o.push_str(&format!(
            "<li><span class=\"list-title\">{}</span>",
            title.html()
        ));
        if let Some(d) = detail {
            o.push_str(&format!(
                "<span class=\"list-detail muted\">{}</span>",
                d.html()
            ));
        }
        o.push_str("</li>\n");
    }
    o.push_str("</ul>");
    o
}

/// `stat`: one value, large.
pub fn stat(
    answer: &Value,
    path: &str,
    label: &str,
    format: Option<Format>,
    now: Option<i64>,
) -> String {
    resolve_stat(answer, path, label, format, now).html()
}

/// `table`: rows under columns.
pub fn table(
    answer: &Value,
    rows: &str,
    columns: &[Column],
    empty: &str,
    now: Option<i64>,
) -> String {
    resolve_table(answer, rows, columns, empty, now).html()
}

/// `list`: items, each a title and an optional detail line.
pub fn list(answer: &Value, at: &str, title: &str, detail: Option<&str>, empty: &str) -> String {
    resolve_list(answer, at, title, detail, empty).html()
}

/// `status`: a state word with its colour, and a line.
pub fn status(answer: &Value, path: &str, label: &str, detail: Option<&str>) -> String {
    resolve_status(answer, path, label, detail).html()
}

/// `keyvalue`: labelled values from one answer.
pub fn keyvalue(answer: &Value, rows: &[Column], now: Option<i64>) -> String {
    resolve_keyvalue(answer, rows, now).html()
}

/// A value whole, for a diff: a string as it is, anything else as indented JSON.
fn pretty(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// `diff`: two values side by side, before and after.
pub fn diff(answer: &Value, before: &str, after: &str) -> String {
    resolve_diff(answer, before, after).html()
}

/// `chart`: a series as an inline SVG (bars or a line), with a table for screen readers.
pub fn chart(
    answer: &Value,
    series: &str,
    x: &str,
    y: &str,
    kind: ChartKind,
    format: Option<Format>,
) -> String {
    resolve_chart(answer, series, x, y, kind, format).html()
}

fn chart_html(kind: ChartKind, points: &[Point]) -> String {
    if points.is_empty() {
        return format!("<div class=\"block chart\">{}</div>", empty_line(""));
    }
    let (w, h, pad) = (600.0_f64, 200.0_f64, 8.0_f64);
    let max = points.iter().map(|p| p.y).fold(0.0_f64, f64::max);
    let max = if max <= 0.0 { 1.0 } else { max };
    let n = points.len() as f64;
    let step = (w - 2.0 * pad) / n;
    let yv = |v: f64| h - pad - (v.max(0.0) / max) * (h - 2.0 * pad);
    let mut svg = format!(
        "<svg class=\"chart-svg\" viewBox=\"0 0 {w} {h}\" role=\"img\" aria-hidden=\"true\">"
    );
    match kind {
        ChartKind::Bar => {
            for (i, p) in points.iter().enumerate() {
                let x0 = pad + step * i as f64 + step * 0.1;
                let top = yv(p.y);
                svg.push_str(&format!(
                    "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\"><title>{}: {}</title></rect>",
                    x0,
                    top,
                    step * 0.8,
                    (h - pad - top).max(0.0),
                    esc(&p.x),
                    esc(&p.label)
                ));
            }
        }
        ChartKind::Line => {
            let pts: Vec<String> = points
                .iter()
                .enumerate()
                .map(|(i, p)| format!("{:.1},{:.1}", pad + step * (i as f64 + 0.5), yv(p.y)))
                .collect();
            svg.push_str(&format!(
                "<polyline fill=\"none\" points=\"{}\"/>",
                pts.join(" ")
            ));
        }
    }
    svg.push_str("</svg>");
    let mut table = String::from("<table class=\"sr\"><tbody>");
    for p in points {
        table.push_str(&format!(
            "<tr><th scope=\"row\">{}</th><td>{}</td></tr>",
            esc(&p.x),
            esc(&p.label)
        ));
    }
    table.push_str("</tbody></table>");
    format!("<figure class=\"block chart\">{svg}{table}</figure>")
}

/// A console panel's block, drawn from its read tool's answer. A `timeline` block draws the
/// answer's items with [`crate::timeline`].
pub fn render_console(block: &ConsoleBlock, answer: &Value, now: Option<i64>) -> String {
    match block {
        ConsoleBlock::Timeline { items, .. } => {
            crate::timeline::render_items(field(answer, items).unwrap_or(&Value::Null), false)
        }
        _ => resolve(block, answer, now).html(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats() {
        let f = |v: Value, fmt| format_value(Some(&v), fmt, Some(1_796_378_400_000));
        assert_eq!(f(json!(1234567), Format::Count), "1,234,567");
        assert_eq!(f(json!(1536), Format::Bytes), "1.5 KiB");
        assert_eq!(f(json!(5_400_000), Format::Duration), "1h30m");
        assert_eq!(f(json!(12.345), Format::Money), "$12.35");
        assert_eq!(f(json!(true), Format::Bool), "yes");
        assert_eq!(
            f(json!("failed"), Format::State),
            "<span class=\"state state-bad\">failed</span>"
        );
        assert_eq!(
            f(json!(1_796_377_680_000_i64), Format::Ago),
            "<time datetime=\"2026-12-04T09:48:00Z\">12m ago</time>"
        );
        assert_eq!(f(json!("javascript:x"), Format::Link), "javascript:x");
        assert_eq!(
            format_value(None, Format::Text, None),
            "<span class=\"muted\">–</span>"
        );
    }

    #[test]
    fn fields() {
        let v = json!({ "a": { "b": [1, { "c": 2 }] } });
        assert_eq!(field(&v, "a.b.1.c"), Some(&json!(2)));
        assert_eq!(field(&v, "a.x"), None);
    }
}
