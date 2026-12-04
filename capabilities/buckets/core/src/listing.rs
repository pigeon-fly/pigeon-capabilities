//! What S3-compatible listings answer, in one shape for every provider.

use serde::{Deserialize, Serialize};

/// A bucket as ListBuckets answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bucket {
    pub name: String,
    pub created: String,
}

/// An object as ListObjectsV2 or HEAD answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Object {
    pub key: String,
    pub size: u64,
    /// Without quotes.
    pub etag: String,
    /// RFC 3339, as the provider wrote it (a listing) or normalised to UTC milliseconds (HEAD).
    pub last_modified: String,
}

/// One page of ListObjectsV2.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    pub objects: Vec<Object>,
    /// The CommonPrefixes.
    pub prefixes: Vec<String>,
    /// The token for the next page, when the list is truncated.
    pub next: Option<String>,
}
