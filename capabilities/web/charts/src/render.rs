//! A checked chart, drawn: the figure's HTML and the page rules that place its parts
//! ([`render`]), the form a feed carries ([`feed`]) and the text search indexes ([`plain`]).
//!
//! The plot is an SVG at a 680 × 200 viewBox, stretched to the plot's box
//! (`preserveAspectRatio="none"`, strokes that do not scale): gridlines, marker lines, the
//! reference line and the line itself, with classes only. What must stay round or readable at
//! any width (the dots, the labels, the hover cards) is HTML over it, each part placed by a
//! rule of the page's own stylesheet (`.ch<index>-…{left:…%;top:…%}`), never a `style`
//! attribute. Every number is written to two decimals at most, so the same chart always draws
//! the same bytes.

use pigeon_kit::problem::Problems;
use pigeon_web::html::esc;

use crate::format::{Format, short};
use crate::rows::Chart;
use crate::scale::{Scale, scale};
use crate::spec::{Headline, Kind};

/// The SVG's viewBox width.
pub const WIDTH: f64 = 680.0;
/// The SVG's viewBox height.
pub const HEIGHT: f64 = 200.0;

/// A chart drawn, or the problems that stopped it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rendered {
    /// The `<figure class="chart">`; empty when there are problems.
    pub html: String,
    /// Rules for the page's own stylesheet, one per line; empty when there are problems.
    pub css: String,
    /// What a feed carries in its place: the values as a table, and the caption ([`feed`]).
    pub feed: String,
    /// The title and caption as text, for search ([`plain`]).
    pub plain: String,
    pub problems: Problems,
}

/// A coordinate in the viewBox.
fn at(v: f64) -> String {
    short(v)
}

/// A share of the plot as a CSS percentage.
fn pct(share: f64) -> String {
    format!("{}%", short(share * 100.0))
}

/// The zone of `v` among `zones` (1 to `zones.len() + 1`) and its class, `ch-z1` to `ch-z5`,
/// the top zone always `ch-z5`. With no zones, every value is in zone 1, `ch-z5`.
fn zone(zones: &[f64], v: f64) -> (usize, usize) {
    let n = zones.iter().filter(|z| v >= **z).count() + 1;
    (n, n + 4 - zones.len().min(4))
}

/// Draws a checked chart. `index` is its place among the page's charts, so its ids and the
/// classes its rules name (`ch<index>-…`) are the page's alone.
pub fn render(chart: &Chart, index: usize) -> Rendered {
    let spec = &chart.spec;
    let pts = &chart.points;
    let p = format!("ch{index}");
    let mut html = String::new();
    let mut css = String::new();
    let mut rule = |class: String, body: String| {
        css.push_str(&format!(".{class}{{{body}}}\n"));
    };
    let ys: Vec<f64> = pts.iter().map(|pt| pt.y).collect();
    let sc: Scale = scale(&ys, spec.range);
    let last = pts.len().saturating_sub(1);
    let xs = |i: usize| {
        if last == 0 {
            0.5
        } else {
            i as f64 / last as f64
        }
    };
    let find = |x: &str| pts.iter().position(|pt| pt.x == x);
    let f = spec.format;
    let unit = if spec.unit.is_empty() {
        String::new()
    } else {
        format!(" {}", esc(&spec.unit))
    };
    let title = esc(&spec.title);

    // The headline.
    let delta = match &spec.headline {
        Some(Headline::Delta { from, to, note }) => match (find(from), find(to)) {
            (Some(a), Some(b)) => Some((a, b, note.as_str())),
            _ => None,
        },
        _ => None,
    };
    html.push_str(&format!(
        "<figure class=\"chart\" aria-labelledby=\"{p}-t\"><div class=\"ch-head\"><p class=\"ch-title\" id=\"{p}-t\">{title}</p>"
    ));
    let stat = |num: String, sub: &str| {
        format!(
            "<p class=\"ch-stat\"><span class=\"ch-num\">{num}</span>{}{}</p>",
            if unit.is_empty() {
                String::new()
            } else {
                format!(" <span class=\"ch-unit\">{}</span>", unit.trim_start())
            },
            if sub.is_empty() {
                String::new()
            } else {
                format!("<span class=\"ch-sub\">{}</span>", esc(sub))
            }
        )
    };
    match (&spec.headline, delta) {
        (Some(Headline::Delta { .. }), Some((a, b, note))) => {
            html.push_str(&stat(f.delta(pts[b].y - pts[a].y), note));
        }
        (Some(Headline::Value { label, value }), _) => {
            html.push_str(&stat(f.write(*value), label));
        }
        _ => {}
    }
    html.push_str("</div>");

    // The plot.
    html.push_str(&format!(
        "<div class=\"ch-plot{}{}\"><div class=\"ch-area\">",
        if delta.is_some() { " wide-r" } else { "" },
        if spec.markers.is_empty() {
            ""
        } else {
            " has-m"
        }
    ));
    html.push_str(&format!(
        "<svg class=\"ch-svg\" viewBox=\"0 0 {w} {h}\" preserveAspectRatio=\"none\" role=\"img\" aria-label=\"{title}\">",
        w = at(WIDTH),
        h = at(HEIGHT)
    ));
    let sx = |i: usize| at(xs(i) * WIDTH);
    let sy = |v: f64| at(sc.y(v) * HEIGHT);
    for t in &sc.ticks {
        let zero = if *t == 0.0 { " zero" } else { "" };
        html.push_str(&format!(
            "<line class=\"ch-grid{zero}\" x1=\"0\" x2=\"{}\" y1=\"{y}\" y2=\"{y}\"/>",
            at(WIDTH),
            y = sy(*t)
        ));
    }
    for t in &spec.ticks {
        if let Some(i) = find(t) {
            html.push_str(&format!(
                "<line class=\"ch-vgrid\" x1=\"{x}\" x2=\"{x}\" y1=\"0\" y2=\"{}\"/>",
                at(HEIGHT),
                x = sx(i)
            ));
        }
    }
    for m in &spec.markers {
        if let Some(i) = find(&m.at) {
            html.push_str(&format!(
                "<line class=\"ch-marker\" x1=\"{x}\" x2=\"{x}\" y1=\"-8\" y2=\"{}\"/>",
                at(HEIGHT),
                x = sx(i)
            ));
        }
    }
    if let Some(Headline::Value { value, .. }) = &spec.headline {
        html.push_str(&format!(
            "<line class=\"ch-ref\" x1=\"0\" x2=\"{}\" y1=\"{y}\" y2=\"{y}\"/>",
            at(WIDTH),
            y = sy(*value)
        ));
    }
    if let Some((a, _, _)) = delta {
        html.push_str(&format!(
            "<line class=\"ch-ref\" x1=\"{}\" x2=\"{}\" y1=\"{y}\" y2=\"{y}\"/>",
            sx(a),
            at(WIDTH),
            y = sy(pts[a].y)
        ));
    }
    if spec.kind == Kind::Line && pts.len() > 1 {
        let d: Vec<String> = pts
            .iter()
            .enumerate()
            .map(|(i, pt)| format!("{}{},{}", if i == 0 { "M" } else { "L" }, sx(i), sy(pt.y)))
            .collect();
        html.push_str(&format!("<path class=\"ch-line\" d=\"{}\"/>", d.join(" ")));
    }
    html.push_str("</svg>");

    // The y axis' labels.
    for (j, t) in sc.ticks.iter().enumerate() {
        html.push_str(&format!(
            "<span class=\"ch-y {p}-y{j}\" aria-hidden=\"true\">{}</span>",
            esc(&f.write(*t))
        ));
        rule(format!("{p}-y{j}"), format!("top:{}", pct(sc.y(*t))));
    }
    // The x axis' labels: the ticks, every other one inside the ends dropped on a phone.
    let shown: Vec<(usize, &String)> = spec
        .ticks
        .iter()
        .filter_map(|t| find(t).map(|i| (i, t)))
        .collect();
    for (j, (i, t)) in shown.iter().enumerate() {
        let alt = if j > 0 && j + 1 < shown.len() && j % 2 == 1 {
            " alt"
        } else {
            ""
        };
        let edge = if *i == 0 {
            " first"
        } else if *i == last {
            " last"
        } else {
            ""
        };
        html.push_str(&format!(
            "<span class=\"ch-x{alt}{edge} {p}-x{j}\" aria-hidden=\"true\">{}</span>",
            esc(t)
        ));
        rule(format!("{p}-x{j}"), format!("left:{}", pct(xs(*i))));
    }
    // Marker labels, above the plot: after their line, or before it when the next marker is
    // close or the line is near the right edge.
    let placed: Vec<(usize, &str)> = spec
        .markers
        .iter()
        .filter_map(|m| find(&m.at).map(|i| (i, m.label.as_str())))
        .collect();
    for (j, (i, label)) in placed.iter().enumerate() {
        let near_next = placed
            .get(j + 1)
            .is_some_and(|(n, _)| xs(*n) - xs(*i) < 0.25);
        let side = if near_next || xs(*i) > 0.8 {
            "before"
        } else {
            "after"
        };
        html.push_str(&format!(
            "<span class=\"ch-mlabel {side} {p}-m{j}\" aria-hidden=\"true\">{}</span>",
            esc(label)
        ));
        rule(format!("{p}-m{j}"), format!("left:{}", pct(xs(*i))));
    }
    if let Some(Headline::Value { label, value }) = &spec.headline {
        // The label's words drop on a narrow screen, where they would run into the points; the
        // headline above still names it.
        let text = if label.is_empty() {
            esc(&f.write(*value))
        } else {
            format!(
                "<span class=\"ch-refname\">{} </span>{}",
                esc(label),
                esc(&f.write(*value))
            )
        };
        html.push_str(&format!(
            "<span class=\"ch-reflabel {p}-ref\" aria-hidden=\"true\">{text}</span>"
        ));
        rule(format!("{p}-ref"), format!("top:{}", pct(sc.y(*value))));
    }
    // The delta: an arrow in the gutter right of the plot, from the first row's level to the
    // second's, set apart from the line.
    if let Some((a, b, _)) = delta {
        let (ya, yb) = (sc.y(pts[a].y), sc.y(pts[b].y));
        let dir = if pts[b].y < pts[a].y { "down" } else { "up" };
        html.push_str(&format!(
            "<span class=\"ch-delta {dir} {p}-d\" aria-hidden=\"true\"><span class=\"ch-dlabel\">{}</span></span>",
            esc(&f.delta(pts[b].y - pts[a].y))
        ));
        rule(
            format!("{p}-d"),
            format!("top:{};bottom:{}", pct(ya.min(yb)), pct(1.0 - ya.max(yb))),
        );
    }
    // The trace between dots.
    if spec.kind == Kind::Dots {
        let mut k = 0;
        for i in 0..last {
            for q in 1..=3 {
                let share = q as f64 / 4.0;
                let v = pts[i].y + (pts[i + 1].y - pts[i].y) * share;
                let (_, class) = zone(&spec.zones, v);
                html.push_str(&format!(
                    "<span class=\"ch-dot ch-z{class} {p}-t{k}\" aria-hidden=\"true\"></span>"
                ));
                rule(
                    format!("{p}-t{k}"),
                    format!(
                        "left:{};top:{}",
                        pct((i as f64 + share) / last as f64),
                        pct(sc.y(v))
                    ),
                );
                k += 1;
            }
        }
    }
    // The points, each focusable, with its card.
    let peak = if spec.peak {
        pts.iter()
            .enumerate()
            .fold(None, |best: Option<usize>, (i, pt)| match best {
                Some(b) if pts[b].y >= pt.y => Some(b),
                _ => Some(i),
            })
    } else {
        None
    };
    let first_x = pts.first().map(|pt| pt.x.as_str()).unwrap_or("");
    for (i, pt) in pts.iter().enumerate() {
        let (n, class) = zone(&spec.zones, pt.y);
        let big = if Some(i) == peak { " peak" } else { "" };
        let edge = if i < 2 {
            " first"
        } else if i + 2 > last {
            " last"
        } else {
            ""
        };
        let mut card = format!("{} · {}{unit}", esc(&pt.x), esc(&f.write(pt.y)));
        if f == Format::Signed {
            card.push_str(&format!(" since {}", esc(first_x)));
        }
        if !spec.zones.is_empty() {
            card.push_str(&format!(" · zone {n}"));
        }
        html.push_str(&format!(
            "<span class=\"ch-pt ch-z{class}{big}{edge} {p}-p{i}\" tabindex=\"0\" aria-describedby=\"{p}-c{i}\"><span class=\"ch-card\" id=\"{p}-c{i}\" role=\"tooltip\">{card}</span></span>"
        ));
        rule(
            format!("{p}-p{i}"),
            format!("left:{};top:{}", pct(xs(i)), pct(sc.y(pt.y))),
        );
    }
    if let Some(i) = peak {
        html.push_str(&format!(
            "<span class=\"ch-peak {p}-pk\" aria-hidden=\"true\">Peak {}</span>",
            esc(&f.write(pts[i].y))
        ));
        rule(
            format!("{p}-pk"),
            format!("left:{};top:{}", pct(xs(i)), pct(sc.y(pts[i].y))),
        );
    }
    html.push_str("</div></div>");
    html.push_str(&table(chart, "sr"));
    if !spec.caption.is_empty() {
        html.push_str(&format!("<figcaption>{}</figcaption>", esc(&spec.caption)));
    }
    html.push_str("</figure>");
    Rendered {
        html,
        css,
        feed: feed(chart),
        plain: plain(chart),
        problems: Problems::new(),
    }
}

/// Every value as a table: a caption (the title), a header (`x`, and the unit or `y`), a row
/// per point. `class` names it (`sr`: for screen readers only); empty, none.
fn table(chart: &Chart, class: &str) -> String {
    let spec = &chart.spec;
    let class = if class.is_empty() {
        String::new()
    } else {
        format!(" class=\"{class}\"")
    };
    let head = if spec.unit.is_empty() {
        &spec.y
    } else {
        &spec.unit
    };
    let mut out = format!(
        "<table{class}><caption>{}</caption><thead><tr><th scope=\"col\">{}</th><th scope=\"col\">{}</th></tr></thead><tbody>",
        esc(&spec.title),
        esc(&spec.x),
        esc(head)
    );
    for pt in &chart.points {
        out.push_str(&format!(
            "<tr><th scope=\"row\">{}</th><td>{}</td></tr>",
            esc(&pt.x),
            esc(&spec.format.write(pt.y))
        ));
    }
    out.push_str("</tbody></table>");
    out
}

/// The chart as a feed carries it, where SVG and classes do not survive: the values as a
/// table (its caption the title) and the chart's caption.
pub fn feed(chart: &Chart) -> String {
    let caption = if chart.spec.caption.is_empty() {
        String::new()
    } else {
        format!("<figcaption>{}</figcaption>", esc(&chart.spec.caption))
    };
    format!("<figure>{}{caption}</figure>", table(chart, ""))
}

/// The title and the caption, on two lines (one with no caption), for search.
pub fn plain(chart: &Chart) -> String {
    let spec = &chart.spec;
    if spec.caption.is_empty() {
        spec.title.clone()
    } else {
        format!("{}\n{}", spec.title, spec.caption)
    }
}
