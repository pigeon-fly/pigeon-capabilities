//! A run's source: one bucket of an S3-compatible account, under a prefix. Each provider binds
//! its approved connection to one; `buckets.hydrate` reads from it.

use pigeon_buckets::Listing;
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::sign::Endpoint;

/// The longest prefix.
pub const MAX_PREFIX: usize = 1024;

/// An S3 source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// The storage account id, such as `backblaze:home-a`.
    pub account: String,
    /// Such as `https://s3.us-west-004.backblazeb2.com`, no trailing `/`.
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    /// Only keys under this prefix; empty for all.
    #[serde(default)]
    pub prefix: String,
}

impl Source {
    /// Where to send its requests.
    pub fn endpoint(&self) -> Endpoint {
        Endpoint {
            base: self.endpoint.clone(),
            region: self.region.clone(),
        }
    }
}

/// Whether `prefix` may be a source prefix: at most 1024 bytes, no control character.
pub fn valid_prefix(prefix: &str) -> bool {
    prefix.len() <= MAX_PREFIX && !prefix.chars().any(char::is_control)
}

/// `narrowed` (or the approved prefix itself) when it stays within `approved`
/// (`buckets.s3.scope`).
pub fn narrow<'a>(approved: &'a str, narrowed: Option<&'a str>) -> Result<&'a str, Problems> {
    let prefix = narrowed.unwrap_or(approved);
    if valid_prefix(prefix) && prefix.starts_with(approved) {
        Ok(prefix)
    } else {
        Err(Problems::one(
            Problem::error(
                codes::SCOPE,
                "the prefix must stay within the approved source prefix",
            )
            .at_path("prefix"),
        ))
    }
}

/// Checks a one-key probe listing of `prefix`: at most one object, no common prefix, every
/// key under `prefix` (`buckets.s3.scope`). A provider that answers outside the scope asked
/// for is not trusted with it.
pub fn probe_in_scope(listing: &Listing, prefix: &str) -> Result<(), Problems> {
    if listing.objects.len() > 1
        || !listing.prefixes.is_empty()
        || listing.objects.iter().any(|o| !o.key.starts_with(prefix))
    {
        return Err(Problems::one(Problem::error(
            codes::SCOPE,
            "the listing fell outside the approved scope",
        )));
    }
    Ok(())
}
