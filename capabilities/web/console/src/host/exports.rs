//! Bucket exports in the console: the space's runs of `buckets.export`, each copying one of the
//! space's R2 buckets into a Backblaze B2 bucket, adding only, and what the owner may do to one.
//! The **Exports** view (`#exports`, one run at `#exports/<run>`), read into the page's run box.
//!
//! A run is kept by the host at `_pigeon/console/exports/<run>.json` and stepped by the
//! space's `Importer` object; this module renders what the host reads of it ([`ExportRow`],
//! [`ExportDetail`]).
//!
//! Who may do what:
//!
//! - **Stop** ([`EXPORT_STOP`], `{run}`): the run stops after the copy in hand (a multipart
//!   upload under way is aborted), checkpointed. The session is enough: it narrows. Only a run
//!   [`may_stop`].
//! - **Resume** ([`EXPORT_RESUME`], `{run}`): a stopped run's continuation, after the last key
//!   each of its shards decided, is proposed as a new `buckets.export.start`, which the owner
//!   approves with the passkey. Only a run [`may_resume`].
//! - **Start**: `pigeon export start`, proposed as a `buckets.export.start` write (a dry run
//!   too: it reads the destination with the key).
//!
//! A proposer key may read the runs ([`EXPORT_STATUS`]) and ask the same (`pigeon export
//! status | stop | resume | compare`). Runs are this space's alone: they are not shared across
//! federation.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Reply, esc, times};

/// The runs, newest first: [`exports_view`].
pub const EXPORTS_VIEW: &str = "/_pigeon/console/view/exports";
/// One run (`?run=<id>`): [`export_view`].
pub const EXPORT_VIEW: &str = "/_pigeon/console/view/export";
/// `{run}`: stop a run, checkpointed.
pub const EXPORT_STOP: &str = "/_pigeon/console/exports/stop";
/// `{run}`: propose a stopped run's continuation.
pub const EXPORT_RESUME: &str = "/_pigeon/console/exports/resume";
/// `{run?}`: the runs as data (one, with its summary and its shards' reports, when `run` is
/// given): `pigeon export status`.
pub const EXPORT_STATUS: &str = "/_pigeon/console/exports/status";

/// How many runs the view lists, newest first.
pub const EXPORTS_SHOWN: usize = 20;
/// How many conflicts, failures and multipart copies a run's view lists of each.
pub const KEYS_LISTED: usize = 20;

/// Whether a run kept with `status` may be stopped: queued or running.
pub fn may_stop(status: &str) -> bool {
    matches!(status, "queued" | "running")
}

/// Whether a run kept with `status` may be continued: stopped.
pub fn may_resume(status: &str) -> bool {
    status == "stopped"
}

/// Whether a run kept with `status` is under way: its host steps it.
pub fn under_way(status: &str) -> bool {
    matches!(status, "queued" | "running" | "stopping")
}

/// What [`EXPORT_STOP`] is sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportAsk {
    pub run: String,
}

/// What [`EXPORT_RESUME`] is sent: the stopped run, and the proposal's reason and approved
/// minutes (the run's own when not given).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportResumeAsk {
    pub run: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub max_minutes: Option<u64>,
}

/// What [`EXPORT_STATUS`] is sent: one run, or the newest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportStatusAsk {
    #[serde(default)]
    pub run: Option<String>,
}

/// A start, as `pigeon export start` asks it of the selection: which bound bucket and prefix,
/// where under the destination's prefix, and the run's budget. Each left empty is the
/// selection's (or the job's default).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportForm {
    /// One of the space's bound buckets; the content bucket when not given.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub prefix: Option<String>,
    /// Under the selection's prefix: the destination's prefix may be narrowed, never moved.
    #[serde(default)]
    pub dest_prefix: Option<String>,
    #[serde(default)]
    pub shards: Option<u32>,
    #[serde(default)]
    pub max_minutes: Option<u64>,
    #[serde(default)]
    pub max_bytes: Option<u64>,
    #[serde(default)]
    pub max_writes: Option<u64>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub accept_retention: bool,
    #[serde(default)]
    pub reason: String,
}

/// A run's figures, summed over its shards.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Figures {
    pub listed: u64,
    pub copied: u64,
    pub bytes_copied: u64,
    pub same: u64,
    pub conflict: u64,
    pub failed: u64,
    pub would_copy: u64,
    pub would_copy_bytes: u64,
}

/// A run as its row shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportRow<'a> {
    pub run: &'a str,
    /// `queued`, `running`, `stopping`, `done`, `stopped` or `failed`.
    pub status: &'a str,
    /// What the owner asked that the host has not done yet: `stop`.
    pub asked: Option<&'a str>,
    /// The source, as `<bucket>/<prefix>`.
    pub source: String,
    /// The destination, as `<B2 bucket>/<prefix>`.
    pub dest: String,
    pub dry_run: bool,
    pub shards: u32,
    pub figures: Figures,
    pub approved_by: &'a str,
    pub queued_ms: i64,
    pub updated_ms: Option<i64>,
    /// When its approved time ends, once it has started.
    pub ends_ms: Option<i64>,
    pub error: Option<&'a str>,
}

/// The two buckets compared, as the view shows it (summed over the shards).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compared {
    pub source: u64,
    pub target: u64,
    pub missing: u64,
    pub extra: u64,
    pub size_differs: u64,
    pub unplaced: u64,
    /// The first keys missing, of another size or unplaced.
    pub keys: Vec<String>,
}

/// What a run's own view adds to its row: from its shards' reports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportDetail {
    /// Keys at the destination at another size: key, destination key, size, its size there.
    pub conflicts: Vec<(String, String, u64, u64)>,
    /// Keys not copied, and why.
    pub failures: Vec<(String, String)>,
    /// Multipart copies: destination key, parts, SHA-256.
    pub multipart: Vec<(String, u32, String)>,
    pub compared: Option<Compared>,
    /// Whether every source key is at the destination, of its size (ended runs).
    pub complete: Option<bool>,
    /// Each shard's run and the last key it decided: where a continuation goes on.
    pub after: Vec<(String, Option<String>)>,
    /// The destination's Object Lock, in words.
    pub lock: Option<String>,
    pub notes: Vec<String>,
    pub problems: Vec<String>,
}

fn status_text(r: &ExportRow<'_>) -> String {
    match r.asked {
        Some(a) => format!("{} ({a} asked)", r.status),
        None => r.status.to_owned(),
    }
}

/// The figures in a line: a dry run's would-copy, else what was copied.
pub fn counts_text(r: &ExportRow<'_>) -> String {
    let f = &r.figures;
    let first = if r.dry_run {
        format!(
            "<span><b>{}</b> would copy ({} bytes)</span>",
            f.would_copy, f.would_copy_bytes
        )
    } else {
        format!(
            "<span><b>{}</b> copied ({} bytes)</span>",
            f.copied, f.bytes_copied
        )
    };
    format!(
        "<span class=\"counters\"><span><b>{}</b> listed</span>{first}<span><b>{}</b> already there</span>\
         <span><b>{}</b> conflict</span><span><b>{}</b> failed</span></span>",
        f.listed, f.same, f.conflict, f.failed
    )
}

/// The Stop and Resume buttons a run's status allows (none once asked).
pub fn actions(r: &ExportRow<'_>) -> String {
    if r.asked.is_some() {
        return String::new();
    }
    let run = esc(r.run);
    let mut h = String::new();
    if may_stop(r.status) {
        h.push_str(&format!(
            "<button type=\"button\" class=\"btn\" data-export-stop=\"{run}\">Stop</button> "
        ));
    }
    if may_resume(r.status) {
        h.push_str(&format!(
            "<button type=\"button\" class=\"btn\" data-export-resume=\"{run}\">Resume</button>"
        ));
    }
    h
}

fn export_tr(r: &ExportRow<'_>) -> String {
    let run = esc(r.run);
    let mut h = format!(
        "<tr data-run=\"{run}\"><td><a href=\"#exports/{run}\"><code>{run}</code></a>{dry}</td>\
         <td><span class=\"tag run-{st}\">{status}</span></td><td><code>{source}</code></td>\
         <td><code>{dest}</code></td><td>{counts}</td><td>{acts}</td></tr>",
        dry = if r.dry_run { " (dry run)" } else { "" },
        st = esc(r.status),
        status = esc(&status_text(r)),
        source = esc(&r.source),
        dest = esc(&r.dest),
        counts = counts_text(r),
        acts = actions(r),
    );
    if let Some(e) = r.error {
        h.push_str(&format!(
            "<tr class=\"run-error\"><td colspan=\"6\" class=\"meta error\">{}</td></tr>",
            esc(e)
        ));
    }
    h
}

/// The runs, newest first; `why_none` says why the space starts none (it selects no
/// `buckets.export`).
pub fn exports_section(rows: &[ExportRow<'_>], why_none: Option<&str>) -> String {
    let mut h = String::from(
        "<section class=\"card\" id=\"exports\"><p class=\"label\">Exports</p><div class=\"title-row\"><h2>Runs</h2>",
    );
    h.push_str(&format!(
        "<span class=\"meta range\">{} runs</span></div>",
        rows.len()
    ));
    if let Some(why) = why_none {
        h.push_str(&format!("<p class=\"meta\">{}</p>", esc(why)));
    }
    if rows.is_empty() {
        h.push_str("<p class=\"empty\">No export has run here.</p>");
    } else {
        h.push_str(
            "<div class=\"scroll\"><table class=\"runs\"><thead><tr><th>Run</th><th>Status</th><th>Source</th>\
             <th>Backblaze B2</th><th>Objects</th><th><span class=\"sr\">Actions</span></th></tr></thead><tbody>",
        );
        for r in rows {
            h.push_str(&export_tr(r));
        }
        h.push_str("</tbody></table></div>");
    }
    h.push_str(
        "<p class=\"meta\">A start is proposed with <code>pigeon export start</code> and approved with \
         your passkey; a dry run too, as it reads the destination with the key.</p></section>\n",
    );
    h
}

/// The runs' view ([`EXPORTS_VIEW`]).
pub fn exports_view(rows: &[ExportRow<'_>], why_none: Option<&str>) -> Reply {
    Reply::json(
        200,
        json!({"ok": true, "html": exports_section(rows, why_none), "count": rows.len()}),
    )
}

fn list<T>(title: &str, items: &[T], total: u64, line: impl Fn(&T) -> String) -> String {
    if total == 0 && items.is_empty() {
        return String::new();
    }
    let total = total.max(items.len() as u64);
    let mut h = format!("<h3>{} ({total})</h3><ul>", esc(title));
    for i in items.iter().take(KEYS_LISTED) {
        h.push_str(&format!("<li>{}</li>", line(i)));
    }
    let shown = KEYS_LISTED.min(items.len()) as u64;
    if total > shown {
        h.push_str(&format!(
            "<li class=\"meta\">and {} more, in the run's report</li>",
            total - shown
        ));
    }
    h.push_str("</ul>");
    h
}

/// One run: its figures, source and destination, the conflicts, failures and multipart
/// copies, the comparison, notes and problems, and what may be done to it.
pub fn export_section(r: &ExportRow<'_>, d: &ExportDetail, now_ms: i64) -> String {
    let mut h = format!(
        "<section class=\"card\" data-run=\"{run}\">\
         <p class=\"label\">Export{dry}</p><h2><code>{run}</code> <span class=\"tag run-{st}\">{status}</span></h2><dl>\
         <dt>Source</dt><dd><code>{source}</code></dd><dt>Backblaze B2</dt><dd><code>{dest}</code></dd>\
         <dt>Objects</dt><dd>{counts}</dd><dt>Approved by</dt><dd>{by}</dd><dt>Queued</dt><dd>{queued}</dd>",
        run = esc(r.run),
        dry = if r.dry_run { " (dry run)" } else { "" },
        st = esc(r.status),
        status = esc(&status_text(r)),
        source = esc(&r.source),
        dest = esc(&r.dest),
        counts = counts_text(r),
        by = esc(r.approved_by),
        queued = times::at(r.queued_ms, now_ms),
    );
    if r.shards > 1 {
        h.push_str(&format!("<dt>Shards</dt><dd>{}</dd>", r.shards));
    }
    if let Some(u) = r.updated_ms {
        h.push_str(&format!(
            "<dt>Updated</dt><dd>{}</dd>",
            times::at(u, now_ms)
        ));
    }
    if let Some(e) = r.ends_ms {
        h.push_str(&format!(
            "<dt>Approved until</dt><dd>{}</dd>",
            times::at(e, now_ms)
        ));
    }
    if let Some(l) = &d.lock {
        h.push_str(&format!("<dt>Object Lock</dt><dd>{}</dd>", esc(l)));
    }
    if let Some(c) = d.complete {
        h.push_str(&format!(
            "<dt>Whole</dt><dd>{}</dd>",
            if c {
                "yes: every source key is in B2, of its size"
            } else {
                "no: see below"
            }
        ));
    }
    h.push_str("</dl>");
    if let Some(e) = r.error {
        h.push_str(&format!("<p class=\"error\">{}</p>", esc(e)));
    }
    let acts = actions(r);
    if !acts.is_empty() {
        h.push_str(&format!("<p class=\"row\">{acts}</p>"));
    }
    if r.status == "stopped" {
        h.push_str("<h3>Stopped after</h3><ul>");
        for (run, after) in &d.after {
            h.push_str(&format!(
                "<li><code>{}</code> {}</li>",
                esc(run),
                match after {
                    Some(k) => format!("<code>{}</code>", esc(k)),
                    None => "no key yet".into(),
                }
            ));
        }
        h.push_str("</ul>");
    }
    h.push_str(&list(
        "Conflicts: at another size in B2, not replaced",
        &d.conflicts,
        r.figures.conflict,
        |(k, dk, s, ds)| {
            format!(
                "<code>{}</code> &rarr; <code>{}</code>: {s} bytes here, {ds} in B2",
                esc(k),
                esc(dk)
            )
        },
    ));
    h.push_str(&list(
        "Failed",
        &d.failures,
        r.figures.failed,
        |(k, why)| format!("<code>{}</code> {}", esc(k), esc(why)),
    ));
    h.push_str(&list(
        "Multipart copies",
        &d.multipart,
        0,
        |(k, parts, sha)| {
            format!(
                "<code>{}</code> in {parts} parts, SHA-256 <code>{}</code>",
                esc(k),
                esc(sha)
            )
        },
    ));
    if let Some(c) = &d.compared {
        h.push_str(&format!(
            "<h3>Compared</h3><p>{} in the source, {} in B2: {} missing, {} of another size, \
             {} unplaced, {} extra (B2's own).</p>",
            c.source, c.target, c.missing, c.size_differs, c.unplaced, c.extra
        ));
        if !c.keys.is_empty() {
            h.push_str("<ul>");
            for k in c.keys.iter().take(KEYS_LISTED) {
                h.push_str(&format!("<li><code>{}</code></li>", esc(k)));
            }
            h.push_str("</ul>");
        }
    }
    for (title, lines) in [("Notes", &d.notes), ("Problems", &d.problems)] {
        if !lines.is_empty() {
            h.push_str(&format!("<h3>{title}</h3><ul>"));
            for l in lines {
                h.push_str(&format!("<li>{}</li>", esc(l)));
            }
            h.push_str("</ul>");
        }
    }
    h.push_str("</section>\n");
    h
}

/// One run's view ([`EXPORT_VIEW`]).
pub fn export_view(r: &ExportRow<'_>, d: &ExportDetail, now_ms: i64) -> Reply {
    Reply::json(
        200,
        json!({"ok": true, "html": export_section(r, d, now_ms)}),
    )
}

/// The run a view path names (`?run=<id>`), when it is a run id.
pub fn run_query(path: &str) -> Option<&str> {
    super::imports::run_query(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(status: &'static str) -> ExportRow<'static> {
        ExportRow {
            run: "20261221-export-home-a-data-0a1b2c",
            status,
            source: "home-a-data/photos/".into(),
            dest: "photos-copy-a/from-r2/".into(),
            shards: 1,
            figures: Figures {
                listed: 5,
                copied: 2,
                bytes_copied: 300,
                same: 1,
                conflict: 1,
                failed: 1,
                ..Figures::default()
            },
            approved_by: "owner",
            ..ExportRow::default()
        }
    }

    #[test]
    fn each_status_offers_what_may_be_done() {
        let running = actions(&row("running"));
        assert!(running.contains("data-export-stop") && !running.contains("data-export-resume"));
        let stopped = actions(&row("stopped"));
        assert!(stopped.contains("data-export-resume") && !stopped.contains("data-export-stop"));
        for ended in ["done", "failed", "stopping"] {
            assert_eq!(actions(&row(ended)), "", "{ended}");
        }
        let asked = ExportRow {
            asked: Some("stop"),
            ..row("running")
        };
        assert_eq!(actions(&asked), "");
        assert!(exports_section(&[asked], None).contains("running (stop asked)"));
        assert!(under_way("stopping") && !under_way("stopped"));
    }

    #[test]
    fn the_view_lists_runs_and_their_figures() {
        let h = exports_section(&[row("running")], None);
        assert!(h.contains("href=\"#exports/20261221-export-home-a-data-0a1b2c\""));
        assert!(h.contains("<b>5</b> listed") && h.contains("<b>2</b> copied (300 bytes)"));
        assert!(h.contains("<b>1</b> already there") && h.contains("<b>1</b> conflict"));
        assert!(h.contains("photos-copy-a/from-r2/"));
        let dry = ExportRow {
            dry_run: true,
            figures: Figures {
                would_copy: 4,
                would_copy_bytes: 40,
                ..Figures::default()
            },
            ..row("done")
        };
        let h = exports_section(&[dry], None);
        assert!(h.contains("(dry run)") && h.contains("<b>4</b> would copy (40 bytes)"));
        let none = exports_section(&[], Some("The record selects no buckets.export."));
        assert!(none.contains("No export has run here."));
        assert!(none.contains("The record selects no buckets.export."));
    }

    #[test]
    fn a_run_s_view_lists_conflicts_failures_multipart_and_the_comparison() {
        let d = ExportDetail {
            conflicts: vec![("a/<1>.jpg".into(), "from-r2/a/<1>.jpg".into(), 10, 11)],
            failures: vec![("b.txt".into(), "the source changed".into())],
            multipart: vec![("from-r2/big.bin".into(), 2, "ab".repeat(32))],
            compared: Some(Compared {
                source: 5,
                target: 4,
                missing: 1,
                keys: vec!["b.txt".into()],
                ..Compared::default()
            }),
            complete: Some(false),
            after: vec![("r-s0".into(), Some("photos/c.jpg".into()))],
            lock: Some("no default retention".into()),
            ..ExportDetail::default()
        };
        let h = export_section(&row("stopped"), &d, 0);
        assert!(h.contains("<code>a/&lt;1&gt;.jpg</code> &rarr;"), "{h}");
        assert!(h.contains("10 bytes here, 11 in B2"));
        assert!(h.contains("<code>b.txt</code> the source changed"));
        assert!(h.contains("in 2 parts, SHA-256"));
        assert!(h.contains("5 in the source, 4 in B2: 1 missing"));
        assert!(h.contains("Stopped after") && h.contains("<code>photos/c.jpg</code>"));
        assert!(h.contains("data-export-resume=\""));
        assert!(h.contains("no: see below") && h.contains("no default retention"));
    }
}
