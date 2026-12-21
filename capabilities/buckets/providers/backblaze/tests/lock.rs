use pigeon_buckets_backblaze::{Lock, Retention, list_buckets, parse_lock};
use serde_json::{Value, json};

const BUCKET: &str = "example-destination";

fn listing(config: Value) -> Value {
    json!({ "buckets": [
        { "bucketName": "other-bucket", "fileLockConfiguration": {
            "isClientAuthorizedToRead": true,
            "value": { "isFileLockEnabled": true, "defaultRetention": {
                "mode": "compliance", "period": { "duration": 9, "unit": "years" } } } } },
        { "accountId": "0123456789ab", "bucketId": "0123456789abcdef", "bucketName": BUCKET,
          "bucketType": "allPrivate", "fileLockConfiguration": config }
    ] })
}

fn readable(enabled: bool, retention: Value) -> Value {
    json!({
        "isClientAuthorizedToRead": true,
        "value": { "isFileLockEnabled": enabled, "defaultRetention": retention }
    })
}

#[test]
fn no_lock() {
    let none = json!({ "mode": null, "period": null });
    assert_eq!(
        parse_lock(&listing(readable(false, none)), BUCKET).unwrap(),
        Lock {
            enabled: false,
            readable: true,
            default_retention: None
        }
    );
}

#[test]
fn lock_without_default_retention() {
    let none = json!({ "mode": null, "period": null });
    let lock = parse_lock(&listing(readable(true, none)), BUCKET).unwrap();
    assert!(lock.enabled && lock.readable && lock.default_retention.is_none());
}

#[test]
fn governance_for_30_days() {
    let r = json!({ "mode": "governance", "period": { "duration": 30, "unit": "days" } });
    assert_eq!(
        parse_lock(&listing(readable(true, r)), BUCKET).unwrap(),
        Lock {
            enabled: true,
            readable: true,
            default_retention: Some(Retention {
                mode: "governance".into(),
                days: 30
            })
        }
    );
}

#[test]
fn compliance_for_1_year() {
    let r = json!({ "mode": "compliance", "period": { "duration": 1, "unit": "years" } });
    let lock = parse_lock(&listing(readable(true, r)), BUCKET).unwrap();
    assert_eq!(
        lock.default_retention,
        Some(Retention {
            mode: "compliance".into(),
            days: 365
        })
    );
}

#[test]
fn unreadable_is_not_a_problem() {
    let config = json!({ "isClientAuthorizedToRead": false, "value": null });
    assert_eq!(
        parse_lock(&listing(config), BUCKET).unwrap(),
        Lock {
            enabled: false,
            readable: false,
            default_retention: None
        }
    );
}

#[test]
fn malformed_answers_are_problems() {
    let code = |r: Result<Lock, pigeon_kit::Problems>| {
        r.unwrap_err()
            .codes()
            .iter()
            .map(|c| c.to_string())
            .collect::<Vec<_>>()
    };
    let lock = ["buckets.backblaze.lock"];
    assert_eq!(code(parse_lock(&json!({ "buckets": [] }), BUCKET)), lock);
    assert_eq!(code(parse_lock(&listing(Value::Null), BUCKET)), lock);
    for r in [
        json!({ "mode": "strict", "period": { "duration": 1, "unit": "days" } }),
        json!({ "mode": "governance", "period": { "duration": 1, "unit": "weeks" } }),
        json!({ "mode": "governance", "period": { "duration": 0, "unit": "days" } }),
        json!({ "mode": "governance", "period": null }),
        json!({ "mode": "governance", "period": { "duration": u64::MAX, "unit": "years" } }),
    ] {
        assert_eq!(
            code(parse_lock(&listing(readable(true, r.clone())), BUCKET)),
            lock,
            "{r}"
        );
    }
}

fn authorized(api_url: &str) -> Value {
    json!({
        "accountId": "0123456789ab",
        "authorizationToken": "example-session-token",
        "apiInfo": { "storageApi": { "apiUrl": api_url } }
    })
}

#[test]
fn the_request_names_one_bucket_and_holds_no_token() {
    let r = list_buckets(&authorized("https://api004.backblazeb2.com"), BUCKET).unwrap();
    assert_eq!(r.method, "POST");
    assert_eq!(
        r.url,
        "https://api004.backblazeb2.com/b2api/v4/b2_list_buckets"
    );
    assert_eq!(
        r.body,
        json!({ "accountId": "0123456789ab", "bucketName": BUCKET })
    );
    assert!(
        !serde_json::to_string(&r)
            .unwrap()
            .contains("example-session-token")
    );
}

#[test]
fn the_request_goes_only_to_backblaze() {
    for url in [
        "http://api004.backblazeb2.com",
        "https://api004.backblazeb2.com.example.test",
        "https://example.test/api004.backblazeb2.com",
        "https://user@api004.backblazeb2.com",
        "https://.backblazeb2.com",
    ] {
        assert!(list_buckets(&authorized(url), BUCKET).is_err(), "{url}");
    }
    assert!(list_buckets(&authorized("https://api004.backblazeb2.com"), "-bad").is_err());
}
