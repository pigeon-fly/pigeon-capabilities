//! A proposer key issued across platforms, pure: how the owner of a space on one platform
//! issues (or revokes) a proposer key for a space on another, whose approvers name them
//! (`owner:<space>@<platform>`). Anyone who may approve that space's proposals may issue its
//! proposer keys.
//!
//! Only the key's hash crosses: the command line makes the key and keeps it, the owner pastes
//! its hash into their own console, confirms with their passkey there, and their platform
//! vouches for it with an assertion: a JWT signed ES256 with the key its `[[trust]]` row
//! names, of its own type, so neither a call's assertion nor an approval can stand in for it,
//! nor it for them:
//!
//! ```json
//! {"alg": "ES256", "typ": "pigeon-proposer+jwt", "kid": "k1"}
//! {"iss": "https://platform-b.example.test",   the owner's platform
//!  "aud": "https://example.test",              the platform the key is for
//!  "sub": "person-b",                          the person, as their platform names them
//!  "space": "home-b",                          the space whose owner they are, on the issuer's
//!  "target": "tenant-a",                       the space the key proposes to, on the audience's
//!  "key_hash": "…",                            the key's SHA-256, 64 lowercase hex; to revoke,
//!                                              its id: the hash's first 12 hex characters
//!  "label": "laptop",                          at most 60 characters, no control characters
//!  "expires_ms": 1804154400000,                when the key ends, at most 90 days on (to the
//!                                              second); 0 to revoke
//!  "revoke": false,                            or true: the key named by its id ends
//!  "passkey": true,                            always: a key is issued or revoked with one
//!  "iat": 1796378400, "exp": 1796378700, "jti": "…"}
//! ```
//!
//! The destination checks it ([`check`]) as it checks an approval: a trusted issuer, one of
//! its keys, ES256, a signature that verifies, this platform as audience, at most
//! [`MAX_LIFETIME_S`] long and in time, an unseen `jti`, ids where ids belong, a passkey; then
//! the key, the label and the expiry. Whether the person may issue keys for the target (the
//! host's approvers) is the destination's to decide; only the issuer signs that the person
//! holds the party.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use pigeon_kit::address::valid_space_id;
use pigeon_kit::{Code, Env, Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::exchange::{Header, MAX_LIFETIME_S, SKEW_S, Trusted, b64, opaque, refuse, verify_es256};

/// A proposer assertion's `typ`: never `JWT` nor an approval's.
pub const TYP: &str = "pigeon-proposer+jwt";

/// The longest a proposer key lives: 90 days, from the assertion's `iat`.
pub const MAX_TTL_MS: i64 = 90 * 24 * 60 * 60 * 1000;

/// The longest a label is, in characters.
pub const MAX_LABEL: usize = 60;

/// How many hex characters of the hash a key's id is: what a console shows, and what a
/// revocation names.
pub const ID_LEN: usize = 12;

/// A label as kept: control characters dropped, at most [`MAX_LABEL`] characters.
pub fn clean_label(label: &str) -> String {
    label
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_LABEL)
        .collect()
}

/// A key's id: the first [`ID_LEN`] characters of its hash.
pub fn key_id(hash: &str) -> &str {
    hash.get(..ID_LEN).unwrap_or(hash)
}

/// Whether `s` is `n` lowercase hex characters.
fn hex_of(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `s` is a key's hash: SHA-256, 64 lowercase hex.
pub fn is_hash(s: &str) -> bool {
    hex_of(s, 64)
}

/// Whether `s` is a key's id: [`ID_LEN`] lowercase hex.
pub fn is_id(s: &str) -> bool {
    hex_of(s, ID_LEN)
}

/// A proposer assertion's claims.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claims {
    pub iss: String,
    pub aud: String,
    /// The person, as the issuer names them.
    pub sub: String,
    /// The space they own, on the issuer's platform.
    pub space: String,
    /// The space the key proposes to, on the audience's platform.
    pub target: String,
    /// The key's hash; to revoke, its id.
    pub key_hash: String,
    pub label: String,
    /// When the key ends; 0 to revoke.
    pub expires_ms: i64,
    /// An issue, or a revocation.
    pub revoke: bool,
    /// Whether the person used their passkey: always needed.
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
    /// The space the key proposes to, on the other platform.
    pub target: String,
    /// The key's hash; to revoke, its id.
    pub key_hash: String,
    pub label: String,
    /// When the key ends; 0 to revoke.
    pub expires_ms: i64,
    pub revoke: bool,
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
            key_hash: decision.key_hash.clone(),
            label: decision.label.clone(),
            expires_ms: decision.expires_ms,
            revoke: decision.revoke,
            passkey: decision.passkey,
            iat,
            exp: iat + MAX_LIFETIME_S,
            jti: b64(&env.bytes::<16>("identity.oauth.proposer.jti")),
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
/// P-256 `secret`, the key its trust rows name. What the other side must refuse (no passkey,
/// not a key, a label or expiry out of bounds) is refused here too, so a host never signs it.
pub fn sign(secret: &[u8], kid: &str, claims: &Claims) -> Result<String, Problems> {
    content(claims)?;
    let key = SigningKey::from_slice(secret)
        .map_err(|_| refuse(codes::PROPOSER_MALFORMED, "the secret is not a P-256 key"))?;
    let input = signing_input(kid, claims);
    let sig: Signature = key.sign(input.as_bytes());
    Ok(format!("{input}.{}", b64(&sig.to_bytes())))
}

fn malformed(why: &str) -> Problems {
    refuse(
        codes::PROPOSER_MALFORMED,
        format!("this is not a proposer key's assertion: {why}"),
    )
}

fn field(code: Code, why: String, name: &str, value: &str) -> Problems {
    Problems::one(Problem::error(code, why).with(name, value))
}

/// What is signed, checked on both sides: who, where, the passkey, the key, its label and
/// expiry.
fn content(claims: &Claims) -> Result<(), Problems> {
    if !opaque(&claims.sub) {
        return Err(malformed("its subject is not a person's id"));
    }
    if !valid_space_id(&claims.space) || !valid_space_id(&claims.target) {
        return Err(malformed("its space and target are space ids"));
    }
    if !claims.passkey {
        return Err(refuse(
            codes::PROPOSER_PASSKEY,
            "a proposer key across platforms is issued or revoked with the person's passkey",
        ));
    }
    if claims.revoke {
        if !is_id(&claims.key_hash) {
            return Err(field(
                codes::PROPOSER_KEY,
                format!("a revocation names the key by its id: {ID_LEN} lowercase hex"),
                "key",
                key_id(&claims.key_hash),
            ));
        }
    } else if !is_hash(&claims.key_hash) {
        return Err(field(
            codes::PROPOSER_KEY,
            "a key is named by its SHA-256: 64 lowercase hex".into(),
            "key",
            key_id(&claims.key_hash),
        ));
    }
    if clean_label(&claims.label) != claims.label {
        return Err(refuse(
            codes::PROPOSER_LABEL,
            format!("a label is at most {MAX_LABEL} characters, none of them control characters"),
        ));
    }
    let from = claims.iat.saturating_mul(1000);
    if claims.revoke {
        if claims.expires_ms != 0 {
            return Err(refuse(
                codes::PROPOSER_EXPIRY,
                "a revocation names no expiry (0)",
            ));
        }
    } else if claims.expires_ms <= from
        || claims.expires_ms.div_euclid(1000) - claims.iat > MAX_TTL_MS / 1000
    {
        return Err(refuse(
            codes::PROPOSER_EXPIRY,
            format!(
                "a proposer key ends after it is issued and at most {} days on",
                MAX_TTL_MS / 86_400_000
            ),
        ));
    }
    Ok(())
}

/// What the destination knows when it checks a proposer assertion.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Expect {
    /// This platform's issuer: the audience an assertion must name.
    pub audience: String,
    /// The platforms the home space trusts. None: keys from elsewhere are off.
    pub trusted: Vec<Trusted>,
    /// The `jti`s seen and not yet expired.
    pub seen: Vec<String>,
}

/// A checked proposer assertion: who issued or revoked which key, from which platform and
/// space, for which space here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verified {
    /// The owner's platform, as its trust row names it.
    pub platform: String,
    /// The person, as their platform names them.
    pub person: String,
    /// The space they own there.
    pub space: String,
    /// The space here the key proposes to.
    pub target: String,
    /// The key's hash; for a revocation, its id.
    pub key_hash: String,
    pub label: String,
    /// When the key ends; 0 for a revocation.
    pub expires_ms: i64,
    pub revoke: bool,
    /// The assertion's id, kept by the host until `jti_until_ms`.
    pub jti: String,
    pub jti_until_ms: i64,
}

impl Verified {
    /// The key's id, issued or revoked.
    pub fn id(&self) -> &str {
        key_id(&self.key_hash)
    }
}

/// Every check the destination makes before it keeps or revokes a key (see the module).
pub fn check(jwt: &str, expect: &Expect, now_ms: i64) -> Result<Verified, Problems> {
    if expect.trusted.is_empty() {
        return Err(refuse(
            codes::EXCHANGE_UNTRUSTED,
            "proposer keys from other platforms are taken only from trusted ones, and none is trusted",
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
                    "the proposer key is for {}, not this platform ({})",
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
            format!(
                "a proposer key's assertion lives at most {MAX_LIFETIME_S} seconds and is not issued ahead"
            ),
        ));
    }
    if claims.exp <= now {
        return Err(refuse(
            codes::EXCHANGE_EXPIRED,
            format!("the assertion expired {} seconds ago", now - claims.exp),
        ));
    }
    if !opaque(&claims.jti) {
        return Err(malformed("its jti is not an id"));
    }
    if expect.seen.contains(&claims.jti) {
        return Err(Problems::one(
            Problem::error(codes::EXCHANGE_REPLAYED, "the assertion was used already")
                .with("jti", claims.jti.as_str()),
        ));
    }

    // Who, where and what.
    content(&claims)?;
    Ok(Verified {
        platform: platform.platform.clone(),
        person: claims.sub,
        space: claims.space,
        target: claims.target,
        key_hash: claims.key_hash,
        label: claims.label,
        expires_ms: claims.expires_ms,
        revoke: claims.revoke,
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
    /// The SHA-256 of `fixture proposer key`: a placeholder, never a real key's.
    const HASH: &str = "3f1c0e6b2a9d4e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d1e0f9a8b7c6d5e4f";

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

    fn decision(env: &Env) -> Decision {
        Decision {
            person: "person-b".into(),
            space: "home-b".into(),
            target: "tenant-a".into(),
            key_hash: HASH.into(),
            label: "laptop".into(),
            expires_ms: env.now_ms + MAX_TTL_MS,
            revoke: false,
            passkey: true,
        }
    }

    fn claims(env: &Env) -> Claims {
        Claims::new(
            env,
            "https://platform-b.example.test",
            "https://example.test",
            &decision(env),
        )
    }

    /// Signs without [`sign`]'s checks: what a careless or hostile issuer could send.
    fn forge(claims: &Claims) -> String {
        let key = SigningKey::from_slice(&secret()).expect("a key");
        let input = signing_input("k1", claims);
        let sig: Signature = key.sign(input.as_bytes());
        format!("{input}.{}", b64(&sig.to_bytes()))
    }

    fn codes_of<T: std::fmt::Debug>(r: Result<T, Problems>) -> Vec<String> {
        r.expect_err("refused")
            .codes()
            .into_iter()
            .map(|c| c.to_string())
            .collect()
    }

    #[test]
    fn a_signed_key_checks_out() {
        let env = Env::test();
        let jwt = sign(&secret(), "k1", &claims(&env)).expect("signed");
        let v = check(&jwt, &expect(), env.now_ms).expect("checked");
        assert_eq!(v.platform, "platform-b.example.test");
        assert_eq!(v.person, "person-b");
        assert_eq!(v.space, "home-b");
        assert_eq!(v.target, "tenant-a");
        assert_eq!(v.key_hash, HASH);
        assert_eq!(v.id(), &HASH[..12]);
        assert_eq!(v.label, "laptop");
        assert_eq!(v.expires_ms, env.now_ms + MAX_TTL_MS);
        assert!(!v.revoke);
        assert_eq!(v.jti_until_ms, (env.now_ms / 1000 + MAX_LIFETIME_S) * 1000);
    }

    #[test]
    fn a_revocation_names_the_key_by_its_id() {
        let env = Env::test();
        let mut c = claims(&env);
        c.revoke = true;
        c.expires_ms = 0;
        assert_eq!(
            codes_of(sign(&secret(), "k1", &c)),
            ["identity.oauth.proposer.key"],
            "the full hash is not an id"
        );
        c.key_hash = key_id(HASH).into();
        let v = check(
            &sign(&secret(), "k1", &c).expect("signed"),
            &expect(),
            env.now_ms,
        )
        .expect("checked");
        assert!(v.revoke);
        assert_eq!(v.id(), key_id(HASH));
        c.expires_ms = env.now_ms + 1;
        assert_eq!(
            codes_of(check(&forge(&c), &expect(), env.now_ms)),
            ["identity.oauth.proposer.expiry"]
        );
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
        assert_eq!(
            codes_of(check(&jwt, &Expect::default(), env.now_ms)),
            ["identity.oauth.exchange.untrusted"]
        );
        let mut e = expect();
        e.trusted[0].keys[0].kid = "k2".into();
        assert_eq!(
            codes_of(check(&jwt, &e, env.now_ms)),
            ["identity.oauth.exchange.signature"]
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
        let mut c = claims(&env);
        c.exp = c.iat + MAX_LIFETIME_S + 1;
        assert_eq!(
            codes_of(check(&forge(&c), &expect(), env.now_ms)),
            ["identity.oauth.exchange.expired"]
        );
    }

    #[test]
    fn a_changed_claim_breaks_the_signature() {
        let env = Env::test();
        let jwt = sign(&secret(), "k1", &claims(&env)).expect("signed");
        let mut c = claims(&env);
        c.target = "tenant-b".into();
        let forged = signing_input("k1", &c);
        let sig = jwt.rsplit('.').next().unwrap_or_default();
        assert_eq!(
            codes_of(check(&format!("{forged}.{sig}"), &expect(), env.now_ms)),
            ["identity.oauth.exchange.signature"]
        );
    }

    #[test]
    fn without_a_passkey_nothing_is_signed_or_taken() {
        let env = Env::test();
        let mut c = claims(&env);
        c.passkey = false;
        assert_eq!(
            codes_of(sign(&secret(), "k1", &c)),
            ["identity.oauth.proposer.passkey"]
        );
        assert_eq!(
            codes_of(check(&forge(&c), &expect(), env.now_ms)),
            ["identity.oauth.proposer.passkey"]
        );
    }

    #[test]
    fn a_bad_hash_label_or_expiry_is_refused_on_both_sides() {
        let env = Env::test();
        type Case = (fn(&mut Claims), &'static str);
        let cases: Vec<Case> = vec![
            (|c| c.key_hash = HASH.to_uppercase(), "proposer.key"),
            (|c| c.key_hash = HASH[..63].into(), "proposer.key"),
            (|c| c.key_hash = "laptop".into(), "proposer.key"),
            (|c| c.label = "x".repeat(MAX_LABEL + 1), "proposer.label"),
            (|c| c.label = "two\nlines".into(), "proposer.label"),
            (|c| c.expires_ms += 1000, "proposer.expiry"),
            (|c| c.expires_ms = c.iat * 1000, "proposer.expiry"),
            (|c| c.sub = "person b".into(), "proposer.malformed"),
            (|c| c.target = "Tenant A".into(), "proposer.malformed"),
        ];
        for (change, code) in cases {
            let mut c = claims(&env);
            change(&mut c);
            let want = [format!("identity.oauth.{code}")];
            assert_eq!(codes_of(sign(&secret(), "k1", &c)), want, "{c:?}");
            assert_eq!(
                codes_of(check(&forge(&c), &expect(), env.now_ms)),
                want,
                "{c:?}"
            );
        }
        let mut c = claims(&env);
        c.label = "x".repeat(MAX_LABEL);
        assert!(sign(&secret(), "k1", &c).is_ok(), "60 characters are fine");
        assert_eq!(clean_label("a\u{7}b\tc"), "abc");
        assert_eq!(clean_label(&"é".repeat(70)).chars().count(), MAX_LABEL);
    }

    #[test]
    fn a_proposer_key_an_approval_and_a_calls_assertion_never_stand_in_for_each_other() {
        let env = Env::test();
        let proposer = sign(&secret(), "k1", &claims(&env)).expect("signed");
        let approval_expect = crate::approval::Expect {
            audience: "https://example.test".into(),
            trusted: expect().trusted,
            seen: Vec::new(),
        };
        assert_eq!(
            codes_of(crate::approval::check(
                &proposer,
                &approval_expect,
                env.now_ms
            )),
            ["identity.oauth.approval.malformed"]
        );
        assert_eq!(
            codes_of(crate::exchange::read(&proposer)),
            ["identity.oauth.exchange.malformed"]
        );

        let approval = crate::approval::sign(
            &secret(),
            "k1",
            &crate::approval::Claims::new(
                &env,
                "https://platform-b.example.test",
                "https://example.test",
                &crate::approval::Decision {
                    person: "person-b".into(),
                    space: "home-b".into(),
                    target: "tenant-a".into(),
                    approval: "a1b2c3".into(),
                    digest: "v1:00ff".into(),
                    approve: true,
                    passkey: true,
                },
            ),
        )
        .expect("signed");
        assert_eq!(
            codes_of(check(&approval, &expect(), env.now_ms)),
            ["identity.oauth.proposer.malformed"]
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
            ["identity.oauth.proposer.malformed"]
        );
    }
}
