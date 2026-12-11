//! `identity.passkeys`: passkeys per domain (design.md, "Passkeys on the space's domain").
//!
//! - [`RelyingParty`]: one per console domain, with the exact origins its ceremonies come
//!   from; [`Known`]: every relying party and every person's credentials across them.
//! - [`register`] and [`assert`]: WebAuthn, checked (ES256, user verified, the RP ID's hash,
//!   the counter, the signature) with the origin matched **exactly**, so a page on a lent
//!   subdomain cannot answer for its parent's RP ID.
//! - [`issue`] and [`redeem`]: one-time challenges for one purpose; [`write_digest`] and
//!   [`purpose`]: what a passkey-bound write binds (the console's three writes and the
//!   ceremony page's); [`approve_remote_purpose`] and [`proposer_purpose`]: the owner's
//!   ceremonies across platforms, an approval and a proposer key, never one for the other.
//! - [`enrol`]: the one-time code a space's first passkey is enrolled with, kept by its hash.
//! - [`domain`]: a passkey on another of the space's console names, approved on the name the
//!   person is signed in on with a passkey they have, enrolled there with a one-time grant.
//!
//! Storing credentials and challenges is the host's.
#![forbid(unsafe_code)]

pub mod challenge;
pub mod domain;
pub mod enrol;
pub mod rp;
pub mod webauthn;

pub use challenge::{
    APPROVE_REMOTE, CHALLENGE_TTL_MS, Challenge, PROPOSER_REMOTE, ProposerBinding,
    approve_remote_purpose, issue, proposer_digest, proposer_purpose, purpose, redeem, value_hash,
    write_digest,
};
pub use domain::{
    ADD_DOMAIN, DOMAIN_GRANT_TTL_MS, DomainGrant, check_target, domain_purpose, enrol_with, grant,
    grant_purpose, open_grant, spend,
};
pub use rp::{Known, RelyingParty, host_within, origin_host};
pub use webauthn::{
    Assertion, ClientData, Credential, ES256, Registration, Verified, assert, b64url, register,
    unb64url,
};

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "identity.passkeys";

/// `identity.passkeys`' problem codes.
pub mod codes {
    use pigeon_kit::Code;

    /// An origin is not one the relying party lists, or is not an `https://` origin within it.
    pub const ORIGIN: Code = Code::new("identity.passkeys.origin");
    /// The passkey answered for another RP ID, or an RP ID is not a domain the platform knows.
    pub const RP: Code = Code::new("identity.passkeys.rp");
    /// The client data is for another ceremony.
    pub const CLIENT_DATA: Code = Code::new("identity.passkeys.client_data");
    /// The challenge is not the one issued, is used, expired, or for another purpose.
    pub const CHALLENGE: Code = Code::new("identity.passkeys.challenge");
    /// The authenticator did not verify the user.
    pub const USER: Code = Code::new("identity.passkeys.user");
    /// Only ES256 passkeys are taken.
    pub const ALGORITHM: Code = Code::new("identity.passkeys.algorithm");
    /// The public key is not a P-256 key.
    pub const KEY: Code = Code::new("identity.passkeys.key");
    /// The signature does not verify.
    pub const SIGNATURE: Code = Code::new("identity.passkeys.signature");
    /// The counter went backwards: a cloned authenticator.
    pub const COUNTER: Code = Code::new("identity.passkeys.counter");
    /// The passkey is not one this ceremony asks for.
    pub const CREDENTIAL: Code = Code::new("identity.passkeys.credential");
    /// A field is not base64url, or the data is cut short.
    pub const ENCODING: Code = Code::new("identity.passkeys.encoding");

    /// Every code, with its summary.
    pub const ALL: &[(Code, &str)] = &[
        (ORIGIN, "The origin is not one the relying party lists."),
        (RP, "The passkey is for another relying party."),
        (CLIENT_DATA, "The client data is for another ceremony."),
        (
            CHALLENGE,
            "The challenge is wrong, used, expired or for something else.",
        ),
        (USER, "The authenticator did not verify the user."),
        (ALGORITHM, "Only ES256 passkeys are taken."),
        (KEY, "The public key is not a P-256 key."),
        (SIGNATURE, "The signature does not verify."),
        (COUNTER, "The passkey's counter went backwards."),
        (CREDENTIAL, "The passkey is not one this asks for."),
        (ENCODING, "A field is not base64url, or is cut short."),
    ];
}

/// The browser's options for a sign-in on `rp_id` (`navigator.credentials.get`): the challenge,
/// the RP ID and the person's credentials there (any, when empty), user verification required.
pub fn request_options(challenge: &Challenge, rp_id: &str, allow: &[String]) -> Value {
    json!({
        "challenge": challenge.challenge,
        "rpId": rp_id,
        "allowCredentials": allow.iter().map(|id| json!({"type": "public-key", "id": id})).collect::<Vec<_>>(),
        "userVerification": "required",
        "timeout": CHALLENGE_TTL_MS,
    })
}

/// The browser's options for enrolling a passkey for `rp` (`navigator.credentials.create`):
/// ES256 only, a resident key, user verification required, the person's passkeys there
/// excluded.
pub fn creation_options(
    challenge: &Challenge,
    rp: &RelyingParty,
    person: &str,
    person_name: &str,
    exclude: &[String],
) -> Value {
    json!({
        "challenge": challenge.challenge,
        "rp": { "id": rp.id, "name": if rp.name.is_empty() { &rp.id } else { &rp.name } },
        "user": { "id": b64url(person.as_bytes()), "name": person_name, "displayName": person_name },
        "pubKeyCredParams": [{ "type": "public-key", "alg": ES256 }],
        "authenticatorSelection": { "residentKey": "required", "userVerification": "required" },
        "excludeCredentials": exclude.iter().map(|id| json!({"type": "public-key", "id": id})).collect::<Vec<_>>(),
        "timeout": CHALLENGE_TTL_MS,
    })
}

/// What `identity.passkeys` is: its tools and problems.
pub fn declaration() -> Declaration {
    let rp = json!({"type": "object", "required": ["id", "origins"], "properties": {
        "id": {"type": "string"}, "name": {"type": "string"}, "origins": {"type": "array", "items": {"type": "string"}}
    }});
    let mut d = Declaration::new(
        NAME,
        "Passkeys per domain: credentials by RP ID, exact origin checks and WebAuthn verification (ES256).",
        pigeon_kit::version!(),
    )
    .tool(
        tool("relying_party")
            .read()
            .describe("The relying party of a console on an origin, its passkeys made for a domain; or why not.")
            .input(json!({"type": "object", "required": ["domain", "origin"], "properties": {
                "domain": {"type": "string"}, "origin": {"type": "string"}
            }})),
    )
    .tool(
        tool("challenge")
            .read()
            .describe("A one-time challenge for a purpose, and the browser's options for it.")
            .input(json!({"type": "object", "required": ["purpose", "rp_id"], "properties": {
                "purpose": {"type": "string"}, "rp_id": {"type": "string"},
                "allow": {"type": "array", "items": {"type": "string"}}
            }})),
    )
    .tool(
        tool("redeem")
            .read()
            .describe("Takes a stored challenge for a purpose, once, before it expires.")
            .input(json!({"type": "object", "required": ["purpose"], "properties": {
                "stored": {"type": "object"}, "purpose": {"type": "string"}
            }})),
    )
    .tool(
        tool("register")
            .read()
            .describe("Checks a new passkey's registration on one of the relying party's origins; answers the credential to keep.")
            .input(json!({"type": "object", "required": ["registration", "challenge", "rp", "person"], "properties": {
                "registration": {"type": "object"}, "challenge": {"type": "string"}, "rp": rp, "person": {"type": "string"}
            }})),
    )
    .tool(
        tool("verify")
            .read()
            .describe("Checks an assertion: the credential is the person's, its relying party lists the origin exactly, and the signature verifies.")
            .input(json!({"type": "object", "required": ["assertion", "challenge", "origin", "known"], "properties": {
                "assertion": {"type": "object"}, "challenge": {"type": "string"}, "origin": {"type": "string"},
                "person": {"type": "string"}, "known": {"type": "object"}
            }})),
    )
    .tool(
        tool("bind")
            .read()
            .describe("The digest and challenge purpose of a passkey-bound write: the person, the action, its target and change.")
            .input(json!({"type": "object", "required": ["action", "person", "target"], "properties": {
                "action": {"type": "string"}, "person": {"type": "string"}, "target": {},
                "change": {}, "anchor": {"type": "string"}
            }})),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `identity.passkeys` as a pure capability.
pub struct Passkeys;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RpArgs {
    domain: String,
    origin: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChallengeArgs {
    purpose: String,
    rp_id: String,
    #[serde(default)]
    allow: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RedeemArgs {
    #[serde(default)]
    stored: Option<Challenge>,
    purpose: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterArgs {
    registration: Registration,
    challenge: String,
    rp: RelyingParty,
    person: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyArgs {
    assertion: Assertion,
    challenge: String,
    origin: String,
    #[serde(default)]
    person: Option<String>,
    known: Known,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BindArgs {
    action: String,
    person: String,
    target: Value,
    #[serde(default)]
    change: Value,
    #[serde(default)]
    anchor: Option<String>,
}

impl Pure for Passkeys {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "relying_party" => {
                let a: RpArgs = args(input)?;
                output(&RelyingParty::for_console(&a.domain, &a.origin)?)
            }
            "challenge" => {
                let a: ChallengeArgs = args(input)?;
                let c = issue(env, &a.purpose);
                let options = request_options(&c, &a.rp_id, &a.allow);
                output(&json!({ "stored": c, "options": options }))
            }
            "redeem" => {
                let mut a: RedeemArgs = args(input)?;
                let challenge = redeem(&mut a.stored, &a.purpose, env.now_ms)?;
                output(&json!({ "challenge": challenge }))
            }
            "register" => {
                let a: RegisterArgs = args(input)?;
                a.rp.check()?;
                output(&register(&a.registration, &a.challenge, &a.rp, &a.person)?)
            }
            "verify" => {
                let a: VerifyArgs = args(input)?;
                let (credential, rp) =
                    a.known
                        .for_assertion(&a.assertion.id, &a.origin, a.person.as_deref())?;
                output(&assert(&a.assertion, credential, &a.challenge, rp)?)
            }
            "bind" => {
                let a: BindArgs = args(input)?;
                let digest = write_digest(
                    &a.action,
                    &a.person,
                    &a.target,
                    &a.change,
                    a.anchor.as_deref(),
                );
                output(&json!({ "digest": digest, "purpose": purpose(&a.action, &digest) }))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn options() {
        let env = Env::test();
        let c = issue(&env, "p");
        let o = request_options(&c, "example.test", &["k1".into()]);
        assert_eq!(o["rpId"], "example.test");
        assert_eq!(o["allowCredentials"][0]["id"], "k1");
        let rp = RelyingParty::for_console("example.test", "https://console.example.test").unwrap();
        let o = creation_options(&c, &rp, "person-b", "Person B", &[]);
        assert_eq!(o["pubKeyCredParams"][0]["alg"], ES256);
        assert_eq!(o["user"]["id"], b64url(b"person-b"));
    }
}
