//! What the local importer works through, as traits, so it runs natively in tests with fakes:
//! the destination ([`Content`]: the space's content bucket, its data bucket or
//! `[buckets] content` when named), the source ([`Source`]: a folder or an S3-compatible
//! bucket), the content index ([`Index`]), HTTP ([`Http`]) and the clock
//! ([`Clock`]).
//!
//! [`Content`] is the Worker's `import::ports::Content` without `read` (a local run stages on
//! disk, not in the bucket); the two are to be one trait in `runtime/transport` once both hosts
//! settle.

use std::collections::BTreeMap;

use pigeon_buckets::Object;
use pigeon_content::{Head, Known};
use pigeon_kit::{Env, Problems};

/// The space's content bucket (its data bucket, or `[buckets] content`). Errors are short
/// texts, never content or a secret.
#[allow(async_fn_in_trait)]
pub trait Content {
    /// The object's size and its `sha256` / `blake3` metadata, if anything is at `key`.
    async fn head(&self, key: &str) -> Result<Option<Head>, String>;
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, String>;
    /// `length` bytes of `key` from `offset` (fewer at its end, none past it): a zip stored
    /// already, read by ranges (plan.md X).
    async fn read(&self, key: &str, offset: u64, length: u64) -> Result<Vec<u8>, String>;
    /// Writes `bytes` at `key` only if nothing is there: false when something is. With
    /// `sha256`, the object carries it as metadata, and it must be the bytes'; with `blake3`,
    /// the object carries that too.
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
    /// Completes the upload, create-only where the bucket takes the condition.
    async fn complete_multipart(
        &self,
        key: &str,
        upload: &str,
        parts: Vec<(u16, String)>,
    ) -> Result<(), String>;
    async fn abort_multipart(&self, key: &str, upload: &str) -> Result<(), String>;
}

/// Where a run reads from, in the shape of an S3 listing.
#[allow(async_fn_in_trait)]
pub trait Source {
    /// One page under `prefix`: after `after` on the first page, from `token` on the next.
    async fn list(
        &self,
        env: &Env,
        prefix: &str,
        after: Option<&str>,
        token: Option<&str>,
        max_keys: u32,
    ) -> Result<(Vec<Object>, Option<String>), Problems>;
    /// `length` bytes of `key` from `offset`; none at or past its end.
    async fn read(
        &self,
        env: &Env,
        key: &str,
        offset: u64,
        length: u64,
    ) -> Result<Option<Vec<u8>>, Problems>;
    /// The file `key` is, when the source is on this machine: a large object is put from it
    /// rather than staged again.
    fn local_path(&self, key: &str) -> Option<std::path::PathBuf>;
}

/// The content index: what the space holds of each source key, as the runs recorded it.
pub trait Index {
    fn lookup(
        &self,
        account: &str,
        bucket: &str,
        keys: &[String],
    ) -> Result<BTreeMap<String, Known>, String>;
    fn index(&self, account: &str, bucket: &str, key: &str, known: &Known) -> Result<(), String>;
}

/// An HTTP answer.
#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub status: u16,
    /// Lowercased names.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// A signed S3 request sent as it is, with its body.
#[allow(async_fn_in_trait)]
pub trait Http {
    async fn send(&self, req: &pigeon_buckets_s3::Request, body: Vec<u8>)
    -> Result<Answer, String>;
}

/// The time, the randomness an [`Env`] carries, and waiting.
pub trait Clock {
    fn now_ms(&self) -> i64;
    fn env(&self) -> Env;
    fn sleep(&self, ms: u64);
}
