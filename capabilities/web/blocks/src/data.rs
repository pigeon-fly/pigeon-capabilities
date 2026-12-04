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

const DASH: &str = "<span class=\"muted\">–</span>";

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

/// One value as HTML, in `format`. `now_ms` lets `ago` say "12 min ago"; without it, `ago`
/// shows the time (a public site is static, so it has no now).
pub fn format_value(v: Option<&Value>, format: Format, now_ms: Option<i64>) -> String {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return DASH.into();
    };
    match format {
        Format::Text => esc(&text_of(v)),
        Format::Count => number(v).map_or_else(|| esc(&text_of(v)), |n| grouped(n.round() as i64)),
        Format::Bytes => number(v).map_or_else(|| esc(&text_of(v)), bytes),
        Format::Duration => {
            number(v).map_or_else(|| esc(&text_of(v)), |n| duration(n.round() as i64))
        }
        Format::Time | Format::Date | Format::Ago => match time_ms(v) {
            None => esc(&text_of(v)),
            Some(ms) => {
                let iso = format_time(ms);
                let shown = match format {
                    Format::Date => iso.get(..10).unwrap_or(&iso).to_owned(),
                    Format::Ago if now_ms.is_some() => {
                        let d = now_ms.unwrap_or(ms) - ms;
                        if d < 0 {
                            format!("in {}", duration(-d))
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
                format!("<time datetime=\"{}\">{}</time>", esc(&iso), esc(&shown))
            }
        },
        Format::State => {
            let word = text_of(v);
            format!(
                "<span class=\"state state-{}\">{}</span>",
                tone(&word),
                esc(&word.replace('_', " "))
            )
        }
        Format::Money => number(v).map_or_else(
            || esc(&text_of(v)),
            |n| {
                let cents = (n * 100.0).round() as i64;
                let sign = if cents < 0 { "-" } else { "" };
                format!(
                    "{sign}${}.{:02}",
                    grouped((cents / 100).abs()),
                    (cents % 100).abs()
                )
            },
        ),
        Format::Percent => number(v).map_or_else(
            || esc(&text_of(v)),
            |n| {
                let r = (n * 10.0).round() / 10.0;
                format!("{r}%")
            },
        ),
        Format::Code => format!("<code>{}</code>", esc(&text_of(v))),
        Format::Link => {
            let t = text_of(v);
            if safe_link(&t) {
                anchor(&t, &t, None)
            } else {
                esc(&t)
            }
        }
        Format::Bool => match v {
            Value::Bool(true) => "yes".into(),
            Value::Bool(false) => "no".into(),
            other => esc(&text_of(other)),
        },
    }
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

fn empty_line(empty: &str) -> String {
    let words = if empty.is_empty() {
        "Nothing yet."
    } else {
        empty
    };
    format!("<p class=\"empty muted\">{}</p>", esc(words))
}

/// `stat`: one value, large.
pub fn stat(
    answer: &Value,
    path: &str,
    label: &str,
    format: Option<Format>,
    now: Option<i64>,
) -> String {
    format!(
        "<div class=\"block stat\"><span class=\"stat-value\">{}</span>{}</div>",
        format_value(field(answer, path), format.unwrap_or(Format::Count), now),
        if label.is_empty() {
            String::new()
        } else {
            format!("<span class=\"stat-label\">{}</span>", esc(label))
        }
    )
}

/// `table`: rows under columns.
pub fn table(
    answer: &Value,
    rows: &str,
    columns: &[Column],
    empty: &str,
    now: Option<i64>,
) -> String {
    let rows = items(answer, rows);
    if rows.is_empty() {
        return format!("<div class=\"block table\">{}</div>", empty_line(empty));
    }
    let mut o = String::from("<div class=\"block table\"><table>\n<thead><tr>");
    for c in columns {
        o.push_str(&format!("<th scope=\"col\">{}</th>", esc(&label_of(c))));
    }
    o.push_str("</tr></thead>\n<tbody>\n");
    for r in rows {
        o.push_str("<tr>");
        for c in columns {
            o.push_str(&format!(
                "<td>{}</td>",
                format_value(field(r, &c.field), c.format.unwrap_or_default(), now)
            ));
        }
        o.push_str("</tr>\n");
    }
    o.push_str("</tbody></table></div>");
    o
}

/// `list`: items, each a title and an optional detail line.
pub fn list(answer: &Value, at: &str, title: &str, detail: Option<&str>, empty: &str) -> String {
    let rows = items(answer, at);
    if rows.is_empty() {
        return format!("<div class=\"block list\">{}</div>", empty_line(empty));
    }
    let mut o = String::from("<ul class=\"block list\">\n");
    for r in rows {
        o.push_str(&format!(
            "<li><span class=\"list-title\">{}</span>",
            format_value(field(r, title), Format::Text, None)
        ));
        if let Some(d) = detail {
            o.push_str(&format!(
                "<span class=\"list-detail muted\">{}</span>",
                format_value(field(r, d), Format::Text, None)
            ));
        }
        o.push_str("</li>\n");
    }
    o.push_str("</ul>");
    o
}

/// `status`: a state word with its colour, and a line.
pub fn status(answer: &Value, path: &str, label: &str, detail: Option<&str>) -> String {
    let mut o = String::from("<div class=\"block status\">");
    if !label.is_empty() {
        o.push_str(&format!(
            "<span class=\"status-label\">{}</span> ",
            esc(label)
        ));
    }
    o.push_str(&format_value(field(answer, path), Format::State, None));
    if let Some(d) = detail
        .and_then(|d| field(answer, d))
        .filter(|v| !v.is_null())
    {
        o.push_str(&format!(
            "<p class=\"status-detail muted\">{}</p>",
            esc(&text_of(d))
        ));
    }
    o.push_str("</div>");
    o
}

/// `keyvalue`: labelled values from one answer.
pub fn keyvalue(answer: &Value, rows: &[Column], now: Option<i64>) -> String {
    let mut o = String::from("<dl class=\"block keyvalue\">\n");
    for c in rows {
        o.push_str(&format!(
            "<dt>{}</dt><dd>{}</dd>\n",
            esc(&label_of(c)),
            format_value(field(answer, &c.field), c.format.unwrap_or_default(), now)
        ));
    }
    o.push_str("</dl>");
    o
}

fn shown(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// `diff`: two values side by side, before and after.
pub fn diff(answer: &Value, before: &str, after: &str) -> String {
    let (b, a) = (shown(field(answer, before)), shown(field(answer, after)));
    let changed = if a == b { "same" } else { "changed" };
    format!(
        "<div class=\"block diff diff-{changed}\"><div class=\"diff-before\"><span class=\"diff-label\">Before</span><pre>{}</pre></div><div class=\"diff-after\"><span class=\"diff-label\">After</span><pre>{}</pre></div></div>",
        esc(&b),
        esc(&a)
    )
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
    let points: Vec<(String, f64)> = items(answer, series)
        .into_iter()
        .filter_map(|p| Some((text_of(field(p, x)?), number(field(p, y)?)?)))
        .collect();
    if points.is_empty() {
        return format!("<div class=\"block chart\">{}</div>", empty_line(""));
    }
    let (w, h, pad) = (600.0_f64, 200.0_f64, 8.0_f64);
    let max = points.iter().map(|p| p.1).fold(0.0_f64, f64::max);
    let max = if max <= 0.0 { 1.0 } else { max };
    let n = points.len() as f64;
    let step = (w - 2.0 * pad) / n;
    let yv = |v: f64| h - pad - (v.max(0.0) / max) * (h - 2.0 * pad);
    let mut svg = format!(
        "<svg class=\"chart-svg\" viewBox=\"0 0 {w} {h}\" role=\"img\" aria-hidden=\"true\">"
    );
    match kind {
        ChartKind::Bar => {
            for (i, (label, v)) in points.iter().enumerate() {
                let x0 = pad + step * i as f64 + step * 0.1;
                let top = yv(*v);
                svg.push_str(&format!(
                    "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\"><title>{}: {}</title></rect>",
                    x0,
                    top,
                    step * 0.8,
                    (h - pad - top).max(0.0),
                    esc(label),
                    esc(&strip(&format_value(Some(&Value::from(*v)), format.unwrap_or(Format::Count), None)))
                ));
            }
        }
        ChartKind::Line => {
            let pts: Vec<String> = points
                .iter()
                .enumerate()
                .map(|(i, (_, v))| format!("{:.1},{:.1}", pad + step * (i as f64 + 0.5), yv(*v)))
                .collect();
            svg.push_str(&format!(
                "<polyline fill=\"none\" points=\"{}\"/>",
                pts.join(" ")
            ));
        }
    }
    svg.push_str("</svg>");
    let mut table = String::from("<table class=\"sr\"><tbody>");
    for (label, v) in &points {
        table.push_str(&format!(
            "<tr><th scope=\"row\">{}</th><td>{}</td></tr>",
            esc(label),
            format_value(
                Some(&Value::from(*v)),
                format.unwrap_or(Format::Count),
                None
            )
        ));
    }
    table.push_str("</tbody></table>");
    format!("<figure class=\"block chart\">{svg}{table}</figure>")
}

fn strip(html: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            c if !tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
}

/// A console panel's block, drawn from its read tool's answer. A `timeline` block draws the
/// answer's items with [`crate::timeline`].
pub fn render_console(block: &ConsoleBlock, answer: &Value, now: Option<i64>) -> String {
    match block {
        ConsoleBlock::Stat {
            field: f,
            label,
            format,
            ..
        } => stat(answer, f, label, *format, now),
        ConsoleBlock::Table {
            rows,
            columns,
            empty,
            ..
        } => table(answer, rows, columns, empty, now),
        ConsoleBlock::List {
            items,
            title,
            detail,
            empty,
            ..
        } => list(answer, items, title, detail.as_deref(), empty),
        ConsoleBlock::Status {
            field: f,
            label,
            detail,
            ..
        } => status(answer, f, label, detail.as_deref()),
        ConsoleBlock::KeyValue { rows, .. } => keyvalue(answer, rows, now),
        ConsoleBlock::Diff { before, after, .. } => diff(answer, before, after),
        ConsoleBlock::Chart {
            series,
            x,
            y,
            kind,
            format,
            ..
        } => chart(answer, series, x, y, *kind, *format),
        ConsoleBlock::Timeline { items, .. } => {
            crate::timeline::render_items(field(answer, items).unwrap_or(&Value::Null), false)
        }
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
        assert_eq!(format_value(None, Format::Text, None), DASH);
    }

    #[test]
    fn fields() {
        let v = json!({ "a": { "b": [1, { "c": 2 }] } });
        assert_eq!(field(&v, "a.b.1.c"), Some(&json!(2)));
        assert_eq!(field(&v, "a.x"), None);
    }
}
