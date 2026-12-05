//! A proposal as an executor keeps it, from its arrival to its run: its inputs, the plan's digest
//! and lines as planned on arrival, the owner's approval and the run's [`Outcome`]; and the lock
//! that lets one run at a time, with how long each kind of object is kept. The host keeps them
//! (objects replaced conditionally). Moved from the hosts' own console (plan.md, "H: hosts as
//! data", H1).

use pigeon_spaces_plan::host::proposal::Inputs;
use serde::{Deserialize, Serialize};

use crate::used::Outcome;

/// How long a proposal waits for approval.
pub const PROPOSAL_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// How many proposals may wait at once.
pub const MAX_PENDING: usize = 20;
/// How long the lock holds without being let go: longer than any run.
pub const LOCK_MS: i64 = 14 * 60_000;
/// How long a challenge object is kept past its use.
pub const CHALLENGE_KEEP_MS: i64 = 10 * 60_000;
/// How long a staged artifact no proposal needs is kept.
pub const STAGE_KEEP_MS: i64 = PROPOSAL_TTL_MS;
/// How long finished proposals and token records are kept.
pub const HISTORY_KEEP_MS: i64 = 90 * 24 * 60 * 60 * 1000;

/// Where a proposal is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Waiting for the owner.
    Pending,
    /// Approved with a passkey; the executor has not taken it yet.
    Approved,
    /// The executor is applying it.
    Running,
    Applied,
    /// The executor refused it: the plan changed, or no longer holds.
    Refused,
    Failed,
    Rejected,
    /// Not approved within a day.
    Expired,
}

impl Status {
    /// Where it is, in words.
    pub fn word(self) -> &'static str {
        match self {
            Status::Pending => "waiting",
            Status::Approved => "approved, queued",
            Status::Running => "running",
            Status::Applied => "applied",
            Status::Refused => "refused",
            Status::Failed => "failed",
            Status::Rejected => "rejected",
            Status::Expired => "expired",
        }
    }
}

/// The owner's approval: who, with which passkey, when, and what it bound.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub person: String,
    pub credential: String,
    pub at_ms: i64,
    /// `identity.passkeys::write_digest` of the plan's digest.
    pub binding: String,
}

/// A proposal as kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: String,
    pub created_ms: i64,
    pub expires_ms: i64,
    pub status: Status,
    /// Which proposer key sent it (its id), or the owner.
    pub by: String,
    pub inputs: Inputs,
    /// The plan's digest, as the executor planned it on arrival.
    pub digest: String,
    /// Its steps in words (`spaces.plan`'s own), and their kinds.
    pub lines: Vec<String>,
    pub kinds: Vec<String>,
    /// The approval bundle's digest the plan covers.
    pub approval_bundle: String,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub approval: Option<Approval>,
    #[serde(default)]
    pub outcome: Option<Outcome>,
}

impl Proposal {
    /// Waiting and not expired.
    pub fn open(&self, now_ms: i64) -> bool {
        self.status == Status::Pending && self.expires_ms > now_ms
    }

    /// Where it is, in words: a pending proposal past its time is `expired`.
    pub fn word(&self, now_ms: i64) -> &'static str {
        if self.status == Status::Pending && !self.open(now_ms) {
            "expired"
        } else {
            self.status.word()
        }
    }
}

/// The executor's lock as kept: who holds it, and until when.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    pub holder: Option<String>,
    pub until_ms: i64,
}

impl Lock {
    /// The lock as first written: free.
    pub const FREE: &'static str = r#"{"holder":null,"until_ms":0}"#;
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn the_free_lock_reads_as_free() {
        let l: Lock = serde_json::from_str(Lock::FREE).unwrap();
        assert_eq!(l, Lock::default());
        assert_eq!(serde_json::to_string(&l).unwrap(), Lock::FREE);
    }

    #[test]
    fn a_status_is_kept_in_snake_case_and_said_in_words() {
        assert_eq!(
            serde_json::to_string(&Status::Approved).unwrap(),
            "\"approved\""
        );
        assert_eq!(Status::Approved.word(), "approved, queued");
    }
}
