//! The import's fixtures, its resume decisions, and a run resumed at every step.

use pigeon_buckets_import::{Import, Tools};

#[test]
fn fixtures() {
    pigeon_kit_testing::check_tools!(Tools, "fixtures/tools");
    pigeon_kit_testing::check_transcripts!(Import, "fixtures/runs");
    pigeon_kit_testing::check_snapshots!(Import, "fixtures/snapshots");
}

use pigeon_kit::machine::{Offered, Resume, decide_resume};
use pigeon_kit::{Env, Machine, Run, SchemaRange, Snapshot, Step, Version};
use serde_json::{Value, json};

const RUN: &str = "20261204-backblaze-home-a-example-source-bucket-0a1b2c";
const P: &str = "example/takeout-2025-12-29";
const A: &str = "a948904f2f0f479b8f8197694b30184b0d2ed1c1cd2a1ec0fb85d299a192a447";

const PLATFORM: &str = include_str!("../fixtures/snapshots/0.0.0/platform-stopped.snap");
const RECORDED: &str = include_str!("../fixtures/snapshots/0.1.0/staging-a.snap");

fn read(text: &str) -> Snapshot {
    serde_json::from_str(text).expect("a snapshot")
}

fn job() -> Value {
    json!({"run": RUN, "instance": "home-a",
      "source": {"kind": "s3", "account": "backblaze:home-a",
        "endpoint": "https://s3.us-west-004.backblazeb2.com", "region": "us-west-004",
        "bucket": "example-source-bucket", "prefix": format!("{P}/")},
      "dest": {"endpoint": "https://00000000000000000000000000000001.r2.cloudflarestorage.com",
        "bucket": "example-backup-bucket"}})
}

fn this() -> Offered {
    Offered::of::<Import>()
}

#[test]
fn a_platform_run_resumes_on_this_version_with_a_migration() {
    let s = read(PLATFORM);
    let now = Env::test().now_ms;
    assert_eq!(
        decide_resume(
            &s,
            None,
            &[this()],
            now,
            Some(pigeon_buckets_import::MAX_IDLE_MS)
        ),
        Resume::On {
            version: Version::new(0, 1, 0),
            migrate: true
        }
    );
    let run = Run::<Import>::resume(s).expect("it migrates");
    let state = run.snapshot();
    assert_eq!(state.schema, 2);
    assert_eq!(state.state["own"]["seq"], 3);
}

#[test]
fn a_recorded_run_resumes_without_a_migration() {
    let s = read(RECORDED);
    let now = Env::test().now_ms;
    assert_eq!(
        decide_resume(&s, None, &[this()], now, None),
        Resume::On {
            version: Version::new(0, 1, 0),
            migrate: false
        }
    );
}

#[test]
fn a_version_that_no_longer_reads_schema_one_strands_a_platform_run() {
    let s = read(PLATFORM);
    let later = Offered {
        version: Version::new(1, 0, 0),
        schema: 3,
        resumes: SchemaRange::new(2, 3),
    };
    let now = Env::test().now_ms;
    assert!(matches!(
        decide_resume(&s, None, &[later], now, None),
        Resume::Stranded(_)
    ));
    // Beside it, with the space pinned to the version that reads it, it resumes there.
    let pin = pigeon_kit::Requirement::parse("^0.1").expect("a requirement");
    assert_eq!(
        decide_resume(&s, Some(&pin), &[this(), later], now, None),
        Resume::On {
            version: Version::new(0, 1, 0),
            migrate: true
        }
    );
}

#[test]
fn an_idle_or_altered_snapshot_is_not_resumed_on_its_own() {
    let s = read(RECORDED);
    let week = pigeon_buckets_import::MAX_IDLE_MS;
    let late = s.at_ms + i64::try_from(week).expect("fits") + 1;
    assert!(matches!(
        decide_resume(&s, None, &[this()], late, Some(week)),
        Resume::Idle(_)
    ));
    let mut altered = s;
    altered.state["spent"]["writes"] = json!(0);
    altered.state["budget"]["writes"] = json!(1_000_000);
    assert!(matches!(
        decide_resume(&altered, None, &[this()], late, None),
        Resume::Corrupt(_)
    ));
}

#[test]
fn a_bad_schema_one_state_is_refused() {
    let s = Snapshot::new(
        "buckets.import",
        Version::new(0, 0, 0),
        1,
        json!({"job": job()}),
    );
    let Err(problems) = Run::<Import>::resume(s) else {
        panic!("a schema 1 state with no checkpoint resumed");
    };
    assert_eq!(problems.codes(), ["buckets.import.state"]);
}

/// The main path, with the run snapshotted and resumed before every answer: each resumed run
/// asks again for exactly what was pending, under the same keys.
#[test]
fn a_run_resumed_at_any_step_asks_again_under_the_same_keys() {
    let env = Env::test();
    let object = |k: &str, size: u64| json!({"key": format!("{P}/{k}"), "size": size, "etag": k, "last_modified": "2025-12-29T10:00:00Z"});
    let metrics = json!({"size": 12, "sha256": A, "mime": "text/plain", "kind": "text"});
    let outcomes = [
        json!({"reply": "done"}),
        json!({"answer": "listed", "objects": [object("a.txt", 12), object("b.txt", 12)]}),
        json!({"answer": "known"}),
        json!({"answer": "staged", "metrics": metrics}),
        json!({"answer": "head"}),
        json!({"reply": "done"}),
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
    let Step::Done(report) = asked else {
        panic!("the run did not end");
    };
    assert_eq!(report.counters.uploaded, 1);
    assert_eq!(report.counters.duplicates, 1);
}

#[test]
fn shards_split_keys_exactly_once() {
    let keys: Vec<String> = (0..200).map(|i| format!("{P}/{i}.jpg")).collect();
    let mut counts = [0u32; 3];
    for k in &keys {
        let s = pigeon_buckets_import::shard_of(k, 3);
        counts[usize::try_from(s).expect("fits")] += 1;
    }
    assert_eq!(counts.iter().sum::<u32>(), 200);
    assert!(counts.iter().all(|c| *c > 40), "{counts:?}");
    assert_eq!(pigeon_buckets_import::shard_of("anything", 1), 0);
}
