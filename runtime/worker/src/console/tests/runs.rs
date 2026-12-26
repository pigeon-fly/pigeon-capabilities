//! The space's import runs in the console (plan.md B5), on the console's fakes: listed and
//! shown from kept runs and their files in the content bucket; stopped and abandoned with the
//! owner's session, once, audited; restarted and started as proposals for the passkey; none of
//! it for a proposer key or a headless console.

use pigeon_buckets_hydrate::{DestSpec, JobSpec};
use pigeon_runtime_transport::console::{WRITE_PATH, WriteSubmission};
use pigeon_web_console::host::imports as view;
use pigeon_web_console::host::imports::manifest::{
    Checkpoint, Counters, Report, RunState, Status as RunFile,
};

use super::super::imports::{Order, Status as RunStatus};
use super::super::runs::{
    RUN_ABANDON, RUN_CHECK, RUN_HALT, RUN_RESTART, RUN_STOP, RUN_VIEW, RUNS_VIEW,
};
use super::super::writes::{BUCKETS_HYDRATE_START, RunBudget, import_start::Queued, run_key};
use super::*;

/// rough-pear carrying and selecting `buckets.hydrate`, with a content bucket of its own (as
/// settings from before B10 name one; without it the data bucket is used).
fn import_config() -> Config {
    let mut cfg = config();
    if !cfg
        .offer
        .entries
        .iter()
        .any(|e| e.declaration.name == pigeon_buckets_hydrate::NAME)
    {
        cfg.offer.entries.push(pigeon_kit::declare::Offered::new(
            pigeon_buckets_hydrate::declaration(),
            pigeon_kit::declare::Placement::Inline,
        ));
    }
    cfg.record.capabilities.insert(
        "buckets.hydrate".into(),
        serde_json::from_value(json!({
            "placement": "inline",
            "options": {
                "source": "backblaze:home-a",
                "endpoint": "https://s3.example.test",
                "region": "us-west-004",
                "bucket": "photos-a",
                "prefix": "2024/",
            },
        }))
        .unwrap(),
    );
    cfg.settings.buckets = Some(pigeon_spaces::host::Buckets {
        site: "space-site".into(),
        data: "space-data".into(),
        audit: "space-audit".into(),
        content: Some("rough-pear-content".into()),
        former: None,
        imported: Vec::new(),
        expiring: Vec::new(),
        retiring: Vec::new(),
    });
    cfg
}

fn job(run: &str) -> JobSpec {
    JobSpec {
        run: run.into(),
        space: "rough-pear".into(),
        source: serde_json::from_value(json!({
            "kind": "s3", "account": "backblaze:home-a", "endpoint": "https://s3.example.test",
            "region": "us-west-004", "bucket": "photos-a", "prefix": "2024/",
        }))
        .unwrap(),
        dest: DestSpec {
            endpoint: format!("https://{ACCOUNT}.r2.cloudflarestorage.com"),
            bucket: "rough-pear-content".into(),
        },
        max_minutes: Some(60),
        ..JobSpec::default()
    }
}

/// A run kept as approved at `queued_ms`, now `status`.
fn queued(run: &str, status: &str, queued_ms: i64) -> Queued {
    Queued {
        run: run.into(),
        proposal: "00aa".into(),
        approval: format!("appr-{run}"),
        key: format!("appr-{run}/v1:dd/0"),
        subject: "v1:dd".into(),
        job: job(run),
        budget: RunBudget::default(),
        approved_by: "owner".into(),
        approved_ms: queued_ms,
        queued_ms,
        status: status.into(),
        progress: None,
        timings: None,
        updated_ms: None,
        stop_asked_ms: None,
        error: None,
        parent: None,
        scan: None,
    }
}

fn keep(site: &Memory, q: &Queued) {
    block(put_json(site, &run_key(&q.run), q)).unwrap();
}

fn kept_run(site: &Memory, run: &str) -> Queued {
    block(get_json::<_, Queued>(site, &run_key(run)))
        .unwrap()
        .unwrap()
        .0
}

fn counters(listed: u64) -> Counters {
    Counters {
        listed,
        listed_bytes: listed * 1000,
        uploaded: listed / 2,
        uploaded_bytes: listed * 500,
        duplicates: 2,
        unchanged: 3,
        conflicts: 1,
        failed: 1,
        ..Counters::default()
    }
}

fn checkpoint(listed: u64) -> Checkpoint {
    Checkpoint {
        seq: 4,
        after_key: Some("2024/m.jpg".into()),
        counters: counters(listed),
        inside: None,
    }
}

/// Three runs: one running (its status file), one stopped (its checkpoint), one done (its
/// report); the content bucket holds their files.
fn fixtures(site: &Memory, content: &Memory) {
    let mut running = queued("run-run", "running", NOW - 1_000);
    running.progress = Some(pigeon_kit::machine::Progress {
        unit: "objects".into(),
        done: 120,
        total: Some(4000),
        label: "copying".into(),
    });
    running.updated_ms = Some(NOW - 10);
    keep(site, &running);
    let mut stopped = queued("run-stopped", "stopped", NOW - 2_000);
    stopped.error = Some("stopped at its approved time".into());
    keep(site, &stopped);
    keep(site, &queued("run-done", "done", NOW - 3_000));
    let st = RunFile {
        run: "run-run".into(),
        state: RunState::Running,
        dry_run: false,
        counters: counters(40),
        started_ms: NOW - 900,
        updated_ms: NOW - 5,
        read_rate: 4_200_000.0,
        eta_s: Some(720),
        last_error: None,
        timings: None,
        activity: None,
        log: Vec::new(),
    };
    block(put_json(
        content,
        &view::manifest::status_key("run-run"),
        &st,
    ))
    .unwrap();
    block(put_json(
        content,
        &view::manifest::checkpoint_key("run-stopped"),
        &checkpoint(7),
    ))
    .unwrap();
    let report = Report {
        run: "run-done".into(),
        state: RunState::Done,
        dry_run: false,
        counters: counters(50),
        flags: vec![],
        conflicts: vec![],
        failures: vec![],
        not_opened: vec![],
        top_duplicates: vec![("ab".repeat(32), 4, 2_000)],
        started_ms: NOW - 3_000,
        finished_ms: NOW - 2_500,
        files_per_s: 100.0,
        bytes_per_s: 100_000.0,
        continues: None,
        too_large: vec![],
        budget_spent: false,
        timings: None,
        error: None,
        scan: None,
    };
    block(put_json(
        content,
        &view::manifest::report_key("run-done"),
        &report,
    ))
    .unwrap();
}

/// rough-pear's three buckets: state, content, audit.
struct Buckets {
    site: Memory,
    mail: Memory,
    content: Memory,
    audit: Memory,
    api: Api,
}

impl Buckets {
    fn new() -> Buckets {
        Buckets {
            site: Memory::default(),
            mail: Memory::default(),
            content: Memory::default(),
            audit: Memory::default(),
            api: Api::default(),
        }
    }

    fn console<'a>(&'a self, cfg: &'a Config) -> Console<'a, Memory, Api> {
        Console {
            content: Some(&self.content),
            audit: Some(&self.audit),
            ..Console::new(cfg, &self.site, &self.mail, &self.api)
        }
    }
}

fn owner() -> Who {
    Who::Owner(owner_session())
}

fn ask(console: &Console<'_, Memory, Api>, path: &str, run: &str) -> (u16, Value) {
    let body = serde_json::to_vec(&json!({ "run": run })).unwrap();
    json_of(block(console.route(
        &owner(),
        &post(console.cfg, path, &body),
        &env(),
    )))
}

fn view_of(console: &Console<'_, Memory, Api>, path: &str) -> (u16, Value) {
    json_of(block(console.route(
        &owner(),
        &owner_get(console.cfg, path, ""),
        &env(),
    )))
}

fn audit_lines(audit: &Memory) -> Vec<Value> {
    audit
        .objects
        .borrow()
        .values()
        .map(|(b, _, _)| serde_json::from_slice(b).unwrap())
        .collect()
}

#[test]
fn the_runs_are_listed_newest_first_with_their_files_and_shown_one_by_one() {
    let cfg = import_config();
    let b = Buckets::new();
    fixtures(&b.site, &b.content);
    let console = b.console(&cfg);
    let (status, j) = view_of(&console, RUNS_VIEW);
    assert_eq!(status, 200, "{j}");
    let html = j["html"].as_str().unwrap();
    assert_eq!(j["count"], 3);
    let at = |s: &str| html.find(s).unwrap_or_else(|| panic!("{s} in {html}"));
    assert!(at("#hydrations/run-run") < at("#hydrations/run-stopped"));
    assert!(at("#hydrations/run-stopped") < at("#hydrations/run-done"));
    // Its progress in numbers; its label, a time as the host wrote it, is not shown.
    assert!(html.contains("120 of 4,000 objects<"), "{html}");
    assert!(html.contains("4.2 MB/s, 12 min left"), "{html}");
    assert!(html.contains("listed <b>40 (40.0 KB)</b>"), "{html}");
    assert!(html.contains("data-run-stop=\"run-run\""));
    assert!(html.contains("data-run-restart=\"run-stopped\""));
    assert!(html.contains("data-run-abandon=\"run-stopped\""));
    assert!(html.contains("stopped at its approved time"));
    assert!(html.contains("backblaze:home-a:photos-a/2024/"));
    // The start form, filled from the selection.
    assert!(html.contains("id=\"run-start\"") && html.contains("value=\"photos-a\""));
    // One status file a run shown; the content bucket is never listed.
    assert_eq!(b.content.asked("list"), 0);
    assert_eq!(b.content.asked("get"), 3);
    assert_eq!(b.site.asked("list"), 1);

    // The page: the run that moves under Running now, in numbers, with Stop after this batch
    // and Stop now; the stopped and the done one in Past activity; New run's form filled from
    // the selection.
    let page = match block(console.route(&owner(), &owner_get(console.cfg, PAGE, ""), &env())) {
        Some(Reply::Html { body, .. }) => body,
        other => panic!("{other:?}"),
    };
    let running = &page
        [page.find("<section id=\"running\"").unwrap()..page.find("<section id=\"past\"").unwrap()];
    let past = &page
        [page.find("<section id=\"past\"").unwrap()..page.find("<main id=\"settings\"").unwrap()];
    assert!(running.contains("data-run=\"run-run\"") && !past.contains("data-run=\"run-run\""));
    assert!(
        running.contains("<p class=\"label\">Checked so far</p>"),
        "{running}"
    );
    assert!(running.contains("data-run-stop=\"run-run\">Stop after this batch"));
    assert!(running.contains("data-run-halt=\"run-run\" data-stop-first"));
    for ended in ["run-stopped", "run-done"] {
        let run = format!("data-run=\"{ended}\"");
        assert!(past.contains(&run) && !running.contains(&run), "{ended}");
    }
    assert!(past.contains("data-run-restart=\"run-stopped\""));
    assert!(
        running.contains("data-new-kind=\"hydration\"") && running.contains("value=\"photos-a\"")
    );

    // A run's view: its checkpoint's counters; the report once it ended.
    let (_, j) = view_of(&console, &format!("{RUN_VIEW}?run=run-stopped"));
    let html = j["html"].as_str().unwrap();
    assert!(
        html.contains("<dt>listed</dt><dd>7 (7.0 KB)</dd>"),
        "{html}"
    );
    assert!(html.contains("data-run-restart") && !html.contains("Report"));
    let (_, j) = view_of(&console, &format!("{RUN_VIEW}?run=run-done"));
    let html = j["html"].as_str().unwrap();
    assert!(
        html.contains("Ended done") && html.contains("Top duplicates"),
        "{html}"
    );
    let (status, _) = view_of(&console, &format!("{RUN_VIEW}?run=run-none"));
    assert_eq!(status, 404);

    // Without the content bucket: the kept runs, no counters.
    let bare = Console::new(&cfg, &b.site, &b.mail, &b.api);
    let (_, j) = view_of(&bare, RUNS_VIEW);
    let html = j["html"].as_str().unwrap();
    assert!(html.contains("120 of 4,000 objects") && !html.contains("listed <b>"));
    assert!(html.contains("not bound"));
}

#[test]
fn stop_now_takes_a_stopping_run_only_and_orders_the_halt_each_time() {
    let cfg = import_config();
    let b = Buckets::new();
    fixtures(&b.site, &b.content);
    let console = b.console(&cfg);
    // Running: Stop first.
    let (status, j) = ask(&console, RUN_HALT, "run-run");
    assert_eq!(status, 409, "{j}");
    assert!(console.take_orders().is_empty());
    assert_eq!(ask(&console, RUN_STOP, "run-run").0, 200);
    console.take_orders();
    let (status, j) = ask(&console, RUN_HALT, "run-run");
    assert_eq!(status, 200, "{j}");
    assert_eq!(j["halted"], true);
    assert_eq!(
        console.take_orders(),
        [Order::Halt {
            run: "run-run".into()
        }]
    );
    // Asked again while the Importer has not kept it stopped: ordered again.
    assert_eq!(ask(&console, RUN_HALT, "run-run").0, 200);
    assert_eq!(console.take_orders().len(), 1);
    // The stop, and the halts (one key at the same time).
    assert_eq!(audit_lines(&b.audit).len(), 2);
    assert_eq!(ask(&console, RUN_HALT, "run-done").0, 409);
    assert_eq!(ask(&console, RUN_HALT, "run-none").0, 404);
    assert!(console.take_orders().is_empty());
}

#[test]
fn a_stop_takes_the_session_only_for_a_run_that_moves_and_orders_it_once() {
    let cfg = import_config();
    let b = Buckets::new();
    fixtures(&b.site, &b.content);
    let console = b.console(&cfg);
    let (status, j) = ask(&console, RUN_STOP, "run-run");
    assert_eq!(status, 200, "{j}");
    assert_eq!(j["status"], "stopping");
    let q = kept_run(&b.site, "run-run");
    assert_eq!(
        (q.status.as_str(), q.stop_asked_ms),
        ("stopping", Some(NOW))
    );
    assert_eq!(
        console.take_orders(),
        [Order::Stop {
            run: "run-run".into()
        }]
    );
    let records = audit_lines(&b.audit);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["kind"], "stopped");
    assert_eq!(records[0]["via"], "session");
    assert_eq!(records[0]["line"], "run run-run stopped by owner");
    assert_eq!(records[0]["subjects"][0], "rough-pear:buckets.hydrate.stop");

    // Again: answered as before, nothing more ordered or audited.
    let (status, j) = ask(&console, RUN_STOP, "run-run");
    assert_eq!((status, j["status"].as_str()), (200, Some("stopping")));
    assert!(console.take_orders().is_empty());
    assert_eq!(audit_lines(&b.audit).len(), 1);

    // A run that does not move, or is not kept, is not stopped.
    let (status, j) = ask(&console, RUN_STOP, "run-done");
    assert_eq!(status, 409, "{j}");
    assert_eq!(kept_run(&b.site, "run-done").status, "done");
    assert_eq!(ask(&console, RUN_STOP, "run-none").0, 404);
    assert_eq!(ask(&console, RUN_STOP, "../x").0, 422);
    assert!(console.take_orders().is_empty());

    // A queued run stops too.
    keep(&b.site, &queued("run-q", "queued", NOW));
    assert_eq!(ask(&console, RUN_STOP, "run-q").0, 200);
    assert_eq!(console.take_orders().len(), 1);

    // The stop rule is the contract's.
    for s in [
        RunStatus::Queued,
        RunStatus::Running,
        RunStatus::Stopping,
        RunStatus::Stopped,
        RunStatus::Done,
        RunStatus::Failed,
        RunStatus::Idle,
        RunStatus::Abandoned,
    ] {
        assert_eq!(view::may_stop(s.word()), s.stoppable(), "{s:?}");
    }
}

#[test]
fn a_proposer_key_a_stranger_and_another_origin_cannot_stop() {
    let cfg = import_config();
    let b = Buckets::new();
    fixtures(&b.site, &b.content);
    let console = b.console(&cfg);
    let body = serde_json::to_vec(&json!({"run": "run-run"})).unwrap();
    for path in [RUN_STOP, RUN_ABANDON, RUN_RESTART, RUN_CHECK] {
        for who in [Who::Proposer { id: "cli".into() }, Who::Nobody] {
            // A proposer proposes a continuation (plan.md I2), and only that: below.
            if path == RUN_RESTART && matches!(who, Who::Proposer { .. }) {
                continue;
            }
            assert!(
                block(console.route(&who, &proposer_post(path, &body), &env())).is_none(),
                "{path}"
            );
        }
    }
    let mut elsewhere = post(&cfg, RUN_STOP, &body);
    elsewhere.origin = Some("https://example.test");
    let (status, _) = json_of(block(console.route(&owner(), &elsewhere, &env())));
    assert_eq!(status, 403);
    assert_eq!(kept_run(&b.site, "run-run").status, "running");
    assert!(console.take_orders().is_empty());
    assert!(audit_lines(&b.audit).is_empty());
}

#[test]
fn a_stopped_run_is_abandoned_with_the_session_once() {
    let cfg = import_config();
    let b = Buckets::new();
    fixtures(&b.site, &b.content);
    keep(&b.site, &queued("run-idle", "idle", NOW));
    let console = b.console(&cfg);
    let (status, j) = ask(&console, RUN_ABANDON, "run-stopped");
    assert_eq!(
        (status, j["status"].as_str()),
        (200, Some("abandoned")),
        "{j}"
    );
    assert_eq!(kept_run(&b.site, "run-stopped").status, "abandoned");
    assert_eq!(ask(&console, RUN_ABANDON, "run-stopped").0, 200);
    assert_eq!(ask(&console, RUN_ABANDON, "run-idle").0, 200);
    assert_eq!(ask(&console, RUN_ABANDON, "run-run").0, 409);
    assert_eq!(kept_run(&b.site, "run-run").status, "running");
    assert!(
        console.take_orders().is_empty(),
        "abandoning orders nothing"
    );
    let records = audit_lines(&b.audit);
    assert_eq!(records.len(), 2, "{records:?}");
    assert!(
        records
            .iter()
            .all(|r| r["kind"] == "ended" && r["via"] == "session")
    );
    assert!(
        records
            .iter()
            .any(|r| r["line"] == "run run-stopped abandoned by owner")
    );
    // An abandoned run is not restarted.
    assert_eq!(ask(&console, RUN_RESTART, "run-stopped").0, 409);
}

#[test]
fn a_restart_proposes_a_run_continuing_from_the_checkpoint() {
    let cfg = import_config();
    let b = Buckets::new();
    fixtures(&b.site, &b.content);
    keep(&b.site, &queued("run-stopped-2", "done", NOW - 100));
    let console = b.console(&cfg);
    let (status, j) = ask(&console, RUN_RESTART, "run-stopped");
    assert_eq!(status, 200, "{j}");
    assert_eq!(j["run"], "run-stopped-3", "the next id not kept");
    assert_eq!(j["write"], BUCKETS_HYDRATE_START);
    let id = j["id"].as_str().unwrap();
    let p: Proposal = block(get_json(&b.site, &at::proposal(id)))
        .unwrap()
        .unwrap()
        .0;
    assert!(p.open(NOW) && p.by == OWNER);
    let a = p.write.expect("a write's proposal");
    let continued: JobSpec = a.bundle.0[0].change_as().unwrap();
    assert_eq!(continued.run, "run-stopped-3");
    let resume = continued.resume.clone().expect("it resumes");
    assert_eq!(resume.run, "run-stopped");
    assert_eq!(resume.checkpoint, checkpoint(7));
    assert_eq!(continued.start_after().as_deref(), Some("2024/m.jpg"));
    // Proposed, not started: the stopped run is as it was, nothing ordered.
    assert_eq!(kept_run(&b.site, "run-stopped").status, "stopped");
    assert!(console.take_orders().is_empty());

    // Only a stopped or idle run with a checkpoint.
    assert_eq!(ask(&console, RUN_RESTART, "run-run").0, 409);
    keep(&b.site, &queued("run-bare", "stopped", NOW));
    let (status, j) = ask(&console, RUN_RESTART, "run-bare");
    assert_eq!(status, 409);
    assert!(
        j["error"].as_str().unwrap().contains("no checkpoint"),
        "{j}"
    );
}

/// 0.21.11: a sharded run of a hosted id of 87 or 88 characters (made before new ids were kept
/// to 80; seen live: `-2` made 89, past a sharded run's 88, and the run could never be
/// restarted) is continued under an id of at most 88, its middle cut, its date, kind and hex
/// kept; continued again, the next. A run of one shard keeps its 96.
#[test]
fn a_run_of_a_long_id_is_restarted_within_its_length() {
    let cfg = import_config();
    let b = Buckets::new();
    fixtures(&b.site, &b.content);
    let console = b.console(&cfg);
    let middle = "home-a-home-a-temp-pigeon-dev-photos-a-and-more-data-2026-12-21-of-many-b";
    for len in [87usize, 88] {
        // Each its own hex: cut in the middle, the two would otherwise share a stem.
        let hex = format!("8e04{len}");
        let run = format!("20261224-r2-{}-{hex}", &middle[..len - 19]);
        assert_eq!(run.len(), len);
        let mut q = queued(&run, "stopped", NOW - 100);
        q.job.shards = Some(4);
        keep(&b.site, &q);
        let (status, j) = ask(&console, RUN_RESTART, &run);
        assert_eq!(status, 200, "{j}");
        let next = j["run"].as_str().unwrap().to_owned();
        assert!(
            next.len() <= pigeon_buckets_hydrate::MAX_PARENT_RUN,
            "{next}"
        );
        assert!(
            next.starts_with("20261224-r2-home-a-") && next.ends_with(&format!("-{hex}-2")),
            "{run} {next}"
        );
        let p: Proposal = block(get_json(&b.site, &at::proposal(j["id"].as_str().unwrap())))
            .unwrap()
            .unwrap()
            .0;
        let continued: JobSpec = p.write.unwrap().bundle.0[0].change_as().unwrap();
        assert_eq!(continued.run, next);
        assert!(continued.check().is_empty(), "{}", continued.check());
        assert_eq!(continued.shards(4).unwrap().len(), 4);
        // Continued again: the next id, as long.
        let mut again = queued(&next, "stopped", NOW - 50);
        again.job.shards = Some(4);
        keep(&b.site, &again);
        let (status, j) = ask(&console, RUN_RESTART, &next);
        assert_eq!(status, 200, "{j}");
        let third = j["run"].as_str().unwrap();
        assert!(
            third.len() <= 88 && third.ends_with(&format!("-{hex}-3")),
            "{third}"
        );
        // A run of one shard of the same length: `-2` after its whole id.
        let one = format!("{run}x");
        keep(&b.site, &queued(&one, "stopped", NOW - 100));
        block(put_json(
            &b.content,
            &view::manifest::checkpoint_key(&one),
            &checkpoint(7),
        ))
        .unwrap();
        let (status, j) = ask(&console, RUN_RESTART, &one);
        assert_eq!(status, 200, "{j}");
        assert_eq!(j["run"].as_str().unwrap(), format!("{one}-2"));
    }
}

/// `pigeon hydrate restart` (plan.md I2): a proposer key proposes a stopped run's continuation
/// as the owner's Restart does, from the run's job and checkpoint kept here (which a proposer
/// can't read), filed as by that key; it only proposes: nothing is ordered or changed.
#[test]
fn a_proposer_proposes_a_run_s_continuation_from_its_checkpoint() {
    assert!(super::super::proposer_path(RUN_RESTART));
    let cfg = import_config();
    let b = Buckets::new();
    fixtures(&b.site, &b.content);
    let console = b.console(&cfg);
    let key = Who::Proposer {
        id: "dea7f4ebe1e6".into(),
    };
    let body = serde_json::to_vec(&json!({"run": "run-stopped"})).unwrap();
    let (status, j) = json_of(block(console.route(
        &key,
        &proposer_post(RUN_RESTART, &body),
        &env(),
    )));
    assert_eq!(status, 200, "{j}");
    assert_eq!(j["run"], "run-stopped-2");
    assert_eq!(j["write"], BUCKETS_HYDRATE_START);
    assert!(!j["lines"].as_array().unwrap().is_empty(), "its card: {j}");
    let p: Proposal = block(get_json(&b.site, &at::proposal(j["id"].as_str().unwrap())))
        .unwrap()
        .unwrap()
        .0;
    assert!(p.open(NOW) && p.by == "dea7f4ebe1e6", "{}", p.by);
    let continued: JobSpec = p.write.unwrap().bundle.0[0].change_as().unwrap();
    let mut want = job("run-stopped-2");
    want.resume = Some(view::manifest::Resume {
        run: "run-stopped".into(),
        checkpoint: checkpoint(7),
    });
    assert_eq!(continued, want, "the stopped run's job, continued");
    assert_eq!(continued.start_after().as_deref(), Some("2024/m.jpg"));
    assert_eq!(kept_run(&b.site, "run-stopped").status, "stopped");
    assert!(console.take_orders().is_empty());
    // A running run is not continued, for a key either.
    let body = serde_json::to_vec(&json!({"run": "run-run"})).unwrap();
    let (status, _) = json_of(block(console.route(
        &key,
        &proposer_post(RUN_RESTART, &body),
        &env(),
    )));
    assert_eq!(status, 409);
}

/// The console's start form and `pigeon hydrate start` make one job for the same fields
/// (plan.md I2): the console's Check answers the subject `pigeon_runtime_transport::imports`
/// makes from the same form, settings and randomness.
#[test]
fn the_console_s_start_is_the_command_line_s() {
    let cfg = import_config();
    let b = Buckets::new();
    let console = b.console(&cfg);
    let form = view::StartForm {
        dry_run: true,
        prefix: "2024/06/".into(),
        max_minutes: Some(45),
        skip_over_mib: Some(64),
        max_depth: Some(1),
        max_entries: Some(100),
        ..view::StartForm::from_options(&cfg.record.selection("buckets.hydrate").unwrap().options)
    };
    let (made, answer, subject) = console.check_form(&form, &env()).unwrap();
    let (cli_job, cli_answer, cli_subject) = pigeon_runtime_transport::imports::check_start(
        &form,
        "rough-pear",
        ACCOUNT,
        &cfg.settings,
        &env(),
    )
    .unwrap();
    assert_eq!(
        (&made, &answer, &subject),
        (&cli_job, &cli_answer, &cli_subject)
    );
    let mut want = job(&made.run);
    want.source = serde_json::from_value(json!({
        "kind": "s3", "account": "backblaze:home-a", "endpoint": "https://s3.example.test",
        "region": "us-west-004", "bucket": "photos-a", "prefix": "2024/06/",
    }))
    .unwrap();
    want.dry_run = true;
    want.max_minutes = Some(45);
    want.skip_over = Some(64 << 20);
    want.limits.max_depth = 1;
    want.limits.max_entries = 100;
    assert_eq!(made, want);
}

#[test]
fn the_start_form_is_checked_then_proposed_for_the_passkey() {
    let cfg = import_config();
    let b = Buckets::new();
    let console = b.console(&cfg);
    let form = view::StartForm {
        dry_run: true,
        max_minutes: Some(30),
        skip_over_mib: Some(64),
        ..view::StartForm::from_options(&cfg.record.selection("buckets.hydrate").unwrap().options)
    };
    let body = serde_json::to_vec(&form).unwrap();
    let (status, j) = json_of(block(console.route(
        &owner(),
        &post(&cfg, RUN_CHECK, &body),
        &env(),
    )));
    assert_eq!(status, 200, "{j}");
    assert_eq!(j["check"]["stop_at_ms"], NOW + 27 * 60_000);
    let html = j["html"].as_str().unwrap();
    assert!(html.contains("every object under the prefix") && html.contains("dry run"));
    let subject: pigeon_kit::change::Subject =
        serde_json::from_value(j["subject"].clone()).unwrap();
    let started: JobSpec = subject.change_as().unwrap();
    assert!(started.dry_run && started.skip_over == Some(64 << 20));
    assert_eq!(started.dest.bucket, "rough-pear-content");
    assert_eq!(started.run, j["run"].as_str().unwrap());
    assert!(
        started.run.contains("backblaze-home-a-photos-a"),
        "{}",
        started.run
    );
    // Checking keeps nothing.
    assert!(b.site.keys("").is_empty());

    // Proposed on the B3 path with the session, it waits for the passkey.
    let body = serde_json::to_vec(&WriteSubmission {
        subject,
        reason: "copy the photos".into(),
        also: Vec::new(),
    })
    .unwrap();
    let (status, j) = json_of(block(console.route(
        &owner(),
        &post(&cfg, WRITE_PATH, &body),
        &env(),
    )));
    assert_eq!(status, 200, "{j}");
    assert_eq!(j["write"], BUCKETS_HYDRATE_START);

    // A form that does not check is refused in words.
    let bad = view::StartForm {
        bucket: "x".into(),
        ..form.clone()
    };
    let body = serde_json::to_vec(&bad).unwrap();
    let (status, _) = json_of(block(console.route(
        &owner(),
        &post(&cfg, RUN_CHECK, &body),
        &env(),
    )));
    assert_eq!(status, 422);
    // Without `[buckets] content` the job goes into the data bucket (plan.md B10).
    let mut data = import_config();
    if let Some(b) = data.settings.buckets.as_mut() {
        b.content = None;
    }
    let console = b.console(&data);
    let body = serde_json::to_vec(&form).unwrap();
    let (status, j) = json_of(block(console.route(
        &owner(),
        &post(&data, RUN_CHECK, &body),
        &env(),
    )));
    assert_eq!(status, 200, "{j}");
    let subject: pigeon_kit::change::Subject =
        serde_json::from_value(j["subject"].clone()).unwrap();
    let started: JobSpec = subject.change_as().unwrap();
    assert_eq!(started.dest.bucket, "space-data");
    // Before `[buckets]` there is no data bucket, so nothing to import into.
    let mut none = import_config();
    none.settings.buckets = None;
    let console = b.console(&none);
    let body = serde_json::to_vec(&form).unwrap();
    let (status, j) = json_of(block(console.route(
        &owner(),
        &post(&none, RUN_CHECK, &body),
        &env(),
    )));
    assert_eq!(status, 422);
    assert!(
        j["error"].as_str().unwrap().contains("no data bucket"),
        "{j}"
    );
}

#[test]
fn a_headless_console_shows_and_does_nothing_of_imports() {
    let mut cfg = import_config();
    cfg.page = None;
    let b = Buckets::new();
    fixtures(&b.site, &b.content);
    let console = b.console(&cfg);
    for path in [RUNS_VIEW, RUN_VIEW] {
        let r = owner_get(&cfg, path, "");
        assert!(
            block(console.route(&owner(), &r, &env())).is_none(),
            "{path}"
        );
    }
    let body = serde_json::to_vec(&json!({"run": "run-run"})).unwrap();
    for path in [RUN_STOP, RUN_ABANDON, RUN_RESTART, RUN_CHECK] {
        let r = post(&cfg, path, &body);
        assert!(
            block(console.route(&owner(), &r, &env())).is_none(),
            "{path}"
        );
    }
    assert_eq!(kept_run(&b.site, "run-run").status, "running");
    assert!(console.take_orders().is_empty());
}

#[test]
fn the_status_lists_the_runs_newest_first() {
    let cfg = import_config();
    let b = Buckets::new();
    fixtures(&b.site, &b.content);
    let console = b.console(&cfg);
    let (status, j) = json_of(block(console.route(
        &Who::Proposer { id: "cli".into() },
        &owner_get(&cfg, STATUS, ""),
        &env(),
    )));
    assert_eq!(status, 200, "{j}");
    let runs: Vec<&str> = j["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["run"].as_str().unwrap())
        .collect();
    assert_eq!(runs, ["run-run", "run-stopped", "run-done"]);
    assert_eq!(j["runs"][0]["progress"]["done"], 120);
    assert_eq!(j["runs"][1]["error"], "stopped at its approved time");
}

/// A run's failures (0.22.1): its failures parts, every one, keys, sizes and problems only;
/// a run from before them answers its report's and says the list is not complete. For the
/// owner's session and a proposer key alike.
#[test]
fn a_run_s_failures_are_read_from_its_parts_or_its_report() {
    use view::manifest::{Failure, failures_key};
    use view::{Failures, RUN_FAILURES};
    let cfg = import_config();
    let b = Buckets::new();
    fixtures(&b.site, &b.content);
    let f = |k: &str| Failure {
        key: k.into(),
        size: 10,
        problem: "buckets.s3.answer: 500".into(),
    };
    block(put_json(
        &b.content,
        &failures_key("run-done", 0),
        &vec![f("2024/a.jpg"), f("2024/z.zip")],
    ))
    .unwrap();
    block(put_json(
        &b.content,
        &failures_key("run-done", 1),
        &vec![f("2024/z.zip"), f("2024/b.jpg")],
    ))
    .unwrap();
    let console = b.console(&cfg);
    let (status, j) = ask(&console, RUN_FAILURES, "run-done");
    assert_eq!(status, 200, "{j}");
    let got: Failures = serde_json::from_value(j.clone()).unwrap();
    let keys: Vec<&str> = got.failures.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(keys, ["2024/a.jpg", "2024/z.zip", "2024/b.jpg"]);
    assert_eq!((got.listed, got.counted, got.complete), (3, 1, true));
    assert_eq!(
        j["failures"][0]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["key", "problem", "size"]
    );
    // A proposer key reads it too.
    let body = serde_json::to_vec(&json!({"run": "run-done"})).unwrap();
    let (status, _) = json_of(block(console.route(
        &Who::Proposer { id: "cli".into() },
        &proposer_post(RUN_FAILURES, &body),
        &env(),
    )));
    assert_eq!(status, 200);
    // A run with no parts: its report's, which counted more than it listed.
    keep(&b.site, &queued("run-old", "done", NOW - 50));
    let mut line: view::manifest::ManifestLine = serde_json::from_value(json!({
        "id": "l1",
        "origin": {"account": "backblaze:home-a", "bucket": "photos-a", "key": "2024/c.jpg",
          "etag": null, "listed_size": 7, "modified": null},
        "member": null, "sha256": "", "blake3": "", "size": 7, "mime": "image/jpeg",
        "kind": "image", "norm_name": "c.jpg", "simhash": null, "verdict": "failed",
        "reason": "error", "flags": [], "hints": [], "r2_key": null, "error": null, "at_ms": 0,
    }))
    .unwrap();
    line.error = Some("host.unavailable: gone".into());
    let report = Report {
        run: "run-old".into(),
        state: RunState::Done,
        dry_run: false,
        counters: Counters {
            failed: 250,
            ..Counters::default()
        },
        flags: vec![],
        conflicts: vec![],
        failures: vec![line],
        not_opened: vec![],
        top_duplicates: vec![],
        started_ms: NOW - 50,
        finished_ms: NOW - 40,
        files_per_s: 0.0,
        bytes_per_s: 0.0,
        continues: None,
        too_large: vec![],
        budget_spent: false,
        timings: None,
        error: None,
        scan: None,
    };
    block(put_json(
        &b.content,
        &view::manifest::report_key("run-old"),
        &report,
    ))
    .unwrap();
    let (_, j) = ask(&console, RUN_FAILURES, "run-old");
    let got: Failures = serde_json::from_value(j).unwrap();
    assert_eq!((got.listed, got.counted, got.complete), (1, 250, false));
    assert_eq!(got.failures[0].problem, "host.unavailable: gone");
    assert_eq!(ask(&console, RUN_FAILURES, "run-none").0, 404);
}

/// A retry (0.22.1) proposes a run of exactly the failed keys, with the run's source and
/// archive settings; a missing scan's, its missing keys; a moving run or one with nothing to
/// read again is refused.
#[test]
fn a_retry_proposes_a_run_of_exactly_the_failed_keys() {
    use view::RUN_RETRY;
    use view::manifest::{Failure, failures_key, missing_key};
    let cfg = import_config();
    let b = Buckets::new();
    fixtures(&b.site, &b.content);
    let mut done = queued("run-done", "done", NOW - 3_000);
    done.job.keep_archives = false;
    done.job.max_minutes = Some(600);
    keep(&b.site, &done);
    let f = |k: &str| Failure {
        key: k.into(),
        size: 1,
        problem: String::new(),
    };
    block(put_json(
        &b.content,
        &failures_key("run-done", 0),
        &vec![f("2024/b.jpg"), f("2024/a.jpg")],
    ))
    .unwrap();
    let console = b.console(&cfg);
    let (status, j) = ask(&console, RUN_RETRY, "run-done");
    assert_eq!(status, 200, "{j}");
    assert_eq!(
        (j["keys"].as_u64(), j["complete"].as_bool()),
        (Some(2), Some(true))
    );
    let p = &j["proposals"][0];
    assert_eq!(p["keys"], 2);
    let id = p["id"].as_str().unwrap();
    let kept: Proposal = block(get_json(&b.site, &at::proposal(id)))
        .unwrap()
        .unwrap()
        .0;
    let retry: JobSpec = kept.write.unwrap().bundle.0[0].change_as().unwrap();
    assert_eq!(
        retry.keys.as_deref(),
        Some(&["2024/a.jpg".to_owned(), "2024/b.jpg".to_owned()][..])
    );
    assert!(!retry.keep_archives);
    assert_eq!(retry.max_minutes, Some(60));
    assert_eq!(retry.source, done.job.source);
    assert_eq!(p["run"], retry.run.as_str());
    assert!(console.take_orders().is_empty(), "only proposed");

    // A missing scan's missing keys.
    let mut scan = queued("run-missing", "done", NOW - 10);
    scan.job.missing = true;
    keep(&b.site, &scan);
    block(put_json(
        &b.content,
        &missing_key("run-missing", 0),
        &vec!["2024/m1.jpg", "2024/m2.jpg"],
    ))
    .unwrap();
    let (status, j) = ask(&console, RUN_RETRY, "run-missing");
    assert_eq!(status, 200, "{j}");
    assert_eq!(
        (j["keys"].as_u64(), j["missing"].as_bool()),
        (Some(2), Some(true))
    );

    // Past MAX_KEYS (0.22.2): one part a request, the answer saying how many.
    let mut big = queued("run-big", "done", NOW - 10);
    big.job.missing = true;
    keep(&b.site, &big);
    let many: Vec<String> = (0..pigeon_buckets_hydrate::MAX_KEYS + 3)
        .map(|i| format!("2024/{i:06}.jpg"))
        .collect();
    block(put_json(&b.content, &missing_key("run-big", 0), &many)).unwrap();
    let part = |n: Option<u32>| {
        let mut body = json!({ "run": "run-big" });
        if let Some(n) = n {
            body["part"] = json!(n);
        }
        json_of(block(console.route(
            &owner(),
            &post(console.cfg, RUN_RETRY, &serde_json::to_vec(&body).unwrap()),
            &env(),
        )))
    };
    let (status, j) = part(None);
    assert_eq!(status, 200, "{j}");
    assert_eq!(
        (j["parts"].as_u64(), j["part"].as_u64()),
        (Some(2), Some(1))
    );
    assert_eq!(
        j["proposals"].as_array().unwrap().len(),
        1,
        "one part a request"
    );
    assert_eq!(j["proposals"][0]["keys"], pigeon_buckets_hydrate::MAX_KEYS);
    let (status, j) = part(Some(2));
    assert_eq!(status, 200, "{j}");
    assert_eq!(j["proposals"][0]["keys"], 3);
    assert!(j["proposals"][0]["run"].as_str().unwrap().ends_with("-p2"));
    assert_eq!(part(Some(3)).0, 422);
    assert_eq!(part(Some(0)).0, 422);

    // Nothing to read again, a moving run.
    assert_eq!(ask(&console, RUN_RETRY, "run-stopped").0, 409);
    assert_eq!(ask(&console, RUN_RETRY, "run-run").0, 409);
}
