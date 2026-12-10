//! The import's fixtures, its resume decisions, and a run resumed at every step.

use pigeon_email_import::{Import, Tools};

#[test]
fn fixtures() {
    pigeon_kit_testing::check_tools!(Tools, "fixtures/tools");
    pigeon_kit_testing::check_transcripts!(Import, "fixtures/runs");
    pigeon_kit_testing::check_snapshots!(Import, "fixtures/snapshots");
}

use pigeon_kit::machine::{Offered, Resume, decide_resume};
use pigeon_kit::{Env, Machine, Run, SchemaRange, Snapshot, Step, Version};
use serde_json::{Value, json};

const RUN: &str = "email-home-a-0a1b2c";
const A: &str = "a948904f2f0f479b8f8197694b30184b0d2ed1c1cd2a1ec0fb85d299a192a447";

const RECORDED: &str = include_str!("../fixtures/snapshots/0.1.0/searching-inbox.snap");

fn read(text: &str) -> Snapshot {
    serde_json::from_str(text).expect("a snapshot")
}

fn job() -> Value {
    json!({"run": RUN, "space": "home-a", "account": "user@example.test",
           "source": {"kind": "imap", "preset": "fastmail", "selection": {"mailboxes": "inbox"}}})
}

fn this() -> Offered {
    Offered::of::<Import>()
}

#[test]
fn a_recorded_run_resumes_with_its_space_moved() {
    let s = read(RECORDED);
    assert_eq!(s.state["job"]["instance"], json!("home-a"));
    let now = Env::test().now_ms;
    assert_eq!(
        decide_resume(&s, None, &[this()], now, None),
        Resume::On {
            version: this().version,
            migrate: true
        }
    );
    let run = Run::<Import>::resume(s).expect("resumes");
    let job = &run.snapshot().state["job"];
    assert_eq!(job["space"], json!("home-a"));
    assert!(job.get("instance").is_none());
}

#[test]
fn a_version_that_no_longer_reads_schema_two_strands_a_recorded_run() {
    let s = read(RECORDED);
    let later = Offered {
        version: Version::new(1, 0, 0),
        schema: 4,
        resumes: SchemaRange::only(4),
    };
    let now = Env::test().now_ms;
    assert!(matches!(
        decide_resume(&s, None, &[later], now, None),
        Resume::Stranded(_)
    ));
    let pin = pigeon_kit::Requirement::parse("^0.3").expect("a requirement");
    assert_eq!(
        decide_resume(&s, Some(&pin), &[this(), later], now, None),
        Resume::On {
            version: this().version,
            migrate: true
        }
    );
}

#[test]
fn an_idle_or_altered_snapshot_is_not_resumed_on_its_own() {
    let s = read(RECORDED);
    let idle = pigeon_email_import::MAX_IDLE_MS;
    let late = s.at_ms + i64::try_from(idle).expect("fits") + 1;
    assert!(matches!(
        decide_resume(&s, None, &[this()], late, Some(idle)),
        Resume::Idle(_)
    ));
    let mut altered = s;
    altered.state["budget"]["writes"] = json!(1_000_000);
    assert!(matches!(
        decide_resume(&altered, None, &[this()], late, None),
        Resume::Corrupt(_)
    ));
}

#[test]
fn no_snapshot_holds_a_password() {
    let run = Run::<Import>::resume(read(RECORDED)).expect("resumes");
    let state = run.snapshot().state.to_string();
    assert!(!state.contains("password"), "{state}");
}

/// A run with a dropped connection, snapshotted and resumed before every answer: each resumed
/// run asks again for exactly what was pending, under the same keys.
#[test]
fn a_run_resumed_at_any_step_asks_again_under_the_same_keys() {
    let env = Env::test();
    let metrics = json!({"size": 12, "sha256": A, "mime": "message/rfc822", "kind": "email"});
    let mail = |reply: Value| json!({"answer": "mail", "reply": reply});
    let outcomes = [
        json!({"reply": "done"}),
        json!({"reply": "done"}),
        mail(json!({"reply": "listed", "mailboxes": [{"raw": "INBOX", "name": "INBOX"}]})),
        mail(json!({"reply": "examined", "exists": 2, "uid_validity": 9, "uid_next": 3})),
        mail(json!({"reply": "found", "uids": [1, 2]})),
        mail(json!({"reply": "sized", "uid": 1, "size": 12})),
        json!({"answer": "staged", "metrics": metrics}),
        json!({"answer": "head"}),
        json!({"reply": "done"}),
        json!({"reply": "failed", "problems": [{"code": "email.imap.closed", "message": "closed"}]}),
        json!({"reply": "done"}),
        json!({"reply": "done"}),
        mail(json!({"reply": "examined", "exists": 2, "uid_validity": 9, "uid_next": 3})),
        mail(json!({"reply": "sized", "uid": 2, "size": 12})),
        json!({"answer": "staged", "metrics": metrics}),
        json!({"reply": "done"}),
        json!({"reply": "done"}),
    ];
    let start = Import::load(json!({ "job": job() })).expect("a start");
    let mut run = Run::start(start, RUN, &env);
    let mut asked = run.step(&env, None);
    for o in outcomes {
        let Step::Do(effects) = &asked else {
            panic!("the run ended early");
        };
        let mut resumed = Run::<Import>::resume(run.snapshot()).expect("resumes");
        let Step::Do(again) = resumed.step(&env, None) else {
            panic!("the resumed run asks nothing");
        };
        assert_eq!(&again, effects);
        let o = serde_json::from_value(o).expect("an outcome");
        asked = run.step(&env, Some(o));
    }
    let Step::Done(receipt) = asked else {
        panic!("the run did not end: {asked:?}");
    };
    assert_eq!(receipt.report.counters.uploaded, 1);
    assert_eq!(receipt.report.counters.duplicates, 1);
    assert_eq!(receipt.folders[0].counts.examined, 2);
}
