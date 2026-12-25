//! What the dehydrator works against, so it runs natively in tests: B2 over `fetch`
//! (`crate::export::ports::Web`, the same port), the content index ([`Index`]: the space's
//! object's own SQLite, or asked of it), and the space's other objects ([`Objects`]).

use serde_json::Value;

pub use crate::export::ports::{Sent, Web};

use super::index::{DehydrateDb, answer_index};

/// The content index: `{"page": …}`, `{"mark": …}` or `{"tombstone": …}`, answered as
/// [`answer_index`] answers it.
#[allow(async_fn_in_trait)]
pub trait Index {
    async fn ask(&self, body: &Value) -> Result<Value, String>;
}

/// The index in this object's own SQLite: the space's object's.
pub struct Local<'a, D>(pub &'a D);

impl<D: DehydrateDb> Index for Local<'_, D> {
    async fn ask(&self, body: &Value) -> Result<Value, String> {
        answer_index(self.0, body)
    }
}

/// The space's other `Importer` objects: a machine's, by [`super::shard_object`], and the
/// space's.
#[allow(async_fn_in_trait)]
pub trait Objects {
    /// Orders machine `machine` of run `parent` to its object: at once (`now`), or as a wake
    /// that sets a lost alarm again.
    async fn shard(&self, machine: &str, parent: &str, now: bool) -> Result<String, String>;
    /// Tells the space's object a machine ended (its `/dehydrate`).
    async fn space(&self) -> Result<String, String>;
}

/// No other objects: every machine is stepped by the space's object.
pub struct NoObjects;

impl Objects for NoObjects {
    async fn shard(&self, _: &str, _: &str, _: bool) -> Result<String, String> {
        Ok(String::new())
    }

    async fn space(&self) -> Result<String, String> {
        Ok(String::new())
    }
}
