//! What the `Importer` works through, as traits, so it runs natively in tests: its own SQLite
//! ([`Db`]: the runs, their snapshots, the content index and what a large object's stage or
//! put has done so far), the content bucket ([`Content`]: `DATA`, or `CONTENT` when the
//! settings name one), the source's S3 API ([`Fetch`]), the space's imported buckets read
//! through their bindings ([`Imported`], plan.md S2), the other `Importer` objects of the
//! space ([`Objects`]: a shard's own, and the space's, plan.md V3) and the clock ([`Clock`]).
//! `runtime` binds them to workers-rs; the tests to fakes in memory.

use std::collections::BTreeMap;

use pigeon_content::{Head, Known};
use pigeon_kit::Env;
use serde::{Deserialize, Serialize};

use crate::console::imports::Status;

/// One run as the `Importer` keeps it, beside its snapshot ([`Db::snapshot`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunRow {
    pub run: String,
    pub status: Status,
    /// When it was last stepped or changed.
    pub updated_ms: i64,
    /// An outcome to give the machine first on its next slice: a `sleep`'s `done`.
    #[serde(default)]
    pub answer: Option<String>,
    /// Not stepped before this time (a `sleep`).
    #[serde(default)]
    pub wake_ms: Option<i64>,
    /// The kept record's etag as last read here: a listing that shows it unchanged is not
    /// read again.
    #[serde(default)]
    pub etag: Option<String>,
    /// Why it failed or idles, in a line.
    #[serde(default)]
    pub error: Option<String>,
    /// Resumed once without the idle check: the owner restarted it.
    #[serde(default)]
    pub restart: bool,
    /// A sharded run's shard count (plan.md T4): its row is never stepped, its shards are,
    /// and its status is theirs together. 0 for any other run.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub shards: u32,
    /// The sharded run this one is a shard of: its record is kept at `shard_key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Its last batch did not fit an alarm's subrequests beside the other runs': stepped
    /// alone in the next alarm.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deferred: bool,
    /// When an alarm last stepped it alone (`deferred`), until the other due runs have had a
    /// slice without it (0.13.3): the alarm after a lone one is theirs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alone_ms: Option<i64>,
    /// When its record was last kept with its figures (plan.md V5): none before the first
    /// slice, and for a row an earlier Worker wrote, so its next slice keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_ms: Option<i64>,
    /// Slices stepped since its record was last kept.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unkept: u32,
    /// A sharded run whose shards each step in an `Importer` object of their own (plan.md V3,
    /// runtime 0.16.0): ordered through [`Objects`]. False for one taken before, whose shards
    /// step here as they did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub apart: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl RunRow {
    /// A run taken now, to be stepped.
    pub fn running(run: &str, now_ms: i64) -> RunRow {
        RunRow {
            run: run.to_owned(),
            status: Status::Running,
            updated_ms: now_ms,
            answer: None,
            wake_ms: None,
            etag: None,
            error: None,
            restart: false,
            shards: 0,
            parent: None,
            deferred: false,
            alone_ms: None,
            kept_ms: None,
            unkept: 0,
            apart: false,
        }
    }

    /// Whether the alarm steps it: running, and not a sharded run (its shards are stepped).
    pub fn steps(&self) -> bool {
        self.status == Status::Running && self.shards <= 1
    }

    /// Whether it is stepped by the alarm at `now_ms`.
    pub fn due(&self, now_ms: i64) -> bool {
        self.steps() && self.wake_ms.is_none_or(|w| w <= now_ms)
    }
}

/// The `Importer`'s SQLite storage. Synchronous, as a Durable Object's is. The stop flag is
/// apart from the row ([`Db::ask_stop`]): an order may come while an alarm steps the run, and
/// the alarm's [`Db::put_row`] must not undo it.
pub trait Db {
    /// The row of `run`, without its snapshot.
    fn row(&self, run: &str) -> Result<Option<RunRow>, String>;
    /// Every row, without snapshots.
    fn rows(&self) -> Result<Vec<RunRow>, String>;
    /// Writes the row (never its stop flag).
    fn put_row(&self, row: &RunRow) -> Result<(), String>;
    /// The run's snapshot (a `kit::machine::Snapshot` as JSON), when one was saved.
    fn snapshot(&self, run: &str) -> Result<Option<String>, String>;
    fn put_snapshot(&self, run: &str, snapshot: &str) -> Result<(), String>;
    /// Marks `run` to stop after the object in hand.
    fn ask_stop(&self, run: &str) -> Result<(), String>;
    fn stop_asked(&self, run: &str) -> Result<bool, String>;
    /// What the index holds of `keys` of a source bucket, by key.
    fn lookup(
        &self,
        account: &str,
        bucket: &str,
        keys: &[String],
    ) -> Result<BTreeMap<String, Known>, String>;
    /// Records (or replaces) what the space holds of one source key.
    fn index(&self, account: &str, bucket: &str, key: &str, known: &Known) -> Result<(), String>;
    /// An alarm begins at `now_ms` (0.13.3): kept as begun and not ended. Answers when the
    /// last one began, if it never ended (its isolate lost).
    fn alarm_began(&self, now_ms: i64) -> Result<Option<i64>, String>;
    /// The alarm begun last ended at `now_ms`.
    fn alarm_ended(&self, now_ms: i64) -> Result<(), String>;
    /// What a large object's stage or put has done so far (plan.md V6), by run and slot (the
    /// object's key, and its put's): as JSON, beside the parts it uploaded.
    fn partial(&self, run: &str, slot: &str) -> Result<Option<String>, String>;
    /// Keeps it, or with none forgets it and its parts.
    fn put_partial(&self, run: &str, slot: &str, state: Option<&str>) -> Result<(), String>;
    /// Every slot of `run` with something under way.
    fn partials(&self, run: &str) -> Result<Vec<String>, String>;
    /// Keeps part `number` of a slot as uploaded, with its etag.
    fn put_part(&self, run: &str, slot: &str, number: u16, etag: &str) -> Result<(), String>;
    /// The parts of a slot uploaded, by number.
    fn parts(&self, run: &str, slot: &str) -> Result<Vec<(u16, String)>, String>;
    /// Whether this object steps one shard of a run apart from the space's (plan.md V3):
    /// marked so by its first order, and then never taking a run of its own.
    fn is_shard_object(&self) -> Result<bool, String>;
    fn mark_shard_object(&self) -> Result<(), String>;
}

/// The content bucket: `DATA`, or `CONTENT` when the settings name one (plan.md B10). It holds
/// `blobs/`, `quarantine/` and `ingest/` beside mail's `mail/` and the host's `_pigeon/`.
/// Errors are short texts, never content or a secret.
#[allow(async_fn_in_trait)]
pub trait Content {
    /// The object's size and its `sha256` / `blake3` metadata, if anything is at `key`.
    async fn head(&self, key: &str) -> Result<Option<Head>, String>;
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, String>;
    /// `length` bytes of `key` from `offset`.
    async fn read(&self, key: &str, offset: u64, length: u64) -> Result<Vec<u8>, String>;
    /// Writes `bytes` at `key` only if nothing is there: false when something is. With
    /// `sha256`, the object carries it as metadata and the bucket checks the bytes against it;
    /// with `blake3`, the object carries that too.
    async fn create(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        sha256: Option<&str>,
        blake3: Option<&str>,
    ) -> Result<bool, String>;
    /// Writes `bytes` at `key`, over what is there (a run's own files).
    async fn put(&self, key: &str, bytes: Vec<u8>, content_type: &str) -> Result<(), String>;
    async fn delete(&self, key: &str) -> Result<(), String>;
    /// Starts a multipart upload to `key`, the object to carry `sha256` and `blake3` as
    /// metadata; answers its id.
    async fn start_multipart(
        &self,
        key: &str,
        content_type: &str,
        sha256: Option<&str>,
        blake3: Option<&str>,
    ) -> Result<String, String>;
    /// Uploads part `number` (from 1); answers its etag.
    async fn upload_part(
        &self,
        key: &str,
        upload: &str,
        number: u16,
        bytes: Vec<u8>,
    ) -> Result<String, String>;
    async fn complete_multipart(
        &self,
        key: &str,
        upload: &str,
        parts: Vec<(u16, String)>,
    ) -> Result<(), String>;
    async fn abort_multipart(&self, key: &str, upload: &str) -> Result<(), String>;
}

/// The space's imported buckets (plan.md S2, S5: `[buckets] imported`), each bound to the
/// Worker and named here as the account holds it: read through the binding, with no signing,
/// and written into the content bucket by piping a read's body into the write, so the bytes
/// never enter WebAssembly. Every read and write after the first of an object holds it to the
/// ETag it was first read at: a source changed since is refused.
#[allow(async_fn_in_trait)]
pub trait Imported {
    /// Whether the space binds `bucket`.
    fn has(&self, bucket: &str) -> bool;
    /// A page of `bucket`'s keys under `prefix`, after `after` (the first page) or from
    /// `cursor`: its objects and the next cursor.
    async fn list(
        &self,
        bucket: &str,
        prefix: &str,
        after: Option<&str>,
        cursor: Option<&str>,
        max: u32,
    ) -> Result<(Vec<pigeon_buckets::Object>, Option<String>), String>;
    /// `length` bytes of `key` from `offset`, and its ETag; none at or past its end. With
    /// `etag`, refused when the object is no longer that one.
    async fn read(
        &self,
        bucket: &str,
        key: &str,
        etag: Option<&str>,
        offset: u64,
        length: u64,
    ) -> Result<Option<(Vec<u8>, String)>, String>;
    /// Writes object `key` (still `etag`) whole to `to` in the content bucket, create-only,
    /// its body piped, carrying `sha256` (which R2 checks the bytes against) and `blake3`:
    /// false when something is there.
    #[allow(clippy::too_many_arguments)]
    async fn copy(
        &self,
        bucket: &str,
        key: &str,
        etag: &str,
        to: &str,
        content_type: &str,
        sha256: &str,
        blake3: Option<&str>,
    ) -> Result<bool, String>;
    /// Uploads `length` bytes of `key` (still `etag`) from `offset`, piped, as part `number`
    /// of multipart upload `upload` to `to` in the content bucket: its etag.
    #[allow(clippy::too_many_arguments)]
    async fn copy_part(
        &self,
        bucket: &str,
        key: &str,
        etag: &str,
        offset: u64,
        length: u64,
        to: &str,
        upload: &str,
        number: u16,
    ) -> Result<String, String>;
}

/// No imported bucket: a host that reads only S3 sources.
pub struct NoImported;

impl Imported for NoImported {
    fn has(&self, _bucket: &str) -> bool {
        false
    }

    async fn list(
        &self,
        bucket: &str,
        _: &str,
        _: Option<&str>,
        _: Option<&str>,
        _: u32,
    ) -> Result<(Vec<pigeon_buckets::Object>, Option<String>), String> {
        Err(format!("{bucket} is not bound"))
    }

    async fn read(
        &self,
        bucket: &str,
        _: &str,
        _: Option<&str>,
        _: u64,
        _: u64,
    ) -> Result<Option<(Vec<u8>, String)>, String> {
        Err(format!("{bucket} is not bound"))
    }

    async fn copy(
        &self,
        bucket: &str,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: Option<&str>,
    ) -> Result<bool, String> {
        Err(format!("{bucket} is not bound"))
    }

    async fn copy_part(
        &self,
        bucket: &str,
        _: &str,
        _: &str,
        _: u64,
        _: u64,
        _: &str,
        _: &str,
        _: u16,
    ) -> Result<String, String> {
        Err(format!("{bucket} is not bound"))
    }
}

/// The space's other `Importer` objects (plan.md V3): each shard of a sharded run steps in an
/// object of its own, by name, and the space's object (by the space's id) coordinates them and
/// keeps the index.
#[allow(async_fn_in_trait)]
pub trait Objects {
    /// Gives the object of shard `run` an order (`/start`, `/stop`, `/halt`, `/wake`, and
    /// since 0.21.11 `/poke` for a shard whose record has stood still): its answer in a line.
    async fn shard(&self, run: &str, path: &str) -> Result<String, String>;
    /// Asks the space's object (`/lookup`, `/index`, `/refresh`) with `body`: its answer.
    async fn space(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, String>;
}

/// No other object: every shard steps in this one, as before 0.16.0.
pub struct NoObjects;

impl Objects for NoObjects {
    async fn shard(&self, run: &str, _: &str) -> Result<String, String> {
        Err(format!("no object steps {run} apart"))
    }

    async fn space(&self, path: &str, _: &serde_json::Value) -> Result<serde_json::Value, String> {
        Err(format!("no space's object to ask {path}"))
    }
}

/// The source's S3 API: a signed request sent as it is, answered with its status and body.
#[allow(async_fn_in_trait)]
pub trait Fetch {
    async fn send(&self, req: &pigeon_buckets_s3::Request) -> Result<(u16, Vec<u8>), String>;
    /// [`Fetch::send`], with the answer's `Retry-After` header when it sends one (a
    /// throttle's wait, 0.21.10). A fetch that reads no headers answers none.
    async fn send_with_retry(
        &self,
        req: &pigeon_buckets_s3::Request,
    ) -> Result<(u16, Vec<u8>, Option<String>), String> {
        let (status, body) = self.send(req).await?;
        Ok((status, body, None))
    }
    /// Waits `ms` before a ranged read is tried again (0.13.3). No request.
    async fn pause(&self, ms: u64);
}

/// The object's alarm (0.21.11): one at most, set for a time in Unix ms (a time past runs it
/// at once), or none. Durable Object storage's `getAlarm`, `setAlarm` and `deleteAlarm`.
#[allow(async_fn_in_trait)]
pub trait Alarms {
    async fn get(&self) -> Result<Option<i64>, String>;
    async fn set(&self, at_ms: i64) -> Result<(), String>;
    async fn delete(&self) -> Result<(), String>;
}

/// The time, and the randomness an [`Env`] carries.
pub trait Clock {
    fn now_ms(&self) -> i64;
    /// An [`Env`] at now.
    fn env(&self) -> Env;
}
