//! What the transcoder works against, so it runs natively in tests: the content index
//! ([`Index`]), the bucket ([`Bucket`]), the container ([`Container`]), an object's own small
//! store ([`Own`]) and the space's other objects ([`Objects`]).

use pigeon_media_transcode::{Kept, Text};
use serde_json::Value;

use super::shell::{Found, Go};

/// The content index: `{"sources": …}` or `{"row": …}`, answered as
/// [`super::index::answer_index`] answers it, in the space's object.
#[allow(async_fn_in_trait)]
pub trait Index {
    async fn ask(&self, body: &Value) -> Result<Value, String>;
}

/// The bucket that holds the sources and takes the renditions.
#[allow(async_fn_in_trait)]
pub trait Bucket {
    /// The first `length` bytes of an object, or all it has; none when it is not there.
    async fn head_bytes(&self, key: &str, length: u64) -> Result<Option<Vec<u8>>, String>;
    /// Every object under `prefix`, with the SHA-256 the bucket checked it by.
    async fn list(&self, prefix: &str) -> Result<Vec<Kept>, String>;
    async fn text(&self, key: &str) -> Result<Option<String>, String>;
    async fn put_text(&self, t: &Text) -> Result<(), String>;
    /// Writes it only if nothing is at its key: whether it did.
    async fn create_text(&self, t: &Text) -> Result<bool, String>;
    async fn delete(&self, keys: &[String]) -> Result<(), String>;
}

/// The one container an object may have.
#[allow(async_fn_in_trait)]
pub trait Container {
    /// The container that is up, by the id it was given when it was started; none when none is.
    fn up(&self) -> Option<String>;
    /// Starts the container of `image` (its digest) with no internet, unless it is up: its id.
    async fn begin(&self, image: &str) -> Result<String, String>;
    /// Begins the commands, or asks after them, waiting for them up to `wait_ms`.
    async fn run(&self, go: &Go<'_>, wait_ms: u64) -> Result<Found, String>;
    /// Copies the bucket's `key`, of `size`, to `path`.
    async fn put(&self, key: &str, size: u64, path: &str, fresh: bool) -> Result<(), String>;
    /// Copies the file at `path` to the bucket's `key`, checked against `sha256`.
    async fn take(
        &self,
        path: &str,
        key: &str,
        size: u64,
        sha256: &str,
        mime: &str,
    ) -> Result<(), String>;
    /// Stops it.
    async fn end(&self);
}

/// An object's own store: small texts by name, written before what they tell of is done.
pub trait Own {
    fn get(&self, name: &str) -> Result<Option<String>, String>;
    fn put(&self, name: &str, text: &str) -> Result<(), String>;
}

/// The space's other objects.
#[allow(async_fn_in_trait)]
pub trait Objects {
    /// Whether the Worker has the class whose objects own a container.
    fn bound(&self) -> bool;
    /// Orders machine `machine` of run `parent` to its object: at once (`now`), or as a wake
    /// that sets a lost alarm again.
    async fn machine(&self, machine: &str, parent: &str, now: bool) -> Result<(), String>;
    /// Tells the space's object a machine ended.
    async fn space(&self) -> Result<(), String>;
}
