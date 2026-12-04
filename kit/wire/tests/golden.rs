//! Golden fixtures of every message, both contracts: each parses, and what this crate writes
//! is byte-for-byte what the fixture holds.

use pigeon_kit_address::Address;
use pigeon_kit_change::Subject;
use pigeon_kit_declare::Declaration;
use pigeon_kit_env::Env;
use pigeon_kit_problem::{Problem, Problems, codes};
use pigeon_kit_wire::{
    Answer, AnyManifest, Call, Manifest, Propose, WorkerContext, open, seal, v1,
};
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
    let any = AnyManifest::parse(&serde_json::from_str::<Value>(fixture).unwrap()).unwrap();
    assert_eq!(any.worker(), "pigeon-buckets");
    assert!(matches!(any, AnyManifest::V2(_)));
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

#[test]
fn v1_headers() {
    let f: Value = serde_json::from_str(include_str!("../fixtures/v1/headers.json")).unwrap();
    let s = |k: &str| f[k].as_str().unwrap().to_owned();
    let now = f["now_ms"].as_i64().unwrap();
    let caller = json!({"person": "person-b"});
    let body = s("body");
    assert_eq!(
        v1::sign_at(
            KEY,
            &caller,
            &s("op"),
            body.as_bytes(),
            now,
            &s("nonce"),
            None
        ),
        s("plain")
    );
    let ctx = v1::WorkerContext::new(&s("recipient"), Some(&s("instance")));
    assert_eq!(
        v1::sign_at(
            KEY,
            &caller,
            &s("op"),
            body.as_bytes(),
            now,
            &s("nonce"),
            Some(&ctx)
        ),
        s("contextual")
    );
    let plain = s("plain");
    let signed = v1::verify(KEY, Some(&plain), "call", body.as_bytes(), now + 1_000).unwrap();
    assert_eq!(signed.caller, caller);
    let contextual = s("contextual");
    let signed = v1::verify_for(
        KEY,
        Some(&contextual),
        "call",
        body.as_bytes(),
        now,
        "pigeon-buckets",
    )
    .unwrap();
    assert_eq!(signed.context, Some(ctx));
    // Refusals, each with its contract 1 reason.
    let refusal = |r: Result<v1::Signed, Problems>| {
        let p = r.unwrap_err();
        let first = p.iter().next().unwrap().clone();
        (first.code.as_str().to_owned(), first.data["reason"].clone())
    };
    assert_eq!(
        refusal(v1::verify(
            KEY,
            Some(&contextual),
            "call",
            body.as_bytes(),
            now
        )),
        (
            "wire.wrong_recipient".into(),
            json!("worker_recipient_mismatch")
        )
    );
    assert_eq!(
        refusal(v1::verify(
            KEY,
            Some(&plain),
            "events",
            body.as_bytes(),
            now
        )),
        ("wire.bad_signature".into(), json!("token_invalid"))
    );
    assert_eq!(
        refusal(v1::verify(KEY, Some(&plain), "call", b"{}", now)),
        ("wire.bad_signature".into(), json!("token_invalid"))
    );
    assert_eq!(
        refusal(v1::verify(
            KEY,
            Some(&plain),
            "call",
            body.as_bytes(),
            now + 61_000
        )),
        ("wire.expired".into(), json!("token_expired"))
    );
    assert_eq!(
        refusal(v1::verify(KEY, None, "call", body.as_bytes(), now)),
        ("wire.missing".into(), json!("missing_authorization"))
    );
    assert_eq!(
        refusal(v1::verify(KEY, Some("nodot"), "call", body.as_bytes(), now)),
        ("wire.malformed".into(), json!("malformed_authorization"))
    );
    // A context stripped of its prefix fails: the MAC's domain line differs.
    let stripped = contextual.trim_start_matches(v1::CONTEXT_PREFIX);
    assert_eq!(
        refusal(v1::verify_for(
            KEY,
            Some(stripped),
            "call",
            body.as_bytes(),
            now,
            "pigeon-buckets"
        ))
        .0,
        "wire.bad_signature"
    );
    // sign() with an Env round-trips.
    let env = Env::test();
    let h = v1::sign(KEY, &env, &caller, "call", body.as_bytes());
    assert!(v1::verify(KEY, Some(&h), "call", body.as_bytes(), env.now_ms).is_ok());
}

#[test]
fn v1_manifest_and_answers() {
    let m: Value = serde_json::from_str(include_str!("../fixtures/v1/manifest.json")).unwrap();
    let any = AnyManifest::parse(&m).unwrap();
    assert_eq!(any.worker(), "pigeon-buckets");
    let AnyManifest::V1(v1m) = any else {
        panic!("not read as contract 1")
    };
    assert_eq!(v1m.capabilities[0].tools[0].name, "list");

    let call: v1::CallRequest =
        serde_json::from_str(include_str!("../fixtures/v1/call.json")).unwrap();
    assert_eq!(call.tool, "list");

    let ok: v1::Answer =
        serde_json::from_str(include_str!("../fixtures/v1/answer-ok.json")).unwrap();
    assert_eq!(
        v1::into_answer(ok).decode::<Value>().unwrap()["buckets"][0],
        "example-source-bucket"
    );

    let err: v1::Answer =
        serde_json::from_str(include_str!("../fixtures/v1/answer-error.json")).unwrap();
    let problems = v1::into_answer(err).decode::<Value>().unwrap_err();
    assert_eq!(problems.codes(), ["wire.expired"]);

    let newer: v1::Answer =
        serde_json::from_value(json!({"error": {"message": "x", "kind": "something_new"}}))
            .unwrap();
    assert_eq!(
        v1::into_answer(newer)
            .decode::<Value>()
            .unwrap_err()
            .codes(),
        ["wire.failed"]
    );
}
