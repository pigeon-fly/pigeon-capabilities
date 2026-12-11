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
    // Beside it, with the space pinned to the version that reads it, it resumes there.
    let pin = pigeon_kit::Requirement::parse("^0.4").expect("a requirement");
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

/// A start with `shards` (plan.md T4): checked (with `shard`, out of range, a parent id too
/// long for its shards' ids, or a budget smaller than the count: refused); split into its
/// shards with the approved bytes and writes adding up exactly, the full minutes each, and each
/// shard's own checkpoint when it continues a sharded run; never run whole.
#[test]
fn a_sharded_start_splits_its_budget_and_is_checked() {
    use pigeon_buckets_import::{JobSpec, split};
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
    assert!(refused(&|w| w["keys"] = json!([format!("{P}/a.txt")])));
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
    let max = pigeon_buckets_import::SEEN_MAX;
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
    let big = pigeon_buckets_import::SINGLE_MAX + 1;
    let object = |k: &str, size: u64| json!({"key": format!("{P}/{k}"), "size": size, "etag": k, "last_modified": "2025-12-29T10:00:00Z"});
    let start = Import::load(json!({ "job": job() })).expect("a start");
    let mut run = Run::start(start, RUN, &env);
    let Step::Do(first) = run.step(&env, None) else {
        panic!("nothing asked");
    };
    let names: Vec<&str> = first
        .iter()
        .filter_map(|k| match &k.effect {
            pigeon_buckets_import::Effect::Ask(a) => Some(a.name()),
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
    assert!(matches!(&list[0].effect, pigeon_buckets_import::Effect::Ask(a) if a.name() == "list"));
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
            let s = pigeon_buckets_import::steady(x);
            assert_eq!(back(s), s, "{x}");
            assert!((s - x).abs() <= 0.0005 + f64::EPSILON * x.abs(), "{x} {s}");
        }
    }
    assert!(off > 0, "the parser is exact now: steady may go");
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
        matches!(&again[0].effect, pigeon_buckets_import::Effect::Ask(a) if a.name() == "list")
    );
}

/// A scan is part of the job (so of its subject), left out when false so a job before it
/// keeps its digest; with shards, or as a dry run, it is refused.
#[test]
fn a_scan_is_in_the_subject_and_refused_with_what_it_does_not_do() {
    let plain: pigeon_buckets_import::JobSpec = serde_json::from_value(job()).expect("a job");
    assert!(!plain.scan);
    assert!(
        serde_json::to_value(&plain)
            .expect("json")
            .get("scan")
            .is_none()
    );
    let mut j = job();
    j["scan"] = json!(true);
    let scan: pigeon_buckets_import::JobSpec = serde_json::from_value(j.clone()).expect("a job");
    assert!(scan.check().is_empty(), "{}", scan.check());
    for (k, v) in [
        ("dry_run", json!(true)),
        ("shards", json!(2)),
        ("keys", json!([format!("{P}/a.txt")])),
        ("revalidate", json!(true)),
    ] {
        let mut bad = j.clone();
        bad[k] = v;
        let bad: pigeon_buckets_import::JobSpec = serde_json::from_value(bad).expect("a job");
        assert!(!bad.check().is_empty(), "{k} with a scan");
    }
    // One shard is no shards.
    let mut one = j.clone();
    one["shards"] = json!(1);
    let one: pigeon_buckets_import::JobSpec = serde_json::from_value(one).expect("a job");
    assert!(one.check().is_empty());
}
