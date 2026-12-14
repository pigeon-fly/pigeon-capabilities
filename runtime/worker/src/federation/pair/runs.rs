//! A headless space's runs across federation (plan.md F3), two consoles in memory: home-b is
//! headless, its one approver home-a's owner, and it shares `web.console.imports` with them.
//! home-a's owner reads home-b's runs (state and counts alone: no source, key or error text
//! crosses), stops one (the `Importer` is ordered, the stop audited as theirs), abandons a
//! stopped one but not a running one, starts one from the form (filed on home-b as proposed by
//! them, approved over F1, queued once) and continues a stopped one from its checkpoint. A stop
//! from a space that is not an approver, a replayed one, or one where the read is not shared
//! is refused.
//!
//! With a selection (plan.md I0, I1), home-b's read also shares it without its keys, so
//! home-a's New run has home-b's form filled from it; proposed from that
//! form, the start is the one F3's typed form files for the same fields.

use pigeon_approvals_audit::{Kind, Record};
use pigeon_buckets_hydrate::JobSpec;
use pigeon_web_console::host::imports::StartForm;
use pigeon_web_console::host::imports::manifest::{
    self, Checkpoint, Counters, RunState, Status as RunFile,
};
use pigeon_web_console::host::imports::shared::{
    FEDERATION_RUN_ABANDON, FEDERATION_RUN_STOP, REMOTE_RUN_ABANDON, REMOTE_RUN_CHECK,
    REMOTE_RUN_RESTART, REMOTE_RUN_START, REMOTE_RUN_STOP, RunAssertion, RunCall, SharedSelection,
    run_digest,
};

use super::writes::{approve, job, kept, runs, target};
use super::*;
use crate::console::imports::Order;
use crate::console::writes::{RunBudget, import_start::Queued, run_key};

/// The source's details, which must never cross to home-a.
const PREFIX: &str = "private-prefix/";
const BUCKET: &str = "photos-hidden";
const KEY: &str = "private-prefix/holiday.jpg";

const ACCEPT_RUNS: &str = r#"
[[accept]]
peer = "home-b@home-b.example.test"
person = "owner"
app = "console"
tools = ["web.console.proposals", "web.console.imports"]
"#;

const SHARE_RUNS: &str = r#"
[[share]]
peer = "home-a@home-a.example.test"
person = "owner"
app = "console"
tools = ["web.console.proposals", "web.console.imports"]
"#;

fn home_a_runs() -> Config {
    config(
        "home-a",
        &record("home-a", "home-b", &public(&SECRET_B), ACCEPT_RUNS),
        None,
    )
}

/// home-b sharing `rows`; headless with home-a's owner its approver, or with a page and no
/// approvers.
fn home_b_runs(rows: &str, headless: bool) -> Config {
    let shared = record("home-b", "home-a", &public(&SECRET_A), rows);
    let settings = if headless {
        settings_with("home-b", APPROVER).replace("console = true", "console = \"headless\"")
    } else {
        settings_with("home-b", "")
    };
    config_of("home-b", &shared, Some(FORWARD), &settings)
}

/// A job from the hidden source.
fn hidden(run: &str) -> JobSpec {
    let mut j = job(run);
    j.source = serde_json::from_value(json!({
        "kind": "s3", "account": "backblaze:home-b", "endpoint": "https://s3.example.test",
        "region": "us-west-004", "bucket": BUCKET, "prefix": PREFIX,
    }))
    .unwrap();
    j
}

fn queued(run: &str, status: &str, at: i64) -> Queued {
    Queued {
        run: run.into(),
        proposal: "00aa".into(),
        approval: format!("appr-{run}"),
        key: format!("appr-{run}/v1:dd/0"),
        subject: "v1:dd".into(),
        job: hidden(run),
        budget: RunBudget::default(),
        approved_by: "owner".into(),
        approved_ms: at,
        queued_ms: at,
        status: status.into(),
        progress: None,
        timings: None,
        updated_ms: Some(at + 10),
        stop_asked_ms: None,
        error: Some(format!("{KEY} did not read")),
        parent: None,
        scan: None,
    }
}

fn counters() -> Counters {
    Counters {
        listed: 40,
        listed_bytes: 40_000,
        uploaded: 12,
        unchanged: 20,
        duplicates: 3,
        conflicts: 2,
        failed: 1,
        ..Counters::default()
    }
}

/// home-b's runs: one running (its status file), one busy, one stopped (its checkpoint).
async fn fixtures(state: &Memory, data: &Memory) {
    for q in [
        queued("r-run", "running", NOW - 3_000),
        queued("r-busy", "running", NOW - 2_000),
        queued("r-stopped", "stopped", NOW - 1_000),
    ] {
        put_json(state, &run_key(&q.run), &q).await.unwrap();
    }
    let st = RunFile {
        run: "r-run".into(),
        state: RunState::Running,
        dry_run: false,
        counters: counters(),
        started_ms: NOW - 2_900,
        updated_ms: NOW - 5,
        read_rate: 4_200_000.0,
        eta_s: Some(720),
        last_error: Some(format!("{KEY} conflicted")),
        timings: None,
        activity: None,
        log: vec![format!("listing {PREFIX}")],
    };
    put_json(data, &manifest::status_key("r-run"), &st)
        .await
        .unwrap();
    let cp = Checkpoint {
        seq: 3,
        after_key: Some(KEY.into()),
        counters: counters(),
        inside: None,
    };
    put_json(data, &manifest::checkpoint_key("r-stopped"), &cp)
        .await
        .unwrap();
}

async fn kept_run(state: &Memory, run: &str) -> Queued {
    get_json::<_, Queued>(state, &run_key(run))
        .await
        .unwrap()
        .unwrap()
        .0
}

/// What home-a's owner asks of their console about home-b's runs, signed in.
async fn ask(
    a: &Console<'_, Memory, NoApi>,
    owner: &Owner,
    web: &To<'_>,
    path: &str,
    body: Value,
    seed: u8,
) -> (u16, Value) {
    let bytes = serde_json::to_vec(&body).unwrap();
    let who = Who::Owner(owner.session.clone());
    json_of(
        &a.remote_run(&who, &post(path, &bytes), web, &env(seed))
            .await
            .expect("answered"),
    )
}

fn run_body(run: &str) -> Value {
    json!({"platform": "home-b.example.test", "space": "home-b", "run": run})
}

fn form_body() -> Value {
    json!({"platform": "home-b.example.test", "space": "home-b", "form": {
        "account": "backblaze:home-b", "endpoint": "https://s3.example.test",
        "region": "us-west-004", "bucket": "photos-b", "prefix": "2024/", "dry_run": true,
        "max_minutes": 30, "reason": "a first look"}})
}

/// A stop home-a's trust key signs for run `run`, as its console would.
fn signed_stop(run: &str, seed: u8) -> Vec<u8> {
    let decision = approval::Decision {
        person: "owner".into(),
        space: "home-a".into(),
        target: "home-b".into(),
        approval: run.into(),
        digest: run_digest(RunCall::Stop, "home-b", run),
        approve: false,
        passkey: false,
    };
    let at = Env {
        now_ms: NOW,
        entropy: [seed; 32],
    };
    let claims = approval::Claims::new(&at, ORIGIN_A, "https://home-b.example.test", &decision);
    let kid = pigeon_spaces::trust::key_id(&public(&SECRET_A));
    let signed = approval::sign(&SECRET_A, &kid, &claims).unwrap();
    serde_json::to_vec(&RunAssertion {
        assertion: signed,
        form: None,
    })
    .unwrap()
}

/// What `b` answers `body` at `path`: the status, or none for the one refusal.
async fn at_b(b: &Console<'_, Memory, NoApi>, path: &str, body: &[u8]) -> Option<u16> {
    let req = Req {
        method: "POST",
        path,
        cookie: None,
        authorization: None,
        origin: None,
        body,
    };
    match b.federation(&req, &env(99)).await {
        Some(Federated::Answer(r)) => Some(r.status()),
        _ => None,
    }
}

fn audit_records(audit: &Memory) -> Vec<Record> {
    audit
        .objects
        .borrow()
        .values()
        .map(|(b, _, _)| serde_json::from_slice(b).unwrap())
        .collect()
}

#[test]
fn an_approver_reads_a_headless_space_s_runs_and_stops_and_abandons_them() {
    pollster::block_on(async {
        let a_cfg = home_a_runs();
        let b_cfg = home_b_runs(SHARE_RUNS, true);
        assert!(b_cfg.headless());
        let (a_state, b_state, b_data, b_audit) = (
            Memory::default(),
            Memory::default(),
            Memory::default(),
            Memory::default(),
        );
        *a_state.now_ms.borrow_mut() = NOW;
        *b_state.now_ms.borrow_mut() = NOW;
        fixtures(&b_state, &b_data).await;
        let owner = Owner::enrol(&a_state).await;
        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let mut b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        b.content = Some(&b_data);
        b.audit = Some(&b_audit);
        let web = To::new(&b);

        // home-a reads home-b's runs, newest first, by state and counts alone.
        let reads = a.peer_reads(&web, &env(1)).await;
        assert!(reads[0].errors.is_empty(), "{:?}", reads[0].errors);
        let shared = reads[0].imports.as_ref().expect("imports");
        assert_eq!(shared.total, 3);
        let ids: Vec<&str> = shared.runs.iter().map(|r| r.run.as_str()).collect();
        assert_eq!(ids, ["r-stopped", "r-busy", "r-run"]);
        let r = &shared.runs[2];
        assert_eq!(r.status, "running");
        assert_eq!((r.conflicts, r.failures), (2, 1));
        let c = r.counters.as_ref().unwrap();
        assert_eq!((c.objects, c.new, c.unchanged), (40, 12, 20));
        assert_eq!((r.read_rate, r.eta_s), (Some(4_200_000.0), Some(720)));
        assert!(r.error);
        // No source, key, prefix or error text crosses, nor who approved them.
        let text = serde_json::to_string(&reads).unwrap();
        for never in [
            PREFIX,
            BUCKET,
            KEY,
            "holiday",
            "backblaze",
            "s3.example.test",
            "appr-",
        ] {
            assert!(!text.contains(never), "{never} in {text}");
        }
        let (running, past) = pigeon_web_console::host::timeline::peer_items(&reads[0], NOW);
        let past: String = past.into_iter().map(|(_, h)| h).collect();
        assert_eq!(running.matches("data-remote-run-stop").count(), 2);
        assert_eq!(past.matches("data-remote-run-abandon").count(), 1);

        // Stopped from home-a's console, signed in: the Importer is ordered once, and home-b
        // audits it as home-a's owner, remotely and without a passkey.
        let (status, v) = ask(&a, &owner, &web, REMOTE_RUN_STOP, run_body("r-run"), 2).await;
        assert_eq!(status, 200, "{v}");
        assert_eq!(v["status"], "stopping");
        assert_eq!(
            b.take_orders(),
            vec![Order::Stop {
                run: "r-run".into()
            }]
        );
        let q = kept_run(&b_state, "r-run").await;
        assert_eq!(q.status, "stopping");
        assert_eq!(q.stop_asked_ms, Some(NOW));
        let records = audit_records(&b_audit);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].kind, Kind::Stopped);
        assert_eq!(records[0].by.as_deref(), Some("owner@home-a.example.test"));
        assert_eq!(
            records[0].via,
            Some(pigeon_approvals::Via::Remote {
                platform: "home-a.example.test".into(),
                passkey: false
            })
        );
        // Asked again while it stops: answered, nothing ordered or audited again.
        let (status, _) = ask(&a, &owner, &web, REMOTE_RUN_STOP, run_body("r-run"), 3).await;
        assert_eq!(status, 200);
        assert!(b.take_orders().is_empty());
        assert_eq!(audit_records(&b_audit).len(), 1);

        // A running run is not abandoned; a stopped one is, once, audited as theirs.
        let (status, why) = ask(&a, &owner, &web, REMOTE_RUN_ABANDON, run_body("r-busy"), 4).await;
        assert_eq!(status, 409, "{why}");
        assert!(why["error"].as_str().unwrap().contains("stopped or idle"));
        assert_eq!(kept_run(&b_state, "r-busy").await.status, "running");
        let (status, v) = ask(
            &a,
            &owner,
            &web,
            REMOTE_RUN_ABANDON,
            run_body("r-stopped"),
            5,
        )
        .await;
        assert_eq!(status, 200, "{v}");
        assert_eq!(kept_run(&b_state, "r-stopped").await.status, "abandoned");
        let records = audit_records(&b_audit);
        assert!(
            records
                .iter()
                .any(|r| r.kind == Kind::Ended
                    && r.by.as_deref() == Some("owner@home-a.example.test"))
        );
        assert!(b.take_orders().is_empty());

        // A run home-b doesn't keep: said so.
        let (status, _) = ask(&a, &owner, &web, REMOTE_RUN_STOP, run_body("r-none"), 6).await;
        assert_eq!(status, 404);

        // A signed stop is taken once: replayed, it is the one refusal.
        let stop = signed_stop("r-busy", 7);
        assert_eq!(at_b(&b, FEDERATION_RUN_STOP, &stop).await, Some(200));
        assert_eq!(b.take_orders().len(), 1);
        assert_eq!(at_b(&b, FEDERATION_RUN_STOP, &stop).await, None);
        assert!(b.take_orders().is_empty());
        // A stop's assertion at abandon's path names another call: refused, nothing done.
        let stop = signed_stop("r-busy", 8);
        assert_eq!(at_b(&b, FEDERATION_RUN_ABANDON, &stop).await, Some(409));
        assert_eq!(kept_run(&b_state, "r-busy").await.status, "stopping");
        // A proposer key's or a session's route is not one: the run paths are federation's.
        assert!(crate::serve::headless_path(FEDERATION_RUN_STOP));
    });
}

#[test]
fn a_stop_from_a_space_that_is_not_an_approver_or_not_shared_with_is_refused() {
    pollster::block_on(async {
        let a_cfg = home_a_runs();
        let a_state = Memory::default();
        *a_state.now_ms.borrow_mut() = NOW;
        let owner = Owner::enrol(&a_state).await;
        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        for (rows, headless, said) in [
            // Shared with, but home-a's owner is not one of its approvers.
            (SHARE_RUNS, false, "is not one of the approvers"),
            // Approved by home-a's owner, but the runs are not shared with them.
            (SHARE, true, "web.console.imports is not shared"),
        ] {
            crate::LOGGED.with(|l| l.borrow_mut().clear());
            let b_cfg = home_b_runs(rows, headless);
            let (b_state, b_data, b_audit) =
                (Memory::default(), Memory::default(), Memory::default());
            *b_state.now_ms.borrow_mut() = NOW;
            fixtures(&b_state, &b_data).await;
            let mut b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
            b.content = Some(&b_data);
            b.audit = Some(&b_audit);
            let web = To::new(&b);
            let (status, why) = ask(&a, &owner, &web, REMOTE_RUN_STOP, run_body("r-run"), 2).await;
            assert_eq!(status, 502, "{why}");
            assert_eq!(
                at_b(&b, FEDERATION_RUN_STOP, &signed_stop("r-run", 9)).await,
                None
            );
            assert_eq!(kept_run(&b_state, "r-run").await.status, "running");
            assert!(b.take_orders().is_empty());
            assert!(audit_records(&b_audit).is_empty());
            let logged = crate::LOGGED.with(|l| l.borrow().join("\n"));
            assert_eq!(logged.matches(said).count(), 2, "{logged}");
        }

        // A console that does not read a space's imports does not ask about them.
        let b_cfg = home_b_runs(SHARE_RUNS, true);
        let b_state = Memory::default();
        let b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        let web = To::new(&b);
        let plain = config(
            "home-a",
            &record("home-a", "home-b", &public(&SECRET_B), ACCEPT),
            None,
        );
        let mut a = Console::new(&plain, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let (status, _) = ask(&a, &owner, &web, REMOTE_RUN_STOP, run_body("r-run"), 3).await;
        assert_eq!(status, 409);
        assert!(web.calls.borrow().is_empty());
        // Nor anyone not signed in.
        let body = serde_json::to_vec(&run_body("r-run")).unwrap();
        assert!(
            a.remote_run(&Who::Nobody, &post(REMOTE_RUN_STOP, &body), &web, &env(4))
                .await
                .is_none()
        );
    });
}

#[test]
fn an_approver_starts_a_run_from_the_form_and_continues_a_stopped_one_from_its_checkpoint() {
    pollster::block_on(async {
        let a_cfg = home_a_runs();
        let b_cfg = home_b_runs(SHARE_RUNS, true);
        let (a_state, b_state, b_data, b_audit) = (
            Memory::default(),
            Memory::default(),
            Memory::default(),
            Memory::default(),
        );
        *a_state.now_ms.borrow_mut() = NOW;
        *b_state.now_ms.borrow_mut() = NOW;
        fixtures(&b_state, &b_data).await;
        let owner = Owner::enrol(&a_state).await;
        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let mut b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        b.content = Some(&b_data);
        b.audit = Some(&b_audit);
        let web = To::new(&b);
        put_json(
            &b_state,
            crate::keys::LOCK,
            &pigeon_cloud_tokens::proposal::Lock::default(),
        )
        .await
        .unwrap();

        // Checked on home-b first: what it picks up and when it stops, nothing filed.
        let (status, checked) = ask(&a, &owner, &web, REMOTE_RUN_CHECK, form_body(), 2).await;
        assert_eq!(status, 200, "{checked}");
        let html = checked["html"].as_str().unwrap();
        assert!(
            html.contains("Picks up") && html.contains("dry run"),
            "{html}"
        );
        assert!(b_state.list(at::PROPOSALS).await.unwrap().is_empty());

        // Proposed: filed on home-b as proposed by home-a's owner, for them to approve.
        let (status, proposed) = ask(&a, &owner, &web, REMOTE_RUN_START, form_body(), 3).await;
        assert_eq!(status, 200, "{proposed}");
        let id = proposed["id"].as_str().unwrap().to_owned();
        let run = proposed["run"].as_str().unwrap().to_owned();
        let p = kept(&b_state, &id).await;
        assert_eq!(p.by, "owner@home-a.example.test");
        assert_eq!(p.status, Status::Pending);
        let w = p.write.as_ref().unwrap();
        assert_eq!(
            w.approvers.parties(),
            [pigeon_policy::Party::parse("owner:home-a@home-a.example.test").unwrap()]
        );
        let job: JobSpec = w.bundle.0[0].change_as().unwrap();
        assert_eq!((job.run.as_str(), job.dry_run), (run.as_str(), true));
        assert_eq!(job.dest.bucket, "home-b-data");
        assert_eq!(job.max_minutes, Some(30));

        // It is shared as a write, approved remotely with the passkey (F1), queued once.
        let reads = a.peer_reads(&web, &env(4)).await;
        let shown = reads[0].proposals.as_ref().unwrap();
        assert!(shown.iter().any(|q| q.id == id && q.write.is_some()));
        let (status, v) = approve(&a, &owner, &web, &target(&id, &p.digest, "write"), 1).await;
        assert_eq!(status, 200, "{v}");
        assert_eq!(b.take_queued(), vec![id.clone()]);
        let ran = b.run_approved(&env(60), &id).await.unwrap().expect("ran");
        assert_eq!(ran.status, pigeon_cloud_tokens::Status::Applied, "{ran:?}");
        assert!(runs(&b_state).contains(&run_key(&run)));
        assert!(b.run_approved(&env(61), &id).await.unwrap().is_none());
        assert_eq!(runs(&b_state).len(), 4);
        assert_eq!(kept_run(&b_state, &run).await.approved_by, "owner");

        // A stopped run continued from its checkpoint: proposed, approved, queued resuming.
        let (status, again) = ask(
            &a,
            &owner,
            &web,
            REMOTE_RUN_RESTART,
            run_body("r-stopped"),
            5,
        )
        .await;
        assert_eq!(status, 200, "{again}");
        assert_eq!(again["run"], "r-stopped-2");
        let id2 = again["id"].as_str().unwrap().to_owned();
        let p2 = kept(&b_state, &id2).await;
        assert_eq!(p2.by, "owner@home-a.example.test");
        let (status, v) = approve(&a, &owner, &web, &target(&id2, &p2.digest, "write"), 2).await;
        assert_eq!(status, 200, "{v}");
        assert_eq!(b.take_queued(), vec![id2.clone()]);
        b.run_approved(&env(62), &id2).await.unwrap().expect("ran");
        let q = kept_run(&b_state, "r-stopped-2").await;
        let resume = q.job.resume.as_ref().expect("it resumes");
        assert_eq!(resume.run, "r-stopped");
        assert_eq!(resume.checkpoint.after_key.as_deref(), Some(KEY));
        assert_eq!(resume.checkpoint.seq, 3);

        // A running run is not continued.
        let (status, _) = ask(&a, &owner, &web, REMOTE_RUN_RESTART, run_body("r-busy"), 6).await;
        assert_eq!(status, 409);
    });
}

/// home-b's selection, as damp-jazz's: the source, and its keys by `${…}` name.
const SELECTION: &str = r#"
[capabilities."buckets.hydrate"]
pin = "^0.5"
placement = "inline"

[capabilities."buckets.hydrate".options]
source = "backblaze:home-b"
endpoint = "https://s3.example.test"
region = "us-west-004"
bucket = "photos-b"
prefix = "2024/"
key_id = "${SOURCE_KEY_ID}"
secret = "${SOURCE_SECRET}"
"#;

/// home-b, headless, sharing its runs with home-a's owner and selecting `buckets.hydrate`.
fn home_b_selecting() -> Config {
    let shared = record(
        "home-b",
        "home-a",
        &public(&SECRET_A),
        &format!("{SHARE_RUNS}{SELECTION}"),
    );
    let settings =
        settings_with("home-b", APPROVER).replace("console = true", "console = \"headless\"");
    config_of("home-b", &shared, Some(FORWARD), &settings)
}

#[test]
fn an_approver_s_imports_view_has_the_space_s_tab_with_its_selection_and_runs() {
    pollster::block_on(async {
        let a_cfg = home_a_runs();
        let b_cfg = home_b_selecting();
        assert!(b_cfg.headless());
        let (a_state, b_state, b_data) = (Memory::default(), Memory::default(), Memory::default());
        *a_state.now_ms.borrow_mut() = NOW;
        *b_state.now_ms.borrow_mut() = NOW;
        fixtures(&b_state, &b_data).await;
        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        assert!(
            !a.selects_imports(),
            "home-a selects nothing: no tab of its own"
        );
        let mut b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        b.content = Some(&b_data);
        let web = To::new(&b);

        let reads = a.peer_reads(&web, &env(1)).await;
        assert!(reads[0].errors.is_empty(), "{:?}", reads[0].errors);
        let shared = reads[0].imports.as_ref().expect("imports");
        assert_eq!(
            shared.selection,
            Some(SharedSelection {
                pin: Some("^0.5".into()),
                account: "backblaze:home-b".into(),
                endpoint: "https://s3.example.test".into(),
                region: "us-west-004".into(),
                bucket: "photos-b".into(),
                prefix: "2024/".into(),
                into: Some("home-b-data".into()),
            })
        );
        assert_eq!(shared.runs.len(), 3);
        // The keys' names and the runs' paths and error text still never cross.
        let text = serde_json::to_string(&reads).unwrap();
        for never in [
            "SOURCE_KEY_ID",
            "SOURCE_SECRET",
            "${",
            KEY,
            "holiday",
            PREFIX,
            BUCKET,
            "appr-",
        ] {
            assert!(!text.contains(never), "{never} in {text}");
        }

        // What the page reads of it: its runs on the timeline (those that move under Running
        // now), each run's whole view for an old link, and New run's form filled from its
        // selection, the source read only.
        let (_, v) = json_of(&pigeon_web_console::host::peers_view(&reads, NOW));
        let running = v["running"].as_str().unwrap();
        assert_eq!(
            running.matches("data-remote-run-stop").count(),
            2,
            "{running}"
        );
        assert!(
            v["past"]
                .as_str()
                .unwrap()
                .contains("data-run=\"r-stopped\"")
        );
        let forms = v["forms"].as_str().unwrap();
        assert!(forms.contains("data-new-kind=\"hydration\" data-new-space=\"home-b\""));
        assert!(
            forms.contains(
                "value=\"backblaze:home-b\" autocomplete=\"off\" spellcheck=\"false\" readonly>"
            ),
            "{forms}"
        );
        assert!(forms.contains("photos-b"), "{forms}");
        let tab = &v["runs"]["home-b"];
        for run in ["r-run", "r-busy", "r-stopped"] {
            assert!(tab[run].is_string(), "{run}");
        }
    });
}

#[test]
fn a_start_proposed_from_the_filled_form_is_the_one_the_typed_form_files() {
    pollster::block_on(async {
        let a_cfg = home_a_runs();
        let b_cfg = home_b_selecting();
        let (a_state, b_state, b_data) = (Memory::default(), Memory::default(), Memory::default());
        *a_state.now_ms.borrow_mut() = NOW;
        *b_state.now_ms.borrow_mut() = NOW;
        let owner = Owner::enrol(&a_state).await;
        let mut a = Console::new(&a_cfg, &a_state, &a_state, &NoApi);
        a.trust_key = Some(trust_key(&SECRET_A));
        let mut b = Console::new(&b_cfg, &b_state, &b_state, &NoApi);
        b.content = Some(&b_data);
        let web = To::new(&b);

        // The form as the tab fills it from the shared selection, the editable fields then set
        // as F3's typed form sets them: the same form.
        let reads = a.peer_reads(&web, &env(1)).await;
        let sel = reads[0]
            .imports
            .as_ref()
            .unwrap()
            .selection
            .as_ref()
            .unwrap();
        let mut form = StartForm::from_shared(sel);
        form.dry_run = true;
        form.max_minutes = Some(30);
        form.reason = "a first look".into();
        let typed = form_body();
        assert_eq!(serde_json::to_value(&form).unwrap(), typed["form"]);
        let filled = json!({"platform": "home-b.example.test", "space": "home-b", "form": form});

        // Checked, then proposed from each: two proposals by home-a's owner, the same subject
        // but for the run id each mints.
        let (status, checked) = ask(&a, &owner, &web, REMOTE_RUN_CHECK, filled.clone(), 2).await;
        assert_eq!(status, 200, "{checked}");
        let mut subjects = Vec::new();
        for (body, seed) in [(filled, 3), (typed, 4)] {
            let (status, proposed) = ask(&a, &owner, &web, REMOTE_RUN_START, body, seed).await;
            assert_eq!(status, 200, "{proposed}");
            let p = kept(&b_state, proposed["id"].as_str().unwrap()).await;
            assert_eq!(p.by, "owner@home-a.example.test");
            let w = p.write.as_ref().unwrap();
            assert_eq!(w.bundle.0.len(), 1);
            let mut subject = w.bundle.0[0].clone();
            assert_eq!(
                subject.to,
                Address::new("home-b", pigeon_buckets_hydrate::NAME, "start")
            );
            assert_eq!(subject.change["run"], proposed["run"]);
            subject.change["run"] = json!("");
            subjects.push(subject);
        }
        assert_eq!(subjects[0], subjects[1]);
        let jobs: Vec<JobSpec> = subjects
            .iter()
            .map(|s| serde_json::from_value(s.change.clone()).unwrap())
            .collect();
        assert_eq!(jobs[0].dest.bucket, "home-b-data");
        assert_eq!(jobs[0].source.prefix(), "2024/");
    });
}
