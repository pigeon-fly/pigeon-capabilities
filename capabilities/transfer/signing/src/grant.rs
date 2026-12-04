//! A run's grant: what a runner may write to the space's managed destination, for how long,
//! signed by the space and carried by the runner as a token. Ported from the platform's
//! `ingest/managed_destination.rs` (`Grant`, `issue`, `verify`).

use hmac::{Hmac, Mac};
use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::codes;

/// The longest a grant lives: a run's reviewed day and a terminal write.
pub const MAX_GRANT_MS: i64 = 25 * 3_600_000;
/// The largest token read.
pub const MAX_TOKEN: usize = 2048;
/// The largest integer JSON carries exactly.
pub const MAX_SAFE: u64 = 9_007_199_254_740_991;
const DOMAIN: &[u8] = b"pigeon-data-ingest-destination-v1\n";

/// What a runner may write.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    /// The space whose destination it writes (the platform's `instance`).
    #[serde(rename = "instance")]
    pub space: String,
    pub run: String,
    pub issued_ms: i64,
    pub expires_ms: i64,
    pub dry_run: bool,
    pub max_bytes: u64,
    pub max_objects: u64,
}

/// Whether `run` is a run id: 1 to 96 of `a-z`, `0-9` and `-`.
pub fn valid_run(run: &str) -> bool {
    (1..=96).contains(&run.len())
        && run
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl Grant {
    /// `transfer.signing.grant` unless it is well formed and live at `now_ms`.
    pub fn check(&self, now_ms: i64) -> Result<(), Problems> {
        let ok = !self.space.is_empty()
            && self.space.len() <= 160
            && valid_run(&self.run)
            && self.issued_ms <= now_ms
            && now_ms < self.expires_ms
            && self.expires_ms.saturating_sub(self.issued_ms) <= MAX_GRANT_MS
            && (1..=MAX_SAFE).contains(&self.max_bytes)
            && (1..=MAX_SAFE).contains(&self.max_objects);
        if ok {
            Ok(())
        } else {
            Err(Problems::one(
                Problem::error(codes::GRANT, "the grant is not valid here and now")
                    .with("run", self.run.as_str())
                    .with("expires_ms", self.expires_ms),
            ))
        }
    }
}

fn mac(key: &[u8], body: &str) -> Result<Hmac<Sha256>, Problems> {
    if key.is_empty() {
        return Err(Problems::one(Problem::error(codes::KEY, "no signing key")));
    }
    let mut m = Hmac::<Sha256>::new_from_slice(key)
        .map_err(|_| Problems::one(Problem::error(codes::KEY, "the signing key is not usable")))?;
    m.update(DOMAIN);
    m.update(body.as_bytes());
    Ok(m)
}

/// The token for `grant`, now: `<hex of its JSON>.<hex HMAC>`.
pub fn issue(env: &Env, grant: &Grant, key: &[u8]) -> Result<String, Problems> {
    grant.check(env.now_ms)?;
    let body = hex::encode(serde_json::to_vec(grant).unwrap_or_default());
    let signature = hex::encode(mac(key, &body)?.finalize().into_bytes());
    Ok(format!("{body}.{signature}"))
}

/// The grant a token carries, if it is signed by `key`, for `space`, and live now.
pub fn verify(env: &Env, token: &str, key: &[u8], space: &str) -> Result<Grant, Problems> {
    let malformed = || Problems::one(Problem::error(codes::MALFORMED, "the token is not one"));
    if token.len() > MAX_TOKEN {
        return Err(malformed());
    }
    let (body, signature) = token.split_once('.').ok_or_else(malformed)?;
    let tag = hex::decode(signature).map_err(|_| malformed())?;
    mac(key, body)?.verify_slice(&tag).map_err(|_| {
        Problems::one(Problem::error(
            codes::MISMATCH,
            "the token's signature does not match",
        ))
    })?;
    let grant: Grant = hex::decode(body)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(malformed)?;
    if grant.space != space {
        return Err(Problems::one(Problem::error(
            codes::GRANT,
            "the grant is for another space",
        )));
    }
    grant.check(env.now_ms)?;
    Ok(grant)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(env: &Env) -> Grant {
        Grant {
            space: "home-a".into(),
            run: "20261204-backblaze-archive-example-source-bucket-000001".into(),
            issued_ms: env.now_ms,
            expires_ms: env.now_ms + 3_600_000,
            dry_run: false,
            max_bytes: 1 << 30,
            max_objects: 10_000,
        }
    }

    #[test]
    fn issues_and_verifies() {
        let env = Env::test();
        let t = issue(&env, &grant(&env), b"k").unwrap();
        assert_eq!(verify(&env, &t, b"k", "home-a").unwrap(), grant(&env));
        assert_eq!(
            verify(&env, &t, b"other", "home-a").unwrap_err().codes(),
            ["transfer.signing.mismatch"]
        );
        assert_eq!(
            verify(&env, &t, b"k", "tenant-a").unwrap_err().codes(),
            ["transfer.signing.grant"]
        );
        let late = env.with_now(env.now_ms + 3_600_000);
        assert_eq!(
            verify(&late, &t, b"k", "home-a").unwrap_err().codes(),
            ["transfer.signing.grant"]
        );
        let mut long = grant(&env);
        long.expires_ms = env.now_ms + MAX_GRANT_MS + 1;
        assert!(issue(&env, &long, b"k").is_err());
    }
}
