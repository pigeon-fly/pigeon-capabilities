//! **Approve all** (runtime 0.21.1): the owner approving, with one passkey, every proposal
//! their page shows waiting: this space's and the trusted spaces' they approve.
//!
//! The page sends the list it shows ([`ApproveAll`]); the console keeps it as a batch for
//! [`APPROVE_ALL_TTL_MS`] and answers the passkey's options for exactly that list
//! ([`ApproveAllBegun`]): the passkey binds each proposal as its own approval would. The
//! assertion ([`ApproveAllFinish`]) is checked once; then each proposal, in the list's order,
//! goes through its own way as if approved alone, or is skipped with why
//! ([`ApproveAllDone`]). Nothing listed later is covered, and a batch is used once.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::federation::{RemoteKind, RemoteTarget};

pub const APPROVE_ALL_BEGIN: &str = "/_pigeon/console/approve-all/begin";
pub const APPROVE_ALL_FINISH: &str = "/_pigeon/console/approve-all/finish";

/// How long a batch waits for its passkey: 5 minutes.
pub const APPROVE_ALL_TTL_MS: i64 = 5 * 60 * 1000;

/// The most proposals one batch approves.
pub const APPROVE_ALL_MAX: usize = 50;

/// Where batches are kept, by id, until used or expired.
pub const BATCHES: &str = "_pigeon/console/approve-all/";

/// The object batch `id` is kept at.
pub fn batch_key(id: &str) -> String {
    format!("{BATCHES}{id}.json")
}

/// A proposal as the page showed it waiting: this space's (no platform) or a trusted
/// space's on another platform.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    pub space: String,
    pub id: String,
    /// The digest its card showed.
    pub digest: String,
    /// A trusted space's: a plan's or a capability write's.
    #[serde(default)]
    pub kind: RemoteKind,
}

impl BatchItem {
    /// A trusted space's proposal, as its own approval names it; none for this space's.
    pub fn remote(&self) -> Option<RemoteTarget> {
        self.platform.as_ref().map(|platform| RemoteTarget {
            platform: platform.clone(),
            space: self.space.clone(),
            id: self.id.clone(),
            digest: self.digest.clone(),
            kind: self.kind,
        })
    }

    /// Whether two name the same proposal.
    pub fn same(&self, o: &BatchItem) -> bool {
        self.platform == o.platform && self.space == o.space && self.id == o.id
    }
}

/// What [`APPROVE_ALL_BEGIN`] is sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApproveAll {
    pub items: Vec<BatchItem>,
}

/// One proposal's outcome: `approved`, `skipped` (it no longer waits as listed, or is not one
/// this console approves) or `failed` (its approval was refused or not sent).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    pub space: String,
    pub id: String,
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl BatchResult {
    pub fn of(item: &BatchItem, outcome: &str, reason: Option<String>) -> BatchResult {
        BatchResult {
            platform: item.platform.clone(),
            space: item.space.clone(),
            id: item.id.clone(),
            outcome: outcome.to_owned(),
            reason,
        }
    }
}

/// [`APPROVE_ALL_BEGIN`]'s answer: the batch, the passkey's options for it, and the
/// proposals left out of it already (`skipped`, with why).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApproveAllBegun {
    pub batch: String,
    pub options: Value,
    pub expires_ms: i64,
    /// How many the passkey approves.
    pub count: usize,
    #[serde(default)]
    pub skipped: Vec<BatchResult>,
}

/// What [`APPROVE_ALL_FINISH`] is sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApproveAllFinish {
    pub batch: String,
    pub assertion: Value,
}

/// [`APPROVE_ALL_FINISH`]'s answer: each proposal listed, in order, with its outcome.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApproveAllDone {
    pub ok: bool,
    pub batch: String,
    pub results: Vec<BatchResult>,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_local_item_names_no_platform_and_a_remote_one_its_target() {
        let local: BatchItem =
            serde_json::from_str(r#"{"space":"home-a","id":"p1","digest":"d1"}"#).unwrap();
        assert!(local.remote().is_none());
        let remote: BatchItem = serde_json::from_str(
            r#"{"platform":"platform-b.example.test","space":"home-b","id":"p2","digest":"d2","kind":"write"}"#,
        )
        .unwrap();
        let t = remote.remote().unwrap();
        assert_eq!((t.space.as_str(), t.kind), ("home-b", RemoteKind::Write));
        assert!(!local.same(&remote));
        assert!(
            serde_json::from_str::<BatchItem>(r#"{"space":"a","id":"b","digest":"c","x":1}"#)
                .is_err()
        );
    }
}
