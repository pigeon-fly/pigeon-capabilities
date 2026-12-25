//! What a dehydrate run keeps of each blob in the space's index (a table of its own, one row
//! per blob): where it is in the dehydrate, and on what evidence. A run reads it back with the
//! blob ([`Mark`]), so a later run tombstones only what a verify proved, and a restore knows
//! where purged bytes are.

use serde::{Deserialize, Serialize};

use crate::judge::{Evidence, Reason};
use crate::map::Location;

/// Where a blob is in the dehydrate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkState {
    /// The rules keep it: [`Mark::reason`] says why.
    Kept,
    /// Its copy was read back and hashed, and passes every rule but perhaps the lock.
    Verified,
    /// Verified, and its copy locked long enough.
    Locked,
    /// Its tombstone is open: hidden as dehydrated, its bytes still in the space's bucket.
    Tombstoned,
    /// Its bytes are gone from the space's bucket: [`Mark::location`] holds them.
    Purged,
    /// Its dehydrate was undone (bytes kept, or read back).
    Restored,
}

/// One blob's row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mark {
    pub sha256: String,
    pub state: MarkState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
    /// [`crate::evidence_digest`] of the evidence and location.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// The run that wrote it, and when.
    pub run: String,
    pub at_ms: i64,
}
