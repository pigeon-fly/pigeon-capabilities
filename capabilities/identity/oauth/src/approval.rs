//! An approval across platforms, pure: how the owner of a space on one platform approves (or
//! refuses) a change waiting on another, whose approver set names them as a party
//! (`owner:<space>@<platform>`; design.md, "Approver sets", open questions 10 and 14).
//!
//! The person approves on their own platform, with their passkey there, the digest the other
//! platform's approval card shows. Their platform then vouches for it with an assertion: a JWT
//! signed ES256 with the same key its `[[trust]]` row names for the token exchange, but of its
//! own type, so neither can stand in for the other:
//!
//! ```json
//! {"alg": "ES256", "typ": "pigeon-approval+jwt", "kid": "k1"}
//! {"iss": "https://platform-b.example.test",   the approver's platform
//!  "aud": "https://example.test",              the platform the approval waits on
//!  "sub": "person-b",                          the person, as their platform names them
//!  "space": "home-b",                          the space whose owner they are, on the issuer's
//!  "target": "tenant-a",                       the space the change is to, on the audience's
//!  "approval": "…",                            the approval's id there
//!  "digest": "v1:…",                           the digest they approved
//!  "approve": true,                            or false: a refusal
//!  "passkey": true,                            approved with a passkey (a refusal may not be)
//!  "iat": 1796378400, "exp": 1796378700, "jti": "…"}
//! ```
//!
//! The destination checks it ([`check`]) as it checks an exchange's assertion: a trusted
//! issuer, one of its keys, ES256, a signature that verifies, this platform as audience, at
//! most [`MAX_LIFETIME_S`] long and in time, an unseen `jti`, ids where ids belong; and an
//! approval only with a passkey. What it approves is then the approvals' to decide
//! (`approvals.core`, `Approval::decide_remote`): that the approval is this one, the digest
//! is its digest, and the party is one its set still needs. Only the issuer signs that the
//! person holds the party; the destination trusts the issuer for it, as the trust row says.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use pigeon_kit::address::valid_space_id;
use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::exchange::{Header, MAX_LIFETIME_S, SKEW_S, Trusted, b64, opaque, refuse, verify_es256};

/// An approval assertion's `typ`: never `JWT`, so it is never taken for a call's assertion.
pub const TYP: &str = "pigeon-approval+jwt";

/// The longest a digest may be.
const MAX_DIGEST: usize = 256;

/// An approval assertion's claims.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claims {
    pub iss: String,
    pub aud: String,
    /// The person, as the issuer names them.
    pub sub: String,
    /// The space they own, on the issuer's platform.
    pub space: String,
    /// The space the change is to, on the audience's platform.
    pub target: String,
    /// The approval's id on the audience's platform.
    pub approval: String,
    /// The digest approved.
    pub digest: String,
    /// An approval, or a refusal.
    pub approve: bool,
    /// Whether the person used their passkey: an approval needs it.
    pub passkey: bool,
    pub iat: i64,
    pub exp: i64,
    pub jti: String,
}

/// What the person decided, before it is signed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    /// The person, as this (the issuing) platform names them.
    pub person: String,
    /// The space they own here.
    pub space: String,
    /// The space the change is to, on the other platform.
    pub target: String,
    /// The approval's id there.
    pub approval: String,
    /// The digest its card shows.
    pub digest: String,
    pub approve: bool,
    pub passkey: bool,
}

impl Claims {
    /// The claims for `decision`, issued by `issuer` (this platform's) for `audience` (the
    /// other's) now, for [`MAX_LIFETIME_S`], with a `jti` from the [`Env`].
    pub fn new(env: &Env, issuer: &str, audience: &str, decision: &Decision) -> Self {
        let iat = env.now_ms.div_euclid(1000);
        Claims {
            iss: issuer.into(),
            aud: audience.into(),
            sub: decision.person.clone(),
            space: decision.space.clone(),
            target: decision.target.clone(),
            approval: decision.approval.clone(),
            digest: decision.digest.clone(),
            approve: decision.approve,
            passkey: decision.passkey,
            iat,
            exp: iat + MAX_LIFETIME_S,
            jti: b64(&env.bytes::<16>("identity.oauth.approval.jti")),
        }
    }
}

fn header(kid: &str) -> Header {
    Header {
        alg: "ES256".into(),
        typ: Some(TYP.into()),
        kid: kid.into(),
    }
}

/// The text a signature covers: base64url(header) `.` base64url(claims).
pub fn signing_input(kid: &str, claims: &Claims) -> String {
    let h = serde_json::to_vec(&header(kid)).unwrap_or_default();
    let c = serde_json::to_vec(claims).unwrap_or_default();
    format!("{}.{}", b64(&h), b64(&c))
}

/// The assertion: `claims` signed ES256 (RFC 6979, deterministic) with the platform's 32-byte
/// P-256 `secret`, the key its trust rows name. An approval without a passkey is refused here
/// too, so a host never signs what the other side must refuse.
pub fn sign(secret: &[u8], kid: &str, claims: &Claims) -> Result<String, Problems> {
    if claims.approve && !claims.passkey {
        return Err(no_passkey());
    }
    let key = SigningKey::from_slice(secret)
        .map_err(|_| refuse(codes::APPROVAL_MALFORMED, "the secret is not a P-256 key"))?;
    let input = signing_input(kid, claims);
    let sig: Signature = key.sign(input.as_bytes());
    Ok(format!("{input}.{}", b64(&sig.to_bytes())))
}

fn no_passkey() -> Problems {
    refuse(
        codes::APPROVAL_PASSKEY,
        "an approval across platforms takes the person's passkey; signed in, they may only refuse",
    )
}

fn malformed(why: &str) -> Problems {
    refuse(
        codes::APPROVAL_MALFORMED,
        format!("this is not an approval: {why}"),
    )
}

/// What the destination knows when it checks an approval.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Expect {
    /// This platform's issuer: the audience an approval must name.
    pub audience: String,
    /// The platforms the home space trusts. None: approvals from elsewhere are off.
    pub trusted: Vec<Trusted>,
    /// The `jti`s seen and not yet expired.
    pub seen: Vec<String>,
}

/// A checked approval: who decided what, from which platform and space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verified {
    /// The approver's platform, as its trust row names it.
    pub platform: String,
    /// The person, as their platform names them.
    pub person: String,
    /// The space they own there.
    pub space: String,
    /// The space here the change is to.
    pub target: String,
    pub approval: String,
    pub digest: String,
    pub approve: bool,
    pub passkey: bool,
    /// The assertion's id, kept by the host until `jti_until_ms`.
    pub jti: String,
    pub jti_until_ms: i64,
}

/// Every check the destination makes before an approval reaches the approvals (see the
/// module).
pub fn check(jwt: &str, expect: &Expect, now_ms: i64) -> Result<Verified, Problems> {
    if expect.trusted.is_empty() {
        return Err(refuse(
            codes::EXCHANGE_UNTRUSTED,
            "approvals from other platforms are taken only from trusted ones, and none is trusted",
        ));
    }
    let parts: Vec<&str> = jwt.split('.').collect();
    let [h, c, s] = parts.as_slice() else {
        return Err(malformed("not three parts"));
    };
    let part = |p: &str, what: &str| {
        URL_SAFE_NO_PAD
            .decode(p)
            .map_err(|_| malformed(&format!("its {what} is not base64url")))
    };
    let head: Header = serde_json::from_slice(&part(h, "header")?)
        .map_err(|_| malformed("its header is not one"))?;
    if head.typ.as_deref() != Some(TYP) {
        return Err(malformed(&format!("its type is not {TYP}")));
    }
    let claims: Claims = serde_json::from_slice(&part(c, "claims")?)
        .map_err(|e| malformed(&format!("its claims do not read ({e})")))?;
    let signature = part(s, "signature")?;

    // Whose: a trusted platform, one of its keys, ES256, a signature that verifies.
    let Some(platform) = expect.trusted.iter().find(|t| t.issuer == claims.iss) else {
        return Err(Problems::one(
            Problem::error(
                codes::EXCHANGE_UNTRUSTED,
                format!("{} is not a platform this one trusts", claims.iss),
            )
            .with("issuer", claims.iss.as_str()),
        ));
    };
    verify_es256(
        platform,
        &head.alg,
        &head.kid,
        &format!("{h}.{c}"),
        &signature,
    )?;

    // For whom: this platform.
    if claims.aud != expect.audience {
        return Err(Problems::one(
            Problem::error(
                codes::INVALID_TARGET,
                format!(
                    "the approval is for {}, not this platform ({})",
                    claims.aud, expect.audience
                ),
            )
            .with("audience", claims.aud.as_str()),
        ));
    }

    // When: in time, short, once.
    let now = now_ms.div_euclid(1000);
    if claims.exp <= claims.iat
        || claims.exp - claims.iat > MAX_LIFETIME_S
        || claims.iat > now + SKEW_S
    {
        return Err(refuse(
            codes::EXCHANGE_EXPIRED,
            format!("an approval lives at most {MAX_LIFETIME_S} seconds and is not issued ahead"),
        ));
    }
    if claims.exp <= now {
        return Err(refuse(
            codes::EXCHANGE_EXPIRED,
            format!("the approval expired {} seconds ago", now - claims.exp),
        ));
    }
    if !opaque(&claims.jti) {
        return Err(malformed("its jti is not an id"));
    }
    if expect.seen.contains(&claims.jti) {
        return Err(Problems::one(
            Problem::error(codes::EXCHANGE_REPLAYED, "the approval was used already")
                .with("jti", claims.jti.as_str()),
        ));
    }

    // Who, where and what: ids, spaces, a digest; a passkey to approve.
    if !opaque(&claims.sub) {
        return Err(malformed("its subject is not a person's id"));
    }
    if !valid_space_id(&claims.space) || !valid_space_id(&claims.target) {
        return Err(malformed("its space and target are space ids"));
    }
    if !opaque(&claims.approval) {
        return Err(malformed("its approval is not an id"));
    }
    if claims.digest.is_empty()
        || claims.digest.len() > MAX_DIGEST
        || !claims.digest.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(malformed("its digest is not one"));
    }
    if claims.approve && !claims.passkey {
        return Err(no_passkey());
    }
    Ok(Verified {
        platform: platform.platform.clone(),
        person: claims.sub,
        space: claims.space,
        target: claims.target,
        approval: claims.approval,
        digest: claims.digest,
        approve: claims.approve,
        passkey: claims.passkey,
        jti: claims.jti,
        jti_until_ms: claims.exp.saturating_mul(1000),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exchange::Key;

    /// The exchange's fixture key: the SHA-256 of `fixture platform-b k1`. Never a real one's.
    const SECRET: &str = "b04ef12b2ea2701da76faf5e777e2ff465d02b712689f248c4ab7d83a405fca4";
    const PUBLIC: &str =
        "BJqZivj_I0AisOMo6Zvfju7ZHcwg1yTw35QgJkA1tdyH_DHAjCq4SfEDmFZi4F6jLSJRSnPJnX1ib0OWg4zRpiY";

    fn secret() -> Vec<u8> {
        (0..SECRET.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&SECRET[i..i + 2], 16).unwrap_or(0))
            .collect()
    }

    fn expect() -> Expect {
        Expect {
            audience: "https://example.test".into(),
            trusted: vec![Trusted {
                platform: "platform-b.example.test".into(),
                issuer: "https://platform-b.example.test".into(),
                keys: vec![Key {
                    kid: "k1".into(),
                    public: PUBLIC.into(),
                }],
            }],
            seen: Vec::new(),
        }
    }

    fn decision() -> Decision {
        Decision {
            person: "person-b".into(),
            space: "home-b".into(),
            target: "tenant-a".into(),
            approval: "a1b2c3".into(),
            digest: "v1:00ff".into(),
            approve: true,
            passkey: true,
        }
    }

    fn claims(env: &Env) -> Claims {
        Claims::new(
            env,
            "https://platform-b.example.test",
            "https://example.test",
            &decision(),
        )
    }

    fn codes_of(r: Result<Verified, Problems>) -> Vec<String> {
        r.expect_err("refused")
            .codes()
            .into_iter()
            .map(|c| c.to_string())
            .collect()
    }

    #[test]
    fn a_signed_approval_checks_out() {
        let env = Env::test();
        let jwt = sign(&secret(), "k1", &claims(&env)).expect("signed");
        let v = check(&jwt, &expect(), env.now_ms).expect("checked");
        assert_eq!(v.platform, "platform-b.example.test");
        assert_eq!(v.person, "person-b");
        assert_eq!(v.space, "home-b");
        assert_eq!(v.target, "tenant-a");
        assert_eq!(v.approval, "a1b2c3");
        assert_eq!(v.digest, "v1:00ff");
        assert!(v.approve && v.passkey);
    }

    #[test]
    fn untrusted_replayed_late_or_for_elsewhere_is_refused() {
        let env = Env::test();
        let jwt = sign(&secret(), "k1", &claims(&env)).expect("signed");
        let mut e = expect();
        e.trusted[0].issuer = "https://platform-c.example.test".into();
        assert_eq!(
            codes_of(check(&jwt, &e, env.now_ms)),
            ["identity.oauth.exchange.untrusted"]
        );
        let mut e = expect();
        e.audience = "https://other.example.test".into();
        assert_eq!(
            codes_of(check(&jwt, &e, env.now_ms)),
            ["identity.oauth.invalid_target"]
        );
        let mut e = expect();
        e.seen = vec![claims(&env).jti];
        assert_eq!(
            codes_of(check(&jwt, &e, env.now_ms)),
            ["identity.oauth.exchange.replayed"]
        );
        assert_eq!(
            codes_of(check(&jwt, &expect(), env.now_ms + 301_000)),
            ["identity.oauth.exchange.expired"]
        );
        assert_eq!(
            codes_of(check(&jwt, &Expect::default(), env.now_ms)),
            ["identity.oauth.exchange.untrusted"]
        );
    }

    #[test]
    fn a_changed_claim_breaks_the_signature() {
        let env = Env::test();
        let jwt = sign(&secret(), "k1", &claims(&env)).expect("signed");
        let mut c = claims(&env);
        c.digest = "v1:11ee".into();
        let forged = signing_input("k1", &c);
        let sig = jwt.rsplit('.').next().unwrap_or_default();
        assert_eq!(
            codes_of(check(&format!("{forged}.{sig}"), &expect(), env.now_ms)),
            ["identity.oauth.exchange.signature"]
        );
    }

    #[test]
    fn approving_takes_a_passkey_and_refusing_does_not() {
        let env = Env::test();
        let mut c = claims(&env);
        c.passkey = false;
        assert_eq!(
            sign(&secret(), "k1", &c).expect_err("refused").codes(),
            ["identity.oauth.approval.passkey"]
        );
        c.approve = false;
        let jwt = sign(&secret(), "k1", &c).expect("a refusal signs");
        let v = check(&jwt, &expect(), env.now_ms).expect("checked");
        assert!(!v.approve && !v.passkey);
    }

    #[test]
    fn an_approval_and_a_calls_assertion_never_stand_in_for_each_other() {
        let env = Env::test();
        let approval = sign(&secret(), "k1", &claims(&env)).expect("signed");
        assert_eq!(
            crate::exchange::read(&approval)
                .expect_err("not a call's assertion")
                .codes(),
            ["identity.oauth.exchange.malformed"]
        );
        let call = crate::exchange::Claims::new(
            &env,
            "https://platform-b.example.test",
            "https://example.test",
            "person-b",
            "app-a",
            "home-b",
            "tenant-a",
            &["cloud.tokens.status".to_owned()],
        );
        let assertion = crate::exchange::sign(&secret(), "k1", &call).expect("signed");
        assert_eq!(
            codes_of(check(&assertion, &expect(), env.now_ms)),
            ["identity.oauth.approval.malformed"]
        );
    }
}
