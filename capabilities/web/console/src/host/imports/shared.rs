//! A space's runs across federation (plan.md F3): what an approver's console reads of a
//! space's imports, and what it may ask of them.
//!
//! **The read** (`web.console.imports`, [`SharedRuns`]): a page of the space's most recent
//! runs, each with only its id, state, timestamps, counters, rate, time left and the number
//! of its conflicts and failures (plan.md F3, settled). No source (account, bucket, prefix),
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
//!   proposes the start form's job: each is filed there as a `buckets.import.start` proposal by
//!   that approver, approved afterwards with their passkey (plan.md F1). A proposal is not an
//!   approval, so a session is enough to ask for one. Restart's digest is [`run_digest`];
//!   Start's is [`form_digest`] (its `approval` the call's word), over the form it carries.
//! - **Check** asks the space what `buckets.import`'s `check` answers for the form's job
//!   before it is proposed; it changes nothing.
//!
//! Each kind is in its digest, so an assertion for one is never taken at another's path.

use pigeon_kit::Digest;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::super::federation::PeerRead;
use super::super::{esc, time};
use super::{RunRow, StartForm, bytes, duration, may_continue, may_stop, moving};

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
}

impl RunCall {
    pub const ALL: [RunCall; 5] = [
        RunCall::Stop,
        RunCall::Abandon,
        RunCall::Restart,
        RunCall::Check,
        RunCall::Start,
    ];

    pub fn word(self) -> &'static str {
        match self {
            RunCall::Stop => "stop",
            RunCall::Abandon => "abandon",
            RunCall::Restart => "restart",
            RunCall::Check => "check",
            RunCall::Start => "start",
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

    /// Whether it names a run (Stop, Abandon, Restart) rather than carrying a form.
    pub fn names_run(self) -> bool {
        matches!(self, RunCall::Stop | RunCall::Abandon | RunCall::Restart)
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

/// The owner's console, asking a trusted space to stop one of its runs: [`RemoteRun`].
pub const REMOTE_RUN_STOP: &str = "/_pigeon/console/remote/run/stop";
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
}

/// The `imports` read's answer: [`SHARED_RUNS`] of the most recent runs and how many are kept
/// (the space's own view reads at most [`super::RUNS_SHOWN`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedRuns {
    pub runs: Vec<SharedRun>,
    pub total: usize,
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
    }
}

/// The `imports` read: `rows` (newest first, at most [`SHARED_RUNS`]) of `total` kept.
pub fn shared_runs(rows: &[RunRow<'_>], total: usize) -> SharedRuns {
    SharedRuns {
        runs: rows.iter().take(SHARED_RUNS).map(shared_run).collect(),
        total,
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

/// A trusted space's runs, when it shares them: each run's state, counts and conflicts
/// counted, with Stop where [`may_stop`] and Restart and Abandon where [`may_continue`]
/// (signed in; a restart is proposed there, then approved with the passkey); and a start form,
/// checked there and proposed there for the passkey. The space decides whether this one may.
pub fn peer_imports(p: &PeerRead) -> String {
    let Some(s) = &p.imports else {
        return String::new();
    };
    let data = format!(
        "data-platform=\"{}\" data-space=\"{}\"",
        esc(&p.platform),
        esc(&p.space)
    );
    let mut h = String::from("<div class=\"peer-imports\"><h4>Imports</h4>");
    if s.runs.is_empty() {
        h.push_str("<p>No import has run there.</p>");
    } else {
        h.push_str(&format!(
            "<p class=\"meta\">The latest {} of {} runs: no source or key is shared.</p><ul>",
            s.runs.len(),
            s.total
        ));
        for r in &s.runs {
            let run = esc(&r.run);
            let mut pace = Vec::new();
            if moving(&r.status) {
                if let Some(rate) = r.read_rate {
                    pace.push(format!("{}/s", bytes(rate as u64)));
                }
                if let Some(eta) = r.eta_s {
                    pace.push(format!("{} left", duration(eta)));
                }
            }
            let when = match (r.ended_ms, r.started_ms) {
                (Some(at), _) => format!("ended {}", time(at)),
                (None, Some(at)) => format!("started {}", time(at)),
                (None, None) => format!("queued {}", time(r.created_ms)),
            };
            let acts = if may_stop(&r.status) {
                format!(
                    " <button type=\"button\" class=\"btn\" data-remote-run-stop {data} data-run=\"{run}\">Stop</button>"
                )
            } else if may_continue(&r.status) {
                format!(
                    " <button type=\"button\" class=\"btn btn-primary\" data-remote-run-restart {data} data-run=\"{run}\">Restart</button> \
                     <button type=\"button\" class=\"btn btn-quiet\" data-remote-run-abandon {data} data-run=\"{run}\">Abandon</button>"
                )
            } else {
                String::new()
            };
            h.push_str(&format!(
                "<li data-run=\"{run}\"><code>{run}</code> <span class=\"tag run-{status}\">{status}</span> \
                 <span class=\"meta\">{when}{pace}; {conflicts} conflict(s), {failures} failure(s){error}</span>{acts}\
                 <div class=\"counters meta\">{counters}</div></li>",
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
                counters = r.counters.as_ref().map(counters_text).unwrap_or_default(),
            ));
        }
        h.push_str("</ul>");
    }
    h.push_str(&format!(
        "<details class=\"peer-run-start\" {data}><summary>Start an import there</summary>\
         <p class=\"meta\">The source's key is that space's Worker secret, never entered here. \
         Check asks that space what the job picks up; Propose files it there, and it waits for \
         your passkey under Waiting for you.</p><div class=\"fields\">{fields}</div>\
         <p class=\"row\"><button type=\"button\" class=\"btn\" data-remote-run-check>Check</button> \
         <button type=\"button\" class=\"btn btn-primary\" data-remote-run-start disabled>Propose</button></p>\
         <div data-remote-run-checked aria-live=\"polite\"></div></details>",
        fields = super::form_fields(&StartForm {
            max_minutes: Some(60),
            ..StartForm::default()
        }),
    ));
    h.push_str("</div>");
    h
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
            error: Some("private/2024/a.jpg did not read"),
            continues: None,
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
        let text = serde_json::to_string(&shared_runs(&[row(head("running"), Some(&f), None)], 1))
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

    #[test]
    fn a_trusted_space_s_runs_are_listed_with_what_may_be_asked_and_a_start_form() {
        let mut p = PeerRead::new(&super::super::super::federation::Peer {
            space: "home-b".into(),
            platform: "home-b.example.test".into(),
            origin: "https://home-b.example.test".into(),
            tools: vec![],
        });
        assert_eq!(peer_imports(&p), "");
        let f = file();
        p.imports = Some(shared_runs(
            &[
                row(head("running"), Some(&f), None),
                row(head("stopped"), Some(&f), None),
                row(head("done"), Some(&f), None),
            ],
            3,
        ));
        let h = peer_imports(&p);
        assert_eq!(h.matches("data-remote-run-stop").count(), 1);
        assert_eq!(h.matches("data-remote-run-abandon").count(), 1);
        assert_eq!(h.matches("data-remote-run-restart").count(), 1);
        assert!(h.contains("1 conflict(s), 1 failure(s)"));
        assert!(h.contains("data-remote-run-check") && h.contains("data-remote-run-start"));
        assert!(h.contains("data-platform=\"home-b.example.test\""));
        assert!(!h.contains("private"));
    }
}
