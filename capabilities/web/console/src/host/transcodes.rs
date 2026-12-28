//! Transcodes in the console: the space's runs of `media.transcode`, each making lighter copies
//! of its videos, sounds and pictures, and what the owner may do to one. The **Transcodes** view
//! (`#transcodes`, one run at `#transcodes/<run>`), read into the page's run box.
//!
//! A run is kept by the host at `_pigeon/console/transcodes/<run>.json`; this module renders what
//! the host reads of it ([`TranscodeRow`], [`TranscodeDetail`]). It names files by the start of
//! their SHA-256 only.
//!
//! Who may do what:
//!
//! - **Stop** ([`TRANSCODE_STOP`], `{run}`): before the next file, or the next piece of a long
//!   video. The session is enough: it narrows. Only a run [`may_stop`].
//! - **Resume** ([`TRANSCODE_RESUME`], `{run}`): a stopped run's continuation is proposed as a new
//!   `media.transcode.start`, which the owner approves with the passkey.
//! - **Start**: `pigeon transcode start`, proposed as a `media.transcode.start` write.
//!
//! A proposer key may read the runs ([`TRANSCODE_STATUS`]) and ask the same.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Reply, esc, times};

pub use super::exports::{may_resume, may_stop, run_query, under_way};

/// The runs, newest first: [`transcodes_view`].
pub const TRANSCODES_VIEW: &str = "/_pigeon/console/view/transcodes";
/// One run (`?run=<id>`): [`transcode_view`].
pub const TRANSCODE_VIEW: &str = "/_pigeon/console/view/transcode";
/// `{run}`: stop a run.
pub const TRANSCODE_STOP: &str = "/_pigeon/console/transcodes/stop";
/// `{run}`: propose a stopped run's continuation.
pub const TRANSCODE_RESUME: &str = "/_pigeon/console/transcodes/resume";
/// `{run?}`: the runs as data, or one with its summary and its machines.
pub const TRANSCODE_STATUS: &str = "/_pigeon/console/transcodes/status";

/// How many runs the view lists, newest first.
pub const TRANSCODES_SHOWN: usize = 20;
/// How many files a run's view lists of those made, and of those not made.
pub const FILES_LISTED: usize = 20;

/// What [`TRANSCODE_STOP`] is sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscodeAsk {
    pub run: String,
}

/// What [`TRANSCODE_RESUME`] is sent: the stopped run, and the proposal's reason and approved
/// minutes (the run's own when not given).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscodeResumeAsk {
    pub run: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub max_minutes: Option<u64>,
}

/// What [`TRANSCODE_STATUS`] is sent: one run, or the newest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscodeStatusAsk {
    #[serde(default)]
    pub run: Option<String>,
}

/// A start, as `pigeon transcode start` asks it. What is left empty is the selection's, or no
/// bound.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscodeForm {
    /// Of `video`, `audio` and `image`; all three when empty.
    #[serde(default)]
    pub kinds: Vec<String>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub max_minutes: Option<u64>,
    #[serde(default)]
    pub max_files: Option<u64>,
    #[serde(default)]
    pub max_bytes: Option<u64>,
    #[serde(default)]
    pub max_size: Option<u64>,
    #[serde(default)]
    pub shards: Option<u32>,
}

/// A run's figures, summed over its machines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Figures {
    pub listed: u64,
    pub media: u64,
    /// Files with a copy already.
    pub held: u64,
    pub made: u64,
    pub made_from_bytes: u64,
    pub made_bytes: u64,
    /// Files left as they are: a copy would save too little, or it moves, or nothing reads it.
    pub left: u64,
    pub failed: u64,
    pub would_take: u64,
    pub would_take_bytes: u64,
}

/// A run as its row shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranscodeRow<'a> {
    pub run: &'a str,
    /// `queued`, `running`, `stopping`, `done`, `stopped` or `failed`.
    pub status: &'a str,
    /// What the owner asked that the host has not done yet: `stop`.
    pub asked: Option<&'a str>,
    /// What the job does, in a line.
    pub says: String,
    pub dry_run: bool,
    pub figures: Figures,
    pub approved_by: &'a str,
    pub queued_ms: i64,
    pub updated_ms: Option<i64>,
    /// When its approved time ends, once it has started.
    pub ends_ms: Option<i64>,
    pub error: Option<&'a str>,
}

/// A file made: its SHA-256, media type, size, the copy's size, and how alike the two are in
/// thousandths.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MadeLine {
    pub sha256: String,
    pub mime: String,
    pub size: u64,
    pub output_size: u64,
    pub similarity: Option<u16>,
}

/// What a run's own view adds to its row, once it has ended.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranscodeDetail {
    pub made: Vec<MadeLine>,
    /// SHA-256, media type, and why.
    pub failures: Vec<(String, String, String)>,
    pub problems: Vec<String>,
}

/// Bytes as a person reads them, in powers of ten.
pub fn size_text(n: u64) -> String {
    for (unit, by) in [("TB", 1e12), ("GB", 1e9), ("MB", 1e6), ("KB", 1e3)] {
        if n as f64 >= by {
            return format!("{:.1} {unit}", n as f64 / by);
        }
    }
    format!("{n} bytes")
}

fn status_text(r: &TranscodeRow<'_>) -> String {
    match r.asked {
        Some(a) => format!("{} ({a} asked)", r.status),
        None => r.status.to_owned(),
    }
}

/// The figures in a line: what a dry run would take, else what was made.
pub fn counts_text(r: &TranscodeRow<'_>) -> String {
    let f = &r.figures;
    let span = |n: u64, what: &str| format!("<span><b>{n}</b> {what}</span>");
    let mut h = String::from("<span class=\"counters\">");
    if r.dry_run {
        h.push_str(&span(
            f.would_take,
            &format!("to make ({})", size_text(f.would_take_bytes)),
        ));
    } else {
        h.push_str(&span(
            f.made,
            &format!(
                "made ({} from {})",
                size_text(f.made_bytes),
                size_text(f.made_from_bytes)
            ),
        ));
        h.push_str(&span(f.left, "left as they are"));
        h.push_str(&span(f.failed, "failed"));
    }
    h.push_str(&span(f.held, "had a copy"));
    h.push_str(&span(f.media, &format!("media of {} files", f.listed)));
    h.push_str("</span>");
    h
}

/// The Stop and Resume buttons a run's status allows (none once asked).
pub fn actions(r: &TranscodeRow<'_>) -> String {
    let (what, word) = match r.status {
        _ if r.asked.is_some() => return String::new(),
        s if may_stop(s) => ("stop", "Stop"),
        s if may_resume(s) => ("resume", "Resume"),
        _ => return String::new(),
    };
    format!(
        "<button type=\"button\" class=\"btn\" data-transcode-{what}=\"{}\">{word}</button>",
        esc(r.run)
    )
}

fn row_html(r: &TranscodeRow<'_>) -> String {
    let run = esc(r.run);
    let mut h = format!(
        "<tr data-run=\"{run}\"><td><a href=\"#transcodes/{run}\"><code>{run}</code></a>{dry}</td>\
         <td><span class=\"tag run-{st}\">{status}</span></td><td>{counts}</td><td>{acts}</td></tr>",
        dry = if r.dry_run { " (dry run)" } else { "" },
        st = esc(r.status),
        status = esc(&status_text(r)),
        counts = counts_text(r),
        acts = actions(r),
    );
    if let Some(e) = r.error {
        h.push_str(&format!(
            "<tr class=\"run-error\"><td colspan=\"4\" class=\"meta error\">{}</td></tr>",
            esc(e)
        ));
    }
    h
}

/// The runs, newest first; `why_none` says why the space starts none.
pub fn transcodes_section(rows: &[TranscodeRow<'_>], why_none: Option<&str>) -> String {
    let mut h = format!(
        "<section class=\"card\" id=\"transcodes\"><p class=\"label\">Transcodes</p>\
         <div class=\"title-row\"><h2>Runs</h2><span class=\"meta range\">{} runs</span></div>",
        rows.len()
    );
    if let Some(why) = why_none {
        h.push_str(&format!("<p class=\"meta\">{}</p>", esc(why)));
    }
    if rows.is_empty() {
        h.push_str("<p class=\"empty\">No transcode has run here.</p>");
    } else {
        h.push_str(
            "<div class=\"scroll\"><table class=\"runs\"><thead><tr><th>Run</th><th>Status</th>\
             <th>Files</th><th><span class=\"sr\">Actions</span></th></tr></thead><tbody>",
        );
        h.extend(rows.iter().map(row_html));
        h.push_str("</tbody></table></div>");
    }
    h.push_str(
        "<p class=\"meta\">A start is proposed with <code>pigeon transcode start</code> and approved \
         with your passkey. It adds lighter copies; it never changes or deletes a source.</p></section>\n",
    );
    h
}

/// The runs' view ([`TRANSCODES_VIEW`]).
pub fn transcodes_view(rows: &[TranscodeRow<'_>], why_none: Option<&str>) -> Reply {
    Reply::json(
        200,
        json!({"ok": true, "html": transcodes_section(rows, why_none), "count": rows.len()}),
    )
}

fn list<T>(title: &str, items: &[T], total: u64, line: impl Fn(&T) -> String) -> String {
    if items.is_empty() {
        return String::new();
    }
    let total = total.max(items.len() as u64);
    let mut h = format!("<h3>{} ({total})</h3><ul>", esc(title));
    for i in items.iter().take(FILES_LISTED) {
        h.push_str(&format!("<li>{}</li>", line(i)));
    }
    let shown = FILES_LISTED.min(items.len()) as u64;
    if total > shown {
        h.push_str(&format!(
            "<li class=\"meta\">and {} more: <code>pigeon transcode status</code> lists the first 500</li>",
            total - shown
        ));
    }
    h.push_str("</ul>");
    h
}

/// The start of a SHA-256: enough to find the file by.
fn short(sha256: &str) -> &str {
    sha256.get(..12).unwrap_or(sha256)
}

/// One run: what it does, its figures, what it made and did not, and what may be done to it.
pub fn transcode_section(r: &TranscodeRow<'_>, d: &TranscodeDetail, now_ms: i64) -> String {
    let mut h = format!(
        "<section class=\"card\" data-run=\"{run}\"><p class=\"label\">Transcode{dry}</p>\
         <h2><code>{run}</code> <span class=\"tag run-{st}\">{status}</span></h2><p>{says}.</p><dl>\
         <dt>Files</dt><dd>{counts}</dd><dt>Approved by</dt><dd>{by}</dd><dt>Queued</dt><dd>{queued}</dd>",
        run = esc(r.run),
        dry = if r.dry_run { " (dry run)" } else { "" },
        st = esc(r.status),
        status = esc(&status_text(r)),
        says = esc(&r.says),
        counts = counts_text(r),
        by = esc(r.approved_by),
        queued = times::at(r.queued_ms, now_ms),
    );
    for (title, at) in [("Updated", r.updated_ms), ("Approved until", r.ends_ms)] {
        if let Some(at) = at {
            h.push_str(&format!(
                "<dt>{title}</dt><dd>{}</dd>",
                times::at(at, now_ms)
            ));
        }
    }
    h.push_str("</dl>");
    if let Some(e) = r.error {
        h.push_str(&format!("<p class=\"error\">{}</p>", esc(e)));
    }
    let acts = actions(r);
    if !acts.is_empty() {
        h.push_str(&format!("<p class=\"row\">{acts}</p>"));
    }
    h.push_str(&list(
        "Not made",
        &d.failures,
        r.figures.failed,
        |(sha, mime, why)| {
            format!(
                "<code>{}</code> {}: {}",
                esc(short(sha)),
                esc(mime),
                esc(why)
            )
        },
    ));
    h.push_str(&list("Made", &d.made, r.figures.made, |m| {
        let alike = m
            .similarity
            .map(|s| format!(", {}.{}% alike", s / 10, s % 10));
        format!(
            "<code>{}</code> {}: {} from {}{}",
            esc(short(&m.sha256)),
            esc(&m.mime),
            size_text(m.output_size),
            size_text(m.size),
            alike.unwrap_or_default()
        )
    }));
    h.push_str(&list("Problems", &d.problems, 0, |p| esc(p)));
    h.push_str("</section>\n");
    h
}

/// One run's view ([`TRANSCODE_VIEW`]).
pub fn transcode_view(r: &TranscodeRow<'_>, d: &TranscodeDetail, now_ms: i64) -> Reply {
    Reply::json(
        200,
        json!({"ok": true, "html": transcode_section(r, d, now_ms)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(status: &'static str) -> TranscodeRow<'static> {
        TranscodeRow {
            run: "20261228-transcode-0a1b2c",
            status,
            says: "Makes lighter copies of video files".into(),
            figures: Figures {
                listed: 90,
                media: 40,
                held: 5,
                made: 30,
                made_from_bytes: 41_300_000_000,
                made_bytes: 9_800_000_000,
                left: 3,
                failed: 2,
                ..Figures::default()
            },
            approved_by: "owner",
            ..TranscodeRow::default()
        }
    }

    #[test]
    fn a_run_offers_what_may_be_done_to_it() {
        for (status, offers) in [
            ("queued", Some("stop")),
            ("running", Some("stop")),
            ("stopping", None),
            ("stopped", Some("resume")),
            ("done", None),
            ("failed", None),
        ] {
            let h = actions(&row(status));
            match offers {
                Some(o) => assert!(h.contains(&format!("data-transcode-{o}=")), "{status}: {h}"),
                None => assert_eq!(h, "", "{status}"),
            }
        }
        let asked = TranscodeRow {
            asked: Some("stop"),
            ..row("running")
        };
        assert_eq!(actions(&asked), "");
        assert!(transcodes_section(&[asked], None).contains("running (stop asked)"));
    }

    #[test]
    fn the_views_say_what_was_made_and_what_was_not() {
        let h = transcodes_section(&[row("running")], None);
        assert!(h.contains("href=\"#transcodes/20261228-transcode-0a1b2c\""));
        assert!(h.contains("<b>30</b> made (9.8 GB from 41.3 GB)"), "{h}");
        assert!(h.contains("<b>40</b> media of 90 files"));
        let d = TranscodeDetail {
            made: vec![MadeLine {
                sha256: "ab".repeat(32),
                mime: "video/mp4".into(),
                size: 2_000_000,
                output_size: 999,
                similarity: Some(987),
            }],
            failures: vec![("cd".repeat(32), "video/mp4".into(), "it <broke>".into())],
            problems: vec!["a problem".into()],
        };
        let h = transcode_section(&row("done"), &d, 0);
        assert!(
            h.contains("<code>abababababab</code> video/mp4: 999 bytes from 2.0 MB, 98.7% alike"),
            "{h}"
        );
        assert!(h.contains("<code>cdcdcdcdcdcd</code> video/mp4: it &lt;broke&gt;"));
        assert!(h.contains("and 29 more") && h.contains("a problem"));
        let dry = TranscodeRow {
            dry_run: true,
            figures: Figures {
                would_take: 4,
                would_take_bytes: 4_000,
                ..Figures::default()
            },
            ..row("done")
        };
        assert!(transcodes_section(&[dry], None).contains("<b>4</b> to make (4.0 KB)"));
        assert!(transcodes_section(&[], Some("Not selected.")).contains("Not selected."));
    }
}
