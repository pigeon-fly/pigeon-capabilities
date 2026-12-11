//! A passkey on another console name (plan.md L4, "A passkey on a new console domain"): a
//! space's console answers on several names, each its own RP ID, and a person who has a
//! passkey on one enrols one on another, approved with the passkey they have.
//!
//! A browser asserts for an RP ID only on an origin within it, and creates for one only there,
//! so the ceremony is two steps on two origins:
//!
//! 1. **On the name the person is signed in on** (`X`), their passkey there approves "a passkey
//!    on `Y` for this person" ([`domain_purpose`]: the person, the space and `Y`). That assertion
//!    ([`approve`]) is turned into a **grant** ([`grant`]): a one-time code like the first
//!    passkey's enrolment code (160 bits, base32), bound to the person and to `Y`, kept only by
//!    its hash, for [`DOMAIN_GRANT_TTL_MS`] (5 minutes).
//! 2. **On `Y`**, the gate's enrolment form takes the code ([`open_grant`]): the creation
//!    challenge's purpose names the grant ([`grant_purpose`]), the new passkey is registered for
//!    the grant's person on `Y` alone ([`enrol_with`]), and the grant is spent ([`spend`]), so one
//!    approval adds one passkey on one name.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::challenge::{CHALLENGE_TTL_MS, purpose, write_digest};
use crate::codes;
use crate::enrol::{base32, code_hash};
use crate::rp::{Known, RelyingParty};
use crate::webauthn::{Assertion, Credential, Registration, Verified, assert, register};

/// The action of the approval: never another write's, so no other challenge answers it.
pub const ADD_DOMAIN: &str = "passkey-domain";

/// How long a grant may be used on the other name: 5 minutes.
pub const DOMAIN_GRANT_TTL_MS: i64 = CHALLENGE_TTL_MS;

fn refuse(code: pigeon_kit::Code, why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(code, why))
}

/// The challenge purpose of the approval on the name signed in on: `person` of `space` adds a
/// passkey on `rp_id` (`console:write:passkey-domain:v1:…`).
pub fn domain_purpose(person: &str, space: &str, rp_id: &str) -> String {
    let d = write_digest(
        ADD_DOMAIN,
        person,
        &json!({"space": space}),
        &json!({"rp_id": rp_id}),
        None,
    );
    purpose(ADD_DOMAIN, &d)
}

/// Whether `target` is a name a passkey may be added on from `here`: one of the space's
/// console names (`allowed`), and not `here` itself (a passkey on the same name is added there
/// in one step).
pub fn check_target(target: &str, here: &str, allowed: &[String]) -> Result<(), Problems> {
    if !allowed.iter().any(|a| a == target) {
        return Err(Problems::one(
            Problem::error(
                codes::RP,
                format!("{target} is not one of the space's console names"),
            )
            .with("rp_id", target),
        ));
    }
    if target == here {
        return Err(refuse(
            codes::RP,
            format!("{target} is the name signed in on: add the passkey there"),
        ));
    }
    Ok(())
}

/// The approval checked: `target` is one of `allowed` and not the name the assertion comes
/// from; `person` has a passkey; the assertion is by one of `person`'s passkeys, its relying
/// party lists `origin` exactly, answering `challenge` (taken for [`domain_purpose`]).
pub fn approve(
    known: &Known,
    a: &Assertion,
    challenge: &str,
    origin: &str,
    person: &str,
    target: &str,
    allowed: &[String],
) -> Result<Verified, Problems> {
    let here = known
        .party_of_origin(origin)
        .map(|p| p.id.as_str())
        .unwrap_or_default();
    check_target(target, here, allowed)?;
    if known.of_person(person).next().is_none() {
        return Err(refuse(
            codes::CREDENTIAL,
            format!("{person} has no passkey to approve with"),
        ));
    }
    let (credential, rp) = known.for_assertion(&a.id, origin, Some(person))?;
    assert(a, credential, challenge, rp)
}

/// A grant as the console keeps it: the code's hash, whose it is, the one name it adds a
/// passkey on, the passkey that approved it, and when it ends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainGrant {
    /// Hex SHA-256 of the code's normal form ([`code_hash`]).
    pub hash: String,
    pub person: String,
    /// The console name the new passkey is for.
    pub rp_id: String,
    /// The credential whose assertion approved it.
    pub approved_by: String,
    pub expires_ms: i64,
}

/// A new grant from 20 random bytes for what `v` approved, a passkey on `rp_id`: the code (in
/// groups of four, shown once) and what is kept.
pub fn grant(random: [u8; 20], v: &Verified, rp_id: &str, now_ms: i64) -> (String, DomainGrant) {
    let code = base32(&random);
    let grouped = code
        .as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("-");
    let g = DomainGrant {
        hash: code_hash(&code).unwrap_or_default(),
        person: v.person.clone(),
        rp_id: rp_id.to_owned(),
        approved_by: v.credential.clone(),
        expires_ms: now_ms + DOMAIN_GRANT_TTL_MS,
    };
    (grouped, g)
}

/// The live grant `code` names among `grants`, for a passkey on `rp_id`: refused when no grant
/// has its hash (never issued, or spent), when it has expired, or when it is for another name.
pub fn open_grant<'a>(
    grants: &'a [DomainGrant],
    code: &str,
    rp_id: &str,
    now_ms: i64,
) -> Result<&'a DomainGrant, Problems> {
    let h = code_hash(code).ok_or_else(|| refuse(codes::CHALLENGE, "not a code"))?;
    let g = grants
        .iter()
        .find(|g| g.hash == h)
        .ok_or_else(|| refuse(codes::CHALLENGE, "no such grant: used, or never given"))?;
    if g.expires_ms <= now_ms {
        return Err(refuse(codes::CHALLENGE, "the grant has expired"));
    }
    if g.rp_id != rp_id {
        return Err(refuse(
            codes::RP,
            format!("the grant is for {}, not {rp_id}", g.rp_id),
        ));
    }
    Ok(g)
}

/// The purpose of the creation challenge on the grant's name: the grant and its name, so a
/// challenge issued for one grant answers no other.
pub fn grant_purpose(g: &DomainGrant) -> String {
    format!("console:enrol-domain:{}:{}", g.rp_id, g.hash)
}

/// The new passkey, for the grant's person on its name: `rp` must be the grant's relying
/// party, and the registration answers `challenge` (taken for [`grant_purpose`]) on one of
/// its origins.
pub fn enrol_with(
    g: &DomainGrant,
    r: &Registration,
    challenge: &str,
    rp: &RelyingParty,
) -> Result<Credential, Problems> {
    if rp.id != g.rp_id {
        return Err(refuse(
            codes::RP,
            format!("the grant is for {}, not {}", g.rp_id, rp.id),
        ));
    }
    register(r, challenge, rp, &g.person)
}

/// Takes the grant with hash `hash` out of `grants` at `now_ms`, once: gone after, and every
/// expired grant with it. None when it is not there or has expired.
pub fn spend(grants: &mut Vec<DomainGrant>, hash: &str, now_ms: i64) -> Option<DomainGrant> {
    let at = grants.iter().position(|g| g.hash == hash);
    let taken = at.map(|i| grants.remove(i));
    grants.retain(|g| g.expires_ms > now_ms);
    taken.filter(|g| g.expires_ms > now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::challenge::{issue, redeem};
    use crate::webauthn::{SPKI_PREFIX, b64url};
    use p256::ecdsa::SigningKey;
    use p256::ecdsa::signature::Signer as _;
    use pigeon_kit::Env;
    use sha2::{Digest as _, Sha256};

    const X: &str = "home-a.example.test";
    const Y: &str = "home-a.example-b.test";

    fn names() -> Vec<String> {
        vec![X.into(), Y.into()]
    }

    fn party(name: &str) -> RelyingParty {
        RelyingParty::for_console(name, &format!("https://{name}")).unwrap()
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

    fn credential(id: &str, person: &str, rp_id: &str, k: &SigningKey) -> Credential {
        Credential {
            id: id.into(),
            person: person.into(),
            rp_id: rp_id.into(),
            point: b64url(&point(k)),
            sign_count: 0,
            origin: format!("https://{rp_id}"),
        }
    }

    fn data(rp_id: &str, count: u32) -> Vec<u8> {
        let mut d = Sha256::digest(rp_id.as_bytes()).to_vec();
        d.push(0x05);
        d.extend_from_slice(&count.to_be_bytes());
        d
    }

    /// The browser's assertion with `k` as passkey `id`, for `rp_id`, on `origin`.
    fn assertion(
        k: &SigningKey,
        id: &str,
        rp_id: &str,
        origin: &str,
        challenge: &str,
    ) -> Assertion {
        let client = serde_json::to_vec(&json!({
            "type": "webauthn.get", "challenge": challenge, "origin": origin,
        }))
        .unwrap();
        let d = data(rp_id, 1);
        let mut signed = d.clone();
        signed.extend_from_slice(&Sha256::digest(&client));
        let sig: p256::ecdsa::Signature = k.sign(&signed);
        Assertion {
            id: id.into(),
            client_data: b64url(&client),
            authenticator_data: b64url(&d),
            signature: b64url(sig.to_der().as_bytes()),
        }
    }

    /// The browser's new passkey `id` with `k`, for `rp_id`, on `origin`.
    fn registration(
        k: &SigningKey,
        id: &str,
        rp_id: &str,
        origin: &str,
        challenge: &str,
    ) -> Registration {
        let client = serde_json::to_vec(&json!({
            "type": "webauthn.create", "challenge": challenge, "origin": origin,
        }))
        .unwrap();
        let mut spki = SPKI_PREFIX.to_vec();
        spki.extend_from_slice(&point(k));
        Registration {
            id: id.into(),
            client_data: b64url(&client),
            authenticator_data: b64url(&data(rp_id, 0)),
            public_key: b64url(&spki),
            algorithm: crate::ES256,
        }
    }

    fn known() -> Known {
        Known {
            parties: vec![party(X), party(Y)],
            credentials: vec![
                credential("cred-a", "owner", X, &key(5)),
                credential("cred-b", "person-b", X, &key(6)),
            ],
        }
    }

    /// Step 1: the owner's passkey on X approves a passkey on Y.
    fn approved(env: &Env) -> Verified {
        let c = issue(env, &domain_purpose("owner", "home-a", Y));
        let a = assertion(&key(5), "cred-a", X, &format!("https://{X}"), &c.challenge);
        let mut stored = Some(c.clone());
        let ch = redeem(
            &mut stored,
            &domain_purpose("owner", "home-a", Y),
            env.now_ms,
        )
        .unwrap();
        approve(
            &known(),
            &a,
            &ch,
            &format!("https://{X}"),
            "owner",
            Y,
            &names(),
        )
        .unwrap()
    }

    #[test]
    fn approved_on_one_name_enrolled_on_another() {
        let env = Env::test();
        let v = approved(&env);
        assert_eq!(v.credential, "cred-a");
        let (code, g) = grant([7; 20], &v, Y, env.now_ms);
        assert_eq!(g.expires_ms, env.now_ms + DOMAIN_GRANT_TTL_MS);
        assert!(!format!("{g:?}").contains(&code.replace('-', "")));
        let mut grants = vec![g.clone()];

        let open = open_grant(&grants, &code.to_lowercase(), Y, env.now_ms).unwrap();
        let c = issue(&env, &grant_purpose(open));
        let r = registration(&key(9), "cred-y", Y, &format!("https://{Y}"), &c.challenge);
        let new = enrol_with(open, &r, &c.challenge, &party(Y)).unwrap();
        assert_eq!((new.person.as_str(), new.rp_id.as_str()), ("owner", Y));
        assert_eq!(spend(&mut grants, &g.hash, env.now_ms), Some(g.clone()));
        assert_eq!(
            open_grant(&grants, &code, Y, env.now_ms)
                .unwrap_err()
                .codes(),
            ["identity.passkeys.challenge"],
            "replayed"
        );
        assert_eq!(spend(&mut grants, &g.hash, env.now_ms), None);
    }

    #[test]
    fn the_approval_binds_the_person_space_and_name() {
        let p = domain_purpose("owner", "home-a", Y);
        assert!(p.starts_with("console:write:passkey-domain:v1:"));
        assert_ne!(domain_purpose("owner", "home-a", X), p);
        assert_ne!(domain_purpose("owner", "rough-pear", Y), p);
        assert_ne!(domain_purpose("person-b", "home-a", Y), p);
        let env = Env::test();
        let mut stored = Some(issue(&env, &domain_purpose("owner", "home-a", X)));
        assert!(redeem(&mut stored, &p, env.now_ms).is_err(), "another name");
    }

    #[test]
    fn refused_approvals() {
        let env = Env::test();
        let ch = issue(&env, "x").challenge;
        let on_x = format!("https://{X}");
        let a = assertion(&key(5), "cred-a", X, &on_x, &ch);
        let not_allowed = approve(
            &known(),
            &a,
            &ch,
            &on_x,
            "owner",
            "rough-pear.example.test",
            &names(),
        );
        assert_eq!(not_allowed.unwrap_err().codes(), ["identity.passkeys.rp"]);
        let same = approve(&known(), &a, &ch, &on_x, "owner", X, &names());
        assert_eq!(same.unwrap_err().codes(), ["identity.passkeys.rp"]);
        let nobody = approve(&known(), &a, &ch, &on_x, "person-c", Y, &names());
        assert_eq!(
            nobody.unwrap_err().codes(),
            ["identity.passkeys.credential"]
        );
        let b = assertion(&key(6), "cred-b", X, &on_x, &ch);
        let others = approve(&known(), &b, &ch, &on_x, "owner", Y, &names());
        assert_eq!(
            others.unwrap_err().codes(),
            ["identity.passkeys.credential"]
        );
        let forged = assertion(&key(6), "cred-a", X, &on_x, &ch);
        let forged = approve(&known(), &forged, &ch, &on_x, "owner", Y, &names());
        assert_eq!(forged.unwrap_err().codes(), ["identity.passkeys.signature"]);
    }

    #[test]
    fn refused_grants() {
        let env = Env::test();
        let v = approved(&env);
        let (code, g) = grant([7; 20], &v, Y, env.now_ms);
        let grants = vec![g.clone()];
        assert_eq!(
            open_grant(&grants, &code, X, env.now_ms)
                .unwrap_err()
                .codes(),
            ["identity.passkeys.rp"],
            "another name"
        );
        assert_eq!(
            open_grant(&grants, &code, Y, g.expires_ms)
                .unwrap_err()
                .codes(),
            ["identity.passkeys.challenge"],
            "expired"
        );
        let mut later = grants.clone();
        assert_eq!(spend(&mut later, &g.hash, g.expires_ms), None);
        assert!(later.is_empty(), "an expired grant is dropped");
        let (other, _) = grant([8; 20], &v, Y, env.now_ms);
        assert!(open_grant(&grants, &other, Y, env.now_ms).is_err());

        let c = issue(&env, &grant_purpose(&g));
        let on_x = registration(&key(9), "cred-y", X, &format!("https://{X}"), &c.challenge);
        assert_eq!(
            enrol_with(&g, &on_x, &c.challenge, &party(X))
                .unwrap_err()
                .codes(),
            ["identity.passkeys.rp"],
            "made for the wrong RP ID"
        );
        let wrong_rp = registration(&key(9), "cred-y", X, &format!("https://{Y}"), &c.challenge);
        assert_eq!(
            enrol_with(&g, &wrong_rp, &c.challenge, &party(Y))
                .unwrap_err()
                .codes(),
            ["identity.passkeys.rp"],
            "the authenticator answered for another RP ID"
        );
        let (_, g2) = grant([8; 20], &v, Y, env.now_ms);
        assert_ne!(grant_purpose(&g2), grant_purpose(&g));
    }
}
