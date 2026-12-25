//! The checks on a Buildkite agent's identity token (`buildkite-agent oidc request-token`): a
//! JWT signed by Buildkite with RS256. This reads it and judges what it says; the host checks
//! the signature, over [`Token::signed`] with [`key`]'s key.
//!
//! A host judges first and checks the signature after, and answers only when both pass. Every
//! refusal has the one code; its message is for the host's log, never for the caller.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use pigeon_kit::{Problem, Problems};
use serde_json::Value;

use crate::codes;

/// Who signs.
pub const ISSUER: &str = "https://agent.buildkite.com";
/// Where the signer's keys are.
pub const JWKS: &str = "https://agent.buildkite.com/.well-known/jwks";
/// The most characters a token may have.
pub const TOKEN_MAX: usize = 8 * 1024;
/// How far the two clocks may be apart.
pub const SKEW_S: i64 = 60;
/// The longest a token may live.
pub const LIFE_MAX_S: i64 = 3600;

/// What a token says, each part there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claims {
    pub iss: String,
    pub aud: String,
    pub exp: i64,
    pub nbf: i64,
    pub iat: i64,
    pub organization: String,
    pub pipeline: String,
    pub build_number: u64,
    pub build_commit: String,
    pub build_branch: String,
    pub job: String,
    /// The step's key; a step need not have one.
    pub step_key: Option<String>,
}

/// A token, read: nothing in it is proven until its signature is checked.
#[derive(Clone, PartialEq, Eq)]
pub struct Token {
    /// The signer's key.
    pub kid: String,
    pub claims: Claims,
    /// What is signed.
    pub signed: String,
    pub signature: Vec<u8>,
}

/// The build a token must come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expect<'a> {
    pub audience: &'a str,
    pub organization: &'a str,
    pub pipeline: &'a str,
    pub build_number: u64,
    pub commit: &'a str,
    pub branch: &'a str,
}

/// An RSA key of the signer's: modulus and exponent, base64url as the key set gives them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub n: String,
    pub e: String,
}

fn no(why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::TOKEN, why))
}

/// Reads a token's three parts. `RS256` alone: a token never says how it is to be checked.
pub fn read(jwt: &str) -> Result<Token, Problems> {
    if jwt.len() > TOKEN_MAX {
        return Err(no("the token is too long"));
    }
    let parts: Vec<&str> = jwt.split('.').collect();
    let [head, body, signature] = parts[..] else {
        return Err(no("a token has three parts"));
    };
    let bytes = |s: &str| {
        URL_SAFE_NO_PAD
            .decode(s)
            .map_err(|_| no("the token is not base64url"))
    };
    let json = |s: &str| -> Result<Value, Problems> {
        serde_json::from_slice(&bytes(s)?).map_err(|_| no("the token is not JSON"))
    };
    let header = json(head)?;
    if header["alg"] != "RS256" {
        return Err(no("the token is not signed with RS256"));
    }
    if !header["crit"].is_null() {
        return Err(no("the token asks for something this does not know"));
    }
    let kid = header["kid"]
        .as_str()
        .filter(|k| !k.is_empty())
        .ok_or_else(|| no("the token names no key"))?
        .to_owned();
    let c = json(body)?;
    let text = |k: &str| {
        c[k].as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| no(format!("the token has no {k}")))
    };
    let time = |k: &str| {
        c[k].as_i64()
            .ok_or_else(|| no(format!("the token has no {k}")))
    };
    let aud = match &c["aud"] {
        Value::Array(a) if a.len() == 1 => a[0].as_str(),
        v => v.as_str(),
    }
    .ok_or_else(|| no("the token has no one audience"))?
    .to_owned();
    let signature = bytes(signature)?;
    if signature.is_empty() {
        return Err(no("the token is not signed"));
    }
    Ok(Token {
        kid,
        claims: Claims {
            iss: text("iss")?,
            aud,
            exp: time("exp")?,
            nbf: time("nbf")?,
            iat: time("iat")?,
            organization: text("organization_slug")?,
            pipeline: text("pipeline_slug")?,
            build_number: c["build_number"]
                .as_u64()
                .ok_or_else(|| no("the token has no build_number"))?,
            build_commit: text("build_commit")?,
            build_branch: text("build_branch")?,
            job: text("job_id")?,
            step_key: c["step_key"].as_str().map(str::to_owned),
        },
        signed: format!("{head}.{body}"),
        signature,
    })
}

impl Claims {
    /// Whether they are the build's, for this host, now.
    pub fn check(&self, want: &Expect<'_>, now_ms: i64) -> Result<(), Problems> {
        let now = now_ms.div_euclid(1000);
        let rules = [
            (self.iss == ISSUER, "another issuer"),
            (self.aud == want.audience, "another audience"),
            (
                self.organization == want.organization,
                "another organization",
            ),
            (self.pipeline == want.pipeline, "another pipeline"),
            (self.build_number == want.build_number, "another build"),
            (self.build_commit == want.commit, "another commit"),
            (self.build_branch == want.branch, "another branch"),
            (now < self.exp.saturating_add(SKEW_S), "an ended token"),
            (
                now >= self.nbf.saturating_sub(SKEW_S),
                "a token not yet good",
            ),
            (
                now >= self.iat.saturating_sub(SKEW_S),
                "a token from the future",
            ),
            (
                (1..=LIFE_MAX_S).contains(&self.exp.saturating_sub(self.iat)),
                "a token that lives too long",
            ),
        ];
        match rules.iter().find(|(ok, _)| !ok) {
            Some((_, why)) => Err(no(*why)),
            None => Ok(()),
        }
    }
}

/// The key named `kid` in the signer's key set: RSA, for signatures, `RS256`, and one alone.
pub fn key(jwks: &Value, kid: &str) -> Result<Key, Problems> {
    let mut found = jwks["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|k| k["kid"] == kid);
    let k = found
        .next()
        .ok_or_else(|| no("the signer has no key of this name"))?;
    if found.next().is_some() {
        return Err(no("the signer has two keys of this name"));
    }
    let is = |field: &str, want: &str| k[field].is_null() || k[field] == want;
    let text = |field: &str| {
        k[field]
            .as_str()
            .filter(|s| URL_SAFE_NO_PAD.decode(s).is_ok_and(|b| !b.is_empty()))
            .map(str::to_owned)
    };
    match (
        k["kty"] == "RSA" && is("use", "sig") && is("alg", "RS256"),
        text("n"),
        text("e"),
    ) {
        // 2048 bits or more: 342 characters of base64url.
        (true, Some(n), Some(e)) if n.len() >= 342 => Ok(Key { n, e }),
        _ => Err(no("the signer's key is not an RSA key for RS256")),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const NOW: i64 = 1_798_156_800_000;
    const AUD: &str = "https://home-a.example.test/_pigeon/apps/job";

    fn claims() -> Value {
        json!({"iss": ISSUER, "aud": AUD, "sub": "organization:example:pipeline:ios-release",
            "iat": NOW / 1000, "nbf": NOW / 1000, "exp": NOW / 1000 + 300,
            "organization_slug": "example", "pipeline_slug": "ios-release", "build_number": 3,
            "build_commit": "a".repeat(40), "build_branch": "main", "step_key": null,
            "job_id": "job-1"})
    }

    fn jwt(header: Value, claims: &Value) -> String {
        let b = |v: String| URL_SAFE_NO_PAD.encode(v);
        format!(
            "{}.{}.{}",
            b(header.to_string()),
            b(claims.to_string()),
            b("sig".into())
        )
    }

    fn good(claims: &Value) -> Result<(), Problems> {
        let commit = "a".repeat(40);
        read(&jwt(json!({"alg": "RS256", "kid": "k1"}), claims))?
            .claims
            .check(
                &Expect {
                    audience: AUD,
                    organization: "example",
                    pipeline: "ios-release",
                    build_number: 3,
                    commit: &commit,
                    branch: "main",
                },
                NOW,
            )
    }

    #[test]
    fn the_builds_own_token_passes() {
        good(&claims()).expect("passes");
        let mut one = claims();
        one["aud"] = json!([AUD]);
        good(&one).expect("an audience of one");
    }

    #[test]
    fn any_other_claim_is_refused() {
        let s = NOW / 1000;
        for (k, v) in [
            ("iss", json!("https://agent.example.test")),
            ("aud", json!("https://home-b.example.test/_pigeon/apps/job")),
            ("aud", json!([AUD, "x"])),
            ("organization_slug", json!("other")),
            ("pipeline_slug", json!("other")),
            ("build_number", json!(4)),
            ("build_number", json!("3")),
            ("build_commit", json!("b".repeat(40))),
            ("build_branch", json!("other")),
            ("exp", json!(s - 60)),
            ("exp", json!(s + 7200)),
            ("nbf", json!(s + 120)),
            ("iat", json!(s + 120)),
        ] {
            let mut c = claims();
            c[k] = v.clone();
            let p = good(&c).expect_err(k);
            assert_eq!(p.codes(), ["ci.buildkite.token"], "{k} {v}");
        }
    }

    #[test]
    fn a_missing_claim_is_refused() {
        for k in [
            "iss",
            "aud",
            "exp",
            "nbf",
            "iat",
            "organization_slug",
            "pipeline_slug",
            "build_number",
            "build_commit",
            "build_branch",
            "job_id",
        ] {
            let mut c = claims();
            c.as_object_mut().expect("an object").remove(k);
            assert!(good(&c).is_err(), "{k}");
            c[k] = Value::Null;
            assert!(good(&c).is_err(), "{k} null");
        }
    }

    #[test]
    fn rs256_alone() {
        for h in [
            json!({"alg": "none", "kid": "k1"}),
            json!({"alg": "HS256", "kid": "k1"}),
            json!({"alg": "rs256", "kid": "k1"}),
            json!({"kid": "k1"}),
            json!({"alg": "RS256"}),
            json!({"alg": "RS256", "kid": "k1", "crit": ["x"]}),
        ] {
            assert!(read(&jwt(h.clone(), &claims())).is_err(), "{h}");
        }
        let whole = jwt(json!({"alg": "RS256", "kid": "k1"}), &claims());
        let (signed, _) = whole.rsplit_once('.').expect("parts");
        assert!(read(&format!("{signed}.")).is_err(), "unsigned");
        assert!(read(signed).is_err());
        assert!(read(&"x".repeat(TOKEN_MAX + 1)).is_err());
        assert_eq!(read(&whole).expect("reads").signed, signed);
    }

    #[test]
    fn the_signers_key_is_the_one_named() {
        let n = "A".repeat(342);
        let k = |kid: &str| json!({"kid": kid, "kty": "RSA", "use": "sig", "alg": "RS256", "n": n, "e": "AQAB"});
        let set = json!({"keys": [k("k0"), k("k1")]});
        assert_eq!(key(&set, "k1").expect("found").e, "AQAB");
        assert!(key(&set, "k2").is_err());
        assert!(key(&json!({"keys": [k("k1"), k("k1")]}), "k1").is_err());
        assert!(key(&json!({}), "k1").is_err());
        for (f, v) in [
            ("kty", "oct"),
            ("use", "enc"),
            ("alg", "HS256"),
            ("n", "AQAB"),
            ("e", ""),
        ] {
            let mut bad = k("k1");
            bad[f] = json!(v);
            assert!(key(&json!({"keys": [bad]}), "k1").is_err(), "{f}");
        }
    }
}
