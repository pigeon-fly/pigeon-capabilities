//! Federation across platforms in the Worker (plan.md, "Owned through federation", N7). So far,
//! the assertion ids it has seen: an assertion another platform signs (a token exchange or an
//! approval) is used once, so its `jti` is kept until the assertion could no longer be in time,
//! and `identity.oauth`'s checks are given it as seen.
//!
//! Each id is one object, `_pigeon/federation/seen/<sha256 of the jti>`, in the host's state
//! bucket (the data bucket). Its write time is its age: [`clear`] deletes those past
//! [`SEEN_KEEP_MS`], which outlasts any assertion's lifetime and the clock skew allowed on
//! both sides. Seen-then-remembered is not atomic: two requests carrying the same assertion at
//! the same instant could both pass this check. What either could do is bounded elsewhere: an
//! approval fills its slot by a conditional write, so it counts once, and an exchanged token is
//! a read, scoped and short.

use pigeon_identity_oauth::exchange::{MAX_LIFETIME_S, SKEW_S};
use sha2::{Digest, Sha256};

use crate::store::Store;

/// Where the seen ids are kept, under the host's prefix.
pub const SEEN: &str = "_pigeon/federation/seen/";

/// How long a seen id is kept: an assertion's longest life, the skew allowed before its `iat`
/// and after its `exp`, and as much again in hand.
pub const SEEN_KEEP_MS: i64 = 2 * (MAX_LIFETIME_S + 2 * SKEW_S) * 1000;

/// The object a `jti` is kept at: hashed, so any id the issuer chose is one key.
pub fn seen_key(jti: &str) -> String {
    format!("{SEEN}{}", hex::encode(Sha256::digest(jti.as_bytes())))
}

/// The ids among `[jti]` this Worker has seen and still keeps, as the checks take them.
pub async fn seen<S: Store>(store: &S, jti: &str) -> Result<Vec<String>, String> {
    Ok(if store.has(&seen_key(jti)).await? {
        vec![jti.to_owned()]
    } else {
        Vec::new()
    })
}

/// Keeps `jti` as seen: called once an assertion carrying it has been accepted.
pub async fn remember<S: Store>(store: &S, jti: &str) -> Result<(), String> {
    store
        .put(
            &seen_key(jti),
            b"{}".to_vec(),
            "application/json",
            Some("no-store"),
        )
        .await
}

/// Deletes the seen ids older than [`SEEN_KEEP_MS`] at `now_ms`.
pub async fn clear<S: Store>(store: &S, now_ms: i64) -> Result<(), String> {
    for l in store.list(SEEN).await? {
        if l.uploaded_ms + SEEN_KEEP_MS < now_ms {
            store.delete(&l.key).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::store::memory::Memory;

    #[test]
    fn an_id_is_seen_once_remembered_until_it_is_cleared() {
        pollster::block_on(async {
            let m = Memory::default();
            *m.now_ms.borrow_mut() = 1_000;
            assert!(seen(&m, "jti-1").await.unwrap().is_empty());
            remember(&m, "jti-1").await.unwrap();
            assert_eq!(seen(&m, "jti-1").await.unwrap(), vec!["jti-1".to_owned()]);
            assert!(seen(&m, "jti-2").await.unwrap().is_empty());
            // Kept while an assertion with it could still be in time.
            clear(&m, 1_000 + SEEN_KEEP_MS).await.unwrap();
            assert_eq!(seen(&m, "jti-1").await.unwrap().len(), 1);
            // Gone after.
            clear(&m, 1_001 + SEEN_KEEP_MS).await.unwrap();
            assert!(seen(&m, "jti-1").await.unwrap().is_empty());
        });
    }

    #[test]
    fn an_id_is_kept_under_its_hash_and_longer_than_any_assertion_lives() {
        let k = seen_key("../odd id/");
        assert!(k.starts_with(SEEN));
        assert_eq!(k.len(), SEEN.len() + 64);
        const { assert!(SEEN_KEEP_MS > (MAX_LIFETIME_S + 2 * SKEW_S) * 1000) };
    }
}
