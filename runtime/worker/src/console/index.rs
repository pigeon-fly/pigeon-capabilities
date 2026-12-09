//! What the owner's page reads instead of every proposal (and Settings instead of every
//! token): an index of the objects under a prefix, each one's key, etag, order and, for a
//! proposal, its status and expiry. Kept at `host::at::PROPOSALS_INDEX` and
//! `host::at::TOKENS_INDEX`.
//!
//! The index is checked against one listing every time it is read: the listing carries each
//! object's etag, which every write changes, so an entry whose etag is not the listed one (a
//! proposal approved, run or expired since; a token revoked) is read again, an object with no
//! entry is read and added, an entry whose object is gone is dropped, and the index is written
//! back when anything changed. Nothing that writes a proposal or a token has to remember the
//! index: the executor, federation's `approve_in` and the console's own routes write as they
//! did. A console from before the index has none: its first page reads every object once and
//! writes the index (the backfill); every read after reads only what changed since.
//!
//! Reads run at most [`PARALLEL`] at once: a Worker keeps six connections open per request.

use futures_util::stream::{self, StreamExt as _};
use pigeon_cloud_tokens::proposal::Status;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::store::{Store, get_json, put_json};

/// How many reads run at once.
pub const PARALLEL: usize = 6;

/// One object, as the index keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub key: String,
    pub etag: String,
    /// Its order: when it was made (a proposal's `created_ms`, a token's `minted_ms`).
    pub at_ms: i64,
    /// A proposal's status and expiry: whether it waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(default)]
    pub expires_ms: i64,
}

impl Entry {
    /// Whether the proposal it names still waits at `now_ms` (`Proposal::open`).
    pub fn open(&self, now_ms: i64) -> bool {
        self.status == Some(Status::Pending) && self.expires_ms > now_ms
    }
}

/// The index as kept.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    pub entries: Vec<Entry>,
}

/// What an index entry is made from: the few fields of the object it reads.
pub trait Head: DeserializeOwned {
    fn entry(self, key: String, etag: String) -> Entry;
}

/// A proposal's head.
#[derive(Deserialize)]
pub struct ProposalHead {
    created_ms: i64,
    status: Status,
    expires_ms: i64,
}

impl Head for ProposalHead {
    fn entry(self, key: String, etag: String) -> Entry {
        Entry {
            key,
            etag,
            at_ms: self.created_ms,
            status: Some(self.status),
            expires_ms: self.expires_ms,
        }
    }
}

/// A minted token's head.
#[derive(Deserialize)]
pub struct TokenHead {
    minted_ms: i64,
}

impl Head for TokenHead {
    fn entry(self, key: String, etag: String) -> Entry {
        Entry {
            key,
            etag,
            at_ms: self.minted_ms,
            status: None,
            expires_ms: 0,
        }
    }
}

/// What a fresh index cost: how many objects were read to mend it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mended {
    pub read: usize,
    pub written: bool,
}

/// The index at `at` of the objects under `prefix`, newest first, checked against one
/// listing and mended where it differs (the module's comment). An object that does not read
/// is left out, as before the index.
pub async fn fresh<S: Store, H: Head>(
    s: &S,
    prefix: &str,
    at: &str,
) -> Result<(Vec<Entry>, Mended), String> {
    let (listed, kept) = futures_util::future::join(s.list(prefix), s.get(at)).await;
    let listed = listed?;
    let kept: Index = kept?
        .and_then(|g| serde_json::from_slice(&g.bytes).ok())
        .unwrap_or_default();
    let mut entries = Vec::with_capacity(listed.len());
    let mut stale = Vec::new();
    for l in &listed {
        match kept.entries.iter().find(|e| e.key == l.key) {
            Some(e) if e.etag == l.etag => entries.push(e.clone()),
            _ => stale.push(l.key.clone()),
        }
    }
    let read = stale.len();
    for (key, head, etag) in read_many::<S, H>(s, &stale).await? {
        entries.push(head.entry(key, etag));
    }
    entries.sort_by(|a, b| b.at_ms.cmp(&a.at_ms).then_with(|| a.key.cmp(&b.key)));
    let changed = read > 0 || entries.len() != kept.entries.len();
    if changed {
        // Another request may write it too: both are checked again on the next read.
        put_json(
            s,
            at,
            &Index {
                entries: entries.clone(),
            },
        )
        .await?;
    }
    Ok((
        entries,
        Mended {
            read,
            written: changed,
        },
    ))
}

/// An object read: its key, its value and its etag.
pub type Read<T> = (String, T, String);

/// The objects at `keys`, in their order, [`PARALLEL`] at a time, each with its etag; one
/// that is gone or does not read is left out.
pub async fn read_many<S: Store, T: DeserializeOwned>(
    s: &S,
    keys: &[String],
) -> Result<Vec<Read<T>>, String> {
    let got: Vec<Result<Option<Read<T>>, String>> = stream::iter(keys)
        .map(|k| async move {
            Ok(match s.get(k).await? {
                None => None,
                Some(g) => serde_json::from_slice::<T>(&g.bytes)
                    .ok()
                    .map(|v| (k.clone(), v, g.etag)),
            })
        })
        .buffered(PARALLEL)
        .collect()
        .await;
    let mut out = Vec::with_capacity(got.len());
    for g in got {
        if let Some(x) = g? {
            out.push(x);
        }
    }
    Ok(out)
}

/// The values at `keys` (each as [`get_json`] reads it), in their order, [`PARALLEL`] at a
/// time; a key that is gone is left out, one that does not read is an error.
pub async fn values<S: Store, T: DeserializeOwned>(
    s: &S,
    keys: &[String],
) -> Result<Vec<(String, T)>, String> {
    let got: Vec<Result<Option<(T, String)>, String>> = stream::iter(keys)
        .map(|k| get_json::<S, T>(s, k))
        .buffered(PARALLEL)
        .collect()
        .await;
    let mut out = Vec::with_capacity(got.len());
    for (k, g) in keys.iter().zip(got) {
        if let Some((v, _)) = g? {
            out.push((k.clone(), v));
        }
    }
    Ok(out)
}
