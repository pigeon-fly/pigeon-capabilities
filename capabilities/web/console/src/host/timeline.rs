//! Proposals as one timeline, for this space and the trusted spaces it reads (the console
//! redesign): **Waiting for you** (the cards to answer), **Running now** (runs that move and
//! proposals being applied) and **Past activity** (decided proposals and ended runs, merged by
//! time and grouped by day, each a `<details>` that opens to it; "Show older" reads the next
//! page, [`PAST`]). Filters by space and by kind are the script's; without it the sections read
//! as they are.
//!
//! A run that moves reads in numbers ([`Figures`], [`figures_html`]): how much it has checked,
//! the time it has left, its problems; what it found in what it checked; its shards in a line,
//! and in a table on request. Stop after this batch and Stop now are the owner's (the page is
//! the owner's alone; a proposer key never sees it).
//!
//! A trusted space shows runs only when it shares `web.console.imports` with this one, and
//! never a run's paths or error text ([`peer_items`]).
//!
//! **New run** ([`new_run`]) replaces the old Hydrations view's start form: a hydration or an
//! import, of this space or a trusted one, its source the selection's, read only.

use serde_json::json;

use super::copies::{self, CopyRow, SourceView};
use super::federation::{IMPORTS, PeerRead, SharedProposal};
use super::imports::shared::{SharedRun, SharedSelection};
use super::imports::{self, RunRow, StartForm, bytes};
use super::{Paged, ProposalView, Reply, esc, lines_list, proposal_card, short, times};

/// A page of Past activity (`?page=N`, from 1): [`past_view`].
pub const PAST: &str = "/_pigeon/console/view/past";
/// How many items a page of Past activity holds.
pub const PAST_PAGE: usize = 10;

/// A run's figures as the timeline says them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Figures {
    /// Objects decided so far, and their bytes where known.
    pub checked: u64,
    pub checked_bytes: Option<u64>,
    /// The objects (and bytes) there are in all, where known (a scan of its source, or the
    /// job's own count).
    pub total: Option<u64>,
    pub total_bytes: Option<u64>,
    /// Copied in (or, for a dry run, would be), and already there (duplicates and unchanged).
    pub new: u64,
    pub already: u64,
    pub conflicts: u64,
    pub failed: u64,
    pub skipped: u64,
    pub dry_run: bool,
    /// A scan lists and decides nothing: only what it listed is said.
    pub scan: bool,
    pub started_ms: Option<i64>,
    pub eta_s: Option<u64>,
    /// When its approved time ends, where its time left is not known.
    pub ends_ms: Option<i64>,
    /// Its shards, each what it checked and its state; none for a run of one.
    pub shards: Vec<(u64, String)>,
}

impl Figures {
    /// A run of this space.
    pub fn of_run(r: &RunRow<'_>) -> Figures {
        let h = &r.head;
        let c = r.counters.clone().unwrap_or_default();
        let (checked, checked_bytes) = match (h.scanning, h.scan) {
            (true, Some(s)) => (s.objects, s.bytes),
            _ => (c.listed, c.listed_bytes),
        };
        Figures {
            checked,
            checked_bytes: Some(checked_bytes),
            total: r.total.map(|t| t.0),
            total_bytes: r.total.map(|t| t.1),
            new: if h.dry_run {
                c.would_upload
            } else {
                c.uploaded
            },
            already: c.duplicates.saturating_add(c.unchanged),
            conflicts: c.conflicts,
            failed: c.failed,
            skipped: c.skipped,
            dry_run: h.dry_run,
            scan: h.scanning,
            started_ms: Some(r.started_ms.unwrap_or(h.queued_ms)),
            eta_s: r.eta_s,
            ends_ms: None,
            shards: r
                .shards
                .iter()
                .map(|s| {
                    (
                        s.counters.as_ref().map_or(0, |c| c.listed),
                        s.head.status.to_owned(),
                    )
                })
                .collect(),
        }
    }

    /// A trusted space's run, as it shares it: counts only.
    pub fn of_shared(r: &SharedRun) -> Figures {
        let c = r.counters.clone().unwrap_or_default();
        let scan = r.scan.as_ref();
        Figures {
            checked: scan.map_or(c.objects, |s| s.objects),
            checked_bytes: Some(scan.map_or(c.bytes, |s| s.bytes)),
            total: None,
            total_bytes: None,
            new: c.new,
            already: c.duplicates.saturating_add(c.unchanged),
            conflicts: c.conflicts,
            failed: c.failed,
            skipped: c.skipped,
            dry_run: false,
            scan: scan.is_some(),
            started_ms: Some(r.started_ms.unwrap_or(r.created_ms)),
            eta_s: r.eta_s,
            ends_ms: None,
            shards: r
                .shards
                .iter()
                .map(|s| {
                    (
                        s.counters.as_ref().map_or(0, |c| c.objects),
                        s.status.clone(),
                    )
                })
                .collect(),
        }
    }

    /// An import of this space (Super Slurper): its job's counts.
    pub fn of_copy(r: &CopyRow<'_>) -> Figures {
        Figures {
            checked: r
                .transferred
                .saturating_add(r.skipped)
                .saturating_add(r.failed),
            checked_bytes: None,
            total: (r.objects > 0).then_some(r.objects),
            total_bytes: None,
            new: r.transferred,
            already: 0,
            conflicts: 0,
            failed: r.failed,
            skipped: r.skipped,
            dry_run: false,
            scan: false,
            started_ms: Some(r.queued_ms),
            eta_s: None,
            ends_ms: r.ends_ms,
            shards: Vec::new(),
        }
    }

    /// Conflicts, failed and skipped together.
    pub fn problems(&self) -> u64 {
        self.conflicts
            .saturating_add(self.failed)
            .saturating_add(self.skipped)
    }
}

/// `part` of `whole` as a whole percentage, at most 100; 0 of nothing.
fn percent(part: u64, whole: u64) -> u64 {
    if whole == 0 {
        0
    } else {
        (part.min(whole) as f64 * 100.0 / whole as f64).floor() as u64
    }
}

/// `part` of `whole` bytes in `whole`'s unit: `131.2 of 218.6 GB`.
pub fn bytes_of(part: u64, whole: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if whole < 1000 {
        return format!("{part} of {whole} B");
    }
    let (mut p, mut w) = (part as f64, whole as f64);
    let mut unit = "B";
    for u in UNITS {
        if w < 1000.0 {
            break;
        }
        p /= 1000.0;
        w /= 1000.0;
        unit = u;
    }
    format!("{p:.1} of {w:.1} {unit}")
}

/// How long a run has left, in words: `Under a minute`, `About 25 min`, `About 3 h 5 min`.
pub fn about(eta_s: u64) -> String {
    match eta_s {
        0..60 => "Under a minute".into(),
        60..3600 => format!("About {} min", eta_s.div_ceil(60)),
        _ => format!("About {} h {} min", eta_s / 3600, eta_s % 3600 / 60),
    }
}

/// The shards in one line: `8 shards, all running · furthest shard 1 (73%) · furthest
/// behind shard 8 (47%)`; by count where the total is not known.
pub fn shards_line(f: &Figures) -> Option<String> {
    let n = f.shards.len();
    if n < 2 {
        return None;
    }
    let mut states: Vec<(&str, usize)> = Vec::new();
    for (_, s) in &f.shards {
        match states.iter_mut().find(|(w, _)| *w == s.as_str()) {
            Some(e) => e.1 += 1,
            None => states.push((s, 1)),
        }
    }
    let state = if states.len() == 1 {
        format!("all {}", states[0].0)
    } else {
        states
            .iter()
            .map(|(s, k)| format!("{k} {s}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let share = f.total.map(|t| t.div_ceil(n as u64));
    let said = |i: usize| {
        let checked = f.shards[i].0;
        match share {
            Some(s) => format!("shard {} ({}%)", i + 1, percent(checked, s)),
            None => format!("shard {} ({} checked)", i + 1, times::count(checked)),
        }
    };
    // The first shard furthest on, and the first furthest behind.
    let mut ahead = 0;
    let mut behind = 0;
    for (i, (c, _)) in f.shards.iter().enumerate() {
        if *c > f.shards[ahead].0 {
            ahead = i;
        }
        if *c < f.shards[behind].0 {
            behind = i;
        }
    }
    Some(format!(
        "{n} shards, {state} \u{b7} furthest {} \u{b7} furthest behind {}",
        said(ahead),
        said(behind)
    ))
}

fn shards_table(f: &Figures) -> String {
    let n = f.shards.len();
    let share = f.total.map(|t| t.div_ceil(n as u64));
    let mut h = String::from(
        "<details class=\"shards\"><summary>Each shard</summary><div class=\"scroll\"><table>\
         <thead><tr><th>Shard</th><th>Checked</th><th>Done</th><th>State</th></tr></thead><tbody>",
    );
    for (i, (c, s)) in f.shards.iter().enumerate() {
        let (of, pct) = match share {
            Some(sh) => (
                format!("{} of {}", times::count(*c), times::count(sh)),
                format!("{}%", percent(*c, sh)),
            ),
            None => (times::count(*c), "&mdash;".to_owned()),
        };
        h.push_str(&format!(
            "<tr><td>{}</td><td>{of}</td><td>{pct}</td><td>{}</td></tr>",
            i + 1,
            esc(s)
        ));
    }
    h.push_str("</tbody></table></div></details>");
    h
}

/// A run's figures as a card's body (`moving`: while it moves, its time left): three figures
/// (checked so far, time left, problems), what it found in what it checked, which adds up to
/// what it checked and, with the total known, to the total; and its shards.
pub fn figures_html(f: &Figures, moving: bool, now_ms: i64) -> String {
    let objects = |n: u64| {
        if n == 1 {
            "object".to_owned()
        } else {
            "objects".to_owned()
        }
    };
    let (big, sub) = match f.total {
        Some(t) => (
            format!("{}%", percent(f.checked, t)),
            match (f.checked_bytes, f.total_bytes) {
                (Some(b), Some(tb)) => format!(
                    "{} of {} {} \u{b7} {}",
                    times::count(f.checked),
                    times::count(t),
                    objects(t),
                    bytes_of(b, tb)
                ),
                _ => format!(
                    "{} of {} {}",
                    times::count(f.checked),
                    times::count(t),
                    objects(t)
                ),
            },
        ),
        None => (
            times::count(f.checked),
            match f.checked_bytes {
                Some(b) => format!(
                    "{} \u{b7} {}; the total is not known",
                    objects(f.checked),
                    bytes(b)
                ),
                None => format!("{}; the total is not known", objects(f.checked)),
            },
        ),
    };
    let first = if f.scan {
        "Listed so far"
    } else if moving {
        "Checked so far"
    } else {
        "Checked"
    };
    let mut h = format!(
        "<div class=\"figures\"><div class=\"figure\"><p class=\"label\">{first}</p>\
         <p class=\"big\">{}</p><p class=\"meta\">{}</p></div>",
        esc(&big),
        esc(&sub)
    );
    let started = f
        .started_ms
        .map(|s| format!("Started {}", times::in_text(s, now_ms)))
        .unwrap_or_default();
    if moving {
        let (left, done) = match (f.eta_s, f.ends_ms) {
            (Some(eta), _) => (
                about(eta),
                format!(
                    ", done {}",
                    times::clock_in_text(now_ms + i64::try_from(eta).unwrap_or(0) * 1000, now_ms)
                ),
            ),
            (None, Some(end)) => (
                "Not known".into(),
                format!(
                    "; its approved time ends {}",
                    times::until_in_text(end, now_ms)
                ),
            ),
            (None, None) => ("Not known".into(), String::new()),
        };
        h.push_str(&format!(
            "<div class=\"figure\"><p class=\"label\">Time left</p><p class=\"big\">{}</p>\
             <p class=\"meta\">{started}{done}</p></div>",
            esc(&left)
        ));
    } else if let Some(s) = f.started_ms {
        h.push_str(&format!(
            "<div class=\"figure\"><p class=\"label\">Started</p><p class=\"big\">{}</p></div>",
            times::at(s, now_ms)
        ));
    }
    let problems = f.problems();
    if problems == 0 {
        h.push_str(
            "<div class=\"figure problems\"><p class=\"label\">Problems</p><p class=\"big\">None</p></div>",
        );
    } else {
        let mut what = Vec::new();
        for (n, word) in [
            (f.conflicts, "conflicts"),
            (f.failed, "failed"),
            (f.skipped, "skipped"),
        ] {
            if n > 0 {
                what.push(format!("{} {word}", times::count(n)));
            }
        }
        h.push_str(&format!(
            "<div class=\"figure problems hot\"><p class=\"label\">Problems</p><p class=\"big\">{}</p>\
             <p class=\"meta\">{}</p></div>",
            times::count(problems),
            esc(&what.join(", "))
        ));
    }
    h.push_str("</div>");
    if !f.scan {
        let decided = f.new.saturating_add(f.already).saturating_add(problems);
        let other = f.checked.saturating_sub(decided);
        let mut items = vec![
            (
                f.new,
                if f.dry_run {
                    "would be copied in"
                } else {
                    "copied in"
                },
                "",
            ),
            (f.already, "already there", ""),
        ];
        if problems > 0 {
            items.push((problems, "with problems", " class=\"hot\""));
        }
        if other > 0 {
            items.push((other, "otherwise decided", ""));
        }
        if let Some(t) = f.total {
            items.push((t.saturating_sub(f.checked), "still to check", ""));
        }
        h.push_str(&format!(
            "<h4>What it found in the {} checked</h4><ul class=\"found\">",
            times::count(f.checked)
        ));
        for (n, word, class) in items {
            h.push_str(&format!(
                "<li{class}><b>{}</b> {word}</li>",
                times::count(n)
            ));
        }
        h.push_str("</ul>");
    }
    if let Some(line) = shards_line(f) {
        h.push_str(&format!("<p class=\"meta\">{}</p>", esc(&line)));
        h.push_str(&shards_table(f));
    }
    h
}

/// The head of a run's card or row: what it is, its id, and its state.
fn run_head(kind: &str, run: &str, status: &str, note: &str) -> String {
    format!(
        "<div class=\"head\"><span class=\"chip\">{}</span><h3><code>{}</code></h3>{note}\
         <span class=\"tag run-{s}\">{s}</span></div>",
        esc(kind),
        esc(run),
        s = esc(status),
    )
}

/// A dry run's or a scan's note after its id.
fn run_note(r: &RunRow<'_>) -> &'static str {
    if r.head.scanning {
        "<span class=\"meta\">scan</span>"
    } else if r.head.dry_run {
        "<span class=\"meta\">dry run</span>"
    } else {
        ""
    }
}

/// What the owner may do to a run of this space in its state: Stop after this batch and Stop
/// now while it moves (Stop now asks the stop first, then ends it); Stop now while it stops;
/// Restart and Abandon once stopped or idle. A shard has none: they are its run's.
pub fn run_actions(r: &RunRow<'_>) -> String {
    let h = &r.head;
    let run = esc(h.run);
    if h.parent.is_some() {
        return String::new();
    }
    if imports::may_stop(h.status) {
        format!(
            "<button type=\"button\" class=\"btn\" data-run-stop=\"{run}\">Stop after this batch</button> \
             <button type=\"button\" class=\"btn\" data-run-halt=\"{run}\" data-stop-first \
             title=\"Ends it without the objects in hand: a restart asks them again\">Stop now</button>"
        )
    } else if imports::may_halt(h.status) {
        format!(
            "<button type=\"button\" class=\"btn\" data-run-halt=\"{run}\" \
             title=\"Ends it without the objects in hand: a restart asks them again\">Stop now</button>"
        )
    } else if imports::may_continue(h.status) {
        format!(
            "<button type=\"button\" class=\"btn btn-primary\" data-run-restart=\"{run}\">Restart</button> \
             <button type=\"button\" class=\"btn btn-quiet\" data-run-abandon=\"{run}\">Abandon</button>"
        )
    } else {
        String::new()
    }
}

/// What may be asked of a trusted space's run: as [`run_actions`], sent there.
fn peer_actions(p: &PeerRead, r: &SharedRun) -> String {
    let data = format!(
        "data-platform=\"{}\" data-space=\"{}\" data-run=\"{}\"",
        esc(&p.platform),
        esc(&p.space),
        esc(&r.run)
    );
    if imports::may_stop(&r.status) {
        format!(
            "<button type=\"button\" class=\"btn\" data-remote-run-stop {data}>Stop after this batch</button> \
             <button type=\"button\" class=\"btn\" data-remote-run-halt data-stop-first {data} \
             title=\"Ends it without the objects in hand: a restart asks them again\">Stop now</button>"
        )
    } else if imports::may_halt(&r.status) {
        format!(
            "<button type=\"button\" class=\"btn\" data-remote-run-halt {data} \
             title=\"Ends it without the objects in hand: a restart asks them again\">Stop now</button>"
        )
    } else if imports::may_continue(&r.status) {
        format!(
            "<button type=\"button\" class=\"btn btn-primary\" data-remote-run-restart {data}>Restart</button> \
             <button type=\"button\" class=\"btn btn-quiet\" data-remote-run-abandon {data}>Abandon</button>"
        )
    } else {
        String::new()
    }
}

fn acts_row(acts: &str) -> String {
    if acts.is_empty() {
        String::new()
    } else {
        format!("<p class=\"row acts\">{acts}</p>")
    }
}

/// A place the script fills with the run's whole view when it is opened.
fn more(attr: &str, run: &str) -> String {
    format!(
        "<details class=\"more\" {attr}=\"{}\"><summary>All its figures</summary>\
         <div class=\"more-body\"><p class=\"meta\">Read when opened.</p></div></details>",
        esc(run)
    )
}

/// A hydration of this space that moves, as Running now shows it.
pub fn run_card(space: &str, r: &RunRow<'_>, now_ms: i64) -> String {
    let h = &r.head;
    let mut out = format!(
        "<article class=\"card run\" data-space=\"{}\" data-kind=\"run\" data-run=\"{}\">{}",
        esc(space),
        esc(h.run),
        run_head("Hydration", h.run, h.status, run_note(r))
    );
    out.push_str(&figures_html(&Figures::of_run(r), true, now_ms));
    if let Some(e) = &r.error {
        out.push_str(&format!("<p class=\"error\">{}</p>", esc(e)));
    }
    out.push_str(&acts_row(&run_actions(r)));
    out.push_str(&more("data-run-more", h.run));
    out.push_str("</article>\n");
    out
}

/// An import of this space under way, as Running now shows it.
pub fn copy_card(space: &str, r: &CopyRow<'_>, now_ms: i64) -> String {
    let mut out = format!(
        "<article class=\"card run\" data-space=\"{}\" data-kind=\"run\" data-run=\"{}\">{}",
        esc(space),
        esc(r.run),
        run_head("Import", r.run, r.status, "")
    );
    out.push_str(&figures_html(&Figures::of_copy(r), true, now_ms));
    if let Some(e) = r.error {
        out.push_str(&format!("<p class=\"error\">{}</p>", esc(e)));
    }
    out.push_str(&acts_row(&copies::actions(r)));
    out.push_str(&more("data-copy-more", r.run));
    out.push_str("</article>\n");
    out
}

/// A trusted space's run that moves: counts only, never its paths or error text.
pub fn peer_run_card(p: &PeerRead, r: &SharedRun, now_ms: i64) -> String {
    let mut out = format!(
        "<article class=\"card run\" data-space=\"{}\" data-kind=\"run\" data-run=\"{}\">{}",
        esc(&p.space),
        esc(&r.run),
        run_head(
            "Hydration",
            &r.run,
            &r.status,
            &format!("<span class=\"tag\">on {}</span>", esc(&p.space))
        )
    );
    out.push_str(&figures_html(&Figures::of_shared(r), true, now_ms));
    if r.error {
        out.push_str("<p class=\"meta\">It has an error line, read on that space only.</p>");
    }
    out.push_str(&acts_row(&peer_actions(p, r)));
    out.push_str("</article>\n");
    out
}

/// One item of Past activity: a `<details>` whose summary says what it was and when, and
/// which opens to it. `at_ms` is its place on the timeline.
fn past_item(
    space: &str,
    kind: &str,
    run: Option<&str>,
    at_ms: i64,
    summary: &str,
    body: &str,
    now_ms: i64,
) -> String {
    format!(
        "<details class=\"item past-item\" data-space=\"{}\" data-kind=\"{kind}\"{} data-at=\"{at_ms}\">\
         <summary>{summary} <span class=\"meta when\">{}</span></summary><div class=\"item-body\">{body}</div></details>\n",
        esc(space),
        run.map(|r| format!(" data-run=\"{}\"", esc(r)))
            .unwrap_or_default(),
        times::at(at_ms, now_ms),
    )
}

/// What a proposal changes first, for its summary.
fn first_line(lines: &[String], kinds: &[String]) -> String {
    let n = lines.len();
    match lines
        .iter()
        .zip(kinds)
        .find(|(_, k)| k.as_str() != "unchanged")
    {
        Some((l, _)) if n > 1 => {
            format!("{} <span class=\"meta\">and {} more</span>", esc(l), n - 1)
        }
        Some((l, _)) => esc(l),
        None => format!("{n} unchanged"),
    }
}

fn status_chip(status: &str) -> String {
    let first = status.split(',').next().unwrap_or("");
    format!(
        "<span class=\"chip st-{}\">{}</span>",
        esc(first),
        esc(status)
    )
}

/// One of this space's proposals in Past activity.
pub fn past_proposal(space: &str, p: &ProposalView<'_>, at_ms: i64, now_ms: i64) -> String {
    past_item(
        space,
        "proposal",
        None,
        at_ms,
        &format!(
            "{} <span class=\"what\">Proposal <code>{}</code>: {}</span>",
            status_chip(p.status),
            esc(p.id),
            first_line(p.lines, p.kinds)
        ),
        &proposal_card(space, p, now_ms),
        now_ms,
    )
}

/// One of this space's hydrations in Past activity: how it ended, its figures, what may be
/// done to it, and its whole view when opened.
pub fn past_run(space: &str, r: &RunRow<'_>, at_ms: i64, now_ms: i64) -> String {
    let h = &r.head;
    let mut body = figures_html(&Figures::of_run(r), false, now_ms);
    body.push_str(&acts_row(&run_actions(r)));
    body.push_str(&more("data-run-more", h.run));
    past_item(
        space,
        "run",
        Some(h.run),
        at_ms,
        &format!(
            "{} <span class=\"what\">Hydration <code>{}</code>{}</span>",
            status_chip(h.status),
            esc(h.run),
            if run_note(r).is_empty() {
                String::new()
            } else {
                format!(" {}", run_note(r))
            }
        ),
        &body,
        now_ms,
    )
}

/// One of this space's imports in Past activity.
pub fn past_copy(space: &str, r: &CopyRow<'_>, at_ms: i64, now_ms: i64) -> String {
    let mut body = figures_html(&Figures::of_copy(r), false, now_ms);
    body.push_str(&acts_row(&copies::actions(r)));
    body.push_str(&more("data-copy-more", r.run));
    past_item(
        space,
        "run",
        Some(r.run),
        at_ms,
        &format!(
            "{} <span class=\"what\">Import <code>{}</code></span>",
            status_chip(r.status),
            esc(r.run)
        ),
        &body,
        now_ms,
    )
}

/// One hour's reads of one bucket under a read grant (`buckets.read`, plan.md Q).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadsRow<'a> {
    pub grant: &'a str,
    /// The proposer key that read.
    pub key: &'a str,
    pub bucket: &'a str,
    /// What it read, in words (`listed 3 pages and read 2 MiB`).
    pub words: String,
}

/// An hour's reads in Past activity: who read what of which bucket, under which grant.
pub fn past_reads(space: &str, r: &ReadsRow<'_>, at_ms: i64, now_ms: i64) -> String {
    past_item(
        space,
        "reads",
        None,
        at_ms,
        &format!(
            "<span class=\"chip\">read</span> <span class=\"what\">Key <code>{}</code> {} from \
             <code>{}</code></span>",
            esc(r.key),
            esc(&r.words),
            esc(r.bucket)
        ),
        &format!(
            "<p class=\"meta\">Under read grant <code>{}</code>, in the hour from {}. \
             Revoke it in Settings &rsaquo; Grants.</p>",
            esc(r.grant),
            times::at(at_ms, now_ms)
        ),
        now_ms,
    )
}

/// What Past activity holds: one of this space's proposals, hydrations or imports, or an
/// hour's reads under a read grant.
#[derive(Clone, Debug)]
pub enum Past<'a> {
    Proposal(ProposalView<'a>),
    Run(Box<RunRow<'a>>),
    Copy(CopyRow<'a>),
    Reads(ReadsRow<'a>),
}

/// An item of Past activity and its place on the timeline: a proposal's when it was made, a
/// run's when it last moved (it ended then).
#[derive(Clone, Debug)]
pub struct PastItem<'a> {
    pub at_ms: i64,
    pub item: Past<'a>,
}

impl PastItem<'_> {
    fn html(&self, space: &str, now_ms: i64) -> String {
        match &self.item {
            Past::Proposal(p) => past_proposal(space, p, self.at_ms, now_ms),
            Past::Run(r) => past_run(space, r, self.at_ms, now_ms),
            Past::Copy(c) => past_copy(space, c, self.at_ms, now_ms),
            Past::Reads(r) => past_reads(space, r, self.at_ms, now_ms),
        }
    }
}

/// Items of Past activity (`(at_ms, html)`, newest first) grouped by their UTC day, each day
/// headed in words. The script groups them again in the viewer's zone.
pub fn days(items: &[(i64, String)], now_ms: i64) -> String {
    let mut h = String::new();
    let mut open: Option<String> = None;
    for (at, item) in items {
        let key = times::day_key(*at);
        if open.as_deref() != Some(key.as_str()) {
            if open.is_some() {
                h.push_str("</div></section>\n");
            }
            h.push_str(&format!(
                "<section class=\"day\" data-day=\"{}\"><h3>{}</h3><div class=\"stack\">\n",
                esc(&key),
                times::day(*at, now_ms)
            ));
            open = Some(key);
        }
        h.push_str(item);
    }
    if open.is_some() {
        h.push_str("</div></section>\n");
    }
    h
}

/// What moves now, of this space.
#[derive(Clone, Debug, Default)]
pub struct Running<'a> {
    /// Proposals approved and being applied (or held for a delegate's grant).
    pub proposals: Vec<ProposalView<'a>>,
    /// Hydrations that move (queued, running, stopping).
    pub runs: Vec<RunRow<'a>>,
    /// Imports under way.
    pub copies: Vec<CopyRow<'a>>,
}

impl Running<'_> {
    /// Its items, as Running now draws them.
    pub fn html(&self, space: &str, now_ms: i64) -> String {
        let mut h = String::new();
        for p in &self.proposals {
            h.push_str(&proposal_card(space, p, now_ms));
        }
        for r in &self.runs {
            h.push_str(&run_card(space, r, now_ms));
        }
        for c in &self.copies {
            h.push_str(&copy_card(space, c, now_ms));
        }
        h
    }

    pub fn len(&self) -> usize {
        self.proposals.len() + self.runs.len() + self.copies.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// What a page of Past activity draws: its items grouped by day.
pub fn past_html(space: &str, p: &Paged<PastItem<'_>>, now_ms: i64) -> String {
    let items: Vec<(i64, String)> = p
        .items
        .iter()
        .map(|i| (i.at_ms, i.html(space, now_ms)))
        .collect();
    days(&items, now_ms)
}

/// A page of Past activity ([`PAST`]): its items by day, and whether there are older ones.
pub fn past_view(space: &str, p: &Paged<PastItem<'_>>, now_ms: i64) -> Reply {
    Reply::json(
        200,
        json!({
            "ok": true,
            "html": past_html(space, p, now_ms),
            "page": p.page,
            "more": p.page + 1 < p.pages(),
        }),
    )
}

/// What New run offers for this space: a hydration's form (filled from the selection, the
/// large-object read rate last measured), an import's card, or why there is none.
#[derive(Clone, Debug, Default)]
pub struct NewRun<'a> {
    pub hydrate: Option<StartForm>,
    pub rate: Option<f64>,
    pub import: Option<Result<&'a SourceView, &'a str>>,
}

/// New run: a sheet opened from Proposals, a hydration or an import of a space, its source
/// the selection's (read only), Check and Propose. The trusted spaces' forms are added by the
/// script once they are read ([`peer_forms`]); without it, every form is listed.
pub fn new_run(space: &str, n: &NewRun<'_>) -> String {
    let mut forms = String::new();
    if let Some(f) = &n.hydrate {
        forms.push_str(&format!(
            "<div class=\"new-form\" data-new-kind=\"hydration\" data-new-space=\"{}\">{}</div>",
            esc(space),
            imports::start_form_fixed(f, n.rate)
        ));
    }
    match &n.import {
        Some(Ok(s)) => forms.push_str(&format!(
            "<div class=\"new-form\" data-new-kind=\"import\" data-new-space=\"{}\">{}</div>",
            esc(space),
            copies::start_card(s)
        )),
        Some(Err(why)) => forms.push_str(&format!(
            "<div class=\"new-form\" data-new-kind=\"import\" data-new-space=\"{}\"><section class=\"card\">\
             <p class=\"label\">Start</p><h2>Copy a bucket into R2</h2><p class=\"meta\">{}</p></section></div>",
            esc(space),
            esc(why)
        )),
        None => {}
    }
    format!(
        "<details id=\"new-run\" class=\"sheet\"><summary class=\"btn btn-primary\">New run</summary>\
         <div class=\"sheet-body\"><p class=\"meta\">A hydration turns a bucket's files into the space's \
         blobs; an import copies a source bucket into a temporary one first. Each is proposed, then \
         approved with your passkey. The source is the space's selection, read only: it is changed in \
         the space's record, <code>.pigeon/space.toml</code>, by a proposal.</p>\
         <p class=\"row choose\" hidden><label>What <select id=\"new-kind\"><option value=\"hydration\">Hydration</option>\
         <option value=\"import\">Import</option></select></label> <label>Space <select id=\"new-space\">\
         <option value=\"{s}\">{s}</option></select></label></p>\
         <div id=\"new-run-forms\">{forms}</div>\
         <p class=\"empty\" id=\"new-run-none\"{none}>Nothing can start here: no space selects \
         <code>buckets.hydrate</code> or <code>buckets.import</code>.</p></div></details>",
        s = esc(space),
        none = if forms.is_empty() { "" } else { " hidden" },
    )
}

/// The trusted spaces' forms for New run: a hydration of each that shares its imports and
/// selects `buckets.hydrate`, filled from that selection.
pub fn peer_forms(peers: &[PeerRead]) -> String {
    let mut h = String::new();
    for p in peers.iter().filter(|p| shares_runs(p)) {
        if let Some(s) = p.imports.as_ref().and_then(|i| i.selection.as_ref()) {
            h.push_str(&format!(
                "<div class=\"new-form\" data-new-kind=\"hydration\" data-new-space=\"{}\">{}</div>",
                esc(&p.space),
                peer_start(p, s)
            ));
        }
    }
    h
}

/// A trusted space's start form, filled from its selection: the source read only, the
/// prefix, dry run, minutes, limits and why editable. Check asks that space what the job picks
/// up; Propose files it there, for the passkey here.
fn peer_start(p: &PeerRead, s: &SharedSelection) -> String {
    format!(
        "<section class=\"card peer-run-start\" data-platform=\"{}\" data-space=\"{}\"><p class=\"label\">Hydrate {}</p>\
         <h2>From <code>{}</code></h2>\
         <p class=\"meta\">The source is that space's selection. Its key is that space's Worker secret, \
         never entered here. Check asks that space what the job picks up; Propose files it there, \
         and it waits for your passkey under Waiting for you.</p><div class=\"fields\">{}</div>\
         <p class=\"row\"><button type=\"button\" class=\"btn\" data-remote-run-check>Check</button> \
         <button type=\"button\" class=\"btn btn-primary\" data-remote-run-start disabled>Propose</button></p>\
         <div data-remote-run-checked aria-live=\"polite\"></div></section>\n",
        esc(&p.platform),
        esc(&p.space),
        esc(&p.space),
        esc(&format!("{}:{}", s.account, s.bucket)),
        imports::source_fixed_fields(&StartForm::from_shared(s)),
    )
}

/// Whether this console reads a trusted space's runs: it shares `web.console.imports`.
pub fn shares_runs(p: &PeerRead) -> bool {
    p.tools.iter().any(|t| t == IMPORTS) && p.imports.is_some()
}

/// Whether a proposal's status says it is being applied: approved and queued, running, or
/// held for a delegate's grant.
pub fn applying(status: &str) -> bool {
    matches!(
        status.split(',').next().unwrap_or(""),
        "approved" | "running" | "held"
    )
}

/// A trusted space's proposal, read only (one it approves and that waits is a card of
/// Waiting for you, answered there).
fn peer_proposal_card(p: &PeerRead, q: &SharedProposal, now_ms: i64) -> String {
    let mut h = format!(
        "<article class=\"card proposal {}\" data-space=\"{}\" data-kind=\"proposal\" data-state=\"closed\">\n\
         <div class=\"head\"><span class=\"chip accent\">{}</span><h3>Proposal <code>{}</code></h3>\
         <span class=\"tag\">{}</span></div>\n<p class=\"meta\">Proposed {}{}",
        esc(q.status.split(',').next().unwrap_or("")),
        esc(&p.space),
        esc(&p.space),
        esc(&q.id),
        esc(&q.status),
        times::in_text(q.created_ms, now_ms),
        q.by.as_deref()
            .map(|b| format!(" by {}", esc(b)))
            .unwrap_or_default(),
    );
    let mut prev = q.created_ms;
    let mut first = true;
    let mut step = |what: String, at: i64, h: &mut String| {
        h.push_str(&format!(
            " \u{b7} {what} {} {}",
            times::gap(prev, at),
            if first { "later" } else { "after that" }
        ));
        prev = at;
        first = false;
    };
    if let Some(at) = q.approved_ms {
        step("approved".into(), at, &mut h);
    }
    if let Some(o) = &q.outcome {
        step(format!("ran: {}", esc(&o.status)), o.at_ms, &mut h);
        if let Some(r) = &o.reason {
            h.push_str(&format!(" &mdash; {}", esc(r)));
        }
    }
    h.push_str(".</p>\n");
    h.push_str(&lines_list(&q.lines, &q.kinds));
    h.push_str(&format!(
        "<p class=\"meta\"><code class=\"digest\" title=\"{}\">{}</code></p></article>\n",
        esc(&q.digest),
        esc(&short(&q.digest))
    ));
    h
}

/// A trusted space's items of the timeline: what moves (its proposals being applied, its
/// runs that move) and its past (its proposals decided, its runs ended, each `(at_ms, html)`).
/// Runs only where it shares `web.console.imports`, and only as it shares them.
pub fn peer_items(p: &PeerRead, now_ms: i64) -> (String, Vec<(i64, String)>) {
    let mut running = String::new();
    let mut past = Vec::new();
    for q in p.proposals.iter().flatten().take(10) {
        if q.status == "waiting" {
            continue;
        }
        if applying(&q.status) && q.outcome.is_none() {
            running.push_str(&peer_proposal_card(p, q, now_ms));
            continue;
        }
        let at = q.created_ms;
        past.push((
            at,
            past_item(
                &p.space,
                "proposal",
                None,
                at,
                &format!(
                    "{} <span class=\"what\">Proposal <code>{}</code> on {}: {}</span>",
                    status_chip(&q.status),
                    esc(&q.id),
                    esc(&p.space),
                    first_line(&q.lines, &q.kinds)
                ),
                &peer_proposal_card(p, q, now_ms),
                now_ms,
            ),
        ));
    }
    if shares_runs(p) {
        for r in p.imports.iter().flat_map(|s| &s.runs) {
            if imports::moving(&r.status) {
                running.push_str(&peer_run_card(p, r, now_ms));
                continue;
            }
            let at = r
                .ended_ms
                .or(r.updated_ms)
                .or(r.started_ms)
                .unwrap_or(r.created_ms);
            let mut body = figures_html(&Figures::of_shared(r), false, now_ms);
            body.push_str(&acts_row(&peer_actions(p, r)));
            // Its scan and where its time went, as shared: counts only.
            let mut more = String::new();
            if let Some(sc) = &r.scan {
                more.push_str(&imports::scan_section(sc, false));
            }
            if let Some(t) = &r.timings {
                more.push_str(&imports::timings_section(t));
            }
            if !more.is_empty() {
                body.push_str(&format!(
                    "<details class=\"more\"><summary>All its figures</summary><div class=\"more-body\">{more}</div></details>"
                ));
            }
            past.push((
                at,
                past_item(
                    &p.space,
                    "run",
                    Some(&r.run),
                    at,
                    &format!(
                        "{} <span class=\"what\">Hydration <code>{}</code> on {}</span>",
                        status_chip(&r.status),
                        esc(&r.run),
                        esc(&p.space)
                    ),
                    &body,
                    now_ms,
                ),
            ));
        }
    }
    (running, past)
}

/// The filters above the timeline: by space, each with how many items it has on the page,
/// and by kind. The script shows them and keeps the counts; without it they are hidden.
pub fn filters(space: &str, count: usize) -> String {
    format!(
        "<div id=\"filters\" class=\"filters\" hidden><div class=\"chips\" role=\"group\" aria-label=\"Space\">\
         <button type=\"button\" class=\"chip-btn\" data-filter-space=\"\" aria-pressed=\"true\">All spaces \
         <span class=\"n\">{count}</span></button>\
         <button type=\"button\" class=\"chip-btn\" data-filter-space=\"{s}\" aria-pressed=\"false\">{s} \
         <span class=\"n\">{count}</span></button></div>\
         <div class=\"chips\" role=\"group\" aria-label=\"Kind\">\
         <button type=\"button\" class=\"chip-btn\" data-filter-kind=\"\" aria-pressed=\"true\">Everything</button>\
         <button type=\"button\" class=\"chip-btn\" data-filter-kind=\"proposal\" aria-pressed=\"false\">Proposals</button>\
         <button type=\"button\" class=\"chip-btn\" data-filter-kind=\"run\" aria-pressed=\"false\">Runs</button>\
         <button type=\"button\" class=\"chip-btn\" data-filter-kind=\"reads\" aria-pressed=\"false\">Reads</button></div></div>\n",
        s = esc(space),
    )
}
