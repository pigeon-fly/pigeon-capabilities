//! The lock key (0.1.2), a bucket's default retention against the days wanted, and a file's
//! retention from B2's native answer.

use pigeon_buckets_backblaze::{
    Destination, LOCK_CAPABILITIES, LOCK_DAYS, LOCK_REFUSED_CAPABILITIES, Lock, READ_CAPABILITIES,
    REFUSED_CAPABILITIES, Retention as DefaultRetention, WRITE_CAPABILITIES,
    check_default_retention, check_lock_authorization, check_write_authorization,
    parse_file_retention,
};
use pigeon_buckets_s3::{Mode, Retention};
use serde_json::{Value, json};

const ENDPOINT: &str = "https://s3.us-west-004.backblazeb2.com";

fn dest(prefix: &str) -> Destination {
    Destination {
        name: "home-a".into(),
        region: "us-west-004".into(),
        bucket: "photos-a-backup".into(),
        prefix: prefix.into(),
    }
}

fn answer(bucket: &str, prefix: Value, capabilities: &[&str]) -> Value {
    json!({
        "accountId": "0123456789ab",
        "authorizationToken": "example-session-token",
        "apiInfo": { "storageApi": {
            "apiUrl": "https://api004.backblazeb2.com",
            "s3ApiUrl": ENDPOINT,
            "allowed": {
                "buckets": [ { "id": "0123456789abcdef", "name": bucket } ],
                "namePrefix": prefix,
                "capabilities": capabilities
            }
        } }
    })
}

fn lock_key(prefix: Value) -> Value {
    answer("photos-a-backup", prefix, LOCK_CAPABILITIES)
}

fn with<'a>(extra: &[&'a str]) -> Vec<&'a str> {
    let mut all: Vec<&'a str> = LOCK_CAPABILITIES.to_vec();
    all.extend_from_slice(extra);
    all
}

fn codes(result: Result<(), pigeon_kit::Problems>) -> Vec<String> {
    match result {
        Ok(()) => vec![],
        Err(p) => p.codes().iter().map(|c| c.to_string()).collect(),
    }
}

fn messages(result: Result<(), pigeon_kit::Problems>) -> String {
    result
        .err()
        .map(|p| {
            p.iter()
                .map(|x| x.message.clone())
                .collect::<Vec<_>>()
                .join("; ")
        })
        .unwrap_or_default()
}

#[test]
fn an_exact_lock_key_passes() {
    assert_eq!(
        check_lock_authorization(&dest("home-a/"), &lock_key(json!("home-a/"))),
        Ok(())
    );
    assert_eq!(
        check_lock_authorization(&dest(""), &lock_key(Value::Null)),
        Ok(())
    );
    // Read capabilities may come along: listBuckets and readBucketRetentions read the default.
    let a = answer(
        "photos-a-backup",
        json!("home-a/"),
        &with(READ_CAPABILITIES),
    );
    assert_eq!(check_lock_authorization(&dest("home-a/"), &a), Ok(()));
}

#[test]
fn each_missing_capability_is_named() {
    for c in LOCK_CAPABILITIES {
        let caps: Vec<&str> = LOCK_CAPABILITIES
            .iter()
            .copied()
            .filter(|x| x != c)
            .collect();
        let r = check_lock_authorization(
            &dest("home-a/"),
            &answer("photos-a-backup", json!("home-a/"), &caps),
        );
        assert_eq!(codes(r.clone()), ["buckets.backblaze.lock_key"], "{c}");
        let p = r.unwrap_err();
        assert_eq!(p.iter().next().unwrap().data["missing"], json!([c]));
    }
}

#[test]
fn each_refused_capability_is_refused() {
    for c in LOCK_REFUSED_CAPABILITIES {
        let a = answer("photos-a-backup", json!("home-a/"), &with(&[c]));
        let r = check_lock_authorization(&dest("home-a/"), &a);
        assert_eq!(codes(r.clone()), ["buckets.backblaze.lock_key"], "{c}");
        let p = r.unwrap_err();
        assert_eq!(p.iter().next().unwrap().data["refused"], json!([c]), "{c}");
    }
    // Every capability a destination key refuses, a lock key refuses but the retention write
    // it is for.
    for c in REFUSED_CAPABILITIES {
        assert!(
            *c == "writeFileRetentions" || LOCK_REFUSED_CAPABILITIES.contains(c),
            "{c}"
        );
    }
}

#[test]
fn an_unknown_capability_is_refused() {
    let a = answer(
        "photos-a-backup",
        json!("home-a/"),
        &with(&["writeEverything"]),
    );
    assert!(messages(check_lock_authorization(&dest("home-a/"), &a)).contains("writeEverything"));
}

#[test]
fn the_scope_is_exactly_the_destinations() {
    let other = answer("other-bucket", json!("home-a/"), LOCK_CAPABILITIES);
    assert_eq!(
        codes(check_lock_authorization(&dest("home-a/"), &other)),
        ["buckets.backblaze.lock_key"]
    );
    let mut every = lock_key(json!("home-a/"));
    every["apiInfo"]["storageApi"]["allowed"]["buckets"] = Value::Null;
    assert!(check_lock_authorization(&dest("home-a/"), &every).is_err());
    let r = check_lock_authorization(&dest("home-a/"), &lock_key(Value::Null));
    assert!(messages(r).contains("wider"));
    let r = check_lock_authorization(&dest("home-a/"), &lock_key(json!("home-a/x/")));
    assert!(messages(r).contains("narrower"));
    let mut region = lock_key(json!("home-a/"));
    region["apiInfo"]["storageApi"]["s3ApiUrl"] =
        json!("https://s3.eu-central-003.backblazeb2.com");
    assert!(check_lock_authorization(&dest("home-a/"), &region).is_err());
}

#[test]
fn a_write_key_and_a_lock_key_are_never_the_same_key() {
    let mut both: Vec<&str> = WRITE_CAPABILITIES.to_vec();
    both.extend_from_slice(LOCK_CAPABILITIES);
    let a = answer("photos-a-backup", json!("home-a/"), &both);
    assert!(check_lock_authorization(&dest("home-a/"), &a).is_err());
    assert!(check_write_authorization(&dest("home-a/"), &a, false).is_err());
}

#[test]
fn messages_never_hold_the_token() {
    let a = answer(
        "other-bucket",
        Value::Null,
        &["bypassGovernance", "writeKeys"],
    );
    let m = messages(check_lock_authorization(&dest("home-a/"), &a));
    assert!(!m.is_empty() && !m.contains("example-session-token"), "{m}");
}

fn lock(enabled: bool, readable: bool, retention: Option<(&str, u32)>) -> Lock {
    Lock {
        enabled,
        readable,
        default_retention: retention.map(|(mode, days)| DefaultRetention {
            mode: mode.into(),
            days,
        }),
    }
}

#[test]
fn a_default_retention_is_long_enough_or_refused() {
    assert_eq!(LOCK_DAYS, 90);
    for ok in [
        lock(true, true, Some(("governance", 90))),
        lock(true, true, Some(("compliance", 365))),
    ] {
        assert_eq!(check_default_retention(&ok, LOCK_DAYS), Ok(()));
    }
    for bad in [
        lock(true, true, Some(("governance", 89))),
        lock(true, true, None),
        lock(false, true, None),
        lock(false, false, None),
    ] {
        let p = check_default_retention(&bad, LOCK_DAYS).unwrap_err();
        assert_eq!(p.codes(), ["buckets.backblaze.lock"], "{bad:?}");
        assert_eq!(p.iter().next().unwrap().data["min_days"], json!(90));
    }
}

#[test]
fn a_files_retention_from_the_native_answer() {
    let file = |r: Value| json!({ "fileName": "home-a/a.jpg", "fileRetention": r });
    assert_eq!(
        parse_file_retention(&file(json!({
            "isClientAuthorizedToRead": true,
            "value": { "mode": "governance", "retainUntilTimestamp": 1804154400000i64 }
        })))
        .unwrap(),
        Some(Retention {
            mode: Mode::Governance,
            retain_until_ms: 1_804_154_400_000
        })
    );
    assert_eq!(
        parse_file_retention(&file(json!({
            "isClientAuthorizedToRead": true,
            "value": { "mode": null, "retainUntilTimestamp": null }
        })))
        .unwrap(),
        None
    );
    for bad in [
        json!({ "isClientAuthorizedToRead": false, "value": null }),
        json!({ "isClientAuthorizedToRead": true, "value": { "mode": "loose", "retainUntilTimestamp": 1 } }),
        json!({ "isClientAuthorizedToRead": true, "value": { "mode": "governance" } }),
        Value::Null,
    ] {
        let p = parse_file_retention(&file(bad.clone())).unwrap_err();
        assert_eq!(p.codes(), ["buckets.backblaze.lock"], "{bad}");
    }
}
