//! Deletes are tombstones; a purge is separate.
//!
//! Deleting content writes a [`Tombstone`]: the blob is hidden from every read, its index row
//! goes, and its bytes stay, so the delete can be undone ([`Tombstone::restore`]) until it is
//! purged. A purge removes the bytes for good, only once the tombstone's grace has passed
//! ([`Tombstone::purgeable`]), and is its own destructive write, approved on its own. This is
//! the platform's archive deletion (`ingest/archive_delete.rs`: a tombstone fences the index
//! row, then the object goes, then the tombstone closes) with its two halves pulled apart.

use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::address::valid_sha256;
use crate::codes;

/// How long a tombstone keeps its bytes by default before they may be purged.
pub const DEFAULT_GRACE_MS: u64 = 7 * 24 * 3_600_000;

/// Where a tombstone is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Hidden; the bytes are kept.
    Open,
    /// Undone: visible again.
    Restored,
    /// The bytes are gone for good.
    Purged,
}

/// One deleted blob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tombstone {
    pub sha256: String,
    /// Why, in words for the person (`redundant archive`, `removed by the owner`).
    pub reason: String,
    /// The approval the delete ran under.
    pub approval: String,
    /// The digest of the evidence the delete was decided on, when there was one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub evidence: String,
    pub at_ms: i64,
    /// The earliest a purge may remove the bytes.
    pub purge_after_ms: i64,
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_ms: Option<i64>,
}

impl Tombstone {
    /// A tombstone for `sha256` written now, purgeable after `grace_ms`.
    pub fn new(
        env: &Env,
        sha256: &str,
        reason: &str,
        approval: &str,
        grace_ms: u64,
    ) -> Result<Self, Problems> {
        if !valid_sha256(sha256) {
            return Err(Problems::one(Problem::error(
                codes::DIGEST,
                "a SHA-256 is 64 lowercase hex digits",
            )));
        }
        Ok(Tombstone {
            sha256: sha256.into(),
            reason: reason.into(),
            approval: approval.into(),
            evidence: String::new(),
            at_ms: env.now_ms,
            purge_after_ms: env
                .now_ms
                .saturating_add(i64::try_from(grace_ms).unwrap_or(i64::MAX)),
            state: State::Open,
            closed_ms: None,
        })
    }

    /// Whether it hides its blob.
    pub fn hides(&self) -> bool {
        matches!(self.state, State::Open | State::Purged)
    }

    /// Whether a purge may remove the bytes at `now_ms`: `content.tombstone` unless it is open,
    /// `content.not_yet` before its grace ends.
    pub fn purgeable(&self, now_ms: i64) -> Result<(), Problems> {
        if self.state != State::Open {
            return Err(Problems::one(
                Problem::error(
                    codes::TOMBSTONE,
                    format!("the tombstone of {} is not open", self.sha256),
                )
                .with(
                    "state",
                    serde_json::to_value(self.state).unwrap_or_default(),
                ),
            ));
        }
        if now_ms < self.purge_after_ms {
            return Err(Problems::one(
                Problem::error(
                    codes::NOT_YET,
                    format!(
                        "{} may be purged from {}",
                        self.sha256,
                        pigeon_kit::env::format_time(self.purge_after_ms)
                    ),
                )
                .with("purge_after_ms", self.purge_after_ms)
                .retry(u64::try_from(self.purge_after_ms - now_ms).unwrap_or(0)),
            ));
        }
        Ok(())
    }

    /// Records the purge done (`content.tombstone` unless purgeable then).
    pub fn purged(&mut self, now_ms: i64) -> Result<(), Problems> {
        self.purgeable(now_ms)?;
        self.state = State::Purged;
        self.closed_ms = Some(now_ms);
        Ok(())
    }

    /// Undoes the delete: `content.tombstone` once purged (the bytes are gone).
    pub fn restore(&mut self, now_ms: i64) -> Result<(), Problems> {
        match self.state {
            State::Open => {
                self.state = State::Restored;
                self.closed_ms = Some(now_ms);
                Ok(())
            }
            State::Restored => Ok(()),
            State::Purged => Err(Problems::one(Problem::error(
                codes::TOMBSTONE,
                format!("{} was purged: its bytes are gone", self.sha256),
            ))),
        }
    }
}

/// Whether `sha256` is visible given the tombstones: none of them hides it.
pub fn visible(sha256: &str, tombstones: &[Tombstone]) -> bool {
    !tombstones.iter().any(|t| t.sha256 == sha256 && t.hides())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_then_purge_after_grace() {
        let env = Env::test();
        let sha = "1".repeat(64);
        let mut t = Tombstone::new(&env, &sha, "redundant archive", "apr-1", 1000).unwrap();
        assert!(!visible(&sha, std::slice::from_ref(&t)));
        assert_eq!(
            t.purgeable(env.now_ms).unwrap_err().codes(),
            ["content.not_yet"]
        );
        let mut undone = t.clone();
        undone.restore(env.now_ms + 1).unwrap();
        assert!(visible(&sha, &[undone.clone()]));
        assert_eq!(
            undone.purgeable(env.now_ms + 5000).unwrap_err().codes(),
            ["content.tombstone"]
        );
        t.purged(env.now_ms + 1000).unwrap();
        assert_eq!(
            t.restore(env.now_ms + 2000).unwrap_err().codes(),
            ["content.tombstone"]
        );
        assert!(Tombstone::new(&env, "x", "", "", 0).is_err());
    }
}
