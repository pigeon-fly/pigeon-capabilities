//! Object Lock retention (0.1.5): the requests, their signatures against the fixed test env,
//! the answers (S3's documented `<Retention>`), the HEAD lock headers, and the rule that a
//! lock is never shortened.

use pigeon_buckets::Keys;
use pigeon_buckets_s3::*;
use pigeon_kit::Env;
use pigeon_kit::env::parse_time;

fn b2() -> Endpoint {
    Endpoint {
        base: "https://s3.us-west-004.example.test".into(),
        region: "us-west-004".into(),
    }
}

fn keys() -> Keys {
    Keys {
        access_key_id: "AKEXAMPLE".into(),
        secret_access_key: "example-secret".into(),
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

fn ms(s: &str) -> i64 {
    parse_time(s).expect("a time")
}

fn codes_of(p: &pigeon_kit::Problems) -> Vec<&str> {
    p.codes()
}

// 90 days after the test env's now (2026-12-04T10:00:00Z).
const UNTIL: &str = "2027-03-04T10:00:00.000Z";

#[test]
fn put_retention_is_governance_with_its_md5_and_signed() {
    let env = Env::test();
    let (r, body) = put_object_retention(
        &env,
        &b2(),
        "photos-a",
        "home-a/a b.jpg",
        None,
        ms(UNTIL),
        &keys(),
    )
    .unwrap();
    assert_eq!(
        body,
        "<Retention xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Mode>GOVERNANCE</Mode>\
         <RetainUntilDate>2027-03-04T10:00:00.000Z</RetainUntilDate></Retention>"
    );
    assert_eq!(r.method, "PUT");
    assert_eq!(
        r.url,
        "https://s3.us-west-004.example.test/photos-a/home-a/a%20b.jpg?retention="
    );
    assert_eq!(header(&r.headers, "content-length"), Some("153"));
    assert_eq!(
        header(&r.headers, "content-md5"),
        Some(content_md5(body.as_bytes()).as_str())
    );
    // The body's MD5, as an independent implementation gives it.
    assert_eq!(content_md5(body.as_bytes()), "nPwklaay6tNcq/PWeXARKQ==");
    assert_eq!(
        header(&r.headers, "x-amz-content-sha256"),
        Some(sha256_hex(body.as_bytes()).as_str())
    );
    assert!(
        r.headers
            .iter()
            .all(|(k, _)| k != "x-amz-bypass-governance-retention")
    );
    let auth = header(&r.headers, "authorization").unwrap();
    assert!(
        auth.contains(
            "SignedHeaders=content-length;content-md5;host;x-amz-content-sha256;x-amz-date,"
        ),
        "{auth}"
    );
    // The canonical request it was signed over, spelled out.
    let canonical = canonical_request(
        "PUT",
        &b2(),
        "/photos-a/home-a/a%20b.jpg",
        &[("retention".into(), String::new())],
        &[
            ("content-length".into(), "153".into()),
            ("content-md5".into(), content_md5(body.as_bytes())),
        ],
        &sha256_hex(body.as_bytes()),
        "20261204T100000Z",
    );
    assert!(
        canonical.starts_with("PUT\n/photos-a/home-a/a%20b.jpg\nretention=\ncontent-length:153\n")
    );
    assert_eq!(
        auth.rsplit_once("Signature=").map(|(_, s)| s),
        Some(PUT_SIGNATURE)
    );
}

/// Pinned; checked once against an independent SigV4 implementation over the canonical
/// request above.
const PUT_SIGNATURE: &str = "8452758a268a1b1e3743047725f2c0708b86101c350a5683fcc370cae383dbc8";

#[test]
fn put_retention_takes_a_version() {
    let (r, _) = put_object_retention(
        &Env::test(),
        &b2(),
        "photos-a",
        "a.jpg",
        Some("4_z0a1b2c3"),
        ms(UNTIL),
        &keys(),
    )
    .unwrap();
    assert!(
        r.url
            .ends_with("/photos-a/a.jpg?retention=&versionId=4_z0a1b2c3")
    );
}

#[test]
fn put_retention_refuses_the_past_and_a_bad_target() {
    let env = Env::test();
    for until in [env.now_ms, env.now_ms - 1, MAX_RETAIN_UNTIL_MS + 1] {
        let p = put_object_retention(&env, &b2(), "photos-a", "a.jpg", None, until, &keys())
            .unwrap_err();
        assert_eq!(codes_of(&p), ["buckets.s3.retention"]);
    }
    let p = put_object_retention(&env, &b2(), "photos-a", "", Some(""), ms(UNTIL), &keys())
        .unwrap_err();
    assert_eq!(codes_of(&p), ["buckets.s3.key", "buckets.s3.key"]);
}

#[test]
fn get_retention_signs_only_host_and_amz() {
    let r = get_object_retention(&Env::test(), &b2(), "photos-a", "a.jpg", None, &keys()).unwrap();
    assert_eq!(r.method, "GET");
    assert!(r.url.ends_with("/photos-a/a.jpg?retention="));
    let auth = header(&r.headers, "authorization").unwrap();
    assert!(auth.contains("SignedHeaders=host;x-amz-content-sha256;x-amz-date,"));
}

#[test]
fn reads_s3s_documented_retention() {
    // GetObjectRetention's example answer in S3's API reference.
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Retention xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
  <Mode>GOVERNANCE</Mode>
  <RetainUntilDate>2020-01-01T00:00:00.000Z</RetainUntilDate>
</Retention>"#;
    assert_eq!(
        parse_object_retention(200, xml, None, 0).unwrap(),
        Some(Retention {
            mode: Mode::Governance,
            retain_until_ms: ms("2020-01-01T00:00:00Z"),
        })
    );
    let compliance = "<Retention><Mode>COMPLIANCE</Mode>\
                      <RetainUntilDate>2027-03-04T10:00:00Z</RetainUntilDate></Retention>";
    assert_eq!(
        parse_object_retention(200, compliance, None, 0)
            .unwrap()
            .unwrap()
            .mode,
        Mode::Compliance
    );
}

#[test]
fn no_retention_is_none_and_a_bad_one_is_refused() {
    assert_eq!(
        parse_object_retention(200, "<Retention></Retention>", None, 0).unwrap(),
        None
    );
    let none = "<Error><Code>NoSuchObjectLockConfiguration</Code>\
                <Message>The specified object does not have a ObjectLock configuration</Message></Error>";
    assert_eq!(parse_object_retention(404, none, None, 0).unwrap(), None);
    // Backblaze B2's code for the same, as it answered live.
    let b2 = "<Error><Code>ObjectLockConfigurationNotFoundError</Code>\
              <Message>The specified object does not have a ObjectLock configuration</Message></Error>";
    assert_eq!(parse_object_retention(404, b2, None, 0).unwrap(), None);
    assert!(parse_object_retention(403, b2, None, 0).is_err());
    for xml in [
        "<Retention><Mode>LOOSE</Mode><RetainUntilDate>2027-03-04T10:00:00Z</RetainUntilDate></Retention>",
        "<Retention><Mode>GOVERNANCE</Mode><RetainUntilDate>soon</RetainUntilDate></Retention>",
        "<Retention><Mode>GOVERNANCE</Mode></Retention>",
        "<ListBucketResult/>",
    ] {
        let p = parse_object_retention(200, xml, None, 0).unwrap_err();
        assert_eq!(codes_of(&p), ["buckets.s3.answer"], "{xml}");
    }
}

#[test]
fn retention_answers_go_through_the_throttle_check() {
    let slow = "<Error><Code>SlowDown</Code><Message>Your account has made too many requests</Message></Error>";
    let env = Env::test();
    let p = parse_object_retention(503, slow, Some("7"), env.now_ms).unwrap_err();
    assert_eq!(codes_of(&p), ["buckets.s3.slow_down"]);
    assert_eq!(throttled(&p), Some(7000));
    let p = parse_put_retention(503, slow, None, env.now_ms).unwrap_err();
    assert_eq!(codes_of(&p), ["buckets.s3.slow_down"]);
    let denied = "<Error><Code>AccessDenied</Code><Message>not allowed</Message></Error>";
    let p = parse_put_retention(403, denied, None, env.now_ms).unwrap_err();
    assert_eq!(codes_of(&p), ["buckets.s3.answer"]);
    assert!(p.to_string().contains("S3 403 AccessDenied"), "{p}");
    assert_eq!(parse_put_retention(200, "", None, env.now_ms), Ok(()));
}

#[test]
fn head_lock_headers_and_metadata() {
    let h: Vec<(String, String)> = [
        ("Content-Length", "1024"),
        ("X-Amz-Object-Lock-Mode", "GOVERNANCE"),
        (
            "x-amz-object-lock-retain-until-date",
            "2027-03-04T10:00:00.000Z",
        ),
        ("x-amz-object-lock-legal-hold", "OFF"),
        (
            "x-amz-meta-sha256",
            "44ce7dd67c959e0d3524ffac1771dfbba87d2b6b4b4e99e42034a8b803f8b072",
        ),
        ("X-Amz-Meta-Mtime", "1796378400"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let lock = parse_head_lock(&h);
    assert_eq!(lock.lock_mode, Some(Mode::Governance));
    assert_eq!(lock.retain_until_ms, Some(ms(UNTIL)));
    assert_eq!(lock.legal_hold, Some(false));
    assert_eq!(
        lock.meta.get("sha256").map(String::as_str),
        Some("44ce7dd67c959e0d3524ffac1771dfbba87d2b6b4b4e99e42034a8b803f8b072")
    );
    assert_eq!(
        lock.meta.get("mtime").map(String::as_str),
        Some("1796378400")
    );
    assert_eq!(
        lock.retention(),
        Some(Retention {
            mode: Mode::Governance,
            retain_until_ms: ms(UNTIL)
        })
    );
    // No lock headers, or unreadable ones: no lock.
    assert_eq!(parse_head_lock(&[]), HeadLock::default());
    let odd = vec![
        ("x-amz-object-lock-mode".to_string(), "LOOSE".to_string()),
        (
            "x-amz-object-lock-retain-until-date".to_string(),
            "2027-03-04".to_string(),
        ),
    ];
    assert_eq!(parse_head_lock(&odd).retention(), None);
    // An HTTP date reads too.
    assert_eq!(
        parse_lock_date("Thu, 04 Mar 2027 10:00:00 GMT"),
        Some(ms(UNTIL))
    );
}

#[test]
fn a_lock_is_never_shortened() {
    let now = Env::test().now_ms;
    let wanted = ms(UNTIL);
    let lock = |mode, until: &str| Retention {
        mode,
        retain_until_ms: ms(until),
    };
    let set = Ok(Decision::Set {
        retain_until_ms: wanted,
    });
    assert_eq!(never_shortens(None, wanted, now), set);
    for mode in [Mode::Governance, Mode::Compliance] {
        // Long enough already, exactly or longer: kept, never brought back to `wanted`.
        assert_eq!(
            never_shortens(Some(&lock(mode, UNTIL)), wanted, now),
            Ok(Decision::Keep)
        );
        assert_eq!(
            never_shortens(Some(&lock(mode, "2030-01-01T00:00:00Z")), wanted, now),
            Ok(Decision::Keep)
        );
        // Ended: set again.
        assert_eq!(
            never_shortens(Some(&lock(mode, "2026-01-01T00:00:00Z")), wanted, now),
            set
        );
    }
    // A shorter GOVERNANCE lock is lengthened; a shorter COMPLIANCE one is refused.
    assert_eq!(
        never_shortens(
            Some(&lock(Mode::Governance, "2027-01-01T00:00:00Z")),
            wanted,
            now
        ),
        set
    );
    let p = never_shortens(
        Some(&lock(Mode::Compliance, "2027-01-01T00:00:00Z")),
        wanted,
        now,
    )
    .unwrap_err();
    assert_eq!(codes_of(&p), ["buckets.s3.retention"]);
    // A wanted time not after now.
    let p = never_shortens(None, now, now).unwrap_err();
    assert_eq!(codes_of(&p), ["buckets.s3.retention"]);
}
