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
site = "rough-pear-site"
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
    lender_page(&a, method, path, &gate::Paths::default())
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
            assert_eq!(
                own_name(method, path, true, &gate::Paths::default()),
                OwnName::Refused,
                "{path}"
            );
            sent.push((format!("own name {method} {path}"), refused()));
        }
        assert_eq!(
            own_name(
                method,
                "/_pigeon/console/status",
                true,
                &gate::Paths::default()
            ),
            OwnName::Console
        );
        assert_eq!(
            own_name(method, "/console/", false, &gate::Paths::default()),
            OwnName::Console
        );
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
            let d = decide_lent(&s.routes, LEASED, method, path, false, &s.gate);
            assert_eq!(d, Decision::Refused, "{method} {path}");
            let p = borrower_page(&d, method, path, &s.gate.paths).expect("a fixed page");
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
                    own_name(method, path, headless, &gate::Paths::default()),
                    OwnName::Page(want.clone())
                );
            }
            for signed_in in [false, true] {
                let d = decide_lent(&s.routes, LEASED, method, path, signed_in, &s.gate);
                assert_eq!(d, Decision::Gate);
                assert_eq!(
                    borrower_page(&d, method, path, &s.gate.paths),
                    Some(want.clone())
                );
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
            decide_lent(&s.routes, LEASED, "GET", "/console/", true, &s.gate),
            Decision::Refused
        );
    }
    // The lender's idea of a proposer key is the console's.
    assert_eq!(
        names::KEY_PREFIXES,
        pigeon_runtime_transport::console::PROPOSER_PREFIXES
    );
}

/// A lender serving `example.test` from the site bucket, with notes under `/notes/` for its
/// members only, and its `[gate]` as `gate` says.
const SITE_LENDER: &str = r#"
id = "home-a"
title = "Home A"
account = { kind = "home" }
worker = "home-a"
worker_override = true

[[zone]]
name = "example.test"
primary = true
face = "site"

[[site]]
name = "main"
bucket = "home-a-site"
build = ".pigeon/site.toml"
template = "site@1"

[[route]]
hosts = ["example.test"]
path = "/"
site = "main"

[[access]]
hosts = ["example.test"]
path = "/notes/"
allow = ["members"]
"#;

fn site_lender(gate: &str) -> Served {
    let settings = format!(
        r#"
runtime = "0.4.0"
account = "00000000000000000000000000000001"
compatibility_date = "2026-11-01"

[buckets]
site = "home-a-site"
data = "home-a-data"
audit = "home-a-data-audit"

[audit]

{gate}
"#
    );
    Served::read(&space_binding(SITE_LENDER, &settings), None).expect("served")
}

const SIGNED_OUT: Visitor = Visitor {
    session: false,
    console_host: false,
};
const SIGNED_IN: Visitor = Visitor {
    session: true,
    console_host: false,
};

#[test]
fn a_private_object_is_never_read_without_a_session() {
    // Without a session: the public key alone.
    assert_eq!(site_keys("a/index.html", false), ["a/index.html"]);
    // With one: the private copy first, then the public.
    assert_eq!(
        site_keys("a/index.html", true),
        ["_private/a/index.html", "a/index.html"]
    );
    // The private tree and the runtime's own objects are never asked for by a path, whoever
    // asks.
    for session in [false, true] {
        for key in [
            "_private/a.html",
            "_private/",
            "_pigeon/ledger.json",
            "_pigeon/console/site-sessions/x.json",
            "",
        ] {
            assert!(site_keys(key, session).is_empty(), "{key} {session}");
        }
    }
    // Every key a site path decides on, without a session, is public.
    let s = site_lender("");
    for path in [
        "/",
        "/a",
        "/a/",
        "/_private/a.html",
        "/_private/",
        "/%5Fprivate/a.html",
        "/_pigeon/ledger.json",
        "/notes/../_private/a.html",
    ] {
        if let Decision::Object { key, .. } = decide(
            &s.routes,
            s.primary(),
            "GET",
            "example.test",
            path,
            &SIGNED_OUT,
            &s.gate,
        ) {
            for k in site_keys(&key, false) {
                assert!(!k.starts_with("_private/"), "{path}: {k}");
                assert!(!k.starts_with("_pigeon/"), "{path}: {k}");
            }
        }
    }
}

#[test]
fn under_refuse_a_signed_out_visitor_gets_the_404_page_with_a_link_and_nothing_private() {
    let s = site_lender("");
    assert_eq!(s.gate, GateRules::default());
    let link = "/_pigeon/site/sign-in?next=/notes/a";
    // An `[[access]]` path: the 404 page, before anything is read.
    assert_eq!(
        decide(
            &s.routes,
            s.primary(),
            "GET",
            "example.test",
            "/notes/a",
            &SIGNED_OUT,
            &s.gate
        ),
        Decision::NotFound {
            page: true,
            sign_in: Some(link.into())
        }
    );
    // A miss anywhere answers the same: whether a private page is there is not told.
    assert_eq!(
        on_miss(&s.gate, &SIGNED_OUT, "/notes/a"),
        Decision::NotFound {
            page: true,
            sign_in: Some(link.into())
        }
    );
    // A public path is read, the public key alone.
    assert!(matches!(
        decide(
            &s.routes,
            s.primary(),
            "GET",
            "example.test",
            "/a/",
            &SIGNED_OUT,
            &s.gate
        ),
        Decision::Object { .. }
    ));
    // Signed in, the private path is read, the private copy first.
    match decide(
        &s.routes,
        s.primary(),
        "GET",
        "example.test",
        "/notes/a",
        &SIGNED_IN,
        &s.gate,
    ) {
        Decision::Object { key, .. } => {
            assert!(
                site_keys(&key, true)[0].starts_with("_private/notes/"),
                "{key}"
            );
        }
        d => panic!("{d:?}"),
    }
    // A signed-in miss is the 404 page; its link still there (it does no harm).
    assert!(matches!(
        on_miss(&s.gate, &SIGNED_IN, "/x"),
        Decision::NotFound { page: true, .. }
    ));
    // `site_link = false`: no link.
    let s = site_lender("[gate]\nsite_link = false\n");
    assert_eq!(
        decide(
            &s.routes,
            s.primary(),
            "GET",
            "example.test",
            "/notes/a",
            &SIGNED_OUT,
            &s.gate
        ),
        Decision::NotFound {
            page: true,
            sign_in: None
        }
    );
}

#[test]
fn under_redirect_a_signed_out_visitor_is_sent_to_sign_in_and_back() {
    let s = site_lender("[gate]\nunsigned = \"redirect\"\n");
    assert!(s.gate.redirect);
    // Not a console's name: through the site's handoff.
    assert_eq!(
        decide(
            &s.routes,
            s.primary(),
            "GET",
            "example.test",
            "/notes/a?b=1",
            &SIGNED_OUT,
            &s.gate
        ),
        Decision::SignIn {
            location: "/_pigeon/site/sign-in?next=/notes/a%3Fb%3D1".into()
        }
    );
    assert_eq!(
        on_miss(&s.gate, &SIGNED_OUT, "/missing"),
        Decision::SignIn {
            location: "/_pigeon/site/sign-in?next=/missing".into()
        }
    );
    // A console's name: the gate's own page.
    let console = Visitor {
        session: false,
        console_host: true,
    };
    assert_eq!(
        on_miss(&s.gate, &console, "/notes/a"),
        Decision::SignIn {
            location: "/_pigeon/gate/?next=/notes/a".into()
        }
    );
    // No link on a 404 under redirect, and a signed-in miss is the plain 404 page.
    assert_eq!(s.gate.link(&SIGNED_OUT, "/x"), None);
    assert_eq!(
        on_miss(&s.gate, &SIGNED_IN, "/x"),
        Decision::NotFound {
            page: true,
            sign_in: None
        }
    );
    // A `next` that would leave the host is never carried.
    for bad in ["//evil.example.test/", "/\\evil.example.test", "/a b"] {
        assert_eq!(
            on_miss(&s.gate, &SIGNED_OUT, bad),
            Decision::SignIn {
                location: "/_pigeon/site/sign-in?next=/".into()
            },
            "{bad}"
        );
    }
}

#[test]
fn a_lent_name_without_a_session_is_refused_or_sent_to_its_gate() {
    let refuse = Served::read(&space_binding(BORROWER, BORROWER_SETTINGS), None).expect("served");
    let redirect_settings = format!("{BORROWER_SETTINGS}\n[gate]\nunsigned = \"redirect\"\n");
    let redirect =
        Served::read(&space_binding(BORROWER, &redirect_settings), None).expect("served");
    for method in METHODS {
        for path in ["/", "/a/", "/console/", "/_private/a.html"] {
            assert_eq!(
                decide_lent(&refuse.routes, LEASED, method, path, false, &refuse.gate),
                Decision::Refused,
                "{method} {path}"
            );
            let d = decide_lent(
                &redirect.routes,
                LEASED,
                method,
                path,
                false,
                &redirect.gate,
            );
            assert_eq!(
                d,
                Decision::SignIn {
                    location: format!("/_pigeon/gate/?next={path}")
                },
                "{method} {path}"
            );
            // A redirect is no fixed page: the Worker sends the 302 itself.
            assert_eq!(borrower_page(&d, method, path, &redirect.gate.paths), None);
        }
    }
    // Only a read is sent to sign in; anything else is the one refusal.
    for method in ["POST", "PUT", "DELETE"] {
        assert_eq!(
            decide_lent(
                &redirect.routes,
                LEASED,
                method,
                "/a/",
                false,
                &redirect.gate
            ),
            Decision::Refused,
            "{method}"
        );
    }
    // The sign-in page is the same in either mode.
    for s in [&refuse, &redirect] {
        assert_eq!(
            decide_lent(&s.routes, LEASED, "GET", "/_pigeon/gate/", false, &s.gate),
            Decision::Gate
        );
    }
}

#[test]
fn a_gate_elsewhere_answers_only_at_its_own_path() {
    // Its lender answers its gate there too: the pin says so.
    let settings = format!(
        "{}\n[gate]\npath = \"/_pigeon/door/\"\n",
        BORROWER_SETTINGS.replace("key = \"\"", "key = \"\"\ngate = \"/_pigeon/door/\"")
    );
    let s = Served::read(&space_binding(BORROWER, &settings), None).expect("served");
    assert_eq!(s.gate.paths.page(), "/_pigeon/door/");
    for method in METHODS {
        assert_eq!(
            decide_lent(&s.routes, LEASED, method, "/_pigeon/door/", false, &s.gate),
            Decision::Gate
        );
        assert_eq!(
            decide_lent(
                &s.routes,
                LEASED,
                method,
                "/_pigeon/door/gate.js",
                false,
                &s.gate
            ),
            Decision::Gate
        );
        // The default path is nothing here.
        assert_eq!(
            decide_lent(&s.routes, LEASED, method, "/_pigeon/gate/", false, &s.gate),
            Decision::Refused
        );
    }
    assert_eq!(
        decide_lent(
            &s.routes,
            LEASED,
            "POST",
            "/_pigeon/door/challenge",
            false,
            &s.gate
        ),
        Decision::Challenge
    );
    assert_eq!(
        decide_lent(
            &s.routes,
            LEASED,
            "POST",
            "/_pigeon/gate/challenge",
            false,
            &s.gate
        ),
        Decision::Refused
    );
    // Its page is the same bytes as at the default path.
    assert_eq!(
        s.gate.paths.page_for("GET", "/_pigeon/door/"),
        gate::Paths::default().page_for("GET", "/_pigeon/gate/")
    );
}
