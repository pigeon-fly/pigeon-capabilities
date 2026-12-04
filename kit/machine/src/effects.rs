//! Effects every machine may ask for, and what the host answers (design.md, "Machines wait as
//! an effect", "Machines reach spaces the same way").
//!
//! A machine embeds these in its own effect type:
//!
//! ```
//! use pigeon_kit_machine::Common;
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize)]
//! #[serde(untagged)]
//! enum Effect {
//!     Common(Common),
//!     // Mail(imap::Request), Upload(transfer::Frame), …
//! }
//! ```

use pigeon_kit_address::Address;
use pigeon_kit_change::Subject;
use pigeon_kit_problem::Problems;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// An effect any machine may ask for. On the wire: `{"effect": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum Common {
    /// File a subject for approval; the machine answers `Step::Wait` until the outcome comes.
    Approve(Subject),
    /// Call a tool in a space the connection reaches.
    Call { to: Address, args: Value },
    /// Save the snapshot before going on.
    Checkpoint,
    /// Wait, for pacing or backoff.
    Sleep { ms: u64 },
    /// Report progress, for the host's bars.
    Progress(Progress),
}

impl Common {
    /// The kind's name, as a declaration's `machine.effects` lists it.
    pub fn kind(&self) -> &'static str {
        match self {
            Common::Approve(_) => "approve",
            Common::Call { .. } => "call",
            Common::Checkpoint => "checkpoint",
            Common::Sleep { .. } => "sleep",
            Common::Progress(_) => "progress",
        }
    }
}

/// How far a run is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    /// What is being counted (`messages`, `bytes`).
    pub unit: String,
    pub done: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// A short line for the person.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

/// What a host answers to a [`Common`] effect. On the wire: `{"reply": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    /// The subject was approved; `digest` is the approved subject's digest.
    Approved { digest: String },
    /// The approval was refused, expired or went stale.
    Declined { problems: Problems },
    /// The call answered.
    Answered { value: Value },
    /// The call, or another effect, did not work.
    Failed { problems: Problems },
    /// The checkpoint is saved, the sleep is over, the progress is shown.
    Done,
}
