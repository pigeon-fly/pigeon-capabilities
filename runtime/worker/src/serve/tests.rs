//! Every "never given" answer is one answer: the lender's for a name it never gave, an expired
//! lease, a `gate` lease without a session (or with a credential of the wrong shape), a
//! headless console's paths on a lender's own name, a borrower's request without a session,
//! and a refused federation call; for `GET` and `HEAD` alike. Each case is taken through the
//! decision the Worker makes and the fixed page it sends for it ([`lender_page`],
//! [`borrower_page`], [`own_name`]), and every page must be the same bytes. The Worker sends a
//! page with an empty body as no body for either method (`runtime::page`), so the same page is
//! the same response.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use pigeon_cloud_cloudflare::machine::executor::space_binding;
use pigeon_spaces_names::lend::{self as names, Answer, KEY_BODY_LEN, Leases};
use pigeon_web_routes::gate;
use serde_json::json;

use super::*;
use crate::space::Served;

const NOW: i64 = 1_796_000_000_000;
const LEASED: &str = "rough-pear.example.test";
const EXPIRED: &str = "blue-night.example.test";
const UNKNOWN: &str = "never-given.example.test";
const METHODS: [&str; 2] = ["GET", "HEAD"];

/// A lender's lease table: a `gate` lease with the console, and one that ended.
fn leases() -> Leases {
    serde_json::from_value(json!({
        "table": {"rows": {
            LEASED: {"to": "tenant-a", "for": ["site", "console"]},
            EXPIRED: {"to": "tenant-b", "for": ["site"], "until": "2020-01-01"},
        }},
        "origins": {
            LEASED: {"origin": "https://tenant-a.example-sub.workers.dev"},
            EXPIRED: {"origin": "https://tenant-b.example-sub.workers.dev"},
        },
    }))
    .unwrap()
}

/// The borrower of `rough-pear.example.test`, with no zone of its own, its console on.
const BORROWER: &str = r#"
id = "rough-pear"
title = "rough-pear"
account = { kind = "home" }
worker = "rough-pear"

[[borrow]]
name = "rough-pear.example.test"
from = "home-a"
"#;

const BORROWER_SETTINGS: &str = r#"
runtime = "0.4.0"
account = "00000000000000000000000000000001"
compatibility_date = "2026-11-01"
console = true

[buckets]
public = "rough-pear-public-site"
gated = "rough-pear-gated-site"
data = "rough-pear-data"
audit = "rough-pear-data-audit"

[audit]

[lender]
space = "home-a"
name = "rough-pear.example.test"
for = ["site", "console"]
key = ""
"#;

fn session_cookie() -> String {
    format!(
        "{}={}",
        gate::SESSION_COOKIE,
        "s".repeat(gate::SESSION_ID_LEN)
    )
}

fn proposer_key() -> String {
    format!("Bearer pgp_{}", "k".repeat(KEY_BODY_LEN))
}

/// What the lender sends for `method` on `host` at `path` with these headers, when it answers
/// itself; panics when it would forward.
fn lender_sends(host: &str, method: &str, path: &str, cookie: &str, auth: &str) -> gate::Page {
    let a = names::answer_for(&leases(), host, method, path, cookie, auth, NOW);
    assert!(
        a.waits() || a == Answer::Gate,
        "{method} {host}{path} [{cookie}|{auth}]: {a:?}"
    );
    lender_page(&a, method, path)
        .unwrap_or_else(|| panic!("{method} {host}{path}: not a fixed page: {a:?}"))
}

#[test]
fn every_refusal_is_the_same_empty_404_for_get_and_head() {
    let mut sent: Vec<(String, gate::Page)> = Vec::new();
    let forged_cookie = format!("{}=forged", gate::SESSION_COOKIE);
    let session = session_cookie();
    let key = proposer_key();

    // The lender, for names under its zone.
    for method in METHODS {
        let cases: Vec<(&str, &str, &str, &str)> = vec![
            // Unknown, never given: any path, any credential.
            (UNKNOWN, "/", "", ""),
            (UNKNOWN, "/console/", "", ""),
            (UNKNOWN, "/a/b?c=d", "", ""),
            (UNKNOWN, "/_pigeon/console/status", "", &key),
            (UNKNOWN, "/", &session, ""),
            (UNKNOWN, "/_pigeon/gate", "", ""),
            // Expired: as never given, even with a session.
            (EXPIRED, "/", &session, ""),
            (EXPIRED, "/console/", "", ""),
            // A gate lease without a session.
            (LEASED, "/", "", ""),
            (LEASED, "/console/", "", ""),
            (LEASED, "/_pigeon/console/status", "", ""),
            (LEASED, "/_pigeon/federation/token", "", ""),
            // With a credential of the wrong shape: not forwarded, refused where it arrives.
            (LEASED, "/", &forged_cookie, ""),
            (LEASED, "/console/", "", "Bearer forged"),
            (LEASED, "/", "", "Basic dXNlcjpwYXNz"),
        ];
        for (host, path, cookie, auth) in cases {
            let p = lender_sends(host, method, path, cookie, auth);
            sent.push((format!("lender {method} {host}{path}"), p));
        }
    }
    // A refused federation call to a name never given, and other methods.
    for method in ["POST", "PUT", "OPTIONS", "DELETE"] {
        for (host, path) in [
            (UNKNOWN, "/_pigeon/federation/token"),
            (UNKNOWN, "/_pigeon/federation/call"),
            (LEASED, "/a"),
        ] {
            let p = lender_sends(host, method, path, "", "");
            sent.push((format!("lender {method} {host}{path}"), p));
        }
    }

    // The lender's own name, its console headless: everything but federation's and a
    // proposer's paths; the console answering none of the rest is refused the same.
    for method in METHODS {
        for path in [
            "/console",
            "/console/",
            "/_pigeon/console/approve/begin",
            "/_pigeon/x",
        ] {
            assert_eq!(own_name(method, path, true), OwnName::Refused, "{path}");
            sent.push((format!("own name {method} {path}"), refused()));
        }
        assert_eq!(
            own_name(method, "/_pigeon/console/status", true),
            OwnName::Console
        );
        assert_eq!(own_name(method, "/console/", false), OwnName::Console);
    }

    // The borrower, without a session (a headless console never has one).
    let s = Served::read(&space_binding(BORROWER, BORROWER_SETTINGS), None).expect("served");
    assert!(s.behind_lender(LEASED));
    for method in METHODS {
        for path in [
            "/",
            "/console/",
            "/_pigeon/console/status",
            "/_pigeon/federation/token",
            "/_pigeon/gate",
            "/missing?x=1",
        ] {
            let d = decide_lent(&s.routes, LEASED, method, path, false);
            assert_eq!(d, Decision::Refused, "{method} {path}");
            let p = borrower_page(&d, method, path).expect("a fixed page");
            sent.push((format!("borrower {method} {path}"), p));
        }
    }
    // Its unsigned or badly signed requests, and a refused federation call.
    sent.push(("borrower unsigned".into(), not_found()));
    sent.push(("federation refused".into(), refused()));

    let one = gate::refused_page();
    assert_eq!(one.status, 404);
    assert!(one.body.is_empty());
    for (case, p) in &sent {
        assert_eq!(p, &one, "{case}");
    }
    assert!(sent.len() > 60, "{}", sent.len());
}

#[test]
fn the_sign_in_page_is_the_same_at_its_one_path_on_every_name() {
    let session = session_cookie();
    let s = Served::read(&space_binding(BORROWER, BORROWER_SETTINGS), None).expect("served");
    for method in METHODS {
        for (path, want) in [
            (gate::PATH, gate::page()),
            ("/_pigeon/gate/?from=bookmark", gate::page()),
            (gate::JS, gate::script()),
            (gate::CSS, gate::style()),
        ] {
            for host in [LEASED, EXPIRED, UNKNOWN] {
                for cookie in ["", session.as_str()] {
                    assert_eq!(lender_sends(host, method, path, cookie, ""), want);
                }
            }
            for headless in [true, false] {
                assert_eq!(
                    own_name(method, path, headless),
                    OwnName::Page(want.clone())
                );
            }
            for signed_in in [false, true] {
                let d = decide_lent(&s.routes, LEASED, method, path, signed_in);
                assert_eq!(d, Decision::Gate);
                assert_eq!(borrower_page(&d, method, path), Some(want.clone()));
            }
        }
    }
}

#[test]
fn only_a_session_or_key_of_the_right_shape_is_forwarded() {
    let l = leases();
    for (cookie, auth) in [
        (session_cookie(), String::new()),
        (String::new(), proposer_key()),
    ] {
        for method in METHODS {
            let a = names::answer_for(&l, LEASED, method, "/console/", &cookie, &auth, NOW);
            assert!(matches!(a, Answer::Proxy(_)), "{a:?}");
        }
        // Signed in, the borrower lets the path through to the console or the site.
        let s = Served::read(&space_binding(BORROWER, BORROWER_SETTINGS), None).expect("served");
        assert_ne!(
            decide_lent(&s.routes, LEASED, "GET", "/console/", true),
            Decision::Refused
        );
    }
    // The lender's idea of a proposer key is the console's.
    assert_eq!(
        names::KEY_PREFIXES,
        pigeon_runtime_transport::console::PROPOSER_PREFIXES
    );
}
