//! Golden fixtures of every message: each parses, and what this crate writes
//! is byte-for-byte what the fixture holds.

use pigeon_kit_address::Address;
use pigeon_kit_change::Subject;
use pigeon_kit_declare::Declaration;
use pigeon_kit_env::Env;
use pigeon_kit_problem::{Problem, Problems, codes};
use pigeon_kit_wire::{Answer, Call, Manifest, Propose, WorkerContext, open, seal};
use serde_json::{Value, json};

const KEY: &[u8] = b"example-caller-key";

#[allow(clippy::print_stdout)] // shows what to record when a fixture differs
fn same(name: &str, fixture: &str, actual: &impl serde::Serialize) {
    let actual = serde_json::to_string_pretty(actual).expect("serializes") + "\n";
    if actual != fixture {
        println!("--- {name} now writes:\n{actual}");
    }
    assert_eq!(actual, fixture, "{name} differs from its fixture");
}

fn call() -> Call {
    let mut call = Call::new(
        Address::new("tenant-a", "buckets", "list"),
        json!({"bucket": "example-source-bucket", "limit": 5}),
    );
    seal(
        KEY,
        &Env::test(),
        json!({"person": "person-b"}),
        Some(WorkerContext::new("pigeon-buckets", Some("tenant-a"))),
        &mut call,
    );
    call
}

#[test]
fn v2_call() {
    let fixture = include_str!("../fixtures/v2/call.json");
    let call = call();
    same("v2/call.json", fixture, &call);
    let parsed: Call = serde_json::from_str(fixture).unwrap();
    let env = Env::test();
    let signed = open(KEY, &parsed, env.now_ms, Some("pigeon-buckets")).unwrap();
    assert_eq!(signed.space(), Some("tenant-a"));
    assert_eq!(
        open(KEY, &parsed, env.now_ms, Some("pigeon-email"))
            .unwrap_err()
            .codes(),
        ["wire.wrong_recipient"]
    );
}

#[test]
fn v2_propose() {
    let fixture = include_str!("../fixtures/v2/propose.json");
    let mut p = Propose::new(vec![Subject::new(
        Address::new("tenant-a", "buckets", "delete"),
        json!({"bucket": "example-source-bucket", "prefix": "example/takeout-2025-12-29/"}),
    )]);
    let env = Env::test();
    seal(KEY, &env, json!({"person": "person-b"}), None, &mut p);
    same("v2/propose.json", fixture, &p);
    let parsed: Propose = serde_json::from_str(fixture).unwrap();
    assert!(open(KEY, &parsed, env.now_ms, None).is_ok());
}

#[test]
fn v2_manifest() {
    let fixture = include_str!("../fixtures/v2/manifest.json");
    let m = Manifest::new(
        "pigeon-buckets",
        "0000000000000000000000000000000000000001",
        vec![Declaration::new(
            "buckets",
            "Buckets of a space.",
            pigeon_kit_version::Version::new(0, 1, 0),
        )],
    );
    same("v2/manifest.json", fixture, &m);
    let parsed = Manifest::parse(&serde_json::from_str::<Value>(fixture).unwrap()).unwrap();
    assert_eq!(parsed, m);
}

#[test]
fn v2_answers() {
    let ok = include_str!("../fixtures/v2/answer-ok.json");
    same(
        "v2/answer-ok.json",
        ok,
        &Answer::ok(json!({"buckets": ["example-source-bucket"]})),
    );
    let refused = include_str!("../fixtures/v2/answer-problems.json");
    let problems = Problems::one(
        Problem::error(codes::wire::UNKNOWN_TOOL, "buckets has no tool named lsit")
            .at_path("to.tool"),
    );
    same(
        "v2/answer-problems.json",
        refused,
        &Answer::refused(problems.clone()),
    );
    let back: Answer = serde_json::from_str(refused).unwrap();
    assert_eq!(back.decode::<Value>().unwrap_err(), problems);
}
