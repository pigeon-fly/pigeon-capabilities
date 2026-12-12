//! A space's runs across federation (plan.md F3): what an approver's console reads of a
//! space's imports, and what it may ask of them.
//!
//! **The read** (`web.console.imports`, [`SharedRuns`]): a page of the space's most recent
//! runs, each with only its id, state, timestamps, counters, rate, time left and the number
//! of its conflicts and failures (plan.md F3, settled), and where its time goes by effect, as
//! counts and effect names only (plan.md T0, `SharedRun::timings`). No source (account, bucket, prefix),
//! key, manifest line, conflict listing or error text crosses: a run's error line can name a
//! key, so the read says only whether it has one ([`SharedRun::error`]). It is read where the
//! approver's `[[accept]]` names it and the space's `[[share]]` shares it, never by default.
//!
//! **The calls** ([`RunCall`]), each from the approver's console, signed in, as a
//! refusal-shaped `identity.oauth::approval` assertion (`approve` and `passkey` false) posted
//! to its own path on the space ([`RunCall::path`]), which checks it against its `[[trust]]`
//! rows, takes its `jti` once, and requires its issuer to be one of its `approvers` and the
//! read to be shared with them:
//!
//! - **Stop** and **Abandon** only narrow, so a session is enough (design.md, open question
//!   25): `approval` is the run's id and `digest` [`run_digest`], which names the call, the
//!   space and the run.
//! - **Restart** proposes a run continuing a stopped one from its checkpoint, and **Start**
//!   proposes the start form's job: each is filed there as a `buckets.hydrate.start` proposal by
//!   that approver, approved afterwards with their passkey (plan.md F1). A proposal is not an
//!   approval, so a session is enough to ask for one. Restart's digest is [`run_digest`];
//!   Start's is [`form_digest`] (its `approval` the call's word), over the form it carries.
//! - **Check** asks the space what `buckets.hydrate`'s `check` answers for the form's job
//!   before it is proposed; it changes nothing.
//!
//! Each kind is in its digest, so an assertion for one is never taken at another's path.
//!
//! **The selection** (plan.md I0, settled by the owner 2026-12-11): the read also answers the
//! space's `buckets.hydrate` selection without its keys ([`SharedSelection`]): the pin, the
//! source's account, endpoint, region, bucket and prefix, and the bucket it imports into. So
//! the approver's start form is filled from it ([`StartForm::from_shared`]) rather than typed.
//! Never a key's option (`key_id`, `secret`: their `${…}` names' values are not held here at
//! all), never a value that names a `${…}`, and still never a run's paths or error text.
//!
//! **The approver's view** (plan.md I1): each trusted space that shares its imports is a tab
//! of the console's Hydrations view ([`tabs`], [`peer_tab`], one run at [`peer_run`]): its
//! selection read only (it is changed in that space's record, `.pigeon/space.toml`, by a
//! proposal), its runs, its keys and the start form.

use pigeon_kit::Digest;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use pigeon_content_manifest::{Scan, Timings};
use pigeon_spaces::record::Selection;

use super::super::federation::{IMPORTS, PeerRead};
use super::super::{esc, time};
use super::{RunRow, StartForm, bytes, duration, may_continue, may_halt, may_stop, moving};

/// How many runs the shared read lists: the most recently kept, newest first, as the space's
/// own first page of runs.
pub const SHARED_RUNS: usize = super::RUNS_PAGE;

/// What an approver may ask of a space's runs across federation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunCall {
    Stop,
    Abandon,
    Restart,
    Check,
    Start,
    /// Stop now (0.13.2): a stopping run ends without the objects in hand.
    Halt,
}

impl RunCall {
    pub const ALL: [RunCall; 6] = [
        RunCall::Stop,
        RunCall::Abandon,
        RunCall::Restart,
        RunCall::Check,
        RunCall::Start,
        RunCall::Halt,
    ];

    pub fn word(self) -> &'static str {
        match self {
            RunCall::Stop => "stop",
            RunCall::Abandon => "abandon",
            RunCall::Restart => "restart",
            RunCall::Check => "check",
            RunCall::Start => "start",
            RunCall::Halt => "halt",
        }
    }

    /// Where the space takes it: `/_pigeon/federation/run/<word>`.
    pub fn path(self) -> &'static str {
        match self {
            RunCall::Stop => FEDERATION_RUN_STOP,
            RunCall::Abandon => FEDERATION_RUN_ABANDON,
            RunCall::Restart => FEDERATION_RUN_RESTART,
            RunCall::Check => FEDERATION_RUN_CHECK,
            RunCall::Start => FEDERATION_RUN_START,
            RunCall::Halt => FEDERATION_RUN_HALT,
        }
    }

    /// Where the approver's page asks for it: `/_pigeon/console/remote/run/<word>`.
    pub fn remote_path(self) -> &'static str {
        match self {
            RunCall::Stop => REMOTE_RUN_STOP,
            RunCall::Abandon => REMOTE_RUN_ABANDON,
            RunCall::Restart => REMOTE_RUN_RESTART,
            RunCall::Check => REMOTE_RUN_CHECK,
            RunCall::Start => REMOTE_RUN_START,
            RunCall::Halt => REMOTE_RUN_HALT,
        }
    }

    /// The call a space's path takes, if any.
    pub fn at(path: &str) -> Option<RunCall> {
        RunCall::ALL.into_iter().find(|c| c.path() == path)
    }

    /// The call an approver's page path asks for, if any.
    pub fn remote_at(path: &str) -> Option<RunCall> {
        RunCall::ALL.into_iter().find(|c| c.remote_path() == path)
    }

    /// Whether it names a run (Stop, Abandon, Restart, Stop now) rather than carrying a form.
    pub fn names_run(self) -> bool {
        matches!(
            self,
            RunCall::Stop | RunCall::Abandon | RunCall::Restart | RunCall::Halt
        )
    }
}

/// Where an approver on another platform stops a run here: [`RunAssertion`].
pub const FEDERATION_RUN_STOP: &str = "/_pigeon/federation/run/stop";
/// Where an approver abandons a stopped or idle run here.
pub const FEDERATION_RUN_ABANDON: &str = "/_pigeon/federation/run/abandon";
/// Where an approver proposes a run continuing a stopped or idle one here.
pub const FEDERATION_RUN_RESTART: &str = "/_pigeon/federation/run/restart";
/// Where an approver asks what `check` answers for a start form's job here.
pub const FEDERATION_RUN_CHECK: &str = "/_pigeon/federation/run/check";
/// Where an approver proposes a start form's job here.
pub const FEDERATION_RUN_START: &str = "/_pigeon/federation/run/start";
/// Where an approver stops a stopping run here now (0.13.2).
pub const FEDERATION_RUN_HALT: &str = "/_pigeon/federation/run/halt";

/// The owner's console, asking a trusted space to stop one of its runs: [`RemoteRun`].
pub const REMOTE_RUN_STOP: &str = "/_pigeon/console/remote/run/stop";
/// … to stop a stopping one now: [`RemoteRun`] (0.13.2).
pub const REMOTE_RUN_HALT: &str = "/_pigeon/console/remote/run/halt";
/// … to abandon one: [`RemoteRun`].
pub const REMOTE_RUN_ABANDON: &str = "/_pigeon/console/remote/run/abandon";
/// … to propose one continuing from its checkpoint: [`RemoteRun`].
pub const REMOTE_RUN_RESTART: &str = "/_pigeon/console/remote/run/restart";
/// … what `check` answers for a start form: [`RemoteStart`].
pub const REMOTE_RUN_CHECK: &str = "/_pigeon/console/remote/run/check";
/// … to propose a start form's job: [`RemoteStart`].
pub const REMOTE_RUN_START: &str = "/_pigeon/console/remote/run/start";

/// The `digest` of a call that names run `run` in `space` (Stop, Abandon, Restart).
pub fn run_digest(call: RunCall, space: &str, run: &str) -> String {
    Digest::of(
        "web.console.run",
        &json!({"kind": call.word(), "space": space, "run": run}),
    )
    .to_string()
}

/// The `digest` of a call that carries a start form for `space` (Check, Start).
pub fn form_digest(call: RunCall, space: &str, form: &StartForm) -> String {
    Digest::of(
        "web.console.run",
        &json!({"kind": call.word(), "space": space, "form": form}),
    )
    .to_string()
}

/// A run's counters as they are shared: how many objects and bytes were listed, how many
/// objects are new (uploaded, or for a dry run would be), unchanged, duplicates, conflicts,
/// failed and skipped.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedCounters {
    pub objects: u64,
    pub bytes: u64,
    pub new: u64,
    pub unchanged: u64,
    pub duplicates: u64,
    pub conflicts: u64,
    pub failed: u64,
    pub skipped: u64,
}

/// A run as another platform's console reads it (`imports`): never its source, a key or an
/// error's text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedRun {
    pub run: String,
    /// As the space keeps it (`queued`, `running`, `stopping`, `stopped`, `done`, `failed`,
    /// `idle`, `abandoned`).
    pub status: String,
    /// When it was approved and queued.
    pub created_ms: i64,
    #[serde(default)]
    pub started_ms: Option<i64>,
    #[serde(default)]
    pub updated_ms: Option<i64>,
    /// When it ended, once it has (its last update then).
    #[serde(default)]
    pub ended_ms: Option<i64>,
    #[serde(default)]
    pub counters: Option<SharedCounters>,
    /// Bytes read a second and seconds left, while it moves and where known.
    #[serde(default)]
    pub read_rate: Option<f64>,
    #[serde(default)]
    pub eta_s: Option<u64>,
    /// How many of its objects conflicted and failed.
    pub conflicts: u64,
    pub failures: u64,
    /// Whether it has an error line: read on the space itself, never shared (it can name a key).
    #[serde(default)]
    pub error: bool,
    /// Where its time goes (plan.md T0): each effect by name (`content.manifest::TIMED`'s only)
    /// with how many, how long and how many bytes, and its pace; only counts. None from a
    /// space before web.console 0.8.0, or before anything was measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timings: Option<Timings>,
    /// A sharded run's shards (plan.md T4), each shared as a run is (counts only); the run's
    /// own figures are theirs summed. Left out for a run of one shard, so a console before
    /// web.console 0.9.0 still reads a space that has no sharded run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shards: Vec<SharedRun>,
    /// A scan's figures (plan.md V0): its count, bytes and sizes, never its top-level prefixes
    /// (they are paths: `content.manifest::Scan::shared`). Left out for a run that is not a
    /// scan, so a console before web.console 0.9.1 still reads a space that has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan: Option<Scan>,
}

/// The `imports` read's answer: [`SHARED_RUNS`] of the most recent runs and how many are kept
/// (the space's own view reads at most [`super::RUNS_SHOWN`]), and the space's selection.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedRuns {
    pub runs: Vec<SharedRun>,
    pub total: usize,
    /// The space's `buckets.hydrate` selection without its keys; none when it selects none.
    /// A space before web.console 0.8.0 answers none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<SharedSelection>,
}

/// A space's `buckets.hydrate` selection as an approver's console reads it (plan.md I0): what
/// the start form is filled from. Never a key: only the options named here cross, and none
/// that names a `${…}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedSelection {
    /// The requirement its version is held to (`^0.5`); none for the newest offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    /// The source's storage account, as `backblaze:home-b`.
    #[serde(default)]
    pub account: String,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub prefix: String,
    /// The space's bucket the runs import into (its settings' content bucket); none when the
    /// settings name none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub into: Option<String>,
}

/// The options of a selection that cross ([`SharedSelection`]), by their names there.
pub const SHARED_OPTIONS: [&str; 5] = ["source", "endpoint", "region", "bucket", "prefix"];

/// `selection` as it is shared, importing `into` the space's content bucket: its pin and the
/// options [`SHARED_OPTIONS`] names, each a plain string; one that is not, or that names a
/// `${…}`, is shared empty.
pub fn shared_selection(selection: &Selection, into: Option<&str>) -> SharedSelection {
    let s = |k: &str| {
        selection
            .options
            .get(k)
            .and_then(Value::as_str)
            .filter(|v| !v.contains("${"))
            .unwrap_or("")
            .to_owned()
    };
    SharedSelection {
        pin: selection.pin.clone(),
        account: s("source"),
        endpoint: s("endpoint"),
        region: s("region"),
        bucket: s("bucket"),
        prefix: s("prefix"),
        into: into.map(str::to_owned),
    }
}

impl StartForm {
    /// The form filled from a shared selection, for 60 minutes: the source as the space
    /// selects it, its prefix to start from.
    pub fn from_shared(s: &SharedSelection) -> StartForm {
        StartForm {
            account: s.account.clone(),
            endpoint: s.endpoint.clone(),
            region: s.region.clone(),
            bucket: s.bucket.clone(),
            prefix: s.prefix.clone(),
            max_minutes: Some(60),
            ..StartForm::default()
        }
    }
}

/// Whether a run kept with `status` has ended.
pub fn ended(status: &str) -> bool {
    matches!(status, "done" | "failed" | "stopped" | "abandoned")
}

/// A run's row as it is shared: [`SharedRun`].
pub fn shared_run(r: &RunRow<'_>) -> SharedRun {
    let h = &r.head;
    let counters = r.counters.as_ref().map(|c| SharedCounters {
        objects: c.listed,
        bytes: c.listed_bytes,
        new: c.uploaded.saturating_add(c.would_upload),
        unchanged: c.unchanged,
        duplicates: c.duplicates,
        conflicts: c.conflicts,
        failed: c.failed,
        skipped: c.skipped,
    });
    SharedRun {
        run: h.run.to_owned(),
        status: h.status.to_owned(),
        created_ms: h.queued_ms,
        started_ms: r.started_ms,
        updated_ms: r.updated_ms,
        ended_ms: r.updated_ms.filter(|_| ended(h.status)),
        conflicts: counters.as_ref().map_or(0, |c| c.conflicts),
        failures: counters.as_ref().map_or(0, |c| c.failed),
        counters,
        read_rate: r.read_rate,
        eta_s: r.eta_s,
        error: r.error.is_some(),
        timings: r.timings.as_ref().map(Timings::shared),
        shards: r.shards.iter().map(shared_run).collect(),
        scan: h.scan.map(Scan::shared),
    }
}

/// The `imports` read: `rows` (newest first, at most [`SHARED_RUNS`]) of `total` kept, and
/// the space's selection ([`shared_selection`]).
pub fn shared_runs(
    rows: &[RunRow<'_>],
    total: usize,
    selection: Option<SharedSelection>,
) -> SharedRuns {
    SharedRuns {
        runs: rows.iter().take(SHARED_RUNS).map(shared_run).collect(),
        total,
        selection,
    }
}

/// A run on another platform, as the owner asks something of it here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteRun {
    pub platform: String,
    pub space: String,
    pub run: String,
}

/// A start form for a space on another platform, as the owner checks or proposes it here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteStart {
    pub platform: String,
    pub space: String,
    pub form: StartForm,
}

/// What the space's run paths are sent: the assertion, and for Check and Start the form its
/// digest names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunAssertion {
    pub assertion: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<StartForm>,
}

/// `check`'s answer as it crosses back: what it picks up and when it stops. Where listing
/// starts (a key, for a run continuing another) stays there.
pub fn shared_check(answer: &Value) -> Value {
    let mut v = answer.clone();
    if let Some(o) = v.as_object_mut() {
        o.remove("start_after");
    }
    v
}

fn counters_text(c: &SharedCounters) -> String {
    [
        ("objects", format!("{} ({})", c.objects, bytes(c.bytes))),
        ("new", c.new.to_string()),
        ("unchanged", c.unchanged.to_string()),
        ("duplicates", c.duplicates.to_string()),
        ("conflicts", c.conflicts.to_string()),
        ("failed", c.failed.to_string()),
        ("skipped", c.skipped.to_string()),
    ]
    .iter()
    .map(|(k, v)| format!("<span>{} <b>{}</b></span>", esc(k), esc(v)))
    .collect::<Vec<_>>()
    .join(" ")
}

/// Whether a trusted space is a tab of the Hydrations view (plan.md I1): this console reads its
/// imports, and it has something to import (a selection) or runs kept; or the read did not
/// answer, and the tab says why. A space that selects nothing and ran nothing has none.
pub fn has_tab(p: &PeerRead) -> bool {
    p.tools.iter().any(|t| t == IMPORTS)
        && p.imports
            .as_ref()
            .is_none_or(|s| s.selection.is_some() || !s.runs.is_empty())
}

/// The Hydrations view's tabs: **This space** (`#hydrations`) when it selects `buckets.hydrate`
/// (`this`), and each trusted space with a tab ([`has_tab`], `#hydrations/@<space>`). None when
/// there would be fewer than two. The script marks the one shown (`aria-current`).
pub fn tabs(this: bool, peers: &[PeerRead]) -> String {
    let theirs: Vec<&PeerRead> = peers.iter().filter(|p| has_tab(p)).collect();
    if theirs.len() + usize::from(this) < 2 {
        return String::new();
    }
    let mut h = String::from("<nav class=\"views tabs\" aria-label=\"Hydrations of\">");
    if this {
        h.push_str("<a href=\"#hydrations\" data-tab=\"\" aria-current=\"false\">This space</a>");
    }
    for p in theirs {
        h.push_str(&format!(
            "<a href=\"#hydrations/@{s}\" data-tab=\"{s}\" aria-current=\"false\">{s}</a>",
            s = esc(&p.space)
        ));
    }
    h.push_str("</nav>\n");
    h
}

/// The `data-` attributes naming a trusted space, as the script's remote calls read them.
fn peer_data(p: &PeerRead) -> String {
    format!(
        "data-platform=\"{}\" data-space=\"{}\"",
        esc(&p.platform),
        esc(&p.space)
    )
}

/// What may be asked of a shared run in its state: Stop; Stop now while it stops; or Restart
/// and Abandon.
fn run_acts(data: &str, r: &SharedRun) -> String {
    let run = esc(&r.run);
    if may_stop(&r.status) {
        format!(
            "<button type=\"button\" class=\"btn\" data-remote-run-stop {data} data-run=\"{run}\">Stop</button>"
        )
    } else if may_halt(&r.status) {
        format!(
            "<button type=\"button\" class=\"btn\" data-remote-run-halt {data} data-run=\"{run}\" title=\"Ends it without the objects in hand: a restart asks them again\">Stop now</button>"
        )
    } else if may_continue(&r.status) {
        format!(
            "<button type=\"button\" class=\"btn btn-primary\" data-remote-run-restart {data} data-run=\"{run}\">Restart</button> \
             <button type=\"button\" class=\"btn btn-quiet\" data-remote-run-abandon {data} data-run=\"{run}\">Abandon</button>"
        )
    } else {
        String::new()
    }
}

/// Its rate and time left while it moves, where known.
fn run_pace(r: &SharedRun) -> Vec<String> {
    let mut pace = Vec::new();
    if moving(&r.status) {
        if let Some(rate) = r.read_rate {
            pace.push(format!("{}/s", bytes(rate as u64)));
        }
        if let Some(eta) = r.eta_s {
            pace.push(format!("{} left", duration(eta)));
        }
    }
    pace
}

/// A trusted space's selection, read only: where it is changed, and what it imports into.
fn selection_section(p: &PeerRead, s: Option<&SharedSelection>) -> String {
    let mut h = format!(
        "<section class=\"card peer-selection\"><p class=\"label\">Hydrations on {}</p><h2><code>{}</code></h2>",
        esc(&p.platform),
        esc(&p.space)
    );
    for e in &p.errors {
        h.push_str(&format!("<p class=\"error\">{}</p>", esc(e)));
    }
    match (&p.imports, s) {
        (None, _) => h.push_str("<p class=\"meta\">Its hydrations were not read.</p>"),
        (Some(_), None) => h.push_str(
            "<p class=\"meta\">It selects no hydration (<code>buckets.hydrate</code>): its runs are \
             listed, and none can start.</p>",
        ),
        (Some(_), Some(s)) => {
            let or_none = |v: &str| {
                if v.is_empty() {
                    "<span class=\"meta\">none</span>".to_owned()
                } else {
                    format!("<code>{}</code>", esc(v))
                }
            };
            h.push_str(&format!(
                "<dl><dt>Selects</dt><dd><code>buckets.hydrate</code> {pin}</dd>\
                 <dt>Source account</dt><dd>{account}</dd><dt>Endpoint</dt><dd>{endpoint}</dd>\
                 <dt>Region</dt><dd>{region}</dd><dt>Bucket</dt><dd>{bucket}</dd>\
                 <dt>Prefix</dt><dd>{prefix}</dd><dt>Hydrates into</dt><dd>{into}</dd></dl>\
                 <p class=\"meta\">Read only: the selection is changed in that space's record, \
                 <code>.pigeon/space.toml</code>, by a proposal, never here. Its keys are named \
                 there and never shared.</p>",
                pin = or_none(s.pin.as_deref().unwrap_or("")),
                account = or_none(&s.account),
                endpoint = or_none(&s.endpoint),
                region = or_none(&s.region),
                bucket = or_none(&s.bucket),
                prefix = or_none(&s.prefix),
                into = or_none(s.into.as_deref().unwrap_or("")),
            ));
        }
    }
    h.push_str("</section>\n");
    h
}

/// A trusted space's runs: each run's state, counts and conflicts counted, linked to its own
/// view, with Stop where [`may_stop`] and Restart and Abandon where [`may_continue`] (signed
/// in; a restart is proposed there, then approved with the passkey).
fn runs_list(p: &PeerRead, s: &SharedRuns) -> String {
    let data = peer_data(p);
    let mut h = String::from(
        "<section class=\"card peer-imports\"><p class=\"label\">Hydrations</p><h2>Runs</h2>",
    );
    if s.runs.is_empty() {
        h.push_str("<p class=\"empty\">No hydration has run there.</p>");
    } else {
        h.push_str(&format!(
            "<p class=\"meta\">The latest {} of {} runs: their state and counts, no path or \
             error text.</p><ul>",
            s.runs.len(),
            s.total
        ));
        for r in &s.runs {
            let when = match (r.ended_ms, r.started_ms) {
                (Some(at), _) => format!("ended {}", time(at)),
                (None, Some(at)) => format!("started {}", time(at)),
                (None, None) => format!("queued {}", time(r.created_ms)),
            };
            let pace = run_pace(r);
            let acts = run_acts(&data, r);
            h.push_str(&format!(
                "<li data-run=\"{run}\"><a href=\"#hydrations/@{space}/{run}\"><code>{run}</code></a> \
                 <span class=\"tag run-{status}\">{status}</span> \
                 <span class=\"meta\">{when}{pace}; {conflicts} conflict(s), {failures} failure(s){error}{shards}</span>{acts}\
                 <div class=\"counters meta\">{counters}</div></li>",
                run = esc(&r.run),
                space = esc(&p.space),
                status = esc(&r.status),
                when = esc(&when),
                pace = if pace.is_empty() {
                    String::new()
                } else {
                    esc(&format!(", {}", pace.join(", ")))
                },
                conflicts = r.conflicts,
                failures = r.failures,
                error = if r.error { "; it has an error line" } else { "" },
                shards = if r.shards.is_empty() {
                    String::new()
                } else {
                    format!("; {} shards", r.shards.len())
                },
                acts = if acts.is_empty() {
                    String::new()
                } else {
                    format!(" {acts}")
                },
                counters = r.counters.as_ref().map(counters_text).unwrap_or_default(),
            ));
        }
        h.push_str("</ul>");
    }
    h.push_str("</section>\n");
    h
}

/// The start form for a trusted space, filled from its selection: the source read only (the
/// selection's), the prefix, dry run, minutes, limits and why editable. Check asks that space
/// what the job picks up; Propose files it there, for the passkey here.
fn start_section(p: &PeerRead, s: &SharedSelection) -> String {
    format!(
        "<section class=\"card peer-run-start\" {data}><p class=\"label\">Start</p>\
         <h2>Import from <code>{source}</code></h2>\
         <p class=\"meta\">The source is the selection's. Its key is that space's Worker secret, \
         never entered here. Check asks that space what the job picks up; Propose files it there, \
         and it waits for your passkey under Waiting for you.</p><div class=\"fields\">{fields}</div>\
         <p class=\"row\"><button type=\"button\" class=\"btn\" data-remote-run-check>Check</button> \
         <button type=\"button\" class=\"btn btn-primary\" data-remote-run-start disabled>Propose</button></p>\
         <div data-remote-run-checked aria-live=\"polite\"></div></section>\n",
        data = peer_data(p),
        source = esc(&format!("{}:{}", s.account, s.bucket)),
        fields = super::source_fixed_fields(&StartForm::from_shared(s)),
    )
}

/// A trusted space's tab of the Hydrations view (`#hydrations/@<space>`, plan.md I1): its selection
/// read only, its runs, its keys (set or not, by whom; a hash waiting, with Approve with
/// passkey: `secrets::peer_secrets`), and, when it selects `buckets.hydrate`, the start form
/// filled from the selection. The space there decides whether this one may do any of it.
pub fn peer_tab(p: &PeerRead) -> String {
    let selection = p.imports.as_ref().and_then(|s| s.selection.as_ref());
    let mut h = selection_section(p, selection);
    if let Some(s) = &p.imports {
        h.push_str(&runs_list(p, s));
    }
    let keys = super::super::secrets::peer_secrets(p);
    if !keys.is_empty() {
        h.push_str(&format!(
            "<section class=\"card\"><p class=\"label\">Keys</p>{keys}</section>\n"
        ));
    }
    if let Some(s) = selection {
        h.push_str(&start_section(p, s));
    }
    h
}

/// One of a trusted space's runs (`#hydrations/@<space>/<run>`): what the read shares of it, in
/// full, and what may be asked of it. None when it is not among the runs shared.
pub fn peer_run(p: &PeerRead, run: &str) -> Option<String> {
    let r = p.imports.as_ref()?.runs.iter().find(|r| r.run == run)?;
    let data = peer_data(p);
    let mut h = format!(
        "<p><a href=\"#hydrations/@{space}\">&larr; {space}</a></p><section class=\"card\">\
         <p class=\"label\">Run on {platform}</p><div class=\"title-row\"><h2><code>{run}</code></h2>\
         <span class=\"tag run-{status}\">{status}</span></div><dl><dt>Queued</dt><dd>{queued}</dd>",
        space = esc(&p.space),
        platform = esc(&p.platform),
        run = esc(&r.run),
        status = esc(&r.status),
        queued = esc(&time(r.created_ms)),
    );
    for (k, v) in [
        ("Started", r.started_ms),
        ("Updated", r.updated_ms),
        ("Ended", r.ended_ms),
    ] {
        if let Some(at) = v {
            h.push_str(&format!("<dt>{k}</dt><dd>{}</dd>", esc(&time(at))));
        }
    }
    let pace = run_pace(r);
    if !pace.is_empty() {
        h.push_str(&format!("<dt>Rate</dt><dd>{}</dd>", esc(&pace.join(", "))));
    }
    if let Some(c) = &r.counters {
        for (k, v) in [
            ("Objects", format!("{} ({})", c.objects, bytes(c.bytes))),
            ("New", c.new.to_string()),
            ("Unchanged", c.unchanged.to_string()),
            ("Duplicates", c.duplicates.to_string()),
            ("Skipped", c.skipped.to_string()),
        ] {
            h.push_str(&format!("<dt>{k}</dt><dd>{}</dd>", esc(&v)));
        }
    }
    h.push_str(&format!(
        "<dt>Conflicts</dt><dd>{}</dd><dt>Failures</dt><dd>{}</dd></dl>",
        r.conflicts, r.failures
    ));
    if r.error {
        h.push_str("<p class=\"meta\">It has an error line, read on that space only.</p>");
    }
    if let Some(s) = &r.scan {
        h.push_str(&super::scan_section(s, false));
    }
    if let Some(t) = &r.timings {
        h.push_str(&super::timings_section(t));
    }
    if !r.shards.is_empty() {
        h.push_str(&format!(
            "<h3>Shards <span class=\"n\">{}</span></h3><p class=\"meta\">Stepped together; \
             stopped, restarted and abandoned with this run.</p><ul>",
            r.shards.len()
        ));
        for s in &r.shards {
            h.push_str(&format!(
                "<li><code>{run}</code> <span class=\"tag run-{status}\">{status}</span> \
                 <span class=\"meta\">{conflicts} conflict(s), {failures} failure(s)</span>\
                 <div class=\"counters meta\">{counters}</div></li>",
                run = esc(&s.run),
                status = esc(&s.status),
                conflicts = s.conflicts,
                failures = s.failures,
                counters = s.counters.as_ref().map(counters_text).unwrap_or_default(),
            ));
        }
        h.push_str("</ul>");
    }
    let acts = run_acts(&data, r);
    if !acts.is_empty() {
        h.push_str(&format!("<p class=\"row\">{acts}</p>"));
    }
    h.push_str(
        "<p class=\"meta\">Only its state and counts are shared: its paths, conflicts and \
         report stay on that space.</p></section>\n",
    );
    Some(h)
}

#[cfg(test)]
mod tests {
    use super::super::{RunHead, row};
    use super::*;
    use pigeon_content_manifest::{Counters, RunState, Status as RunFile};

    fn head(status: &str) -> RunHead<'_> {
        RunHead {
            run: "r1",
            status,
            account: "backblaze:home-b",
            bucket: "photos-b",
            prefix: "private/2024/",
            dry_run: false,
            queued_ms: 1_000,
            approved_by: "owner@home-a.example.test",
            updated_ms: Some(5_000),
            stop_asked_ms: None,
            progress: None,
            timings: None,
            error: Some("private/2024/a.jpg did not read"),
            continues: None,
            shards: 1,
            parent: None,
            scanning: false,
            scan: None,
        }
    }

    fn file() -> RunFile {
        RunFile {
            run: "r1".into(),
            state: RunState::Running,
            dry_run: false,
            counters: Counters {
                listed: 10,
                listed_bytes: 10_000,
                uploaded: 4,
                unchanged: 3,
                duplicates: 1,
                conflicts: 1,
                failed: 1,
                skipped: 0,
                ..Counters::default()
            },
            started_ms: 2_000,
            updated_ms: 6_000,
            read_rate: 1_500.0,
            eta_s: Some(30),
            last_error: Some("private/2024/b.jpg conflicted".into()),
            timings: None,
            activity: None,
            log: vec!["listing private/2024/".into()],
        }
    }

    /// A scan's figures cross as counts (plan.md V0): its sizes, never its top-level prefixes,
    /// which are paths; a run that is not a scan sends none.
    #[test]
    fn a_shared_scan_is_counts_without_its_prefixes() {
        let mut sc = Scan::default();
        sc.add("private/2024/a.jpg", "", 25_000, false);
        sc.add("private/2025/b.mov", "", 40 << 20, true);
        let mut h = head("done");
        h.scanning = true;
        h.scan = Some(&sc);
        let r = shared_run(&row(h, None, None));
        let shared = r.scan.as_ref().expect("the scan is shared");
        assert_eq!((shared.objects, shared.large.objects), (2, 1));
        assert!(shared.prefixes.is_empty());
        let text = serde_json::to_string(&r).unwrap();
        assert!(!text.contains("private"), "{text}");
        let mut p = peer();
        p.imports = Some(SharedRuns {
            runs: vec![r],
            total: 1,
            selection: None,
        });
        let html = peer_run(&p, "r1").expect("shown");
        assert!(
            html.contains("Scan") && html.contains("16–256 MiB"),
            "{html}"
        );
        assert!(!html.contains("private"));
        let plain = shared_run(&row(head("done"), None, None));
        assert!(!serde_json::to_string(&plain).unwrap().contains("scan"));
    }

    /// Where a run's time goes crosses as counts and effect names alone (plan.md T0): a name
    /// that is not an effect's stays on the space; a run without timings, or an answer from a
    /// space before them, reads as before.
    #[test]
    fn a_shared_run_s_timings_are_counts_and_effect_names_only() {
        let mut t = Timings {
            objects: 1_000,
            bytes_read: 2_000_000_000,
            bytes: 2_000_000_000,
            large_objects: 40,
            large_bytes: 1_100_000_000,
            objects_per_s: 1.3,
            bytes_per_s: 2_500_000.0,
            ..Timings::default()
        };
        t.add("list", 1_200, 300_000);
        t.add("stage", 700_000, 2_000_000_000);
        t.add("head", 60_000, 0);
        t.add("private/2024/a.jpg", 5, 0);
        let mut h = head("running");
        h.timings = Some(&t);
        let r = shared_run(&row(h, Some(&file()), None));
        let shared = r.timings.as_ref().expect("timings shared");
        assert_eq!(shared.effects.len(), 3);
        assert_eq!(shared.effects["stage"].ms, 700_000);
        assert_eq!((shared.objects, shared.large_objects), (1_000, 40));
        let text = serde_json::to_string(&r).unwrap();
        for never in ["private", "a.jpg", "did not read", "conflicted", "owner"] {
            assert!(!text.contains(never), "{never} in {text}");
        }
        // The run's view on the approver's console: its time split by effect.
        let back: SharedRun = serde_json::from_str(&text).unwrap();
        assert_eq!(back, r);
        let mut p = peer();
        p.imports = Some(SharedRuns {
            runs: vec![back],
            total: 1,
            selection: None,
        });
        let html = peer_run(&p, "r1").unwrap();
        assert!(html.contains("Where the time goes"), "{html}");
        assert!(
            html.contains(
                "2.0 GB read, 2.5 MB/s, 1.3 objects/s; 40 over 16 MiB (1.1 GB, 55% of bytes)"
            ),
            "{html}"
        );
        assert!(
            html.contains("<code>stage</code></td><td>1</td><td>11 min</td><td>92%</td>"),
            "{html}"
        );
        // Without timings, none is sent, and a run from an older space reads without them.
        let plain = shared_run(&row(head("running"), Some(&file()), None));
        assert_eq!(plain.timings, None);
        assert!(!serde_json::to_string(&plain).unwrap().contains("timings"));
        let old: SharedRun = serde_json::from_value(json!({
            "run": "r1", "status": "done", "created_ms": 0, "conflicts": 0, "failures": 0
        }))
        .unwrap();
        assert_eq!(old.timings, None);
        // The status file's timings are read when the kept run has none.
        let mut f = file();
        f.timings = Some(json!(t));
        let from_file = row(head("running"), Some(&f), None);
        assert_eq!(from_file.timings.as_ref().map(|t| t.objects), Some(1_000));
    }

    #[test]
    fn a_shared_run_has_its_state_and_counts_and_never_a_source_or_an_error_s_text() {
        let f = file();
        let running = shared_run(&row(head("running"), Some(&f), None));
        assert_eq!(running.status, "running");
        assert_eq!(
            (running.created_ms, running.started_ms, running.updated_ms),
            (1_000, Some(2_000), Some(6_000))
        );
        assert_eq!(running.ended_ms, None);
        let c = running.counters.as_ref().unwrap();
        assert_eq!((c.objects, c.bytes, c.new, c.unchanged), (10, 10_000, 4, 3));
        assert_eq!((running.conflicts, running.failures), (1, 1));
        assert_eq!(
            (running.read_rate, running.eta_s),
            (Some(1_500.0), Some(30))
        );
        assert!(running.error);
        let text = serde_json::to_string(&shared_runs(
            &[row(head("running"), Some(&f), None)],
            1,
            None,
        ))
        .unwrap();
        for never in [
            "private",
            "photos-b",
            "backblaze",
            "a.jpg",
            "b.jpg",
            "owner",
        ] {
            assert!(!text.contains(never), "{never} in {text}");
        }
        let stopped = shared_run(&row(head("stopped"), Some(&f), None));
        assert_eq!(stopped.ended_ms, Some(6_000));
        assert_eq!(stopped.read_rate, None, "a stopped run has no rate");
        let none = shared_run(&row(head("queued"), None, None));
        assert!(none.counters.is_none() && none.conflicts == 0);
    }

    /// A sharded run is shared with its shards beneath, counts only; a run of one shard
    /// carries no `shards`, so a console before 0.9.0 still reads it (plan.md T4).
    #[test]
    fn a_sharded_run_is_shared_with_its_shards_counts_only() {
        let one = shared_run(&row(head("running"), Some(&file()), None));
        let v = serde_json::to_value(&one).unwrap();
        assert!(v.get("shards").is_none(), "{v}");
        let mut h = head("running");
        h.shards = 2;
        let mut parent = row(h, Some(&file()), None);
        let mut s = head("running");
        s.run = "r1-s0";
        s.parent = Some("r1");
        parent.shards = vec![row(s, Some(&file()), None)];
        let shared = shared_run(&parent);
        assert_eq!(shared.shards.len(), 1);
        assert_eq!(shared.shards[0].run, "r1-s0");
        let text = serde_json::to_string(&shared).unwrap();
        assert!(!text.contains("private/2024"), "{text}");
        let back: SharedRun = serde_json::from_str(&text).unwrap();
        assert_eq!(back, shared);
    }

    #[test]
    fn each_call_binds_its_kind_space_and_run_or_form() {
        let stop = run_digest(RunCall::Stop, "home-b", "r1");
        assert_ne!(stop, run_digest(RunCall::Abandon, "home-b", "r1"));
        assert_ne!(stop, run_digest(RunCall::Restart, "home-b", "r1"));
        assert_ne!(stop, run_digest(RunCall::Stop, "home-c", "r1"));
        assert_ne!(stop, run_digest(RunCall::Stop, "home-b", "r2"));
        let f = StartForm {
            bucket: "photos-b".into(),
            ..StartForm::default()
        };
        let start = form_digest(RunCall::Start, "home-b", &f);
        assert_ne!(start, form_digest(RunCall::Check, "home-b", &f));
        let mut g = f.clone();
        g.dry_run = true;
        assert_ne!(start, form_digest(RunCall::Start, "home-b", &g));
        for c in RunCall::ALL {
            assert_eq!(RunCall::at(c.path()), Some(c));
            assert_eq!(RunCall::remote_at(c.remote_path()), Some(c));
            assert!(c.path().starts_with("/_pigeon/federation/run/"));
            // The page asks for each one the approver may: all but the bare path's own.
            assert!(
                super::super::super::SCRIPT.contains(c.remote_path()),
                "{c:?}"
            );
        }
        let checked = shared_check(&json!({"picks_up": false, "start_after": "private/x"}));
        assert_eq!(checked, json!({"picks_up": false}));
    }

    /// home-b's selection as its record writes it: the source, and its keys by `${…}` name;
    /// one option a key's value written in by mistake, and one endpoint named by a `${…}`.
    fn selection(endpoint: &str) -> Selection {
        let mut options = serde_json::Map::new();
        for (k, v) in [
            ("source", "backblaze:home-b"),
            ("endpoint", endpoint),
            ("region", "us-west-004"),
            ("bucket", "photos-b"),
            ("prefix", "private/2024/"),
            ("key_id", "${SOURCE_KEY_ID}"),
            ("secret", "${SOURCE_SECRET}"),
            ("password", "plain-key-value-0451"),
        ] {
            options.insert(k.into(), json!(v));
        }
        Selection {
            pin: Some("^0.5".into()),
            placement: None,
            options,
        }
    }

    #[test]
    fn the_selection_crosses_without_its_keys_and_a_run_still_without_its_paths() {
        let f = file();
        let sel = shared_selection(&selection("https://s3.example.test"), Some("home-b-data"));
        assert_eq!(
            sel,
            SharedSelection {
                pin: Some("^0.5".into()),
                account: "backblaze:home-b".into(),
                endpoint: "https://s3.example.test".into(),
                region: "us-west-004".into(),
                bucket: "photos-b".into(),
                prefix: "private/2024/".into(),
                into: Some("home-b-data".into()),
            }
        );
        let read = shared_runs(
            &[row(head("running"), Some(&f), None)],
            1,
            Some(sel.clone()),
        );
        let text = serde_json::to_string(&read).unwrap();
        // The selection's fields cross...
        for shared in [
            "^0.5",
            "backblaze:home-b",
            "https://s3.example.test",
            "us-west-004",
            "photos-b",
            "private/2024/",
            "home-b-data",
        ] {
            assert!(text.contains(shared), "{shared} not in {text}");
        }
        // ...and nothing else: no key, by name or value, no `${…}`, no run's object key or
        // path, no error text, no approver.
        for never in [
            "SOURCE_KEY_ID",
            "SOURCE_SECRET",
            "${",
            "plain-key-value",
            "a.jpg",
            "b.jpg",
            "did not read",
            "conflicted",
            "listing",
            "owner",
        ] {
            assert!(!text.contains(never), "{never} in {text}");
        }
        // The runs themselves still carry no source: it is in the selection alone.
        let runs = serde_json::to_string(&read.runs).unwrap();
        for never in ["private", "photos-b", "backblaze"] {
            assert!(!runs.contains(never), "{never} in {runs}");
        }
        // An option named by a `${…}` is shared empty; a space selecting nothing shares none.
        let named = shared_selection(&selection("${SOURCE_ENDPOINT}"), None);
        assert_eq!((named.endpoint.as_str(), named.into), ("", None));
        let none = serde_json::to_value(shared_runs(&[], 0, None)).unwrap();
        assert_eq!(none, json!({"runs": [], "total": 0}));
        // An answer from a space before the selection crossed still reads.
        let old: SharedRuns = serde_json::from_value(json!({"runs": [], "total": 0})).unwrap();
        assert_eq!(old.selection, None);
        // The approver's form is filled from it, for 60 minutes.
        let form = StartForm::from_shared(&sel);
        assert_eq!(
            (
                form.account.as_str(),
                form.bucket.as_str(),
                form.prefix.as_str()
            ),
            ("backblaze:home-b", "photos-b", "private/2024/")
        );
        assert_eq!((form.max_minutes, form.dry_run), (Some(60), false));
    }

    fn peer() -> PeerRead {
        PeerRead::new(&super::super::super::federation::Peer {
            space: "home-b".into(),
            platform: "home-b.example.test".into(),
            origin: "https://home-b.example.test".into(),
            tools: vec![IMPORTS.into()],
        })
    }

    #[test]
    fn a_trusted_space_s_tab_has_its_selection_read_only_its_runs_keys_and_a_filled_form() {
        let mut p = peer();
        let f = file();
        p.imports = Some(shared_runs(
            &[
                row(head("running"), Some(&f), None),
                row(head("stopped"), Some(&f), None),
                row(head("done"), Some(&f), None),
            ],
            3,
            Some(shared_selection(
                &selection("https://s3.example.test"),
                Some("home-b-data"),
            )),
        ));
        p.secrets = Some(super::super::super::secrets::SharedSecrets {
            slots: vec![super::super::super::secrets::SharedSlot {
                capability: "buckets.hydrate".into(),
                slot: "SOURCE_SECRET".into(),
                set: false,
                set_ms: None,
                by: None,
            }],
            waiting: vec![super::super::super::secrets::SharedWaiting {
                id: "00aa".into(),
                capability: "buckets.hydrate".into(),
                slot: "SOURCE_SECRET".into(),
                hash: "h".repeat(43),
                by: "cli-key".into(),
                created_ms: 0,
                expires_ms: 1,
                status: "waiting".into(),
            }],
        });
        assert!(has_tab(&p));
        let h = peer_tab(&p);
        // The selection, read only, and where it is changed.
        assert!(
            h.contains("<dt>Bucket</dt><dd><code>photos-b</code></dd>"),
            "{h}"
        );
        assert!(h.contains("<dt>Hydrates into</dt><dd><code>home-b-data</code></dd>"));
        assert!(h.contains("<code>buckets.hydrate</code> <code>^0.5</code>"));
        assert!(h.contains("<code>.pigeon/space.toml</code>, by a proposal"));
        // Its runs, each linked to its own view, with what may be asked of it.
        assert!(h.contains("href=\"#hydrations/@home-b/r1\""));
        assert_eq!(h.matches("data-remote-run-stop").count(), 1);
        assert_eq!(h.matches("data-remote-run-abandon").count(), 1);
        assert_eq!(h.matches("data-remote-run-restart").count(), 1);
        assert!(h.contains("1 conflict(s), 1 failure(s)"));
        // Its keys: set or not, and a waiting hash approved here with the passkey.
        assert!(h.contains("<code>SOURCE_SECRET</code> of <code>buckets.hydrate</code>: not set"));
        assert!(h.contains("data-remote-secret-approve") && h.contains("data-id=\"00aa\""));
        // The form, filled from the selection: the source read only, the rest editable.
        let form = &h[h.find("peer-run-start").unwrap()..];
        assert!(form.contains("data-platform=\"home-b.example.test\" data-space=\"home-b\""));
        for (name, value) in [
            ("account", "backblaze:home-b"),
            ("endpoint", "https://s3.example.test"),
            ("region", "us-west-004"),
            ("bucket", "photos-b"),
        ] {
            assert!(
                form.contains(&format!(
                    "name=\"{name}\" type=\"text\" value=\"{value}\" autocomplete=\"off\" spellcheck=\"false\" readonly>"
                )),
                "{name}: {form}"
            );
        }
        assert_eq!(form.matches(" readonly>").count(), 4);
        assert!(form.contains(
            "name=\"prefix\" type=\"text\" value=\"private/2024/\" autocomplete=\"off\" spellcheck=\"false\">"
        ));
        assert!(form.contains("name=\"max_minutes\" type=\"number\" value=\"60\""));
        assert!(form.contains("data-remote-run-check") && form.contains("data-remote-run-start"));
        assert!(!h.contains("SOURCE_KEY_ID") && !h.contains("plain-key-value"));

        // One run, as shared: its state and counts, and what may be asked of it.
        let r = peer_run(&p, "r1").unwrap();
        assert!(r.contains("href=\"#hydrations/@home-b\""));
        assert!(r.contains("<dt>Conflicts</dt><dd>1</dd>") && r.contains("data-remote-run-"));
        assert!(peer_run(&p, "r9").is_none());
    }

    #[test]
    fn the_tabs_are_this_space_and_each_trusted_space_with_something_to_import() {
        let mut p = peer();
        // Not read yet (or refused): a tab, which says why.
        assert!(has_tab(&p));
        p.errors.push("imports was refused (403)".into());
        assert!(peer_tab(&p).contains("imports was refused (403)"));
        assert!(!peer_tab(&p).contains("peer-run-start"));
        // Read: nothing selected and nothing run, no tab; runs but no selection, a tab without
        // a form.
        p.imports = Some(SharedRuns::default());
        assert!(!has_tab(&p));
        let f = file();
        p.imports = Some(shared_runs(&[row(head("done"), Some(&f), None)], 1, None));
        assert!(has_tab(&p));
        let h = peer_tab(&p);
        assert!(h.contains("selects no hydration") && !h.contains("peer-run-start"));
        // Its imports not accepted here: no tab.
        let mut other = peer();
        other.space = "home-c".into();
        other.tools = vec!["proposals".into()];
        assert!(!has_tab(&other));

        let both = [p.clone(), other.clone()];
        let nav = tabs(true, &both);
        assert!(nav.contains(
            "<a href=\"#hydrations\" data-tab=\"\" aria-current=\"false\">This space</a>"
        ));
        assert!(nav.contains("<a href=\"#hydrations/@home-b\" data-tab=\"home-b\""));
        assert!(!nav.contains("home-c"));
        // One tab alone needs no bar.
        assert_eq!(tabs(false, &both), "");
        assert_eq!(tabs(true, &[]), "");
        let mut third = p.clone();
        third.space = "home-d".into();
        let nav = tabs(false, &[p, third]);
        assert!(!nav.contains("This space") && nav.contains("#hydrations/@home-d"));
    }
}
