//! The handoff end to end against a bucket in memory: a ticket issued on the console with the
//! owner's session, taken once on the site host, bound to that host and its minute; the site
//! session it begins, for that host only, audited; sign-out.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use pigeon_kit::Env;
use pigeon_spaces_host::Space;
use pigeon_web_routes::handoff;
use serde_json::json;

use super::*;
use crate::console::{Config, Console, Req, Who};
use crate::store::memory::Memory;

const NOW: i64 = 1_796_378_400_000;
const SITE: &str = "example.test";
const CONSOLE: &str = "example.test";

const RECORD: &str = r#"
id = "home-a"
title = "Home A"
account = { kind = "home" }
worker = "home-a"
worker_override = true

[capabilities.site]
pin = "^0.2"
placement = "inline"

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
"#;

const SETTINGS: &str = r#"
runtime = "0.14.0"
account = "00000000000000000000000000000001"
compatibility_date = "2026-11-01"
console = true

[buckets]
site = "home-a-site"
data = "home-a-data"
audit = "home-a-data-audit"

[audit]
"#;

fn config() -> Config {
    let space = Space::load(RECORD, SETTINGS, &crate::space::offer(), &|_| None).expect("space");
    Config::new(&space, RECORD, SETTINGS, None, CONSOLE).expect("config")
}

fn env(at: i64, seed: u8) -> Env {
    Env {
        now_ms: at,
        entropy: [seed; 32],
    }
}

fn owner() -> Who {
    Who::Owner(
        serde_json::from_value(json!({
            "person": "owner", "credential": "cred-a", "created_ms": NOW,
            "expires_ms": NOW + 3_600_000, "id_hash": "s1",
        }))
        .unwrap(),
    )
}

fn get(path: &str) -> Req<'_> {
    Req {
        method: "GET",
        path,
        cookie: None,
        authorization: None,
        origin: None,
        body: b"",
    }
}

fn hosts() -> Vec<String> {
    vec![SITE.to_owned()]
}

/// No API here: the handoff reads and writes only the buckets.
struct NoApi;

impl pigeon_runtime_transport::Http for NoApi {
    async fn send(
        &self,
        _: &pigeon_cloud_cloudflare::Request,
        _: &str,
    ) -> Result<pigeon_cloud_cloudflare::Response, String> {
        Err("no API here".into())
    }
}

struct Kit {
    cfg: Config,
    state: Memory,
    audit: Memory,
}

impl Kit {
    fn new() -> Kit {
        Kit {
            cfg: config(),
            state: Memory::default(),
            audit: Memory::default(),
        }
    }

    fn console(&self, mint: Option<&str>) -> Console<'_, Memory, NoApi> {
        Console {
            audit: Some(&self.audit),
            mint_key: mint.map(str::to_owned),
            ..Console::new(&self.cfg, &self.state, &self.state, &NoApi)
        }
    }
}

/// The ticket's way back: the location the console answers, as the site host's path.
fn back_path(r: &Reply) -> String {
    let Reply::Redirect { location } = r else {
        panic!("not a redirect: {r:?}");
    };
    location
        .strip_prefix(&format!("https://{SITE}"))
        .expect("to the site host")
        .to_owned()
}

#[test]
fn the_owner_gets_a_ticket_taken_once_for_a_site_session_on_that_host() {
    let k = Kit::new();
    let c = k.console(Some("mint-secret"));
    let path = handoff::ticket_path(SITE, "/notes/?a=1");
    let r = pollster::block_on(c.site_ticket(&owner(), &get(&path), &env(NOW, 1), &hosts()))
        .expect("answered");
    let back = back_path(&r);
    assert!(back.starts_with(handoff::SESSION), "{back}");
    assert_eq!(k.state.keys(TICKETS).len(), 1);

    // Taken on the site host: a session for that host, its cookie, the next path, audited.
    let done = pollster::block_on(c.site_session(&back, SITE, &env(NOW + 1_000, 2)));
    let Handoff::Session { set_cookie, next } = done else {
        panic!("no session: {done:?}");
    };
    assert_eq!(next, "/notes/?a=1");
    assert!(set_cookie.starts_with(handoff::SESSION_COOKIE));
    assert!(set_cookie.contains("SameSite=Lax") && set_cookie.contains("HttpOnly"));
    assert!(k.state.keys(TICKETS).is_empty(), "the ticket is taken");
    let cookie = set_cookie.split(';').next().unwrap().to_owned();
    let s = pollster::block_on(c.site_session_of(Some(&cookie), SITE, NOW + 2_000)).expect("live");
    assert_eq!((s.person.as_str(), s.host.as_str()), ("owner", SITE));
    assert_eq!(s.expires_ms, NOW + 1_000 + handoff::SESSION_TTL_MS);
    // For that host only, and only while it lasts.
    assert!(
        pollster::block_on(c.site_session_of(Some(&cookie), "other.example.test", NOW)).is_none()
    );
    assert!(pollster::block_on(c.site_session_of(Some(&cookie), SITE, s.expires_ms)).is_none());
    // One audit record: who, the host, until when.
    let records = k.audit.keys("");
    assert_eq!(records.len(), 1, "{records:?}");
    let rec: pigeon_approvals_audit::Record =
        serde_json::from_slice(&k.audit.objects.borrow()[&records[0]].0).unwrap();
    assert_eq!(rec.actor, "owner");
    assert_eq!(rec.subjects, [format!("site-session:{SITE}")]);
    assert!(
        rec.line.contains(SITE) && rec.line.contains("until"),
        "{}",
        rec.line
    );

    // Used again: nothing.
    assert_eq!(
        pollster::block_on(c.site_session(&back, SITE, &env(NOW + 2_000, 3))),
        Handoff::Nothing
    );
    // Signed out: the cookie cleared and the session gone.
    let out = pollster::block_on(c.site_sign_out(Some(&cookie)));
    assert!(
        matches!(&out, Handoff::Session { set_cookie, .. } if set_cookie.contains("Max-Age=0"))
    );
    assert!(pollster::block_on(c.site_session_of(Some(&cookie), SITE, NOW + 3_000)).is_none());
}

#[test]
fn a_ticket_is_refused_late_elsewhere_or_forged() {
    let k = Kit::new();
    let c = k.console(Some("mint-secret"));
    let issue = |seed: u8| {
        let path = handoff::ticket_path(SITE, "/");
        back_path(
            &pollster::block_on(c.site_ticket(&owner(), &get(&path), &env(NOW, seed), &hosts()))
                .unwrap(),
        )
    };
    // Past its minute.
    let late = issue(1);
    assert_eq!(
        pollster::block_on(c.site_session(&late, SITE, &env(NOW + handoff::TICKET_TTL_MS, 9))),
        Handoff::Nothing
    );
    // On another host.
    let elsewhere = issue(2);
    assert_eq!(
        pollster::block_on(c.site_session(&elsewhere, "other.example.test", &env(NOW, 9))),
        Handoff::Nothing
    );
    // Signed with another key (another space's MINT_KEY).
    let other = k.console(Some("another-secret"));
    let theirs = issue(3);
    assert_eq!(
        pollster::block_on(other.site_session(&theirs, SITE, &env(NOW, 9))),
        Handoff::Nothing
    );
    // Without a ticket, or with nonsense.
    for p in [
        handoff::SESSION.to_owned(),
        format!("{}?ticket=x.y", handoff::SESSION),
    ] {
        assert_eq!(
            pollster::block_on(c.site_session(&p, SITE, &env(NOW, 9))),
            Handoff::Nothing
        );
    }
    // No MINT_KEY: none issued, none taken.
    let none = k.console(None);
    let r = pollster::block_on(none.site_ticket(
        &owner(),
        &get(&handoff::ticket_path(SITE, "/")),
        &env(NOW, 4),
        &hosts(),
    ))
    .unwrap();
    assert_eq!(r.status(), 503);
    assert_eq!(
        pollster::block_on(none.site_session(&issue(5), SITE, &env(NOW, 9))),
        Handoff::Nothing
    );
    assert!(k.audit.keys("").is_empty());
}

#[test]
fn only_the_owner_gets_a_ticket_and_only_for_the_space_s_site_hosts() {
    let k = Kit::new();
    let c = k.console(Some("mint-secret"));
    let path = handoff::ticket_path(SITE, "/");
    for who in [Who::Nobody, Who::Proposer { id: "p1".into() }] {
        assert!(
            pollster::block_on(c.site_ticket(&who, &get(&path), &env(NOW, 1), &hosts())).is_none()
        );
    }
    let other = handoff::ticket_path("elsewhere.test", "/");
    let r =
        pollster::block_on(c.site_ticket(&owner(), &get(&other), &env(NOW, 1), &hosts())).unwrap();
    assert_eq!(r.status(), 404);
    // Another path, or a POST: not the ticket's.
    assert!(
        pollster::block_on(c.site_ticket(
            &owner(),
            &get("/_pigeon/site/x"),
            &env(NOW, 1),
            &hosts()
        ))
        .is_none()
    );
    // A next that leaves the host goes to `/`.
    let away = format!("{}?host={SITE}&next=%2F%2Fevil.test", handoff::TICKET);
    let r =
        pollster::block_on(c.site_ticket(&owner(), &get(&away), &env(NOW, 1), &hosts())).unwrap();
    assert!(back_path(&r).ends_with("&next=/"), "{}", back_path(&r));
    assert!(k.state.keys(TICKETS).len() == 1);
}

#[test]
fn the_site_hosts_are_the_space_s_own_routed_ones_but_the_console_s() {
    let space = Space::load(RECORD, SETTINGS, &crate::space::offer(), &|_| None).unwrap();
    let routes = space.routes().unwrap();
    assert_eq!(crate::serve::site_hosts(&routes, &[]), [SITE]);
    // The console's name signs in with the gate's own session: no ticket for it.
    assert!(crate::serve::site_hosts(&routes, &[SITE.to_owned()]).is_empty());
}
