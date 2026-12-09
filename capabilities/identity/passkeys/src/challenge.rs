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

/// The action of an approval across platforms: the owner approving, here, a proposal waiting
/// on another platform.
pub const APPROVE_REMOTE: &str = "approve-remote";
/// The action of a proposer key issued (or revoked) across platforms: the owner, here, for a
/// space on another platform. Never [`APPROVE_REMOTE`], so neither ceremony's challenge answers
/// the other's.
pub const PROPOSER_REMOTE: &str = "proposer-remote";

/// What the owner's passkey binds when they approve a proposal waiting on `platform`: the
/// person, that platform, space and proposal, and the plan's digest. The purpose the console
/// has used since approvals crossed platforms.
pub fn approve_remote_purpose(
    person: &str,
    platform: &str,
    space: &str,
    proposal: &str,
    plan: &str,
) -> String {
    let d = write_digest(
        APPROVE_REMOTE,
        person,
        &json!({"platform": platform, "space": space, "proposal": proposal}),
        &json!({"plan": plan}),
        None,
    );
    purpose(APPROVE_REMOTE, &d)
}

/// A proposer key for a space on another platform, as the owner's passkey binds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposerBinding {
    /// The other platform.
    pub platform: String,
    /// The space there the key proposes to.
    pub space: String,
    /// The key's hash; to revoke, its id.
    pub key_hash: String,
    pub label: String,
    /// When the key ends; 0 to revoke.
    pub expires_ms: i64,
    pub revoke: bool,
}

/// The digest a proposer key's ceremony binds: the person, the platform and space, and the
/// key, its label, expiry and whether it is revoked.
pub fn proposer_digest(person: &str, b: &ProposerBinding) -> Digest {
    write_digest(
        PROPOSER_REMOTE,
        person,
        &json!({"platform": b.platform, "space": b.space}),
        &json!({
            "key_hash": b.key_hash,
            "label": b.label,
            "expires_ms": b.expires_ms,
            "revoke": b.revoke,
        }),
        None,
    )
}

/// The challenge purpose of a proposer key's ceremony (`console:write:proposer-remote:v1:…`).
pub fn proposer_purpose(person: &str, b: &ProposerBinding) -> String {
    purpose(PROPOSER_REMOTE, &proposer_digest(person, b))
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

    fn binding() -> ProposerBinding {
        ProposerBinding {
            platform: "example.test".into(),
            space: "tenant-a".into(),
            key_hash: "3f1c0e6b2a9d4e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d1e0f9a8b7c6d5e4f".into(),
            label: "laptop".into(),
            expires_ms: 1_000,
            revoke: false,
        }
    }

    #[test]
    fn a_proposer_ceremony_binds_every_field_and_is_never_an_approvals() {
        let p = proposer_purpose("person-b", &binding());
        assert!(p.starts_with("console:write:proposer-remote:v1:"));
        let changes: [fn(&mut ProposerBinding); 6] = [
            |b| b.platform = "platform-c.example.test".into(),
            |b| b.space = "tenant-b".into(),
            |b| b.key_hash = "3f1c0e6b2a9d".into(),
            |b| b.label = "phone".into(),
            |b| b.expires_ms = 2_000,
            |b| b.revoke = true,
        ];
        for change in changes {
            let mut b = binding();
            change(&mut b);
            assert_ne!(proposer_purpose("person-b", &b), p, "{b:?}");
        }
        assert_ne!(proposer_purpose("person-c", &binding()), p);

        let a = approve_remote_purpose("person-b", "example.test", "tenant-a", "a1b2c3", "v1:00");
        assert!(a.starts_with("console:write:approve-remote:v1:"));
        let env = Env::test();
        let mut stored = Some(issue(&env, &a));
        assert!(
            redeem(&mut stored, &p, env.now_ms).is_err(),
            "an approval's challenge answers no proposer key's"
        );
        let mut stored = Some(issue(&env, &p));
        assert!(
            redeem(&mut stored, &a, env.now_ms).is_err(),
            "nor a proposer key's an approval's"
        );
    }
}
