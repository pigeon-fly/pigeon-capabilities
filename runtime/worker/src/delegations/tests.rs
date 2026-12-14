//! A zone lender (plan.md L4): a borrower with a zone of its own that lends names of it under a
//! registry, one of them its own id. Each kind of host answers as its own, through the
//! decisions the Worker makes (`Served::lent_host`, [`serving`], `LeaseTable::is_own`,
//! `lend::answer_for` and the fixed pages): the own lease is served here, another space's lease
//! is forwarded signed, and a name never given, or one whose delegation is gone, answers the one
//! refusal byte for byte.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use pigeon_cloud_cloudflare::machine::executor::space_binding;
use pigeon_spaces_names::delegation::{Delegation, Statements};
use pigeon_spaces_names::lend::{self as names, Answer, Lender, Pinned, Signed};
use pigeon_spaces_names::{Forwarding, MailForwarding};
use pigeon_web_routes::gate;

use super::*;
use crate::serve::{self, Decision};
use crate::space::Served;
use crate::store::memory::Memory;

const NOW: i64 = 1_796_000_000_000;
const OWN: &str = "rough-pear.example-b.test";
const LENT: &str = "soft-plum.example-b.test";
const UNKNOWN: &str = "never-given.example-b.test";
const ORIGIN: &str = "https://soft-plum.example-sub.workers.dev";
const COPY: &str = "copy@example.org";

fn registry() -> Lender {
    Lender::from_seed([7; 32])
}

fn lending() -> Lender {
    Lender::from_seed([8; 32])
}

/// rough-pear: borrows `rough-pear.example.test` from home-a, owns `example-b.test`, and lends
/// two names of it under home-a's registry: its own, and `soft-plum`'s.
pub(crate) fn zone_lender() -> (String, String) {
    let record = r#"
id = "rough-pear"
title = "rough-pear"
account = { kind = "home" }
worker = "rough-pear"

[capabilities.site]
pin = "^0.2"
placement = "inline"

[capabilities."email.receive"]
pin = "^0.1"
placement = "inline"

[capabilities."email.receive".options]
catch_all = true
forward_to = "owner@example.org"
forward_scope = "all"

[[borrow]]
name = "rough-pear.example.test"
from = "home-a"

[[zone]]
name = "example-b.test"
primary = true
face = "site"

[[site]]
name = "main"
bucket = "rough-pear-site"
bucket_override = true
build = ".pigeon/site.toml"
template = "site@1"

[[route]]
hosts = ["example-b.test"]
path = "/"
site = "main"

[[lend]]
name = "rough-pear"
zone = "example-b.test"
to = "rough-pear"
for = ["site", "mail"]
registry = "home-a"

[[lend]]
name = "soft-plum"
zone = "example-b.test"
to = "soft-plum"
for = ["site", "mail"]
registry = "home-a"
"#;
    let settings = format!(
        r#"
runtime = "0.12.1"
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
for = ["site", "mail"]
key = ""

[leases]
bucket = "rough-pear-data"
key = "_pigeon/leases.json"

[lend_key]
bucket = "rough-pear-data"
key = "_pigeon/lend-key.pub"

[registry]
space = "home-a"
key = "{}"

[lend."soft-plum.example-b.test"]
origin = "{ORIGIN}"
forward_to = "{COPY}"
"#,
        registry().public()
    );
    (record.to_owned(), settings)
}

fn served() -> Served {
    let (record, settings) = zone_lender();
    Served::read(&space_binding(&record, &settings), None).expect("served")
}

fn delegation(label: &str, uses: &[&str], iat_ms: u64) -> Delegation {
    Delegation {
        label: label.into(),
        to: label.into(),
        lender: "rough-pear".into(),
        zone: "example-b.test".into(),
        uses: uses.iter().map(|u| (*u).to_owned()).collect(),
        iat_ms,
    }
}

/// The registry's answer: both names delegated for the site and mail.
fn both(iat_ms: u64) -> Statements {
    Statements::sign(
        &registry(),
        &[
            delegation("rough-pear", &["mail", "site"], iat_ms),
            delegation("soft-plum", &["mail", "site"], iat_ms),
        ],
    )
}

/// The lease table the Worker answers from, with the statements `kept`.
fn table(s: &Served, kept: &Kept) -> Leases {
    let leases = s
        .space
        .leases(pigeon_spaces_host::LEASE_DAY)
        .expect("plans")
        .expect("a lease table");
    let key = &s.space.settings.registry.as_ref().unwrap().key;
    serving(&leases, s.id(), true, &kept.delegations(key))
}

fn fetched(statements: Statements) -> Kept {
    take(Kept::default(), Ok(statements), &registry().public(), NOW)
}

/// The fixed answer for `method` on `host` at `path`, as `runtime::lent` sends it; none for a
/// request forwarded.
fn fixed(t: &Leases, host: &str, method: &str, path: &str) -> Option<gate::Page> {
    match names::answer_for(t, host, method, path, "", "", NOW) {
        Answer::Proxy(_) => None,
        Answer::Challenge => Some(gate::json_page(&serde_json::json!("challenge"))),
        a => Some(serve::lender_page(&a, method, path, &gate::Paths::default()).unwrap()),
    }
}

#[test]
fn a_zone_lender_tells_its_own_lease_another_s_and_a_name_never_given_apart() {
    let s = served();
    assert!(s.borrower() && s.lends());
    // Its own zone's routes first: the apex is the site's.
    assert!(!s.lent_host("example-b.test"));
    for host in [OWN, LENT, UNKNOWN] {
        assert!(s.lent_host(host), "{host}");
        assert!(!s.behind_lender(host), "{host}");
    }
    // A borrower with a zone that lends nothing: its site's 404, as before.
    let (record, settings) = zone_lender();
    let quiet = Served::read(
        &space_binding(
            &record[..record.find("[[lend]]").unwrap()],
            &settings[..settings.find("[leases]").unwrap()],
        ),
        None,
    )
    .expect("served");
    assert!(!quiet.lends() && !quiet.lent_host(UNKNOWN));

    let t = table(&s, &fetched(both(1)));
    // The own lease: served here, with its own relying party and the page at `/`.
    assert!(t.table.is_own(OWN, NOW));
    assert_eq!(t.table.forward(OWN, "GET", "/", true, NOW), Forwarding::Own);
    assert!(!t.origins.contains_key(OWN), "never forwarded");
    let cfg = s.console.as_ref().expect("a console");
    assert_eq!(cfg.party(OWN).expect("a console name").id, OWN);
    assert_eq!(cfg.page.as_deref(), Some("/"));
    assert_eq!(serve::own_lease_page(cfg.page.as_deref(), None), Some("/"));
    assert_eq!(serve::own_lease_page(None, None), None);
    // As on a borrowed name: the sign-in page, and without a session the one refusal.
    for method in ["GET", "HEAD"] {
        assert_eq!(
            serve::decide_lent(&s.routes, OWN, method, gate::PATH, false, &s.gate),
            Decision::Gate
        );
        let d = serve::decide_lent(&s.routes, OWN, method, "/", false, &s.gate);
        assert_eq!(
            serve::borrower_page(&d, method, "/", &s.gate.paths),
            Some(serve::refused())
        );
    }
    // Signed in, `/` is the console's page; `/console/` goes there.
    use crate::console::{PageAnswer, page_answer};
    assert_eq!(page_answer("/", "/", true), Some(PageAnswer::Page));
    assert_eq!(
        page_answer("/", "/console/", true),
        Some(PageAnswer::Redirect)
    );

    // A name never given: the one refusal, as from a lender that lends nothing.
    let empty = Leases::default();
    for method in ["GET", "HEAD", "POST"] {
        for path in [
            "/",
            "/a?b=1",
            gate::PATH,
            "/_pigeon/gate/verify",
            "/_pigeon/mail",
        ] {
            assert_eq!(
                fixed(&t, UNKNOWN, method, path),
                fixed(&empty, UNKNOWN, method, path),
                "{method} {path}"
            );
        }
        assert_eq!(fixed(&t, UNKNOWN, method, "/"), Some(serve::refused()));
    }
}

#[test]
fn a_lease_to_another_space_is_forwarded_signed() {
    let s = served();
    let t = table(&s, &fetched(both(1)));
    let cookie = format!(
        "{}={}",
        gate::SESSION_COOKIE,
        "s".repeat(gate::SESSION_ID_LEN)
    );
    let Answer::Proxy(p) = names::answer_for(&t, LENT, "GET", "/a?b=1", &cookie, "", NOW) else {
        panic!("forwarded");
    };
    assert_eq!(p.url, format!("{ORIGIN}/a?b=1"));
    assert_eq!(p.host, LENT);
    // Signed as `runtime::lent` signs it, it verifies against the borrower's pin of this
    // lender, and against no other.
    let key = lending();
    let signed = Signed::new("GET", &p.host, &p.path, NOW, b"");
    let headers = key.headers(&signed);
    let header = |n: &str| headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    let pin = Pinned::new(LENT, &key.public());
    let v = names::verify(&pin, "GET", "/a?b=1", b"", &header, NOW).expect("verifies");
    assert_eq!(v.host, LENT);
    let other = Pinned::new(LENT, &registry().public());
    assert!(names::verify(&other, "GET", "/a?b=1", b"", &header, NOW).is_err());
}

#[test]
fn mail_to_another_space_s_lent_name_is_handed_over_and_copied() {
    let s = served();
    let t = table(&s, &fetched(both(1)));
    let to = "mail+news@soft-plum.example-b.test";
    assert!(s.takes_mail_to(to) && s.lent_recipient(to));
    let h = names::mail(&t, to, NOW).expect("handed over");
    assert_eq!(h.url, format!("{ORIGIN}{}", names::MAIL_PATH));
    assert_eq!(h.host, LENT);
    let v = |_: &str| None;
    let first = names::copy_to(h.forward_to.as_deref(), &v);
    assert_eq!(first.as_deref(), Some(COPY));
    let copies = names::copies(&t, first, std::slice::from_ref(&h.host), &v, NOW);
    assert_eq!(copies, vec![names::Copy::Forward(COPY.into())]);
    // The handover verifies at the borrower against this lender's key.
    let key = lending();
    let raw = b"Subject: hi\r\n\r\nhello";
    let signed = Signed::mail(&h.host, NOW, raw, "a@example.org", to);
    let headers = key.headers(&signed);
    let header = |n: &str| headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    let pin = Pinned::new(LENT, &key.public());
    let v = names::verify(&pin, "POST", names::MAIL_PATH, raw, &header, NOW).expect("verifies");
    assert_eq!(v.mail.expect("an envelope").to, to);
    // Another address there is refused as one never given; the own lease's mail is kept here.
    assert!(names::mail(&t, "other@soft-plum.example-b.test", NOW).is_none());
    assert!(matches!(
        t.table.forward_mail("mail@rough-pear.example-b.test", NOW),
        MailForwarding::Own { ref domain, .. } if domain == OWN
    ));
    assert!(names::mail(&t, "mail@rough-pear.example-b.test", NOW).is_none());
    // The apex's mail stays the space's own.
    assert!(!s.lent_recipient("hello@example-b.test"));
    assert!(s.lent_recipient("x@a.example-b.test"));
}

#[test]
fn a_withdrawn_delegation_answers_as_never_given_within_one_fetch() {
    let s = served();
    let key = registry().public();
    let first = fetched(both(1));
    let before = table(&s, &first);
    assert!(names::mail(&before, "mail@soft-plum.example-b.test", NOW).is_some());
    // The registry withdraws soft-plum's delegation and narrows its own lease to the site.
    let withdrawn = Statements::sign(
        &registry(),
        &[
            delegation("rough-pear", &["site"], 2),
            delegation("soft-plum", &[], 2),
        ],
    );
    let kept = take(first, Ok(withdrawn), &key, NOW + EVERY_MS);
    assert_eq!(kept.error, None);
    assert_eq!(kept.in_force(&key, "rough-pear"), 1);
    let t = table(&s, &kept);
    let empty = Leases::default();
    for method in ["GET", "HEAD", "POST"] {
        for path in [
            "/",
            gate::PATH,
            "/_pigeon/gate/challenge",
            "/_pigeon/gate/verify",
        ] {
            assert_eq!(
                fixed(&t, LENT, method, path),
                fixed(&empty, UNKNOWN, method, path),
                "{method} {path}"
            );
        }
    }
    assert!(names::mail(&t, "mail@soft-plum.example-b.test", NOW).is_none());
    assert_eq!(
        t.table.forward_mail("mail@soft-plum.example-b.test", NOW),
        MailForwarding::NotFound
    );
    // The own lease, narrowed past its row's mail, is no longer served either: its row asks
    // for more than the delegation gives.
    assert!(!t.table.is_own(OWN, NOW));
    assert_eq!(
        t.table.forward_mail("mail@rough-pear.example-b.test", NOW),
        MailForwarding::NotFound
    );
}

#[test]
fn statements_that_do_not_verify_keep_the_last_good_set() {
    let s = served();
    let key = registry().public();
    let good = fetched(both(1));
    // Tampered: a withdrawal whose bytes the registry did not sign.
    let mut tampered = both(2);
    tampered.statements[1].delegation.uses.clear();
    let kept = take(good.clone(), Ok(tampered), &key, NOW + 1);
    assert_eq!(kept.statements, good.statements);
    assert_eq!(kept.fetched_ms, Some(NOW));
    assert_eq!(kept.tried_ms, Some(NOW + 1));
    assert!(
        kept.error.as_deref().unwrap().contains("do not verify"),
        "{:?}",
        kept.error
    );
    let t = table(&s, &kept);
    assert!(names::mail(&t, "mail@soft-plum.example-b.test", NOW).is_some());
    // Signed by another key: alike.
    let forged = Statements::sign(&lending(), &[delegation("soft-plum", &[], 3)]);
    let kept = take(kept, Ok(forged), &key, NOW + 2);
    assert_eq!(kept.statements, good.statements);
    // A fetch that fails keeps it too.
    let kept = take(kept, Err("refused (404)".into()), &key, NOW + 3);
    assert_eq!(kept.statements, good.statements);
    assert_eq!(kept.error.as_deref(), Some("refused (404)"));
    assert!(!kept.due(NOW + 3) && kept.due(NOW + 3 + EVERY_MS));
}

#[test]
fn before_the_first_fetch_nothing_a_registry_names_is_served() {
    let s = served();
    let t = table(&s, &Kept::default());
    assert!(t.table.rows.is_empty());
    assert!(!t.table.is_own(OWN, NOW));
    assert_eq!(
        fixed(&t, LENT, "GET", "/"),
        fixed(&Leases::default(), UNKNOWN, "GET", "/")
    );
    assert!(Kept::default().due(NOW) && Kept::default().due_for_plan(NOW));
    // A space without `[registry]` answers from its table as it is.
    let leases = s
        .space
        .leases(pigeon_spaces_host::LEASE_DAY)
        .unwrap()
        .unwrap();
    assert_eq!(serving(&leases, s.id(), false, &[]), leases);
}

#[test]
fn the_statements_and_each_lease_s_last_message_are_kept() {
    pollster::block_on(async {
        let m = Memory::default();
        assert_eq!(read(&m).await.unwrap(), Kept::default());
        let kept = fetched(both(1));
        keep(&m, &kept).await.unwrap();
        assert_eq!(read(&m).await.unwrap(), kept);
        assert_eq!(m.keys("_pigeon/"), vec![KEY.to_owned()]);
        mail_seen(&m, "Soft-Plum.example-b.test.", NOW)
            .await
            .unwrap();
        let (seen, _) = get_json::<_, LeaseMail>(&m, &lease_mail_key(LENT))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(seen.last_ms, NOW);
        let st = status(&kept, &registry().public(), "rough-pear");
        assert_eq!(st["in_force"], 2);
        assert_eq!(st["fetched_ms"], NOW);
        assert!(st["error"].is_null());
    });
    assert!(plans("POST", "/_pigeon/console/proposals"));
    assert!(plans("post", crate::console::proposals::PLAN_PATH));
    assert!(!plans("GET", "/_pigeon/console/proposals"));
}

/// No API here: the status reads only the data bucket.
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

#[test]
fn the_status_shows_each_lease_s_last_message_and_the_delegations() {
    use crate::console::{Console, Reply, Req, STATUS, Who};

    pollster::block_on(async {
        let s = served();
        let cfg = s.console.as_ref().unwrap();
        let state = Memory::default();
        let console = Console::new(cfg, &state, &state, &NoApi);
        let env = pigeon_kit::Env {
            now_ms: NOW,
            entropy: [1; 32],
        };
        let req = Req {
            method: "GET",
            path: STATUS,
            cookie: None,
            authorization: None,
            origin: None,
            body: b"",
        };
        let who = Who::Proposer { id: "k1".into() };
        let status = |r: Option<Reply>| match r {
            Some(Reply::Json {
                status: 200, body, ..
            }) => body,
            other => panic!("the status: {other:?}"),
        };
        let st = status(console.route(&who, &req, &env).await);
        assert_eq!(st["delegations"]["fetched_ms"], serde_json::Value::Null);
        assert_eq!(st["delegations"]["in_force"], 0);
        assert_eq!(
            st["leases"],
            serde_json::json!([
                {"host": OWN, "to": "rough-pear", "for": ["site", "mail"], "last_mail_ms": null},
                {"host": LENT, "to": "soft-plum", "for": ["site", "mail"], "last_mail_ms": null},
            ])
        );
        keep(&state, &fetched(both(1))).await.unwrap();
        mail_seen(&state, LENT, NOW - 60_000).await.unwrap();
        let st = status(console.route(&who, &req, &env).await);
        assert_eq!(st["delegations"]["in_force"], 2);
        assert_eq!(st["delegations"]["fetched_ms"], NOW);
        assert_eq!(st["leases"][1]["last_mail_ms"], NOW - 60_000);
        assert!(st["leases"][0]["last_mail_ms"].is_null());
    });
}

/// A federation call to a name the space lends goes in-process (runtime 0.13.1): a Worker's
/// `fetch()` to its own route on its own zone does not reach it. Its own lease and another
/// space's are both lent hosts here (the caller tells the own lease apart); the apex, another
/// zone and anything but HTTPS are fetched.
#[test]
fn a_call_to_a_name_the_space_lends_is_answered_here() {
    let s = served();
    assert_eq!(
        s.lent_url(&format!("https://{LENT}/_pigeon/federation/call?x=1")),
        Some((LENT.to_owned(), "/_pigeon/federation/call?x=1".to_owned()))
    );
    assert_eq!(
        s.lent_url(&format!("https://{}/a", LENT.to_ascii_uppercase())),
        Some((LENT.to_owned(), "/a".to_owned()))
    );
    assert!(s.lent_url(&format!("https://{OWN}/")).is_some());
    assert!(s.lent_url(&format!("https://{UNKNOWN}/")).is_some());
    for other in [
        "https://example-b.test/_pigeon/federation/call".to_owned(),
        "https://rough-pear.example.test/_pigeon/federation/call".to_owned(),
        "https://pigeon.example-c.test/".to_owned(),
        format!("http://{LENT}/"),
        "not a url".to_owned(),
    ] {
        assert_eq!(s.lent_url(&other), None, "{other}");
    }
}

#[test]
fn a_lent_url_reads_its_path_as_the_worker_does() {
    let s = served();
    let at = |u: &str| s.lent_url(u).map(|(_, p)| p);
    assert_eq!(at(&format!("https://{LENT}")), Some("/".to_owned()));
    assert_eq!(at(&format!("https://{LENT}?a=b")), Some("/?a=b".to_owned()));
    assert_eq!(at(&format!("https://{LENT}/p#frag")), Some("/p".to_owned()));
    assert_eq!(at(&format!("https://{LENT}:8443/p")), None);
    assert_eq!(at(&format!("https://user@{LENT}/p")), None);
}
