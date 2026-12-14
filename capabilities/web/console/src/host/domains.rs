//! A passkey on another of the space's console names (plan.md L4, "A passkey on a new console
//! domain"; `identity.passkeys::domain`). The console answers on every name the space has, each
//! its own RP ID, and a passkey belongs to one. The owner, signed in on one name (`X`), adds a
//! passkey on another (`Y`) in two steps, because a browser asserts for `X` only on `X` and
//! creates for `Y` only on `Y`:
//!
//! 1. **On `X`**, Settings › Passkeys: [`DOMAIN_BEGIN`] `{"rp_id": Y}` answers the options of an
//!    assertion by one of the owner's passkeys on `X`, its challenge kept for
//!    [`domain_purpose`] (the person, the space and `Y`) ([`begin`]). [`DOMAIN_FINISH`]
//!    `{"rp_id": Y, "assertion"}` checks it ([`finish`]) and answers a **grant**: a one-time
//!    code bound to the owner and `Y`, kept in [`State::domain_grants`] by its hash for five
//!    minutes ([`Granted`]), shown once with the name to open.
//! 2. **On `Y`**, the gate's enrolment form ("Have an enrolment code?") takes the grant as it
//!    takes the first passkey's code: [`grant_options`] answers the creation options for `Y`
//!    (the challenge kept for the grant), and [`grant_enrol`] registers the passkey for the
//!    grant's person on `Y` alone, spends the grant (inside the state's conditional write, so
//!    once) and answers the passkey to keep ([`Stored`], `approved by <credential>`) and its
//!    audit record ([`added_record`]).
//!
//! Everything here is pure: the host keeps the challenges, the state and the passkeys.

use pigeon_approvals_audit::{Kind, Record};
use pigeon_identity_passkeys::{
    Assertion, Challenge, Credential, DomainGrant, Known, Registration, RelyingParty, Verified,
    creation_options, domain, issue, request_options,
};
use pigeon_kit::{Env, Problems};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{State, Stored, hash};

pub use pigeon_identity_passkeys::domain::{DOMAIN_GRANT_TTL_MS, domain_purpose, grant_purpose};

/// Step 1's first request, on the name signed in on: `{"rp_id"}`; the assertion's options.
pub const DOMAIN_BEGIN: &str = "/_pigeon/console/passkeys/domain/begin";
/// Step 1's second: `{"rp_id", "assertion"}`; the grant ([`Granted::answer`]).
pub const DOMAIN_FINISH: &str = "/_pigeon/console/passkeys/domain/finish";

/// [`DOMAIN_BEGIN`]'s and [`DOMAIN_FINISH`]'s body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainBody {
    /// The console name the new passkey is for.
    pub rp_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assertion: Option<Assertion>,
}

/// The relying party of each console name (`spaces.host`'s `Space::console_names()`): its RP
/// ID the name, its one origin `https://<name>`.
pub fn console_parties(names: &[String]) -> Result<Vec<RelyingParty>, Problems> {
    names
        .iter()
        .map(|n| RelyingParty::for_console(n, &format!("https://{n}")))
        .collect()
}

/// Step 1's begin, on `here` (the relying party of the name signed in on): `rp_id` must be
/// another of `allowed`. Answers the challenge to keep (its purpose [`domain_purpose`]) and the
/// browser's options, offering `mine` (the person's passkeys on `here`).
pub fn begin(
    env: &Env,
    person: &str,
    space: &str,
    here: &RelyingParty,
    mine: &[String],
    rp_id: &str,
    allowed: &[String],
) -> Result<(Challenge, Value), Problems> {
    domain::check_target(rp_id, &here.id, allowed)?;
    if mine.is_empty() {
        return Err(Problems::one(pigeon_kit::Problem::error(
            pigeon_identity_passkeys::codes::CREDENTIAL,
            format!("{person} has no passkey on {} to approve with", here.id),
        )));
    }
    let c = issue(env, &domain_purpose(person, space, rp_id));
    let options = request_options(&c, &here.id, mine);
    Ok((c, options))
}

/// What step 1 gives: the code (shown once), the grant to keep, and the approval.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Granted {
    pub code: String,
    pub grant: DomainGrant,
    /// The approving passkey and its new count, for the host to keep.
    pub verified: Verified,
}

impl Granted {
    /// The answer to [`DOMAIN_FINISH`]: the code, where to enter it, and until when.
    pub fn answer(&self) -> Value {
        json!({
            "ok": true,
            "code": self.code,
            "rp_id": self.grant.rp_id,
            "url": format!("https://{}/", self.grant.rp_id),
            "expires_ms": self.grant.expires_ms,
        })
    }
}

/// Step 1's finish: the assertion in `body`, from `origin`, answering `challenge` (taken by the
/// host for [`domain_purpose`]`(person, space, body.rp_id)`), checked against `known` (every
/// console name's relying party and the space's passkeys); then a grant from `random`.
/// Refused when the name is not another of `allowed`, the person has no passkey, or the
/// assertion is not by one of theirs.
#[allow(clippy::too_many_arguments)]
pub fn finish(
    known: &Known,
    body: &DomainBody,
    challenge: &str,
    origin: &str,
    person: &str,
    allowed: &[String],
    random: [u8; 20],
    now_ms: i64,
) -> Result<Granted, Problems> {
    let a = body.assertion.as_ref().ok_or_else(|| {
        Problems::one(pigeon_kit::Problem::error(
            pigeon_identity_passkeys::codes::CREDENTIAL,
            "no assertion",
        ))
    })?;
    let verified = domain::approve(known, a, challenge, origin, person, &body.rp_id, allowed)?;
    let (code, grant) = domain::grant(random, &verified, &body.rp_id, now_ms);
    Ok(Granted {
        code,
        grant,
        verified,
    })
}

/// Keeps `g` in the state, dropping every expired grant.
pub fn keep_grant(state: &mut State, g: DomainGrant, now_ms: i64) {
    state.domain_grants.retain(|k| k.expires_ms > now_ms);
    state.domain_grants.push(g);
}

/// Step 2, on `rp` (the name the gate answers on): the live grant `code` names for it, if
/// any. The gate's one refusal otherwise.
pub fn grant_open<'a>(
    state: &'a State,
    code: &str,
    rp: &RelyingParty,
    now_ms: i64,
) -> Result<&'a DomainGrant, Problems> {
    domain::open_grant(&state.domain_grants, code, &rp.id, now_ms)
}

/// Step 2's creation options for grant `g` on `rp`: the challenge to keep (its purpose
/// [`grant_purpose`]) and the browser's options, excluding `exclude` (the space's passkeys).
pub fn grant_options(
    env: &Env,
    g: &DomainGrant,
    rp: &RelyingParty,
    exclude: &[String],
) -> (Challenge, Value) {
    let c = issue(env, &grant_purpose(g));
    let options = creation_options(&c, rp, &g.person, &g.person, exclude);
    (c, options)
}

/// Step 2's enrolment, inside the host's conditional write of the state: the grant `code`
/// names, live and for `rp`; the registration answering `challenge` (taken by the host for its
/// [`grant_purpose`]) on `rp`'s origin, for the grant's person; then the grant spent. Answers
/// the passkey to keep, `approved by` the passkey that approved the grant.
pub fn grant_enrol(
    state: &mut State,
    code: &str,
    registration: &Registration,
    challenge: &str,
    rp: &RelyingParty,
    now_ms: i64,
) -> Result<Stored, Problems> {
    let g = grant_open(state, code, rp, now_ms)?.clone();
    let credential: Credential = domain::enrol_with(&g, registration, challenge, rp)?;
    domain::spend(&mut state.domain_grants, &g.hash, now_ms).ok_or_else(|| {
        Problems::one(pigeon_kit::Problem::error(
            pigeon_identity_passkeys::codes::CHALLENGE,
            "the grant is used",
        ))
    })?;
    Ok(Stored {
        credential,
        added_ms: now_ms,
        how: format!("approved by {}", g.approved_by),
    })
}

/// Where a passkey's audit record is kept (`Record::key`'s id): `passkey-` and the first 12
/// hex digits of its id's hash.
pub fn audit_id(credential: &str) -> String {
    format!("passkey-{}", &hash(credential)[..12])
}

/// The audit record of a passkey added on another console name: a decision by its person,
/// with a passkey, as a secret's approval is recorded; the line names the new passkey, its
/// name and the passkey that approved it.
pub fn added_record(s: &Stored) -> Record {
    let c = &s.credential;
    let line = format!(
        "passkey {} on {} added by {}, {}",
        audit_id(&c.id).trim_start_matches("passkey-"),
        c.rp_id,
        c.person,
        s.how
    );
    let mut r = Record::new(Kind::Decision, s.added_ms, c.person.clone(), line.clone());
    r.subjects = vec![line];
    r.by = Some(c.person.clone());
    r.approve = Some(true);
    r.via = Some(pigeon_approvals::Via::Passkey);
    r
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use p256::ecdsa::SigningKey;
    use p256::ecdsa::signature::Signer as _;
    use pigeon_identity_passkeys::redeem;
    use sha2::{Digest as _, Sha256};

    const X: &str = "home-a.example.test";
    const Y: &str = "home-a.example-b.test";
    const SPACE: &str = "home-a";

    /// A P-256 key's SubjectPublicKeyInfo, up to its point.
    const SPKI: [u8; 26] = [
        0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08,
        0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
    ];

    fn b64(b: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(b)
    }

    fn names() -> Vec<String> {
        vec![X.into(), Y.into()]
    }

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_slice(&[seed; 32]).unwrap()
    }

    fn point(k: &SigningKey) -> Vec<u8> {
        k.verifying_key()
            .to_encoded_point(false)
            .as_bytes()
            .to_vec()
    }

    fn data(rp_id: &str, count: u32) -> Vec<u8> {
        let mut d = Sha256::digest(rp_id.as_bytes()).to_vec();
        d.push(0x05);
        d.extend_from_slice(&count.to_be_bytes());
        d
    }

    fn stored(id: &str, person: &str, k: &SigningKey) -> Stored {
        Stored {
            credential: Credential {
                id: id.into(),
                person: person.into(),
                rp_id: X.into(),
                point: b64(&point(k)),
                sign_count: 0,
                origin: format!("https://{X}"),
            },
            added_ms: 0,
            how: "enrolment".into(),
        }
    }

    fn known() -> Known {
        Known {
            parties: console_parties(&names()).unwrap(),
            credentials: vec![
                stored("cred-a", "owner", &key(5)).credential,
                stored("cred-b", "person-b", &key(6)).credential,
            ],
        }
    }

    fn assertion(k: &SigningKey, id: &str, challenge: &str) -> Assertion {
        let client = serde_json::to_vec(&json!({
            "type": "webauthn.get", "challenge": challenge, "origin": format!("https://{X}"),
        }))
        .unwrap();
        let d = data(X, 1);
        let mut signed = d.clone();
        signed.extend_from_slice(&Sha256::digest(&client));
        let sig: p256::ecdsa::Signature = k.sign(&signed);
        Assertion {
            id: id.into(),
            client_data: b64(&client),
            authenticator_data: b64(&d),
            signature: b64(sig.to_der().as_bytes()),
        }
    }

    fn registration(rp_id: &str, origin: &str, challenge: &str) -> Registration {
        let client = serde_json::to_vec(&json!({
            "type": "webauthn.create", "challenge": challenge, "origin": origin,
        }))
        .unwrap();
        let mut spki = SPKI.to_vec();
        spki.extend_from_slice(&point(&key(9)));
        Registration {
            id: "cred-y".into(),
            client_data: b64(&client),
            authenticator_data: b64(&data(rp_id, 0)),
            public_key: b64(&spki),
            algorithm: -7,
        }
    }

    fn here() -> RelyingParty {
        RelyingParty::for_console(X, &format!("https://{X}")).unwrap()
    }

    fn there() -> RelyingParty {
        RelyingParty::for_console(Y, &format!("https://{Y}")).unwrap()
    }

    /// Step 1 as the host runs it, with the assertion `sign` makes; the state after.
    fn step_one(
        env: &Env,
        rp_id: &str,
        sign: impl Fn(&str) -> Assertion,
    ) -> Result<(Granted, State), Problems> {
        let (c, options) = begin(
            env,
            "owner",
            SPACE,
            &here(),
            &["cred-a".into()],
            rp_id,
            &names(),
        )?;
        assert_eq!(options["rpId"], X);
        let mut kept = Some(c.clone());
        let taken = redeem(
            &mut kept,
            &domain_purpose("owner", SPACE, rp_id),
            env.now_ms,
        )?;
        let body = DomainBody {
            rp_id: rp_id.into(),
            assertion: Some(sign(&taken)),
        };
        let wire: DomainBody =
            serde_json::from_value(serde_json::to_value(&body).unwrap()).unwrap();
        let g = finish(
            &known(),
            &wire,
            &taken,
            &format!("https://{X}"),
            "owner",
            &names(),
            [7; 20],
            env.now_ms,
        )?;
        let mut state: State = serde_json::from_str(super::super::STATE_EMPTY).unwrap();
        keep_grant(&mut state, g.grant.clone(), env.now_ms);
        Ok((g, state))
    }

    /// Step 2 as the host runs it on `rp`, the registration made for `made_for` on `origin`.
    fn step_two(
        env: &Env,
        state: &mut State,
        code: &str,
        rp: &RelyingParty,
        made_for: &str,
        origin: &str,
    ) -> Result<Stored, Problems> {
        let g = grant_open(state, code, rp, env.now_ms)?.clone();
        let (c, options) = grant_options(env, &g, rp, &["cred-a".into()]);
        assert_eq!(options["rp"]["id"], rp.id.as_str());
        let mut kept = Some(c.clone());
        let taken = redeem(&mut kept, &grant_purpose(&g), env.now_ms)?;
        grant_enrol(
            state,
            code,
            &registration(made_for, origin, &taken),
            &taken,
            rp,
            env.now_ms,
        )
    }

    #[test]
    fn signed_in_on_one_name_a_passkey_on_another() {
        let env = Env::test();
        let (g, mut state) = step_one(&env, Y, |c| assertion(&key(5), "cred-a", c)).unwrap();
        assert_eq!(g.verified.credential, "cred-a");
        assert_eq!(g.answer()["url"], format!("https://{Y}/"));
        let kept = serde_json::to_string(&state).unwrap();
        assert!(kept.contains(&g.grant.hash) && !kept.contains(&g.code.replace('-', "")));

        let s = step_two(
            &env,
            &mut state,
            &g.code,
            &there(),
            Y,
            &format!("https://{Y}"),
        )
        .unwrap();
        assert_eq!(s.credential.rp_id, Y);
        assert_eq!(s.credential.person, "owner");
        assert_eq!(s.how, "approved by cred-a");
        assert!(state.domain_grants.is_empty(), "spent");

        let r = added_record(&s);
        assert_eq!(r.kind, Kind::Decision);
        assert_eq!(r.by.as_deref(), Some("owner"));
        assert_eq!(r.via, Some(pigeon_approvals::Via::Passkey));
        assert!(
            r.line.contains(Y) && r.line.ends_with("approved by cred-a"),
            "{}",
            r.line
        );
        assert!(r.key(&audit_id("cred-y")).contains("-passkey-"));
    }

    #[test]
    fn a_grant_is_used_once_in_five_minutes_on_its_name() {
        let env = Env::test();
        let on_y = format!("https://{Y}");
        let (g, state) = step_one(&env, Y, |c| assertion(&key(5), "cred-a", c)).unwrap();

        let mut s = state.clone();
        step_two(&env, &mut s, &g.code, &there(), Y, &on_y).unwrap();
        assert_eq!(
            step_two(&env, &mut s, &g.code, &there(), Y, &on_y)
                .unwrap_err()
                .codes(),
            ["identity.passkeys.challenge"],
            "replayed"
        );

        let later = env.with_now(env.now_ms + DOMAIN_GRANT_TTL_MS);
        let mut s = state.clone();
        assert_eq!(
            step_two(&later, &mut s, &g.code, &there(), Y, &on_y)
                .unwrap_err()
                .codes(),
            ["identity.passkeys.challenge"],
            "expired"
        );

        let mut s = state.clone();
        assert_eq!(
            step_two(&env, &mut s, &g.code, &here(), X, &format!("https://{X}"))
                .unwrap_err()
                .codes(),
            ["identity.passkeys.rp"],
            "opened on another name"
        );
        let mut s = state.clone();
        assert_eq!(
            step_two(&env, &mut s, &g.code, &there(), X, &on_y)
                .unwrap_err()
                .codes(),
            ["identity.passkeys.rp"],
            "made for the wrong RP ID"
        );
        assert_eq!(
            s.domain_grants.len(),
            1,
            "a refused enrolment spends nothing"
        );
    }

    #[test]
    fn refused_approvals() {
        let env = Env::test();
        let others = step_one(&env, Y, |c| assertion(&key(6), "cred-b", c)).unwrap_err();
        assert_eq!(
            others.codes(),
            ["identity.passkeys.credential"],
            "another person's"
        );
        let outside = step_one(&env, "rough-pear.example.test", |c| {
            assertion(&key(5), "cred-a", c)
        })
        .unwrap_err();
        assert_eq!(
            outside.codes(),
            ["identity.passkeys.rp"],
            "not a console name"
        );
        let same = step_one(&env, X, |c| assertion(&key(5), "cred-a", c)).unwrap_err();
        assert_eq!(
            same.codes(),
            ["identity.passkeys.rp"],
            "the name signed in on"
        );
        let none = begin(&env, "owner", SPACE, &here(), &[], Y, &names()).unwrap_err();
        assert_eq!(none.codes(), ["identity.passkeys.credential"], "no passkey");
        let unsigned = finish(
            &known(),
            &DomainBody {
                rp_id: Y.into(),
                assertion: None,
            },
            "c",
            &format!("https://{X}"),
            "owner",
            &names(),
            [7; 20],
            env.now_ms,
        )
        .unwrap_err();
        assert_eq!(unsigned.codes(), ["identity.passkeys.credential"]);
        let nobody = finish(
            &Known {
                credentials: Vec::new(),
                ..known()
            },
            &DomainBody {
                rp_id: Y.into(),
                assertion: Some(assertion(&key(5), "cred-a", "c")),
            },
            "c",
            &format!("https://{X}"),
            "owner",
            &names(),
            [7; 20],
            env.now_ms,
        )
        .unwrap_err();
        assert_eq!(
            nobody.codes(),
            ["identity.passkeys.credential"],
            "no passkey kept"
        );
    }

    #[test]
    fn the_state_before_grants_reads_and_writes_alike() {
        let before = r#"{"enrol_used":["0f0f"]}"#;
        let s: State = serde_json::from_str(before).unwrap();
        assert!(s.domain_grants.is_empty());
        assert_eq!(serde_json::to_string(&s).unwrap(), before);
        let s: State = serde_json::from_str(super::super::STATE_EMPTY).unwrap();
        assert_eq!(s, State::default());
    }

    #[test]
    fn the_page_offers_the_other_names() {
        let keys = [stored("cred-a", "owner", &key(5))];
        assert_eq!(
            super::super::passkeys_section_on(&keys, "cred-a", &[], 0),
            super::super::passkeys_section(&keys, "cred-a", 0)
        );
        let h = super::super::passkeys_section_on(&keys, "cred-a", &[Y.into()], 0);
        assert!(h.contains(&format!("data-passkey-domain=\"{Y}\"")));
        assert!(h.contains("<th>Name</th>") && h.contains(&format!("<td>{X}</td>")));
        assert!(h.contains("id=\"passkey-domain-code\""));
        assert!(
            super::super::SCRIPT.contains(DOMAIN_BEGIN)
                && super::super::SCRIPT.contains(DOMAIN_FINISH)
        );
    }
}
