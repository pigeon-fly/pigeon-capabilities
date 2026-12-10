//! The timeline as a chart (the `timeline` block's `style = "chart"`): rows of bands on one
//! time axis, in a panel, with no script. Every year is as wide as every other; inside a year a
//! month widens where a band needs the room ([`chart_layout`]).
//!
//! Rows, top to bottom (tracks that are `off` are left out; events tracks are not drawn):
//!
//! - one row per `groups` track, in file order. With `lane = "merged"`, each group's spans are
//!   drawn over it and the group is drawn only in the gaps between them; without, each group is
//!   one band. A band of 12 months or more shows its name; a shorter one is named only in its
//!   hover card.
//! - one row per `spans` track, in file order: back-to-back spans of one `area` are one band
//!   named after the area. A band shows its flag (`country`, from `[flags]`) centred; a
//!   `prominent` band (any of its spans) shows its flag then its name where both fit; a band
//!   with no flag shows its name where it fits. Its hover card lists each span with its dates.
//! - the years, one cell each; a year with no posts is muted (when the block has a collection).
//! - the posts: a tick per entry of the block's collection, at its date.
//!
//! The axis ([`axis`]) starts with the year of the first post (or, with no posts, the first
//! dated start of a drawn span) and ends with the year after the newest date drawn (a post, a
//! span's start or end); spans with no start or no end run to the axis' ends. It reads no clock,
//! so the same content renders the same bytes.
//!
//! Every text the chart writes passes through every `redact` of the timeline, so a hidden text
//! is never written, not in a band, a card or an attribute. Positions go to the page's own
//! stylesheet ([`draw`]'s second part), as a page carries no inline style.

use std::fmt::Write as _;

use pigeon_web::html::esc;

use crate::timeline::{self, Item, SHORT, Timeline, Track, When};

/// The width the chart fills before it widens (the site's 1036px column), in px.
pub const CONTENT_WIDTH: f64 = 1036.0;
/// The room a place band needs: an 18px flag and padding.
pub const FLAG_ROOM: f64 = 30.0;
/// A character's width at the chart's type size, in px.
const CHAR: f64 = 6.4;
/// The padding a named band keeps either side of its name, together.
const NAME_PAD: f64 = 28.0;
/// What a flag beside a name takes besides the name: the flag, a gap and padding.
const FLAG_BESIDE: f64 = 18.0 + 6.0 + 16.0;
/// A band at least this many months long is named inside itself.
const NAMED_MONTHS: usize = 12;
/// How close two widths may be and count as equal.
/// How many grow-and-give-way passes `solve` makes at one year width.
const PASSES: usize = 200;
/// How far short of a need its band may end, in px, once the passes have settled.
const SETTLED: f64 = 0.5;
const EPS: f64 = 1e-6;

/// What a run of months must hold: months `from..to` (from the axis' first month) together at
/// least `px` wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Need {
    pub from: usize,
    pub to: usize,
    pub px: f64,
}

/// The chart's months: every year `year_width` wide; `edges[m]` is where month `m` begins (and
/// `edges[12 * years]` the whole width).
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub year_width: u32,
    pub edges: Vec<f64>,
    /// Whether every need is met (always, unless a need could not be).
    pub met: bool,
}

impl Layout {
    /// The whole width, `years * year_width`.
    pub fn width(&self) -> f64 {
        self.edges.last().copied().unwrap_or(0.0)
    }

    /// Where a (fractional) month falls.
    pub fn x(&self, month: f64) -> f64 {
        let n = self.edges.len().saturating_sub(1);
        if n == 0 {
            return 0.0;
        }
        let m = month.clamp(0.0, n as f64);
        let i = (m.floor() as usize).min(n - 1);
        self.edges[i] + (m - i as f64) * (self.edges[i + 1] - self.edges[i])
    }
}

/// Lays out `years` years of months so that every year has the same width, the smallest whole
/// number of px from `content_width / years` up that meets every need: months under a need that
/// is not met grow in proportion (never shrink) and are fixed, then each year's other months
/// share what is left of the year; a year whose fixed months pass its width shrinks whole, and the
/// passes go on until every need is met (to half a pixel) or the width fails.
pub fn chart_layout(years: usize, needs: &[Need], content_width: f64) -> Layout {
    let months = years * 12;
    if years == 0 {
        return Layout {
            year_width: 0,
            edges: vec![0.0],
            met: true,
        };
    }
    let needs: Vec<Need> = needs
        .iter()
        .map(|n| Need {
            to: n.to.min(months),
            ..*n
        })
        .filter(|n| n.from < n.to && n.px > 0.0)
        .collect();
    let start = ((content_width / years as f64).floor().max(1.0)) as u32;
    // At twelve times the largest need every month alone holds any need, so the search ends.
    let most = needs.iter().map(|n| n.px).fold(0.0, f64::max);
    let last = start.max((most.ceil() as u32).saturating_mul(12).saturating_add(12));
    for yw in start..=last {
        if let Some(w) = solve(years, &needs, yw) {
            return Layout {
                year_width: yw,
                edges: edges(years, yw, &w),
                met: true,
            };
        }
    }
    let w = vec![f64::from(last) / 12.0; months];
    Layout {
        year_width: last,
        edges: edges(years, last, &w),
        met: false,
    }
}

fn edges(years: usize, yw: u32, w: &[f64]) -> Vec<f64> {
    let mut out = Vec::with_capacity(years * 12 + 1);
    for y in 0..years {
        let base = y as f64 * f64::from(yw);
        let mut x = base;
        for m in 0..12 {
            out.push(if m == 0 { base } else { x });
            x += w[y * 12 + m];
        }
    }
    out.push(years as f64 * f64::from(yw));
    out
}

/// The months' widths at year width `yw`, or none when a year cannot hold its fixed months.
fn solve(years: usize, needs: &[Need], yw: u32) -> Option<Vec<f64>> {
    let yw = f64::from(yw);
    let mut w = vec![yw / 12.0; years * 12];
    let mut fixed = vec![false; years * 12];
    // Growing one need's months and giving way in each year can unmeet another need that shares
    // a year, by a little less each pass; enough passes settle it to within half a pixel.
    for _ in 0..PASSES {
        let mut grew = false;
        for n in needs {
            let sum: f64 = w[n.from..n.to].iter().sum();
            if sum < n.px - EPS {
                if sum <= EPS {
                    return None;
                }
                let k = n.px / sum;
                for m in n.from..n.to {
                    w[m] *= k;
                    fixed[m] = true;
                }
                grew = true;
            }
        }
        if !grew {
            return Some(w);
        }
        for y in 0..years {
            let r = y * 12..y * 12 + 12;
            let used: f64 = r.clone().filter(|m| fixed[*m]).map(|m| w[m]).sum();
            let free: f64 = r.clone().filter(|m| !fixed[*m]).map(|m| w[m]).sum();
            // A year whose fixed months pass its width shrinks whole to it; the next pass grows
            // the needs that then fall short, from months in the years beside it.
            if used > yw + EPS || free <= EPS {
                let k = yw / (used + free);
                for m in r {
                    w[m] *= k;
                }
            } else {
                let k = (yw - used) / free;
                for m in r.filter(|m| !fixed[*m]) {
                    w[m] *= k;
                }
            }
        }
    }
    needs
        .iter()
        .all(|n| w[n.from..n.to].iter().sum::<f64>() >= n.px - SETTLED)
        .then_some(w)
}

/// The chart's years: `first` and how many.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Axis {
    pub first: u16,
    pub years: usize,
}

impl Axis {
    fn months(self) -> usize {
        self.years * 12
    }

    /// The month a date falls in, from the axis' first, held to the axis.
    fn month(self, d: When) -> usize {
        let m =
            (i64::from(d.year) - i64::from(self.first)) * 12 + i64::from(d.month.unwrap_or(1)) - 1;
        usize::try_from(m.max(0)).unwrap_or(0).min(self.months())
    }

    /// Where in its month a date falls, as a fraction of months.
    fn at(self, d: When) -> f64 {
        self.month(d) as f64 + f64::from(d.day.unwrap_or(1).saturating_sub(1)) / 31.0
    }

    fn span(self, i: &Item) -> (usize, usize) {
        (
            i.from.map_or(0, |d| self.month(d)),
            i.to.map_or(self.months(), |d| self.month(d)),
        )
    }
}

/// The tracks the chart draws: `groups` and `spans` tracks that are not `off`.
fn drawn(t: &Timeline) -> impl Iterator<Item = &Track> {
    t.tracks.iter().filter(|tr| {
        tr.toggle != "off" && matches!(tr.kind.as_deref(), Some("groups") | Some("spans"))
    })
}

/// The chart's years for `t` and the posts' dates (see the module's rule); none when nothing is
/// dated.
pub fn axis(t: &Timeline, posts: &[When]) -> Option<Axis> {
    let ids: Vec<&str> = drawn(t).map(|tr| tr.id.as_str()).collect();
    let items: Vec<&Item> = t
        .items
        .iter()
        .filter(|i| ids.contains(&i.track.as_str()))
        .flat_map(|i| std::iter::once(i).chain(i.children.iter()))
        .collect();
    let starts = items.iter().filter_map(|i| i.from).map(|d| d.year);
    let ends = items.iter().filter_map(|i| i.to).map(|d| d.year);
    let post_years = posts.iter().map(|d| d.year);
    let first = post_years
        .clone()
        .min()
        .or_else(|| starts.clone().min())
        .or_else(|| ends.clone().min())?;
    let last = post_years.chain(starts).chain(ends).max()?.max(first);
    Some(Axis {
        first,
        years: usize::from(last - first) + 2,
    })
}

/// The block's words around the chart.
#[derive(Clone, Copy, Debug)]
pub struct Words<'a> {
    pub label: Option<&'a str>,
    pub title: Option<&'a str>,
    /// The years row's name in the key (`Years`).
    pub years: &'a str,
    /// The posts row's name in the key (`Posts`).
    pub posts: &'a str,
}

/// A band, in months, before it is placed.
struct Band {
    m0: usize,
    m1: usize,
    /// Its kind's class: `kid`, `gap`, `grp` or `place`.
    class: &'static str,
    colour: String,
    /// Its name, as HTML (redactions drawn), and how many characters it takes.
    name: String,
    chars: usize,
    /// Named inside itself whatever its width (a name band of 12 months or more).
    named: bool,
    /// A place band: its flag, and whether it is prominent.
    flag: Option<String>,
    prominent: bool,
    /// Its hover card's lines, as HTML.
    card: Vec<String>,
}

struct Row {
    class: &'static str,
    bands: Vec<Band>,
}

/// The texts the chart hides, each item's own first.
struct Hide(Vec<(String, Option<u8>)>);

impl Hide {
    fn with<'a>(&'a self, own: &'a Item) -> Vec<(&'a str, Option<u8>)> {
        own.redact
            .as_deref()
            .map(|r| (r, own.redacted_width))
            .into_iter()
            .chain(self.0.iter().map(|(h, w)| (h.as_str(), *w)))
            .collect()
    }

    fn all(&self) -> Vec<(&str, Option<u8>)> {
        self.0.iter().map(|(h, w)| (h.as_str(), *w)).collect()
    }

    /// Plain text, every hidden text drawn as a bar.
    fn text(&self, s: &str) -> String {
        timeline::redacted(s, &self.all())
    }

    /// An item's label (with its own bar first, as the list draws it), and its length.
    fn label(&self, i: &Item) -> (String, usize) {
        let hide = self.with(i);
        match (i.redacted_width, &i.redact) {
            (Some(w), None) => {
                let rest = i.label.trim_start();
                (
                    format!(
                        "{} {}",
                        timeline::bar(Some(w)),
                        timeline::redacted(rest, &hide)
                    ),
                    usize::from(w) + 1 + timeline::shown_len(rest, &hide),
                )
            }
            _ => (
                timeline::redacted(&i.label, &hide),
                timeline::shown_len(&i.label, &hide),
            ),
        }
    }
}

/// `Mar 2019`, or `2019` with `hide_month` or no month.
fn month_year(d: When, hide_month: bool) -> String {
    match d.month {
        Some(m) if !hide_month => format!(
            "{} {}",
            SHORT.get(usize::from(m) - 1).copied().unwrap_or("?"),
            d.year
        ),
        _ => d.year.to_string(),
    }
}

fn dates(i: &Item) -> String {
    match (i.from, i.to) {
        (Some(f), Some(t)) => format!(
            "{} – {}",
            month_year(f, i.hide_month),
            month_year(t, i.hide_month)
        ),
        (Some(f), None) => format!("{} – now", month_year(f, i.hide_month)),
        (None, Some(t)) => format!("until {}", month_year(t, i.hide_month)),
        (None, None) => "always".into(),
    }
}

pub(crate) fn flag_img(path: &str) -> String {
    format!(
        "<img class=\"tflag\" src=\"{}\" alt=\"\" width=\"18\" height=\"12\">",
        esc(path)
    )
}

fn sorted(items: &[&Item]) -> Vec<Item> {
    let mut v: Vec<Item> = items.iter().map(|i| (*i).clone()).collect();
    v.sort_by(|a, b| {
        let k = |i: &Item| i.from.map_or(i64::MIN, When::key);
        k(a).cmp(&k(b))
    });
    v
}

/// One `groups` track's row.
fn names_row(t: &Timeline, tr: &Track, ax: Axis, hide: &Hide) -> Row {
    let merged = tr.lane.as_deref() == Some("merged");
    let groups: Vec<&Item> = t.items.iter().filter(|i| i.track == tr.id).collect();
    let mut bands = Vec::new();
    for g in sorted(&groups) {
        let (g0, g1) = ax.span(&g);
        let (gname, gchars) = hide.label(&g);
        let band = |m0: usize, m1: usize, class, name: String, chars, card| Band {
            m0,
            m1,
            class,
            colour: tr.colour.clone(),
            name,
            chars,
            named: m1 - m0 >= NAMED_MONTHS,
            flag: None,
            prominent: false,
            card,
        };
        if !merged {
            if g1 > g0 {
                let card = vec![gname.clone(), esc(&dates(&g))];
                bands.push(band(g0, g1, "grp", gname, gchars, card));
            }
            continue;
        }
        let kids: Vec<&Item> = g.children.iter().collect();
        let kids = sorted(&kids);
        let of_group = match &tr.group_label {
            Some(l) => format!("{}: {gname}", hide.text(l)),
            None => gname.clone(),
        };
        let mut gaps = Vec::new();
        let mut at = g0;
        for k in &kids {
            let (k0, k1) = ax.span(k);
            if k0 > at {
                gaps.push((at, k0.min(g1)));
            }
            at = at.max(k1);
            if k1 > k0 {
                let (name, chars) = hide.label(k);
                let card = vec![name.clone(), of_group.clone()];
                bands.push(band(k0, k1, "kid", name, chars, card));
            }
        }
        if at < g1 {
            gaps.push((at, g1));
        }
        // A stretch with no span of the group's: its card says what the group is, as a span's
        // card does, when the track names it (`group_label`).
        let gap_card = match &tr.group_label {
            Some(_) => vec![gname.clone(), of_group.clone()],
            None => vec![gname.clone()],
        };
        for (a, b) in gaps.into_iter().filter(|(a, b)| b > a) {
            bands.push(band(a, b, "gap", gname.clone(), gchars, gap_card.clone()));
        }
    }
    bands.sort_by_key(|b| (b.m0, b.m1));
    Row {
        class: "tr-names",
        bands,
    }
}

/// One `spans` track's row: back-to-back spans of one area merged.
fn places_row(t: &Timeline, tr: &Track, ax: Axis, hide: &Hide) -> Row {
    let spans: Vec<&Item> = t.items.iter().filter(|i| i.track == tr.id).collect();
    let spans = sorted(&spans);
    let mut runs: Vec<Vec<&Item>> = Vec::new();
    for s in &spans {
        match runs.last_mut() {
            Some(run)
                if s.area.is_some()
                    && run.last().and_then(|l| l.area.as_ref()) == s.area.as_ref() =>
            {
                run.push(s)
            }
            _ => runs.push(vec![s]),
        }
    }
    let flag_of = |i: &Item| {
        i.country
            .as_ref()
            .and_then(|c| t.flags.get(c))
            .map(String::as_str)
    };
    let mut bands = Vec::new();
    for run in runs {
        let (first, last) = (run[0], run[run.len() - 1]);
        let (m0, m1) = (ax.span(first).0, ax.span(last).1);
        if m1 <= m0 {
            continue;
        }
        let (name, chars) = match &first.area {
            Some(a) => (hide.text(a), timeline::shown_len(a, &hide.all())),
            None => hide.label(first),
        };
        let card = run
            .iter()
            .map(|s| {
                let (label, _) = hide.label(s);
                format!(
                    "{}{label}, {}",
                    flag_of(s).map(flag_img).unwrap_or_default(),
                    esc(&dates(s))
                )
            })
            .collect();
        bands.push(Band {
            m0,
            m1,
            class: "place",
            colour: tr.colour.clone(),
            name,
            chars,
            named: false,
            flag: run.iter().find_map(|s| flag_of(s)).map(str::to_owned),
            prominent: run.iter().any(|s| s.prominent),
            card,
        });
    }
    Row {
        class: "tr-places",
        bands,
    }
}

fn px(x: f64) -> String {
    format!("{}", (x * 100.0).round() / 100.0)
}

/// Draws the chart: its HTML, and the rules that place its bands (for the page's stylesheet).
/// `posts` are the dates of the block's collection's entries (none: the block has none), `index`
/// the block's place on its page, `content_width` the width it fills before it widens.
pub fn draw(
    t: &Timeline,
    posts: Option<&[When]>,
    words: &Words,
    index: usize,
    content_width: f64,
) -> (String, String) {
    let hide = Hide(timeline::hidden(t));
    let scope = format!("tc{index}");
    let mut o = String::from("<section class=\"block timeline tl tl-chart\">\n");
    if let Some(l) = words.label {
        let _ = writeln!(o, "<p class=\"label\">{}</p>", hide.text(l));
    }
    let mut css = String::new();
    let post_dates = posts.unwrap_or(&[]);
    let ax = axis(t, post_dates);
    let mut keys: Vec<String> = Vec::new();
    let _ = writeln!(o, "<div class=\"tchart {scope}\">");
    o.push_str("<div class=\"tscroll\"><div class=\"trows\">\n");
    if let Some(ax) = ax {
        let mut rows: Vec<Row> = Vec::new();
        for tr in drawn(t) {
            keys.push(hide.text(&tr.label));
            rows.push(if tr.kind.as_deref() == Some("groups") {
                names_row(t, tr, ax, &hide)
            } else {
                places_row(t, tr, ax, &hide)
            });
        }
        let needs: Vec<Need> = rows
            .iter()
            .flat_map(|r| &r.bands)
            .filter_map(|b| {
                match b.class {
                    "place" => Some(FLAG_ROOM),
                    _ if b.named => Some(b.chars as f64 * CHAR + NAME_PAD),
                    _ => None,
                }
                .map(|px| Need {
                    from: b.m0,
                    to: b.m1,
                    px,
                })
            })
            .collect();
        let lay = chart_layout(ax.years, &needs, content_width);
        let width = lay.width();
        let _ = writeln!(css, ".{scope} .trows {{ width: {}px; }}", px(width));
        // Wide screens: the panel (the rows and 12px either side) centred on the column, but
        // never past the viewport's left edge.
        let _ = writeln!(
            css,
            "@media (min-width: 1101px) {{ .{scope} {{ margin-left: max(calc(50% - {}px), calc(50% - 50vw + 16px)); }} }}",
            px((width + 24.0) / 2.0)
        );
        let mut k = 0;
        for r in &rows {
            let _ = write!(o, "<div class=\"trow {}\">", r.class);
            for b in &r.bands {
                let (x0, x1) = (lay.edges[b.m0], lay.edges[b.m1]);
                let w = x1 - x0;
                let _ = writeln!(
                    css,
                    ".{scope} .b{k} {{ left: {}px; width: {}px; }}",
                    px(x0),
                    px(w)
                );
                let mid = (x0 + x1) / 2.0;
                let side = if mid < width * 0.2 {
                    " start"
                } else if mid > width * 0.8 {
                    " end"
                } else {
                    ""
                };
                let name = format!("<span class=\"tbl\">{}</span>", b.name);
                let sr = format!("<span class=\"sr\">{}</span>", b.name);
                let fits = |extra: f64| b.chars as f64 * CHAR + extra <= w + EPS;
                let inner = match (&b.flag, b.class) {
                    (Some(f), _) if b.prominent && fits(FLAG_BESIDE) => {
                        format!("{}{name}", flag_img(f))
                    }
                    (Some(f), _) => format!("{}{sr}", flag_img(f)),
                    (None, "place") if fits(16.0) => name,
                    _ if b.named => name,
                    _ => sr,
                };
                let lines: String = b
                    .card
                    .iter()
                    .map(|l| format!("<span class=\"tline\">{l}</span>"))
                    .collect();
                let _ = write!(
                    o,
                    "<div class=\"tb {} tl-c-{} b{k}{side}\" tabindex=\"0\" aria-describedby=\"{scope}-{k}\">{inner}<span class=\"tcard\" id=\"{scope}-{k}\" role=\"tooltip\">{lines}</span></div>",
                    b.class,
                    esc(&b.colour),
                );
                k += 1;
            }
            o.push_str("</div>\n");
        }
        o.push_str("<div class=\"trow tr-years\">");
        for y in 0..ax.years {
            let year = usize::from(ax.first) + y;
            let empty = posts.is_some() && !post_dates.iter().any(|d| usize::from(d.year) == year);
            let (x0, x1) = (lay.edges[y * 12], lay.edges[y * 12 + 12]);
            let _ = writeln!(
                css,
                ".{scope} .y{y} {{ left: {}px; width: {}px; }}",
                px(x0),
                px(x1 - x0)
            );
            let _ = write!(
                o,
                "<div class=\"ty y{y}{}\">{year}</div>",
                if empty { " empty" } else { "" }
            );
        }
        o.push_str("</div>\n");
        if posts.is_some() {
            o.push_str("<div class=\"trow tr-posts\" aria-hidden=\"true\">");
            let mut ticks: Vec<f64> = post_dates.iter().map(|d| lay.x(ax.at(*d))).collect();
            ticks.sort_by(f64::total_cmp);
            for (p, x) in ticks.iter().enumerate() {
                let _ = writeln!(css, ".{scope} .p{p} {{ left: {}px; }}", px(*x));
                let _ = write!(o, "<i class=\"tp p{p}\"></i>");
            }
            o.push_str("</div>\n");
        }
    }
    o.push_str("</div></div>\n");
    keys.push(esc(words.years));
    if posts.is_some() {
        keys.push(esc(words.posts));
    }
    let flow = keys
        .iter()
        .map(|k| format!("<span class=\"tk\">{k}</span>"))
        .collect::<Vec<_>>()
        .join("<span class=\"tarr\" aria-hidden=\"true\">↓</span>");
    let _ = writeln!(
        o,
        "<p class=\"tcap\">{}<span class=\"tinfo\" tabindex=\"0\" aria-describedby=\"{scope}-key\"><span aria-hidden=\"true\">i</span><span class=\"sr\">How to read it</span><span class=\"tcard tkey\" id=\"{scope}-key\" role=\"tooltip\">{flow}</span></span></p>",
        words
            .title
            .map(|t| format!("<span class=\"ttitle\">{}</span> ", hide.text(t)))
            .unwrap_or_default()
    );
    o.push_str("</div>\n</section>");
    if let Some(w) = timeline::width_css(t) {
        css.push_str(&w);
    }
    (o, css)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn need(from: usize, to: usize, px: f64) -> Need {
        Need { from, to, px }
    }

    fn sum(l: &Layout, n: &Need) -> f64 {
        l.edges[n.to] - l.edges[n.from]
    }

    #[test]
    fn meets_every_need_with_equal_years() {
        let needs = [
            need(3, 4, 30.0),
            need(4, 6, 30.0),
            need(14, 15, 120.0),
            need(20, 30, 90.0),
            need(35, 36, 30.0),
        ];
        let l = chart_layout(3, &needs, 0.0);
        assert!(l.met);
        for n in &needs {
            assert!(sum(&l, n) >= n.px - 1e-6, "{n:?}: {}", sum(&l, n));
        }
        for y in 0..=3 {
            assert!((l.edges[y * 12] - y as f64 * f64::from(l.year_width)).abs() < 1e-6);
        }
        assert!((l.width() - 3.0 * f64::from(l.year_width)).abs() < 1e-6);
        for m in 0..36 {
            assert!(l.edges[m + 1] >= l.edges[m], "months never run backwards");
        }
    }

    #[test]
    fn the_year_width_is_the_smallest_that_works() {
        let needs = [need(0, 1, 50.0), need(1, 2, 50.0), need(12, 13, 80.0)];
        let l = chart_layout(2, &needs, 0.0);
        assert!(l.met);
        let kept: Vec<Need> = needs.to_vec();
        assert!(solve(2, &kept, l.year_width).is_some());
        assert!(
            solve(2, &kept, l.year_width - 1).is_none(),
            "one less fails"
        );
        // A year must hold 50 + 50 in its first two months.
        assert!(l.year_width >= 100);
    }

    #[test]
    fn it_fills_the_content_width_first() {
        let l = chart_layout(4, &[need(0, 1, 30.0)], 1036.0);
        assert_eq!(l.year_width, 259);
        assert!((l.width() - 1036.0).abs() < 1e-6);
    }

    #[test]
    fn it_is_deterministic() {
        let needs = [need(2, 3, 30.0), need(7, 19, 140.0), need(30, 31, 30.0)];
        assert_eq!(
            chart_layout(3, &needs, 100.0),
            chart_layout(3, &needs, 100.0)
        );
    }

    #[test]
    fn degenerate_inputs() {
        let l = chart_layout(0, &[need(0, 3, 30.0)], 1036.0);
        assert_eq!(l.edges, vec![0.0]);
        assert_eq!(l.width(), 0.0);
        let l = chart_layout(1, &[], 1036.0);
        assert_eq!(l.year_width, 1036);
        assert_eq!(l.edges.len(), 13);
        let l = chart_layout(1, &[], 0.0);
        assert_eq!(l.year_width, 1);
        // Needs outside the axis, or empty, are ignored; a need past the end is held to it.
        let l = chart_layout(1, &[need(5, 5, 30.0), need(11, 40, 30.0)], 0.0);
        assert!(l.met);
        assert!(l.edges[12] - l.edges[11] >= 30.0 - 1e-6);
    }

    const FILE: &str = r#"
[flags]
AA = "/flags/aa.png"
BB = "/flags/bb.png"

[[track]]
id = "names"
label = "Name"
kind = "groups"
colour = "accent"
lane = "merged"
group_label = "Given name"

  [[track.group]]
  label = "Person Hidden A"
  redact = "Hidden"
  from = "2010-01"
  to = "2016-01"

    [[track.group.span]]
    label = "Person A"
    from = "2011-07"
    to = "2013-06"

  [[track.group]]
  label = "B"
  redacted_width = 5
  from = "2016-01"

[[track]]
id = "places"
label = "Places"
kind = "spans"
colour = "grey"

  [[track.span]]
  label = "Town D"
  area = "Region R"
  country = "AA"
  from = "2010-01"
  to = "2012-03"
  prominent = true

  [[track.span]]
  label = "Town E"
  area = "Region R"
  country = "AA"
  from = "2012-03"
  to = "2014-01"

  [[track.span]]
  label = "City C"
  country = "BB"
  from = "2014-01"
  to = "2014-03"
  prominent = true

  [[track.span]]
  label = "Town Secret F"
  redact = "Secret"
  country = "BB"
  from = "2014-03"

[[track]]
id = "moves"
label = "Moves"
kind = "events"
colour = "orange"

  [[track.event]]
  title = "Moved"
  date = "2012-02"
"#;

    fn drawn_file(posts: Option<&[When]>) -> (String, String) {
        let t = timeline::parse("content/timeline.toml", FILE).expect("parses");
        let words = Words {
            label: Some("Life"),
            title: Some("Timeline"),
            years: "Jahre",
            posts: "Posts",
        };
        draw(&t, posts, &words, 2, CONTENT_WIDTH)
    }

    fn posts() -> Vec<When> {
        ["2011-05-02", "2013-07-01", "2015-01-01"]
            .iter()
            .filter_map(|d| When::parse(d))
            .collect()
    }

    /// The band whose class list holds `b{k} ` or `b{k}"`, up to its card.
    fn band(html: &str, k: usize) -> &str {
        let at = html
            .find(&format!(" b{k} "))
            .or_else(|| html.find(&format!(" b{k}\"")))
            .expect("band");
        let start = html[..at].rfind("<div").expect("div");
        let end = start + html[start..].find("</div>").expect("end");
        &html[start..end]
    }

    #[test]
    fn a_hidden_text_is_never_written() {
        let posts = posts();
        let (html, css) = drawn_file(Some(&posts));
        for hidden in ["Hidden", "Secret"] {
            assert!(!html.contains(hidden), "{hidden} in the HTML:\n{html}");
            assert!(!css.contains(hidden), "{hidden} in the CSS");
        }
        assert!(html.contains("tl-redact"));
        assert!(!html.contains("<script"));
        assert!(!html.contains("style="));
        // The group's name in its child's card, with its redaction drawn as a bar.
        assert!(html.contains(
            "<span class=\"tline\">Given name: Person <span class=\"tl-redact\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span> A</span>"
        ));
    }

    #[test]
    fn a_width_alone_draws_a_bar_before_the_label() {
        let (html, css) = drawn_file(None);
        assert!(html.contains(
            "<span class=\"tl-redact tl-rw-5\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span> B"
        ));
        assert!(css.contains(".tl .tl-redact.tl-rw-5 { width: 5ch; }"));
    }

    #[test]
    fn rows_bands_and_cards() {
        let posts = posts();
        let (html, css) = drawn_file(Some(&posts));
        // Rows: the name, the places, the years, the posts; the key lists them in that order.
        let rows: Vec<usize> = ["tr-names", "tr-places", "tr-years", "tr-posts"]
            .iter()
            .map(|r| html.find(r).expect("row"))
            .collect();
        assert!(rows.windows(2).all(|w| w[0] < w[1]));
        let arr = "<span class=\"tarr\" aria-hidden=\"true\">↓</span>";
        assert!(html.contains(&format!(
            "<span class=\"tk\">Name</span>{arr}<span class=\"tk\">Places</span>{arr}<span class=\"tk\">Jahre</span>{arr}<span class=\"tk\">Posts</span></span>"
        )));
        assert!(!html.contains("Moves"), "events tracks are not drawn");
        // Names: a 6-month gap before the child, named only in its card; the child; the rest of
        // the group, named; the second group, ongoing.
        let gap = band(&html, 0);
        assert!(gap.contains("tb gap"));
        assert!(gap.contains("aria-describedby=\"tc2-0\"><span class=\"sr\">"));
        let kid = band(&html, 1);
        assert!(kid.contains("tb kid"));
        assert!(kid.contains("<span class=\"tbl\">Person A</span>"));
        assert!(band(&html, 2).contains("<span class=\"tbl\">Person "));
        // Places: Town D and Town E are one band, named after their area beside its flag (it
        // is prominent and both fit), with a line per span in its card.
        let region = band(&html, 4);
        assert!(region.contains("tb place"));
        assert!(region.contains(
            "<img class=\"tflag\" src=\"/flags/aa.png\" alt=\"\" width=\"18\" height=\"12\"><span class=\"tbl\">Region R</span>"
        ));
        assert!(region.contains("Town D, Jan 2010 – Mar 2012</span>"));
        assert!(region.contains("Town E, Mar 2012 – Jan 2014</span>"));
        assert_eq!(html.matches("Region R").count(), 1);
        // City C is prominent but two months cannot hold its name: the flag alone.
        let city = band(&html, 5);
        assert!(city.contains(
            "/flags/bb.png\" alt=\"\" width=\"18\" height=\"12\"><span class=\"sr\">City C</span>"
        ));
        // An ongoing span runs to the end, and says so.
        assert!(band(&html, 6).contains(" – now</span>"));
        // Years 2011 (the first post) to 2017 (after the newest date, 2016); 2012 has no post.
        assert!(html.contains("<div class=\"ty y0\">2011</div>"));
        assert!(html.contains("<div class=\"ty y1 empty\">2012</div>"));
        assert!(html.contains("<div class=\"ty y6 empty\">2017</div>"));
        assert!(!html.contains(">2018<"));
        assert_eq!(html.matches("<i class=\"tp ").count(), 3);
        // Seven years fill the column: 148px each.
        assert!(css.contains(".tc2 .trows { width: 1036px; }"));
        assert!(css.contains(".tc2 .y1 { left: 148px; width: 148px; }"));
        // Every card is a tooltip of a focusable band.
        assert_eq!(
            html.matches("tabindex=\"0\"").count(),
            html.matches("role=\"tooltip\"").count()
        );
    }

    #[test]
    fn a_gaps_card_names_its_group_as_a_spans_card_does() {
        let bar = "<span class=\"tl-redact\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span>";
        let bar5 = "<span class=\"tl-redact tl-rw-5\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span>";
        let (html, _) = drawn_file(None);
        // The redacted group's gaps, before and after its span: its name, then the group line,
        // the hidden text a bar in both.
        for k in [0, 2] {
            let gap = band(&html, k);
            assert!(gap.contains("tb gap"), "{gap}");
            assert!(gap.ends_with(&format!(
                "<span class=\"tline\">Person {bar} A</span><span class=\"tline\">Given name: Person {bar} A</span></span>"
            )), "{gap}");
        }
        // A group with no span is one gap: a bar of its width alone, in both lines.
        assert!(band(&html, 3).ends_with(&format!(
            "<span class=\"tline\">{bar5} B</span><span class=\"tline\">Given name: {bar5} B</span></span>"
        )));
        assert!(!html.contains("Hidden"));

        // Without `group_label`, a gap's card is its name alone, as before.
        let t = timeline::parse(
            "t.toml",
            &FILE.replace("group_label = \"Given name\"\n", ""),
        )
        .expect("parses");
        let words = Words {
            label: None,
            title: None,
            years: "Years",
            posts: "Posts",
        };
        let (html, _) = draw(&t, None, &words, 0, CONTENT_WIDTH);
        assert!(band(&html, 0).ends_with(&format!(
            "role=\"tooltip\"><span class=\"tline\">Person {bar} A</span></span>"
        )));
        assert!(band(&html, 1).contains(&format!(
            "<span class=\"tline\">Person A</span><span class=\"tline\">Person {bar} A</span>"
        )));
    }

    #[test]
    fn a_chart_links_no_script() {
        let block: crate::content::Block = toml::from_str(
            "type = \"timeline\"\nstyle = \"chart\"\nsource = \"content/timeline.toml\"\nyears_label = \"Years\"\n",
        )
        .expect("a block");
        assert_eq!(block.script(true), None);
        let list: crate::content::Block =
            toml::from_str("type = \"timeline\"\nsource = \"content/timeline.toml\"\n")
                .expect("a block");
        assert!(list.script(true).is_some());
        assert!(
            toml::from_str::<crate::content::Block>(
                "type = \"timeline\"\nstyle = \"bars\"\nsource = \"x\"\n"
            )
            .is_err()
        );
    }

    #[test]
    fn without_a_collection_there_is_no_posts_row() {
        let (html, _) = drawn_file(None);
        assert!(!html.contains("tr-posts"));
        assert!(!html.contains("empty"));
        assert!(!html.contains("Posts"));
        // With no posts, the axis starts with the first dated start: 2010.
        assert!(html.contains("<div class=\"ty y0\">2010</div>"));
    }

    #[test]
    fn the_axis_runs_from_the_first_post_to_the_year_after_the_newest_date() {
        let d = |s| When::parse(s).expect("date");
        let t = Timeline {
            tracks: vec![Track {
                id: "p".into(),
                label: "P".into(),
                colour: "grey".into(),
                toggle: "on".into(),
                kind: Some("spans".into()),
                ..Track::default()
            }],
            items: vec![Item {
                track: "p".into(),
                label: "City C".into(),
                from: Some(d("2001-05")),
                to: Some(d("2012-03")),
                span: true,
                ..Item::default()
            }],
            ..Timeline::default()
        };
        assert_eq!(
            axis(&t, &[d("2005-01-02")]),
            Some(Axis {
                first: 2005,
                years: 9
            })
        );
        assert_eq!(
            axis(&t, &[]),
            Some(Axis {
                first: 2001,
                years: 13
            })
        );
        assert_eq!(axis(&Timeline::default(), &[]), None);
    }
}
