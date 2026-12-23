//! What the exporter works through, as traits, so it runs natively in tests: the space's bound
//! R2 buckets read through their bindings ([`Source`]) and the web, for Backblaze B2's native
//! and S3-compatible APIs ([`Web`]). The clock is the importer's (`import::ports::Clock`) and
//! the records are the console's state bucket (`crate::store::Store`). `runtime` binds them to
//! workers-rs; the tests to fakes in memory.

use pigeon_buckets_export::Entry;

/// What a read of a source object found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Got {
    /// Nothing at the key.
    Gone,
    /// An object, but not the one asked for (another ETag): its size now.
    Changed { size: u64 },
    /// The bytes asked for (the whole object, or the range).
    Bytes(Vec<u8>),
}

/// The space's own bound buckets (the data bucket, `[buckets] content`, `[buckets] imported`),
/// each read through its binding and named as the account holds it.
#[allow(async_fn_in_trait)]
pub trait Source {
    /// Whether the Worker binds `bucket`.
    fn has(&self, bucket: &str) -> bool;
    /// A page of `bucket`'s keys under `prefix`, after `start_after` (the first page) or from
    /// `cursor`: its objects with their ETags, and the cursor of the next page when there is
    /// one.
    async fn list(
        &self,
        bucket: &str,
        prefix: &str,
        start_after: Option<&str>,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<(Vec<Entry>, Option<String>), String>;
    /// `key` of `bucket`, while it has `etag` when given: the whole of it, or `range`
    /// (`offset`, `length`).
    async fn get(
        &self,
        bucket: &str,
        key: &str,
        etag: Option<&str>,
        range: Option<(u64, u64)>,
    ) -> Result<Got, String>;
}

/// An answer: its status, headers (names in lower case) and body.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sent {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Sent {
    /// The header `name` (any case).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The body as text.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// One request to Backblaze B2, sent as it is: `method` to `url` with `headers` (a signed
/// request's, or B2's own `Authorization`) and `body`. Errors are short texts, never a
/// header's value.
#[allow(async_fn_in_trait)]
pub trait Web {
    async fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Vec<u8>,
    ) -> Result<Sent, String>;
}

/// The space's other `Importer` objects (0.21.7): one per machine of a run taken apart, named
/// `<space>/export/<machine>` ([`super::shard_object`]), and the space's own (by the space's
/// id), which keeps the runs' records. An order is only a nudge: each object reads what it
/// steps from the state bucket, so an order lost or given twice changes nothing.
#[allow(async_fn_in_trait)]
pub trait Objects {
    /// Tells machine `machine` of run `parent`'s object to step it: its alarm set for now when
    /// `now`, else only when none is set or the one set is long overdue (the watch).
    async fn shard(&self, machine: &str, parent: &str, now: bool) -> Result<String, String>;
    /// Tells the space's object a machine ended, so it sums the run now.
    async fn space(&self) -> Result<String, String>;
}

/// No other objects: every machine is stepped where the run is (a run taken before 0.21.7,
/// and the tests of one object).
pub struct NoObjects;

impl Objects for NoObjects {
    async fn shard(&self, _: &str, _: &str, _: bool) -> Result<String, String> {
        Err("no shard objects here".into())
    }

    async fn space(&self) -> Result<String, String> {
        Err("no space object here".into())
    }
}
