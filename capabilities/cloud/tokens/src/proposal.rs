//! A proposal as an executor keeps it, from its arrival to its run: its inputs, the plan's digest
//! and lines as planned on arrival, the owner's approval and the run's [`Outcome`]; or, in place
//! of a host plan, a capability write's approval ([`Proposal::write`]); and the lock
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
    /// A capability write proposed in place of a host plan (plan.md B3): `approvals`' record of
    /// its subjects, their digest (the proposal's `digest`), who must approve and its one run.
    /// Its `inputs` are then empty and plan nothing. None for a host plan, and in every
    /// proposal kept before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write: Option<pigeon_approvals::Approval>,
    /// A git write token for the space's canonical repository asked for in place of a host
    /// plan (plan.md A2): the owner approves it with the passkey, the run applies nothing, and
    /// its proposer claims the token once ([`GitToken::claimed_ms`]). Its `inputs` are then
    /// empty. None for every other proposal, and in every proposal kept before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_token: Option<GitToken>,
}

/// A canonical write token's proposal (plan.md A2, A3: used once, to seed the repository).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitToken {
    /// The repository, by its name in the namespace.
    pub repo: String,
    /// How long the token lives once claimed, in seconds.
    pub ttl_s: u64,
    /// When its proposer took the token: never twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_ms: Option<i64>,
    /// The token's id, once claimed (never its value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_id: Option<String>,
}

impl Proposal {
    /// The write it carries, by its tool's full name (`buckets.hydrate.start`): none for a host
    /// plan.
    pub fn write_tool(&self) -> Option<String> {
        let a = self.write.as_ref()?;
        a.bundle.0.first().map(|s| s.to.tool_ref().to_string())
    }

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
    fn a_proposal_kept_before_writes_reads_as_a_host_plan_and_is_kept_the_same() {
        let kept = r#"{"id":"00aa","created_ms":1,"expires_ms":2,"status":"pending","by":"owner",
            "inputs":{"record":"","host":"","site":null,"bundle":null},"digest":"v1:00",
            "lines":["create bucket b"],"kinds":["create"],"approval_bundle":"v1:00"}"#;
        let p: Proposal = serde_json::from_str(kept).unwrap();
        assert!(p.write.is_none());
        assert_eq!(p.write_tool(), None);
        let again = serde_json::to_value(&p).unwrap();
        assert!(again.get("write").is_none(), "{again}");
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
