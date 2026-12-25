//! Push (docs/apps.md): devices registered and forgotten, a card that begins to wait sent to
//! them once, and a token or a key never answered, logged or audited.

use std::cell::{Cell, RefCell};

use base64::Engine as _;
use pigeon_cloud_apns::waiting::Send;
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;

use super::super::push::{
    Answer, Apns, DEVICES, Device, MAX_DEVICES, PUSHED, TRIES, Unsent, Waiting, device_key,
    push_waiting, pushes,
};
use super::*;
use crate::apps::AppSettings;

const TOKEN_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TOKEN_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

const APP: &str = r#"
[capabilities."apps.publish"]
pin = "^0.1"
placement = "inline"

[capabilities."apps.publish".options]
bundle_id = "test.example.app"
team_id = "0000000000"
asc_issuer_id = "00000000-0000-0000-0000-000000000000"
asc_key_id = "KEY0000001"
asc_key = "${APPLE_ASC_KEY}"
buildkite_org = "example"
buildkite_pipeline = "ios-release"
buildkite_token = "${BUILDKITE_TOKEN}"
sign_in = true
push = true
apns_key_id = "KEY0000000"
apns_key = "${APPLE_APNS_KEY}"
"#;

/// The console of a space whose record as written selects its app; `app` its lines.
fn with_app(app: &str) -> Config {
    let mut cfg = config();
    cfg.record_text.push_str(app);
    // An app is run by the executor's alarm, which runtime 0.1 does not have.
    cfg.settings_text = cfg.settings_text.replace("0.1.0", "0.2.0");
    cfg
}

/// A `.p8` made for these tests from the bytes 7, 7, …: no key of anyone's.
fn p8() -> String {
    let key = p256::ecdsa::SigningKey::from_slice(&[7; 32]).unwrap();
    let mut der =
        hex::decode("308187020100301306072a8648ce3d020106082a8648ce3d030107046d306b0201010420")
            .unwrap();
    der.extend_from_slice(&[7; 32]);
    der.extend_from_slice(&[0xa1, 0x44, 0x03, 0x42, 0x00]);
    der.extend_from_slice(key.verifying_key().to_encoded_point(false).as_bytes());
    format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        base64::engine::general_purpose::STANDARD.encode(der)
    )
}

/// What the double answers a device token with; none answers nothing, ever.
type Said = Option<Result<(u16, &'static str), Unsent>>;

/// APNs in memory: each send's URL, payload and bearer, answered by its device token.
#[derive(Default)]
struct Fake {
    says: Vec<(&'static str, Said)>,
    sent: RefCell<Vec<(Send, String)>>,
    waited: Cell<usize>,
}

impl Fake {
    fn of(says: Vec<(&'static str, Said)>) -> Fake {
        Fake {
            says,
            ..Fake::default()
        }
    }

    fn sent_to(&self, token: &str) -> usize {
        let sent = self.sent.borrow();
        sent.iter().filter(|(s, _)| s.url.ends_with(token)).count()
    }
}

impl Apns for Fake {
    async fn send(&self, send: &Send, token: &str) -> Result<Answer, Unsent> {
        self.sent.borrow_mut().push((send.clone(), token.into()));
        let said = self
            .says
            .iter()
            .find(|(t, _)| send.url.ends_with(t))
            .map_or(Some(Ok((200, ""))), |(_, s)| *s);
        match said {
            Some(r) => r.map(|(status, body)| Answer {
                status,
                body: body.into(),
            }),
            None => std::future::pending().await,
        }
    }

    async fn pause(&self, _ms: u64) {
        self.waited.set(self.waited.get() + 1);
    }
}

fn register(console: &Console<'_, Memory, Api>, client: &str, body: &Value) -> (u16, Value) {
    let body = serde_json::to_vec(body).unwrap();
    let r = block(console.device_register(
        OWNER,
        client,
        &proposer_post("/_pigeon/app/v1/devices", &body),
        &env(),
    ));
    reply_of(r)
}

fn reply_of(r: Result<Reply, Reply>) -> (u16, Value) {
    match r.unwrap_or_else(|r| r) {
        Reply::Json { status, body, .. } => (status, body),
        other => panic!("not JSON: {other:?}"),
    }
}

fn device(state: &Memory, client: &str, token: &str) {
    let d = Device {
        person: OWNER.into(),
        client: client.into(),
        token: token.into(),
        environment: "production".into(),
        registered_ms: NOW,
    };
    block(put_json(state, &device_key(client).unwrap(), &d)).unwrap();
}

fn card(id: &str, digest: &str) -> Waiting {
    Waiting {
        card: id.into(),
        digest: digest.into(),
        expires_ms: NOW + PROPOSAL_TTL_MS,
    }
}

fn app() -> AppSettings {
    pushes(&with_app(APP)).expect("it pushes").0
}

fn push(state: &Memory, fake: &Fake, c: Waiting, now_ms: i64) -> Vec<String> {
    block(push_waiting(state, fake, &app(), &p8(), &[c], now_ms))
}

#[test]
fn a_device_is_registered_replaced_and_forgotten() {
    let cfg = with_app(APP);
    let (site, mail, api, audit) = (
        Memory::default(),
        Memory::default(),
        Api::default(),
        Memory::default(),
    );
    let console = Console {
        audit: Some(&audit),
        ..Console::new(&cfg, &site, &mail, &api)
    };
    crate::LOGGED.with(|l| l.borrow_mut().clear());
    let ok = json!({"token": TOKEN_A.to_uppercase(), "environment": "development"});
    assert_eq!(
        register(&console, "app-1", &ok),
        (200, json!({"ok": {"registered": true}}))
    );
    let kept = |client: &str| {
        block(get_json::<_, Device>(&site, &device_key(client).unwrap()))
            .unwrap()
            .map(|(d, _)| d)
    };
    let d = kept("app-1").expect("kept");
    assert_eq!(
        (d.token.as_str(), d.environment.as_str(), d.registered_ms),
        (TOKEN_A, "development", NOW)
    );
    assert!(!format!("{d:?}").contains(TOKEN_A));
    // Again: in its place.
    let again = json!({"token": TOKEN_B, "environment": "production"});
    assert_eq!(register(&console, "app-1", &again).0, 200);
    assert_eq!(site.keys(DEVICES).len(), 1);
    assert_eq!(kept("app-1").unwrap().token, TOKEN_B);

    // Refused in the contract's envelope, and no answer quotes a token.
    for (client, body, status) in [
        (
            "app-2",
            json!({"token": "aabb", "environment": "production"}),
            422,
        ),
        (
            "app-2",
            json!({"token": "zz".repeat(32), "environment": "production"}),
            422,
        ),
        (
            "app-2",
            json!({"token": "aa".repeat(101), "environment": "production"}),
            422,
        ),
        (
            "app-2",
            json!({"token": TOKEN_A, "environment": "staging"}),
            422,
        ),
        ("app-2", json!({"token": TOKEN_A}), 400),
        (
            "app-2",
            json!({"token": [TOKEN_A], "environment": "production"}),
            400,
        ),
        (
            "app-2",
            json!({"token": "aa".repeat(2000), "environment": "production"}),
            400,
        ),
        ("", ok.clone(), 400),
        ("../app", ok.clone(), 400),
        ("a/b", ok.clone(), 400),
    ] {
        let (s, answer) = register(&console, client, &body);
        assert_eq!(s, status, "{answer}");
        let p = &answer["problems"][0];
        assert_eq!(p["code"], "runtime.device", "{answer}");
        assert!(p["message"].is_string());
        assert!(!answer.to_string().contains(&"a".repeat(8)), "{answer}");
    }
    assert_eq!(site.keys(DEVICES).len(), 1);

    let removed = (200, json!({"ok": {"registered": false}}));
    assert_eq!(reply_of(block(console.device_remove("app-1"))), removed);
    assert_eq!(reply_of(block(console.device_remove("app-1"))), removed);
    assert_eq!(reply_of(block(console.device_remove("a/b"))).0, 400);
    assert!(site.keys(DEVICES).is_empty());
    assert!(audit.objects.borrow().is_empty(), "nothing audited");
    assert!(crate::LOGGED.with(|l| l.borrow().is_empty()));
}

#[test]
fn a_space_pushes_only_with_push_on_and_its_own_slot() {
    let (a, slot) = pushes(&with_app(APP)).expect("it pushes");
    assert_eq!(slot, "APPLE_APNS_KEY");
    assert_eq!(a.bundle_id, "test.example.app");
    for app in [
        String::new(),
        APP.replace("push = true", "push = false"),
        APP.replace("${APPLE_APNS_KEY}", "a key written out"),
        APP.replace("APPLE_APNS_KEY", "MINT_KEY"),
    ] {
        let cfg = with_app(&app);
        assert!(pushes(&cfg).is_none(), "{app}");
        let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
        let console = Console::new(&cfg, &site, &mail, &api);
        let body = json!({"token": TOKEN_A, "environment": "production"});
        let (status, answer) = register(&console, "app-1", &body);
        assert_eq!(status, 409);
        assert_eq!(answer["problems"][0]["code"], "runtime.push_off");
        assert!(site.objects.borrow().is_empty());
    }
    let mut headless = with_app(APP);
    headless.page = None;
    assert!(pushes(&headless).is_none());
}

/// A host plan and a capability write each note their card when they are filed; one refused
/// notes none, and nothing is sent, or read for it, before the answer.
#[test]
fn a_proposal_filed_is_noted_for_the_worker_to_push() {
    let cfg = with_app(APP);
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    block(put_json(&site, keys::LOCK, &Lock::default())).unwrap();
    let console = Console {
        mint_key: Some("parent".into()),
        ..Console::new(&cfg, &site, &mail, &api)
    };
    block(console.scheduled(&env()));
    let who = Who::Proposer { id: "cli".into() };
    let inputs = inputs(&site);
    let plan = block(console.plan_for(&inputs, &env())).expect("planned").0;
    let propose = |digest: &str| {
        let sub = json!({"inputs": inputs, "digest": digest, "read_at_ms": NOW});
        let sub = serde_json::to_vec(&sub).unwrap();
        json_of(block(console.route(
            &who,
            &proposer_post("/_pigeon/console/proposals", &sub),
            &env(),
        )))
    };
    assert_eq!(propose("v1:00").0, 409);
    assert!(console.take_waiting().is_empty());
    let (status, answer) = propose(&plan.digest);
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        console.take_waiting(),
        [card(answer["id"].as_str().unwrap(), &plan.digest)]
    );
    assert!(console.take_waiting().is_empty(), "taken once");

    let tree = |id: &str| {
        let to = Address::new("rough-pear", "buckets.hydrate", "tree");
        Subject::typed(to, &json!({"space": "rough-pear", "run": id})).unwrap()
    };
    let (status, answer) = super::writes::propose(&console, tree("run-1"));
    assert_eq!(status, 200, "{answer}");
    let noted = console.take_waiting();
    assert_eq!(noted.len(), 1);
    assert_eq!(noted[0].card, answer["id"].as_str().unwrap());
    assert_eq!(noted[0].digest, answer["digest"].as_str().unwrap());
}

#[test]
fn a_card_is_sent_once_to_every_device_and_a_gone_one_is_dropped() {
    let site = Memory::default();
    let gone = "cc".repeat(32);
    let gone: &'static str = gone.leak();
    device(&site, "app-1", TOKEN_A);
    device(&site, "app-2", TOKEN_B);
    device(&site, "app-3", gone);
    // The same install under another client; another person's.
    device(&site, "app-4", TOKEN_A);
    let theirs = Device {
        person: "someone".into(),
        client: "app-5".into(),
        token: "dd".repeat(32),
        environment: "production".into(),
        registered_ms: NOW,
    };
    block(put_json(&site, &device_key("app-5").unwrap(), &theirs)).unwrap();
    let fake = Fake::of(vec![
        (TOKEN_B, Some(Ok((400, r#"{"reason":"BadDeviceToken"}"#)))),
        (gone, Some(Ok((410, r#"{"reason":"Unregistered"}"#)))),
    ]);
    let said = push(&site, &fake, card("00aa", "v1:aa"), NOW);
    assert_eq!(
        said,
        ["push: card 00aa sent to 1 of 3, 2 dropped; 1: 400 BadDeviceToken; 1: 410 Unregistered"]
    );
    let left = site.keys(DEVICES);
    assert_eq!(left.len(), 3, "{left:?}");
    assert!(
        !left
            .iter()
            .any(|k| k.contains("app-2") || k.contains("app-3"))
    );
    {
        let sent = fake.sent.borrow();
        assert_eq!(sent.len(), 3);
        for (s, token) in sent.iter() {
            assert_eq!(
                serde_json::from_str::<Value>(&s.payload).unwrap()["card"],
                "00aa"
            );
            assert_eq!(token.split('.').count(), 3);
            assert_eq!(*token, sent[0].1, "one provider token");
        }
    }

    // Proposed again: not a second push. Another digest is one; so is the same a day on.
    assert!(push(&site, &fake, card("00bb", "v1:aa"), NOW + 60_000).is_empty());
    assert_eq!(fake.sent_to(TOKEN_A), 1);
    assert_eq!(push(&site, &fake, card("00cc", "v1:cc"), NOW).len(), 1);
    push(&site, &fake, card("00dd", "v1:aa"), NOW + PROPOSAL_TTL_MS);
    assert_eq!(fake.sent_to(TOKEN_A), 3);
}

#[test]
fn a_send_that_fails_or_hangs_is_bounded_and_may_be_sent_again() {
    let site = Memory::default();
    device(&site, "app-1", TOKEN_A);
    for (said, why) in [
        (Some(Err(Unsent)), "no answer"),
        (None, "no answer in time"),
        (Some(Ok((503, r#"{"reason":"Shutdown"}"#))), "503 Shutdown"),
    ] {
        let fake = Fake::of(vec![(TOKEN_A, said)]);
        assert_eq!(
            push(&site, &fake, card("00aa", "v1:aa"), NOW),
            [format!("push: card 00aa sent to 0 of 1; 1: {why}")]
        );
        assert_eq!(fake.sent_to(TOKEN_A), TRIES);
    }
    // A wrong key is not tried again, and the device stays.
    let fake = Fake::of(vec![(
        TOKEN_A,
        Some(Ok((403, r#"{"reason":"InvalidProviderToken"}"#))),
    )]);
    push(&site, &fake, card("00aa", "v1:aa"), NOW);
    assert_eq!(fake.sent_to(TOKEN_A), 1);
    assert_eq!(site.keys(DEVICES).len(), 1);
    // Nothing took it: proposed again, it is sent.
    let fake = Fake::default();
    assert_eq!(push(&site, &fake, card("00bb", "v1:aa"), NOW).len(), 1);
    assert_eq!(fake.sent_to(TOKEN_A), 1);
}

#[test]
fn no_line_or_object_holds_a_key_or_a_provider_token() {
    let site = Memory::default();
    let fake = Fake::of(vec![(TOKEN_B, Some(Err(Unsent)))]);
    // No device: nothing is read, signed or kept.
    assert!(push(&site, &fake, card("00aa", "v1:aa"), NOW).is_empty());
    assert!(site.keys(PUSHED).is_empty() && fake.sent.borrow().is_empty());

    device(&site, "app-1", TOKEN_A);
    device(&site, "app-2", TOKEN_B);
    let mut said = push(&site, &fake, card("00aa", "v1:aa"), NOW);
    let bearer = fake.sent.borrow()[0].1.clone();
    // A key that does not read says so, without a word of it; nothing is sent.
    let before = fake.sent.borrow().len();
    said.extend(block(push_waiting(
        &site,
        &fake,
        &app(),
        "not-a-key-at-all",
        &[card("00bb", "v1:bb")],
        NOW,
    )));
    assert_eq!(fake.sent.borrow().len(), before);
    assert_eq!(said.len(), 2);
    assert!(said[1].contains("card 00bb not sent"), "{said:?}");
    let said = said.join("\n");
    for hidden in [TOKEN_A, TOKEN_B, bearer.as_str(), "not-a-key-at-all"] {
        assert!(!said.contains(hidden), "{said}");
    }
    for (key, (bytes, ..)) in site.objects.borrow().iter() {
        let text = String::from_utf8_lossy(bytes);
        assert!(!text.contains(&bearer) && !text.contains("PRIVATE KEY"));
        assert!(key.starts_with(DEVICES) || !text.contains(TOKEN_A));
    }
}

#[test]
fn a_card_goes_to_the_newest_devices_alone() {
    let site = Memory::default();
    for n in 0..MAX_DEVICES + 3 {
        device(&site, &format!("app-{n}"), &format!("{n:064x}"));
    }
    let fake = Fake::default();
    push(&site, &fake, card("00aa", "v1:aa"), NOW);
    assert_eq!(fake.sent.borrow().len(), MAX_DEVICES);
}

/// The app signed in from the owner's own session carries that session's person, so its
/// device is one a card is sent to; ended, it is not.
#[test]
fn a_device_of_an_app_the_owner_signed_in_is_sent_the_card() {
    let mut cfg = with_app(APP);
    cfg.record_text = cfg
        .record_text
        .replace("push = true", "push = true\nsign_in = true");
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let session = super::apps::signed_in(&console);
    assert_eq!(session.person, OWNER);
    let app = super::apps::sign_in(&console, &session);
    let bearer = format!("Bearer {}", app.access);
    let body = serde_json::to_vec(&json!({"token": TOKEN_A, "environment": "production"})).unwrap();
    let req = Req {
        authorization: Some(&bearer),
        ..proposer_post("/_pigeon/app/v1/devices", &body)
    };
    let who = block(console.who(&req, NOW));
    assert_eq!(
        reply_of(block(console.route(&who, &req, &env())).ok_or_else(|| Reply::error(404, "none"))),
        (200, json!({"ok": {"registered": true}}))
    );
    let fake = Fake::default();
    push(&site, &fake, card("00aa", "v1:aa"), NOW);
    assert_eq!(fake.sent_to(TOKEN_A), 1);

    block(console.end_client(&app.client)).unwrap();
    assert!(site.keys(DEVICES).is_empty());
    push(&site, &fake, card("00bb", "v1:bb"), NOW);
    assert_eq!(fake.sent_to(TOKEN_A), 1);
}
