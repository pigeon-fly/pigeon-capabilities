//! The token exchange between platforms (RFC 8693), pure: the assertion one platform signs for
//! a call into a space on another, and every check the other makes before it issues a short,
//! scoped token (design.md, "Transport: the host's, and replaceable": the `platform` executor).
//!
//! The assertion is a JWT (RFC 7519) signed ES256 by the **source platform**, never the
//! client's token:
//!
//! ```json
//! {"alg": "ES256", "typ": "JWT", "kid": "k1"}
//! {"iss": "https://platform-b.example.test",       the source platform's issuer
//!  "aud": "https://example.test",                  the destination platform's issuer
//!  "sub": "person-b",                              the person, as the source names them
//!  "act": {"sub": "app-a"},                        the app the person calls through (RFC 8693 §4.1)
//!  "space": "tenant-b",                            the source space, on the issuer's platform
//!  "target": "tenant-a",                           the destination space, on the audience's
//!  "scope": "cloud.digitalocean.droplet_jobs",     the tools asked, space-separated
//!  "iat": 1796378400, "exp": 1796378700, "jti": "…"}
//! ```
//!
//! The destination checks, in order ([`check`]): the platform is trusted (its issuer is one
//! the home space's `[[trust]]` names), the header names one of its keys and ES256, the
//! signature verifies, the audience is this platform, it is in time (at most
//! [`MAX_LIFETIME_S`] long, not issued in the future beyond [`SKEW_S`], not expired), its `jti`
//! was never seen, the subject and the actor are ids, and the scope asked is within the
//! assertion's (never wider) and narrowed to the tools the destination shares. Time comes from
//! the [`Env`]; the host keeps the `jti`s it has seen until they expire, and signs with its key.

use std::collections::BTreeSet;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::{Signer, Verifier};
use p256::ecdsa::{Signature, SigningKey, VerifyingKey};
use pigeon_kit::address::valid_space_id;
use pigeon_kit::{Code, Env, Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::codes;
use crate::server::{hash, token};

/// RFC 8693's grant type.
pub const GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
/// The subject token's type: a JWT.
pub const JWT_TYPE: &str = "urn:ietf:params:oauth:token-type:jwt";
/// The issued token's type: an access token.
pub const ACCESS_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:access_token";
/// The longest an assertion may live, from `iat` to `exp`, in seconds.
pub const MAX_LIFETIME_S: i64 = 5 * 60;
/// How far in the future an `iat` may be, for clocks that disagree, in seconds.
pub const SKEW_S: i64 = 60;
/// How long an exchanged token lives, in milliseconds: one call or a few, never a session.
pub const EXCHANGED_TTL_MS: i64 = 5 * 60 * 1000;

pub(crate) fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub(crate) fn refuse(code: Code, why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(code, why))
}

/// One public key of a trusted platform.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    /// Its id, as an assertion's header names it.
    pub kid: String,
    /// The uncompressed P-256 point, base64url.
    pub public: String,
}

/// A platform this one trusts, as the exchange needs it: what the home space's `[[trust]]`
/// row holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trusted {
    /// Its DNS name, as a space's `@platform` names it.
    pub platform: String,
    /// Its issuer: an assertion's `iss`.
    pub issuer: String,
    /// The keys it signs with.
    pub keys: Vec<Key>,
}

/// The app the person calls through (RFC 8693's `act`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    pub sub: String,
}

/// An assertion's claims.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    pub iss: String,
    pub aud: String,
    pub sub: String,
    pub act: Actor,
    /// The source space, on the issuer's platform.
    pub space: String,
    /// The destination space, on the audience's platform.
    pub target: String,
    /// The tools asked, `capability.tool`, space-separated.
    pub scope: String,
    pub iat: i64,
    pub exp: i64,
    pub jti: String,
}

impl Claims {
    /// The claims for a call of `tools` in `target` (on the platform whose issuer is
    /// `audience`) by `person` through `app`, from `space` on the platform whose issuer is
    /// `issuer`: issued now, for [`MAX_LIFETIME_S`], with a `jti` from the [`Env`].
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        env: &Env,
        issuer: &str,
        audience: &str,
        person: &str,
        app: &str,
        space: &str,
        target: &str,
        tools: &[String],
    ) -> Self {
        let iat = env.now_ms.div_euclid(1000);
        let mut scope: Vec<&str> = tools.iter().map(String::as_str).collect();
        scope.sort_unstable();
        scope.dedup();
        Claims {
            iss: issuer.into(),
            aud: audience.into(),
            sub: person.into(),
            act: Actor { sub: app.into() },
            space: space.into(),
            target: target.into(),
            scope: scope.join(" "),
            iat,
            exp: iat + MAX_LIFETIME_S,
            jti: b64(&env.bytes::<16>("identity.oauth.exchange.jti")),
        }
    }

    /// The tools, as a sorted set.
    pub fn tools(&self) -> BTreeSet<String> {
        scope_set(&self.scope)
    }
}

/// A space-separated scope as a set.
pub fn scope_set(scope: &str) -> BTreeSet<String> {
    scope.split_whitespace().map(str::to_owned).collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Header {
    pub(crate) alg: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) typ: Option<String>,
    pub(crate) kid: String,
}

/// The text a signature covers: base64url(header) `.` base64url(claims).
pub fn signing_input(kid: &str, claims: &Claims) -> String {
    let header = Header {
        alg: "ES256".into(),
        typ: Some("JWT".into()),
        kid: kid.into(),
    };
    let h = serde_json::to_vec(&header).unwrap_or_default();
    let c = serde_json::to_vec(claims).unwrap_or_default();
    format!("{}.{}", b64(&h), b64(&c))
}

/// The public key (uncompressed point, base64url) of the 32-byte P-256 `secret`, for the other
/// platform's `[[trust]]` row.
pub fn public_key(secret: &[u8]) -> Result<String, Problems> {
    let key = SigningKey::from_slice(secret)
        .map_err(|_| refuse(codes::EXCHANGE_MALFORMED, "the secret is not a P-256 key"))?;
    Ok(b64(key.verifying_key().to_encoded_point(false).as_bytes()))
}

/// The assertion: `claims` signed ES256 (RFC 6979, deterministic, so no randomness) with the
/// platform's 32-byte P-256 `secret`, which the host holds and passes in.
pub fn sign(secret: &[u8], kid: &str, claims: &Claims) -> Result<String, Problems> {
    let key = SigningKey::from_slice(secret)
        .map_err(|_| refuse(codes::EXCHANGE_MALFORMED, "the secret is not a P-256 key"))?;
    let input = signing_input(kid, claims);
    let sig: Signature = key.sign(input.as_bytes());
    Ok(format!("{input}.{}", b64(&sig.to_bytes())))
}

/// An assertion read but not yet checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unverified {
    pub kid: String,
    pub alg: String,
    pub claims: Claims,
    input: String,
    signature: Vec<u8>,
}

fn malformed(why: &str) -> Problems {
    refuse(
        codes::EXCHANGE_MALFORMED,
        format!("the subject token is not an assertion: {why}"),
    )
}

/// Reads a JWT's header and claims, unchecked.
pub fn read(jwt: &str) -> Result<Unverified, Problems> {
    let parts: Vec<&str> = jwt.split('.').collect();
    let [h, c, s] = parts.as_slice() else {
        return Err(malformed("not three parts"));
    };
    let part = |p: &str, what: &str| {
        URL_SAFE_NO_PAD
            .decode(p)
            .map_err(|_| malformed(&format!("its {what} is not base64url")))
    };
    let header: Header = serde_json::from_slice(&part(h, "header")?)
        .map_err(|_| malformed("its header is not one"))?;
    if header.typ.as_deref() == Some(crate::approval::TYP) {
        return Err(malformed("it is an approval, not a call's assertion"));
    }
    if header.typ.as_deref() == Some(crate::proposer::TYP) {
        return Err(malformed("it is a proposer key's, not a call's assertion"));
    }
    let claims: Claims = serde_json::from_slice(&part(c, "claims")?)
        .map_err(|e| malformed(&format!("its claims do not read ({e})")))?;
    Ok(Unverified {
        kid: header.kid,
        alg: header.alg,
        claims,
        input: format!("{h}.{c}"),
        signature: part(s, "signature")?,
    })
}

/// What the destination knows when it checks an exchange.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Expect {
    /// This platform's issuer: the audience an assertion must name.
    pub audience: String,
    /// The platforms the home space trusts. None: the exchange is off.
    pub trusted: Vec<Trusted>,
    /// The `jti`s seen and not yet expired.
    pub seen: Vec<String>,
    /// The tools the destination shares with the assertion's space, person and app.
    pub shared: Vec<String>,
}

/// A checked exchange: who calls, from where, into which space, with which tools.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verified {
    /// The source platform.
    pub platform: String,
    /// The person, as the source platform names them.
    pub subject: String,
    /// The app.
    pub app: String,
    /// The source space on its platform.
    pub space: String,
    /// The destination space here.
    pub target: String,
    /// The tools granted: asked, within the assertion's, and shared.
    pub scope: Vec<String>,
    /// The assertion's id, kept by the host until `jti_until_ms`.
    pub jti: String,
    pub jti_until_ms: i64,
}

/// A request's form, read: RFC 8693's parameters this exchange uses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub subject_token: String,
    pub subject_token_type: String,
    /// The audience asked; when given, this platform's issuer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
    /// The tools asked; absent, the assertion's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// The type asked for; when given, an access token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_token_type: Option<String>,
}

pub(crate) fn opaque(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Every check the destination makes before it issues a token (see the module).
pub fn check(request: &Request, expect: &Expect, now_ms: i64) -> Result<Verified, Problems> {
    if expect.trusted.is_empty() {
        return Err(Problems::one(
            Problem::error(
                codes::UNSUPPORTED_GRANT_TYPE,
                "the token exchange is offered only to trusted platforms, and none is trusted",
            )
            .with("grant_type", GRANT_TYPE),
        ));
    }
    if request.subject_token_type != JWT_TYPE {
        return Err(refuse(
            codes::INVALID_REQUEST,
            format!("the subject token's type must be {JWT_TYPE}"),
        ));
    }
    if let Some(t) = &request.requested_token_type
        && t != ACCESS_TOKEN_TYPE
    {
        return Err(refuse(
            codes::INVALID_REQUEST,
            format!("only an access token is issued ({ACCESS_TOKEN_TYPE})"),
        ));
    }
    let a = read(&request.subject_token)?;
    let c = &a.claims;

    // Whose: a trusted platform, one of its keys, ES256, a signature that verifies.
    let Some(platform) = expect.trusted.iter().find(|t| t.issuer == c.iss) else {
        return Err(Problems::one(
            Problem::error(
                codes::EXCHANGE_UNTRUSTED,
                format!("{} is not a platform this one trusts", c.iss),
            )
            .with("issuer", c.iss.as_str()),
        ));
    };
    verify_es256(platform, &a.alg, &a.kid, &a.input, &a.signature)?;

    // For whom: this platform, here.
    if c.aud != expect.audience
        || request
            .audience
            .as_ref()
            .is_some_and(|x| *x != expect.audience)
    {
        return Err(Problems::one(
            Problem::error(
                codes::INVALID_TARGET,
                format!(
                    "the assertion is for {}, not this platform ({})",
                    c.aud, expect.audience
                ),
            )
            .with("audience", c.aud.as_str()),
        ));
    }

    // When: in time, short, once.
    let now = now_ms.div_euclid(1000);
    if c.exp <= c.iat || c.exp - c.iat > MAX_LIFETIME_S || c.iat > now + SKEW_S {
        return Err(refuse(
            codes::EXCHANGE_EXPIRED,
            format!("an assertion lives at most {MAX_LIFETIME_S} seconds and is not issued ahead"),
        ));
    }
    if c.exp <= now {
        return Err(refuse(
            codes::EXCHANGE_EXPIRED,
            format!("the assertion expired {} seconds ago", now - c.exp),
        ));
    }
    if !opaque(&c.jti) {
        return Err(malformed("its jti is not an id"));
    }
    if expect.seen.contains(&c.jti) {
        return Err(Problems::one(
            Problem::error(codes::EXCHANGE_REPLAYED, "the assertion was used already")
                .with("jti", c.jti.as_str()),
        ));
    }

    // Who and where: ids, spaces.
    if !opaque(&c.sub) {
        return Err(malformed("its subject is not a person's id"));
    }
    if !opaque(&c.act.sub) {
        return Err(refuse(
            codes::EXCHANGE_ACTOR,
            "the assertion names no app it acts for (act.sub)",
        ));
    }
    if !valid_space_id(&c.space) || !valid_space_id(&c.target) {
        return Err(malformed("its space and target are space ids"));
    }

    // What: never wider than the assertion, narrowed to what is shared.
    let granted_by_source = c.tools();
    let asked = request
        .scope
        .as_deref()
        .map_or_else(|| granted_by_source.clone(), scope_set);
    let wider: Vec<&String> = asked.difference(&granted_by_source).collect();
    if !wider.is_empty() {
        return Err(Problems::one(
            Problem::error(
                codes::INVALID_SCOPE,
                format!(
                    "the request asks for more than the assertion grants: {}",
                    join(&wider)
                ),
            )
            .with("wider", join(&wider)),
        ));
    }
    let shared: BTreeSet<&String> = expect.shared.iter().collect();
    let scope: Vec<String> = asked.into_iter().filter(|t| shared.contains(t)).collect();
    if scope.is_empty() {
        return Err(refuse(
            codes::INVALID_SCOPE,
            format!("{} shares none of the tools asked", c.target),
        ));
    }
    Ok(Verified {
        platform: platform.platform.clone(),
        subject: c.sub.clone(),
        app: c.act.sub.clone(),
        space: c.space.clone(),
        target: c.target.clone(),
        scope,
        jti: c.jti.clone(),
        jti_until_ms: c.exp.saturating_mul(1000),
    })
}

/// Checks an ES256 signature over `input` with the key `kid` of a trusted `platform`: the
/// algorithm, the key, and the signature (shared by the exchange and `approval`).
pub(crate) fn verify_es256(
    platform: &Trusted,
    alg: &str,
    kid: &str,
    input: &str,
    signature: &[u8],
) -> Result<(), Problems> {
    if alg != "ES256" {
        return Err(refuse(
            codes::EXCHANGE_SIGNATURE,
            format!("`{}` is not ES256", alg),
        ));
    }
    let key = platform.keys.iter().find(|k| k.kid == kid).ok_or_else(|| {
        refuse(
            codes::EXCHANGE_SIGNATURE,
            format!("{} has no trusted key `{}`", platform.platform, kid),
        )
    })?;
    let verifying = URL_SAFE_NO_PAD
        .decode(&key.public)
        .ok()
        .and_then(|b| VerifyingKey::from_sec1_bytes(&b).ok())
        .ok_or_else(|| {
            refuse(
                codes::EXCHANGE_SIGNATURE,
                format!(
                    "key `{}` of {} is not a P-256 key",
                    key.kid, platform.platform
                ),
            )
        })?;
    let signature = Signature::from_slice(signature).map_err(|_| {
        refuse(
            codes::EXCHANGE_SIGNATURE,
            "the signature is not ES256's 64 bytes",
        )
    })?;
    verifying
        .verify(input.as_bytes(), &signature)
        .map_err(|_| refuse(codes::EXCHANGE_SIGNATURE, "the signature does not verify"))?;
    Ok(())
}

fn join(items: &[&String]) -> String {
    items
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// An exchanged token, as the host keeps it (by its hash). Each call it carries is decided
/// again by `spaces.federation` against the records as they are then.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exchanged {
    pub hash: String,
    /// The source platform.
    pub platform: String,
    /// The person, as the source platform names them.
    pub subject: String,
    pub app: String,
    /// The source space, on its platform.
    pub space: String,
    /// The destination space here.
    pub target: String,
    /// The tools it may call.
    pub scope: Vec<String>,
    pub expires_ms: i64,
}

/// The token for a checked exchange: the record to keep, and the answer (RFC 8693 §2.2.1),
/// the only place the token appears. No refresh token: the source asks again.
pub fn issue(env: &Env, v: &Verified) -> (Exchanged, Value) {
    let (access, access_hash) = token(env, "pgn_xt_", &v.jti);
    debug_assert_eq!(hash(&access), access_hash);
    let record = Exchanged {
        hash: access_hash,
        platform: v.platform.clone(),
        subject: v.subject.clone(),
        app: v.app.clone(),
        space: v.space.clone(),
        target: v.target.clone(),
        scope: v.scope.clone(),
        expires_ms: env.now_ms + EXCHANGED_TTL_MS,
    };
    let answer = json!({
        "access_token": access,
        "issued_token_type": ACCESS_TOKEN_TYPE,
        "token_type": "Bearer",
        "expires_in": EXCHANGED_TTL_MS / 1000,
        "scope": v.scope.join(" "),
    });
    (record, answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixture key: the SHA-256 of `fixture platform-b k1`. Never a real platform's.
    pub(crate) const SECRET: &str =
        "b04ef12b2ea2701da76faf5e777e2ff465d02b712689f248c4ab7d83a405fca4";
    pub(crate) const PUBLIC: &str =
        "BJqZivj_I0AisOMo6Zvfju7ZHcwg1yTw35QgJkA1tdyH_DHAjCq4SfEDmFZi4F6jLSJRSnPJnX1ib0OWg4zRpiY";

    fn secret() -> Vec<u8> {
        hex_decode(SECRET)
    }

    fn hex_decode(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap_or(0))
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
            seen: vec![],
            shared: vec![
                "cloud.digitalocean.droplet_jobs".into(),
                "cloud.digitalocean.droplet_status".into(),
            ],
        }
    }

    fn claims(env: &Env) -> Claims {
        Claims::new(
            env,
            "https://platform-b.example.test",
            "https://example.test",
            "person-b",
            "app-a",
            "tenant-b",
            "tenant-a",
            &[
                "cloud.digitalocean.droplet_jobs".into(),
                "cloud.digitalocean.droplet_job".into(),
            ],
        )
    }

    fn request(jwt: String) -> Request {
        Request {
            subject_token: jwt,
            subject_token_type: JWT_TYPE.into(),
            audience: None,
            scope: None,
            requested_token_type: None,
        }
    }

    fn code(r: Result<Verified, Problems>) -> String {
        r.err()
            .map(|p| p.codes()[0].to_string())
            .unwrap_or_default()
    }

    #[test]
    fn the_key_is_the_fixture_key() {
        assert_eq!(public_key(&secret()).unwrap(), PUBLIC);
    }

    #[test]
    fn a_signed_assertion_checks_and_is_narrowed() {
        let env = Env::test();
        let jwt = sign(&secret(), "k1", &claims(&env)).unwrap();
        // Deterministic: the same claims sign the same.
        assert_eq!(jwt, sign(&secret(), "k1", &claims(&env)).unwrap());
        let v = check(&request(jwt), &expect(), env.now_ms).unwrap();
        assert_eq!(
            v.scope,
            ["cloud.digitalocean.droplet_jobs"],
            "narrowed to the shared"
        );
        assert_eq!(v.platform, "platform-b.example.test");
        assert_eq!((v.subject.as_str(), v.app.as_str()), ("person-b", "app-a"));
        let (rec, answer) = issue(&env, &v);
        assert_eq!(rec.hash, hash(answer["access_token"].as_str().unwrap()));
        assert_eq!(answer["issued_token_type"], ACCESS_TOKEN_TYPE);
    }

    #[test]
    fn refusals() {
        let env = Env::test();
        let good = sign(&secret(), "k1", &claims(&env)).unwrap();
        let mut e = expect();
        e.audience = "https://other.example.test".into();
        assert_eq!(
            code(check(&request(good.clone()), &e, env.now_ms)),
            "identity.oauth.invalid_target"
        );
        assert_eq!(
            code(check(
                &request(good.clone()),
                &expect(),
                env.now_ms + 301_000
            )),
            "identity.oauth.exchange.expired"
        );
        let mut e = expect();
        e.seen.push(claims(&env).jti);
        assert_eq!(
            code(check(&request(good.clone()), &e, env.now_ms)),
            "identity.oauth.exchange.replayed"
        );
        let mut e = expect();
        e.trusted[0].issuer = "https://platform-c.example.test".into();
        assert_eq!(
            code(check(&request(good.clone()), &e, env.now_ms)),
            "identity.oauth.exchange.untrusted"
        );
        assert_eq!(
            code(check(
                &request(good.clone()),
                &Expect::default(),
                env.now_ms
            )),
            "identity.oauth.unsupported_grant_type"
        );
        let mut wide = request(good.clone());
        wide.scope = Some("cloud.digitalocean.droplet_jobs cloud.apply".into());
        assert_eq!(
            code(check(&wide, &expect(), env.now_ms)),
            "identity.oauth.invalid_scope"
        );
        // A changed claim breaks the signature.
        let mut forged = claims(&env);
        forged.sub = "person-c".into();
        let tampered = format!(
            "{}.{}",
            signing_input("k1", &forged),
            good.rsplit('.').next().unwrap()
        );
        assert_eq!(
            code(check(&request(tampered), &expect(), env.now_ms)),
            "identity.oauth.exchange.signature"
        );
        let other_kid = sign(&secret(), "k9", &claims(&env)).unwrap();
        assert_eq!(
            code(check(&request(other_kid), &expect(), env.now_ms)),
            "identity.oauth.exchange.signature"
        );
        let mut long = claims(&env);
        long.exp = long.iat + MAX_LIFETIME_S + 1;
        let long = sign(&secret(), "k1", &long).unwrap();
        assert_eq!(
            code(check(&request(long), &expect(), env.now_ms)),
            "identity.oauth.exchange.expired"
        );
        let mut no_app = claims(&env);
        no_app.act.sub = String::new();
        let no_app = sign(&secret(), "k1", &no_app).unwrap();
        assert_eq!(
            code(check(&request(no_app), &expect(), env.now_ms)),
            "identity.oauth.exchange.actor"
        );
        assert_eq!(
            code(check(&request("x".into()), &expect(), env.now_ms)),
            "identity.oauth.exchange.malformed"
        );
        let mut nothing_shared = expect();
        nothing_shared.shared.clear();
        assert_eq!(
            code(check(&request(good), &nothing_shared, env.now_ms)),
            "identity.oauth.invalid_scope"
        );
    }
}
