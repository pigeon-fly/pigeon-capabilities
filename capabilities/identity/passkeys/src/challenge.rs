//! Challenges and what they are bound to: the pure parts of the platform's console write path
//! (`console/write.rs`: the purpose binding and the one-time challenge).
//!
//! A ceremony's challenge is issued for one **purpose**, a string naming the action and the
//! digest of exactly what the passkey approves (`console:write:secret:v1:…`). The host keeps
//! it for [`CHALLENGE_TTL_MS`] and gives it out once ([`redeem`]); `finish` works the purpose
//! out again from what it is sent now, so a changed body finds no challenge.

use pigeon_kit::change::canonical;
use pigeon_kit::{Digest, Env, Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::codes;
use crate::webauthn::b64url;

/// How long a challenge may be answered, in milliseconds.
pub const CHALLENGE_TTL_MS: i64 = 5 * 60 * 1000;

/// A challenge as the host keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Challenge {
    pub purpose: String,
    /// 32 bytes from the [`Env`], base64url.
    pub challenge: String,
    pub expires_ms: i64,
}

/// A new challenge for `purpose`, from `env`'s entropy.
pub fn issue(env: &Env, purpose: &str) -> Challenge {
    let bytes: [u8; 32] = env.bytes(&format!("identity.passkeys.challenge:{purpose}"));
    Challenge {
        purpose: purpose.to_owned(),
        challenge: b64url(&bytes),
        expires_ms: env.now_ms + CHALLENGE_TTL_MS,
    }
}

/// Takes the stored challenge for `purpose` at `now_ms`: it is gone after, whether it was
/// answered or not, so it is used once. One past its time, or for another purpose, is refused.
pub fn redeem(
    stored: &mut Option<Challenge>,
    purpose: &str,
    now_ms: i64,
) -> Result<String, Problems> {
    match stored.take() {
        Some(s) if s.expires_ms > now_ms && s.purpose == purpose => Ok(s.challenge),
        _ => Err(Problems::one(Problem::error(
            codes::CHALLENGE,
            "this challenge is used, has expired, or is for something else",
        ))),
    }
}

/// The digest a passkey-bound write is bound to: the person, the action, its target, the
/// change as bound (a secret's value only as its hash), and for an answer its approval's own
/// digest.
pub fn write_digest(
    action: &str,
    person: &str,
    target: &Value,
    bound: &Value,
    anchor: Option<&str>,
) -> Digest {
    Digest::of(
        "identity.passkeys.write",
        &json!({
            "action": action,
            "person": person,
            "target": target,
            "change": bound,
            "anchor": anchor,
        }),
    )
}

/// The challenge purpose for a write with `digest`.
pub fn purpose(action: &str, digest: &Digest) -> String {
    format!("console:write:{action}:{digest}")
}

/// How a secret's value is bound, and kept out of every record: base64url(SHA-256(value)),
/// the value trimmed. The browser computes the same before `begin`, so the value is sent once.
pub fn value_hash(value: &str) -> String {
    b64url(&Sha256::digest(value.trim().as_bytes()))
}

/// The canonical text a digest is over, for a reader checking one by hand.
pub fn bound_text(
    action: &str,
    person: &str,
    target: &Value,
    bound: &Value,
    anchor: Option<&str>,
) -> String {
    canonical(&json!({
        "action": action, "person": person, "target": target, "change": bound, "anchor": anchor,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn used_once_in_time_for_its_purpose() {
        let env = Env::test();
        let c = issue(&env, "console:write:secret:v1:00");
        assert_eq!(c.challenge.len(), 43);
        let mut stored = Some(c.clone());
        assert_eq!(
            redeem(&mut stored, &c.purpose, env.now_ms).unwrap(),
            c.challenge
        );
        assert!(redeem(&mut stored, &c.purpose, env.now_ms).is_err(), "used");
        let mut stored = Some(c.clone());
        assert!(redeem(&mut stored, "console:write:secret:v1:01", env.now_ms).is_err());
        assert!(stored.is_none(), "a wrong purpose spends it too");
        let mut stored = Some(c.clone());
        assert!(
            redeem(&mut stored, &c.purpose, c.expires_ms).is_err(),
            "expired"
        );
        assert_ne!(issue(&env, "a").challenge, issue(&env, "b").challenge);
    }

    #[test]
    fn a_changed_body_is_another_purpose() {
        let t = json!({"space": "home-a", "capability": "buckets.backblaze", "slot": "application_key"});
        let a = write_digest(
            "secret",
            "person-b",
            &t,
            &json!({"hash": value_hash("k1")}),
            None,
        );
        let b = write_digest(
            "secret",
            "person-b",
            &t,
            &json!({"hash": value_hash("k2")}),
            None,
        );
        let c = write_digest(
            "secret",
            "person-c",
            &t,
            &json!({"hash": value_hash("k1")}),
            None,
        );
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert!(purpose("secret", &a).starts_with("console:write:secret:v1:"));
        assert_eq!(value_hash(" k1 "), value_hash("k1"));
        assert!(
            bound_text("secret", "person-b", &t, &json!({}), None).contains("buckets.backblaze")
        );
    }
}
