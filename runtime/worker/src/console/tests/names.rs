//! The console on several names (plan.md L4): a space that borrows two names answers on each
//! with that name's relying party; the console name is the federation issuer and every name an
//! audience; a passkey on the second name is added with one the owner has on the first.

use base64::Engine as _;
use p256::ecdsa::SigningKey;
use p256::ecdsa::signature::Signer as _;
use sha2::Digest as _;

use super::*;
use crate::gate::{Passkeys, Verdict};

const X: &str = "rough-pear.example.test";
const Y: &str = "rough-pear.example-b.test";

/// rough-pear borrowing a second name, from tenant-b.
fn two_names() -> Config {
    let record = format!("{RECORD}\n[[borrow]]\nname = \"{Y}\"\nfrom = \"tenant-b\"\n");
    let settings = SETTINGS.replace("[lender]", "[[lender]]")
        + &format!(
            "\n[[lender]]\nspace = \"tenant-b\"\nname = \"{Y}\"\nfor = [\"site\", \"mail\"]\n\
             key = \"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"\n"
        );
    config_of(&record, &settings)
}

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

/// A passkey of the owner on one name, as the browser holds it.
struct Key {
    id: &'static str,
    rp_id: &'static str,
    key: SigningKey,
    count: std::cell::Cell<u32>,
}

impl Key {
    fn new(id: &'static str, rp_id: &'static str, seed: u8) -> Key {
        Key {
            id,
            rp_id,
            key: SigningKey::from_slice(&[seed; 32]).unwrap(),
            count: std::cell::Cell::new(0),
        }
    }

    /// Kept as the console keeps a passkey.
    fn keep(&self, state: &Memory) {
        let point = self.key.verifying_key().to_encoded_point(false);
        block(put_json(
            state,
            &at::passkey(&hash(self.id)),
            &pigeon_web_console::host::Stored {
                credential: pigeon_identity_passkeys::Credential {
                    id: self.id.into(),
                    person: "owner".into(),
                    rp_id: self.rp_id.into(),
                    point: b64(point.as_bytes()),
                    sign_count: 0,
                    origin: format!("https://{}", self.rp_id),
                },
                added_ms: NOW,
                how: "enrolment".into(),
            },
        ))
        .unwrap();
    }

    fn data(&self) -> Vec<u8> {
        self.count.set(self.count.get() + 1);
        let mut d = sha2::Sha256::digest(self.rp_id.as_bytes()).to_vec();
        d.push(0x05);
        d.extend_from_slice(&self.count.get().to_be_bytes());
        d
    }

    /// The browser's assertion for `options`' challenge, made on `origin`.
    fn get_on(&self, options: &Value, origin: &str) -> Value {
        let challenge = options["challenge"].as_str().expect("a challenge");
        let client = serde_json::to_vec(&json!({
            "type": "webauthn.get", "challenge": challenge, "origin": origin,
        }))
        .unwrap();
        let data = self.data();
        let mut signed = data.clone();
        signed.extend_from_slice(&sha2::Sha256::digest(&client));
        let sig: p256::ecdsa::Signature = self.key.sign(&signed);
        json!({
            "id": self.id,
            "clientDataJSON": b64(&client),
            "authenticatorData": b64(&data),
            "signature": b64(sig.to_der().as_bytes()),
        })
    }

    fn get(&self, options: &Value) -> Value {
        self.get_on(options, &format!("https://{}", self.rp_id))
    }

    /// The browser's registration of this key for `options`' challenge, on its name.
    fn create(&self, options: &Value) -> Value {
        const SPKI: [u8; 26] = [
            0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06,
            0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
        ];
        let challenge = options["challenge"].as_str().expect("a challenge");
        let client = serde_json::to_vec(&json!({
            "type": "webauthn.create", "challenge": challenge,
            "origin": format!("https://{}", self.rp_id),
        }))
        .unwrap();
        let mut spki = SPKI.to_vec();
        spki.extend_from_slice(self.key.verifying_key().to_encoded_point(false).as_bytes());
        let mut data = sha2::Sha256::digest(self.rp_id.as_bytes()).to_vec();
        data.push(0x45);
        data.extend_from_slice(&0u32.to_be_bytes());
        json!({
            "id": self.id,
            "clientDataJSON": b64(&client),
            "authenticatorData": b64(&data),
            "publicKey": b64(&spki),
            "publicKeyAlgorithm": -7,
        })
    }
}

fn state_made(site: &Memory) {
    block(site.put(
        keys::STATE,
        pigeon_web_console::host::STATE_EMPTY.as_bytes().to_vec(),
        "application/json",
        None,
    ))
    .unwrap();
}

/// A post to `path` from the page at `origin`.
fn posted<'a>(path: &'a str, body: &'a [u8], origin: &'a str) -> Req<'a> {
    Req {
        method: "POST",
        path,
        cookie: None,
        authorization: None,
        origin: Some(origin),
        body,
    }
}

#[test]
fn the_console_name_is_the_issuer_and_every_name_has_its_own_party() {
    // One name: as before, a party of one.
    let one = config();
    assert_eq!(one.names(), [X]);
    assert_eq!(one.parties, vec![one.rp.clone()]);

    let cfg = two_names();
    assert_eq!(cfg.names(), [X, Y]);
    assert_eq!(cfg.origin(), format!("https://{X}"));
    assert_eq!(cfg.party(Y).map(|p| p.id.as_str()), Some(Y));
    assert_eq!(
        cfg.party("Rough-Pear.Example-B.Test")
            .map(|p| p.id.as_str()),
        Some(Y)
    );
    assert!(cfg.party("rough-pear.example-c.test").is_none());
    assert!(cfg.answers_to(&format!("https://{Y}")));
    assert!(!cfg.answers_to("https://rough-pear.example-c.test"));

    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let x = Console::new(&cfg, &site, &mail, &api);
    assert_eq!(x.rp.id, X, "a console is the console name's until told");
    let y = Console::new(&cfg, &site, &mail, &api).on(Y);
    assert_eq!(y.rp.id, Y);
    assert_eq!(y.other_names(), [X]);
    // A host that is none of its names keeps the console name's.
    let z = Console::new(&cfg, &site, &mail, &api).on("rough-pear.example-c.test");
    assert_eq!(z.rp.id, X);

    // The origin a session's posts must come from is the name's own.
    let yo = format!("https://{Y}");
    let xo = format!("https://{X}");
    assert!(y.same_origin(&posted("/", b"", &yo)));
    assert!(!y.same_origin(&posted("/", b"", &xo)));
    assert!(x.same_origin(&posted("/", b"", &xo)));
}

/// Each name signs in with its own passkeys: X's passkey on X, Y's on Y, never across.
#[test]
fn each_name_signs_in_with_its_own_passkeys() {
    let cfg = two_names();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    *site.now_ms.borrow_mut() = NOW;
    let kx = Key::new("cred-x", X, 5);
    let ky = Key::new("cred-y", Y, 6);
    kx.keep(&site);
    ky.keep(&site);
    let x = Console::new(&cfg, &site, &mail, &api).on(X);
    let y = Console::new(&cfg, &site, &mail, &api).on(Y);
    let sign_in = |c: &Console<'_, Memory, Api>, host: &str, k: &Key, origin: Option<&str>| {
        let options = block(c.challenge(&env(), host));
        let a = match origin {
            Some(o) => k.get_on(&options, o),
            None => k.get(&options),
        };
        block(c.verify(&env(), host, a.to_string().as_bytes()))
    };
    assert!(matches!(
        sign_in(&x, X, &kx, None),
        Verdict::SignedIn { .. }
    ));
    assert!(matches!(
        sign_in(&y, Y, &ky, None),
        Verdict::SignedIn { .. }
    ));
    // X's passkey asserted on X's origin is not taken on Y, nor Y's on X.
    assert!(matches!(sign_in(&y, Y, &kx, None), Verdict::Refused));
    assert!(matches!(sign_in(&x, X, &ky, None), Verdict::Refused));
    // Nor one claiming the other's origin.
    assert!(matches!(
        sign_in(&y, Y, &kx, Some(&format!("https://{Y}"))),
        Verdict::Refused
    ));
}

/// The settings' passkeys offer the other names, on a space with more than one.
#[test]
fn settings_offer_a_passkey_on_each_other_name() {
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    Key::new("cred-a", X, 5).keep(&site);
    let view = |cfg: &Config, host: &str| -> String {
        let c = Console::new(cfg, &site, &mail, &api).on(host);
        let who = Who::Owner(owner_session());
        let mut r = post(cfg, host::SETTINGS_PASSKEYS, b"");
        r.method = "GET";
        match block(c.route(&who, &r, &env())) {
            Some(Reply::Json { body, .. }) => body["html"].as_str().unwrap_or("").to_owned(),
            other => panic!("{other:?}"),
        }
    };
    let one = view(&config(), X);
    assert!(!one.contains("data-passkey-domain"), "{one}");
    assert_eq!(
        one,
        view(&config(), Y),
        "one name: the same section on any host"
    );
    let two = view(&two_names(), X);
    assert!(
        two.contains(&format!("data-passkey-domain=\"{Y}\"")),
        "{two}"
    );
    assert!(!two.contains(&format!("data-passkey-domain=\"{X}\"")));
}

/// The owner, signed in on X with X's passkey, approves a passkey on Y; on Y the gate's
/// enrolment form takes the grant, the passkey is kept on Y alone, audited, and Y signs in.
/// The grant is spent: a second enrolment with it is refused.
#[test]
fn a_passkey_on_a_second_name_is_approved_with_one_on_the_first() {
    let cfg = two_names();
    let (site, mail, audit, api) = (
        Memory::default(),
        Memory::default(),
        Memory::default(),
        Api::default(),
    );
    *site.now_ms.borrow_mut() = NOW;
    state_made(&site);
    let kx = Key::new("cred-a", X, 5);
    kx.keep(&site);
    let who = Who::Owner(owner_session());
    let mut x = Console::new(&cfg, &site, &mail, &api).on(X);
    x.audit = Some(&audit);
    let xo = format!("https://{X}");
    let ask = |path: &'static str, body: Value| {
        let bytes = body.to_string().into_bytes();
        json_of(block(x.route(&who, &posted(path, &bytes, &xo), &env())))
    };

    let (status, options) = ask(domains::DOMAIN_BEGIN, json!({"rp_id": Y}));
    assert_eq!(status, 200, "{options}");
    assert_eq!(options["rpId"], X);
    let (status, granted) = ask(
        domains::DOMAIN_FINISH,
        json!({"rp_id": Y, "assertion": kx.get(&options)}),
    );
    assert_eq!(status, 200, "{granted}");
    assert_eq!(granted["rp_id"], Y);
    let code = granted["code"].as_str().unwrap().to_owned();
    // The code is kept only by its hash.
    assert!(!all_text(&site).contains(&code));

    // On Y: the gate's enrolment form, with the grant as the code.
    let mut y = Console::new(&cfg, &site, &mail, &api).on(Y);
    y.audit = Some(&audit);
    // Not on X: the grant is for Y.
    let on_x = block(x.enrol_options(&env(), json!({"code": code}).to_string().as_bytes()));
    assert!(on_x.is_none());
    let options = block(y.enrol_options(&env(), json!({"code": code}).to_string().as_bytes()))
        .expect("creation options on Y");
    assert_eq!(options["rp"]["id"], Y);
    let ky = Key::new("cred-y", Y, 6);
    let body = json!({"code": code, "registration": ky.create(&options)}).to_string();
    let v = block(y.enrol(&env(), body.as_bytes()));
    assert!(matches!(v, Verdict::SignedIn { .. }), "{v:?}");

    // Kept on Y, approved by X's passkey, and audited.
    let (kept, _) = block(get_json::<Memory, pigeon_web_console::host::Stored>(
        &site,
        &at::passkey(&hash("cred-y")),
    ))
    .unwrap()
    .expect("the passkey on Y");
    assert_eq!(kept.credential.rp_id, Y);
    assert_eq!(kept.how, "approved by cred-a");
    let audited = all_text(&audit);
    assert!(
        audited.contains(&format!("on {Y} added by owner, approved by cred-a")),
        "{audited}"
    );
    // The approving passkey's counter moved on.
    let (a, _) = block(get_json::<Memory, pigeon_web_console::host::Stored>(
        &site,
        &at::passkey(&hash("cred-a")),
    ))
    .unwrap()
    .unwrap();
    assert_eq!(a.credential.sign_count, 1);

    // Y now signs in with its own passkey.
    let c = block(y.challenge(&env(), Y));
    assert!(matches!(
        block(y.verify(&env(), Y, ky.get(&c).to_string().as_bytes())),
        Verdict::SignedIn { .. }
    ));

    // The grant replayed: spent, so refused, options and enrolment alike.
    assert!(block(y.enrol_options(&env(), json!({"code": code}).to_string().as_bytes())).is_none());
    let again = Key::new("cred-z", Y, 7);
    let body = json!({"code": code, "registration": again.create(&options)}).to_string();
    assert!(matches!(
        block(y.enrol(&env(), body.as_bytes())),
        Verdict::Refused
    ));
    assert!(
        block(site.get(&at::passkey(&hash("cred-z"))))
            .unwrap()
            .is_none()
    );
}

/// Without the old passkey there is no grant: no assertion, another key's, one for the
/// other name, or a name that is not the space's; and a made-up code on Y is the refusal.
#[test]
fn a_second_name_s_passkey_is_refused_without_the_old_one() {
    let cfg = two_names();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    *site.now_ms.borrow_mut() = NOW;
    state_made(&site);
    let kx = Key::new("cred-a", X, 5);
    kx.keep(&site);
    let who = Who::Owner(owner_session());
    let x = Console::new(&cfg, &site, &mail, &api).on(X);
    let xo = format!("https://{X}");
    let ask = |path: &'static str, body: Value| {
        let bytes = body.to_string().into_bytes();
        json_of(block(x.route(&who, &posted(path, &bytes, &xo), &env())))
    };

    // No assertion.
    let (_, options) = ask(domains::DOMAIN_BEGIN, json!({"rp_id": Y}));
    let (status, _) = ask(domains::DOMAIN_FINISH, json!({"rp_id": Y}));
    assert_eq!(status, 400);
    // An assertion by a key that is not the owner's passkey (same id, another key).
    let forged = Key::new("cred-a", X, 9);
    let (status, why) = ask(
        domains::DOMAIN_FINISH,
        json!({"rp_id": Y, "assertion": forged.get(&options)}),
    );
    assert_eq!(status, 403, "{why}");
    // A grant for X itself, or for a name that is not the space's, is not begun.
    let (status, _) = ask(domains::DOMAIN_BEGIN, json!({"rp_id": X}));
    assert_eq!(status, 403);
    let (status, _) = ask(
        domains::DOMAIN_BEGIN,
        json!({"rp_id": "rough-pear.example-c.test"}),
    );
    assert_eq!(status, 403);
    // An approval for Y does not answer a challenge for another name's purpose.
    let (_, options) = ask(domains::DOMAIN_BEGIN, json!({"rp_id": Y}));
    let (status, _) = ask(
        domains::DOMAIN_FINISH,
        json!({"rp_id": "rough-pear.example-c.test", "assertion": kx.get(&options)}),
    );
    assert_eq!(status, 403);
    // Nothing was granted.
    let (s, _) = block(get_json::<Memory, State>(&site, keys::STATE))
        .unwrap()
        .unwrap();
    assert!(s.domain_grants.is_empty());

    // On Y, a code never granted is the one refusal.
    let y = Console::new(&cfg, &site, &mail, &api).on(Y);
    let made_up = json!({"code": "AAAA-BBBB-CCCC-DDDD-EEEE-FFFF-GGGG-HHHH"}).to_string();
    assert!(block(y.enrol_options(&env(), made_up.as_bytes())).is_none());
    // A console with one name offers no other.
    let one = config();
    let x1 = Console::new(&one, &site, &mail, &api);
    let bytes = json!({"rp_id": Y}).to_string().into_bytes();
    let (status, _) = json_of(block(x1.route(
        &who,
        &posted(domains::DOMAIN_BEGIN, &bytes, &xo),
        &env(),
    )));
    assert_eq!(status, 403);
}

/// A federated assertion is taken for any console name as its audience; anything else is
/// checked against the issuer (and fails there).
#[test]
fn every_console_name_is_an_audience() {
    let cfg = two_names();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let c = Console::new(&cfg, &site, &mail, &api);
    let jwt = |aud: &str| {
        format!(
            "e30.{}.sig",
            b64(json!({"aud": aud, "jti": "j"}).to_string().as_bytes())
        )
    };
    assert_eq!(
        c.audience(&jwt(&format!("https://{Y}"))),
        format!("https://{Y}")
    );
    assert_eq!(
        c.audience(&jwt(&format!("https://{X}"))),
        format!("https://{X}")
    );
    assert_eq!(
        c.audience(&jwt("https://rough-pear.example-c.test")),
        format!("https://{X}")
    );
    assert_eq!(c.audience("not a jwt"), format!("https://{X}"));
    // One name: the issuer alone, as before.
    let one = config();
    let c1 = Console::new(&one, &site, &mail, &api);
    assert_eq!(
        c1.audience(&jwt(&format!("https://{Y}"))),
        format!("https://{X}")
    );
}

/// home-a's console on its zone's apex (spaces.host's fixture): the apex is a relying party
/// like every console name, beside its own lease's.
const APEX: &str = "example.test";
const LEASE: &str = "home-a.example.test";

fn apex() -> Config {
    let record = include_str!("../../../../../capabilities/spaces/host/fixtures/home-a/space.toml");
    let settings = format!(
        "account = \"00000000000000000000000000000001\"\n{}",
        include_str!("../../../../../capabilities/spaces/host/fixtures/home-a/host.toml")
    );
    let space = Space::load(record, &settings, &crate::space::offer(), &|_| None).expect("space");
    let name = space.console_name().expect("a console name");
    Config::new(&space, record, &settings, None, &name).expect("config")
}

#[test]
fn the_apex_is_a_relying_party_and_signs_in_with_its_own_passkeys() {
    let cfg = apex();
    assert_eq!(cfg.names(), [APEX, LEASE]);
    assert_eq!(cfg.origin(), "https://example.test");
    assert_eq!(cfg.page.as_deref(), Some("/_pigeon/"));
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    *site.now_ms.borrow_mut() = NOW;
    let k = Key::new("cred-apex", APEX, 8);
    k.keep(&site);
    let c = Console::new(&cfg, &site, &mail, &api).on(APEX);
    assert_eq!(c.rp.id, APEX);
    let options = block(c.challenge(&env(), APEX));
    assert_eq!(options["rpId"], APEX);
    assert!(matches!(
        block(c.verify(&env(), APEX, k.get(&options).to_string().as_bytes())),
        Verdict::SignedIn { .. }
    ));
    // An assertion for RP ID example.test made on a tenant's name: refused, though the
    // tenant's name is under the apex.
    let options = block(c.challenge(&env(), APEX));
    let tenant = k.get_on(&options, "https://home-b.example.test");
    assert!(matches!(
        block(c.verify(&env(), APEX, tenant.to_string().as_bytes())),
        Verdict::Refused
    ));
    // Nor on the own lease's name, another party.
    let lease = Console::new(&cfg, &site, &mail, &api).on(LEASE);
    let options = block(lease.challenge(&env(), LEASE));
    assert!(matches!(
        block(lease.verify(&env(), LEASE, k.get(&options).to_string().as_bytes())),
        Verdict::Refused
    ));
}

/// The owner, signed in on the own lease's name where the console was, approves a passkey on
/// the apex (an L4a grant); the apex then signs in with it.
#[test]
fn a_passkey_on_the_apex_is_approved_with_one_on_the_old_console_name() {
    let cfg = apex();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    *site.now_ms.borrow_mut() = NOW;
    state_made(&site);
    let old = Key::new("cred-lease", LEASE, 5);
    old.keep(&site);
    let who = Who::Owner(owner_session());
    let x = Console::new(&cfg, &site, &mail, &api).on(LEASE);
    let xo = format!("https://{LEASE}");
    let ask = |path: &'static str, body: Value| {
        let bytes = body.to_string().into_bytes();
        json_of(block(x.route(&who, &posted(path, &bytes, &xo), &env())))
    };
    let (status, options) = ask(domains::DOMAIN_BEGIN, json!({"rp_id": APEX}));
    assert_eq!(status, 200, "{options}");
    let (status, granted) = ask(
        domains::DOMAIN_FINISH,
        json!({"rp_id": APEX, "assertion": old.get(&options)}),
    );
    assert_eq!(status, 200, "{granted}");
    let code = granted["code"].as_str().unwrap().to_owned();
    let y = Console::new(&cfg, &site, &mail, &api).on(APEX);
    let options = block(y.enrol_options(&env(), json!({"code": code}).to_string().as_bytes()))
        .expect("creation options on the apex");
    assert_eq!(options["rp"]["id"], APEX);
    let k = Key::new("cred-apex", APEX, 6);
    let body = json!({"code": code, "registration": k.create(&options)}).to_string();
    assert!(matches!(
        block(y.enrol(&env(), body.as_bytes())),
        Verdict::SignedIn { .. }
    ));
    let c = block(y.challenge(&env(), APEX));
    assert!(matches!(
        block(y.verify(&env(), APEX, k.get(&c).to_string().as_bytes())),
        Verdict::SignedIn { .. }
    ));
}
