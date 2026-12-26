//! Bucket imports in the console (plan.md B5): the space's runs of `buckets.hydrate`, what each
//! has done, and what the owner may do to one.
//!
//! A run is kept by the host at `_pigeon/console/runs/<run>.json` (its status, its progress, a
//! stop asked); its own files are in the space's content bucket under `ingest/runs/<run>/`
//! (`content.manifest`'s `status.json`, `checkpoint.json`, `report.json`). This module builds
//! a run's row from those ([`row`]) and renders the views; the host reads them.
//!
//! Who may do what (design.md, open question 25):
//!
//! - **Stop** ([`RUN_STOP`], `{run}`): the owner's session is enough, since a stop only
//!   narrows; only a run [`may_stop`] (queued or running).
//! - **Abandon** ([`RUN_ABANDON`]): the session too; only a run [`may_continue`] (stopped, or
//!   idle past `buckets.hydrate`'s `MAX_IDLE_MS`, open question 16).
//! - **Restart** ([`RUN_RESTART`]) and **Start** (the form, checked at [`RUN_CHECK`]): each is
//!   proposed as a `buckets.hydrate.start` write, which the owner approves with the passkey.
//!
//! **On the timeline** (plan.md I1, the console redesign): the runs of this space and of each
//! trusted space that shares its imports are on Proposals' timeline (`super::timeline`): those
//! that move under Running now, the others under Past activity; New run holds the start form.
//! An old link to a run, `#hydrations/<run>` or `#hydrations/@<space>/<run>` (a run id never
//! begins with `@`), opens Proposals and that run ([`run_view`], [`shared::peer_run`]).
//!
//! **Shards** (plan.md T4): a run started with `shards` is listed once, its figures its
//! shards' summed ([`sum_status`]; `RunHead::shards`), and its view lists the shards beneath it
//! ([`shards_section`], `RunRow::shards`). Stop, Restart and Abandon are the sharded run's and
//! apply to every shard; a shard's own view (`RunHead::parent`) has none.
//!
//! **Scans** (plan.md V0): a start with `scan` lists the source and nothing else; its view
//! shows what it found ([`scan_section`]: count, bytes, sizes and top-level prefixes, from the
//! run's record). A running run of the same source shows the time it has left from the most
//! recent scan's figures and its own pace ([`with_eta`], `content.manifest::Scan::eta_s`).

use pigeon_content_manifest::{
    Checkpoint, Counters, Report, SCAN_PREFIXES, SCAN_SIZES, Scan, Status as RunFile, Timings,
};
use pigeon_kit::machine::Progress;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Paged, Reply, esc, pager, times};

pub use pigeon_content_manifest as manifest;

pub mod shared;

/// The runs, newest first (`?page=N`): [`runs_view`].
pub const RUNS_VIEW: &str = "/_pigeon/console/view/runs";
/// One run (`?run=<id>`): [`run_view`].
pub const RUN_VIEW: &str = "/_pigeon/console/view/run";
/// `{run}`: ask a queued or running run to stop. The session is enough.
pub const RUN_STOP: &str = "/_pigeon/console/runs/stop";
/// `{run}`: stop a stopping run now, without the objects in hand (Stop now). The session is
/// enough: it only narrows a stop already asked.
pub const RUN_HALT: &str = "/_pigeon/console/runs/halt";
/// `{run}`: give up a stopped or idle run. The session is enough.
pub const RUN_ABANDON: &str = "/_pigeon/console/runs/abandon";
/// `{run}`: propose a run continuing a stopped or idle one from its checkpoint.
pub const RUN_RESTART: &str = "/_pigeon/console/runs/restart";
/// [`StartForm`]: the job it makes, checked by `buckets.hydrate`'s `check`, and its subject.
pub const RUN_CHECK: &str = "/_pigeon/console/runs/check";
/// [`RunAsk`]: an ended run's failures, every one its failures parts (or, from before them,
/// its report) list: [`Failures`]. The owner's session or a proposer key (0.12.1).
pub const RUN_FAILURES: &str = "/_pigeon/console/imports/failures";
/// [`RetryAsk`]: propose runs of an ended run's failed keys (a missing scan's: its missing
/// keys), each of at most `buckets.hydrate::MAX_KEYS`, with its job's source and archive
/// settings. Only proposals, for the passkey. The owner's session or a proposer key (0.12.1).
pub const RUN_RETRY: &str = "/_pigeon/console/runs/retry";
/// How many named keys a job's printed check lists before it counts the rest.
pub const KEYS_LISTED: usize = 20;

/// How many runs a page shows, and how many are read at most (the most recently kept).
pub const RUNS_PAGE: usize = 10;
pub const RUNS_SHOWN: usize = 20;
/// How many of a report's conflicts and failures a run's view lists, and of its duplicates.
pub const REPORT_LISTED: usize = 20;
pub const DUPLICATES_LISTED: usize = 10;

/// Whether a run kept with `status` may be asked to stop: queued or running (the host's
/// `imports::Status::stoppable`).
pub fn may_stop(status: &str) -> bool {
    matches!(status, "queued" | "running")
}

/// Whether a run kept with `status` may be stopped now (Stop now): stopping, its objects in
/// hand not yet ended.
pub fn may_halt(status: &str) -> bool {
    status == "stopping"
}

/// Whether a run kept with `status` may be restarted or abandoned: stopped, or idle.
pub fn may_continue(status: &str) -> bool {
    matches!(status, "stopped" | "idle")
}

/// Whether a run kept with `status` is moving: then its rate and time left are shown.
pub fn moving(status: &str) -> bool {
    matches!(status, "queued" | "running" | "stopping")
}

/// The id of a run continuing `run`: `<run>-2`, or `-3` after `<run>-2`, and so on, the
/// first one not `taken`, within a run id's 96 characters. None past `-99`
/// ([`next_run_within`] 96).
pub fn next_run(run: &str, taken: &dyn Fn(&str) -> bool) -> Option<String> {
    next_run_within(run, 96, taken)
}

/// [`next_run`] within `max` characters (0.11.5): a sharded run's continuation within
/// `buckets.hydrate::MAX_PARENT_RUN`. A stem too long for its suffix is cut in the middle: its
/// first characters (the date and the source's kind) and its last seven (a run id's
/// `-<6 hex>`) are kept, so a run of an id of 87 or 88 characters, as hosted runs were given
/// before `content.manifest` 0.1.7, is continued as a run of that source and tail.
pub fn next_run_within(run: &str, max: usize, taken: &dyn Fn(&str) -> bool) -> Option<String> {
    let (stem, from) = match run.rsplit_once('-') {
        Some((stem, n))
            if !stem.is_empty()
                && (1..=2).contains(&n.len())
                && n.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (stem, n.parse::<u32>().ok()? + 1)
        }
        _ => (run, 2),
    };
    let max = max.min(96);
    (from.max(2)..=99).find_map(|n| {
        let suffix = format!("-{n}");
        let next = format!(
            "{}{suffix}",
            fit_stem(stem, max.saturating_sub(suffix.len()))
        );
        (pigeon_content_manifest::valid_run(&next) && !taken(&next)).then_some(next)
    })
}

/// `stem` in at most `room` characters: as it is when it fits; else its head and its last
/// seven characters (`-<6 hex>` in a run id), the middle cut, never two `-` together.
fn fit_stem(stem: &str, room: usize) -> String {
    if stem.len() <= room {
        return stem.to_owned();
    }
    const TAIL: usize = 7;
    let tail = &stem[stem.len() - TAIL.min(stem.len())..];
    if room <= TAIL + 1 || !tail.starts_with('-') {
        return stem[..room].trim_end_matches('-').to_owned();
    }
    let head = stem[..room - TAIL].trim_end_matches('-');
    format!("{head}{tail}")
}

/// The run a view path names (`?run=<id>`), when it is a run id.
pub fn run_query(path: &str) -> Option<&str> {
    path.split_once('?')?
        .1
        .split('&')
        .find_map(|kv| kv.strip_prefix("run="))
        .filter(|r| pigeon_content_manifest::valid_run(r))
}

/// What [`RUN_STOP`], [`RUN_ABANDON`] and [`RUN_RESTART`] are sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunAsk {
    pub run: String,
}

/// What [`RUN_RETRY`] is sent: the run, and the retry's approved minutes (default 60) and
/// shards (default none); and which part of the keys it proposes, from 1 (0.12.2): more than
/// `buckets.hydrate::MAX_KEYS` keys are several parts, each proposed by a request of its own,
/// since several 10,000-key proposals in one request passed the Worker's limits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryAsk {
    pub run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shards: Option<u32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// The part proposed, from 1 (none: the first); the answer's `parts` says how many.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<u32>,
}

/// One failed key, as [`RUN_FAILURES`] answers it: its source key (a zip's member's is its
/// zip's), its size and its problem. Never its bytes or anything else of the report.
pub type FailedKey = manifest::Failure;

/// [`RUN_FAILURES`]'s answer: the run's failed keys, each once; how many failures the run
/// counted (`counted`, members of a zip each) and keys listed (`listed`); and whether the
/// list is every one (`complete`: false when only a report's first `LIST_CAP` were kept, or
/// the run has not ended).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failures {
    pub run: String,
    pub failures: Vec<FailedKey>,
    pub counted: u64,
    pub listed: u64,
    pub complete: bool,
}

/// The failed keys of `failures`, each once, in order of first sight.
pub fn distinct_failures(failures: Vec<FailedKey>) -> Vec<FailedKey> {
    let mut seen = std::collections::BTreeSet::new();
    failures
        .into_iter()
        .filter(|f| seen.insert(f.key.clone()))
        .collect()
}

/// The start form, as [`RUN_CHECK`] is sent it: the source (the selection's options by
/// default), the prefix, a dry run, the approved minutes and the limits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartForm {
    /// The source's storage account, as `backblaze:home-a`.
    pub account: String,
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_minutes: Option<u64>,
    /// Objects over this many MiB are not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_over_mib: Option<u64>,
    /// Archives nested deeper than this are kept whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_depth: Option<u32>,
    /// The most members an archive is opened for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_entries: Option<u64>,
    /// Why, for the proposal.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// How many shards the run is stepped as, together (plan.md T4): 1 to 32; none is one.
    /// Part of the job, so the passkey approves the count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shards: Option<u32>,
    /// A scan (plan.md V0): list the source and nothing else. Part of the job, so the passkey
    /// approves it; left out when false, so a form without it keeps its digest.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scan: bool,
    /// Instead of the S3 source: one of the space's `[buckets] imported` (plan.md S2, S5),
    /// read through its binding with no key. Left out when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub imported: String,
    /// The space's `[buckets] imported`, offered as the form's source; not sent.
    #[serde(skip)]
    pub imported_choices: Vec<String>,
}

impl StartForm {
    /// The form filled from a `buckets.hydrate` selection's options (`source`, `endpoint`,
    /// `region`, `bucket`, `prefix`, `imported`), for 60 minutes.
    pub fn from_options(options: &serde_json::Map<String, Value>) -> StartForm {
        let s = |k: &str| {
            options
                .get(k)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        StartForm {
            account: s("source"),
            endpoint: s("endpoint"),
            region: s("region"),
            bucket: s("bucket"),
            prefix: s("prefix"),
            imported: s("imported"),
            max_minutes: Some(60),
            ..StartForm::default()
        }
    }
}

/// A run as the host keeps it, borrowed: what a row needs of it.
#[derive(Clone, Debug)]
pub struct RunHead<'a> {
    pub run: &'a str,
    /// As the host keeps it (`queued`, `running`, `stopping`, `stopped`, `done`, `failed`,
    /// `idle`, `abandoned`).
    pub status: &'a str,
    pub account: &'a str,
    pub bucket: &'a str,
    pub prefix: &'a str,
    pub dry_run: bool,
    pub queued_ms: i64,
    pub approved_by: &'a str,
    pub updated_ms: Option<i64>,
    pub stop_asked_ms: Option<i64>,
    pub progress: Option<&'a Progress>,
    /// Where its time goes, as the host last kept it (plan.md T0).
    pub timings: Option<&'a Timings>,
    pub error: Option<&'a str>,
    /// The run it continues, if any.
    pub continues: Option<&'a str>,
    /// How many shards it is stepped as (plan.md T4): more than 1 for a sharded run, whose
    /// figures are its shards' summed ([`sum_status`]) and whose actions apply to all of them.
    pub shards: u32,
    /// The sharded run this one is a shard of: shown under it, with no actions of its own.
    pub parent: Option<&'a str>,
    /// Whether its job is a scan (plan.md V0), and what the scan has found, as the host last
    /// kept it.
    pub scanning: bool,
    pub scan: Option<&'a Scan>,
    /// Whether its job is a missing scan (0.12.1): its missing keys are pulled by a retry.
    pub missing: bool,
}

/// A run's row: the kept run and what its files in the content bucket say.
#[derive(Clone, Debug)]
pub struct RunRow<'a> {
    pub head: RunHead<'a>,
    /// When it started stepping (`status.json`).
    pub started_ms: Option<i64>,
    /// When it last moved: the later of the kept run's and `status.json`'s.
    pub updated_ms: Option<i64>,
    /// `status.json`'s, else `checkpoint.json`'s.
    pub counters: Option<Counters>,
    /// Bytes read a second, and seconds left, while it moves and where known.
    pub read_rate: Option<f64>,
    pub eta_s: Option<u64>,
    /// The kept run's line, else `status.json`'s last error.
    pub error: Option<String>,
    /// Where its time goes: the kept run's, else `status.json`'s.
    pub timings: Option<Timings>,
    /// A sharded run's shards, each its own row, shown beneath it (plan.md T4); none read
    /// for a list's row.
    pub shards: Vec<RunRow<'a>>,
    /// The objects and bytes its source holds, from the latest scan of it ([`with_eta`]):
    /// what the timeline counts its progress against. None without such a scan.
    pub total: Option<(u64, u64)>,
}

/// The row of `head` with its `status.json` and `checkpoint.json`, either absent.
pub fn row<'a>(
    head: RunHead<'a>,
    status: Option<&RunFile>,
    checkpoint: Option<&Checkpoint>,
) -> RunRow<'a> {
    let moving = moving(head.status);
    let updated_ms = match (head.updated_ms, status.map(|s| s.updated_ms)) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    RunRow {
        started_ms: status.map(|s| s.started_ms),
        updated_ms,
        counters: status
            .map(|s| s.counters.clone())
            .or_else(|| checkpoint.map(|c| c.counters.clone())),
        read_rate: status
            .map(|s| s.read_rate)
            .filter(|r| moving && r.is_finite() && *r > 0.0),
        eta_s: status.and_then(|s| s.eta_s).filter(|_| moving),
        error: head
            .error
            .map(str::to_owned)
            .or_else(|| status.and_then(|s| s.last_error.clone())),
        timings: head
            .timings
            .cloned()
            .or_else(|| status.and_then(|s| Timings::of(s.timings.as_ref()))),
        head,
        shards: Vec::new(),
        total: None,
    }
}

/// A sharded run's `status.json`, from its shards' (plan.md T4): its counters summed, its
/// read rate summed (the shards read at once), the longest time left, the first start and
/// the last update, the first error, the timings summed, and its state: running while any
/// shard runs, else the first of stopped, failed and done any shard is in. None when no
/// shard has one.
pub fn sum_status(run: &str, shards: &[Option<RunFile>]) -> Option<RunFile> {
    use manifest::RunState;
    let files: Vec<&RunFile> = shards.iter().flatten().collect();
    let first = files.first()?;
    let mut counters = Counters::default();
    let mut timings: Option<Timings> = None;
    for f in &files {
        counters.add(&f.counters);
        if let Some(t) = Timings::of(f.timings.as_ref()) {
            timings.get_or_insert_with(Timings::default).sum(&t);
        }
    }
    let ended = files.iter().all(|f| f.state.ended()) && files.len() == shards.len();
    let state = if !ended {
        RunState::Running
    } else if let Some(s) = [RunState::Stopped, RunState::Failed]
        .into_iter()
        .find(|s| files.iter().any(|f| f.state == *s))
    {
        s
    } else {
        RunState::Done
    };
    Some(RunFile {
        run: run.to_owned(),
        state,
        dry_run: first.dry_run,
        counters,
        started_ms: files.iter().map(|f| f.started_ms).min().unwrap_or_default(),
        updated_ms: files.iter().map(|f| f.updated_ms).max().unwrap_or_default(),
        read_rate: files
            .iter()
            .map(|f| f.read_rate)
            .filter(|r| r.is_finite() && *r > 0.0)
            .sum(),
        eta_s: files.iter().filter_map(|f| f.eta_s).max(),
        last_error: files.iter().find_map(|f| f.last_error.clone()),
        timings: timings.map(|t| json!(t)),
        activity: None,
        log: Vec::new(),
    })
}

/// Whether a scan kept as `head` is one of the same source as `of` (account, bucket and prefix):
/// what [`with_eta`] estimates from.
pub fn same_source(head: &RunHead<'_>, of: &RunHead<'_>) -> bool {
    (head.account, head.bucket, head.prefix) == (of.account, of.bucket, of.prefix)
}

/// The scan a run of `of`'s source is estimated from: of the runs `kept`, the most recently
/// queued scan of the same source that ended `done` with its figures (plan.md V0).
pub fn scan_for<'k>(of: &RunHead<'_>, kept: &[RunHead<'k>]) -> Option<&'k Scan> {
    kept.iter()
        .filter(|h| h.scanning && h.status == "done" && h.scan.is_some() && same_source(h, of))
        .max_by_key(|h| h.queued_ms)
        .and_then(|h| h.scan)
}

/// `r` with its source's total and the time it has left (plan.md V0), when it is not itself a
/// scan: the total from the latest scan of its source among the runs `kept` ([`scan_for`]),
/// and while it moves, the time left from that scan and its timings ([`Scan::eta_s`]). Without
/// such a scan, or a pace for what is left, the time left is the status file's, as before
/// (none for `buckets.hydrate`): never a guess.
pub fn with_eta(r: &mut RunRow<'_>, kept: &[RunHead<'_>]) {
    if r.head.scanning {
        return;
    }
    let scan = scan_for(&r.head, kept);
    r.total = scan.map(|s| (s.objects, s.bytes));
    if !moving(r.head.status) {
        return;
    }
    let eta = scan.and_then(|s| r.timings.as_ref().and_then(|t| s.eta_s(t)));
    if eta.is_some() {
        r.eta_s = eta;
    }
}

/// What a scan found (plan.md V0), as a card's part: its count and bytes, the objects over one
/// part, a table by size, and with `prefixes` (the space's own view: they are paths) a table
/// by top-level prefix, largest first.
pub fn scan_section(s: &Scan, prefixes: bool) -> String {
    let mut h = format!(
        "<h3>Scan</h3><p class=\"meta\">{} objects, {}; {} over 16 MiB ({}, {}% of bytes)</p>",
        s.objects,
        esc(&bytes(s.bytes)),
        s.large.objects,
        esc(&bytes(s.large.bytes)),
        percent(s.large.bytes, s.bytes),
    );
    h.push_str(
        "<div class=\"scroll\"><table class=\"scan-sizes\"><thead><tr><th>Size</th><th>Objects</th>\
         <th>Bytes</th><th>Share of bytes</th></tr></thead><tbody>",
    );
    for (i, (label, _)) in SCAN_SIZES.iter().enumerate() {
        let c = s.sizes.get(i).copied().unwrap_or_default();
        h.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}%</td></tr>",
            esc(label),
            c.objects,
            esc(&bytes(c.bytes)),
            percent(c.bytes, s.bytes)
        ));
    }
    h.push_str("</tbody></table></div>");
    if prefixes && (!s.prefixes.is_empty() || s.other.objects > 0) {
        let mut by: Vec<_> = s.prefixes.iter().collect();
        by.sort_by(|a, b| b.1.bytes.cmp(&a.1.bytes).then(a.0.cmp(b.0)));
        h.push_str(&format!(
            "<h3>By top-level prefix <span class=\"n\">{}</span></h3><div class=\"scroll\">\
             <table class=\"scan-prefixes\"><thead><tr><th>Prefix</th><th>Objects</th><th>Bytes</th>\
             </tr></thead><tbody>",
            s.prefixes.len()
        ));
        for (p, c) in by {
            let name = if p.is_empty() {
                "(directly under the prefix)".to_owned()
            } else {
                format!("<code>{}</code>", esc(p))
            };
            h.push_str(&format!(
                "<tr><td>{name}</td><td>{}</td><td>{}</td></tr>",
                c.objects,
                esc(&bytes(c.bytes))
            ));
        }
        if s.other.objects > 0 {
            h.push_str(&format!(
                "<tr><td>other prefixes</td><td>{}</td><td>{}</td></tr>",
                s.other.objects,
                esc(&bytes(s.other.bytes))
            ));
        }
        h.push_str(&format!(
            "</tbody></table></div><p class=\"meta\">The first {SCAN_PREFIXES} top-level prefixes in \
             key order are kept by name; the rest are counted as other prefixes.</p>"
        ));
    }
    h
}

/// What a scan found, in one line, for `pigeon status`: `108641 objects, 222.8 GB; 461 over
/// 16 MiB (…); under 1 MiB 108000 (2.7 GB), …`.
pub fn scan_text(s: &Scan) -> String {
    let sizes: Vec<String> = SCAN_SIZES
        .iter()
        .enumerate()
        .filter_map(|(i, (label, _))| {
            let c = s.sizes.get(i).copied().unwrap_or_default();
            (c.objects > 0).then(|| format!("{label} {} ({})", c.objects, bytes(c.bytes)))
        })
        .collect();
    let mut out = format!(
        "{} objects, {}; {} over 16 MiB ({})",
        s.objects,
        bytes(s.bytes),
        s.large.objects,
        bytes(s.large.bytes)
    );
    if !sizes.is_empty() {
        out.push_str(&format!("; {}", sizes.join(", ")));
    }
    out
}

/// `n` bytes in words: `512 B`, `1.5 KB`, `2.3 GB`.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if n < 1000 {
        return format!("{n} B");
    }
    let mut v = n as f64;
    let mut unit = "B";
    for u in UNITS {
        if v < 1000.0 {
            break;
        }
        v /= 1000.0;
        unit = u;
    }
    format!("{v:.1} {unit}")
}

/// `s` seconds in words: `45 s`, `12 min`, `3 h 5 min`.
pub fn duration(s: u64) -> String {
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s / 60),
        _ => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

/// `ms` milliseconds in words: `850 ms`, `12.3 s`, or as [`duration`] from a minute.
pub fn millis(ms: u64) -> String {
    match ms {
        0..1000 => format!("{ms} ms"),
        1000..60_000 => format!("{:.1} s", ms as f64 / 1000.0),
        _ => duration(ms / 1000),
    }
}

/// `part` of `whole` as a whole percentage; 0 of nothing.
fn percent(part: u64, whole: u64) -> u64 {
    if whole == 0 {
        0
    } else {
        ((part as f64 * 100.0 / whole as f64).round()) as u64
    }
}

/// The effects of `t`, longest first.
fn effects_by_time(t: &Timings) -> Vec<(&String, &pigeon_content_manifest::Timing)> {
    let mut e: Vec<_> = t.effects.iter().collect();
    e.sort_by(|a, b| b.1.ms.cmp(&a.1.ms).then(a.0.cmp(b.0)));
    e
}

/// A run's pace in words: `2.0 GB read, 2.5 MB/s, 1.3 objects/s; 12 over 16 MiB (1.1 GB,
/// 55% of bytes)`.
pub fn pace_text(t: &Timings) -> String {
    let mut s = format!(
        "{} read, {}/s, {:.1} objects/s",
        bytes(t.bytes_read),
        bytes(t.bytes_per_s as u64),
        t.objects_per_s
    );
    if t.large_objects > 0 {
        s.push_str(&format!(
            "; {} over 16 MiB ({}, {}% of bytes)",
            t.large_objects,
            bytes(t.large_bytes),
            percent(t.large_bytes, t.bytes)
        ));
    }
    s
}

/// A run's timings in one line, for `pigeon status` (plan.md T0): its pace ([`pace_text`]),
/// then each effect, longest first, with how many, how long in all and its share of the time:
/// `stage 1000 in 11 min (82%)`.
pub fn timings_text(t: &Timings) -> String {
    let total = t.total_ms();
    let effects: Vec<String> = effects_by_time(t)
        .into_iter()
        .map(|(k, e)| {
            format!(
                "{k} {} in {} ({}%)",
                e.count,
                millis(e.ms),
                percent(e.ms, total)
            )
        })
        .collect();
    let mut out = if effects.is_empty() {
        pace_text(t)
    } else {
        format!("{}; {}", pace_text(t), effects.join(", "))
    };
    if let Some(a) = alarm_text(t) {
        out.push_str(&format!("; {a}"));
    }
    if let Some(r) = retries_text(t) {
        out.push_str(&format!("; {r}"));
    }
    out
}

/// A run's failed tries in words (plan.md V0), the most first: `retries: stage 1234, put 2
/// (buckets.s3.answer 1200, host.unavailable 36); failed: put 1; paused 41 min in retries`,
/// then the latest message of each code when the timings carry them (the space's own run, never
/// a shared one). None when nothing failed.
pub fn retries_text(t: &Timings) -> Option<String> {
    let by = |pick: fn(&pigeon_content_manifest::Timing) -> u64| {
        let mut v: Vec<(&String, u64)> = t
            .effects
            .iter()
            .map(|(k, e)| (k, pick(e)))
            .filter(|(_, n)| *n > 0)
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        v.into_iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let retries = by(|e| e.retries);
    let failed = by(|e| e.failed);
    if retries.is_empty() && failed.is_empty() && t.problems.is_empty() && t.throttled == 0 {
        return None;
    }
    let mut codes: Vec<(&String, &u64)> = t.problems.iter().collect();
    codes.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    let codes = codes
        .into_iter()
        .map(|(c, n)| format!("{c} {n}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut parts = vec![format!(
        "retries: {}",
        if retries.is_empty() { "none" } else { &retries }
    )];
    if !codes.is_empty() {
        parts[0].push_str(&format!(" ({codes})"));
    }
    if !failed.is_empty() {
        parts.push(format!("failed: {failed}"));
    }
    if t.retry_sleep_ms > 0 {
        parts.push(format!("paused {} in retries", millis(t.retry_sleep_ms)));
    }
    // Throttles (the source's `503 SlowDown`): waited out apart from the retries.
    if t.throttled > 0 {
        let mut s = format!(
            "throttled {} times, waited {}",
            t.throttled,
            millis(t.throttle_ms)
        );
        if t.pace_ms > 0 {
            s.push_str(&format!(", now {} between objects", millis(t.pace_ms)));
        }
        parts.push(s);
    }
    // The latest message of each code: the space's own figures only (a shared run's
    // timings carry none).
    for (code, m) in &t.messages {
        parts.push(format!("last {code}: {m}"));
    }
    Some(parts.join("; "))
}

/// A run's timings as a card's part (plan.md T0): its pace, then a table of its effects,
/// longest first, each with how many, how long in all, its share of the time, how long each
/// and its bytes. Only counts and effect names: the same for a trusted space's run.
pub fn timings_section(t: &Timings) -> String {
    let total = t.total_ms();
    let mut h = format!(
        "<h3>Where the time goes</h3><p class=\"meta\">{}</p>",
        esc(&pace_text(t))
    );
    if let Some(a) = alarm_text(t) {
        h.push_str(&format!("<p class=\"meta\">{}.</p>", esc(&a)));
    }
    if let Some(r) = large_read_rate(t) {
        h.push_str(&format!(
            "<p class=\"meta\">Large objects read at {}/s each.</p>",
            esc(&bytes(r as u64))
        ));
    }
    if let Some(r) = retries_text(t) {
        h.push_str(&format!("<p class=\"meta\">{}.</p>", esc(&r)));
    }
    if t.effects.is_empty() {
        return h;
    }
    h.push_str(
        "<div class=\"scroll\"><table class=\"timings\"><thead><tr><th>Effect</th><th>Count</th>\
         <th>Time</th><th>Share</th><th>Each</th><th>Bytes</th></tr></thead><tbody>",
    );
    for (k, e) in effects_by_time(t) {
        h.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{}</td><td>{}</td><td>{}%</td><td>{}</td><td>{}</td></tr>",
            esc(k),
            e.count,
            esc(&millis(e.ms)),
            percent(e.ms, total),
            esc(&millis(e.ms.checked_div(e.count).unwrap_or(0))),
            esc(&bytes(e.bytes)),
        ));
    }
    h.push_str(&format!(
        "</tbody></table></div><p class=\"meta\">{} in effects in all, by the host's clock.</p>",
        esc(&millis(total))
    ));
    h
}

/// A run's wall and idle time and the most an alarm held and asked (plan.md V0), in words:
/// `idle 2 h 10 min of 12 h (18%); an alarm held 64.0 MB and made 790 subrequests at most`.
/// None for a run measured before they were kept.
pub fn alarm_text(t: &Timings) -> Option<String> {
    let mut parts = Vec::new();
    if t.wall_ms > 0 {
        parts.push(format!(
            "idle {} of {} ({}%)",
            millis(t.idle_ms),
            millis(t.wall_ms),
            percent(t.idle_ms, t.wall_ms)
        ));
    }
    if t.peak_bytes > 0 || t.subrequests > 0 {
        parts.push(format!(
            "an alarm held {} and made {} subrequests at most",
            bytes(t.peak_bytes),
            t.subrequests
        ));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// A run's progress, `120/4000 objects` and its label, or `120 objects`.
pub fn progress_text(p: &Progress) -> String {
    let n = match p.total {
        Some(t) => format!("{}/{t} {}", p.done, p.unit),
        None => format!("{} {}", p.done, p.unit),
    };
    if p.label.is_empty() {
        n
    } else {
        format!("{n} ({})", p.label)
    }
}

/// A run's progress on the page: `120 of 4,000 objects`, or `120 objects` (its label, a time
/// as the host wrote it, is left out: the page says times in words).
fn progress_count(p: &Progress) -> String {
    match p.total {
        Some(t) => format!("{} of {} {}", times::count(p.done), times::count(t), p.unit),
        None => format!("{} {}", times::count(p.done), p.unit),
    }
}

/// The counters a row shows, in order.
fn counter_items(c: &Counters, dry_run: bool) -> Vec<(&'static str, String)> {
    let mut out = vec![(
        "listed",
        format!("{} ({})", c.listed, bytes(c.listed_bytes)),
    )];
    if dry_run {
        out.push((
            "would upload",
            format!("{} ({})", c.would_upload, bytes(c.would_upload_bytes)),
        ));
    } else {
        out.push((
            "uploaded",
            format!("{} ({})", c.uploaded, bytes(c.uploaded_bytes)),
        ));
    }
    out.extend([
        ("duplicates", c.duplicates.to_string()),
        ("unchanged", c.unchanged.to_string()),
        ("conflicts", c.conflicts.to_string()),
        ("failed", c.failed.to_string()),
    ]);
    if c.missing > 0 {
        out.push((
            "missing",
            format!("{} ({})", c.missing, bytes(c.missing_bytes)),
        ));
    }
    out
}

fn counters_inline(c: &Counters, dry_run: bool) -> String {
    counter_items(c, dry_run)
        .into_iter()
        .map(|(k, v)| format!("<span>{} <b>{}</b></span>", esc(k), esc(&v)))
        .collect::<Vec<_>>()
        .join(" ")
}

fn source(h: &RunHead<'_>) -> String {
    let prefix = if h.prefix.is_empty() {
        String::new()
    } else {
        format!("/{}", h.prefix)
    };
    format!("{}:{}{prefix}", h.account, h.bucket)
}

/// What the owner may do to a run in its state: Stop; Stop now while it stops; or Restart
/// and Abandon. A shard has
/// none of its own: they are its sharded run's, and apply to every shard.
fn actions(h: &RunHead<'_>) -> String {
    let run = esc(h.run);
    if h.parent.is_some() {
        String::new()
    } else if may_stop(h.status) {
        format!("<button type=\"button\" class=\"btn\" data-run-stop=\"{run}\">Stop</button>")
    } else if may_halt(h.status) {
        format!(
            "<button type=\"button\" class=\"btn\" data-run-halt=\"{run}\" title=\"Ends it without the objects in hand: a restart asks them again\">Stop now</button>"
        )
    } else if may_continue(h.status) {
        format!(
            "<button type=\"button\" class=\"btn btn-primary\" data-run-restart=\"{run}\">Restart</button> \
             <button type=\"button\" class=\"btn btn-quiet\" data-run-abandon=\"{run}\">Abandon</button>"
        )
    } else {
        String::new()
    }
}

/// An ended run's retry (0.12.1): Retry failed when it counted failures, Pull missing for a
/// missing scan that found missing keys; each proposes runs of those keys ([`RUN_RETRY`]).
/// None for a shard, a run that moves, or one with nothing to retry.
fn retry_action(h: &RunHead<'_>, c: Option<&Counters>) -> String {
    let Some(c) = c else {
        return String::new();
    };
    if h.parent.is_some() || moving(h.status) || h.status == "abandoned" {
        return String::new();
    }
    let run = esc(h.run);
    if h.missing {
        if c.missing == 0 {
            return String::new();
        }
        return format!(
            "<button type=\"button\" class=\"btn\" data-run-retry=\"{run}\" title=\"Proposes runs reading exactly the {n} missing keys\">Pull missing</button>",
            n = c.missing
        );
    }
    if c.failed == 0 || h.scanning {
        return String::new();
    }
    format!(
        "<button type=\"button\" class=\"btn\" data-run-retry=\"{run}\" title=\"Proposes runs reading exactly the keys that failed\">Retry failed</button>"
    )
}

/// Its rate and time left, where known: `4.2 MB/s, 12 min left`.
fn pace(r: &RunRow<'_>) -> String {
    let mut parts = Vec::new();
    if let Some(rate) = r.read_rate {
        parts.push(format!("{}/s", bytes(rate as u64)));
    }
    if let Some(eta) = r.eta_s {
        parts.push(format!("{} left", duration(eta)));
    }
    parts.join(", ")
}

fn when(r: &RunRow<'_>, now_ms: i64) -> String {
    let started = r.started_ms.unwrap_or(r.head.queued_ms);
    let mut s = times::at(started, now_ms);
    if let Some(u) = r.updated_ms.filter(|u| *u != started) {
        s.push_str(&format!(
            "<br><span class=\"meta\">updated {}</span>",
            times::in_text(u, now_ms)
        ));
    }
    s
}

/// One run in the list: a table row, and its error on a row of its own.
fn run_tr(r: &RunRow<'_>, now_ms: i64) -> String {
    let h = &r.head;
    let progress = h.progress.map(progress_count).unwrap_or_default();
    // A scan decides no object: what it found so far, in place of the counters.
    let counters = match (h.scanning, h.scan) {
        (true, Some(sc)) => esc(&scan_text(sc)),
        (true, None) => String::new(),
        _ => r
            .counters
            .as_ref()
            .map(|c| counters_inline(c, h.dry_run))
            .unwrap_or_default(),
    };
    let mut out = format!(
        "<tr data-run=\"{run}\"><td><a href=\"#hydrations/{run}\"><code>{run}</code></a>{dry}{shards}</td>\
         <td><span class=\"tag run-{status}\">{status}</span></td><td><code>{source}</code></td>\
         <td>{when}</td><td>{progress}<div class=\"counters meta\">{counters}</div></td>\
         <td>{pace}</td><td>{acts}</td></tr>",
        run = esc(h.run),
        dry = if h.scanning {
            " <span class=\"meta\">scan</span>"
        } else if h.dry_run {
            " <span class=\"meta\">dry run</span>"
        } else {
            ""
        },
        shards = shards_tag(h),
        status = esc(h.status),
        source = esc(&source(h)),
        when = when(r, now_ms),
        progress = esc(&progress),
        pace = esc(&pace(r)),
        acts = actions(h),
    );
    if let Some(e) = &r.error {
        out.push_str(&format!(
            "<tr class=\"run-error\"><td colspan=\"7\" class=\"error\">{}</td></tr>",
            esc(e)
        ));
    }
    out
}

/// ` 4 shards` after a sharded run's id; nothing for one run.
fn shards_tag(h: &RunHead<'_>) -> String {
    if h.shards > 1 {
        format!(" <span class=\"meta\">{} shards</span>", h.shards)
    } else {
        String::new()
    }
}

/// A sharded run's shards, beneath it in its view (plan.md T4): each shard's id, state,
/// progress, counters and rate. They are stopped, restarted and abandoned with it.
pub fn shards_section(shards: &[RunRow<'_>]) -> String {
    if shards.is_empty() {
        return String::new();
    }
    let mut h = format!(
        "<h3>Shards <span class=\"n\">{}</span></h3><p class=\"meta\">Stepped together, each \
         listing the whole source and taking its own keys; stopped, restarted and abandoned \
         with this run.</p><div class=\"scroll\"><table class=\"runs shards\"><thead><tr>\
         <th>Shard</th><th>Status</th><th>Progress</th><th>Rate</th></tr></thead><tbody>",
        shards.len()
    );
    for r in shards {
        let s = &r.head;
        let counters = r
            .counters
            .as_ref()
            .map(|c| counters_inline(c, s.dry_run))
            .unwrap_or_default();
        h.push_str(&format!(
            "<tr data-run=\"{run}\"><td><a href=\"#hydrations/{run}\"><code>{run}</code></a></td>\
             <td><span class=\"tag run-{status}\">{status}</span></td><td>{progress}\
             <div class=\"counters meta\">{counters}</div></td><td>{pace}</td></tr>",
            run = esc(s.run),
            status = esc(s.status),
            progress = esc(&s.progress.map(progress_count).unwrap_or_default()),
            pace = esc(&pace(r)),
        ));
        if let Some(e) = &r.error {
            h.push_str(&format!(
                "<tr class=\"run-error\"><td colspan=\"4\" class=\"error\">{}</td></tr>",
                esc(e)
            ));
        }
    }
    h.push_str("</tbody></table></div>");
    h
}

/// The start form's fields: the source, prefix, minutes, limits, why and dry run, each named
/// as [`StartForm`]'s field. The space's own form and a trusted space's on an approver's
/// console ([`shared::peer_tab`]) both read them by name.
pub fn form_fields(f: &StartForm) -> String {
    fields(f, false, false)
}

/// [`form_fields`] with the source (account, endpoint, region, bucket) read only: a trusted
/// space's form, filled from its selection, which is changed only in its record (plan.md I1).
pub fn source_fixed_fields(f: &StartForm) -> String {
    fields(f, true, true)
}

fn fields(f: &StartForm, source_fixed: bool, imported_fixed: bool) -> String {
    let field = |name: &str, label: &str, value: &str, kind: &str, fixed: bool| {
        format!(
            "<label class=\"field\"><span>{label}</span><input name=\"{name}\" type=\"{kind}\" \
             value=\"{v}\" autocomplete=\"off\" spellcheck=\"false\"{ro}></label>",
            v = esc(value),
            ro = if fixed { " readonly" } else { "" },
        )
    };
    let num = |n: Option<u64>| n.map(|n| n.to_string()).unwrap_or_default();
    let src = source_fixed;
    format!(
        "{imported}{account}{endpoint}{region}{bucket}{prefix}{minutes}{skip}{depth}{entries}{shards}{reason}\
         <label class=\"field check\"><input name=\"dry_run\" type=\"checkbox\"{dry}> <span>Dry run: decide and \
         record, write no blob</span></label>\
         <label class=\"field check\"><input name=\"scan\" type=\"checkbox\"{scan}> <span>Scan: list the source \
         and count it by size and prefix, read and write nothing (not a dry run, one shard)</span></label>",
        imported = imported_field(f, imported_fixed),
        account = field("account", "Source account", &f.account, "text", src),
        endpoint = field("endpoint", "Endpoint", &f.endpoint, "text", src),
        region = field("region", "Region", &f.region, "text", src),
        bucket = field("bucket", "Bucket", &f.bucket, "text", src),
        prefix = field("prefix", "Prefix", &f.prefix, "text", false),
        minutes = field(
            "max_minutes",
            "Minutes",
            &num(f.max_minutes),
            "number",
            false
        ),
        skip = field(
            "skip_over_mib",
            "Skip objects over (MiB)",
            &num(f.skip_over_mib),
            "number",
            false
        ),
        depth = field(
            "max_depth",
            "Archive depth",
            &f.max_depth.map(|d| d.to_string()).unwrap_or_default(),
            "number",
            false
        ),
        entries = field(
            "max_entries",
            "Archive members",
            &num(f.max_entries),
            "number",
            false
        ),
        shards = field(
            "shards",
            &format!("Shards (1 to {MAX_SHARDS}, stepped together)"),
            &f.shards.map(|n| n.to_string()).unwrap_or_default(),
            "number",
            false
        ),
        reason = field("reason", "Why", &f.reason, "text", false),
        dry = if f.dry_run { " checked" } else { "" },
        scan = if f.scan { " checked" } else { "" },
    )
}

/// Most shards of one run, as `buckets.hydrate::MAX_SHARDS` (32 since 0.5.1).
pub const MAX_SHARDS: u32 = 32;

/// The form's choice of source: the S3 source, or one of the space's imported buckets
/// (`imported_choices`, the selection's `imported` chosen). None to choose, nothing; a source
/// fixed (a trusted space's form), only the one chosen.
fn imported_field(f: &StartForm, fixed: bool) -> String {
    let mut choices: Vec<&str> = f.imported_choices.iter().map(String::as_str).collect();
    if !f.imported.is_empty() && !choices.contains(&f.imported.as_str()) {
        choices.insert(0, &f.imported);
    }
    if fixed {
        choices.retain(|c| *c == f.imported);
    }
    if choices.is_empty() {
        return String::new();
    }
    let option = |value: &str, label: &str| {
        format!(
            "<option value=\"{v}\"{sel}>{l}</option>",
            v = esc(value),
            l = esc(label),
            sel = if value == f.imported { " selected" } else { "" },
        )
    };
    let mut h =
        String::from("<label class=\"field\"><span>Read from</span><select name=\"imported\">");
    if !fixed || f.imported.is_empty() {
        h.push_str(&option("", "the S3 source below"));
    }
    for c in choices {
        h.push_str(&option(c, &format!("{c} (imported, no key)")));
    }
    h.push_str("</select></label>");
    h
}

/// How long a large object's stage is to take at the read rate measured, for the `skip_over`
/// the start form suggests (0.13.3): 10 minutes, under the 12 the host gives one object.
pub const SKIP_OVER_FITS_S: u64 = 600;

/// The read rate of a run's large objects, bytes a second: its `stage_large` bytes over that
/// effect's time (each object's own, so overlapping objects are not counted as one). None
/// before a large object was staged.
pub fn large_read_rate(t: &Timings) -> Option<f64> {
    let e = t.effects.get("stage_large")?;
    (e.ms > 0 && e.bytes > 0).then_some(e.bytes as f64 * 1000.0 / e.ms as f64)
}

/// The `skip_over`, in MiB, whose objects are read in [`SKIP_OVER_FITS_S`] at `rate` bytes
/// a second: at least 1.
pub fn suggested_skip_over_mib(rate: f64) -> u64 {
    let mib = rate * SKIP_OVER_FITS_S as f64 / f64::from(1u32 << 20);
    if mib.is_finite() && mib >= 1.0 {
        mib as u64
    } else {
        1
    }
}

/// The start form's guide to `skip_over` from the newest run's large-object read rate
/// (0.13.3): objects over it are left out, as an object not read within the host's time for
/// one fails `too_slow`.
pub fn skip_over_guide(rate: f64) -> String {
    let mib = suggested_skip_over_mib(rate);
    format!(
        "<p class=\"meta\" id=\"run-skip-guide\">Large objects were last read at {}/s: \
         at that rate an object of up to {mib} MiB is read in {} minutes. Skip objects over \
         {mib} MiB to keep each within an alarm.</p>",
        esc(&bytes(rate as u64)),
        SKIP_OVER_FITS_S / 60
    )
}

/// The start form: the source (filled from the selection), prefix, dry run, minutes and
/// limits; Check shows what `check` answers, then Propose files it for the passkey.
pub fn start_form(f: &StartForm) -> String {
    start_form_with(f, None)
}

/// [`start_form`] with the large-object read rate last measured, if any: the form then
/// suggests a `skip_over` ([`skip_over_guide`]), as the field's placeholder too when empty.
pub fn start_form_with(f: &StartForm, rate: Option<f64>) -> String {
    start_form_of(form_fields(f), f, rate)
}

/// New run's form for this space (the console redesign): [`start_form_with`] with the source
/// (account, endpoint, region, bucket) read only, as the selection names it, which is changed
/// only in the space's record; the choice of an imported bucket stays.
pub fn start_form_fixed(f: &StartForm, rate: Option<f64>) -> String {
    start_form_of(fields(f, true, false), f, rate)
}

fn start_form_of(mut fields: String, f: &StartForm, rate: Option<f64>) -> String {
    let guide = rate.map(skip_over_guide).unwrap_or_default();
    if let Some(r) = rate
        && f.skip_over_mib.is_none()
    {
        fields = fields.replacen(
            "name=\"skip_over_mib\" type=\"number\" value=\"\"",
            &format!(
                "name=\"skip_over_mib\" type=\"number\" value=\"\" placeholder=\"{}\"",
                suggested_skip_over_mib(r)
            ),
            1,
        );
    }
    format!(
        "<section class=\"card\" id=\"run-start\"><p class=\"label\">Start</p><h2>Hydrate from a bucket</h2>\
         <p class=\"meta\">The source's key is the Worker's secret, named by the settings: never \
         entered here. A start is proposed, then approved with your passkey.</p>{guide}\
         <div class=\"fields\">{fields}</div>\
         <p class=\"row\"><button type=\"button\" class=\"btn\" id=\"run-check\">Check</button> \
         <button type=\"button\" class=\"btn btn-primary\" id=\"run-propose\" disabled>Propose</button></p>\
         <div id=\"run-checked\" aria-live=\"polite\"></div></section>\n"
    )
}

/// The runs (one page, newest first) and, when the space selects `buckets.hydrate`, the start
/// form. `content` says whether the content bucket is bound: without it no counters are read.
pub fn runs_section(
    p: &Paged<RunRow<'_>>,
    form: Option<&StartForm>,
    content: bool,
    now_ms: i64,
) -> String {
    let mut h = String::from(
        "<section class=\"card\"><p class=\"label\">Hydrations</p><div class=\"title-row\"><h2>Runs</h2>",
    );
    h.push_str(&format!(
        "<span class=\"meta range\">{}</span></div>",
        esc(&p.range().map(|r| format!("{r} runs")).unwrap_or_default())
    ));
    if p.items.is_empty() {
        h.push_str("<p class=\"empty\">No hydration has run here.</p>");
    } else {
        h.push_str(
            "<div class=\"scroll\"><table class=\"runs\"><thead><tr><th>Run</th><th>Status</th><th>Source</th>\
             <th>Started</th><th>Progress</th><th>Rate</th><th><span class=\"sr\">Actions</span></th></tr></thead><tbody>",
        );
        for r in &p.items {
            h.push_str(&run_tr(r, now_ms));
        }
        h.push_str("</tbody></table></div>");
        h.push_str(&pager("Run pages", "data-runs", p.page, p.pages(), ""));
    }
    if !content {
        h.push_str(
            "<p class=\"meta\">The content bucket is not bound to this Worker: the runs' \
             counters are not read.</p>",
        );
    }
    h.push_str("</section>\n");
    if let Some(f) = form {
        // The newest run's large-object read rate guides `skip_over` (0.13.3).
        let rate = p
            .items
            .iter()
            .find_map(|r| r.timings.as_ref().and_then(large_read_rate));
        h.push_str(&start_form_with(f, rate));
    }
    h
}

/// The runs' view ([`RUNS_VIEW`]): [`runs_section`] and how many runs there are.
pub fn runs_view(
    p: &Paged<RunRow<'_>>,
    form: Option<&StartForm>,
    content: bool,
    now_ms: i64,
) -> Reply {
    Reply::json(
        200,
        json!({
            "ok": true,
            "html": runs_section(p, form, content, now_ms),
            "count": p.total,
            "page": p.page,
            "pages": p.pages(),
        }),
    )
}

fn word<T: Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(Value::String(s)) => s,
        Ok(v) => v.to_string(),
        Err(_) => String::new(),
    }
}

fn line_item(l: &manifest::line::ManifestLine) -> String {
    let member = l
        .member
        .as_ref()
        .map(|m| format!(" &rsaquo; <code>{}</code>", esc(&m.path)))
        .unwrap_or_default();
    format!(
        "<li><code>{}</code>{member} <span class=\"meta\">{} &middot; {}{}</span></li>",
        esc(&l.origin.key),
        esc(&word(&l.reason)),
        esc(&bytes(l.size)),
        l.error
            .as_ref()
            .map(|e| format!(" &middot; {}", esc(e)))
            .unwrap_or_default(),
    )
}

fn line_list(title: &str, lines: &[manifest::line::ManifestLine], of: u64) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let shown = lines.len().min(REPORT_LISTED);
    let mut h = format!("<h3>{} <span class=\"n\">{of}</span></h3><ul>", esc(title));
    for l in &lines[..shown] {
        h.push_str(&line_item(l));
    }
    h.push_str("</ul>");
    if (shown as u64) < of {
        h.push_str(&format!(
            "<p class=\"meta\">The first {shown} of {of}: the report lists at most {}, the manifest every one.</p>",
            manifest::run::LIST_CAP
        ));
    }
    h
}

/// A run's report: per-flag counts, its conflicts and failures, its top duplicates.
pub fn report_section(r: &Report, now_ms: i64) -> String {
    let mut h = format!(
        "<section class=\"card\"><p class=\"label\">Report</p><h2>Ended {state}</h2>\
         <p class=\"meta\">Started {}, ended {} later{}{}</p>",
        times::in_text(r.started_ms, now_ms),
        esc(&times::gap(r.started_ms, r.finished_ms)),
        if r.bytes_per_s > 0.0 {
            format!(
                " &middot; {}/s, {:.1} files/s",
                esc(&bytes(r.bytes_per_s as u64)),
                r.files_per_s
            )
        } else {
            String::new()
        },
        if r.budget_spent {
            " &middot; its write budget was spent"
        } else {
            ""
        },
        state = esc(&word(&r.state)),
    );
    if let Some(e) = &r.error {
        h.push_str(&format!("<p class=\"error\">{}</p>", esc(e)));
    }
    if !r.flags.is_empty() {
        h.push_str("<h3>Flags</h3><dl>");
        for (f, n) in &r.flags {
            h.push_str(&format!(
                "<dt><code>{}</code></dt><dd>{n}</dd>",
                esc(&word(f))
            ));
        }
        h.push_str("</dl>");
    }
    h.push_str(&line_list("Conflicts", &r.conflicts, r.counters.conflicts));
    h.push_str(&line_list("Failures", &r.failures, r.counters.failed));
    if !r.top_duplicates.is_empty() {
        h.push_str("<h3>Top duplicates</h3><div class=\"scroll\"><table><thead><tr><th>SHA-256</th><th>Copies</th><th>Size</th></tr></thead><tbody>");
        for (sha, n, size) in r.top_duplicates.iter().take(DUPLICATES_LISTED) {
            h.push_str(&format!(
                "<tr><td><code>{}</code></td><td>{n}</td><td>{}</td></tr>",
                esc(&short_sha(sha)),
                esc(&bytes(*size))
            ));
        }
        h.push_str("</tbody></table></div>");
    }
    h.push_str("</section>\n");
    h
}

fn short_sha(s: &str) -> String {
    if s.len() > 16 && s.is_ascii() {
        format!("{}\u{2026}{}", &s[..10], &s[s.len() - 4..])
    } else {
        s.to_owned()
    }
}

/// One run ([`RUN_VIEW`]): its state and counters in full, what it may do, and its report
/// once it ended.
pub fn run_section(r: &RunRow<'_>, report: Option<&Report>, now_ms: i64) -> String {
    let h = &r.head;
    let mut out = format!(
        "<section class=\"card\"><p class=\"label\">Hydration</p>\
         <div class=\"title-row\"><h2><code>{run}</code></h2><span class=\"tag run-{status}\">{status}</span></div><dl>\
         <dt>Source</dt><dd><code>{source}</code>{dry}</dd>\
         <dt>Approved by</dt><dd>{by}</dd><dt>Started</dt><dd>{when}</dd>",
        run = esc(h.run),
        status = esc(h.status),
        source = esc(&source(h)),
        dry = if h.scanning {
            " &middot; scan"
        } else if h.missing {
            " &middot; missing scan"
        } else if h.dry_run {
            " &middot; dry run"
        } else {
            ""
        },
        by = esc(h.approved_by),
        when = when(r, now_ms),
    );
    if h.shards > 1 {
        out.push_str(&format!(
            "<dt>Shards</dt><dd>{}, stepped together: the figures are theirs summed</dd>",
            h.shards
        ));
    }
    if let Some(p) = h.parent {
        out.push_str(&format!(
            "<dt>Shard of</dt><dd><a href=\"#hydrations/{p}\"><code>{p}</code></a>: stopped, \
             restarted and abandoned with it</dd>",
            p = esc(p)
        ));
    }
    if let Some(c) = h.continues {
        out.push_str(&format!(
            "<dt>Continues</dt><dd><a href=\"#hydrations/{c}\"><code>{c}</code></a></dd>",
            c = esc(c)
        ));
    }
    if let Some(p) = h.progress {
        out.push_str(&format!(
            "<dt>Progress</dt><dd>{}</dd>",
            esc(&progress_count(p))
        ));
    }
    let pace = pace(r);
    if !pace.is_empty() {
        out.push_str(&format!("<dt>Rate</dt><dd>{}</dd>", esc(&pace)));
    }
    if let Some(at) = h.stop_asked_ms {
        out.push_str(&format!(
            "<dt>Stop asked</dt><dd>{}</dd>",
            times::at(at, now_ms)
        ));
    }
    if let Some(c) = &r.counters {
        for (k, v) in counter_items(c, h.dry_run) {
            out.push_str(&format!("<dt>{}</dt><dd>{}</dd>", esc(k), esc(&v)));
        }
    }
    out.push_str("</dl>");
    if let Some(e) = &r.error {
        out.push_str(&format!("<p class=\"error\">{}</p>", esc(e)));
    }
    if let Some(s) = h.scan {
        out.push_str(&scan_section(s, true));
    }
    if let Some(t) = &r.timings {
        out.push_str(&timings_section(t));
    }
    out.push_str(&shards_section(&r.shards));
    let mut acts = actions(h);
    let retry = retry_action(h, r.counters.as_ref());
    if !retry.is_empty() {
        if !acts.is_empty() {
            acts.push(' ');
        }
        acts.push_str(&retry);
    }
    if !acts.is_empty() {
        out.push_str(&format!("<p class=\"row\">{acts}</p>"));
    }
    out.push_str("</section>\n");
    if let Some(rep) = report {
        out.push_str(&report_section(rep, now_ms));
    }
    out
}

/// A run's view ([`RUN_VIEW`]).
pub fn run_view(r: &RunRow<'_>, report: Option<&Report>, now_ms: i64) -> Reply {
    Reply::json(
        200,
        json!({"ok": true, "html": run_section(r, report, now_ms), "run": r.head.run, "status": r.head.status}),
    )
}

/// `check`'s answer for the job of run `run`, in words: what it picks up, where listing
/// starts, when it stops.
pub fn check_section(run: &str, answer: &Value, dry_run: bool, now_ms: i64) -> String {
    let picks = if answer["scan"].as_bool() == Some(true) {
        "none: a scan lists every object under the prefix, counts it and reads none"
    } else if answer["missing"].as_bool() == Some(true) {
        "none: a missing scan lists every object under the prefix, looks each up in the index \
         and writes those with no sighting"
    } else if answer["picks_up"].as_bool() == Some(true) {
        "only the keys the job names"
    } else {
        "every object under the prefix"
    };
    let starts = match answer["start_after"].as_str() {
        Some(k) => format!(
            "after <code>{}</code>, where the run it continues stopped",
            esc(k)
        ),
        None => "from the start".to_owned(),
    };
    let stops = match answer["stop_at_ms"].as_i64() {
        Some(at) => format!(
            "by itself, checkpointed, {} if it started now",
            times::until_in_text(at, now_ms)
        ),
        None => "only when it is done or stopped".to_owned(),
    };
    format!(
        "<dl class=\"checked\"><dt>Run</dt><dd><code>{}</code>{}</dd><dt>Picks up</dt><dd>{picks}</dd>\
         <dt>Lists</dt><dd>{starts}</dd><dt>Stops</dt><dd>{stops}</dd></dl>",
        esc(run),
        if dry_run { " &middot; dry run" } else { "" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_content_manifest::RunState;

    fn head<'a>(status: &'a str, progress: Option<&'a Progress>) -> RunHead<'a> {
        RunHead {
            run: "20261210-backblaze-home-a-photos-a-00ab12",
            status,
            account: "backblaze:home-a",
            bucket: "photos-a",
            prefix: "2024/",
            dry_run: false,
            queued_ms: 1_000,
            approved_by: "owner",
            updated_ms: Some(5_000),
            stop_asked_ms: None,
            progress,
            timings: None,
            error: None,
            continues: None,
            shards: 1,
            parent: None,
            scanning: false,
            scan: None,
            missing: false,
        }
    }

    /// An ended run with failures shows Retry failed; a missing scan with missing keys, Pull
    /// missing, and its missing count; neither for a moving run, a shard, or nothing to retry.
    #[test]
    fn an_ended_run_offers_its_retry() {
        let mut st = status_file(RunState::Done);
        st.counters.failed = 2;
        let html = run_section(&row(head("done", None), Some(&st), None), None, 0);
        assert!(
            html.contains("data-run-retry=\"20261210") && html.contains(">Retry failed<"),
            "{html}"
        );
        let html = run_section(&row(head("running", None), Some(&st), None), None, 0);
        assert!(!html.contains("data-run-retry"), "{html}");
        let shard = RunHead {
            parent: Some("p"),
            ..head("done", None)
        };
        assert!(!run_section(&row(shard, Some(&st), None), None, 0).contains("data-run-retry"));
        st.counters.failed = 0;
        assert!(
            !run_section(&row(head("done", None), Some(&st), None), None, 0)
                .contains("data-run-retry")
        );
        st.counters.missing = 3;
        st.counters.missing_bytes = 3072;
        let scan = RunHead {
            missing: true,
            ..head("done", None)
        };
        let html = run_section(&row(scan, Some(&st), None), None, 0);
        assert!(
            html.contains(">Pull missing<") && html.contains("missing scan"),
            "{html}"
        );
        assert!(
            html.contains("<dt>missing</dt><dd>3 (3.1 KB)</dd>"),
            "{html}"
        );
    }

    fn status_file(state: RunState) -> RunFile {
        RunFile {
            run: "r".into(),
            state,
            dry_run: false,
            counters: Counters {
                listed: 40,
                listed_bytes: 4_000_000,
                uploaded: 12,
                uploaded_bytes: 1_500,
                duplicates: 3,
                unchanged: 20,
                conflicts: 1,
                failed: 2,
                ..Counters::default()
            },
            started_ms: 2_000,
            updated_ms: 9_000,
            read_rate: 4_200_000.0,
            eta_s: Some(720),
            last_error: Some("one object did not read".into()),
            timings: None,
            activity: None,
            log: Vec::new(),
        }
    }

    #[test]
    fn the_stop_rule_and_what_follows_it() {
        for s in ["queued", "running"] {
            assert!(may_stop(s) && !may_continue(s), "{s}");
        }
        for s in ["stopped", "idle"] {
            assert!(!may_stop(s) && may_continue(s), "{s}");
        }
        for s in ["stopping", "done", "failed", "abandoned", "anything"] {
            assert!(!may_stop(s) && !may_continue(s), "{s}");
        }
        assert!(may_halt("stopping"));
        for s in ["queued", "running", "stopped", "idle", "done"] {
            assert!(!may_halt(s), "{s}");
        }
    }

    #[test]
    fn a_continuing_run_takes_the_next_free_id() {
        let none = |_: &str| false;
        assert_eq!(next_run("run-a", &none).as_deref(), Some("run-a-2"));
        assert_eq!(next_run("run-a-2", &none).as_deref(), Some("run-a-3"));
        // A run id's six hex digits are not a count.
        assert_eq!(
            next_run("20261210-x-b-123456", &none).as_deref(),
            Some("20261210-x-b-123456-2")
        );
        let taken = |r: &str| r == "run-a-2" || r == "run-a-3";
        assert_eq!(next_run("run-a", &taken).as_deref(), Some("run-a-4"));
        let long = "a".repeat(96);
        let n = next_run(&long, &none).unwrap();
        assert_eq!(n.len(), 96);
        assert!(n.ends_with("-2"));
        assert_eq!(next_run("run-a-99", &none), None);
    }

    /// 0.11.5: a hosted run's id of 87 or 88 characters (made before ids were kept to 80) is
    /// continued as a sharded run, whose id is at most 88: its middle cut, its date, kind and
    /// hex kept, and again and again, each id new.
    #[test]
    fn a_long_run_id_is_continued_within_a_sharded_run_s_88() {
        let none = |_: &str| false;
        let middle =
            "home-a-home-a-temp-pigeon-dev-photos-a-and-more-data-2026-12-21-of-many-years-b";
        for len in [87usize, 88, 96] {
            let cut = middle[..len - 19].trim_end_matches('-');
            let id = format!("20261224-r2-{cut:x<w$}-8e046b", w = len - 19);
            assert_eq!(id.len(), len, "{id}");
            assert!(pigeon_content_manifest::valid_run(&id));
            let mut seen = vec![id.clone()];
            let mut at = id.clone();
            for n in 2..=5 {
                let next = next_run_within(&at, 88, &|r| seen.iter().any(|s| s == r)).unwrap();
                assert!(next.len() <= 88, "{next}");
                assert!(next.starts_with("20261224-r2-home-a-"), "{next}");
                assert!(next.ends_with(&format!("-8e046b-{n}")), "{next}");
                assert!(!next.contains("--") && pigeon_content_manifest::valid_run(&next));
                assert!(!seen.contains(&next));
                seen.push(next.clone());
                at = next;
            }
            // The id taken: the next free one.
            let taken = |r: &str| r.ends_with("-8e046b-2");
            assert!(
                next_run_within(&id, 88, &taken)
                    .unwrap()
                    .ends_with("-8e046b-3")
            );
        }
        // A short id is as before.
        assert_eq!(
            next_run_within("run-a", 88, &none).as_deref(),
            Some("run-a-2")
        );
    }

    #[test]
    fn a_view_names_its_run() {
        assert_eq!(
            run_query("/_pigeon/console/view/run?run=abc-1"),
            Some("abc-1")
        );
        assert_eq!(run_query("/_pigeon/console/view/run?run=../x"), None);
        assert_eq!(run_query("/_pigeon/console/view/run"), None);
    }

    #[test]
    fn a_row_takes_the_status_file_and_falls_back_to_the_checkpoint() {
        let p = Progress {
            unit: "objects".into(),
            done: 120,
            total: Some(4000),
            label: "listing 2024/".into(),
        };
        let st = status_file(RunState::Running);
        let r = row(head("running", Some(&p)), Some(&st), None);
        assert_eq!(r.updated_ms, Some(9_000));
        assert_eq!(r.started_ms, Some(2_000));
        assert_eq!(r.counters.as_ref().map(|c| c.listed), Some(40));
        assert_eq!(r.eta_s, Some(720));
        assert_eq!(r.error.as_deref(), Some("one object did not read"));
        let html = runs_section(
            &Paged {
                items: vec![r],
                page: 0,
                total: 1,
                size: RUNS_PAGE,
            },
            None,
            true,
            0,
        );
        assert!(html.contains("120 of 4,000 objects<"), "{html}");
        assert!(html.contains("4.2 MB/s, 12 min left"), "{html}");
        assert!(html.contains("uploaded <b>12 (1.5 KB)</b>"), "{html}");
        assert!(html.contains("data-run-stop=\""), "{html}");
        assert!(!html.contains("data-run-restart"), "{html}");
        assert!(html.contains("backblaze:home-a:photos-a/2024/"), "{html}");
        assert!(html.contains("one object did not read"));

        // Stopped: no rate or time left; restart and abandon; the checkpoint's counters.
        let cp = Checkpoint {
            seq: 3,
            after_key: Some("2024/b.jpg".into()),
            counters: Counters {
                listed: 7,
                ..Counters::default()
            },
            inside: None,
        };
        let r = row(head("stopped", None), None, Some(&cp));
        assert_eq!(r.counters.as_ref().map(|c| c.listed), Some(7));
        assert_eq!((r.read_rate, r.eta_s), (None, None));
        let html = run_section(&r, None, 0);
        assert!(html.contains("data-run-restart=\"") && html.contains("data-run-abandon=\""));
        assert!(!html.contains("data-run-stop"));
        let r = row(head("done", None), Some(&status_file(RunState::Done)), None);
        assert_eq!((r.read_rate, r.eta_s), (None, None));
        assert!(actions(&r.head).is_empty());
    }

    #[test]
    fn values_are_escaped_and_the_form_is_filled_from_the_selection() {
        let mut h = head("failed", None);
        h.error = Some("<script>");
        let html = run_section(&row(h, None, None), None, 0);
        assert!(html.contains("&lt;script&gt;") && !html.contains("<script>"));
        let mut options = serde_json::Map::new();
        options.insert("source".into(), json!("backblaze:home-a"));
        options.insert("bucket".into(), json!("photos-a"));
        options.insert("secret".into(), json!("${SOURCE_SECRET}"));
        let f = StartForm::from_options(&options);
        assert_eq!(
            (f.account.as_str(), f.max_minutes),
            ("backblaze:home-a", Some(60))
        );
        let html = start_form(&f);
        assert!(html.contains("value=\"photos-a\"") && !html.contains("SOURCE_SECRET"));
        let none = runs_section(
            &Paged {
                items: vec![],
                page: 0,
                total: 0,
                size: RUNS_PAGE,
            },
            Some(&f),
            false,
            0,
        );
        assert!(none.contains("No hydration has run here") && none.contains("id=\"run-start\""));
        assert!(none.contains("not bound"));
    }

    #[test]
    fn the_check_and_the_report_in_words() {
        let a = json!({"ok": true, "picks_up": false, "start_after": "2024/b.jpg", "stop_at_ms": 3_300_000});
        let h = check_section("run-a-2", &a, true, 0);
        assert!(h.contains("every object under the prefix"));
        assert!(h.contains("after <code>2024/b.jpg</code>"));
        assert!(
            h.contains("1970-01-01T00:55:00Z") && h.contains("dry run"),
            "{h}"
        );
        let h = check_section("run-a", &json!({"ok": true, "picks_up": true}), false, 0);
        assert!(h.contains("from the start") && h.contains("only when it is done"));

        let r = Report {
            run: "r".into(),
            state: RunState::Done,
            dry_run: false,
            counters: Counters {
                conflicts: 0,
                ..Counters::default()
            },
            flags: vec![],
            conflicts: vec![],
            failures: vec![],
            not_opened: vec![],
            top_duplicates: vec![("ab".repeat(32), 4, 2_000)],
            started_ms: 0,
            finished_ms: 60_000,
            files_per_s: 2.0,
            bytes_per_s: 1_000.0,
            continues: None,
            too_large: vec![],
            budget_spent: false,
            timings: None,
            scan: None,
            error: None,
        };
        let h = report_section(&r, 0);
        assert!(h.contains("Ended done") && h.contains("Top duplicates"));
        assert!(
            h.contains("abababababa") || h.contains("ababababab\u{2026}"),
            "{h}"
        );
        assert!(!h.contains("Conflicts"));
    }

    /// This space's run view shows where the time goes (plan.md T0), escaped; `pigeon status`
    /// says it in a line.
    #[test]
    fn a_run_s_time_by_effect_in_its_view_and_in_a_line() {
        let mut t = Timings {
            objects: 1_000,
            bytes_read: 2_000_000_000,
            bytes: 2_000_000_000,
            bytes_per_s: 2_500_000.0,
            objects_per_s: 1.28,
            ..Timings::default()
        };
        t.add("stage", 700_000, 2_000_000_000);
        t.add("head", 60_000, 0);
        t.add("head", 40_000, 0);
        t.add("<script>", 1, 0);
        let mut h = head("running", None);
        h.timings = Some(&t);
        let r = row(h, Some(&status_file(RunState::Running)), None);
        let html = run_section(&r, None, 0);
        assert!(html.contains("Where the time goes"), "{html}");
        assert!(
            html.contains("2.0 GB read, 2.5 MB/s, 1.3 objects/s"),
            "{html}"
        );
        assert!(
            html.contains(
                "<code>head</code></td><td>2</td><td>1 min</td><td>12%</td><td>50.0 s</td><td>0 B</td>"
            ),
            "{html}"
        );
        assert!(html.contains("&lt;script&gt;") && !html.contains("<script>"));
        assert_eq!(
            timings_text(&t),
            "2.0 GB read, 2.5 MB/s, 1.3 objects/s; stage 1 in 11 min (87%), head 2 in 1 min (12%), \
             <script> 1 in 1 ms (0%)"
        );
        // Nothing measured yet: the pace alone.
        assert_eq!(
            timings_text(&Timings::default()),
            "0 B read, 0 B/s, 0.0 objects/s"
        );
        assert_eq!(
            (millis(850), millis(12_340), millis(780_000)),
            ("850 ms".into(), "12.3 s".into(), "13 min".into())
        );
    }

    /// A sharded run's figures are its shards' summed; its view lists them beneath, and a
    /// shard has no actions of its own (plan.md T4).
    #[test]
    fn a_sharded_run_sums_its_shards_and_lists_them() {
        let a = status_file(RunState::Running);
        let mut b = status_file(RunState::Stopped);
        b.last_error = None;
        b.eta_s = Some(900);
        let sum = sum_status("p", &[Some(a.clone()), Some(b.clone())]).unwrap();
        assert_eq!(sum.counters.listed, 80);
        assert_eq!(sum.counters.uploaded, 24);
        assert_eq!(sum.state, RunState::Running);
        assert_eq!(sum.eta_s, Some(900));
        assert!((sum.read_rate - 8_400_000.0).abs() < 1.0);
        b.state = RunState::Done;
        let mut c = b.clone();
        c.state = RunState::Stopped;
        assert_eq!(
            sum_status("p", &[Some(b.clone()), Some(c)]).unwrap().state,
            RunState::Stopped
        );
        assert_eq!(
            sum_status("p", &[Some(b.clone()), Some(b.clone())])
                .unwrap()
                .state,
            RunState::Done
        );
        // A shard with no file yet: still running.
        assert_eq!(
            sum_status("p", &[Some(b), None]).unwrap().state,
            RunState::Running
        );
        assert!(sum_status("p", &[None, None]).is_none());

        let mut h = head("stopped", None);
        h.shards = 2;
        let mut parent = row(h, Some(&sum), None);
        let mut s0 = head("stopped", None);
        s0.run = "p-s0";
        s0.parent = Some("p");
        let shard = row(s0.clone(), Some(&a), None);
        assert!(actions(&shard.head).is_empty());
        parent.shards = vec![shard];
        let html = run_section(&parent, None, 0);
        assert!(html.contains("<dt>Shards</dt><dd>2,"), "{html}");
        assert!(
            html.contains("<h3>Shards <span class=\"n\">1</span>"),
            "{html}"
        );
        assert!(html.contains("href=\"#hydrations/p-s0\""), "{html}");
        assert!(html.contains("data-run-restart"), "{html}");
        let html = run_section(&row(s0, Some(&a), None), None, 0);
        assert!(
            html.contains("Shard of") && !html.contains("data-run-"),
            "{html}"
        );
        let f = StartForm {
            shards: Some(4),
            ..StartForm::default()
        };
        assert!(start_form(&f).contains("name=\"shards\" type=\"number\" value=\"4\""));
        assert_eq!(
            serde_json::to_value(StartForm::default())
                .unwrap()
                .get("shards"),
            None
        );
        assert!(start_form(&f).contains("Shards (1 to 32, stepped together)"));
    }

    /// The space's imported buckets are offered as the source (plan.md S5), the selection's
    /// chosen; a trusted space's fixed form shows only the one chosen; none, no choice.
    #[test]
    fn the_start_form_offers_the_imported_buckets() {
        assert!(!start_form(&StartForm::default()).contains("name=\"imported\""));
        let f = StartForm {
            imported: "home-a-temp-b".into(),
            imported_choices: vec!["home-a-temp-a".into(), "home-a-temp-b".into()],
            ..StartForm::default()
        };
        let html = start_form(&f);
        assert!(html.contains("<select name=\"imported\">"), "{html}");
        assert!(html.contains("<option value=\"\">the S3 source below</option>"));
        assert!(html.contains(
            "<option value=\"home-a-temp-b\" selected>home-a-temp-b (imported, no key)</option>"
        ));
        assert!(html.contains("<option value=\"home-a-temp-a\">"));
        let fixed = source_fixed_fields(&f);
        assert!(!fixed.contains("home-a-temp-a") && fixed.contains("home-a-temp-b"));
        assert!(!fixed.contains("the S3 source below"));
        // Sent only when chosen; the choices never.
        let v = serde_json::to_value(&f).unwrap();
        assert_eq!(v["imported"], "home-a-temp-b");
        assert!(v.get("imported_choices").is_none());
        assert!(
            serde_json::to_value(StartForm::default())
                .unwrap()
                .get("imported")
                .is_none()
        );
    }

    /// A scan's figures in its view (with its prefixes) and in a line; a running run of the
    /// same source gets its time left from the latest done scan, one of another source none;
    /// idle time and an alarm's peaks are said with the timings (plan.md V0).
    #[test]
    fn a_scan_is_shown_and_gives_a_run_of_its_source_its_time_left() {
        let mut sc = Scan::default();
        for _ in 0..100 {
            sc.add("2024/a.jpg", "", 1_000, false);
        }
        sc.add("2025/big.mov", "", 100_000_000, true);
        let mut scan_head = head("done", None);
        scan_head.scanning = true;
        scan_head.scan = Some(&sc);
        let h = run_section(&row(scan_head.clone(), None, None), None, 0);
        assert!(
            h.contains("Scan") && h.contains("<code>2024/</code>"),
            "{h}"
        );
        assert!(h.contains("&middot; scan"));
        assert!(scan_text(&sc).starts_with("101 objects, 100.1 MB; 1 over 16 MiB"));
        let older = RunHead {
            queued_ms: 0,
            scan: None,
            ..scan_head.clone()
        };
        let other = RunHead {
            bucket: "photos-z",
            queued_ms: 9_999_999,
            ..scan_head.clone()
        };
        let kept = [older, scan_head.clone(), other];
        let mut t = Timings {
            objects: 50,
            objects_per_s: 5.0,
            ..Timings::default()
        };
        t.add("stage_large", 10_000, 50_000_000);
        let mut running = head("running", None);
        running.timings = Some(&t);
        let mut r = row(running.clone(), None, None);
        assert_eq!(r.eta_s, None);
        assert_eq!(scan_for(&running, &kept).map(|s| s.objects), Some(101));
        with_eta(&mut r, &kept);
        // 50 small at 5/s, 100 MB at 5 MB/s.
        assert_eq!(r.eta_s, Some(10 + 20));
        assert!(pace(&r).contains("30 s left"));
        let mut lone = row(running.clone(), None, None);
        with_eta(&mut lone, &kept[2..]);
        assert_eq!(lone.eta_s, None, "no scan of its source, no guess");
        let t = Timings {
            wall_ms: 3_600_000,
            idle_ms: 900_000,
            peak_bytes: 64 << 20,
            subrequests: 790,
            ..Timings::default()
        };
        let line = timings_text(&t);
        assert!(line.contains("idle 15 min of 1 h 0 min (25%)"), "{line}");
        assert!(line.contains("67.1 MB and made 790 subrequests"), "{line}");
        assert!(timings_section(&t).contains("idle 15 min"));
        // Failed tries, by effect and problem code (plan.md V0).
        let mut t = Timings::default();
        t.add("stage", 10, 10);
        assert_eq!(retries_text(&t), None);
        t.failure("stage", ["buckets.s3.answer"], true, 2_000);
        t.failure("stage", ["buckets.s3.answer"], true, 2_000);
        t.failure("put", ["host.unavailable"], false, 0);
        let r = retries_text(&t).expect("said");
        assert_eq!(
            r,
            "retries: stage 2 (buckets.s3.answer 2, host.unavailable 1); failed: put 1; \
             paused 4.0 s in retries"
        );
        assert!(timings_text(&t).ends_with(&r));
        assert!(timings_section(&t).contains("retries: stage 2"));
        // Throttles, apart from the retries, with the pace the run keeps now.
        let mut t = Timings::default();
        t.throttle(["buckets.s3.slow_down"], 90_000);
        t.pace_ms = 500;
        assert_eq!(
            retries_text(&t).expect("said"),
            "retries: none (buckets.s3.slow_down 1); throttled 1 times, waited 1 min, \
             now 500 ms between objects"
        );
    }

    /// The large-object read rate (0.13.3): shown with a run's timings, and the start form
    /// suggests the `skip_over` whose objects it reads in ten minutes, from the newest run
    /// that staged one.
    #[test]
    fn the_start_form_suggests_a_skip_over_from_the_large_object_read_rate() {
        let mut t = Timings::default();
        assert_eq!(large_read_rate(&t), None);
        // 200 MiB in 100 s: 2 MiB a second, so 1200 MiB in ten minutes.
        t.add("stage_large", 100_000, 200 << 20);
        t.add("stage", 5, 1_000);
        let rate = large_read_rate(&t).expect("a rate");
        assert_eq!(suggested_skip_over_mib(rate), 1200);
        assert_eq!(suggested_skip_over_mib(10.0), 1, "at least 1 MiB");
        assert!(timings_section(&t).contains("Large objects read at 2.1 MB/s each."));
        let f = StartForm::default();
        assert!(!start_form(&f).contains("run-skip-guide"));
        let mut h = head("done", None);
        h.timings = Some(&t);
        let html = runs_section(
            &Paged {
                items: vec![row(h, None, None)],
                page: 0,
                total: 1,
                size: RUNS_PAGE,
            },
            Some(&f),
            true,
            0,
        );
        assert!(
            html.contains("last read at 2.1 MB/s") && html.contains("Skip objects over 1200 MiB"),
            "{html}"
        );
        assert!(
            html.contains("name=\"skip_over_mib\" type=\"number\" value=\"\" placeholder=\"1200\""),
            "{html}"
        );
        // A value given is left as it is.
        let given = StartForm {
            skip_over_mib: Some(64),
            ..StartForm::default()
        };
        let html = start_form_with(&given, Some(rate));
        assert!(html.contains("value=\"64\" autocomplete") && !html.contains("placeholder"));
    }

    #[test]
    fn sizes_and_times_in_words() {
        assert_eq!(bytes(999), "999 B");
        assert_eq!(bytes(1_500), "1.5 KB");
        assert_eq!(bytes(2_300_000_000), "2.3 GB");
        assert_eq!(duration(45), "45 s");
        assert_eq!(duration(720), "12 min");
        assert_eq!(duration(3 * 3600 + 300), "3 h 5 min");
    }
}
