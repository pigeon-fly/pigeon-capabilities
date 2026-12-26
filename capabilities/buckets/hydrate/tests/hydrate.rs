//! The import's fixtures, its resume decisions, and a run resumed at every step.

use pigeon_buckets_hydrate::{Import, Tools};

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
const B: &str = "2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae";

const RECORDED: &str = include_str!("../fixtures/snapshots/0.1.0/staging-a.snap");

fn read(text: &str) -> Snapshot {
    serde_json::from_str(text).expect("a snapshot")
}

fn job() -> Value {
    json!({"run": RUN, "space": "home-a",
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
fn a_recorded_run_resumes_with_its_space_moved() {
    let s = read(RECORDED);
    assert_eq!(s.state["job"]["instance"], json!("home-a"));
    // Recorded under the former name (plan.md S3): taken as this one's.
    assert_eq!(s.component, pigeon_buckets_hydrate::FORMER_NAME);
    let now = Env::test().now_ms;
    assert_eq!(
        decide_resume(&s, None, &[this()], now, None),
        Resume::On {
            version: this().version,
            migrate: true
        }
    );
    let run = Run::<Import>::resume(s).expect("resumes");
    assert_eq!(run.snapshot().component, pigeon_buckets_hydrate::NAME);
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
    // Beside it, with the space pinned to the version that reads it, it resumes there.
    let pin = pigeon_kit::Requirement::parse("^0.5").expect("a requirement");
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
    let week = pigeon_buckets_hydrate::MAX_IDLE_MS;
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
        let s = pigeon_buckets_hydrate::shard_of(k, 3);
        counts[usize::try_from(s).expect("fits")] += 1;
    }
    assert_eq!(counts.iter().sum::<u32>(), 200);
    assert!(counts.iter().all(|c| *c > 40), "{counts:?}");
    assert_eq!(pigeon_buckets_hydrate::shard_of("anything", 1), 0);
}

/// Up to 32 shards since 0.5.1 (plan.md V3), each a valid run id of its own; 33 refused.
#[test]
fn thirty_two_shards_are_split_and_thirty_three_refused() {
    let j: pigeon_buckets_hydrate::JobSpec = serde_json::from_value(job()).expect("a job");
    let jobs = j.shards(32).expect("32 shards");
    assert_eq!(jobs.len(), 32);
    assert_eq!(jobs[31].run, format!("{RUN}-s31"));
    assert!(
        jobs.iter()
            .all(|s| pigeon_content_manifest::valid_run(&s.run) && s.check().is_empty())
    );
    assert!(j.shards(33).is_err());
    let mut parent = j.clone();
    parent.shards = Some(32);
    assert!(parent.check().is_empty(), "{}", parent.check());
    parent.shards = Some(33);
    assert!(!parent.check().is_empty());
}

/// A start with `shards` (plan.md T4): checked (with `shard`, out of range, a parent id too
/// long for its shards' ids, or a budget smaller than the count: refused); split into its
/// shards with the approved bytes and writes adding up exactly, the full minutes each, and each
/// shard's own checkpoint when it continues a sharded run; never run whole.
#[test]
fn a_sharded_start_splits_its_budget_and_is_checked() {
    use pigeon_buckets_hydrate::{JobSpec, split};
    let mut v = job();
    v["shards"] = json!(4);
    v["max_bytes"] = json!(10);
    v["max_writes"] = json!(7);
    v["max_minutes"] = json!(90);
    let parent: JobSpec = serde_json::from_value(v.clone()).expect("a job");
    assert!(parent.check().is_empty(), "{}", parent.check());
    let jobs = parent.shards(4).expect("4 shards");
    let bytes: Vec<u64> = jobs.iter().filter_map(|j| j.max_bytes).collect();
    let writes: Vec<u64> = jobs.iter().filter_map(|j| j.max_writes).collect();
    assert_eq!(bytes, [3, 3, 2, 2]);
    assert_eq!(writes, [2, 2, 2, 1]);
    for (i, j) in jobs.iter().enumerate() {
        assert_eq!(j.run, format!("{RUN}-s{i}"));
        assert_eq!((j.shards, j.max_minutes), (None, Some(90)));
        assert_eq!(j.shard.as_ref().map(|s| s.parent.as_str()), Some(RUN));
        assert!(j.check().is_empty(), "{}", j.check());
        // A shard is not split again.
        assert!(j.shards(2).is_err());
    }
    for (total, n) in [(0, 3), (1, 8), (100, 7), (u64::MAX, 8)] {
        let sum = (0..n).fold(0u64, |a, i| a.saturating_add(split(total, n, i)));
        assert_eq!(sum, total, "{total} in {n}");
    }
    assert_eq!(parent.shards(1).expect("one").len(), 1);

    let refused = |f: &dyn Fn(&mut Value)| {
        let mut w = v.clone();
        f(&mut w);
        let j: JobSpec = serde_json::from_value(w).expect("a job");
        !j.check().is_empty()
    };
    assert!(refused(&|w| w["shards"] = json!(0)));
    assert!(refused(&|w| w["shards"] = json!(9)));
    assert!(refused(&|w| w["max_writes"] = json!(3)));
    assert!(refused(&|w| w["max_bytes"] = json!(2)));
    assert!(refused(&|w| w["run"] = json!("a".repeat(90))));
    assert!(refused(&|w| {
        w["shard"] = json!({"index": 0, "count": 2, "parent": RUN});
    }));
    // Named keys are sharded since 0.5.6: each shard names its own; at most `MAX_KEYS`.
    assert!(!refused(&|w| w["keys"] = json!([format!("{P}/a.txt")])));
    assert!(refused(&|w| w["keys"] = json!([""])));
    let many: Vec<String> = (0..=pigeon_buckets_hydrate::MAX_KEYS)
        .map(|i| format!("{P}/{i}"))
        .collect();
    assert!(refused(&|w| w["keys"] = json!(many)));
    assert!(refused(&|w| w["resumes"] = json!([])));
    assert!(!refused(&|w| w["shards"] = json!(1)));

    // A sharded run continuing another: each shard from its own checkpoint.
    let cp = |run: String, after: &str| json!({"run": run, "checkpoint": {"seq": 1, "after_key": after, "counters": {}}});
    let mut c = v.clone();
    c["run"] = json!(format!("{RUN}-2"));
    c["resumes"] = json!(
        (0..4)
            .map(|i| cp(format!("{RUN}-s{i}"), &format!("{P}/{i}")))
            .collect::<Vec<_>>()
    );
    let cont: JobSpec = serde_json::from_value(c).expect("a job");
    assert!(cont.check().is_empty(), "{}", cont.check());
    assert_eq!(cont.continues().as_deref(), Some(RUN));
    let jobs = cont.shards(4).expect("4 shards");
    for (i, j) in jobs.iter().enumerate() {
        assert_eq!(j.start_after(), Some(format!("{P}/{i}")));
        assert_eq!(
            j.resume.as_ref().map(|r| r.run.clone()),
            Some(format!("{RUN}-s{i}"))
        );
        assert!(j.resumes.is_none());
    }

    // The machine never runs the parent whole.
    let env = Env::test();
    let mut run = Run::start(Import::new(parent, Default::default()), RUN, &env);
    let mut asked = run.step(&env, None);
    for _ in 0..10 {
        let Step::Do(effects) = &asked else {
            break;
        };
        // It lists nothing and stages nothing: it only records that it failed.
        assert!(
            !format!("{effects:?}").contains("List") && !format!("{effects:?}").contains("Stage"),
            "{effects:?}"
        );
        asked = run.step(
            &env,
            Some(serde_json::from_value(json!({"reply": "done"})).expect("an outcome")),
        );
    }
    let Step::Done(report) = asked else {
        panic!("a sharded job ends at once");
    };
    assert!(
        report
            .error
            .as_deref()
            .is_some_and(|e| e.contains("runs as its shards")),
        "{:?}",
        report.error
    );
}

/// The person stops a run while an object's put is in flight: the put finishes, the part and
/// checkpoint are written after it, and the run ends `stopped`, not for its budget, before
/// the next object or page.
#[test]
fn a_run_stopped_mid_page_ends_after_the_object_in_hand() {
    let env = Env::test();
    let object = |k: &str, size: u64| json!({"key": format!("{P}/{k}"), "size": size, "etag": k, "last_modified": "2025-12-29T10:00:00Z"});
    let metrics = json!({"size": 12, "sha256": A, "mime": "text/plain", "kind": "text"});
    let outcomes = [
        json!({"reply": "done"}),
        json!({"answer": "listed", "objects": [object("a.txt", 12), object("b.txt", 12)], "next": "token-2"}),
        json!({"answer": "known"}),
        json!({"answer": "staged", "metrics": metrics}),
        json!({"answer": "head"}),
    ];
    let start = Import::load(json!({ "job": job() })).expect("a start");
    let mut run = Run::start(start, RUN, &env);
    let mut asked = run.step(&env, None);
    for o in outcomes {
        let o = serde_json::from_value(o).expect("an outcome");
        asked = run.step(&env, Some(o));
    }
    let Step::Do(put) = &asked else {
        panic!("the run asks nothing");
    };
    assert_eq!(
        serde_json::to_value(&put[0].effect).expect("json")["effect"],
        "put"
    );
    run.machine.stop_now();
    // Stopping survives a snapshot: the resumed run asks the put again, then stops.
    let mut run = Run::<Import>::resume(run.snapshot()).expect("resumes");
    let Step::Do(again) = run.step(&env, None) else {
        panic!("the resumed run asks nothing");
    };
    assert_eq!(&again, put);
    let done = serde_json::from_value(json!({"reply": "done"})).expect("an outcome");
    let Step::Do(flush) = run.step(&env, Some(done)) else {
        panic!("the run did not flush");
    };
    let flush: Vec<Value> = flush
        .iter()
        .map(|k| serde_json::to_value(&k.effect).expect("json"))
        .collect();
    assert_eq!(flush.len(), 4, "{flush:?}");
    assert_eq!(flush[0]["effect"], "write");
    assert_eq!(flush[3]["effect"], "progress", "progress at every flush");
    assert_eq!(flush[3]["done"], 1, "the objects decided so far");
    assert_eq!(flush[1]["file"], "checkpoint");
    assert_eq!(flush[1]["value"]["after_key"], format!("{P}/a.txt"));
    let done = serde_json::from_value(json!({"reply": "done"})).expect("an outcome");
    let Step::Do(end) = run.step(&env, Some(done)) else {
        panic!("the run did not report");
    };
    let end: Vec<Value> = end
        .iter()
        .map(|k| serde_json::to_value(&k.effect).expect("json"))
        .collect();
    assert_eq!(end[0]["value"]["state"], "stopped");
    let done = serde_json::from_value(json!({"reply": "done"})).expect("an outcome");
    let Step::Done(report) = run.step(&env, Some(done)) else {
        panic!("the run did not end");
    };
    let report = serde_json::to_value(&report).expect("json");
    assert_eq!(report["state"], "stopped");
    assert!(report.get("budget_spent").is_none_or(|b| b == false));
    assert_eq!(report["counters"]["uploaded"], 1);
}

/// A run's `seen` stays at most `SEEN_MAX`, a snapshot that holds more (recorded before the
/// bound) included: the next object stored lets the smallest go.
#[test]
fn the_seen_set_is_bounded() {
    let env = Env::test();
    let max = pigeon_buckets_hydrate::SEEN_MAX;
    let seen: Vec<String> = (0..max + 10).map(|i| format!("{i:064x}")).collect();
    let mut j = job();
    j["keys"] = json!([format!("{P}/a.txt")]);
    let start = Import::load(json!({ "job": j })).expect("a start");
    let mut run = Run::start(start, RUN, &env);
    let _ = run.step(&env, None);
    run.machine.seen = seen.into_iter().collect();
    let metrics = json!({"size": 12, "sha256": A, "mime": "text/plain", "kind": "text"});
    for o in [
        json!({"reply": "done"}),
        json!({"answer": "probed", "objects": [{"key": format!("{P}/a.txt"), "size": 12, "etag": "e1", "last_modified": ""}]}),
        json!({"answer": "known"}),
        json!({"answer": "staged", "metrics": metrics}),
        json!({"answer": "head"}),
        json!({"reply": "done"}),
    ] {
        let o = serde_json::from_value(o).expect("an outcome");
        let _ = run.step(&env, Some(o));
    }
    assert_eq!(run.machine.seen.len(), max);
    assert!(run.machine.seen.contains(A), "the newest is kept");
    let saved = run.snapshot().state["seen"].as_array().expect("seen").len();
    assert_eq!(saved, max);
}

/// Where the time goes (plan.md T0): the host's measures add up across a snapshot and are in
/// the running status and the report, with the objects over one part and the pace; a host
/// that measures nothing writes no timings but those the run counts itself.
#[test]
fn timings_add_up_across_a_snapshot_and_reach_the_status_and_the_report() {
    let env = Env::test();
    let big = pigeon_buckets_hydrate::SINGLE_MAX + 1;
    let object = |k: &str, size: u64| json!({"key": format!("{P}/{k}"), "size": size, "etag": k, "last_modified": "2025-12-29T10:00:00Z"});
    let start = Import::load(json!({ "job": job() })).expect("a start");
    let mut run = Run::start(start, RUN, &env);
    let Step::Do(first) = run.step(&env, None) else {
        panic!("nothing asked");
    };
    let names: Vec<&str> = first
        .iter()
        .filter_map(|k| match &k.effect {
            pigeon_buckets_hydrate::Effect::Ask(a) => Some(a.name()),
            _ => None,
        })
        .collect();
    assert_eq!(names, ["record", "record"]);
    assert!(
        run.snapshot().state.get("timings").is_none(),
        "nothing measured, nothing kept"
    );
    run.machine.timed("record", 5, 300);
    let done = || serde_json::from_value(json!({"reply": "done"})).expect("an outcome");
    run.step(&env, Some(done()));
    run.machine.timed("list", 900, 40_000);
    // A snapshot keeps them: the next slice adds to them.
    let mut run = Run::<Import>::resume(run.snapshot()).expect("resumes");
    assert_eq!(run.machine.timings.effects["list"].ms, 900);
    let listed = json!({"answer": "listed", "objects": [object("a.txt", 12), object("big.bin", big)], "next": "token-2"});
    run.step(
        &env,
        Some(serde_json::from_value(listed).expect("an outcome")),
    );
    run.step(
        &env,
        Some(serde_json::from_value(json!({"answer": "known"})).expect("known")),
    );
    run.machine.timed("stage", 700, 12);
    let metrics = json!({"size": 12, "sha256": A, "mime": "text/plain", "kind": "text"});
    run.step(
        &env,
        Some(
            serde_json::from_value(json!({"answer": "staged", "metrics": metrics}))
                .expect("staged"),
        ),
    );
    run.step(
        &env,
        Some(serde_json::from_value(json!({"answer": "head"})).expect("head")),
    );
    run.machine.timed("put", 300, 12);
    let Step::Do(_) = run.step(&env, Some(done())) else {
        panic!("big.bin not staged");
    };
    let big_metrics = json!({"size": big, "sha256": "b".repeat(64), "mime": "application/octet-stream", "kind": "other"});
    run.machine.timed("stage", 4_000, big);
    run.step(
        &env,
        Some(
            serde_json::from_value(json!({"answer": "staged", "metrics": big_metrics}))
                .expect("staged"),
        ),
    );
    run.step(
        &env,
        Some(serde_json::from_value(json!({"answer": "head"})).expect("head")),
    );
    run.machine.timed("put", 5_000, big);
    let later = Env {
        now_ms: env.now_ms + 10_000,
        ..env.clone()
    };
    let Step::Do(flush) = run.step(&later, Some(done())) else {
        panic!("no flush");
    };
    let flush: Vec<Value> = flush
        .iter()
        .map(|k| serde_json::to_value(&k.effect).expect("json"))
        .collect();
    let status = flush
        .iter()
        .find(|e| e["file"] == "status")
        .expect("a running status at the flush");
    let t = &status["value"]["timings"];
    assert_eq!(t["effects"]["stage"]["count"], 2, "{t}");
    assert_eq!(t["effects"]["stage"]["ms"], 4_700);
    assert_eq!(t["effects"]["list"]["bytes"], 40_000);
    assert_eq!(
        (t["objects"].as_u64(), t["large_objects"].as_u64()),
        (Some(2), Some(1))
    );
    assert_eq!(t["large_bytes"].as_u64(), Some(big));
    assert_eq!(t["bytes_read"].as_u64(), Some(12 + big));
    assert_eq!(t["objects_per_s"].as_f64(), Some(0.2));
    let progress = flush.last().expect("effects");
    assert_eq!(
        (progress["effect"].as_str(), progress["done"].as_u64()),
        (Some("progress"), Some(2))
    );
    let Step::Do(list) = run.step(&later, Some(done())) else {
        panic!("no next page");
    };
    assert!(
        matches!(&list[0].effect, pigeon_buckets_hydrate::Effect::Ask(a) if a.name() == "list")
    );
    run.step(
        &later,
        Some(serde_json::from_value(json!({"answer": "listed", "objects": []})).expect("listed")),
    );
    let Step::Done(report) = run.step(&later, Some(done())) else {
        panic!("the run did not end");
    };
    let t = pigeon_content_manifest::Timings::of(report.timings.as_ref())
        .expect("timings in the report");
    assert_eq!(t.effects["put"].count, 2);
    assert_eq!(t.large_objects, 1);
}

/// A rate kept in the run's state reads back from the snapshot's text as the same number, so
/// a run resumed with a status or report pending is not `snapshot.corrupt`.
#[test]
fn rates_in_the_state_read_back_the_same() {
    let mut off = 0;
    for n in (1..20_000u64).map(|i| i * 7_919) {
        for ms in [1_234i64, 59_999, 3_600_001] {
            let x = pigeon_content_manifest::rate(n, ms);
            let back = |x: f64| -> f64 {
                let text = serde_json::to_string(&json!({ "r": x })).expect("json");
                let v: Value = serde_json::from_str(&text).expect("parses");
                v["r"].as_f64().expect("a number")
            };
            if back(x) != x {
                off += 1;
            }
            let s = pigeon_buckets_hydrate::steady(x);
            assert_eq!(back(s), s, "{x}");
            assert!((s - x).abs() <= 0.0005 + f64::EPSILON * x.abs(), "{x} {s}");
        }
    }
    assert!(off > 0, "the parser is exact now: steady may go");
}

// The window (plan.md V1).

use pigeon_buckets_hydrate::{Answer, Answered, Ask, Effect, Outcome};
use pigeon_kit::machine::{Common, Reply};
use std::collections::{BTreeMap, BTreeSet};

/// A source and a content bucket as plain maps, answering a run as a host would: `objects`
/// (key, size, bytes' digest), the keys the index knows unchanged, and the blobs there.
struct Fake {
    objects: Vec<(String, u64, String)>,
    known: BTreeMap<String, Value>,
    /// What the index knows of keys in another bucket than the source (0.5.7), by bucket.
    known_in: BTreeMap<String, BTreeMap<String, Value>>,
    /// Every lookup asked: its bucket and how many keys.
    lookups: Vec<(String, usize)>,
    blobs: BTreeSet<String>,
    listed: bool,
    parts: Vec<String>,
    checkpoints: Vec<Value>,
    probed: u32,
    staged: Vec<(String, u64)>,
    puts: Vec<(String, bool)>,
    records: Vec<(pigeon_buckets_hydrate::File, Value)>,
}

impl Fake {
    fn new(objects: Vec<(String, u64, String)>) -> Fake {
        Fake {
            objects,
            known: BTreeMap::new(),
            known_in: BTreeMap::new(),
            lookups: Vec::new(),
            blobs: BTreeSet::new(),
            listed: false,
            parts: Vec::new(),
            checkpoints: Vec::new(),
            probed: 0,
            staged: Vec::new(),
            puts: Vec::new(),
            records: Vec::new(),
        }
    }

    fn answer(&mut self, ask: &Ask) -> Outcome {
        let done = Outcome::Reply(Reply::Done);
        let a = |v: Value| Outcome::Answer(serde_json::from_value(v).expect("an answer"));
        match ask {
            Ask::List { .. } => {
                self.listed = true;
                let objects: Vec<Value> = self
                    .objects
                    .iter()
                    .map(|(k, size, _)| json!({"key": k, "size": size, "etag": format!("e-{k}"), "last_modified": "2025-12-29T10:00:00Z"}))
                    .collect();
                a(json!({"answer": "listed", "objects": objects}))
            }
            Ask::Probe { keys, .. } => {
                self.probed += 1;
                let objects: Vec<Value> = self
                    .objects
                    .iter()
                    .filter(|(k, _, _)| keys.contains(k))
                    .map(|(k, size, _)| json!({"key": k, "size": size, "etag": format!("e-{k}"), "last_modified": "2025-12-29T10:00:00Z"}))
                    .collect();
                a(json!({"answer": "probed", "objects": objects}))
            }
            Ask::Lookup { bucket, keys, .. } => {
                self.lookups.push((bucket.clone(), keys.len()));
                let index = if bucket == "example-source-bucket" {
                    &self.known
                } else {
                    self.known_in.entry(bucket.clone()).or_default()
                };
                let known: BTreeMap<&String, &Value> = keys
                    .iter()
                    .filter_map(|k| index.get(k).map(|v| (k, v)))
                    .collect();
                a(json!({"answer": "known", "known": known}))
            }
            Ask::Stage {
                key, size: asked, ..
            } => {
                self.staged.push((key.clone(), *asked));
                let (_, size, sha) = self.objects.iter().find(|o| &o.0 == key).expect("listed");
                a(
                    json!({"answer": "staged", "metrics": {"size": size, "sha256": sha, "mime": "text/plain", "kind": "text"}}),
                )
            }
            Ask::Head { key } => match self.blobs.contains(key) {
                true => {
                    let sha = key.rsplit('/').next().expect("a digest");
                    let size = self.objects.iter().find(|o| o.2 == sha).map_or(0, |o| o.1);
                    a(json!({"answer": "head", "head": {"size": size, "sha256": sha}}))
                }
                false => a(json!({"answer": "head"})),
            },
            Ask::Put { key, multipart, .. } => {
                self.puts.push((key.clone(), *multipart));
                self.blobs.insert(key.clone());
                done
            }
            Ask::Write { body, .. } => {
                self.parts.push(body.clone());
                done
            }
            Ask::Record { file, value, .. } => {
                self.records.push((*file, value.clone()));
                if *file == pigeon_buckets_hydrate::File::Checkpoint {
                    self.checkpoints.push(value.clone());
                }
                done
            }
            Ask::Open { .. } | Ask::Directory { .. } | Ask::StageMember { .. } => {
                panic!("no zips here")
            }
        }
    }

    /// One batch as one object at a time's host answers it: the last answer, or done.
    fn batch(&mut self, effects: &[Effect]) -> Outcome {
        let mut last = Outcome::Reply(Reply::Done);
        for e in effects {
            if let Effect::Ask(ask) = e {
                let o = self.answer(ask);
                if matches!(o, Outcome::Answer(_)) {
                    last = o;
                }
            }
        }
        last
    }
}

fn digest(n: u32) -> String {
    format!("{n:064x}")
}

/// A page of `n` small objects; every fifth has the bytes of the one before it, and the
/// index knows `p/007.txt` unchanged.
fn page(n: u32) -> Fake {
    let objects = (0..n)
        .map(|i| {
            let bytes = if i % 5 == 4 { i - 1 } else { i };
            (
                format!("{P}/{i:03}.txt"),
                10 + u64::from(bytes),
                digest(bytes + 1),
            )
        })
        .collect();
    let mut f = Fake::new(objects);
    let k = format!("{P}/007.txt");
    f.known.insert(k.clone(), json!({"etag": format!("e-{k}"), "size": 17, "sha256": digest(8), "mime": "text/plain", "kind": "text"}));
    f
}

/// Runs `job` of `width` over `fake` to its end. The window's effects are answered `order`ed:
/// as many as `at_once` at a time, from the front (or the back). Answers the receipt and the
/// rounds (batches the host waited on).
fn drive(
    fake: &mut Fake,
    job: Value,
    width: u32,
    at_once: usize,
    from_back: bool,
) -> (pigeon_content_manifest::Report, u32) {
    let env = Env::test();
    let start = match job.get("job") {
        Some(_) => job,
        None => json!({ "job": job }),
    };
    let mut m = Import::load(start).expect("a start");
    m.set_width(width);
    let mut run = Run::start(m, RUN, &env);
    let mut outcome = None;
    let mut pending: Vec<Ask> = Vec::new();
    let mut rounds = 0u32;
    for _ in 0..100_000 {
        let step = run.step(&env, outcome.take());
        match step {
            Step::Done(r) => {
                assert!(pending.is_empty());
                return (r, rounds);
            }
            Step::Wait => panic!("the run waits"),
            Step::Do(keyed) => {
                let effects: Vec<Effect> = keyed.into_iter().map(|k| k.effect).collect();
                if run.machine.in_window() {
                    pending.extend(effects.into_iter().map(|e| match e {
                        Effect::Ask(a) => a,
                        Effect::Common(c) => panic!("the window asks {c:?}"),
                    }));
                    assert!(
                        pending.len() <= width as usize,
                        "{} in flight",
                        pending.len()
                    );
                    let n = at_once.min(pending.len());
                    let now: Vec<Ask> = if from_back {
                        pending.split_off(pending.len() - n)
                    } else {
                        pending.drain(..n).collect()
                    };
                    rounds += 1;
                    let each = now
                        .into_iter()
                        .map(|ask| Answered {
                            outcome: fake.answer(&ask),
                            ask,
                        })
                        .collect();
                    outcome = Some(Outcome::Answer(Answer::Each { each }));
                } else {
                    assert!(pending.is_empty(), "a batch beside the window's");
                    if effects.iter().any(|e| {
                        matches!(e, Effect::Ask(a) if matches!(a, Ask::Stage { .. } | Ask::Head { .. } | Ask::Put { .. }))
                    }) {
                        rounds += 1;
                    }
                    assert!(
                        effects
                            .iter()
                            .all(|e| !matches!(e, Effect::Common(Common::Sleep { .. })))
                    );
                    outcome = Some(fake.batch(&effects));
                }
            }
        }
    }
    panic!("the run did not end");
}

fn lines(fake: &Fake) -> Vec<Value> {
    fake.parts
        .iter()
        .flat_map(|b| {
            b.lines()
                .map(|l| serde_json::from_str::<Value>(l).expect("a line"))
        })
        .collect()
}

/// A scan (plan.md V0) only lists, whatever the window's width (plan.md V1): no window, no
/// object read or written, no manifest line.
#[test]
fn a_scan_with_a_window_only_lists() {
    let mut j = job();
    j["scan"] = json!(true);
    let mut wide = page(40);
    let (r, rounds) = drive(&mut wide, j.clone(), 8, 8, false);
    assert_eq!(rounds, 0, "nothing read, staged or put");
    assert!(lines(&wide).is_empty());
    assert_eq!(r.scan.as_ref().map(|s| s.objects), Some(40));
    let mut one = page(40);
    let (r1, _) = drive(&mut one, j, 1, 1, false);
    assert_eq!(json!(r1.scan), json!(r.scan));
}

#[test]
fn a_window_of_eight_records_what_one_at_a_time_does_in_a_fifth_of_the_rounds() {
    let mut one = page(40);
    let (r1, rounds1) = drive(&mut one, job(), 1, 1, false);
    let mut eight = page(40);
    let (r8, rounds8) = drive(&mut eight, job(), 8, 8, false);
    assert_eq!(
        lines(&one),
        lines(&eight),
        "the same lines, in the same order"
    );
    assert_eq!(one.checkpoints, eight.checkpoints);
    assert_eq!(json!(r1), json!(r8));
    assert_eq!(r1.counters.listed, 40);
    assert_eq!(r1.counters.unchanged, 1);
    assert!(r1.counters.duplicates >= 7, "{:?}", r1.counters);
    assert!(rounds8 * 5 < rounds1, "{rounds8} rounds against {rounds1}");
}

#[test]
fn objects_answered_out_of_order_are_recorded_in_listing_order() {
    // Distinct bytes, so the order of decisions cannot change a verdict.
    let objects: Vec<(String, u64, String)> = (0..30)
        .map(|i| (format!("{P}/{i:03}.txt"), 10, digest(i + 1)))
        .collect();
    let mut one = Fake::new(objects.clone());
    drive(&mut one, job(), 1, 1, false);
    for at_once in [1, 3] {
        let mut eight = Fake::new(objects.clone());
        drive(&mut eight, job(), 8, at_once, true);
        assert_eq!(
            lines(&one),
            lines(&eight),
            "answered {at_once} at a time, last first"
        );
        // Each checkpoint follows only objects decided with everything before them.
        let keys: Vec<String> = lines(&eight)
            .iter()
            .map(|l| l["origin"]["key"].as_str().unwrap().to_owned())
            .collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
    }
}

#[test]
fn a_shard_s_window_holds_only_its_own_keys_and_its_checkpoint_passes_the_others() {
    let mut fake = page(60);
    let mut j = job();
    j["shard"] = json!({"index": 1, "count": 3, "parent": "20261204-backblaze-home-a-example-source-bucket"});
    let (one, _) = drive(&mut page(60), j.clone(), 1, 1, false);
    let (r, _) = drive(&mut fake, j, 8, 2, true);
    assert_eq!(json!(one.counters), json!(r.counters));
    let last = fake.checkpoints.last().expect("a checkpoint");
    assert_eq!(last["after_key"], json!(format!("{P}/059.txt")));
}

#[test]
fn a_window_spends_its_write_budget_as_one_at_a_time_does() {
    let start = json!({"job": job(), "budget": {"writes": 3}});
    let mut one = page(40);
    let (r1, _) = drive(&mut one, start.clone(), 1, 1, false);
    let mut eight = page(40);
    let (r8, _) = drive(&mut eight, start.clone(), 8, 3, false);
    assert!(r1.budget_spent && r8.budget_spent);
    assert_eq!(r8.counters.uploaded, 3);
    assert_eq!(json!(r1.counters), json!(r8.counters));
    assert_eq!(lines(&one), lines(&eight));
    assert_eq!(one.checkpoints.last(), eight.checkpoints.last());
    assert_eq!(eight.blobs.len(), 3, "no write past the budget");
    // Answered last first, the writes go to later objects first: never past the budget, and
    // only objects with every one before them decided are recorded (a later run finds the
    // others' blobs).
    let mut back = page(40);
    let (r, _) = drive(&mut back, start, 8, 3, true);
    assert!(r.budget_spent && back.blobs.len() <= 3 && r.counters.uploaded <= 3);
    let recorded = lines(&back);
    let last = back
        .checkpoints
        .last()
        .map_or(Value::Null, |c| c["after_key"].clone());
    assert_eq!(
        recorded
            .last()
            .map_or(Value::Null, |l| l["origin"]["key"].clone()),
        last
    );
}

#[test]
fn a_run_recorded_with_one_object_in_hand_resumes_as_a_window_of_one_then_widens() {
    let s = read(include_str!("../fixtures/snapshots/0.4.2/heading.snap"));
    assert_eq!(s.version, Version::new(0, 4, 2));
    assert!(s.state.get("window").is_none() && s.state["current"].is_object());
    let env = Env::test();
    let mut run = Run::<Import>::resume(s).expect("resumes");
    run.machine.set_width(8);
    let Step::Do(again) = run.step(&env, None) else {
        panic!("asks nothing");
    };
    assert_eq!(json!(again[0].effect)["effect"], json!("head"));
    assert!(!run.machine.in_window(), "the object in hand goes on alone");
    let head = serde_json::from_value(json!({"answer": "head"})).unwrap();
    let Step::Do(put) = run.step(&env, Some(head)) else {
        panic!()
    };
    assert_eq!(json!(put[0].effect)["effect"], json!("put"));
    let Step::Do(stages) = run.step(&env, Some(Outcome::Reply(Reply::Done))) else {
        panic!()
    };
    // Then the rest of the page at once.
    assert!(run.machine.in_window());
    let keys: Vec<Value> = stages
        .iter()
        .map(|k| json!(k.effect)["key"].clone())
        .collect();
    assert_eq!(
        keys,
        ["b.txt", "c.txt", "d.txt"]
            .map(|k| json!(format!("{P}/{k}")))
            .to_vec()
    );
    // A resumed window asks again for every effect under way.
    let saved = run.snapshot();
    assert!(saved.state["window"].is_array() && saved.state["current"].is_null());
    let mut resumed = Run::<Import>::resume(saved).expect("resumes");
    let Step::Do(asked) = resumed.step(&env, None) else {
        panic!()
    };
    assert_eq!(asked, stages);
    // c.txt and d.txt hold a.txt's and b.txt's bytes: c is seen (a is decided), d waits
    // for b, then is seen too.
    let staged = |k: &str, size: u64, sha: &str| Answered {
        ask: match &stages
            .iter()
            .find(|s| json!(s.effect)["key"] == json!(format!("{P}/{k}")))
            .unwrap()
            .effect
        {
            Effect::Ask(a) => a.clone(),
            _ => unreachable!(),
        },
        outcome: Outcome::Answer(Answer::Staged {
            metrics: serde_json::from_value(
                json!({"size": size, "sha256": sha, "mime": "text/plain", "kind": "text"}),
            )
            .unwrap(),
        }),
    };
    let each = vec![
        staged("d.txt", 3, B),
        staged("c.txt", 12, A),
        staged("b.txt", 3, B),
    ];
    let Step::Do(next) = run.step(&env, Some(Outcome::Answer(Answer::Each { each }))) else {
        panic!()
    };
    assert_eq!(next.len(), 1, "only d.txt's twin is asked: {next:?}");
    let Effect::Ask(head @ Ask::Head { .. }) = next[0].effect.clone() else {
        panic!()
    };
    let each = vec![Answered {
        ask: head,
        outcome: serde_json::from_value(json!({"answer": "head"})).unwrap(),
    }];
    let Step::Do(next) = run.step(&env, Some(Outcome::Answer(Answer::Each { each }))) else {
        panic!()
    };
    let Effect::Ask(put @ Ask::Put { .. }) = next[0].effect.clone() else {
        panic!("{next:?}")
    };
    let each = vec![Answered {
        ask: put,
        outcome: Outcome::Reply(Reply::Done),
    }];
    let Step::Do(flush) = run.step(&env, Some(Outcome::Answer(Answer::Each { each }))) else {
        panic!()
    };
    let Effect::Ask(Ask::Write { body, .. }) = &flush[0].effect else {
        panic!("{flush:?}")
    };
    let verdicts: Vec<(String, String)> = body
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .map(|l| {
            (
                l["origin"]["key"].as_str().unwrap().to_owned(),
                l["verdict"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        verdicts,
        [
            ("a.txt", "upload"),
            ("b.txt", "upload"),
            ("c.txt", "duplicate"),
            ("d.txt", "duplicate")
        ]
        .map(|(k, v)| (format!("{P}/{k}"), v.to_owned()))
        .to_vec()
    );
}

#[test]
fn a_failed_effect_in_the_window_pauses_its_object_only() {
    let env = Env::test();
    let mut fake = page(6);
    let mut m = Import::load(json!({ "job": job() })).expect("a start");
    m.set_width(4);
    let mut run = Run::start(m, RUN, &env);
    let mut outcome = None;
    let mut failed = false;
    let mut slept = 0;
    let mut env = env;
    for _ in 0..1000 {
        match run.step(&env, outcome.take()) {
            Step::Done(r) => {
                assert_eq!(r.counters.listed, 6);
                assert_eq!(r.counters.failed, 0);
                assert_eq!(slept, 0, "the others kept it busy");
                // Counted as the object in hand's would be (plan.md V0): a retry of `stage`
                // with its code, and the pause before it, though no `sleep` was asked.
                let t = &run.machine.timings;
                assert_eq!(
                    (t.effects["stage"].retries, t.effects["stage"].failed),
                    (1, 0)
                );
                assert_eq!(t.problems["example.fail"], 1);
                assert_eq!(t.retry_sleep_ms, pigeon_buckets_hydrate::BACKOFF_MS[0]);
                let reported = r.timings.expect("timings reported");
                assert_eq!(reported["effects"]["stage"]["retries"], 1, "{reported}");
                return;
            }
            Step::Wait => panic!(),
            Step::Do(keyed) => {
                let effects: Vec<Effect> = keyed.into_iter().map(|k| k.effect).collect();
                if !run.machine.in_window() {
                    if let [Effect::Common(Common::Sleep { ms })] = effects.as_slice() {
                        slept += 1;
                        env = env.with_now(env.now_ms + i64::try_from(*ms).unwrap());
                    }
                    outcome = Some(fake.batch(&effects));
                    continue;
                }
                let each = effects
                    .into_iter()
                    .map(|e| {
                        let Effect::Ask(ask) = e else { panic!() };
                        let outcome = if !failed && matches!(ask, Ask::Stage { .. }) {
                            failed = true;
                            Outcome::Reply(Reply::Failed {
                                problems: pigeon_kit::Problems::one(pigeon_kit::Problem::error(
                                    pigeon_kit::problem::Code::new("example.fail"),
                                    "once",
                                )),
                            })
                        } else {
                            fake.answer(&ask)
                        };
                        Answered { ask, outcome }
                    })
                    .collect();
                // Time moves on while the others go on: the pause ends.
                env = env.with_now(env.now_ms + 1_000);
                outcome = Some(Outcome::Answer(Answer::Each { each }));
            }
        }
    }
    panic!("the run did not end");
}

#[test]
fn objects_of_the_same_bytes_in_one_window_are_decided_one_after_the_other() {
    let objects: Vec<(String, u64, String)> = (0..12)
        .map(|i| (format!("{P}/same-{i:02}.txt"), 15, digest(1)))
        .collect();
    let mut one = Fake::new(objects.clone());
    let (r1, _) = drive(&mut one, job(), 1, 1, false);
    for (at_once, back) in [(8, false), (3, true), (1, true)] {
        let mut eight = Fake::new(objects.clone());
        let (r8, _) = drive(&mut eight, job(), 8, at_once, back);
        assert_eq!(lines(&eight).len(), 12, "{at_once} {back}");
        assert_eq!(json!(r8.counters), json!(r1.counters), "{at_once} {back}");
    }
    assert_eq!(r1.counters.uploaded, 1);
}

/// A run recorded by 0.4.2 (runtime 0.10.0: timings kept, no wall time, no scan) resumes
/// unchanged, and a run that is not a scan still writes that shape; an alarm's peaks and the
/// run's wall and idle time are kept from then on (plan.md V0).
#[test]
fn a_run_recorded_before_v0_resumes_and_measures_its_idle_time() {
    let env = Env::test();
    let recorded = json!({
        "job": job(),
        "phase": "listing",
        "started_ms": env.now_ms,
        "asked": [{"effect": "list", "account": "backblaze:home-a",
            "bucket": "example-source-bucket", "prefix": format!("{P}/"), "max_keys": 1000}],
        "timings": {"effects": {"list": {"count": 1, "ms": 400, "bytes": 9000},
            "stage_large": {"count": 1, "ms": 2000, "bytes": 30000000}},
            "objects": 3, "bytes_read": 30000100, "bytes": 30000100,
            "large_objects": 1, "large_bytes": 30000000,
            "objects_per_s": 0.25, "bytes_per_s": 2500008.333}
    });
    let start = Import::load(recorded.clone()).expect("a 0.4.2 state reads");
    let run = Run::start(start, RUN, &env);
    let snap = run.snapshot();
    let mut resumed = Run::<Import>::resume(snap.clone()).expect("resumes");
    assert_eq!(resumed.machine.scan, None);
    let saved = resumed.snapshot().state;
    assert!(
        saved.get("scan").is_none(),
        "no scan kept for a run that is not one"
    );
    assert!(saved["timings"].get("wall_ms").is_none(), "{saved}");
    assert_eq!(saved["timings"], recorded["timings"]);
    // 10 s on: 2.4 s in effects, the rest idle.
    let later = Env {
        now_ms: env.now_ms + 10_000,
        ..env.clone()
    };
    let t = resumed.machine.timings_now(&later);
    assert_eq!((t.wall_ms, t.idle_ms), (10_000, 7_600));
    // A host that measures the time any effect was under way (plan.md V1): its first measure
    // starts from the effects so far, as one at a time, and overlapping effects count once.
    let mut measured = resumed.machine.clone();
    measured.busy(0);
    measured.busy(600);
    let t = measured.timings_now(&later);
    assert_eq!((t.wall_ms, t.idle_ms), (10_000, 10_000 - 2_400 - 600));
    assert_eq!(serde_json::to_value(&measured).unwrap()["busy_ms"], 3_000);
    resumed.machine.alarm(48 << 20, 640);
    resumed.machine.alarm(16 << 20, 700);
    let t = Run::<Import>::resume(resumed.snapshot())
        .expect("resumes")
        .machine
        .timings_now(&later);
    assert_eq!((t.peak_bytes, t.subrequests), (48 << 20, 700));
    // It goes on: the listing asked again.
    let Step::Do(again) = resumed.step(&env, None) else {
        panic!("nothing asked");
    };
    assert!(
        matches!(&again[0].effect, pigeon_buckets_hydrate::Effect::Ask(a) if a.name() == "list")
    );
}

/// A scan is part of the job (so of its subject), left out when false so a job before it
/// keeps its digest; with shards, or as a dry run, it is refused.
#[test]
fn a_scan_is_in_the_subject_and_refused_with_what_it_does_not_do() {
    let plain: pigeon_buckets_hydrate::JobSpec = serde_json::from_value(job()).expect("a job");
    assert!(!plain.scan);
    assert!(
        serde_json::to_value(&plain)
            .expect("json")
            .get("scan")
            .is_none()
    );
    let mut j = job();
    j["scan"] = json!(true);
    let scan: pigeon_buckets_hydrate::JobSpec = serde_json::from_value(j.clone()).expect("a job");
    assert!(scan.check().is_empty(), "{}", scan.check());
    for (k, v) in [
        ("dry_run", json!(true)),
        ("shards", json!(2)),
        ("keys", json!([format!("{P}/a.txt")])),
        ("revalidate", json!(true)),
    ] {
        let mut bad = j.clone();
        bad[k] = v;
        let bad: pigeon_buckets_hydrate::JobSpec = serde_json::from_value(bad).expect("a job");
        assert!(!bad.check().is_empty(), "{k} with a scan");
    }
    // One shard is no shards.
    let mut one = j.clone();
    one["shards"] = json!(1);
    let one: pigeon_buckets_hydrate::JobSpec = serde_json::from_value(one).expect("a job");
    assert!(one.check().is_empty());
}

/// A part found already written with the same keys (0.13.3): the run's counters become those
/// of the lines there, as if it had decided them, whatever it decided again after its lost
/// isolate (here `unchanged` for what the part there says was uploaded or a duplicate).
#[test]
fn a_part_found_there_corrects_the_counters_to_its_lines() {
    let mut fake = page(10);
    let (r, _) = drive(&mut fake, job(), 1, 1, false);
    let there: Vec<pigeon_content_manifest::ManifestLine> = fake
        .parts
        .iter()
        .flat_map(|b| pigeon_content_manifest::parse(b).expect("a part"))
        .collect();
    let again: Vec<pigeon_content_manifest::ManifestLine> = there
        .iter()
        .cloned()
        .map(|mut l| {
            l.verdict = pigeon_content::Verdict::Unchanged;
            l
        })
        .collect();
    let mut m = Import::load(json!({ "job": job() })).expect("a start");
    for l in &again {
        m.tally.counters.listed += 1;
        m.tally.counters.listed_bytes += l.size;
        m.tally.record(l, false, false);
    }
    assert_ne!(json!(m.tally.counters), json!(r.counters));
    m.part_there(&again, &there);
    assert_eq!(json!(m.tally.counters), json!(r.counters));
    // Kept again with the same lines: nothing changes.
    m.part_there(&there, &there);
    assert_eq!(json!(m.tally.counters), json!(r.counters));
}

/// A run recorded at schema 3 (0.4.2, one object in hand) resumes here at schema 4 (plan.md
/// X): what a walk by ranges adds defaults.
#[test]
fn a_schema_three_run_resumes_at_schema_four() {
    let s = read(include_str!("../fixtures/snapshots/0.4.2/heading.snap"));
    assert_eq!(s.schema, 3);
    let now = Env::test().now_ms;
    assert_eq!(
        decide_resume(&s, None, &[this()], now, None),
        Resume::On {
            version: this().version,
            migrate: true
        }
    );
    let run = Run::<Import>::resume(s).expect("resumes");
    assert_eq!(run.snapshot().schema, 4);
    let walking = read(include_str!("../fixtures/snapshots/0.4.0/walking.snap"));
    assert!(Run::<Import>::resume(walking).is_ok());
}

// Throttles (0.5.5): a source that answers `503 SlowDown` is waited out, not failed.

use pigeon_buckets_hydrate::{
    ATTEMPTS, PACE_EASE_AFTER, PACE_FIRST_MS, PACE_MAX_MS, Pace, THROTTLE_CAP_MS,
    THROTTLE_HINT_MAX_MS, THROTTLE_MIN_MS, THROTTLE_TRIES, throttle_wait,
};

const SLOW_DOWN_XML: &str = "<Error><Code>SlowDown</Code><Message>Your account has made too many requests; try again later.</Message></Error>";

fn slow_down(retry_after: Option<&str>) -> Outcome {
    Outcome::Reply(Reply::Failed {
        problems: pigeon_kit::Problems::one(pigeon_buckets_s3::answer_problem(
            503,
            SLOW_DOWN_XML,
            retry_after,
            0,
        )),
    })
}

/// What a throttled run did: its receipt, the sleeps it asked, its machine at the end, and
/// the most stages it had asked at once after its first throttle.
struct Throttled {
    report: pigeon_content_manifest::Report,
    sleeps: Vec<u64>,
    machine: Import,
    peak_pace: u64,
}

/// Runs `job` of `width` over `fake`, each effect answered by `throttle` when it says so (with
/// how many times that ask was answered before), else by the fake. Time moves on by each sleep
/// asked, and by 100 ms each round of the window.
fn drive_throttled(
    fake: &mut Fake,
    width: u32,
    throttle: impl FnMut(&Ask, u32) -> Option<Outcome>,
) -> Throttled {
    drive_job_throttled(fake, job(), width, throttle)
}

/// [`drive_throttled`] of `job`.
fn drive_job_throttled(
    fake: &mut Fake,
    job: Value,
    width: u32,
    mut throttle: impl FnMut(&Ask, u32) -> Option<Outcome>,
) -> Throttled {
    let mut env = Env::test();
    let mut m = Import::load(json!({ "job": job })).expect("a start");
    m.set_width(width);
    let mut run = Run::start(m, RUN, &env);
    let mut outcome = None;
    let mut seen: BTreeMap<String, u32> = BTreeMap::new();
    let mut sleeps = Vec::new();
    let mut peak_pace = 0;
    let mut answer = |fake: &mut Fake, ask: &Ask| {
        let n = seen.entry(format!("{ask:?}")).or_default();
        let o = throttle(ask, *n).unwrap_or_else(|| fake.answer(ask));
        *n += 1;
        o
    };
    for _ in 0..200_000 {
        peak_pace = peak_pace.max(run.machine.pace.ms);
        match run.step(&env, outcome.take()) {
            Step::Done(report) => {
                return Throttled {
                    report,
                    sleeps,
                    machine: run.machine,
                    peak_pace,
                };
            }
            Step::Wait => panic!("the run waits"),
            Step::Do(keyed) => {
                let effects: Vec<Effect> = keyed.into_iter().map(|k| k.effect).collect();
                if run.machine.in_window() {
                    let each = effects
                        .into_iter()
                        .map(|e| {
                            let Effect::Ask(ask) = e else { panic!("{e:?}") };
                            Answered {
                                outcome: answer(fake, &ask),
                                ask,
                            }
                        })
                        .collect();
                    env = env.with_now(env.now_ms + 100);
                    outcome = Some(Outcome::Answer(Answer::Each { each }));
                    continue;
                }
                let mut last = Outcome::Reply(Reply::Done);
                for e in &effects {
                    match e {
                        Effect::Common(Common::Sleep { ms }) => {
                            sleeps.push(*ms);
                            env = env.with_now(env.now_ms + i64::try_from(*ms).expect("present"));
                        }
                        Effect::Ask(ask) => {
                            let o = answer(fake, ask);
                            if !matches!(o, Outcome::Reply(Reply::Done)) {
                                last = o;
                            }
                        }
                        Effect::Common(_) => {}
                    }
                }
                outcome = Some(last);
            }
        }
    }
    panic!("the run did not end");
}

/// Each object's stage answered `503 SlowDown` five times, then read: every object is
/// uploaded, none failed; the throttles are counted apart (no retry, no failure), with their
/// waits, and the run slowed itself. One at a time and in a window alike.
#[test]
fn throttled_reads_are_waited_out_and_never_become_failures() {
    for width in [1, 4] {
        let mut fake = page(6);
        let t = drive_throttled(&mut fake, width, |ask, n| {
            (matches!(ask, Ask::Stage { .. }) && n < 5).then(|| slow_down(None))
        });
        let c = &t.report.counters;
        assert_eq!((c.listed, c.failed), (6, 0), "width {width}");
        let tm = &t.machine.timings;
        // Six objects are read, each throttled five times.
        assert_eq!(tm.throttled, 30, "width {width}");
        assert!(tm.throttle_ms >= 30 * THROTTLE_MIN_MS, "width {width}");
        assert_eq!(tm.retry_sleep_ms, 0);
        assert!(tm.effects.values().all(|e| e.retries == 0 && e.failed == 0));
        assert_eq!(tm.problems["buckets.s3.slow_down"], 30);
        assert!(tm.messages["buckets.s3.slow_down"].contains("SlowDown"));
        assert!(t.peak_pace >= PACE_FIRST_MS, "width {width}");
        let reported = t.report.timings.expect("timings");
        assert_eq!(reported["throttled"], 30, "{reported}");
        if width == 1 {
            // Each wait is a sleep asked: the host ends its slice and sets its alarm.
            assert!(
                t.sleeps
                    .iter()
                    .all(|ms| *ms >= THROTTLE_MIN_MS.min(PACE_FIRST_MS))
            );
        }
    }
}

/// A `Retry-After` longer than the backoff is waited, at most five minutes.
#[test]
fn retry_after_is_honoured_and_capped() {
    for (hint, want) in [("200", 200_000u64), ("1000", THROTTLE_HINT_MAX_MS)] {
        let mut fake = page(1);
        let t = drive_throttled(&mut fake, 1, |ask, n| {
            (matches!(ask, Ask::Stage { .. }) && n < 1).then(|| slow_down(Some(hint)))
        });
        assert_eq!(t.report.counters.failed, 0);
        assert!(t.sleeps.contains(&want), "{hint}: {:?}", t.sleeps);
        assert_eq!(t.machine.timings.throttle_ms, want);
    }
}

/// The backoff doubles to its cap, each wait drawn at random between the floor and it.
#[test]
fn the_backoff_grows_and_is_jittered_within_bounds() {
    let env = Env::test();
    let mut last_max = 0;
    for tries in 1..=THROTTLE_TRIES {
        let ceiling = (2_000u64 << (tries - 1)).min(THROTTLE_CAP_MS);
        let waits: Vec<u64> = (0..200)
            .map(|i| throttle_wait(&env, &format!("k{i}"), tries, 0))
            .collect();
        assert!(
            waits
                .iter()
                .all(|w| (THROTTLE_MIN_MS..=ceiling).contains(w)),
            "{tries}: {waits:?}"
        );
        let max = *waits.iter().max().expect("present");
        let min = *waits.iter().min().expect("present");
        assert!(max > ceiling * 3 / 4, "{tries}: reaches near its ceiling");
        assert!(
            min < THROTTLE_MIN_MS + (ceiling - THROTTLE_MIN_MS) / 4 + 1,
            "{tries}: jittered"
        );
        assert!(
            max >= last_max || ceiling == THROTTLE_CAP_MS,
            "{tries}: grows"
        );
        last_max = max;
        // The same label draws the same wait: a replayed step asks the same.
        assert_eq!(
            throttle_wait(&env, "same", tries, 0),
            throttle_wait(&env, "same", tries, 0)
        );
    }
    assert_eq!(throttle_wait(&env, "k", 1, 7_000), 7_000);
    assert_eq!(
        throttle_wait(&env, "k", 1, 10_000_000),
        THROTTLE_HINT_MAX_MS
    );
}

/// A source that never stops throttling one object: after `THROTTLE_TRIES` throttles each of
/// its `ATTEMPTS` tries, it is recorded `failed` with the throttle as its reason, and the
/// others are uploaded.
#[test]
fn persistent_throttling_records_the_object_failed() {
    let mut fake = page(3);
    let bad = format!("{P}/001.txt");
    let t = drive_throttled(&mut fake, 1, |ask, _| match ask {
        Ask::Stage { key, .. } if *key == bad => Some(slow_down(None)),
        _ => None,
    });
    assert_eq!(t.report.counters.failed, 1);
    assert_eq!(t.report.counters.listed, 3);
    let tm = &t.machine.timings;
    assert_eq!(tm.throttled, u64::from(ATTEMPTS * THROTTLE_TRIES));
    assert_eq!(tm.effects["stage"].retries, u64::from(ATTEMPTS - 1));
    assert_eq!(tm.effects["stage"].failed, 1);
    // Patient: well over twenty minutes before it was given up.
    assert!(tm.throttle_ms > 20 * 60_000, "{}", tm.throttle_ms);
    let line = lines(&fake)
        .into_iter()
        .find(|l| l["origin"]["key"] == bad.as_str())
        .expect("its line");
    assert_eq!(line["verdict"], "failed");
    assert!(
        line["error"]
            .as_str()
            .expect("present")
            .starts_with("buckets.s3.slow_down: S3 503 SlowDown"),
        "{line}"
    );
    assert_eq!(t.machine.pace.ms, PACE_MAX_MS, "slowed to the most");
}

/// The pace doubles with each throttle to its cap, and eases by a tenth after a run of
/// successes, to nothing.
#[test]
fn the_pace_rises_on_throttles_and_decays_on_success() {
    let mut p = Pace::default();
    assert!(p.is_idle());
    p.succeeded();
    assert!(p.is_idle(), "nothing to ease");
    p.throttled();
    assert_eq!(p.ms, PACE_FIRST_MS);
    p.throttled();
    assert_eq!(p.ms, 2 * PACE_FIRST_MS);
    for _ in 0..20 {
        p.throttled();
    }
    assert_eq!(p.ms, PACE_MAX_MS);
    for _ in 0..PACE_EASE_AFTER - 1 {
        p.succeeded();
    }
    assert_eq!(p.ms, PACE_MAX_MS);
    p.succeeded();
    assert_eq!(p.ms, PACE_MAX_MS * 9 / 10);
    p.throttled();
    assert_eq!((p.ms, p.calm), (PACE_MAX_MS, 0));
    for _ in 0..PACE_EASE_AFTER * 200 {
        p.succeeded();
    }
    assert!(p.is_idle(), "{p:?}");
    // In a window: once throttled, new objects are let go one at a time, a pace apart.
    let mut fake = page(30);
    let mut throttled_once = false;
    let t = drive_throttled(&mut fake, 8, |ask, _| {
        (matches!(ask, Ask::Stage { .. }) && !std::mem::replace(&mut throttled_once, true))
            .then(|| slow_down(None))
    });
    assert_eq!(t.report.counters.failed, 0);
    assert!(t.peak_pace >= PACE_FIRST_MS);
    assert!(
        t.sleeps.iter().any(|ms| *ms > 0 && *ms <= PACE_FIRST_MS),
        "{:?}",
        t.sleeps
    );
}

/// A snapshot recorded before throttles (no `pace`, no `throttles`) loads as not slowed; a
/// run never throttled records neither.
#[test]
fn snapshots_without_a_pace_load_and_record_as_before() {
    let mut fake = page(3);
    let t = drive_throttled(&mut fake, 4, |_, _| None);
    let saved = t.machine.save();
    let text = saved.to_string();
    assert!(
        !text.contains("\"pace\"") && !text.contains("throttles"),
        "{text}"
    );
    let back = Import::load(saved).expect("loads");
    assert!(back.pace.is_idle());
    assert_eq!(back.throttles, 0);
    let mut paced = back.clone();
    paced.pace.throttled();
    paced.throttles = 3;
    let again = Import::load(paced.save()).expect("loads");
    assert_eq!((again.pace.ms, again.throttles), (PACE_FIRST_MS, 3));
}

// Named keys (0.5.6): each looked for at the source before it is looked up or read.

/// A job of `keys` under the prefix.
fn named(keys: &[&str]) -> Value {
    let mut j = job();
    j["keys"] = json!(keys.iter().map(|k| format!("{P}/{k}")).collect::<Vec<_>>());
    j
}

/// The values a run recorded to `file`, each part's array in turn.
fn recorded(fake: &Fake, file: pigeon_buckets_hydrate::File) -> Vec<Value> {
    fake.records
        .iter()
        .filter(|(f, _)| *f == file)
        .flat_map(|(_, v)| v.as_array().cloned().unwrap_or_default())
        .collect()
}

/// A named key over one part is looked for first (`probe`), so its stage is asked with its
/// size (`stage_large`: the host stages it in parts, never one read of it whole) and its put
/// is multipart; before 0.5.6 a named key was staged as of size 0 and none of that held.
#[test]
fn a_named_key_over_one_part_is_probed_then_staged_in_parts() {
    let big = 3 * pigeon_buckets_hydrate::SINGLE_MAX + 5;
    for width in [1, 4] {
        let mut fake = Fake::new(vec![(format!("{P}/big.bin"), big, digest(9))]);
        let (r, _) = drive(&mut fake, named(&["big.bin"]), width, 1, false);
        assert_eq!(fake.probed, 1, "width {width}");
        assert_eq!(fake.staged, [(format!("{P}/big.bin"), big)]);
        let stage = Ask::Stage {
            key: format!("{P}/big.bin"),
            size: big,
            etag: None,
            fingerprint: false,
            member: None,
        };
        assert_eq!(stage.timed_name(), "stage_large");
        assert_eq!(fake.puts.len(), 1);
        assert!(fake.puts[0].1, "a multipart put");
        assert_eq!((r.counters.uploaded, r.counters.failed), (1, 0));
        let line = &lines(&fake)[0];
        assert_eq!(line["origin"]["listed_size"], big);
        assert_eq!(line["origin"]["etag"], format!("e-{P}/big.bin"));
    }
}

/// A named key the index holds unchanged (the same ETag and size, found by its probe) is
/// recorded `unchanged` and never read.
#[test]
fn an_unchanged_named_key_is_skipped_unread() {
    for width in [1, 4] {
        let mut fake = page(10);
        let (r, _) = drive(&mut fake, named(&["007.txt", "001.txt"]), width, 1, false);
        assert_eq!(fake.staged, [(format!("{P}/001.txt"), 11)], "width {width}");
        assert_eq!((r.counters.unchanged, r.counters.uploaded), (1, 1));
    }
}

/// A named key not at the source is missing: counted `missing`, written to the run's missing
/// part, never read and not a failure.
#[test]
fn a_named_key_not_at_the_source_is_missing_not_failed() {
    for width in [1, 4] {
        let mut fake = page(3);
        let (r, _) = drive(&mut fake, named(&["000.txt", "gone.txt"]), width, 1, false);
        let c = &r.counters;
        assert_eq!((c.listed, c.uploaded, c.failed, c.missing), (1, 1, 0, 1));
        assert!(r.failures.is_empty());
        assert_eq!(
            recorded(&fake, pigeon_buckets_hydrate::File::Missing),
            [json!(format!("{P}/gone.txt"))]
        );
        assert!(recorded(&fake, pigeon_buckets_hydrate::File::Failures).is_empty());
        assert_eq!(fake.staged.len(), 1);
    }
}

/// A probe the source throttles is waited out, as a listing is: no key fails.
#[test]
fn throttled_probes_are_waited_out() {
    for width in [1, 4] {
        let mut fake = page(4);
        let t = drive_job_throttled(
            &mut fake,
            named(&["000.txt", "002.txt"]),
            width,
            |ask, n| (matches!(ask, Ask::Probe { .. }) && n < 4).then(|| slow_down(None)),
        );
        let c = &t.report.counters;
        assert_eq!((c.listed, c.uploaded, c.failed), (2, 2, 0), "width {width}");
        // Four throttles waited out (and the pace they raised, before the first stage).
        assert!(t.sleeps.len() >= 4, "{:?}", t.sleeps);
        assert_eq!(t.machine.timings.throttled, 4);
    }
}

/// More named keys than one probe asks for are looked for a batch at a time, and their lines
/// written a part at a time, not a part a batch.
#[test]
fn many_named_keys_are_probed_in_batches() {
    let n = 2 * pigeon_buckets_hydrate::PROBE_KEYS as u32 + 3;
    let mut fake = page(n);
    let keys: Vec<String> = (0..n).map(|i| format!("{i:03}.txt")).collect();
    let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    let (r, _) = drive(&mut fake, named(&refs), 8, 3, false);
    assert_eq!(fake.probed, 3);
    assert_eq!(r.counters.listed, u64::from(n));
    assert_eq!(fake.parts.len(), 1);
}

/// Named keys sharded (0.5.6): each shard names the keys whose `shard_of` is its own, so
/// every key is in exactly one, and a shard looks for its own only.
#[test]
fn named_keys_are_sharded_by_shard_of() {
    use pigeon_buckets_hydrate::{JobSpec, shard_of};
    let keys: Vec<String> = (0..40).map(|i| format!("{i:03}.txt")).collect();
    let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    let mut v = named(&refs);
    v["shards"] = json!(4);
    let parent: JobSpec = serde_json::from_value(v).expect("a job");
    assert!(parent.check().is_empty(), "{}", parent.check());
    let jobs = parent.shards(4).expect("shards");
    let mut all = BTreeSet::new();
    for (i, j) in jobs.iter().enumerate() {
        let mine = j.keys.as_ref().expect("its keys");
        assert!(mine.iter().all(|k| shard_of(k, 4) == i as u32));
        all.extend(mine.iter().cloned());
        let mut fake = page(40);
        let (r, _) = drive(&mut fake, json!(j), 4, 2, false);
        assert_eq!(r.counters.listed, mine.len() as u64);
    }
    assert_eq!(all.len(), 40);
}

/// Every failure is written to the run's failures parts, past the report's `LIST_CAP`.
#[test]
fn every_failure_is_written_to_the_failures_parts() {
    let cap = pigeon_content_manifest::LIST_CAP;
    let n = u32::try_from(cap).expect("small") + 7;
    let mut fake = page(n);
    fake.known.clear();
    let t = drive_job_throttled(&mut fake, job(), 8, |ask, _| {
        matches!(ask, Ask::Stage { .. }).then(|| {
            Outcome::Reply(Reply::Failed {
                problems: pigeon_kit::Problems::one(pigeon_kit::Problem::error(
                    pigeon_kit::problem::Code::new("host.unavailable"),
                    "the source did not answer",
                )),
            })
        })
    });
    assert_eq!(t.report.counters.failed, u64::from(n));
    assert_eq!(t.report.failures.len(), cap);
    let failures = recorded(&fake, pigeon_buckets_hydrate::File::Failures);
    assert_eq!(failures.len(), n as usize);
    let keys: BTreeSet<&str> = failures.iter().filter_map(|f| f["key"].as_str()).collect();
    assert_eq!(keys.len(), n as usize);
    assert!(
        failures[0]["problem"]
            .as_str()
            .is_some_and(|p| p.starts_with("host.unavailable"))
    );
}

/// A missing scan (0.5.6) lists and looks up, reads nothing, and writes the keys with no
/// sighting; sharded, its shards' missing keys are the whole run's.
#[test]
fn a_missing_scan_writes_the_keys_with_no_sighting() {
    use pigeon_buckets_hydrate::JobSpec;
    let mut fake = page(12);
    for k in ["003.txt", "004.txt"] {
        let k = format!("{P}/{k}");
        fake.known.insert(k.clone(), json!({"etag": "x", "size": 1, "sha256": digest(1), "mime": "text/plain", "kind": "text"}));
    }
    let mut j = job();
    j["missing"] = json!(true);
    let (r, _) = drive(&mut fake, j.clone(), 4, 2, false);
    assert!(fake.staged.is_empty() && fake.puts.is_empty() && fake.parts.is_empty());
    let c = &r.counters;
    assert_eq!((c.listed, c.missing), (12, 9));
    let missing = recorded(&fake, pigeon_buckets_hydrate::File::Missing);
    assert_eq!(missing.len(), 9);
    assert!(!missing.contains(&json!(format!("{P}/007.txt"))));

    j["shards"] = json!(3);
    let parent: JobSpec = serde_json::from_value(j.clone()).expect("a job");
    assert!(parent.check().is_empty(), "{}", parent.check());
    let mut all = Vec::new();
    for s in parent.shards(3).expect("shards") {
        let mut f = page(12);
        f.known = fake.known.clone();
        let _ = drive(&mut f, json!(s), 1, 1, false);
        all.extend(recorded(&f, pigeon_buckets_hydrate::File::Missing));
    }
    all.sort_by_key(|v| v.to_string());
    let mut whole = missing.clone();
    whole.sort_by_key(|v| v.to_string());
    assert_eq!(all, whole);

    // Not a dry run, a scan or a run of named keys.
    let mut seen = j.clone();
    seen["missing"] = json!(false);
    seen["seen_in"] = json!([{"account": "r2:home-a", "bucket": "home-a-temp-copy"}]);
    let bad: JobSpec = serde_json::from_value(seen).expect("a job");
    assert!(!bad.check().is_empty(), "seen_in without missing");
    for (k, v) in [
        ("dry_run", json!(true)),
        ("scan", json!(true)),
        ("keys", json!([format!("{P}/a")])),
    ] {
        let mut w = j.clone();
        w[k] = v;
        let bad: JobSpec = serde_json::from_value(w).expect("a job");
        assert!(!bad.check().is_empty(), "{k}");
    }
}

/// A missing scan's `seen_in` (0.5.7): a key with no sighting at the source but one at the
/// same key in a copy the space hydrated from instead is not missing; only the keys still
/// unknown are looked up there.
#[test]
fn a_missing_scan_counts_a_copy_s_sightings() {
    use pigeon_buckets_hydrate::JobSpec;
    let mut fake = page(12);
    let entry =
        json!({"etag": "x", "size": 1, "sha256": digest(1), "mime": "text/plain", "kind": "text"});
    for k in ["003.txt", "004.txt"] {
        fake.known.insert(format!("{P}/{k}"), entry.clone());
    }
    let copy = fake.known_in.entry("home-a-temp-copy".into()).or_default();
    for k in ["001.txt", "004.txt", "005.txt", "006.txt"] {
        copy.insert(format!("{P}/{k}"), entry.clone());
    }
    let mut j = job();
    j["missing"] = json!(true);
    j["seen_in"] = json!([{"account": "r2:home-a", "bucket": "home-a-temp-copy"}]);
    let parsed: JobSpec = serde_json::from_value(j.clone()).expect("a job");
    assert!(parsed.check().is_empty(), "{}", parsed.check());
    let (r, _) = drive(&mut fake, j, 4, 2, false);
    assert!(fake.staged.is_empty() && fake.puts.is_empty());
    let c = &r.counters;
    // 12 listed: 003 and 004 at the source, 001, 005 and 006 in the copy; of the other 7,
    // 6 missing (as in the scan above, 9 of the 12 with only the source's 2).
    assert_eq!((c.listed, c.missing), (12, 6));
    let missing = recorded(&fake, pigeon_buckets_hydrate::File::Missing);
    for k in ["001.txt", "003.txt", "004.txt", "005.txt", "006.txt"] {
        assert!(!missing.contains(&json!(format!("{P}/{k}"))), "{k}");
    }
    // The copy is asked only of keys the source did not know.
    let asked_copy: usize = fake
        .lookups
        .iter()
        .filter(|(b, _)| b == "home-a-temp-copy")
        .map(|(_, n)| n)
        .sum();
    assert!(asked_copy <= 10, "{asked_copy}");
    assert!(asked_copy >= 9, "{asked_copy}");
}
