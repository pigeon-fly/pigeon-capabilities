//! Bucket imports in the console (plan.md S4): the space's runs of `buckets.import`, each a
//! Super Slurper job copying a source bucket into a temporary R2 bucket, and what the owner may
//! do to one. The top bar's **Imports** view (`#imports`, one run at `#imports/<run>`); the
//! rename to `buckets.hydrate` freed the name, its runs are under Hydrations.
//!
//! A run is kept by the host at `_pigeon/console/copies/<run>.json` and stepped by its
//! executor; this module renders what the host reads of it ([`CopyRow`], [`CopyDetail`]).
//!
//! Who may do what (as for a hydration, design.md open question 25):
//!
//! - **Stop** ([`COPY_STOP`], `{run}`): the job is paused. The session is enough: it narrows.
//!   Only a run [`may_stop`].
//! - **Resume** ([`COPY_RESUME`]): a paused job goes on, within the time approved for it. The
//!   session is enough: it does no more than the approval said. Only a run [`may_resume`].
//! - **Abandon** ([`COPY_ABANDON`]): the job is aborted and its tokens revoked; the temporary
//!   bucket and what it holds are kept. The session is enough. Only a run [`may_abandon`].
//! - **Compare again** ([`COPY_COMPARE`]): a run that ended after its job completed lists and
//!   compares the two buckets anew (a listing that failed is why it is asked). The session is
//!   enough: it reads, and copies nothing. Only a run [`may_compare`], whose job completed.
//! - **Start** (the card "Copy a bucket into R2", checked at [`COPY_CHECK`]): proposed as a
//!   `buckets.import.start` write, which the owner approves with the passkey.
//! - **Retry into this bucket** ([`COPY_RETRY`], [`CopyRetry`]): an ended run's job again under
//!   a new run id, into the same temporary bucket (`retry_of`), proposed by the host as a
//!   `buckets.import.start` write for the passkey. Super Slurper never overwrites, so only what
//!   is missing is copied. Only a run [`may_retry`].
//!
//! A proposer key may read the runs ([`COPY_STATUS`]) and ask the same (`pigeon import
//! stop | resume | abandon | compare`); `pigeon import retry` proposes a retry itself, from the
//! run's job read at [`COPY_STATUS`]. Runs are this space's alone: they are not shared across
//! federation.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Reply, esc, times};

/// The runs, newest first: [`copies_view`].
pub const COPIES_VIEW: &str = "/_pigeon/console/view/imports";
/// One run (`?run=<id>`): [`copy_view`].
pub const COPY_VIEW: &str = "/_pigeon/console/view/import";
/// `{run}`: pause a run's job.
pub const COPY_STOP: &str = "/_pigeon/console/imports/stop";
/// `{run}`: resume a paused run's job.
pub const COPY_RESUME: &str = "/_pigeon/console/imports/resume";
/// `{run}`: abort a run's job and end it.
pub const COPY_ABANDON: &str = "/_pigeon/console/imports/abandon";
/// `{run}`: compare an ended run's two buckets again.
pub const COPY_COMPARE: &str = "/_pigeon/console/imports/compare";
/// [`CopyRetry`]: propose a retry of an ended run into its temporary bucket.
pub const COPY_RETRY: &str = "/_pigeon/console/imports/retry";
/// [`CopyForm`]: the job it makes and its subject, for the page to propose.
pub const COPY_CHECK: &str = "/_pigeon/console/imports/check";
/// `{run?}`: the runs as data (one, with its report, when `run` is given): `pigeon import
/// status`.
pub const COPY_STATUS: &str = "/_pigeon/console/imports/status";

/// How many runs the view lists, newest first.
pub const COPIES_SHOWN: usize = 20;
/// How many failed, skipped or differing keys a run's view lists of each.
pub const KEYS_LISTED: usize = 20;

/// Whether a run kept with `status` may be stopped: its job not yet paused or ended.
pub fn may_stop(status: &str) -> bool {
    matches!(
        status,
        "queued" | "creating" | "checking" | "minting" | "starting" | "copying" | "resuming"
    )
}

/// Whether a run kept with `status` may be retried into its temporary bucket: ended.
pub fn may_retry(status: &str) -> bool {
    matches!(status, "done" | "failed" | "aborted")
}

/// Whether a run kept with `status` may be resumed: paused.
pub fn may_resume(status: &str) -> bool {
    status == "paused"
}

/// Whether a run kept with `status` may be abandoned: not ended, not already closing.
pub fn may_abandon(status: &str) -> bool {
    !matches!(status, "closing" | "done" | "failed" | "aborted")
}

/// Whether a run kept with `status` may be compared again: ended, done or failed. The host
/// also asks whether its job completed.
pub fn may_compare(status: &str) -> bool {
    matches!(status, "done" | "failed")
}

/// Whether a run kept with `status` is under way: its executor steps it.
pub fn under_way(status: &str) -> bool {
    !matches!(status, "paused" | "done" | "failed" | "aborted")
}

/// What [`COPY_STOP`], [`COPY_RESUME`], [`COPY_ABANDON`] and [`COPY_COMPARE`] are sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyAsk {
    pub run: String,
}

/// What [`COPY_RETRY`] is sent: the ended run, and the retry's approved minutes and reason
/// (the run's minutes and a reason naming it when left out).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyRetry {
    pub run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_minutes: Option<u64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// What [`COPY_STATUS`] is sent: one run, or the newest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyStatusAsk {
    #[serde(default)]
    pub run: Option<String>,
}

/// The start card, as [`COPY_CHECK`] is sent it: the selection's source with a prefix, the
/// approved minutes and the reason. Each left empty is the selection's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyForm {
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub max_minutes: Option<u64>,
    #[serde(default)]
    pub reason: String,
}

/// The source a start copies from, as the space's options name it: for the start card.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceView {
    pub account: String,
    pub endpoint: String,
    pub bucket: String,
    pub prefix: String,
    pub max_minutes: u64,
}

/// A run as its row shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CopyRow<'a> {
    pub run: &'a str,
    /// `queued`, `creating` (`checking`, a retry), `minting`, `starting`, `copying`,
    /// `pausing`, `paused`, `resuming`, `closing`, `comparing`, `done`, `failed` or `aborted`.
    pub status: &'a str,
    /// A retry: the run whose temporary bucket it fills again.
    pub retry_of: Option<&'a str>,
    /// What the owner asked that the executor has not done yet: `stop`, `resume`, `abandon`.
    pub asked: Option<&'a str>,
    /// The temporary bucket.
    pub bucket: &'a str,
    /// The source, as `<account> <bucket>/<prefix>`.
    pub source: String,
    pub objects: u64,
    pub transferred: u64,
    pub skipped: u64,
    pub failed: u64,
    pub approved_by: &'a str,
    pub queued_ms: i64,
    pub updated_ms: Option<i64>,
    /// When its approved time ends, once it has started.
    pub ends_ms: Option<i64>,
    pub error: Option<&'a str>,
}

/// What a run's own view adds to its row: from its report or its state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CopyDetail {
    /// The Super Slurper job.
    pub job: Option<String>,
    /// Keys failed and skipped, with why (the first of each).
    pub failed_keys: Vec<(String, String)>,
    pub skipped_keys: Vec<(String, String)>,
    /// The comparison, once made: missing, extra, of another size, and the first keys of each.
    pub compared: Option<Compared>,
    /// Whether the source is in the temporary bucket whole (ended runs).
    pub complete: Option<bool>,
    pub notes: Vec<String>,
    pub problems: Vec<String>,
    /// Each token minted, and whether it was revoked.
    pub tokens: Vec<(String, bool)>,
}

/// A comparison of the two buckets, as the view shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compared {
    pub source: u64,
    pub target: u64,
    pub missing: u64,
    pub extra: u64,
    pub size_differs: u64,
    pub keys: Vec<String>,
}

/// What follows a run that ended copying (plan.md S5): bind its temporary bucket, then hydrate
/// from it. Said as a check first when the copy is not whole.
pub fn next_step(bucket: &str, whole: bool) -> String {
    format!(
        "<h3>Next</h3><p>{first}Add <code>{b}</code> to <code>[buckets] imported</code> in          <code>.pigeon/host.toml</code> and approve the plan that binds it; then set          <code>imported = \"{b}\"</code> in <code>[capabilities.\"buckets.hydrate\".options]</code>          and start a hydration from it under Hydrations.</p>",
        first = if whole {
            ""
        } else {
            "The copy is not whole: check the keys below first (retry into this bucket, which              copies only what is missing, or go on without them). "
        },
        b = esc(bucket),
    )
}

fn status_text(r: &CopyRow<'_>) -> String {
    match r.asked {
        Some(a) => format!("{} ({a} asked)", r.status),
        None => r.status.to_owned(),
    }
}

fn counts_text(r: &CopyRow<'_>) -> String {
    format!(
        "<span class=\"counters\"><span><b>{}</b> of {} copied</span><span><b>{}</b> skipped</span>\
         <span><b>{}</b> failed</span></span>",
        r.transferred, r.objects, r.skipped, r.failed
    )
}

/// The Stop, Resume, Abandon and Compare again buttons a run's status allows (none once
/// asked). Compare again only for a run whose job dealt with every object it found.
pub fn actions(r: &CopyRow<'_>) -> String {
    if r.asked.is_some() {
        return String::new();
    }
    let run = esc(r.run);
    let mut h = String::new();
    if may_stop(r.status) {
        h.push_str(&format!(
            "<button type=\"button\" class=\"btn\" data-copy-stop=\"{run}\">Stop</button> "
        ));
    }
    if may_resume(r.status) {
        h.push_str(&format!(
            "<button type=\"button\" class=\"btn\" data-copy-resume=\"{run}\">Resume</button> "
        ));
    }
    if may_abandon(r.status) {
        h.push_str(&format!(
            "<button type=\"button\" class=\"btn\" data-copy-abandon=\"{run}\">Abandon</button>"
        ));
    }
    if may_compare(r.status) && r.objects > 0 && r.transferred + r.skipped + r.failed >= r.objects {
        h.push_str(&format!(
            "<button type=\"button\" class=\"btn\" data-copy-compare=\"{run}\">Compare again</button>"
        ));
    }
    h
}

fn copy_tr(r: &CopyRow<'_>) -> String {
    let run = esc(r.run);
    let mut h = format!(
        "<tr data-run=\"{run}\"><td><a href=\"#imports/{run}\"><code>{run}</code></a></td>\
         <td><span class=\"tag run-{st}\">{status}</span></td><td><code>{source}</code></td>\
         <td><code>{bucket}</code></td><td>{counts}</td><td>{acts}</td></tr>",
        st = esc(r.status),
        status = esc(&status_text(r)),
        source = esc(&r.source),
        bucket = esc(r.bucket),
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

/// The start card, "Copy a bucket into R2": the source from the space's options, a prefix,
/// the approved minutes and a reason; checked, then proposed for the passkey.
pub fn start_card(s: &SourceView) -> String {
    format!(
        "<section class=\"card\" id=\"copy-start\"><p class=\"label\">Start</p><h2>Copy a bucket into R2</h2>\
         <p class=\"meta\">Super Slurper copies <code>{bucket}</code> on <code>{account}</code> ({endpoint}) \
         into a new temporary bucket of this space, same keys and bytes, then compares the two. \
         The source's key is the Worker's secret, never entered here. A start is proposed, then \
         approved with your passkey.</p>\
         <div class=\"fields\"><label class=\"field\">Prefix<input name=\"prefix\" value=\"{prefix}\" \
         placeholder=\"the whole bucket\" autocomplete=\"off\" spellcheck=\"false\"></label>\
         <label class=\"field\">Approved minutes<input name=\"max_minutes\" type=\"number\" min=\"1\" \
         max=\"10080\" value=\"{minutes}\"></label>\
         <label class=\"field\">Reason<input name=\"reason\" maxlength=\"200\" placeholder=\"copy a bucket into R2\"></label></div>\
         <p class=\"row\"><button type=\"button\" class=\"btn\" id=\"copy-check\">Check</button> \
         <button type=\"button\" class=\"btn btn-primary\" id=\"copy-propose\" disabled>Propose</button></p>\
         <div id=\"copy-checked\" aria-live=\"polite\"></div></section>\n",
        bucket = esc(&s.bucket),
        account = esc(&s.account),
        endpoint = esc(&s.endpoint),
        prefix = esc(&s.prefix),
        minutes = s.max_minutes,
    )
}

/// The runs (newest first) and, when the space selects `buckets.import` with a source, the
/// start card; `why_none` says why there is no card.
pub fn copies_section(rows: &[CopyRow<'_>], start: Result<&SourceView, &str>) -> String {
    let mut h = String::from(
        "<section class=\"card\"><p class=\"label\">Imports</p><div class=\"title-row\"><h2>Runs</h2>",
    );
    h.push_str(&format!(
        "<span class=\"meta range\">{} runs</span></div>",
        rows.len()
    ));
    if rows.is_empty() {
        h.push_str("<p class=\"empty\">No import has run here.</p>");
    } else {
        h.push_str(
            "<div class=\"scroll\"><table class=\"runs\"><thead><tr><th>Run</th><th>Status</th><th>Source</th>\
             <th>Temporary bucket</th><th>Objects</th><th><span class=\"sr\">Actions</span></th></tr></thead><tbody>",
        );
        for r in rows {
            h.push_str(&copy_tr(r));
        }
        h.push_str("</tbody></table></div>");
    }
    h.push_str("</section>\n");
    match start {
        Ok(s) => h.push_str(&start_card(s)),
        Err(why) => h.push_str(&format!(
            "<section class=\"card\"><p class=\"label\">Start</p><h2>Copy a bucket into R2</h2>\
             <p class=\"meta\">{}</p></section>\n",
            esc(why)
        )),
    }
    h
}

/// The runs' view ([`COPIES_VIEW`]).
pub fn copies_view(rows: &[CopyRow<'_>], start: Result<&SourceView, &str>) -> Reply {
    Reply::json(
        200,
        json!({"ok": true, "html": copies_section(rows, start), "count": rows.len()}),
    )
}

fn keys_list(title: &str, keys: &[(String, String)], total: u64) -> String {
    if total == 0 {
        return String::new();
    }
    let mut h = format!("<h3>{} ({total})</h3><ul>", esc(title));
    for (k, why) in keys.iter().take(KEYS_LISTED) {
        h.push_str(&format!("<li><code>{}</code> {}</li>", esc(k), esc(why)));
    }
    if total as usize > KEYS_LISTED.min(keys.len()) {
        h.push_str(&format!(
            "<li class=\"meta\">and {} more, in the run's report</li>",
            total as usize - KEYS_LISTED.min(keys.len())
        ));
    }
    h.push_str("</ul>");
    h
}

/// One run: its row's figures, its job, the keys failed and skipped, the comparison, notes,
/// problems and tokens, and what may be done to it.
pub fn copy_section(r: &CopyRow<'_>, d: &CopyDetail, now_ms: i64) -> String {
    let mut h = format!(
        "<section class=\"card\" data-run=\"{run}\">\
         <p class=\"label\">Import</p><h2><code>{run}</code> <span class=\"tag run-{st}\">{status}</span></h2><dl>\
         <dt>Source</dt><dd><code>{source}</code></dd><dt>Temporary bucket</dt><dd><code>{bucket}</code></dd>\
         <dt>Objects</dt><dd>{counts}</dd><dt>Approved by</dt><dd>{by}</dd><dt>Queued</dt><dd>{queued}</dd>",
        run = esc(r.run),
        st = esc(r.status),
        status = esc(&status_text(r)),
        source = esc(&r.source),
        bucket = esc(r.bucket),
        counts = counts_text(r),
        by = esc(r.approved_by),
        queued = times::at(r.queued_ms, now_ms),
    );
    if let Some(of) = r.retry_of {
        h.push_str(&format!(
            "<dt>Retry of</dt><dd><a href=\"#imports/{of}\"><code>{of}</code></a></dd>",
            of = esc(of)
        ));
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
    if let Some(j) = &d.job {
        h.push_str(&format!("<dt>Job</dt><dd><code>{}</code></dd>", esc(j)));
    }
    if let Some(c) = d.complete {
        h.push_str(&format!(
            "<dt>Whole</dt><dd>{}</dd>",
            if c {
                "yes: every key, of its size, and nothing else"
            } else {
                "no: see below"
            }
        ));
    }
    h.push_str("</dl>");
    if let Some(e) = r.error {
        h.push_str(&format!("<p class=\"error\">{}</p>", esc(e)));
    }
    let mut acts = actions(r);
    if r.asked.is_none() && may_retry(r.status) {
        acts.push_str(&format!(
            " <button type=\"button\" class=\"btn\" data-copy-retry=\"{}\" title=\"A new run into \
             the same temporary bucket: only what is missing is copied. Proposed for your \
             passkey.\">Retry into this bucket</button>",
            esc(r.run)
        ));
    }
    if !acts.is_empty() {
        h.push_str(&format!("<p class=\"row\">{acts}</p>"));
    }
    if r.status == "done" {
        h.push_str(&next_step(r.bucket, d.complete == Some(true)));
    }
    h.push_str(&keys_list("Failed", &d.failed_keys, r.failed));
    h.push_str(&keys_list("Skipped", &d.skipped_keys, r.skipped));
    if let Some(c) = &d.compared {
        h.push_str(&format!(
            "<h3>Compared</h3><p>{} in the source, {} in the temporary bucket: {} missing, {} extra, \
             {} of another size.</p>",
            c.source, c.target, c.missing, c.extra, c.size_differs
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
    if !d.tokens.is_empty() {
        h.push_str("<h3>Tokens</h3><ul>");
        for (id, revoked) in &d.tokens {
            h.push_str(&format!(
                "<li><code>{}</code> {}</li>",
                esc(id),
                if *revoked {
                    "revoked"
                } else {
                    "not revoked yet"
                }
            ));
        }
        h.push_str("</ul>");
    }
    h.push_str("</section>\n");
    h
}

/// One run's view ([`COPY_VIEW`]).
pub fn copy_view(r: &CopyRow<'_>, d: &CopyDetail, now_ms: i64) -> Reply {
    Reply::json(200, json!({"ok": true, "html": copy_section(r, d, now_ms)}))
}

/// What a start's check shows: the run, the temporary bucket and the approved time.
pub fn check_section(run: &str, bucket: &str, source: &str, minutes: u64) -> String {
    format!(
        "<div class=\"checked\"><p>Run <code>{}</code> copies <code>{}</code> into <code>{}</code>, \
         approved for {minutes} minutes from its start. Propose it for your passkey.</p></div>",
        esc(run),
        esc(source),
        esc(bucket)
    )
}

/// The run a view path names (`?run=<id>`), when it is a run id.
pub fn run_query(path: &str) -> Option<&str> {
    super::imports::run_query(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(status: &'static str) -> CopyRow<'static> {
        CopyRow {
            run: "20261213-import-photos-a-0a1b2c",
            status,
            bucket: "home-a-temp-photos-a-2026-12-13",
            source: "backblaze:home-a photos-a/".into(),
            objects: 3,
            transferred: 2,
            failed: 1,
            approved_by: "owner",
            ..CopyRow::default()
        }
    }

    #[test]
    fn a_done_run_says_what_follows() {
        let whole = next_step("home-a-temp-photos-a", true);
        assert!(
            whole.contains(
                "Add <code>home-a-temp-photos-a</code> to <code>[buckets] imported</code>"
            )
        );
        assert!(whole.contains("imported = \"home-a-temp-photos-a\""));
        assert!(!whole.contains("not whole"));
        assert!(next_step("x<y", false).contains("The copy is not whole"));
        assert!(next_step("x<y", false).contains("x&lt;y"));
    }

    #[test]
    fn each_status_offers_what_may_be_done() {
        let copying = actions(&row("copying"));
        assert!(copying.contains("data-copy-stop") && copying.contains("data-copy-abandon"));
        assert!(!copying.contains("data-copy-resume"));
        let paused = actions(&row("paused"));
        assert!(paused.contains("data-copy-resume") && paused.contains("data-copy-abandon"));
        assert!(!paused.contains("data-copy-stop"));
        // An object not dealt with: the job did not complete; nothing to offer.
        for ended in ["done", "failed", "aborted", "closing"] {
            let partial = CopyRow {
                transferred: 1,
                ..row(ended)
            };
            assert_eq!(actions(&partial), "", "{ended}");
        }
        // Every object dealt with: an ended run may be compared again.
        for (status, offered) in [("done", true), ("failed", true), ("aborted", false)] {
            let h = actions(&row(status));
            assert_eq!(h.contains("data-copy-compare"), offered, "{status}: {h}");
        }
        let asked = CopyRow {
            asked: Some("stop"),
            ..row("copying")
        };
        assert_eq!(actions(&asked), "");
        assert!(copies_section(&[asked], Err("none")).contains("copying (stop asked)"));
    }

    #[test]
    fn the_view_lists_runs_and_the_start_card() {
        let s = SourceView {
            account: "backblaze:home-a".into(),
            endpoint: "https://s3.eu-central-003.backblazeb2.com".into(),
            bucket: "photos-a".into(),
            prefix: String::new(),
            max_minutes: 2880,
        };
        let h = copies_section(&[row("copying")], Ok(&s));
        assert!(h.contains("href=\"#imports/20261213-import-photos-a-0a1b2c\""));
        assert!(h.contains("home-a-temp-photos-a-2026-12-13"));
        assert!(h.contains("<b>2</b> of 3 copied"));
        assert!(h.contains("Copy a bucket into R2") && h.contains("id=\"copy-check\""));
        assert!(h.contains("value=\"2880\""));
        let none = copies_section(&[], Err("The record selects no buckets.import."));
        assert!(none.contains("No import has run here.") && !none.contains("copy-check"));
        assert!(none.contains("The record selects no buckets.import."));
    }

    #[test]
    fn a_run_s_view_lists_its_keys_comparison_and_tokens() {
        let d = CopyDetail {
            job: Some("job-1".into()),
            failed_keys: vec![("a/<1>.jpg".into(), "retries ran out".into())],
            compared: Some(Compared {
                source: 3,
                target: 2,
                missing: 1,
                keys: vec!["a/<1>.jpg".into()],
                ..Compared::default()
            }),
            complete: Some(false),
            tokens: vec![("tok-1".into(), true)],
            ..CopyDetail::default()
        };
        let h = copy_section(&row("done"), &d, 0);
        assert!(h.contains("<code>a/&lt;1&gt;.jpg</code> retries ran out"));
        assert!(h.contains("3 in the source, 2 in the temporary bucket: 1 missing"));
        assert!(h.contains("<code>tok-1</code> revoked"));
        assert!(h.contains("no: see below"));
        // Ended: only compared again, or retried.
        assert!(h.contains("data-copy-compare=\""), "{h}");
        assert!(!h.contains("data-copy-stop") && !h.contains("data-copy-abandon"));
        assert!(h.contains("data-copy-retry=\"20261213-import-photos-a-0a1b2c\""));
        assert!(h.contains("Retry into this bucket"));
    }

    #[test]
    fn an_ended_run_s_view_offers_a_retry_into_its_bucket() {
        let d = CopyDetail::default();
        for (status, offered) in [
            ("done", true),
            ("failed", true),
            ("aborted", true),
            ("copying", false),
            ("paused", false),
            ("checking", false),
            ("closing", false),
        ] {
            let h = copy_section(&row(status), &d, 0);
            assert_eq!(h.contains("data-copy-retry"), offered, "{status}");
            // Only on the run's own view, not its row.
            assert!(!actions(&row(status)).contains("data-copy-retry"));
        }
        let asked = CopyRow {
            asked: Some("compare"),
            ..row("failed")
        };
        assert!(!copy_section(&asked, &d, 0).contains("data-copy-retry"));
        let retry = CopyRow {
            retry_of: Some("20261213-import-photos-a-0a1b2c"),
            ..row("copying")
        };
        let h = copy_section(&retry, &d, 0);
        assert!(h.contains(
            "<dt>Retry of</dt><dd><a href=\"#imports/20261213-import-photos-a-0a1b2c\">"
        ));
        assert!(may_stop("checking") && may_abandon("checking"));
        let r: CopyRetry = serde_json::from_str("{\"run\": \"r1\"}").expect("a retry");
        assert_eq!((r.max_minutes, r.reason.as_str()), (None, ""));
    }
}
