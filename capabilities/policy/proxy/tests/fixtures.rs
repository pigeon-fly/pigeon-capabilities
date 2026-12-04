//! The tool fixtures, and the allowlist checked as a whole.
#![allow(clippy::unwrap_used)]

use pigeon_policy_proxy::Proxy;
use pigeon_policy_proxy::access::{self, Audit, Outcome};
use pigeon_policy_proxy::cf::{self, ALLOWED, Scope};
use pigeon_policy_proxy::git::{self, UploadRequest};

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Proxy, "fixtures/tools");
}

#[test]
fn every_allowed_call_is_one_method_and_path_and_needs_permissions() {
    for (i, a) in ALLOWED.iter().enumerate() {
        assert!(!a.permissions.is_empty(), "{} {}", a.method, a.path);
        assert!(a.path.starts_with("/accounts/{account}/"));
        for b in &ALLOWED[i + 1..] {
            assert!(
                !(a.method == b.method && a.path == b.path),
                "{} {}",
                a.method,
                a.path
            );
        }
    }
}

#[test]
fn the_target_script_is_read_from_the_path() {
    let account = "0".repeat(31) + "1";
    let p = format!(
        "{}/accounts/{account}/workers/scripts/example-core/settings",
        cf::PREFIX
    );
    assert_eq!(cf::target_script(&p), Some("example-core"));
    assert_eq!(cf::target_script("/cf/client/v4/accounts/x/queues"), None);
    let scope = Scope {
        account: &account,
        script: "example-core",
        queues: &[],
        namespaces: &[],
    };
    assert!(cf::allowed("GET", &p, None, &scope).is_ok());
}

#[test]
fn a_job_fetches_only_its_own_commit() {
    let mine = "1".repeat(40);
    let ok = |w: &str| w == mine;
    let want = |w: &str| UploadRequest {
        command: Some("fetch".into()),
        wants: vec![w.into()],
    };
    assert!(git::job_fetch_allowed(&want(&mine), ok).is_ok());
    assert!(git::job_fetch_allowed(&want(&"2".repeat(40)), ok).is_err());
    let ls = UploadRequest {
        command: Some("ls-refs".into()),
        wants: vec![],
    };
    assert!(git::job_fetch_allowed(&ls, ok).is_ok());
    let other = UploadRequest {
        command: Some("object-info".into()),
        wants: vec![],
    };
    assert!(git::job_fetch_allowed(&other, ok).is_err());
}

#[test]
fn the_audit_line_drops_the_query() {
    let line = access::audit_line(&Audit {
        route: "cf".into(),
        token: Some("t1".into()),
        method: "GET".into(),
        path: "/cf/client/v4/accounts/x/queues?name=secret".into(),
        outcome: Outcome::Refused,
        status: Some(403),
        why: None,
    });
    assert!(!line.contains("secret"));
    assert!(line.contains("\"outcome\":\"refused\""));
}

#[test]
fn the_grant_answers_only_a_held_deploy_grant() {
    assert_eq!(cf::grant_answer("POST", true, true).0, 405);
    assert_eq!(cf::grant_answer("GET", false, true).0, 403);
    assert_eq!(cf::grant_answer("GET", true, false).0, 403);
    assert_eq!(cf::grant_answer("GET", true, true).0, 200);
}
