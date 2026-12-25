//! A person's app (docs/apps.md): its sign-in, what it reads, the cards it answers, and
//! everything it does not reach.

use std::collections::BTreeSet;

use pigeon_identity_oauth::server::{ACCESS_TTL_MS, CODE_TTL_MS, REFRESH_TTL_MS, challenge_of};
use pigeon_identity_oauth::urls::{encode, field, parse_query};
use pigeon_web_console::contract::{Answer, Cards, Drawn, Manifest, PanelRead};
use pigeon_web_console::host::apps::{
    API, APP_REVOKE, ASSOCIATION, AUTHORIZE, CALLBACK, OAUTH, REGISTER, REVOKE, SETTINGS_APPS,
    TOKEN,
};

use super::super::contract::RECORD_PANEL;
use super::super::oauth::{
    self, ACCESS, CLIENTS, CODES, CONSENT_TTL_MS, CONSENTS, MAX_CLIENTS, MAX_PENDING, PENDING,
    PENDING_TTL_MS, REFRESH, associates,
};
use super::writes::{Owner, import_config, job, kept, propose, start};
use super::*;
use crate::store::update;

const VERIFIER: &str = "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz";
const REDIRECT: &str = "https://rough-pear.example.test/_pigeon/oauth/callback";

const APP: &str = r#"
[capabilities."apps.publish"]
pin = "^0.1"
placement = "inline"

[capabilities."apps.publish".options]
bundle_id = "test.example.app"
team_id = "0000000000"
sign_in = true
"#;

/// The console of a space whose app signs in.
fn app_config() -> Config {
    let mut cfg = import_config();
    cfg.record_text.push_str(APP);
    cfg
}

/// A request's own randomness, each a different one.
fn at_ms(now_ms: i64) -> Env {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut entropy = [9; 32];
    entropy[..4].copy_from_slice(&n.to_be_bytes());
    Env { now_ms, entropy }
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

type Tested<'a> = Console<'a, Memory, Api>;

fn call(console: &Tested<'_>, who: &Who, req: &Req<'_>, now_ms: i64) -> Option<Reply> {
    block(console.route(who, req, &at_ms(now_ms)))
}

/// The owner's session as the gate makes it.
pub(super) fn signed_in(console: &Tested<'_>) -> auth::SessionRecord {
    let cookie = block(console.new_session(&at_ms(NOW), OWNER, "cred-a")).unwrap();
    let cookie = cookie.split(';').next().unwrap().to_owned();
    let req = Req {
        cookie: Some(&cookie),
        ..get("/")
    };
    match block(console.who(&req, NOW)) {
        Who::Owner(s) => s,
        other => panic!("{other:?}"),
    }
}

fn register(console: &Tested<'_>, redirect: &str, now_ms: i64) -> (u16, Value) {
    let body =
        serde_json::to_vec(&json!({"client_name": "Home", "redirect_uris": [redirect]})).unwrap();
    json_of(call(
        console,
        &Who::Nobody,
        &proposer_post(REGISTER, &body),
        now_ms,
    ))
}

fn authorize_path(client: &str) -> String {
    format!(
        "{AUTHORIZE}?response_type=code&client_id={client}&redirect_uri={}&code_challenge={}\
         &code_challenge_method=S256&state=st%201",
        encode(REDIRECT),
        challenge_of(VERIFIER)
    )
}

/// The consent page's ticket for `client`.
fn ask(console: &Tested<'_>, s: &auth::SessionRecord, client: &str, now_ms: i64) -> String {
    let path = authorize_path(client);
    let r = call(console, &Who::Owner(s.clone()), &get(&path), now_ms).unwrap();
    let body = r.body();
    assert_eq!(r.status(), 200, "{body}");
    let from = body.find("name=\"ticket\" value=\"").expect("a ticket") + 21;
    body[from..].split('"').next().unwrap().to_owned()
}

fn answer(
    console: &Tested<'_>,
    s: &auth::SessionRecord,
    ticket: &str,
    word: &str,
    now_ms: i64,
) -> Reply {
    let body = format!("ticket={ticket}&answer={word}");
    let req = post(console.cfg, AUTHORIZE, body.as_bytes());
    call(console, &Who::Owner(s.clone()), &req, now_ms).unwrap()
}

/// Where a reply goes, as the fields of its query.
fn went(r: &Reply) -> Vec<(String, String)> {
    assert_eq!(r.status(), 302, "{}", r.body());
    let to = r
        .headers()
        .into_iter()
        .find(|(k, _)| k == "location")
        .unwrap()
        .1;
    let (at, query) = to.split_once('?').unwrap();
    assert_eq!(at, REDIRECT);
    parse_query(query)
}

fn token(console: &Tested<'_>, form: &str, now_ms: i64) -> (u16, Value) {
    let req = proposer_post(TOKEN, form.as_bytes());
    json_of(call(console, &Who::Nobody, &req, now_ms))
}

fn code_form(code: &str, client: &str, verifier: &str) -> String {
    format!(
        "grant_type=authorization_code&code={code}&client_id={client}&redirect_uri={}\
         &code_verifier={verifier}",
        encode(REDIRECT)
    )
}

fn refresh_form(client: &str, refresh: &str) -> String {
    format!("grant_type=refresh_token&refresh_token={refresh}&client_id={client}")
}

pub(super) struct SignedIn {
    pub client: String,
    pub access: String,
    pub refresh: String,
}

/// The whole sign-in: registered, allowed by the owner, the code exchanged.
pub(super) fn sign_in(console: &Tested<'_>, s: &auth::SessionRecord) -> SignedIn {
    let (status, r) = register(console, REDIRECT, NOW);
    assert_eq!(status, 201, "{r}");
    let client = r["client_id"].as_str().unwrap().to_owned();
    let ticket = ask(console, s, &client, NOW);
    let to = went(&answer(console, s, &ticket, "allow", NOW));
    assert_eq!(field(&to, "state"), Some("st 1"));
    let code = field(&to, "code").unwrap();
    let (status, t) = token(console, &code_form(code, &client, VERIFIER), NOW);
    assert_eq!(status, 200, "{t}");
    SignedIn {
        client,
        access: t["access_token"].as_str().unwrap().into(),
        refresh: t["refresh_token"].as_str().unwrap().into(),
    }
}

fn who_of(console: &Tested<'_>, access: &str, now_ms: i64) -> Who {
    let bearer = format!("Bearer {access}");
    let req = Req {
        authorization: Some(&bearer),
        ..get("/")
    };
    block(console.who(&req, now_ms))
}

fn stores() -> (Memory, Memory, Memory, Api) {
    let site = Memory::default();
    *site.now_ms.borrow_mut() = NOW;
    (site, Memory::default(), Memory::default(), Api::default())
}

#[test]
fn the_owner_signs_an_app_in_and_its_tokens_are_kept_by_hash() {
    let cfg = app_config();
    let (site, mail, audit, api) = stores();
    let mut console = Console::new(&cfg, &site, &mail, &api);
    console.audit = Some(&audit);
    let s = signed_in(&console);
    let app = sign_in(&console, &s);
    let me = Who::App {
        person: OWNER.into(),
        client: app.client.clone(),
    };
    assert_eq!(who_of(&console, &app.access, NOW), me);
    // Neither the refresh token nor a word like a token is one; nor is it after its hour.
    assert_eq!(who_of(&console, &app.refresh, NOW), Who::Nobody);
    assert_eq!(who_of(&console, "pgn_at_x", NOW), Who::Nobody);
    assert_eq!(
        who_of(&console, &app.access, NOW + ACCESS_TTL_MS),
        Who::Nobody
    );
    // Beside the owner's cookie it is still only the app, or nobody.
    let cookie = block(console.new_session(&at_ms(NOW), OWNER, "cred-a")).unwrap();
    for (bearer, is) in [(app.access.as_str(), me), ("pgn_at_x", Who::Nobody)] {
        let bearer = format!("Bearer {bearer}");
        let req = Req {
            cookie: cookie.split(';').next(),
            authorization: Some(&bearer),
            ..get("/")
        };
        assert_eq!(block(console.who(&req, NOW)), is);
    }
    let kept = all_text(&site) + &all_text(&audit);
    assert!(!kept.contains(&app.access) && !kept.contains(&app.refresh));
    assert!(!kept.contains("pgn_code_"));
    assert!(site.keys(PENDING).is_empty() && site.keys(CODES).is_empty());
    assert!(site.keys(CONSENTS).is_empty());
    assert!(all_text(&audit).contains("let the app Home sign in"));
}

#[test]
fn a_refresh_token_is_used_once_and_twice_ends_the_client() {
    let cfg = app_config();
    let (site, mail, audit, api) = stores();
    let mut console = Console::new(&cfg, &site, &mail, &api);
    console.audit = Some(&audit);
    let s = signed_in(&console);
    let app = sign_in(&console, &s);
    let later = NOW + 1000;
    let (status, t) = token(&console, &refresh_form(&app.client, &app.refresh), later);
    assert_eq!(status, 200, "{t}");
    let second = t["access_token"].as_str().unwrap().to_owned();
    assert_ne!(second, app.access);
    assert_eq!(who_of(&console, &app.access, later), Who::Nobody);
    assert_ne!(who_of(&console, &second, later), Who::Nobody);
    assert_eq!(site.keys(ACCESS).len(), 1);

    // Another client's id does not refresh it, nor one that is no id.
    for id in ["0".repeat(24).as_str(), "../clients/x", ""] {
        let new = t["refresh_token"].as_str().unwrap();
        let (status, r) = token(&console, &refresh_form(id, new), later);
        assert_eq!((status, r["error"].as_str()), (400, Some("invalid_grant")));
    }
    // The spent one again: whoever holds it, the client ends whole.
    let (status, r) = token(&console, &refresh_form(&app.client, &app.refresh), later);
    assert_eq!((status, r["error"].as_str()), (400, Some("invalid_grant")));
    assert_eq!(who_of(&console, &second, later), Who::Nobody);
    let form = refresh_form(&app.client, t["refresh_token"].as_str().unwrap());
    assert_eq!(token(&console, &form, later).0, 400);
    for prefix in [CLIENTS, ACCESS, REFRESH] {
        assert!(site.keys(prefix).is_empty(), "{prefix}");
    }
    assert!(all_text(&audit).contains("used twice"));

    // One not used in 30 days is no good.
    let app = sign_in(&console, &s);
    let form = refresh_form(&app.client, &app.refresh);
    assert_eq!(token(&console, &form, NOW + REFRESH_TTL_MS).0, 400);
}

#[test]
fn a_code_is_one_use_and_bound_to_its_client_verifier_and_time() {
    let cfg = app_config();
    let (site, mail, _, api) = stores();
    let console = Console::new(&cfg, &site, &mail, &api);
    let s = signed_in(&console);
    let code = |console: &Tested<'_>| {
        let client = register(console, REDIRECT, NOW).1["client_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let ticket = ask(console, &s, &client, NOW);
        let to = went(&answer(console, &s, &ticket, "allow", NOW));
        (client, field(&to, "code").unwrap().to_owned())
    };
    let (client, c) = code(&console);
    let good = code_form(&c, &client, VERIFIER);
    assert_eq!(token(&console, &good, NOW).0, 200);
    assert_eq!(token(&console, &good, NOW).0, 400);
    // A wrong verifier spends the code too.
    let (client, c) = code(&console);
    let wrong = VERIFIER.replace('a', "b");
    assert_eq!(token(&console, &code_form(&c, &client, &wrong), NOW).0, 400);
    assert_eq!(
        token(&console, &code_form(&c, &client, VERIFIER), NOW).0,
        400
    );
    let (client, c) = code(&console);
    let form = code_form(&c, &client, VERIFIER);
    assert_eq!(token(&console, &form, NOW + CODE_TTL_MS).0, 400);
    let (_, c) = code(&console);
    assert_eq!(
        token(&console, &code_form(&c, &client, VERIFIER), NOW).0,
        400
    );
    // No other grant.
    let (status, r) = token(
        &console,
        "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Atoken-exchange",
        NOW,
    );
    assert_eq!(
        (status, r["error"].as_str()),
        (400, Some("unsupported_grant_type"))
    );
    assert_eq!(token(&console, "grant_type=password", NOW).0, 400);
}

#[test]
fn registering_is_bounded_and_takes_this_consoles_callback_alone() {
    let cfg = app_config();
    let (site, mail, _, api) = stores();
    let console = Console::new(&cfg, &site, &mail, &api);
    for other in [
        "https://example.test/_pigeon/oauth/callback",
        "https://rough-pear.example.test/",
        "https://rough-pear.example.test/_pigeon/oauth/callback?x=1",
        "http://127.0.0.1/_pigeon/oauth/callback",
        "home://callback",
    ] {
        let (status, r) = register(&console, other, NOW);
        assert_eq!(
            (status, r["error"].as_str()),
            (400, Some("invalid_redirect_uri")),
            "{other}"
        );
    }
    let two = json!({"redirect_uris": [REDIRECT, REDIRECT]}).to_string();
    let big = json!({"redirect_uris": [REDIRECT], "client_name": "x".repeat(5000)}).to_string();
    for (body, status) in [(two.as_str(), 400), ("{", 400), ("[]", 400), (&big, 413)] {
        let r = call(
            &console,
            &Who::Nobody,
            &proposer_post(REGISTER, body.as_bytes()),
            NOW,
        );
        assert_eq!(r.unwrap().status(), status, "{body:.20}");
    }
    assert!(site.keys(PENDING).is_empty());
    for _ in 0..MAX_PENDING {
        assert_eq!(register(&console, REDIRECT, NOW).0, 201);
    }
    assert_eq!(register(&console, REDIRECT, NOW).0, 429);
    assert_eq!(site.keys(PENDING).len(), MAX_PENDING);
    // Those nobody allowed go after their time, which is when one may register again.
    let later = NOW + PENDING_TTL_MS;
    *site.now_ms.borrow_mut() = later;
    let (status, r) = register(&console, REDIRECT, later);
    assert_eq!(status, 201);
    assert_eq!(site.keys(PENDING).len(), 1);
    // And one past its time is not allowed, kept or not.
    let s = signed_in(&console);
    let path = authorize_path(r["client_id"].as_str().unwrap());
    let r = call(
        &console,
        &Who::Owner(s),
        &get(&path),
        later + PENDING_TTL_MS,
    );
    assert_eq!(r.unwrap().status(), 400);
}

#[test]
fn allowing_takes_the_owner_their_session_and_one_click() {
    let cfg = app_config();
    let (site, mail, _, api) = stores();
    let console = Console::new(&cfg, &site, &mail, &api);
    let s = signed_in(&console);
    let client = register(&console, REDIRECT, NOW).1["client_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = authorize_path(&client);

    // Nobody is sent to sign in, and back here after.
    let r = call(&console, &Who::Nobody, &get(&path), NOW).unwrap();
    let to = r
        .headers()
        .into_iter()
        .find(|(k, _)| k == "location")
        .unwrap()
        .1;
    assert!(to.starts_with("/_pigeon/gate/?next="), "{to}");
    assert_eq!(gate::next_param(&to).as_deref(), Some(path.as_str()));
    // A proposer key, or an app, is not the owner.
    for who in [
        Who::Proposer { id: "cli".into() },
        Who::App {
            person: OWNER.into(),
            client: client.clone(),
        },
    ] {
        assert_eq!(call(&console, &who, &get(&path), NOW), None);
    }
    // A request that does not check is said on a page and never redirected.
    for bad in [
        path.replace(&client, &"0".repeat(24)),
        path.replace(&client, "..%2F..%2Fconsole%2Fread-at"),
        path.replace("example.test", "example.org"),
        path.replace("S256", "plain"),
        path.replace("response_type=code", "response_type=token"),
        AUTHORIZE.to_owned(),
    ] {
        let r = call(&console, &Who::Owner(s.clone()), &get(&bad), NOW).unwrap();
        assert_eq!(r.status(), 400, "{bad}");
        assert!(!r.headers().iter().any(|(k, _)| k == "location"));
    }

    // The page: nothing inline, a form to its own origin.
    let page = call(&console, &Who::Owner(s.clone()), &get(&path), NOW).unwrap();
    let html = page.body();
    assert!(!html.contains("<script") && !html.contains("style="));
    assert!(html.contains("test.example.app") && html.contains("Home"));
    assert!(page.headers().iter().any(|(k, v)| {
        k == "content-security-policy"
            && v.contains("default-src 'none'")
            && v.contains("form-action 'self'")
    }));

    // Its ticket: from this origin, this session, in time, once.
    let ticket = ask(&console, &s, &client, NOW);
    let body = format!("ticket={ticket}&answer=allow");
    let foreign = Req {
        origin: Some("https://example.org"),
        ..post(&cfg, AUTHORIZE, body.as_bytes())
    };
    let none = proposer_post(AUTHORIZE, body.as_bytes());
    for req in [&foreign, &none] {
        let r = call(&console, &Who::Owner(s.clone()), req, NOW).unwrap();
        assert_eq!(r.status(), 403);
    }
    let from_here = post(&cfg, AUTHORIZE, body.as_bytes());
    assert_eq!(call(&console, &Who::Nobody, &from_here, NOW), None);
    let other = signed_in(&console);
    assert_ne!(other.id_hash, s.id_hash);
    assert_eq!(
        answer(&console, &other, &ticket, "allow", NOW).status(),
        400
    );
    assert_eq!(answer(&console, &s, &ticket, "allow", NOW).status(), 400);
    let ticket = ask(&console, &s, &client, NOW);
    let late = NOW + CONSENT_TTL_MS;
    assert_eq!(answer(&console, &s, &ticket, "allow", late).status(), 400);
    assert!(site.keys(CLIENTS).is_empty() && site.keys(CODES).is_empty());

    // Cancel is told to the app, and allows nothing.
    let ticket = ask(&console, &s, &client, NOW);
    let to = went(&answer(&console, &s, &ticket, "cancel", NOW));
    assert_eq!(field(&to, "error"), Some("access_denied"));
    assert_eq!(field(&to, "code"), None);
    assert!(site.keys(CLIENTS).is_empty());

    // As many as the space keeps, and no more until one is revoked.
    for _ in 0..MAX_CLIENTS {
        sign_in(&console, &s);
    }
    let ticket = ask(&console, &s, &client, NOW);
    assert_eq!(answer(&console, &s, &ticket, "allow", NOW).status(), 409);
    assert_eq!(site.keys(CLIENTS).len(), MAX_CLIENTS);
}

#[test]
fn an_app_is_ended_from_settings_and_by_itself() {
    let cfg = app_config();
    let (site, mail, audit, api) = stores();
    let mut console = Console::new(&cfg, &site, &mail, &api);
    console.audit = Some(&audit);
    let s = signed_in(&console);
    let app = sign_in(&console, &s);
    let owner = Who::Owner(s.clone());
    let (status, r) = json_of(call(&console, &owner, &get(SETTINGS_APPS), NOW));
    assert_eq!((status, &r["count"]), (200, &json!(1)));
    let html = r["html"].as_str().unwrap();
    assert!(html.contains(&format!("data-app-revoke=\"{}\"", app.client)));

    let body = json!({"id": app.client}).to_string();
    let from_elsewhere = proposer_post(APP_REVOKE, body.as_bytes());
    assert_eq!(
        call(&console, &owner, &from_elsewhere, NOW)
            .unwrap()
            .status(),
        403
    );
    let revoke = post(&cfg, APP_REVOKE, body.as_bytes());
    assert_eq!(call(&console, &owner, &revoke, NOW).unwrap().status(), 200);
    assert_eq!(who_of(&console, &app.access, NOW), Who::Nobody);
    assert_eq!(
        token(&console, &refresh_form(&app.client, &app.refresh), NOW).0,
        400
    );
    assert_eq!(call(&console, &owner, &revoke, NOW).unwrap().status(), 404);
    let sneaky = post(&cfg, APP_REVOKE, br#"{"id":"../../console/read-at"}"#);
    assert_eq!(call(&console, &owner, &sneaky, NOW).unwrap().status(), 404);
    for prefix in [CLIENTS, ACCESS, REFRESH] {
        assert!(site.keys(prefix).is_empty(), "{prefix}");
    }
    assert!(all_text(&audit).contains("revoked in Settings"));

    // Signing out: with either token; a wrong one is answered the same.
    for refresh in [false, true] {
        let app = sign_in(&console, &s);
        let mine = if refresh { &app.refresh } else { &app.access };
        for (t, left) in [("pgn_at_x", 1), ("", 1), (mine.as_str(), 0)] {
            let form = format!("token={t}&client_id={}", app.client);
            let r = call(
                &console,
                &Who::Nobody,
                &proposer_post(REVOKE, form.as_bytes()),
                NOW,
            );
            assert_eq!(json_of(r), (200, json!({})));
            assert_eq!(site.keys(CLIENTS).len(), left);
        }
    }
}

fn told<T: serde::de::DeserializeOwned>(r: Option<Reply>) -> T {
    let (status, body) = json_of(r);
    assert_eq!(status, 200, "{body}");
    match serde_json::from_value(body).expect("the contract's shape") {
        Answer::Ok(v) => v,
        Answer::Problems(p) => panic!("{p:?}"),
    }
}

fn codes_of(r: Option<Reply>) -> (u16, Vec<String>) {
    let (status, body) = json_of(r);
    match serde_json::from_value::<Answer<Value>>(body).expect("the contract's shape") {
        Answer::Problems(p) => (status, p.into_iter().map(|p| p.code).collect()),
        Answer::Ok(v) => panic!("{v}"),
    }
}

fn api(call: &str) -> String {
    format!("{API}{call}")
}

#[test]
fn an_app_reads_the_panels_this_console_can_answer() {
    let mut cfg = app_config();
    // With no domain to receive on, its addresses have no answer: that panel is not listed.
    {
        let (site, mail, _, http) = stores();
        let console = Console::new(&cfg, &site, &mail, &http);
        let owner = Who::Owner(owner_session());
        let (_, m) = json_of(call(&console, &owner, &get(&api("manifest")), NOW));
        let m = m.to_string();
        assert!(m.contains("email.receive/receiving") && !m.contains("receive/addresses"));
    }
    cfg.record
        .capabilities
        .get_mut("email.receive")
        .unwrap()
        .options
        .insert("domain".into(), json!("example.test"));
    let (site, mail, _, http) = stores();
    let console = Console::new(&cfg, &site, &mail, &http);
    let s = signed_in(&console);
    let app = sign_in(&console, &s);
    let me = who_of(&console, &app.access, NOW);
    assert_eq!(propose(&console, start(&job("run-1"))).0, 200);

    let m: Manifest = told(call(&console, &me, &get(&api("manifest")), NOW));
    assert_eq!(
        (m.contract, m.space.id.as_str(), m.waiting),
        (1, "rough-pear", 1)
    );
    assert_eq!(m.spaces.len(), 1);
    let ids: Vec<&str> = m
        .areas
        .iter()
        .flat_map(|a| a.panels.iter().map(|p| p.id.as_str()))
        .collect();
    assert_eq!(
        ids,
        [
            "spaces/the-record",
            "spaces.catalogue/capabilities",
            "spaces.catalogue/offered-here",
            "web.routes/routes",
            "email.receive/receiving",
            "email.receive/addresses",
        ]
    );
    // Every one listed is read, and says no problem.
    for id in &ids {
        let body = json!({"space": "rough-pear", "panel": id}).to_string();
        let path = api("read");
        let p: PanelRead = told(call(
            &console,
            &me,
            &proposer_post(&path, body.as_bytes()),
            NOW,
        ));
        assert_eq!((p.panel.as_str(), p.at_ms), (*id, NOW));
        assert!(!p.blocks.is_empty());
        assert!(
            !p.blocks.iter().any(|b| matches!(b, Drawn::Problems(_))),
            "{id}: {:?}",
            p.blocks
        );
    }
    let digest = pigeon_spaces::digest(&cfg.record).unwrap().to_string();
    let body = json!({"space": "rough-pear", "panel": RECORD_PANEL}).to_string();
    let path = api("read");
    let read = proposer_post(&path, body.as_bytes());
    let p: PanelRead = told(call(&console, &me, &read, NOW));
    let Drawn::Stat(stat) = &p.blocks[1] else {
        panic!("{:?}", p.blocks);
    };
    assert_eq!(
        (stat.value.text.as_str(), stat.value.code),
        (digest.as_str(), true)
    );

    // The owner's page gets the same, from its own origin; and Settings draws the panel.
    let owner = Who::Owner(s);
    assert_eq!(call(&console, &owner, &read, NOW).unwrap().status(), 403);
    let from_page = post(&cfg, &path, body.as_bytes());
    assert_eq!(
        told::<PanelRead>(call(&console, &owner, &from_page, NOW)),
        p
    );
    let (_, view) = json_of(call(
        &console,
        &owner,
        &get(super::host::SETTINGS_SPACE),
        NOW,
    ));
    assert!(
        view["html"]
            .as_str()
            .unwrap()
            .contains(&format!("<code>{digest}</code>"))
    );

    // Another space, a panel that is not there, and a tool in place of a panel.
    for (space, panel) in [
        ("home-b", RECORD_PANEL),
        ("rough-pear", "spaces/nope"),
        ("rough-pear", "spaces.digest"),
        ("rough-pear", "spaces.federation/reach"),
    ] {
        let body = json!({"space": space, "panel": panel}).to_string();
        let r = call(&console, &me, &proposer_post(&path, body.as_bytes()), NOW);
        assert_eq!(codes_of(r), (404, vec!["web.console.read".to_owned()]));
    }
    let widened = br#"{"space":"rough-pear","panel":"spaces/the-record","args":{}}"#;
    let r = call(&console, &me, &proposer_post(&path, widened), NOW);
    assert_eq!(codes_of(r).0, 400);
}

#[test]
fn an_app_approves_a_card_with_a_passkey_made_for_it() {
    let cfg = app_config();
    let (site, mail, audit, http) = stores();
    let mut console = Console::new(&cfg, &site, &mail, &http);
    console.audit = Some(&audit);
    let owner = Owner::enrol(&site);
    let s = signed_in(&console);
    let app = sign_in(&console, &s);
    let me = who_of(&console, &app.access, NOW);
    let second = sign_in(&console, &s);
    let other = who_of(&console, &second.access, NOW);
    let id_of = |run: &str| {
        let (status, r) = propose(&console, start(&job(run)));
        assert_eq!(status, 200, "{r}");
        r["id"].as_str().unwrap().to_owned()
    };
    let (one, two) = (id_of("run-1"), id_of("run-2"));
    let cards: Cards = told(call(&console, &me, &get(&api("approvals")), NOW));
    assert_eq!(cards.cards.len(), 2);
    let card = cards.cards.iter().find(|c| c.id == one).unwrap();
    assert_eq!(
        (card.status.as_str(), card.title.as_str()),
        ("waiting", "buckets.hydrate.start")
    );
    assert!(!card.lines.is_empty());

    let send = |who: &Who, what: &str, body: &Value| {
        let (path, body) = (api(what), body.to_string());
        call(&console, who, &proposer_post(&path, body.as_bytes()), NOW)
    };
    let begin = |who: &Who, id: &str| {
        let (status, r) = json_of(send(who, "approvals/begin", &json!({"id": id})));
        assert_eq!(status, 200, "{r}");
        r["ok"].clone()
    };
    let asked = begin(&me, &one);
    assert_eq!(asked["digest"], json!(card.digest));
    assert_eq!(asked["rp_id"], "rough-pear.example.test");
    assert_eq!(asked["allow"], json!(["cred-a"]));
    let finish = |who: &Who, id: &str, assertion: &Value| {
        send(
            who,
            "approvals/finish",
            &json!({"id": id, "assertion": assertion}),
        )
    };
    let refused = |r: Option<Reply>| {
        assert_eq!(codes_of(r), (403, vec!["web.console.approval".to_owned()]));
    };
    // Made for the first card, it does not approve the second; and it is spent by trying.
    let signed = owner.answer(&asked, 1);
    refused(finish(&me, &two, &signed));
    refused(finish(&me, &one, &signed));
    // Made for this app, it is no other app's, and not the page's.
    refused(finish(&other, &one, &owner.answer(&begin(&me, &one), 2)));
    let assertion = owner.answer(&begin(&me, &one), 3);
    let body = json!({"id": one, "assertion": assertion}).to_string();
    let r = call(
        &console,
        &Who::Owner(s.clone()),
        &post(&cfg, "/_pigeon/console/approve/finish", body.as_bytes()),
        NOW,
    );
    assert_eq!(r.unwrap().status(), 403);
    // Nor is the page's an app's.
    let body = json!({"id": one}).to_string();
    let (_, page) = json_of(call(
        &console,
        &Who::Owner(s.clone()),
        &post(&cfg, "/_pigeon/console/approve/begin", body.as_bytes()),
        NOW,
    ));
    refused(finish(&me, &one, &owner.answer(&page, 4)));
    // One whose challenge was never made, and none at all.
    let made_up = json!({"challenge": "AAAA"});
    refused(finish(&me, &one, &owner.answer(&made_up, 5)));
    assert_eq!(
        codes_of(send(&me, "approvals/finish", &json!({"id": one}))).0,
        400
    );
    // The proposal changed after it was shown: the passkey signed what it was.
    let asked = begin(&me, &two);
    let before = kept(&site, &two).write.unwrap().digest;
    let elses = kept(&site, &one).write.unwrap().digest;
    let set = |d: &pigeon_kit::change::Digest| {
        block(update(&site, &at::proposal(&two), |p: &mut Proposal| {
            p.write.as_mut().unwrap().digest = d.clone();
            Ok(true)
        }))
        .unwrap();
    };
    set(&elses);
    refused(finish(&me, &two, &owner.answer(&asked, 6)));
    set(&before);
    assert_eq!(kept(&site, &one).status, Status::Pending);
    assert_eq!(kept(&site, &two).status, Status::Pending);
    assert!(console.take_queued().is_empty());

    let r = finish(&me, &one, &owner.answer(&begin(&me, &one), 7));
    assert_eq!(json_of(r), (200, json!({"ok": {"status": "approved"}})));
    let p = kept(&site, &one);
    assert_eq!(p.status, Status::Approved);
    let a = p.approval.unwrap();
    assert_eq!(
        (a.person.as_str(), a.credential.as_str()),
        (OWNER, "cred-a")
    );
    assert_eq!(console.take_queued(), std::slice::from_ref(&one));
    let said = all_text(&audit);
    assert!(said.contains(&format!("(from the app, client {})", app.client)));
    let again = json_of(send(&me, "approvals/begin", &json!({"id": one}))).0;
    assert_eq!(again, 409);

    // Refusing narrows: the app's sign-in is enough.
    let r = send(&me, "approvals/reject", &json!({"id": two}));
    assert_eq!(json_of(r), (200, json!({"ok": {"status": "rejected"}})));
    assert_eq!(kept(&site, &two).status, Status::Rejected);
    assert_eq!(
        json_of(send(&me, "approvals/begin", &json!({"id": "../x"}))).0,
        404
    );
}

/// Every path of the Worker and its console, as their sources name them.
fn every_path() -> BTreeSet<String> {
    fn read(dir: &std::path::Path, out: &mut BTreeSet<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                read(&path, out);
            } else if path.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                for (i, _) in text.match_indices("\"/") {
                    let s: String = text[i + 1..]
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || "/_-.".contains(*c))
                        .collect();
                    if s.starts_with("/_pigeon/") || s.starts_with("/console") {
                        out.insert(s);
                    }
                }
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut out = BTreeSet::from(["/".to_owned()]);
    for dir in [
        "worker/src",
        "transport/src",
        "../capabilities/web/console/src",
        "../capabilities/web/routes/src",
    ] {
        read(&root.join(dir), &mut out);
    }
    out
}

/// No other platform is asked.
struct NoWeb;

impl crate::federation::Web for NoWeb {
    async fn post_json(
        &self,
        url: &str,
        _: Option<&str>,
        _: &Value,
    ) -> Result<(u16, Value), String> {
        panic!("asked {url}");
    }
}

#[test]
fn an_app_reaches_no_route_but_the_contract() {
    let cfg = app_config();
    let (site, mail, _, http) = stores();
    let console = Console::new(&cfg, &site, &mail, &http);
    let s = signed_in(&console);
    let app = sign_in(&console, &s);
    let me = who_of(&console, &app.access, NOW);
    let paths = every_path();
    for known in [
        "/_pigeon/console/proposals",
        "/_pigeon/console/plan",
        "/_pigeon/console/approve/begin",
        "/_pigeon/console/passkeys/begin",
        "/_pigeon/console/proposers",
        "/_pigeon/console/secrets/begin",
        "/_pigeon/console/view/apps",
        "/_pigeon/console/approve-all/begin",
        "/_pigeon/stage/missing",
        APP_REVOKE,
        pigeon_runtime_transport::console::WRITE_PATH,
    ] {
        assert!(paths.contains(known), "{known} is not walked");
    }
    let before = site.keys("");
    let bearer = format!("Bearer {}", app.access);
    let mut walked = 0;
    for path in &paths {
        if path.starts_with(API) || path.starts_with(OAUTH) {
            continue;
        }
        for method in ["GET", "POST", "PUT", "DELETE"] {
            for path in [path.clone(), format!("{path}0123456789ab")] {
                let req = Req {
                    method,
                    path: &path,
                    cookie: None,
                    authorization: Some(&bearer),
                    origin: Some(cfg.origin()),
                    body: b"{}",
                };
                let e = at_ms(NOW);
                let hosts = ["www.example.test".to_owned()];
                let said = block(async {
                    [
                        console.site_ticket(&me, &req, &e, &hosts).await,
                        console.remote_decision(&me, &req, &NoWeb, &e).await,
                        console.approve_all(&me, &req, &NoWeb, &e).await,
                        console.remote_secret(&me, &req, &NoWeb, &e).await,
                        console.remote_run(&me, &req, &NoWeb, &e).await,
                        console.route(&me, &req, &e).await,
                    ]
                });
                assert!(
                    said.iter().all(Option::is_none),
                    "{method} {path}: {said:?}"
                );
                // Nor is it let past as a proposer key or a session.
                walked += 1;
            }
        }
    }
    assert!(walked > 500, "{walked}");
    assert_eq!(site.keys(""), before, "nothing was kept");
    assert_eq!(block(console.proposer_of(&app.access, NOW)), None);
    // In the contract, a call that is not one is not found.
    for (method, path) in [
        ("GET", api("nope")),
        ("GET", api("read")),
        ("POST", api("manifest")),
        ("POST", api("")),
        ("DELETE", api("devices")),
    ] {
        let req = Req {
            method,
            ..get(&path)
        };
        assert_eq!(codes_of(call(&console, &me, &req, NOW)).0, 404, "{path}");
    }
}

/// The gate's promise: where no app signs in, none of this is there to be told from a path
/// that never was.
#[test]
fn without_sign_in_nothing_of_it_is_there() {
    let paths = [
        ("GET", api("manifest")),
        ("POST", api("read")),
        ("POST", api("approvals/begin")),
        ("POST", REGISTER.to_owned()),
        ("GET", AUTHORIZE.to_owned()),
        ("POST", AUTHORIZE.to_owned()),
        ("POST", TOKEN.to_owned()),
        ("POST", REVOKE.to_owned()),
        ("GET", CALLBACK.to_owned()),
        ("GET", format!("{OAUTH}nope")),
        ("GET", ASSOCIATION.to_owned()),
    ];
    let on = app_config();
    let mut off = app_config();
    off.record_text = off
        .record_text
        .replace("sign_in = true", "sign_in = false\npush = true");
    let mut headless = app_config();
    headless.page = None;
    let (site, mail, _, http) = stores();
    // An app signed in while it was on holds nothing once it is off.
    let access = {
        let console = Console::new(&on, &site, &mail, &http);
        let s = signed_in(&console);
        sign_in(&console, &s).access
    };
    let s = owner_session();
    for cfg in [&config(), &off, &headless] {
        let console = Console::new(cfg, &site, &mail, &http);
        assert_eq!(who_of(&console, &access, NOW), Who::Nobody);
        for (method, path) in &paths {
            let req = Req {
                method,
                ..get(path)
            };
            assert_eq!(call(&console, &Who::Nobody, &req, NOW), None, "{path}");
            assert!(!associates(cfg, method, path));
            if !path.starts_with(API) {
                let r = call(&console, &Who::Owner(s.clone()), &req, NOW);
                // A page's POST with no origin is refused as such, whatever the path.
                assert!(
                    r.is_none() || (*method == "POST" && r.unwrap().status() == 403),
                    "{path}"
                );
            }
        }
    }
    // Where it does, nobody is told so by the contract, and only the callback, the file and
    // the sign-in's own paths answer.
    let console = Console::new(&on, &site, &mail, &http);
    for path in [api("manifest"), api("nope")] {
        let r = call(&console, &Who::Nobody, &get(&path), NOW);
        assert_eq!(codes_of(r), (401, vec!["web.console.sign_in".to_owned()]));
    }
    let nope = format!("{OAUTH}nope");
    assert_eq!(call(&console, &Who::Nobody, &get(&nope), NOW), None);
    let r = call(&console, &Who::Nobody, &get(ASSOCIATION), NOW).unwrap();
    let v: Value = serde_json::from_str(&r.body()).unwrap();
    assert_eq!(
        v["webcredentials"]["apps"],
        json!(["0000000000.test.example.app"])
    );
    assert!(associates(&on, "GET", ASSOCIATION));
    assert!(!associates(&on, "POST", ASSOCIATION));
    assert!(!associates(&on, "GET", "/.well-known/other"));
    let back = format!("{CALLBACK}?code=pgn_code_x&state=1");
    let r = call(&console, &Who::Nobody, &get(&back), NOW).unwrap();
    assert_eq!(r.status(), 200);
    assert!(!r.body().contains("pgn_code_x"));
    // A headless console serves none of it, though the record asks.
    assert!(oauth::signs_in(&headless).is_none());
}

#[test]
fn every_linked_schema_reads_and_binds() {
    // The panels of a space with nothing but itself: its own, never one of mail.
    let mut cfg = app_config();
    cfg.record.capabilities.remove("email.receive");
    let (site, mail, _, http) = stores();
    let console = Console::new(&cfg, &site, &mail, &http);
    let m: Manifest = told(call(
        &console,
        &Who::Owner(owner_session()),
        &get(&api("manifest")),
        NOW,
    ));
    let areas: Vec<&str> = m.areas.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(areas, ["spaces", "web"]);
}
