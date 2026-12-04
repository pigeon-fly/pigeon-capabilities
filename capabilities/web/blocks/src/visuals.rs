//! Pictures on tiles and steps, ported from `branding`'s tiles and steps: small drawings in a
//! 132px frame (`.fv`), each a `kind` and the text and numbers it draws, written by the site.
//!
//! A tile takes one of `merge`, `search`, `anomaly`, `layering`, `log`, `vault` and `excuses`;
//! a step one of `setup`, `files`, `chat` and `report`. An unknown kind, or fields a kind does
//! not take, is a problem (`web.blocks.visual`) when the block is checked. Every text is
//! escaped; nothing writes a script or a `style` attribute (the colours are classes over the
//! theme's tokens). Charts are SVG with `role="img"` and the `label` the site writes; the
//! vault's mark and the setup's checks are decoration (`alt=""`, `aria-hidden`).
//!
//! Also here: the steps' `connected` style (numbers in accent circles on a line joining them,
//! wide steps on their own row first) and the tiles' grid with a picture above each title.

use pigeon_kit::{Problem, Problems};
use pigeon_web::html::{anchor, esc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::codes;
use crate::content::{Block, Step, StepsStyle, Tile, heading};

/// A picture, as written: `visual = { kind = "search", query = "…", … }`. Checked against its
/// kind with the block ([`check`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Visual {
    pub kind: String,
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

/// The kinds a tile draws.
pub const TILE_KINDS: [&str; 7] = [
    "merge", "search", "anomaly", "layering", "log", "vault", "excuses",
];
/// The kinds a step draws.
pub const STEP_KINDS: [&str; 4] = ["setup", "files", "chat", "report"];

/// A tile's picture, by `kind`.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum TileVisual {
    /// Labelled lines merging into one line of dots.
    Merge {
        label: String,
        sources: Vec<String>,
        caption: String,
    },
    /// A search field with a count, over counts by file type.
    Search {
        query: String,
        matches: String,
        types: Vec<Count>,
    },
    /// Bars, the ones far above the rest drawn hot, with a note.
    Anomaly {
        label: String,
        values: Vec<f64>,
        note: String,
    },
    /// Money stepping between three lanes, part of it skimmed off.
    Layering {
        label: String,
        lanes: Vec<String>,
        from: String,
        to: String,
        skimmed: String,
    },
    /// Lines of a log: a time, what happened, a status.
    Log { entries: Vec<LogEntry> },
    /// A mark and a name over a row of chips.
    Vault {
        title: String,
        chips: Vec<String>,
        /// An image beside the title, a site path.
        #[serde(default)]
        mark: Option<String>,
    },
    /// Monthly amounts before and after a turning point, extra amounts stacked on some months,
    /// each in its own colour with the excuse given for it, under a dashed line at `cap`.
    Excuses {
        label: String,
        cap: f64,
        cap_label: String,
        #[serde(default)]
        access: Option<String>,
        #[serde(default)]
        before: Vec<f64>,
        after: Vec<f64>,
        excuses: Vec<Excuse>,
    },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Excuse {
    month: usize,
    amount: f64,
    text: String,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Count {
    label: String,
    count: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LogEntry {
    time: String,
    text: String,
    status: String,
    #[serde(default)]
    done: bool,
}

/// A step's picture, by `kind`.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum StepVisual {
    /// Apps to ask, the question asked, checked points and a note.
    Setup {
        apps: Vec<String>,
        #[serde(default)]
        more: Option<String>,
        ask: String,
        checks: Vec<Check>,
        #[serde(default)]
        note: Option<String>,
    },
    /// A loose pile of files over a caption.
    Files {
        files: Vec<FileItem>,
        caption: String,
    },
    /// A question and an answer listing flagged rows.
    Chat {
        ask: String,
        answer: String,
        rows: Vec<Flagged>,
        #[serde(default)]
        more: Option<String>,
        #[serde(default)]
        checked_label: Option<String>,
        #[serde(default)]
        checked: Vec<String>,
        #[serde(default)]
        next: Vec<String>,
    },
    /// A report: a title and tag, dated rows with references, and the sources.
    Report {
        title: String,
        #[serde(default)]
        tag: Option<String>,
        rows: Vec<ReportRow>,
        #[serde(default)]
        sources: Vec<Source>,
    },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    title: String,
    text: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileItem {
    #[serde(rename = "type")]
    kind: String,
    name: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Flagged {
    date: String,
    text: String,
    amount: String,
    #[serde(default)]
    flags: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportRow {
    date: String,
    text: String,
    #[serde(rename = "ref")]
    reference: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    #[serde(rename = "ref")]
    reference: String,
    text: String,
}

impl Visual {
    fn typed<T: DeserializeOwned>(&self, kinds: &[&str]) -> Result<T, String> {
        if !kinds.contains(&self.kind.as_str()) {
            return Err(format!(
                "kind `{}` is not one of {}",
                self.kind,
                kinds.join(", ")
            ));
        }
        let mut m = self.fields.clone();
        m.insert("kind".into(), Value::String(self.kind.clone()));
        serde_json::from_value(Value::Object(m))
            .map_err(|e| format!("a {} picture: {e}", self.kind))
    }

    /// The vault's mark, a link the block writes.
    pub fn link(&self) -> Option<&str> {
        (self.kind == "vault")
            .then(|| self.fields.get("mark").and_then(Value::as_str))
            .flatten()
    }
}

fn tile_problems(v: &TileVisual, found: &mut Vec<String>) {
    let mut need = |ok: bool, msg: &str| {
        if !ok {
            found.push(msg.into());
        }
    };
    match v {
        TileVisual::Merge { sources, .. } => need(
            (1..=4).contains(&sources.len()),
            "a merge picture has one to four `sources`",
        ),
        TileVisual::Search { types, .. } => need(
            (1..=6).contains(&types.len()),
            "a search picture has one to six `types`",
        ),
        TileVisual::Anomaly { values, .. } => {
            need(
                (2..=24).contains(&values.len()),
                "an anomaly picture has two to twenty-four `values`",
            );
            need(
                values.iter().all(|v| v.is_finite() && *v >= 0.0),
                "an anomaly picture's `values` are zero or more",
            );
        }
        TileVisual::Layering { lanes, .. } => need(
            lanes.len() == 3,
            "a layering picture has exactly three `lanes`",
        ),
        TileVisual::Log { entries } => need(
            (1..=6).contains(&entries.len()),
            "a log picture has one to six `entries`",
        ),
        TileVisual::Vault { chips, .. } => {
            need(chips.len() <= 6, "a vault picture has at most six `chips`")
        }
        TileVisual::Excuses {
            cap,
            before,
            after,
            excuses,
            ..
        } => {
            need(
                cap.is_finite() && *cap > 0.0,
                "an excuses picture's `cap` is more than zero",
            );
            need(
                before.len() <= 12,
                "an excuses picture has at most twelve `before` amounts",
            );
            need(
                (1..=24).contains(&after.len()),
                "an excuses picture has one to twenty-four `after` amounts",
            );
            need(
                before
                    .iter()
                    .chain(after)
                    .chain(excuses.iter().map(|e| &e.amount))
                    .all(|v| v.is_finite() && *v >= 0.0),
                "an excuses picture's amounts are zero or more",
            );
            need(
                (1..=3).contains(&excuses.len()),
                "an excuses picture has one to three `excuses`",
            );
            let mut months: Vec<usize> = excuses.iter().map(|e| e.month).collect();
            if months.iter().any(|m| *m == 0 || *m > after.len()) {
                found.push(format!(
                    "an excuse's `month` counts from one, up to the {} `after` amounts",
                    after.len()
                ));
            }
            months.sort_unstable();
            months.dedup();
            if months.len() != excuses.len() {
                found.push("two excuses land on the same `month`".into());
            }
        }
    }
}

fn step_problems(v: &StepVisual, found: &mut Vec<String>) {
    match v {
        StepVisual::Setup { apps, checks, .. } => {
            if apps.len() > 6 {
                found.push("a setup picture has at most six `apps`".into());
            }
            if !(1..=4).contains(&checks.len()) {
                found.push("a setup picture has one to four `checks`".into());
            }
        }
        StepVisual::Files { files, .. } => {
            if !(1..=12).contains(&files.len()) {
                found.push("a files picture has one to twelve `files`".into());
            }
        }
        StepVisual::Chat { rows, .. } => {
            if !(1..=6).contains(&rows.len()) {
                found.push("a chat picture has one to six `rows`".into());
            }
        }
        StepVisual::Report { rows, sources, .. } => {
            if !(1..=8).contains(&rows.len()) {
                found.push("a report picture has one to eight `rows`".into());
            }
            for r in rows {
                if !sources.is_empty() && !sources.iter().any(|s| s.reference == r.reference) {
                    found.push(format!(
                        "a report row refers to `{}`, which no source names",
                        r.reference
                    ));
                }
            }
        }
    }
}

/// What is wrong with a block's pictures and steps (`web.blocks.visual`): an unknown kind,
/// fields its kind does not take, counts out of range, and a wide step after a narrow one.
pub fn check(block: &Block) -> Problems {
    let mut out = Problems::new();
    let mut push = |what: String, msg: String| {
        out.push(Problem::error(codes::VISUAL, format!("{what}: {msg}")));
    };
    match block {
        Block::Tiles { tiles, .. } => {
            for (i, t) in tiles.iter().enumerate() {
                let Some(v) = &t.visual else { continue };
                let mut found = Vec::new();
                match v.typed::<TileVisual>(&TILE_KINDS) {
                    Ok(tv) => tile_problems(&tv, &mut found),
                    Err(e) => found.push(e),
                }
                for m in found {
                    push(format!("tiles: tile {} (`{}`)", i + 1, t.title), m);
                }
            }
        }
        Block::Steps { steps, .. } => {
            let mut narrow = false;
            for (i, s) in steps.iter().enumerate() {
                let what = format!("steps: step {}", i + 1);
                let Step::Full { visual, wide, .. } = s else {
                    narrow = true;
                    continue;
                };
                if *wide && narrow {
                    push(
                        what.clone(),
                        "it is wide after a step that is not: put wide steps first".into(),
                    );
                }
                narrow |= !*wide;
                let Some(v) = visual else { continue };
                let mut found = Vec::new();
                match v.typed::<StepVisual>(&STEP_KINDS) {
                    Ok(sv) => step_problems(&sv, &mut found),
                    Err(e) => found.push(e),
                }
                for m in found {
                    push(what.clone(), m);
                }
            }
        }
        _ => {}
    }
    out
}

/// A number with at most two decimals and no trailing zeros.
fn trim(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

const HUES: [&str; 3] = ["o", "g", "a"];

fn tile_visual(v: &TileVisual) -> String {
    match v {
        TileVisual::Merge {
            label,
            sources,
            caption,
        } => {
            let n = sources.len();
            let mut s = format!(
                "<svg viewBox=\"0 0 240 96\" role=\"img\" aria-label=\"{}\">",
                esc(label)
            );
            for (i, name) in sources.iter().enumerate() {
                let y = if n == 1 {
                    48.0
                } else {
                    18.0 + 60.0 * i as f64 / (n - 1) as f64
                };
                let hue = HUES[i % 3];
                let path = if (y - 48.0).abs() < 0.5 {
                    "M8 48 H122".to_string()
                } else {
                    format!("M8 {y} H70 C96 {y} 96 48 122 48", y = trim(y))
                };
                s.push_str(&format!(
                    "<path class=\"s-{hue}\" d=\"{path}\"/><text class=\"fl\" x=\"8\" y=\"{}\">{}</text>",
                    trim(y - 5.0),
                    esc(name)
                ));
            }
            s.push_str("<line class=\"sp\" x1=\"122\" y1=\"48\" x2=\"232\" y2=\"48\"/>");
            for k in 0..5 {
                s.push_str(&format!(
                    "<circle class=\"d-{}\" cx=\"{}\" cy=\"48\" r=\"3.5\"/>",
                    HUES[k % 3],
                    140 + 18 * k
                ));
            }
            s.push_str(&format!(
                "<text class=\"fl\" x=\"140\" y=\"70\">{}</text></svg>",
                esc(caption)
            ));
            s
        }
        TileVisual::Search {
            query,
            matches,
            types,
        } => {
            let cells: String = types
                .iter()
                .map(|t| format!("<span><b>{}</b>{}</span>", esc(&t.label), esc(&t.count)))
                .collect();
            format!(
                "<div class=\"find\"><div class=\"srch\"><span class=\"q\">{}</span><span class=\"n\">{}</span></div><div class=\"types\">{cells}</div></div>",
                esc(query),
                esc(matches),
            )
        }
        TileVisual::Anomaly {
            label,
            values,
            note,
        } => {
            let max = values.iter().cloned().fold(0.0_f64, f64::max).max(1e-9);
            let mut sorted = values.clone();
            sorted.sort_by(|a, b| a.total_cmp(b));
            let median = sorted[sorted.len() / 2];
            let n = values.len() as f64;
            let pitch = 223.0 / n;
            let width = (pitch * 0.6).max(2.0);
            let mut s = format!(
                "<svg viewBox=\"0 0 240 96\" role=\"img\" aria-label=\"{}\"><rect class=\"band2\" x=\"8\" y=\"44\" width=\"224\" height=\"20\"/>",
                esc(label)
            );
            let mut peak = 0usize;
            for (i, v) in values.iter().enumerate() {
                if *v > values[peak] {
                    peak = i;
                }
                let h = (v / max * 70.0).max(6.0);
                let hot = *v > median * 2.0 && *v > 0.0;
                s.push_str(&format!(
                    "<rect class=\"bar{}\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"1.5\"/>",
                    if hot { " hot" } else { "" },
                    trim(10.0 + i as f64 * pitch),
                    trim(88.0 - h),
                    trim(width),
                    trim(h)
                ));
            }
            let x = (10.0 + peak as f64 * pitch + width + 8.0).min(170.0);
            s.push_str(&format!(
                "<text class=\"fl o\" x=\"{}\" y=\"12\">{}</text></svg>",
                trim(x),
                esc(note)
            ));
            s
        }
        TileVisual::Layering {
            label,
            lanes,
            from,
            to,
            skimmed,
        } => {
            let mut s = format!(
                "<svg viewBox=\"0 0 240 96\" role=\"img\" aria-label=\"{}\">",
                esc(label)
            );
            for (i, lane) in lanes.iter().enumerate() {
                let y = 16 + 26 * i;
                s.push_str(&format!(
                    "<line class=\"ln2\" x1=\"40\" y1=\"{y}\" x2=\"232\" y2=\"{y}\"/><text class=\"fl\" x=\"0\" y=\"{}\">{}</text>",
                    y + 3,
                    esc(lane)
                ));
            }
            s.push_str(&format!(
                "<path class=\"mny\" d=\"M44 16 H70 V42 H96 V68 H140 V42 H170 V16 H226\"/><path class=\"skm\" d=\"M118 68 V90 H150\"/><text class=\"fl o\" x=\"154\" y=\"92\">{}</text><text class=\"fl a\" x=\"44\" y=\"10\">{}</text><text class=\"fl a\" x=\"190\" y=\"10\">{}</text></svg>",
                esc(skimmed),
                esc(from),
                esc(to)
            ));
            s
        }
        TileVisual::Log { entries } => {
            let items: String = entries
                .iter()
                .map(|e| {
                    format!(
                        "<li><span>{}</span>{}<em{}>{}</em></li>",
                        esc(&e.time),
                        esc(&e.text),
                        if e.done { " class=\"ok\"" } else { "" },
                        esc(&e.status)
                    )
                })
                .collect();
            format!("<ol class=\"log\">{items}</ol>")
        }
        TileVisual::Vault { title, chips, mark } => {
            let chips: String = chips
                .iter()
                .map(|c| format!("<span class=\"chip live\">{}</span>", esc(c)))
                .collect();
            let mark = mark
                .as_deref()
                .map(|m| {
                    format!(
                        "<img src=\"{}\" alt=\"\" width=\"22\" height=\"22\">",
                        pigeon_web::html::href(m)
                    )
                })
                .unwrap_or_default();
            format!(
                "<div class=\"vault\"><span class=\"who\">{mark}{}</span><div class=\"row\">{chips}</div></div>",
                esc(title)
            )
        }
        TileVisual::Excuses {
            label,
            cap,
            cap_label,
            access,
            before,
            after,
            excuses,
        } => excuses_svg(
            label,
            *cap,
            cap_label,
            access.as_deref(),
            before,
            after,
            excuses,
        ),
    }
}

/// The width of `text` in the pictures' 9px monospace labels, roughly.
fn label_width(text: &str) -> f64 {
    text.chars().count() as f64 * 5.4
}

/// Monthly bars, muted before the turning point and in the accent after, each excuse's extra
/// amount stacked on its month in its own colour, a dashed line at the cap, and the excuses in a
/// legend underneath. Drawn 300 wide, to fill a tile.
fn excuses_svg(
    label: &str,
    cap: f64,
    cap_label: &str,
    access: Option<&str>,
    before: &[f64],
    after: &[f64],
    excuses: &[Excuse],
) -> String {
    const W: f64 = 300.0;
    const BASE: f64 = 74.0;
    let extra = |k: usize| excuses.iter().find(|e| e.month == k + 1);
    let tallest = before
        .iter()
        .copied()
        .chain(
            after
                .iter()
                .enumerate()
                .map(|(k, v)| v + extra(k).map_or(0.0, |e| e.amount)),
        )
        .fold(0.0_f64, f64::max);
    let mut scale = 56.0 / cap;
    if tallest * scale > 68.0 {
        scale = 68.0 / tallest;
    }
    let cap_y = BASE - cap * scale;
    let n = (before.len() + after.len()) as f64;
    let x0 = 6.0;
    let step = (W - x0 - 4.0) / n;
    let bar = step * 0.62;
    let mut s = format!(
        "<svg viewBox=\"0 0 300 96\" role=\"img\" aria-label=\"{}\"><line class=\"cap\" x1=\"4\" y1=\"{y}\" x2=\"296\" y2=\"{y}\"/><text class=\"fl\" x=\"4\" y=\"{}\">{}</text>",
        esc(label),
        trim(cap_y - 4.0),
        esc(cap_label),
        y = trim(cap_y),
    );
    let mut notes = String::new();
    for (i, v) in before.iter().chain(after).enumerate() {
        let x = x0 + i as f64 * step;
        let h = v * scale;
        let class = if i < before.len() { "bar" } else { "d-a" };
        s.push_str(&format!(
            "<rect class=\"{class}\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"1.5\"/>",
            trim(x),
            trim(BASE - h),
            trim(bar),
            trim(h)
        ));
        let Some(k) = i.checked_sub(before.len()) else {
            continue;
        };
        let Some((hue, e)) = excuses.iter().enumerate().find(|(_, e)| e.month == k + 1) else {
            continue;
        };
        let eh = e.amount * scale;
        let top = BASE - h - 1.5 - eh;
        s.push_str(&format!(
            "<rect class=\"x{}\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"1.5\"/>",
            hue + 1,
            trim(x),
            trim(top),
            trim(bar),
            trim(eh)
        ));
        if let Some(note) = &e.note {
            // Beside the top of the bar: to its left when the label fits there, else its right.
            let y = top.max(6.0) + 3.0;
            if label_width(note) + 12.0 < x {
                notes.push_str(&format!(
                    "<line class=\"lead\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"/><text class=\"fl note\" x=\"{}\" y=\"{}\" text-anchor=\"end\">{}</text>",
                    trim(x - 7.0),
                    trim(y),
                    trim(x - 2.0),
                    trim(y),
                    trim(x - 9.0),
                    trim(y + 3.0),
                    esc(note)
                ));
            } else {
                notes.push_str(&format!(
                    "<line class=\"lead\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"/><text class=\"fl note\" x=\"{}\" y=\"{}\">{}</text>",
                    trim(x + bar + 2.0),
                    trim(y),
                    trim(x + bar + 7.0),
                    trim(y),
                    trim(x + bar + 9.0),
                    trim(y + 3.0),
                    esc(note)
                ));
            }
        }
    }
    if !before.is_empty() {
        let sx = x0 + before.len() as f64 * step - (step - bar) / 2.0;
        s.push_str(&format!(
            "<line class=\"ln2\" x1=\"{x}\" y1=\"{}\" x2=\"{x}\" y2=\"{}\"/>",
            trim(cap_y + 3.0),
            trim(BASE),
            x = trim(sx)
        ));
        if let Some(a) = access {
            s.push_str(&format!(
                "<text class=\"fl\" x=\"{}\" y=\"{}\" text-anchor=\"end\">{}</text>",
                trim(sx - 4.0),
                trim((cap_y + BASE) / 2.0 + 6.0),
                esc(a)
            ));
        }
    }
    s.push_str(&format!(
        "<line class=\"sp\" x1=\"4\" y1=\"{y}\" x2=\"296\" y2=\"{y}\"/>",
        y = trim(BASE + 0.5)
    ));
    s.push_str(&notes);
    let mut lx = 4.0;
    for (hue, e) in excuses.iter().enumerate() {
        s.push_str(&format!(
            "<rect class=\"x{}\" x=\"{}\" y=\"84.5\" width=\"7\" height=\"7\" rx=\"1.5\"/><text class=\"fl ink\" x=\"{}\" y=\"91\">{}</text>",
            hue + 1,
            trim(lx),
            trim(lx + 10.0),
            esc(&e.text)
        ));
        lx += 10.0 + label_width(&e.text) + 8.0;
    }
    s.push_str("</svg>");
    s
}

fn step_visual(v: &StepVisual) -> String {
    match v {
        StepVisual::Setup {
            apps,
            more,
            ask,
            checks,
            note,
        } => {
            let mut via: String = apps
                .iter()
                .map(|a| format!("<span>{}</span>", esc(a)))
                .collect();
            if let Some(m) = more {
                via.push_str(&format!("<span class=\"any\">{}</span>", esc(m)));
            }
            let checks: String = checks
                .iter()
                .map(|c| {
                    format!(
                        "<li><span class=\"ok\" aria-hidden=\"true\">✓</span><div><b>{}</b><span>{}</span></div></li>",
                        esc(&c.title),
                        esc(&c.text)
                    )
                })
                .collect();
            let note = note
                .as_ref()
                .map(|n| format!("<span class=\"s0note\">{}</span>", esc(n)))
                .unwrap_or_default();
            format!(
                "<div class=\"s0card\"><div class=\"s0ask\"><span class=\"via\">{via}</span><span class=\"bub me\">{}</span></div><ol class=\"setup\">{checks}</ol>{note}</div>",
                esc(ask)
            )
        }
        StepVisual::Files { files, caption } => {
            let pile: String = files
                .iter()
                .map(|f| {
                    format!(
                        "<span class=\"f\"><i>{}</i>{}</span>",
                        esc(&f.kind),
                        esc(&f.name)
                    )
                })
                .collect();
            format!(
                "<div class=\"drop\"><div class=\"pile\">{pile}</div><span class=\"dz\">{}</span></div>",
                esc(caption)
            )
        }
        StepVisual::Chat {
            ask,
            answer,
            rows,
            more,
            checked_label,
            checked,
            next,
        } => {
            let mut flags: String = rows
                .iter()
                .map(|r| {
                    let why: String = r
                        .flags
                        .iter()
                        .map(|f| format!("<em>{}</em>", esc(f)))
                        .collect();
                    format!(
                        "<li><span class=\"d\">{}</span><span class=\"t\">{}</span><span class=\"a\">{}</span>{why}</li>",
                        esc(&r.date),
                        esc(&r.text),
                        esc(&r.amount)
                    )
                })
                .collect();
            if let Some(m) = more {
                flags.push_str(&format!("<li class=\"more\">{}</li>", esc(m)));
            }
            let mut out = format!(
                "<div class=\"mchat\"><span class=\"bub me\">{}</span><div class=\"bub ai sus\"><b>{}</b><ol class=\"flags\">{flags}</ol>",
                esc(ask),
                esc(answer)
            );
            if !checked.is_empty() {
                out.push_str("<div class=\"sig\">");
                if let Some(l) = checked_label {
                    out.push_str(&format!("<span class=\"label\">{}</span>", esc(l)));
                }
                for c in checked {
                    out.push_str(&format!("<span class=\"src\">{}</span>", esc(c)));
                }
                out.push_str("</div>");
            }
            if !next.is_empty() {
                out.push_str("<div class=\"next\">");
                for n in next {
                    out.push_str(&format!("<span>{}</span>", esc(n)));
                }
                out.push_str("</div>");
            }
            out.push_str("</div></div>");
            out
        }
        StepVisual::Report {
            title,
            tag,
            rows,
            sources,
        } => {
            let tag = tag
                .as_ref()
                .map(|t| format!("<span class=\"src\">{}</span>", esc(t)))
                .unwrap_or_default();
            let mut out = format!(
                "<div class=\"mrep\"><div class=\"mh\"><b>{}</b>{tag}</div>",
                esc(title)
            );
            for r in rows {
                out.push_str(&format!(
                    "<div class=\"mr\"><span>{}</span>{}<sup>{}</sup></div>",
                    esc(&r.date),
                    esc(&r.text),
                    esc(&r.reference)
                ));
            }
            if !sources.is_empty() {
                out.push_str("<div class=\"evs\">");
                for s in sources {
                    out.push_str(&format!(
                        "<span><sup>{}</sup>{}</span>",
                        esc(&s.reference),
                        esc(&s.text)
                    ));
                }
                out.push_str("</div>");
            }
            out.push_str("</div>");
            out
        }
    }
}

/// A tile's picture in its frame; nothing when it does not check (render follows [`check`]).
pub fn tile(v: &Visual) -> String {
    v.typed::<TileVisual>(&TILE_KINDS)
        .map(|t| format!("<div class=\"fv\">{}</div>", tile_visual(&t)))
        .unwrap_or_default()
}

/// A step's picture in its frame; nothing when it does not check.
pub fn step(v: &Visual) -> String {
    v.typed::<StepVisual>(&STEP_KINDS)
        .map(|s| format!("<div class=\"fv\">{}</div>", step_visual(&s)))
        .unwrap_or_default()
}

/// Tiles with pictures: a grid of three, each its picture, then its title and line.
pub fn tiles(label: &Option<String>, title: &Option<String>, tiles: &[Tile]) -> String {
    let mut o = format!(
        "<section class=\"block tiles\">{}\n<ul class=\"tile-grid pictured\">\n",
        heading(label, title)
    );
    for t in tiles {
        let name = match &t.href {
            Some(h) => anchor(h, &t.title, None),
            None => esc(&t.title),
        };
        o.push_str(&format!(
            "<li class=\"tile\">{}<h3>{name}</h3><p>{}</p></li>\n",
            t.visual.as_ref().map(tile).unwrap_or_default(),
            esc(&t.body)
        ));
    }
    o.push_str("</ul>\n</section>");
    o
}

/// Whether steps need more than the plain numbered list: a style, a number, a wide step or a
/// picture.
pub fn fancy(style: StepsStyle, steps: &[Step]) -> bool {
    style == StepsStyle::Connected
        || steps.iter().any(|s| {
            matches!(s, Step::Full { number, wide, visual, .. }
                if number.is_some() || *wide || visual.is_some())
        })
}

/// Steps with numbers, wide rows or pictures: the numbered list, or (`connected`) wide steps
/// on their own rows, then the rest side by side on a line joining their numbers.
pub fn steps(
    label: &Option<String>,
    title: &Option<String>,
    style: StepsStyle,
    steps: &[Step],
) -> String {
    let mut o = String::new();
    let counted = |i: usize, n: &Option<String>| n.clone().unwrap_or_else(|| (i + 1).to_string());
    match style {
        StepsStyle::Plain | StepsStyle::List => {
            let look = if style == StepsStyle::List {
                " steps-list"
            } else {
                ""
            };
            o.push_str(&format!(
                "<section class=\"block steps{look}\">{}\n<ol class=\"step-list\">\n",
                heading(label, title)
            ));
            for s in steps {
                match s {
                    Step::Line(l) => o.push_str(&format!("<li>{}</li>\n", esc(l))),
                    Step::Full {
                        title,
                        body,
                        number,
                        wide,
                        visual,
                    } => {
                        let mut attrs = String::new();
                        if *wide {
                            attrs.push_str(" class=\"wide\"");
                        }
                        if let Some(n) = number {
                            attrs.push_str(&format!(" data-number=\"{}\"", esc(n)));
                        }
                        o.push_str(&format!(
                            "<li{attrs}><h3>{}</h3><p>{}</p>{}</li>\n",
                            esc(title),
                            esc(body),
                            visual.as_ref().map(step).unwrap_or_default()
                        ));
                    }
                }
            }
            o.push_str("</ol>\n</section>");
        }
        StepsStyle::Connected => {
            o.push_str(&format!(
                "<section class=\"block steps connected\">{}\n",
                heading(label, title)
            ));
            let mut rest = Vec::new();
            for (i, s) in steps.iter().enumerate() {
                match s {
                    Step::Full {
                        title,
                        body,
                        number,
                        wide: true,
                        visual,
                    } => o.push_str(&format!(
                        "<div class=\"step0\"><span class=\"num\">{}</span><div class=\"s0copy\"><h3>{}</h3><p>{}</p></div>{}</div>\n",
                        esc(&counted(i, number)),
                        esc(title),
                        esc(body),
                        visual.as_ref().map(step).unwrap_or_default()
                    )),
                    _ => rest.push((i, s)),
                }
            }
            if !rest.is_empty() {
                let lite = rest.iter().all(|(_, s)| {
                    !matches!(
                        s,
                        Step::Full {
                            visual: Some(_),
                            ..
                        }
                    )
                });
                o.push_str(&format!(
                    "<ol class=\"steps3{}\">\n",
                    if lite { " lite" } else { "" }
                ));
                for (i, s) in rest {
                    match s {
                        Step::Line(l) => o.push_str(&format!(
                            "<li><span class=\"num\">{}</span><p>{}</p></li>\n",
                            i + 1,
                            esc(l)
                        )),
                        Step::Full {
                            title,
                            body,
                            number,
                            visual,
                            ..
                        } => o.push_str(&format!(
                            "<li><span class=\"num\">{}</span>{}<h3>{}</h3><p>{}</p></li>\n",
                            esc(&counted(i, number)),
                            visual.as_ref().map(step).unwrap_or_default(),
                            esc(title),
                            esc(body)
                        )),
                    }
                }
                o.push_str("</ol>\n");
            }
            o.push_str("</section>");
        }
    }
    o
}
