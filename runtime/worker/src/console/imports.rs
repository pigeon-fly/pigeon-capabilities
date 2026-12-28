//! What the console and the executor hand to the `Importer` Durable Object (plan.md B4, B5).
//!
//! The contract between them, fixed before either side is built:
//!
//! - A run is kept at [`writes::import_start::run_key`] as
//!   [`writes::import_start::Queued`]. The console (and B3's dispatch) write it; the
//!   `Importer` owns it after `queued`: it moves `status` through [`Status`] and keeps
//!   `progress` and `updated_ms`. The console only reads it, except to ask a stop
//!   (`stop_asked_ms`, status `stopping`).
//! - The run's own files (`ingest/runs/<run>/`: job, status, checkpoint, report, manifest
//!   parts) are in the content bucket ([`Console::content`]): the space's `DATA`, or
//!   `CONTENT` when the settings still name one (plan.md B10); the console reads them there.
//! - Orders to the `Importer` are collected on the [`Console`] while a request or the
//!   executor's alarm runs ([`Console::order`]), and whoever made the console sends them to
//!   the object after (`/start` and `/stop` with `{"run": ...}`). Losing one loses nothing:
//!   the `Importer`'s alarm also takes every run kept `queued` or `stopping`.
//!
//! [`writes::import_start::run_key`]: super::writes::import_start::run_key
//! [`writes::import_start::Queued`]: super::writes::import_start::Queued
//! [`Console`]: super::Console
//! [`Console::content`]: super::Console::content
//! [`Console::order`]: super::Console::order

use serde::{Deserialize, Serialize};

/// An order for the `Importer`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "order", rename_all = "snake_case")]
pub enum Order {
    /// Take the run kept `queued` and start stepping it.
    Start { run: String },
    /// Stop the run after the object in hand (`buckets.hydrate`'s `Import::stop_now`).
    Stop { run: String },
    /// Stop a stopping run now, without the objects in hand (the console's Stop now, 0.13.2).
    Halt { run: String },
    /// Set the object's alarm if none is set: the executor's watch while `run` is under way
    /// (0.13.2).
    Wake { run: String },
    /// Write the approved tree of run `run` kept at `writes::tree_task_key` (0.21.0).
    Tree { run: String },
    /// Step the exports now (`crate::export`): run `run` was approved, or asked to stop.
    Export { run: String },
    /// Step the transcodes now (`crate::transcode`): run `run` was approved, or asked to stop.
    Transcode { run: String },
    /// Step the dehydrates now (`crate::dehydrate`, 0.21.12): run `run` was approved, or
    /// asked to stop.
    Dehydrate { run: String },
}

impl Order {
    /// The object's path for it.
    pub fn path(&self) -> &'static str {
        match self {
            Order::Start { .. } => "/start",
            Order::Stop { .. } => "/stop",
            Order::Halt { .. } => "/halt",
            Order::Wake { .. } => "/wake",
            Order::Tree { .. } => "/tree",
            Order::Export { .. } => "/export",
            Order::Dehydrate { .. } => "/dehydrate",
            Order::Transcode { .. } => "/transcode",
        }
    }

    /// The run it names.
    pub fn run(&self) -> &str {
        match self {
            Order::Start { run }
            | Order::Stop { run }
            | Order::Halt { run }
            | Order::Wake { run }
            | Order::Tree { run }
            | Order::Export { run }
            | Order::Dehydrate { run }
            | Order::Transcode { run } => run,
        }
    }
}

/// Where the space's `Importer` notes how it is doing (0.21.2), for the console's status: its
/// last alarm, its last order and its last error. Only the space's object writes it, not a
/// shard's.
pub const HEALTH_KEY: &str = "_pigeon/console/importer.json";

/// The `Importer`'s health as kept at [`HEALTH_KEY`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alarm_began_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alarm_ended_ms: Option<i64>,
    /// When the alarm after it is set for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_ms: Option<i64>,
    /// The last order's path and run, as `/tree run-1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_ms: Option<i64>,
    /// What the object answered it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_said: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_ms: Option<i64>,
    /// An alarm that began and never ended (its isolate lost, 0.21.3): when it began and the
    /// last stage it reached, as the next alarm found them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lost_began_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lost_stage: Option<String>,
    /// The executor's last wake (0.21.3): `woken` (no alarm was set), `awake` (one was), or
    /// `overdue` (one was set long past and was set again now).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_ms: Option<i64>,
}

/// Where a kept run is, as its record's `status` says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Approved, not yet taken by the `Importer`.
    Queued,
    /// Being stepped.
    Running,
    /// A stop was asked; it ends after the object in hand.
    Stopping,
    /// Ended by a stop, its time or its budget: it continues from its checkpoint.
    Stopped,
    Done,
    Failed,
    /// Its snapshot idled past `buckets.hydrate`'s `MAX_IDLE_MS`: it waits for the owner to
    /// restart or abandon it.
    Idle,
    /// Given up by the owner.
    Abandoned,
}

impl Status {
    /// As the record keeps it.
    pub fn word(self) -> &'static str {
        match self {
            Status::Queued => "queued",
            Status::Running => "running",
            Status::Stopping => "stopping",
            Status::Stopped => "stopped",
            Status::Done => "done",
            Status::Failed => "failed",
            Status::Idle => "idle",
            Status::Abandoned => "abandoned",
        }
    }

    /// The status a record's word names; none for another word.
    pub fn from_word(word: &str) -> Option<Status> {
        serde_json::from_value(serde_json::Value::String(word.to_owned())).ok()
    }

    /// Whether a stop may be asked.
    pub fn stoppable(self) -> bool {
        matches!(self, Status::Queued | Status::Running)
    }

    /// Whether the `Importer` may have it in hand: queued, running or stopping. The executor
    /// watches the `Importer` while any is (0.13.2).
    pub fn under_way(self) -> bool {
        matches!(self, Status::Queued | Status::Running | Status::Stopping)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_name_their_path_and_run() {
        let o = Order::Stop {
            run: "run-1".into(),
        };
        assert_eq!(o.path(), "/stop");
        assert_eq!(o.run(), "run-1");
        assert_eq!(
            serde_json::to_value(&o).unwrap(),
            serde_json::json!({"order": "stop", "run": "run-1"})
        );
        assert_eq!(Status::Stopping.word(), "stopping");
        assert!(!Status::Done.stoppable());
        let halt = Order::Halt {
            run: "run-1".into(),
        };
        let wake = Order::Wake {
            run: "run-1".into(),
        };
        assert_eq!((halt.path(), wake.path()), ("/halt", "/wake"));
        assert_eq!(wake.run(), "run-1");
        for s in [Status::Queued, Status::Running, Status::Stopping] {
            assert!(s.under_way(), "{s:?}");
        }
        for s in [
            Status::Stopped,
            Status::Done,
            Status::Failed,
            Status::Idle,
            Status::Abandoned,
        ] {
            assert!(!s.under_way(), "{s:?}");
        }
    }
}
