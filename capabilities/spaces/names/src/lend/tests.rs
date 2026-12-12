//! The protocol replayed: a lease table with a gate lease (site and mail) and a site lease,
//! requests for them and for names never given, checked against the borrower's [`verify`]; and
//! the borrower's checks one by one, against requests signed as the protocol writes them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use super::*;
use ed25519_dalek::SigningKey;
use pigeon_web_routes::gate;
use serde_json::json;

const NOW: i64 = 1_796_000_000_000;
const GATED: &str = "rough-pear.example.test";
const SHOWN: &str = "blue-fig.example.test";

fn leases() -> Leases {
    serde_json::from_value(json!({
        "table": {"rows": {
            GATED: {"to": "tenant-b", "for": ["site", "mail"]},
            SHOWN: {"to": "tenant-c", "for": ["site"], "face": "site"},
        }},
        "origins": {
            GATED: {"origin": "https://tenant-b.example-sub.workers.dev/", "forward_to": "${FORWARD_TO}"},
            SHOWN: {"origin": "https://tenant-c.example-sub.workers.dev"},
        },
    }))
    .unwrap()
}

fn lender() -> Lender {
    Lender::from_seed([7; 32])
}

fn h(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// The borrower's check as a yes or no, pinning `name` and `key`.
fn signed_ok(
    key: &str,
    name: &str,
    headers: &[(String, String)],
    method: &str,
    path: &str,
    body: &[u8],
    now: i64,
) -> bool {
    let header = |n: &str| {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(n))
            .map(|(_, v)| v.clone())
    };
    verify(&Pinned::new(name, key), method, path, body, &header, now).is_ok()
}

fn proxy(a: Answer) -> Proxy {
    match a {
        Answer::Proxy(p) => p,
        other => panic!("not forwarded: {other:?}"),
    }
}

/// A session cookie of a session id's shape.
fn session() -> String {
    format!(
        "{}={}",
        gate::SESSION_COOKIE,
        "s".repeat(gate::SESSION_ID_LEN)
    )
}

/// A proposer key's shape.
fn key() -> String {
    format!("Bearer pgp_{}", "k".repeat(KEY_BODY_LEN))
}

#[test]
fn a_gate_lease_without_a_session_answers_as_a_name_never_given() {
    let l = leases();
    for host in [GATED, "never-given.example.test"] {
        for method in ["GET", "HEAD"] {
            assert_eq!(answer(&l, host, method, "/", "", NOW), Answer::Refused);
            assert_eq!(
                answer(&l, host, method, "/a?b=c", "x=1", NOW),
                Answer::Refused
            );
            assert_eq!(
                answer(&l, host, method, "/console/", "", NOW),
                Answer::Refused
            );
            // The sign-in page, at its one path, on every name.
            assert_eq!(answer(&l, host, method, gate::PATH, "", NOW), Answer::Gate);
        }
    }
    // The gate's endpoints: the borrower's for a lease, the lender's decoys otherwise.
    let challenge = proxy(answer(&l, GATED, "POST", gate::CHALLENGE, "", NOW));
    assert_eq!(
        challenge.url,
        format!(
            "https://tenant-b.example-sub.workers.dev{}",
            gate::CHALLENGE
        )
    );
    assert!(challenge.gated && challenge.endpoint);
    assert_eq!(
        answer(
            &l,
            "never-given.example.test",
            "POST",
            gate::CHALLENGE,
            "",
            NOW
        ),
        Answer::Challenge
    );
    assert_eq!(
        answer(
            &l,
            "never-given.example.test",
            "POST",
            gate::VERIFY,
            "",
            NOW
        ),
        Answer::NotSignedIn
    );
}

#[test]
fn only_a_credential_of_the_right_shape_is_forwarded() {
    let l = leases();
    let forged = [
        format!("{}=xyz", gate::SESSION_COOKIE),
        format!("{}={}", gate::SESSION_COOKIE, "s".repeat(44)),
        format!("{}={}!", gate::SESSION_COOKIE, "s".repeat(42)),
        format!("other={}", "s".repeat(gate::SESSION_ID_LEN)),
    ];
    for c in &forged {
        assert_eq!(
            answer(&l, GATED, "GET", "/", c, NOW),
            Answer::Refused,
            "{c}"
        );
    }
    for a in [
        "Bearer x".to_owned(),
        "Bearer pgp_short".to_owned(),
        format!("Bearer xyz_{}", "k".repeat(KEY_BODY_LEN)),
        format!("Basic pgp_{}", "k".repeat(KEY_BODY_LEN)),
        format!("Bearer pgp_{}=", "k".repeat(KEY_BODY_LEN - 1)),
    ] {
        assert_eq!(
            answer_for(&l, GATED, "GET", "/", "", &a, NOW),
            Answer::Refused,
            "{a}"
        );
    }
    assert!(matches!(
        answer(&l, GATED, "GET", "/", &session(), NOW),
        Answer::Proxy(_)
    ));
    for a in [key(), format!("bearer  wbp_{}", "k".repeat(KEY_BODY_LEN))] {
        assert!(matches!(
            answer_for(&l, GATED, "GET", "/_pigeon/console/status", "", &a, NOW),
            Answer::Proxy(_)
        ));
        // A name never given refuses it, as it refuses everything.
        assert_eq!(
            answer_for(&l, "never-given.example.test", "GET", "/", "", &a, NOW),
            Answer::Refused
        );
    }
    assert!(is_proposer_key(&format!(
        "pgp_{}",
        "a".repeat(KEY_BODY_LEN)
    )));
    assert!(!is_proposer_key(&format!(
        "pgp_{}",
        "a".repeat(KEY_BODY_LEN + 1)
    )));
}

#[test]
fn every_refusal_and_decoy_waits_for_the_floor() {
    assert_eq!(MIN_REFUSAL_MS, 250);
    assert_eq!(refusal_wait_ms(NOW, NOW), MIN_REFUSAL_MS);
    assert_eq!(refusal_wait_ms(NOW, NOW + 100), MIN_REFUSAL_MS - 100);
    assert_eq!(refusal_wait_ms(NOW, NOW + 400), 0);
    assert_eq!(refusal_wait_ms(NOW, NOW - 5), MIN_REFUSAL_MS);
    assert!(Answer::Refused.waits() && Answer::NotSignedIn.waits() && Answer::Challenge.waits());
    assert!(!Answer::Gate.waits());
    assert!(!proxy(answer(&leases(), GATED, "GET", "/", &session(), NOW)).endpoint);
}

#[test]
fn a_gate_lease_s_refusal_from_its_origin_is_the_lender_s_own() {
    let l = leases();
    let page = proxy(answer(&l, GATED, "GET", "/", &session(), NOW));
    assert!(page.gated && !page.endpoint);
    assert_eq!(page.back(Some(404), true), Some(Back::Refused));
    assert_eq!(page.back(None, true), Some(Back::Refused));
    assert_eq!(page.back(Some(200), false), Some(Back::Pass));
    assert_eq!(page.back(Some(409), false), Some(Back::Pass));
    // A 404 with a body is the console's or the site's, for a visitor let through.
    assert_eq!(page.back(Some(404), false), Some(Back::Pass));
    let verify = proxy(answer(&l, GATED, "POST", gate::VERIFY, "", NOW));
    assert_eq!(verify.back(Some(401), false), Some(Back::NotSignedIn));
    assert_eq!(verify.back(Some(200), false), Some(Back::Endpoint));
    assert_eq!(verify.back(Some(502), false), Some(Back::Refused));
    // A `site` lease shows itself: its answers pass, a failure is the lender's 502.
    let shown = proxy(answer(&l, SHOWN, "GET", "/", "", NOW));
    assert!(!shown.gated);
    assert_eq!(shown.back(Some(404), true), Some(Back::Pass));
    assert_eq!(shown.back(None, true), None);
}

#[test]
fn federation_goes_to_the_borrower_for_a_lease_without_a_session() {
    let l = leases();
    for path in ["/_pigeon/federation/token", "/_pigeon/federation/call"] {
        let p = proxy(answer(&l, GATED, "POST", path, "", NOW));
        assert_eq!(p.path, path);
        assert!(p.gated && !p.endpoint);
        // A name never given refuses it; a GET is refused, as any other.
        assert_eq!(
            answer(&l, "never-given.example.test", "POST", path, "", NOW),
            Answer::Refused
        );
        assert_eq!(answer(&l, GATED, "GET", path, "", NOW), Answer::Refused);
    }
}

#[test]
fn enrolment_goes_to_the_borrower_for_a_lease_and_is_refused_otherwise() {
    let l = leases();
    for path in [gate::ENROL_OPTIONS, gate::ENROL] {
        let p = proxy(answer(&l, GATED, "POST", path, "", NOW));
        assert_eq!(p.path, path);
        assert_eq!(
            answer(&l, "never-given.example.test", "POST", path, "", NOW),
            Answer::NotSignedIn
        );
    }
    let mut none = leases();
    none.origins.clear();
    assert_eq!(
        answer(&none, GATED, "POST", gate::ENROL, "", NOW),
        Answer::NotSignedIn
    );
}

#[test]
fn the_sign_in_page_and_its_assets_are_the_lenders_own_on_every_host() {
    let l = leases();
    let cookie = session();
    for host in [GATED, SHOWN, "never-given.example.test"] {
        for c in ["", cookie.as_str()] {
            for path in [gate::PATH, gate::JS, gate::CSS] {
                for method in ["GET", "HEAD"] {
                    assert_eq!(answer(&l, host, method, path, c, NOW), Answer::Gate);
                }
            }
        }
    }
    // What the Worker sends for them: the crate's, byte for byte, its policy in the headers.
    assert_eq!(gate::page_for("GET", gate::JS), gate::script());
    assert_eq!(gate::page_for("GET", gate::PATH), gate::page());
    assert!(
        gate::page()
            .headers
            .iter()
            .any(|(k, v)| k == "content-security-policy" && v == gate::CSP)
    );
}

#[test]
fn with_a_session_the_gate_lease_is_forwarded_path_and_query_kept() {
    let l = leases();
    let cookie = session();
    let p = proxy(answer(
        &l,
        "Rough-Pear.Example.Test.",
        "GET",
        "/a/b?c=d",
        &cookie,
        NOW,
    ));
    assert_eq!(p.url, "https://tenant-b.example-sub.workers.dev/a/b?c=d");
    assert_eq!(p.host, GATED);
    assert_eq!(p.path, "/a/b?c=d");
    // With a session, an unknown name is still refused.
    assert_eq!(
        answer(&l, "never-given.example.test", "GET", "/", &cookie, NOW),
        Answer::Refused
    );
}

#[test]
fn a_site_lease_shows_and_refuses_what_it_does_not_carry() {
    let l = leases();
    let p = proxy(answer(&l, SHOWN, "GET", "/", "", NOW));
    assert_eq!(p.url, "https://tenant-c.example-sub.workers.dev/");
    assert_eq!(answer(&l, SHOWN, "PUT", "/x", "", NOW), Answer::Refused);
}

#[test]
fn a_lease_without_an_origin_answers_as_unknown() {
    let mut l = leases();
    l.origins.clear();
    let cookie = session();
    assert_eq!(answer(&l, GATED, "GET", "/", &cookie, NOW), Answer::Refused);
    assert_eq!(answer(&l, SHOWN, "GET", "/", "", NOW), Answer::Refused);
    assert_eq!(
        answer(&l, GATED, "POST", gate::CHALLENGE, "", NOW),
        Answer::Challenge
    );
}

#[test]
fn the_signed_request_verifies_for_the_borrower_and_nothing_else() {
    let k = lender();
    let key = k.public();
    assert!(public_key_reads(&key));
    let body = b"{\"a\":1}";
    let s = Signed::new("post", GATED, "/_pigeon/x?y=1", NOW, body);
    assert_eq!(
        s.message(),
        format!(
            "pigeon-lend-v1\nPOST\n{GATED}\n/_pigeon/x?y=1\n{NOW}\n{}",
            body_sha256(body)
        )
    );
    let headers = request_headers(&h(&[("accept", "*/*")]), &[], k.headers(&s));
    let ok = |name: &str, method: &str, path: &str, body: &[u8], now: i64| {
        signed_ok(&key, name, &headers, method, path, body, now)
    };
    assert!(ok(GATED, "POST", "/_pigeon/x?y=1", body, NOW));
    assert!(ok(GATED, "POST", "/_pigeon/x?y=1", body, NOW + MAX_SKEW_MS));
    assert!(!ok(
        GATED,
        "POST",
        "/_pigeon/x?y=1",
        body,
        NOW + MAX_SKEW_MS + 1
    ));
    assert!(
        !ok(SHOWN, "POST", "/_pigeon/x?y=1", body, NOW),
        "another name"
    );
    assert!(
        !ok(GATED, "GET", "/_pigeon/x?y=1", body, NOW),
        "another method"
    );
    assert!(!ok(GATED, "POST", "/_pigeon/x", body, NOW), "another path");
    assert!(
        !ok(GATED, "POST", "/_pigeon/x?y=1", b"{}", NOW),
        "another body"
    );
    let other = Lender::from_seed([8; 32]).public();
    assert!(!signed_ok(
        &other,
        GATED,
        &headers,
        "POST",
        "/_pigeon/x?y=1",
        body,
        NOW
    ));
    // Each header is needed.
    for drop in [H_LENT, H_TIME, H_SIGNATURE] {
        let less: Vec<_> = headers.iter().filter(|(k, _)| k != drop).cloned().collect();
        assert!(!signed_ok(
            &key,
            GATED,
            &less,
            "POST",
            "/_pigeon/x?y=1",
            body,
            NOW
        ));
    }
    // GET signs the empty body.
    let g = Signed::new("GET", GATED, "/", NOW, b"");
    assert!(signed_ok(&key, GATED, &k.headers(&g), "GET", "/", b"", NOW));
}

#[test]
fn the_secret_round_trips_and_never_prints() {
    let k = lender();
    let again = Lender::from_secret(&k.secret()).unwrap();
    assert_eq!(again.public(), k.public());
    assert_eq!(k.public().len(), 43);
    assert!(!format!("{k:?}").contains(&k.secret()));
    assert!(Lender::from_secret("short").is_none());
}

#[test]
fn cookies_are_kept_apart_both_ways() {
    let incoming = h(&[
        ("Host", GATED),
        ("Cookie", "zone-wide=1; __Host-pigeon-gate=s1"),
        ("cookie", "b=2"),
        ("X-Pigeon-Lent", "forged.example.test"),
        ("x-pigeon-signature", "forged"),
        ("CF-Connecting-IP", "192.0.2.1"),
        ("content-length", "7"),
        ("accept-language", "en"),
    ]);
    let signed = lender().headers(&Signed::new("GET", GATED, "/", NOW, b""));
    let out = request_headers(&incoming, &["zone-wide".to_owned()], signed);
    let names: Vec<&str> = out.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        names,
        ["accept-language", "cookie", H_LENT, H_TIME, H_SIGNATURE]
    );
    assert_eq!(out[1].1, "__Host-pigeon-gate=s1; b=2");
    assert_eq!(out[2].1, GATED, "the lender's own, not the visitor's");

    let back = response_headers(
        &h(&[
            (
                "set-cookie",
                "__Host-pigeon-gate=s2; Path=/; Secure; HttpOnly",
            ),
            ("Set-Cookie", "wide=1; Domain=example.test; Path=/"),
            (
                "location",
                "https://tenant-b.example-sub.workers.dev/next?a=1",
            ),
            ("content-type", "text/html"),
        ]),
        "https://tenant-b.example-sub.workers.dev/",
        GATED,
    );
    assert_eq!(
        back,
        h(&[
            (
                "set-cookie",
                "__Host-pigeon-gate=s2; Path=/; Secure; HttpOnly"
            ),
            ("location", "https://rough-pear.example.test/next?a=1"),
            ("content-type", "text/html"),
        ])
    );
    // A Location elsewhere stays.
    let elsewhere = response_headers(
        &h(&[(
            "location",
            "https://tenant-b.example-sub.workers.dev.example.test/",
        )]),
        "https://tenant-b.example-sub.workers.dev",
        GATED,
    );
    assert_eq!(
        elsewhere[0].1,
        "https://tenant-b.example-sub.workers.dev.example.test/"
    );
}

#[test]
fn mail_is_handed_over_signed_with_its_envelope() {
    let l = leases();
    let to = format!("mail+news@{GATED}");
    let ho = mail(&l, &to, NOW).unwrap();
    assert_eq!(
        ho.url,
        "https://tenant-b.example-sub.workers.dev/_pigeon/mail"
    );
    assert_eq!(ho.host, GATED);
    assert_eq!(ho.forward_to.as_deref(), Some(FORWARD_TO_BINDING));
    for other in [
        format!("hello@{GATED}"),
        format!("mail@{SHOWN}"),
        "mail@never-given.example.test".to_owned(),
        "hello@example.test".to_owned(),
    ] {
        assert_eq!(mail(&l, &other, NOW), None, "{other}");
    }

    let k = lender();
    let raw = b"From: a@example.test\r\nSubject: hi\r\n\r\nhello\r\n";
    let s = Signed::mail(GATED, NOW, raw, "a@example.test", &to);
    assert!(
        s.message()
            .ends_with(&format!("\n{}\na@example.test\n{to}", body_sha256(raw)))
    );
    let headers = k.headers(&s);
    assert!(headers.iter().any(|(k, v)| k == H_MAIL_TO && *v == to));
    let key = k.public();
    assert!(signed_ok(
        &key, GATED, &headers, "POST", MAIL_PATH, raw, NOW
    ));
    // The envelope is signed: another recipient does not verify.
    let mut forged = headers.clone();
    for (k, v) in &mut forged {
        if k == H_MAIL_FROM {
            *v = "b@example.test".into();
        }
    }
    assert!(!signed_ok(
        &key, GATED, &forged, "POST", MAIL_PATH, raw, NOW
    ));
}

#[test]
fn the_table_reads_back_and_has_one_digest() {
    let l = leases();
    let text = serde_json::to_string(&l).unwrap();
    let back: Leases = serde_json::from_str(&text).unwrap();
    assert_eq!(back, l);
    assert_eq!(back.digest(), l.digest());
    assert!(Leases::default().is_empty());
    assert_ne!(Leases::default().digest(), l.digest());
}

// The borrower's checks, one by one.
const PINNED: &str = "lent-a.example.test";
const AT: i64 = 1_796_464_800_000;

/// A test key: a fixed seed, never a real one.
fn signing_key() -> SigningKey {
    SigningKey::from_bytes(&[7u8; 32])
}

fn pinned() -> Pinned {
    Pinned::new(
        PINNED,
        &B64.encode(signing_key().verifying_key().to_bytes()),
    )
}

/// Signs as the lender does, written out from the protocol (not with [`message`]): the
/// headers it adds.
fn sign(
    method: &str,
    host: &str,
    path: &str,
    time: i64,
    body: &[u8],
    mail: Option<(&str, &str)>,
) -> BTreeMap<String, String> {
    let mut s = String::from("pigeon-lend-v1\n");
    s += &format!("{method}\n{host}\n{path}\n{time}\n");
    s += &hex::encode(sha2::Sha256::digest(body));
    if let Some((from, to)) = mail {
        s += &format!("\n{from}\n{to}");
    }
    let sig = signing_key().sign(s.as_bytes());
    let mut h = BTreeMap::from([
        ("x-pigeon-lent".to_owned(), host.to_owned()),
        ("x-pigeon-time".to_owned(), time.to_string()),
        ("x-pigeon-signature".to_owned(), B64.encode(sig.to_bytes())),
    ]);
    if let Some((from, to)) = mail {
        h.insert("x-pigeon-mail-from".into(), from.into());
        h.insert("x-pigeon-mail-to".into(), to.into());
    }
    h
}

fn check(
    p: &Pinned,
    method: &str,
    path: &str,
    body: &[u8],
    h: &BTreeMap<String, String>,
    now: i64,
) -> Result<Verified, Refused> {
    let header = |n: &str| h.get(&n.to_ascii_lowercase()).cloned();
    verify(p, method, path, body, &header, now)
}

#[test]
fn a_signed_request_verifies() {
    let h = sign("GET", PINNED, "/a/b?c=d", AT, b"", None);
    let v = check(&pinned(), "GET", "/a/b?c=d", b"", &h, AT).expect("verifies");
    assert_eq!(v.host, PINNED);
    assert_eq!(v.mail, None);
    // Within a minute either way.
    assert!(check(&pinned(), "GET", "/a/b?c=d", b"", &h, AT + 60_000).is_ok());
    assert!(check(&pinned(), "GET", "/a/b?c=d", b"", &h, AT - 60_000).is_ok());
    // The method is compared uppercase.
    assert!(check(&pinned(), "get", "/a/b?c=d", b"", &h, AT).is_ok());
}

#[test]
fn a_handover_signs_its_envelope() {
    let raw = b"From: a@example.test\r\n\r\nhi\r\n";
    let env = ("user@example.test", "mail@lent-a.example.test");
    let h = sign("POST", PINNED, MAIL_PATH, AT, raw, Some(env));
    let v = check(&pinned(), "POST", MAIL_PATH, raw, &h, AT).expect("verifies");
    assert_eq!(
        v.mail,
        Some(MailEnvelope {
            from: env.0.into(),
            to: env.1.into()
        })
    );
    // Another recipient than the one signed.
    let mut other = h.clone();
    other.insert(
        "x-pigeon-mail-to".into(),
        "mail+x@lent-a.example.test".into(),
    );
    assert_eq!(
        check(&pinned(), "POST", MAIL_PATH, raw, &other, AT),
        Err(Refused::Signature)
    );
    // A handover without its envelope.
    let mut bare = h.clone();
    bare.remove("x-pigeon-mail-from");
    assert_eq!(
        check(&pinned(), "POST", MAIL_PATH, raw, &bare, AT),
        Err(Refused::Missing)
    );
}

#[test]
fn the_wrong_host_is_refused() {
    // Signed for another name: refused before the signature is looked at.
    let h = sign("GET", "other-name.example.test", "/", AT, b"", None);
    assert_eq!(
        check(&pinned(), "GET", "/", b"", &h, AT),
        Err(Refused::Host)
    );
    // The header changed after signing.
    let mut h = sign("GET", PINNED, "/", AT, b"", None);
    h.insert("x-pigeon-lent".into(), "LENT-A.example.test".into());
    assert_eq!(
        check(&pinned(), "GET", "/", b"", &h, AT),
        Err(Refused::Host)
    );
    // Pinned to another name.
    let h = sign("GET", PINNED, "/", AT, b"", None);
    let p = Pinned::new(
        "other-name.example.test",
        &B64.encode(signing_key().verifying_key().to_bytes()),
    );
    assert_eq!(check(&p, "GET", "/", b"", &h, AT), Err(Refused::Host));
}

#[test]
fn an_old_or_future_time_is_refused() {
    let h = sign("GET", PINNED, "/", AT, b"", None);
    assert_eq!(
        check(&pinned(), "GET", "/", b"", &h, AT + 60_001),
        Err(Refused::Time)
    );
    assert_eq!(
        check(&pinned(), "GET", "/", b"", &h, AT - 60_001),
        Err(Refused::Time)
    );
    let mut h = h;
    h.insert("x-pigeon-time".into(), "-1".into());
    assert_eq!(
        check(&pinned(), "GET", "/", b"", &h, AT),
        Err(Refused::Time)
    );
}

#[test]
fn a_changed_request_is_refused() {
    let body = br#"{"a":1}"#;
    let h = sign("POST", PINNED, "/_pigeon/gate/verify", AT, body, None);
    assert!(check(&pinned(), "POST", "/_pigeon/gate/verify", body, &h, AT).is_ok());
    // Another body, path, query or method than the one signed.
    for (m, p, b) in [
        ("POST", "/_pigeon/gate/verify", &br#"{"a":2}"#[..]),
        ("POST", "/_pigeon/gate/verify", b""),
        ("POST", "/_pigeon/gate/challenge", body),
        ("POST", "/_pigeon/gate/verify?x=1", body),
        ("PUT", "/_pigeon/gate/verify", body),
    ] {
        assert_eq!(
            check(&pinned(), m, p, b, &h, AT),
            Err(Refused::Signature),
            "{m} {p}"
        );
    }
    // Signed by another key.
    let p = Pinned::new(
        PINNED,
        &B64.encode(
            SigningKey::from_bytes(&[9u8; 32])
                .verifying_key()
                .to_bytes(),
        ),
    );
    assert_eq!(
        check(&p, "POST", "/_pigeon/gate/verify", body, &h, AT),
        Err(Refused::Signature)
    );
}

#[test]
fn unsigned_or_unpinned_is_refused() {
    let none = BTreeMap::new();
    assert!(!has_headers(&|n| none.get(n).cloned()));
    assert_eq!(
        check(&pinned(), "GET", "/", b"", &none, AT),
        Err(Refused::Missing)
    );
    // No key pinned (host.toml's `key = ""`): even a good signature is refused.
    let h = sign("GET", PINNED, "/", AT, b"", None);
    assert!(has_headers(&|n| h.get(n).cloned()));
    let empty = Pinned::new(PINNED, "");
    assert!(!empty.ready());
    assert_eq!(check(&empty, "GET", "/", b"", &h, AT), Err(Refused::NoKey));
    assert!(!Pinned::new(PINNED, "not a key").ready());
}

#[test]
fn mail_for_a_lent_name_is_told_from_the_zones_own_and_its_copy_filled() {
    assert!(lent_recipient(
        "<mail@rough-pear.example.test>",
        "example.test"
    ));
    assert!(!lent_recipient("hello@Example.Test.", "example.test"));
    assert!(!lent_recipient("no-at-sign", "example.test"));
    let var = |n: &str| (n == "FORWARD_TO").then(|| " copy@example.org ".to_owned());
    assert_eq!(
        copy_to(Some(FORWARD_TO_BINDING), &var).as_deref(),
        Some("copy@example.org")
    );
    assert_eq!(
        copy_to(Some("a@example.org"), &var).as_deref(),
        Some("a@example.org")
    );
    assert_eq!(copy_to(Some(FORWARD_TO_BINDING), &|_| None), None);
    assert_eq!(copy_to(Some("  "), &var), None);
    assert_eq!(copy_to(None, &var), None);
}

/// A copy to a lent name of the same lender is handed over (Email Routing refuses a forward to
/// the Worker it came from), then that lease's own copy is followed out; a chain that comes
/// back to a lease already reached ends.
#[test]
fn a_copy_to_a_lent_name_is_handed_over_and_its_own_copy_followed() {
    let mut l = leases();
    // tenant-c's copy goes to tenant-b's lent name; tenant-b's copy goes out.
    l.table = serde_json::from_value(json!({"rows": {
        GATED: {"to": "tenant-b", "for": ["site", "mail"]},
        SHOWN: {"to": "tenant-c", "for": ["site", "mail"]},
    }}))
    .unwrap();
    l.origins.get_mut(SHOWN).unwrap().forward_to = Some(format!("mail@{GATED}"));
    let var = |n: &str| (n == "FORWARD_TO").then(|| "owner@example.org".to_owned());

    let c = copies(
        &l,
        Some(format!("mail@{GATED}")),
        &[SHOWN.into()],
        &var,
        NOW,
    );
    assert_eq!(c.len(), 2, "{c:?}");
    match &c[0] {
        Copy::HandOver { lease, to } => {
            assert_eq!(lease.host, GATED);
            assert_eq!(to, &format!("mail@{GATED}"));
            assert_eq!(
                lease.url,
                "https://tenant-b.example-sub.workers.dev/_pigeon/mail"
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(c[1], Copy::Forward("owner@example.org".into()));

    // An address outside is forwarded, alone.
    assert_eq!(
        copies(&l, Some("a@example.org".into()), &[], &var, NOW),
        [Copy::Forward("a@example.org".into())]
    );
    // None: nothing.
    assert!(copies(&l, None, &[], &var, NOW).is_empty());
    // Back to a lease already reached: it ends there.
    l.origins.get_mut(GATED).unwrap().forward_to = Some(format!("mail@{SHOWN}"));
    let c = copies(
        &l,
        Some(format!("mail@{GATED}")),
        &[SHOWN.into()],
        &var,
        NOW,
    );
    assert_eq!(c.len(), 1, "{c:?}");
}

#[test]
fn a_lender_with_its_gate_elsewhere_answers_there_and_refuses_names_never_given() {
    let l = leases();
    let paths = gate::Paths::new("/_pigeon/door/").unwrap();
    let at = |host: &str, method: &str, path: &str, cookie: &str| {
        answer_at(&paths, &l, host, method, path, cookie, "", NOW)
    };
    for host in [GATED, SHOWN, "never-given.example.test"] {
        for path in [
            "/_pigeon/door/",
            "/_pigeon/door/gate.js",
            "/_pigeon/door/gate.css",
        ] {
            assert_eq!(at(host, "GET", path, ""), Answer::Gate, "{host}{path}");
        }
        // The default path is nothing there.
        assert_ne!(at(host, "GET", gate::PATH, ""), Answer::Gate, "{host}");
    }
    // A name never given: the decoy's endpoints at the lender's path, refused elsewhere.
    let unknown = "never-given.example.test";
    assert_eq!(
        at(unknown, "POST", "/_pigeon/door/challenge", ""),
        Answer::Challenge
    );
    assert_eq!(
        at(unknown, "POST", "/_pigeon/door/verify", ""),
        Answer::NotSignedIn
    );
    assert_eq!(at(unknown, "POST", gate::CHALLENGE, ""), Answer::Refused);
    assert_eq!(at(unknown, "GET", "/", &session()), Answer::Refused);
    // A gate lease: its endpoints at the lender's path forwarded, the rest refused without a
    // session, as under `refuse`, whatever the lender's own hosts do.
    let p = proxy(at(GATED, "POST", "/_pigeon/door/verify?next=/a", ""));
    assert!(p.gated && p.endpoint);
    assert_eq!(p.path, "/_pigeon/door/verify?next=/a");
    assert_eq!(at(GATED, "GET", "/a", ""), Answer::Refused);
    assert!(!proxy(at(GATED, "GET", "/a", &session())).endpoint);
    // The default prefix answers exactly as `answer_for`.
    for (host, method, path) in [
        (GATED, "POST", gate::CHALLENGE),
        (unknown, "POST", gate::VERIFY),
        (SHOWN, "GET", gate::PATH),
        (GATED, "GET", "/"),
    ] {
        assert_eq!(
            answer_at(&gate::Paths::default(), &l, host, method, path, "", "", NOW),
            answer_for(&l, host, method, path, "", "", NOW),
            "{host}{path}"
        );
    }
}
