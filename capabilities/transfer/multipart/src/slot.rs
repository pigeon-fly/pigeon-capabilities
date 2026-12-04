//! The destination's slot for one upload: one row per run and blob, changed only by
//! compare-and-swap, so of two concurrent starts exactly one initiates. The host keeps the row
//! and the bucket; these functions decide. Ported from the platform's
//! `ingest/immutable_multipart.rs` (`Saved`, `Started`, `start`), its awaits pulled out.

use serde::{Deserialize, Serialize};

use crate::checkpoint::Checkpoint;
use crate::completion::Reconciliation;
use crate::write::Write;

/// How long an initiation may hold its slot before another start reclaims it.
pub const STARTING_LEASE_MS: u64 = 30_000;
/// Waits before asking again after another initiation is in flight: about 50 s in all, past
/// the lease.
pub const STARTING_PAUSES_MS: [u64; 5] = [1_000, 3_000, 8_000, 15_000, 25_000];

/// The slot's row.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Saved {
    /// An initiation in flight since `since_ms` (none: from before the lease, reclaimable).
    Starting {
        write: Write,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since_ms: Option<u64>,
    },
    Open {
        id: String,
        checkpoint: Checkpoint,
    },
    Published {
        write: Write,
    },
    Closed {
        write: Write,
    },
}

impl Saved {
    pub fn write(&self) -> &Write {
        match self {
            Self::Starting { write, .. } | Self::Published { write } | Self::Closed { write } => {
                write
            }
            Self::Open { checkpoint, .. } => &checkpoint.write,
        }
    }

    /// The row's text, the value every compare-and-swap compares.
    pub fn encode(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// What a start answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Started {
    Open,
    Published,
    /// The slot holds a different size or key.
    Different,
    /// The slot's upload was closed without publishing.
    Closed,
    /// The destination already holds an object this start cannot prove is ours.
    Exists,
    /// Another initiation is in flight, within its lease: ask again soon.
    InProgress,
    /// The run's write budget refused the size.
    Budget,
    /// The slot changed while this initiation ran: ask again.
    Superseded,
}

impl Started {
    /// The HTTP status and `state` the destination answers.
    pub fn reply(&self) -> (u16, &'static str) {
        match self {
            Self::Open => (200, "open"),
            Self::Published => (200, "published"),
            Self::Different => (409, "different upload already reserved"),
            Self::Closed => (409, "upload closed"),
            Self::Exists => (412, "destination already exists"),
            Self::InProgress => (409, "upload initiation unresolved"),
            Self::Budget => (429, "upload exceeds the admitted run budget"),
            Self::Superseded => (409, "multipart initiation checkpoint changed"),
        }
    }
}

/// Whether a start's refusal (status and body) means another initiation is in flight or was
/// just superseded: the same request soon gets an answer.
pub fn initiation_pending(status: u16, body: &[u8]) -> bool {
    status == 409
        && serde_json::from_slice::<serde_json::Value>(body).is_ok_and(|v| {
            matches!(
                v["state"].as_str(),
                Some(
                    "upload initiation unresolved"
                        | "another initiation is in progress"
                        | "multipart initiation checkpoint changed"
                )
            )
        })
}

/// The first decision of a start, from the row (if any).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Begin {
    /// Answer now.
    Answer(Started),
    /// Look at the bucket's object for this write first (the row's own write when reclaiming
    /// a stale initiation: its identity is kept), then [`after_head`].
    Head(Write),
}

/// A start of `write` at `now_ms` given the slot's row.
pub fn begin(prior: Option<&Saved>, write: &Write, now_ms: u64) -> Begin {
    let Some(old) = prior else {
        return Begin::Head(write.clone());
    };
    if old.write().size != write.size || old.write().key() != write.key() {
        return Begin::Answer(Started::Different);
    }
    match old {
        Saved::Open { .. } => Begin::Answer(Started::Open),
        Saved::Published { .. } => Begin::Answer(Started::Published),
        Saved::Closed { .. } => Begin::Answer(Started::Closed),
        Saved::Starting { write, since_ms } => {
            if since_ms.is_some_and(|t| now_ms < t.saturating_add(STARTING_LEASE_MS)) {
                Begin::Answer(Started::InProgress)
            } else {
                Begin::Head(write.clone())
            }
        }
    }
}

/// What follows the bucket's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AfterHead {
    /// Swap the row to `next` (when some) and answer.
    Answer {
        next: Option<Saved>,
        started: Started,
    },
    /// Swap (or insert) the row to this fresh `Starting`, charge the budget, create the
    /// upload, then swap to `Open`; a lost swap answers [`Started::Superseded`] or
    /// [`Started::InProgress`].
    Initiate(Saved),
}

/// After [`Begin::Head`] for `write` (the write it named), with a row or none.
pub fn after_head(
    prior: Option<&Saved>,
    write: &Write,
    head: Reconciliation,
    now_ms: u64,
) -> AfterHead {
    match (prior, head) {
        (Some(_), Reconciliation::Ours) => AfterHead::Answer {
            next: Some(Saved::Published {
                write: write.clone(),
            }),
            started: Started::Published,
        },
        (Some(_), Reconciliation::AlreadyPresent) => AfterHead::Answer {
            next: Some(Saved::Closed {
                write: write.clone(),
            }),
            started: Started::Exists,
        },
        // This start did not verify the existing object's bytes itself.
        (None, Reconciliation::Ours | Reconciliation::AlreadyPresent) => AfterHead::Answer {
            next: None,
            started: Started::Exists,
        },
        (_, Reconciliation::Unresolved) => AfterHead::Initiate(Saved::Starting {
            write: write.clone(),
            since_ms: Some(now_ms),
        }),
    }
}

/// The row once the upload `id` is made: open, from no verified part.
pub fn opened(write: Write, id: &str) -> Saved {
    Saved::Open {
        id: id.into(),
        checkpoint: Checkpoint::new(write),
    }
}
