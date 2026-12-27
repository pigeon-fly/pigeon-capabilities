//! Dehydrating the space in the console (0.11.6): the space's runs of `buckets.dehydrate`,
//! each walking the content index and proving, locking, tombstoning, purging or restoring file
//! blobs whose bytes are in a locked Backblaze B2 copy. The **Dehydrate** view (`#dehydrate`,
//! one run at `#dehydrate/<run>`), read into the page's run box.
//!
//! A run is kept by the host at `_pigeon/console/dehydrates/<run>.json` and stepped by the
//! space's `Importer` objects; this module renders what the host reads of it
//! ([`DehydrateRow`], [`DehydrateDetail`]).
//!
//! Who may do what:
//!
//! - **Start** ([`DEHYDRATE_START`], a [`DehydrateForm`]): a run of one mode (`inventory`,
//!   `verify`, `lock`, `tombstone`, `purge`, `restore`), proposed as `buckets.dehydrate.start`
//!   with its `content.dehydrate.<mode>` write beside it (an inventory alone), approved with the
//!   passkey. A tombstone and a purge are proposed this way too: the view offers them once a
//!   verify, then a tombstone, has ended.
//! - **Stop** ([`DEHYDRATE_STOP`], `{run}`): the session is enough: it narrows.
//! - **Resume** ([`DEHYDRATE_RESUME`], `{run}`): a stopped run's continuation, proposed.
//! - **Restore** ([`DEHYDRATE_RESTORE`], `{run}`): a restore run's report lists the B2 keys of
//!   purged blobs; a `buckets.hydrate` run reading exactly those keys back is proposed for each
//!   B2 bucket (it needs the space's `buckets.hydrate` selection to read that bucket).
//!
//! A proposer key may read the runs ([`DEHYDRATE_STATUS`]) and ask the same (`pigeon dehydrate
//! start | status | stop | resume | restore`).

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Reply, esc, times};

/// The runs, newest first: [`dehydrates_view`].
pub const DEHYDRATES_VIEW: &str = "/_pigeon/console/view/dehydrates";
/// One run (`?run=<id>`): [`dehydrate_view`].
pub const DEHYDRATE_VIEW: &str = "/_pigeon/console/view/dehydrate";
/// A [`DehydrateForm`]: propose a start.
pub const DEHYDRATE_START: &str = "/_pigeon/console/dehydrate/start";
/// `{run}`: stop a run, checkpointed.
pub const DEHYDRATE_STOP: &str = "/_pigeon/console/dehydrate/stop";
/// `{run}`: propose a stopped run's continuation.
pub const DEHYDRATE_RESUME: &str = "/_pigeon/console/dehydrate/resume";
/// `{run}`: propose the `buckets.hydrate` runs a restore's report asks for.
pub const DEHYDRATE_RESTORE: &str = "/_pigeon/console/dehydrate/restore";
/// `{run?}`: the runs as data (one, with its summary and its shards, when `run` is given):
/// `pigeon dehydrate status`.
pub const DEHYDRATE_STATUS: &str = "/_pigeon/console/dehydrate/status";

/// The modes, in the order a space goes through them.
pub const MODES: &[&str] = &[
    "inventory",
    "verify",
    "lock",
    "tombstone",
    "shorten",
    "purge",
    "restore",
];

/// How many runs the view lists, newest first.
pub const DEHYDRATES_SHOWN: usize = 20;
/// How many lines a run's view lists of each list.
pub const LINES_LISTED: usize = 20;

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

/// What [`DEHYDRATE_STOP`] and [`DEHYDRATE_RESTORE`] are sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DehydrateAsk {
    pub run: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// What [`DEHYDRATE_RESUME`] is sent: the stopped run, the proposal's reason and approved
/// minutes (the run's own when not given).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DehydrateResumeAsk {
    pub run: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub max_minutes: Option<u64>,
}

/// What [`DEHYDRATE_STATUS`] is sent: one run, or the newest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DehydrateStatusAsk {
    #[serde(default)]
    pub run: Option<String>,
}

/// A start, as the view's form and `pigeon dehydrate start` ask it: the mode, and the run's
/// budget. The source map and the policy are always the selection's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DehydrateForm {
    /// One of [`MODES`].
    pub mode: String,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub shards: Option<u32>,
    #[serde(default)]
    pub max_minutes: Option<u64>,
    #[serde(default)]
    pub max_reads: Option<u64>,
    #[serde(default)]
    pub max_bytes: Option<u64>,
    /// Only these blobs (SHA-256).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Vec<String>>,
    #[serde(default)]
    pub reason: String,
}

/// A run's figures, summed over its shards: by class, by kept reason, and the throttles.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Figures {
    /// `(name, count)` of every count not 0, in the run's own order.
    pub counts: Vec<(String, u64)>,
    /// `(reason, count)` of the blobs kept.
    pub kept: Vec<(String, u64)>,
    pub failed: u64,
    pub throttled: u64,
    pub throttle_ms: u64,
}

impl Figures {
    fn get(&self, name: &str) -> u64 {
        self.counts
            .iter()
            .find(|(n, _)| n == name)
            .map_or(0, |(_, c)| *c)
    }
}

/// A run as its row shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DehydrateRow<'a> {
    pub run: &'a str,
    pub mode: &'a str,
    /// `queued`, `running`, `stopping`, `done`, `stopped` or `failed`.
    pub status: &'a str,
    /// What the owner asked that the host has not done yet: `stop`.
    pub asked: Option<&'a str>,
    pub dry_run: bool,
    pub shards: u32,
    pub figures: Figures,
    pub approved_by: &'a str,
    pub queued_ms: i64,
    pub updated_ms: Option<i64>,
    pub ends_ms: Option<i64>,
    pub error: Option<&'a str>,
}

/// What a run's own view adds to its row: from its summary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DehydrateDetail {
    /// Blobs not taken, and why: SHA-256, reason.
    pub kept: Vec<(String, String)>,
    /// Blobs whose effect kept failing: SHA-256, why.
    pub failures: Vec<(String, String)>,
    /// Per source map rule: the rule in words, and its figures in words.
    pub rules: Vec<(String, String)>,
    /// A restore's B2 keys to read back: account, bucket, how many keys.
    pub hydrate: Vec<(String, String, usize)>,
    /// Each shard's run and the last SHA-256 it decided.
    pub after: Vec<(String, Option<String>)>,
    /// The next mode the view offers to propose, once this run ended well.
    pub next: Option<String>,
    pub notes: Vec<String>,
    pub problems: Vec<String>,
}

fn status_text(r: &DehydrateRow<'_>) -> String {
    match r.asked {
        Some(a) => format!("{} ({a} asked)", r.status),
        None => r.status.to_owned(),
    }
}

/// The figures in a line: the blobs taken, then each class not 0, the failures and throttles.
pub fn counts_text(r: &DehydrateRow<'_>) -> String {
    let f = &r.figures;
    let mut h = format!(
        "<span class=\"counters\"><span><b>{}</b> blobs</span>",
        f.get("blobs")
    );
    for (name, n) in &f.counts {
        if matches!(
            name.as_str(),
            "blobs" | "bytes" | "failed" | "throttled" | "throttle_ms"
        ) || name.ends_with("_bytes")
            || name == "bytes_read"
        {
            continue;
        }
        h.push_str(&format!(
            "<span><b>{n}</b> {}</span>",
            esc(&name.replace('_', " "))
        ));
    }
    h.push_str(&format!("<span><b>{}</b> failed</span>", f.failed));
    if f.throttled > 0 {
        h.push_str(&format!(
            "<span><b>{}</b> throttled ({} s waited)</span>",
            f.throttled,
            f.throttle_ms / 1000
        ));
    }
    h.push_str("</span>");
    h
}

/// The Stop, Resume and Restore buttons a run's status allows (none once asked).
pub fn actions(r: &DehydrateRow<'_>, restore: bool) -> String {
    if r.asked.is_some() {
        return String::new();
    }
    let run = esc(r.run);
    let mut h = String::new();
    if may_stop(r.status) {
        h.push_str(&format!(
            "<button type=\"button\" class=\"btn\" data-dehydrate-stop=\"{run}\">Stop</button> "
        ));
    }
    if may_resume(r.status) {
        h.push_str(&format!(
            "<button type=\"button\" class=\"btn\" data-dehydrate-resume=\"{run}\">Resume</button> "
        ));
    }
    if restore {
        h.push_str(&format!(
            "<button type=\"button\" class=\"btn\" data-dehydrate-restore=\"{run}\">Propose the hydrate</button>"
        ));
    }
    h
}

fn row_tr(r: &DehydrateRow<'_>) -> String {
    let run = esc(r.run);
    let mut h = format!(
        "<tr data-run=\"{run}\"><td><a href=\"#dehydrate/{run}\"><code>{run}</code></a>{dry}</td>\
         <td>{mode}</td><td><span class=\"tag run-{st}\">{status}</span></td><td>{counts}</td><td>{acts}</td></tr>",
        dry = if r.dry_run { " (dry run)" } else { "" },
        mode = esc(r.mode),
        st = esc(r.status),
        status = esc(&status_text(r)),
        counts = counts_text(r),
        acts = actions(r, false),
    );
    if let Some(e) = r.error {
        h.push_str(&format!(
            "<tr class=\"run-error\"><td colspan=\"5\" class=\"meta error\">{}</td></tr>",
            esc(e)
        ));
    }
    h
}

/// The start form: a mode, a dry run, shards, approved minutes.
pub fn start_form(mode: Option<&str>) -> String {
    let mut h =
        String::from("<form class=\"row\" data-dehydrate-start><label>Mode <select name=\"mode\">");
    for m in MODES {
        h.push_str(&format!(
            "<option value=\"{m}\"{sel}>{m}</option>",
            sel = if Some(*m) == mode { " selected" } else { "" }
        ));
    }
    h.push_str(
        "</select></label> <label><input type=\"checkbox\" name=\"dry_run\"> Dry run</label> \
         <label>Shards <input type=\"number\" name=\"shards\" min=\"1\" max=\"32\" value=\"1\"></label> \
         <label>Minutes <input type=\"number\" name=\"max_minutes\" min=\"1\" max=\"10080\"></label> \
         <button type=\"button\" class=\"btn btn-primary\" data-dehydrate-propose>Propose</button></form>",
    );
    h
}

/// The runs, newest first, and the start form; `why_none` says why the space starts none.
pub fn dehydrates_section(rows: &[DehydrateRow<'_>], why_none: Option<&str>) -> String {
    let mut h = String::from(
        "<section class=\"card\" id=\"dehydrate\"><p class=\"label\">Dehydrate</p><div class=\"title-row\"><h2>Runs</h2>",
    );
    h.push_str(&format!(
        "<span class=\"meta range\">{} runs</span></div>",
        rows.len()
    ));
    match why_none {
        Some(why) => h.push_str(&format!("<p class=\"meta\">{}</p>", esc(why))),
        None => h.push_str(&start_form(None)),
    }
    if rows.is_empty() {
        h.push_str("<p class=\"empty\">No dehydrate has run here.</p>");
    } else {
        h.push_str(
            "<div class=\"scroll\"><table class=\"runs\"><thead><tr><th>Run</th><th>Mode</th><th>Status</th>\
             <th>Blobs</th><th><span class=\"sr\">Actions</span></th></tr></thead><tbody>",
        );
        for r in rows {
            h.push_str(&row_tr(r));
        }
        h.push_str("</tbody></table></div>");
    }
    h.push_str(
        "<p class=\"meta\">Each mode is proposed and approved with your passkey: an inventory, then a \
         verify (reads every copy back), a lock, a tombstone (the blobs hidden, kept for the grace) \
         and a purge (the blobs removed from the space's bucket). Mail is never touched.</p></section>\n",
    );
    h
}

/// The runs' view ([`DEHYDRATES_VIEW`]).
pub fn dehydrates_view(rows: &[DehydrateRow<'_>], why_none: Option<&str>) -> Reply {
    Reply::json(
        200,
        json!({"ok": true, "html": dehydrates_section(rows, why_none), "count": rows.len()}),
    )
}

fn list(title: &str, items: &[(String, String)], total: u64) -> String {
    if total == 0 && items.is_empty() {
        return String::new();
    }
    let total = total.max(items.len() as u64);
    let mut h = format!("<h3>{} ({total})</h3><ul>", esc(title));
    for (a, b) in items.iter().take(LINES_LISTED) {
        h.push_str(&format!("<li><code>{}</code> {}</li>", esc(a), esc(b)));
    }
    let shown = LINES_LISTED.min(items.len()) as u64;
    if total > shown {
        h.push_str(&format!(
            "<li class=\"meta\">and {} more, in the run's report</li>",
            total - shown
        ));
    }
    h.push_str("</ul>");
    h
}

/// One run: its figures by class and kept reason, the throttles, its rules, failures and what
/// may be done to it (Stop, Resume, the next mode's proposal, a restore's hydrate).
pub fn dehydrate_section(r: &DehydrateRow<'_>, d: &DehydrateDetail, now_ms: i64) -> String {
    let mut h = format!(
        "<section class=\"card\" data-run=\"{run}\">\
         <p class=\"label\">Dehydrate{dry}</p><h2><code>{run}</code> <span class=\"tag run-{st}\">{status}</span></h2><dl>\
         <dt>Mode</dt><dd>{mode}</dd><dt>Blobs</dt><dd>{counts}</dd><dt>Approved by</dt><dd>{by}</dd>\
         <dt>Queued</dt><dd>{queued}</dd>",
        run = esc(r.run),
        dry = if r.dry_run { " (dry run)" } else { "" },
        st = esc(r.status),
        status = esc(&status_text(r)),
        mode = esc(r.mode),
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
    h.push_str("</dl>");
    if let Some(e) = r.error {
        h.push_str(&format!("<p class=\"error\">{}</p>", esc(e)));
    }
    let acts = actions(r, !d.hydrate.is_empty() && r.status == "done");
    if !acts.is_empty() {
        h.push_str(&format!("<p class=\"row\">{acts}</p>"));
    }
    if let Some(next) = &d.next {
        h.push_str(&format!(
            "<h3>Next</h3><p class=\"meta\">This run ended well: propose a {} run.</p>{}",
            esc(next),
            start_form(Some(next))
        ));
    }
    if !r.figures.kept.is_empty() {
        h.push_str("<h3>Kept, by reason</h3><ul>");
        for (why, n) in &r.figures.kept {
            h.push_str(&format!("<li>{}: {n}</li>", esc(why)));
        }
        h.push_str("</ul>");
    }
    if !d.rules.is_empty() {
        h.push_str("<h3>By source</h3><ul>");
        for (rule, words) in &d.rules {
            h.push_str(&format!(
                "<li><code>{}</code> {}</li>",
                esc(rule),
                esc(words)
            ));
        }
        h.push_str("</ul>");
    }
    if !d.hydrate.is_empty() {
        h.push_str("<h3>To read back from B2</h3><ul>");
        for (account, bucket, n) in &d.hydrate {
            h.push_str(&format!(
                "<li><code>{}</code> <code>{}</code>: {n} keys</li>",
                esc(account),
                esc(bucket)
            ));
        }
        h.push_str("</ul>");
    }
    if r.status == "stopped" {
        h.push_str("<h3>Stopped after</h3><ul>");
        for (run, after) in &d.after {
            h.push_str(&format!(
                "<li><code>{}</code> {}</li>",
                esc(run),
                match after {
                    Some(k) => format!("<code>{}</code>", esc(k)),
                    None => "no blob yet".into(),
                }
            ));
        }
        h.push_str("</ul>");
    }
    h.push_str(&list("Kept", &d.kept, 0));
    h.push_str(&list("Failed", &d.failures, r.figures.failed));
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

/// One run's view ([`DEHYDRATE_VIEW`]).
pub fn dehydrate_view(r: &DehydrateRow<'_>, d: &DehydrateDetail, now_ms: i64) -> Reply {
    Reply::json(
        200,
        json!({"ok": true, "html": dehydrate_section(r, d, now_ms)}),
    )
}

/// The run a view path names (`?run=<id>`), when it is a run id.
pub fn run_query(path: &str) -> Option<&str> {
    super::imports::run_query(path)
}

/// The mode a space proposes after a `mode` run that ended well: inventory, verify, lock,
/// tombstone, purge in turn; none after a purge or a restore, or a dry run.
pub fn next_mode(mode: &str, dry_run: bool) -> Option<&'static str> {
    if dry_run {
        return MODES.iter().copied().find(|m| *m == mode);
    }
    match mode {
        "inventory" => Some("verify"),
        "verify" => Some("lock"),
        "lock" => Some("tombstone"),
        "tombstone" | "shorten" => Some("purge"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(status: &'static str) -> DehydrateRow<'static> {
        DehydrateRow {
            run: "20261225-dehydrate-home-a-0a1b2c",
            mode: "verify",
            status,
            shards: 2,
            figures: Figures {
                counts: vec![
                    ("blobs".into(), 5),
                    ("verified".into(), 3),
                    ("kept".into(), 1),
                ],
                kept: vec![("mail".into(), 1)],
                failed: 1,
                throttled: 2,
                throttle_ms: 40_000,
            },
            approved_by: "owner",
            ..DehydrateRow::default()
        }
    }

    #[test]
    fn a_run_shows_its_classes_reasons_throttles_and_buttons() {
        let r = row("running");
        let h = dehydrate_section(&r, &DehydrateDetail::default(), 0);
        assert!(h.contains("<b>3</b> verified"), "{h}");
        assert!(h.contains("mail: 1"), "{h}");
        assert!(h.contains("<b>2</b> throttled (40 s waited)"), "{h}");
        assert!(h.contains("data-dehydrate-stop"), "{h}");
        assert!(!h.contains("data-dehydrate-resume"), "{h}");
        let done = row("done");
        let d = DehydrateDetail {
            hydrate: vec![("backblaze:home-a".into(), "photos-copy-a".into(), 2)],
            next: Some("lock".into()),
            ..DehydrateDetail::default()
        };
        let h = dehydrate_section(&done, &d, 0);
        assert!(h.contains("data-dehydrate-restore"), "{h}");
        assert!(h.contains("<option value=\"lock\" selected>"), "{h}");
        let list = dehydrates_section(&[row("stopped")], None);
        assert!(list.contains("data-dehydrate-resume"), "{list}");
        assert!(list.contains("data-dehydrate-start"), "{list}");
        let none = dehydrates_section(&[], Some("select it"));
        assert!(!none.contains("data-dehydrate-start"), "{none}");
        assert_eq!(next_mode("verify", false), Some("lock"));
        assert_eq!(next_mode("purge", false), None);
    }
}
