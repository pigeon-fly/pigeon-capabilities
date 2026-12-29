//! Reads of a space's bound buckets under a read grant (`buckets.read`, plan.md Q): the
//! console's routes for a proposer key, what each takes and answers. A grant is proposed as
//! any capability write (`<space>:buckets.read.grant`, at `console::WRITE_PATH`) and approved
//! with the owner's passkey; revoking it only narrows, so it is taken from any proposer key
//! of the space or the owner's session, at once ([`REVOKE_PATH`]).
//!
//! Pure: the types and paths only.

use serde::{Deserialize, Serialize};

pub use pigeon_buckets_read::{Census, Grant, Usage};

/// A page of keys ([`ListAsk`] → [`ListAnswer`]).
pub const LIST_PATH: &str = "/_pigeon/console/buckets/list";
/// One object's metadata ([`KeyAsk`] → [`HeadAnswer`]).
pub const HEAD_PATH: &str = "/_pigeon/console/buckets/head";
/// A zip's directory, counted ([`KeyAsk`] → [`Census`]).
pub const ZIP_PATH: &str = "/_pigeon/console/buckets/zip";
/// A range of an object's bytes, when the grant names `bytes` ([`BytesAsk`] → [`BytesAnswer`]).
pub const BYTES_PATH: &str = "/_pigeon/console/buckets/read";
/// The read grants and what each read today ([`GrantsAnswer`]).
pub const GRANTS_PATH: &str = "/_pigeon/console/buckets/grants";
/// A read grant ended at once ([`RevokeAsk`]).
pub const REVOKE_PATH: &str = "/_pigeon/console/buckets/revoke";

/// Every path here, for the console's proposer routes.
pub const PATHS: &[&str] = &[
    LIST_PATH,
    HEAD_PATH,
    ZIP_PATH,
    BYTES_PATH,
    GRANTS_PATH,
    REVOKE_PATH,
];

/// The most keys one page answers.
pub const PAGE_MAX: u32 = 1000;

/// A page of the keys of `bucket` under `prefix`, from `cursor`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListAsk {
    pub bucket: String,
    #[serde(default)]
    pub prefix: String,
    /// Keys past it are rolled up into [`ListAnswer::prefixes`] (`/` for folders).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delimiter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// At most [`PAGE_MAX`] (the default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// An object as a listing or a head answers it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectView {
    pub key: String,
    pub size: u64,
    pub etag: String,
    pub uploaded_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    /// A content blob a dehydrate tombstoned (0.21.12): hidden, its bytes in a locked B2 copy;
    /// a read of it is answered `410`. Left out when not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dehydrated: bool,
}

/// A page of keys: the objects that may be read, the common prefixes, the cursor of the next
/// page (none at the end), and how many were left out as never read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListAnswer {
    pub bucket: String,
    pub objects: Vec<ObjectView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prefixes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub hidden: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// One key of `bucket`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyAsk {
    pub bucket: String,
    pub key: String,
    /// Its lighter copy, when the key is a dehydrated content blob's and the bucket holds one
    /// ([`Lighter`]). Sent only to a Worker with `console::FEATURE_LIGHTER`; a zip's read
    /// takes no notice of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lighter: bool,
}

/// What is answered in place of a dehydrated content blob: its lighter copy
/// (`content.renditions`), never the original's bytes. The object or the bytes beside it are
/// the copy's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lighter {
    /// The original's key, as asked for.
    pub of: String,
    pub original_size: u64,
    /// The copy's own key, SHA-256, size and type.
    pub key: String,
    pub sha256: String,
    pub size: u64,
    pub mime: String,
}

/// An object's metadata; none when there is no object at the key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadAnswer {
    pub bucket: String,
    pub object: Option<ObjectView>,
    /// Set when `object` is a dehydrated original's lighter copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lighter: Option<Lighter>,
}

/// `length` bytes of `key` from `offset` (at most `buckets.read::RANGE_MAX`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BytesAsk {
    pub bucket: String,
    pub key: String,
    #[serde(default)]
    pub offset: u64,
    pub length: u64,
    /// As [`KeyAsk::lighter`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lighter: bool,
}

/// The bytes read, base64 (standard, padded), and the object's size.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BytesAnswer {
    pub bucket: String,
    pub key: String,
    pub offset: u64,
    pub size: u64,
    pub base64: String,
    /// Set when the bytes, and `key` and `size`, are a dehydrated original's lighter copy's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lighter: Option<Lighter>,
}

/// A read grant as the console lists it: the grant, its state now, and what it read today.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantView {
    pub grant: Grant,
    /// `standing`, `ended` or `revoked`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub today: Option<Usage>,
}

/// The read grants kept, newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantsAnswer {
    pub grants: Vec<GrantView>,
}

/// Which read grant to end.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevokeAsk {
    pub grant: String,
}
