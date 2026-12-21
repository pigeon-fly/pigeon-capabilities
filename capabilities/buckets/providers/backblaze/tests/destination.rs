use pigeon_buckets_backblaze::{
    Destination, READ_CAPABILITIES, REFUSED_CAPABILITIES, WRITE_CAPABILITIES,
    check_write_authorization,
};
use serde_json::{Value, json};

const ENDPOINT: &str = "https://s3.us-west-004.backblazeb2.com";

fn dest(prefix: &str) -> Destination {
    Destination {
        name: "home-a".into(),
        region: "us-west-004".into(),
        bucket: "example-destination".into(),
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

fn write_key(prefix: Value) -> Value {
    answer("example-destination", prefix, WRITE_CAPABILITIES)
}

fn with<'a>(extra: &[&'a str]) -> Vec<&'a str> {
    let mut all: Vec<&'a str> = WRITE_CAPABILITIES.to_vec();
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
fn an_exact_write_key_passes() {
    assert_eq!(
        check_write_authorization(&dest("example/"), &write_key(json!("example/")), false),
        Ok(())
    );
    assert_eq!(
        check_write_authorization(&dest(""), &write_key(Value::Null), false),
        Ok(())
    );
}

#[test]
fn read_capabilities_may_come_along() {
    let a = answer(
        "example-destination",
        json!("example/"),
        &with(READ_CAPABILITIES),
    );
    assert_eq!(
        check_write_authorization(&dest("example/"), &a, false),
        Ok(())
    );
}

#[test]
fn another_bucket_is_refused() {
    let a = answer("other-bucket", json!("example/"), WRITE_CAPABILITIES);
    assert_eq!(
        codes(check_write_authorization(&dest("example/"), &a, false)),
        ["buckets.backblaze.write_key"]
    );
}

#[test]
fn a_key_for_every_bucket_is_refused() {
    let mut a = write_key(json!("example/"));
    a["apiInfo"]["storageApi"]["allowed"]["buckets"] = Value::Null;
    assert_eq!(
        codes(check_write_authorization(&dest("example/"), &a, false)),
        ["buckets.backblaze.write_key"]
    );
}

#[test]
fn a_wider_prefix_is_refused() {
    for wider in [Value::Null, json!(""), json!("exam"), json!("example")] {
        let r = check_write_authorization(&dest("example/"), &write_key(wider.clone()), false);
        assert!(messages(r).contains("wider"), "{wider}");
    }
}

#[test]
fn a_narrower_or_other_prefix_is_refused() {
    let r = check_write_authorization(&dest("example/"), &write_key(json!("example/a/")), false);
    assert!(messages(r).contains("narrower"));
    let r = check_write_authorization(&dest("example/"), &write_key(json!("other/")), false);
    assert!(messages(r).contains("outside"));
}

#[test]
fn a_missing_capability_is_named() {
    let a = answer(
        "example-destination",
        json!("example/"),
        &["listBuckets", "listFiles", "readFiles"],
    );
    let r = check_write_authorization(&dest("example/"), &a, false);
    assert_eq!(codes(r.clone()), ["buckets.backblaze.write_key"]);
    let p = r.unwrap_err();
    let p = p.iter().next().unwrap();
    assert!(p.message.contains("writeFiles"), "{}", p.message);
    assert_eq!(p.data["missing"], json!(["writeFiles"]));
}

#[test]
fn deleting_is_refused_unless_allowed() {
    let a = answer(
        "example-destination",
        json!("example/"),
        &with(&["deleteFiles"]),
    );
    let r = check_write_authorization(&dest("example/"), &a, false);
    assert!(messages(r).contains("deleteFiles"));
    assert_eq!(
        check_write_authorization(&dest("example/"), &a, true),
        Ok(())
    );
}

#[test]
fn each_dangerous_capability_is_refused() {
    for c in REFUSED_CAPABILITIES {
        let a = answer("example-destination", json!("example/"), &with(&[c]));
        for allow_delete in [false, true] {
            let r = check_write_authorization(&dest("example/"), &a, allow_delete);
            assert_eq!(codes(r.clone()), ["buckets.backblaze.write_key"], "{c}");
            assert!(messages(r).contains(c), "{c}");
        }
    }
}

#[test]
fn an_unknown_capability_is_refused() {
    let a = answer(
        "example-destination",
        json!("example/"),
        &with(&["writeEverything"]),
    );
    let r = check_write_authorization(&dest("example/"), &a, true);
    assert!(messages(r).contains("writeEverything"));
}

#[test]
fn a_strange_capability_is_not_repeated() {
    let a = answer(
        "example-destination",
        json!("example/"),
        &with(&["a b <c>"]),
    );
    let r = check_write_authorization(&dest("example/"), &a, true);
    let m = messages(r);
    assert!(m.contains("not a plain name") && !m.contains("<c>"), "{m}");
}

#[test]
fn another_region_is_refused() {
    let mut a = write_key(json!("example/"));
    a["apiInfo"]["storageApi"]["s3ApiUrl"] = json!("https://s3.eu-central-003.backblazeb2.com");
    assert_eq!(
        codes(check_write_authorization(&dest("example/"), &a, false)),
        ["buckets.backblaze.write_key"]
    );
}

#[test]
fn messages_never_hold_the_token() {
    let a = answer("other-bucket", Value::Null, &["writeKeys", "shareFiles"]);
    let m = messages(check_write_authorization(&dest("example/"), &a, false));
    assert!(!m.is_empty() && !m.contains("example-session-token"), "{m}");
}

#[test]
fn a_malformed_destination_is_refused() {
    let mut d = dest("example/");
    d.region = "west".into();
    assert_eq!(
        codes(check_write_authorization(
            &d,
            &write_key(json!("example/")),
            false
        )),
        ["buckets.backblaze.destination"]
    );
    assert!(d.bind().is_err());
}

#[test]
fn a_destination_binds_to_its_bucket() {
    let s = dest("example/").bind().unwrap();
    assert_eq!(s.account, "backblaze:home-a");
    assert_eq!(s.endpoint, ENDPOINT);
    assert_eq!(s.bucket, "example-destination");
    assert_eq!(s.prefix, "example/");
}

#[test]
fn a_destination_refuses_unknown_fields() {
    let r: Result<Destination, _> = serde_json::from_value(json!({
        "name": "home-a", "region": "us-west-004", "bucket": "example-destination", "extra": 1
    }));
    assert!(r.is_err());
}
