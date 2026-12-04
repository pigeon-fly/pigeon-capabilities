//! Sightings: where a blob was seen, with a stable id, and the rule that skips a source object
//! the space already holds unchanged.
//!
//! Ported from the platform's `manifest::line_id` and `ingest/unchanged.rs`.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::address::valid_sha256;
use crate::kind::Kind;

/// A source object: an account (`backblaze:archive`), a bucket and a key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Source {
    pub account: String,
    pub bucket: String,
    pub key: String,
}

/// A sighting's stable id: the SHA-256 hex of account, bucket and key (each length-prefixed)
/// and the member chain (the indexes from the top-level archive down), so a line written twice
/// is one sighting.
pub fn sighting_id(source: &Source, chain: &[u64]) -> String {
    let mut h = Sha256::new();
    for part in [&source.account, &source.bucket, &source.key] {
        h.update((part.len() as u64).to_be_bytes());
        h.update(part.as_bytes());
    }
    for i in chain {
        h.update(i.to_be_bytes());
    }
    hex::encode(h.finalize())
}

/// What the index knows of one source object: its recorded identity and the blob it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    pub size: u64,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blake3: Option<String>,
    #[serde(default)]
    pub mime: String,
    #[serde(default = "other")]
    pub kind: Kind,
    /// The sighting's flags as the index keeps them (by name), such as `not_opened`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<String>,
}

fn other() -> Kind {
    Kind::Other
}

/// Whether a listed object (its ETag and size) is the one `known` recorded: a non-empty ETag
/// equal as text, an equal size, and a well-formed digest for the blob. The trust assumption:
/// a provider does not give an object new bytes under the same key with the same ETag and
/// size (true of S3-compatible providers, whose ETag changes on every write of a key).
pub fn unchanged(known: &Known, etag: Option<&str>, size: u64) -> bool {
    let etag = etag.filter(|e| !e.is_empty());
    etag.is_some()
        && known.etag.as_deref() == etag
        && known.size == size
        && valid_sha256(&known.sha256)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_stable_and_length_prefixed() {
        let a = Source {
            account: "backblaze:archive".into(),
            bucket: "example-source-bucket".into(),
            key: "example/takeout-2025-12-29/a.zip".into(),
        };
        let id = sighting_id(&a, &[]);
        assert_eq!(id.len(), 64);
        assert_eq!(id, sighting_id(&a.clone(), &[]));
        assert_ne!(id, sighting_id(&a, &[0]));
        let shifted = Source {
            account: "backblaze:archiveexample".into(),
            bucket: "-source-bucket".into(),
            key: a.key.clone(),
        };
        assert_ne!(id, sighting_id(&shifted, &[]));
    }

    #[test]
    fn unchanged_needs_an_etag_and_the_size() {
        let k = Known {
            etag: Some("e1".into()),
            size: 5,
            sha256: "0".repeat(64),
            blake3: None,
            mime: String::new(),
            kind: Kind::Other,
            flags: vec![],
        };
        assert!(unchanged(&k, Some("e1"), 5));
        assert!(!unchanged(&k, Some("e1"), 6));
        assert!(!unchanged(&k, Some(""), 5));
        assert!(!unchanged(&k, None, 5));
    }
}
