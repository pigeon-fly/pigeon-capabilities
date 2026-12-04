//! The part of a declared account a space may read: one bucket, under a prefix; and the
//! continuation tokens of its listings, bound to the space and the listing. Ported from the
//! platform's `capabilities/data_read/scope.rs`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::account::{Provider, valid_account_name, valid_bucket};
use crate::codes;
use crate::listing::Listing;

/// The longest object path, prefix included.
pub const MAX_PATH: usize = 1024;
/// The longest continuation token accepted.
pub const MAX_CURSOR: usize = 16_384;

/// A space's object storage profile.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum Profile {
    Enabled {
        /// An account id, such as `scaleway:home-a`.
        store: String,
        bucket: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        prefix: String,
    },
    Disabled,
}

fn profile_problem(why: &str) -> Problems {
    Problems::one(Problem::error(codes::PROFILE, why).at_path("profile"))
}

impl Profile {
    pub fn enabled(&self) -> bool {
        matches!(self, Self::Enabled { .. })
    }

    /// Its scope, checked before it is used for keys or the network (`buckets.profile`).
    pub fn scope(&self) -> Result<Scope, Problems> {
        let Self::Enabled {
            store,
            bucket,
            prefix,
        } = self
        else {
            return Err(profile_problem("object storage is off for this space"));
        };
        let (provider, name) = store.split_once(':').unwrap_or_default();
        if Provider::of(provider).is_none() || !valid_account_name(name) {
            return Err(profile_problem(
                "the store must name a declared account such as scaleway:home-a",
            ));
        }
        if !valid_bucket(bucket) {
            return Err(profile_problem("the bucket must be a plain S3 bucket name"));
        }
        if !prefix.is_empty()
            && (prefix.len() > MAX_PATH || !prefix.ends_with('/') || !relative_path(prefix, true))
        {
            return Err(profile_problem(
                "the prefix must be a relative path ending in /",
            ));
        }
        Ok(Scope {
            store: store.clone(),
            bucket: bucket.clone(),
            prefix: prefix.clone(),
        })
    }
}

/// Whether `path` is a plain relative object path: no leading `/`, no `//`, no `\` or control
/// character, no `.` or `..` segment.
pub fn relative_path(path: &str, allow_empty: bool) -> bool {
    (allow_empty || !path.is_empty())
        && !path.starts_with('/')
        && !path.contains("//")
        && !path.chars().any(|c| c == '\\' || c.is_control())
        && !path.split('/').any(|segment| matches!(segment, "." | ".."))
}

/// A checked profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    pub store: String,
    pub bucket: String,
    pub prefix: String,
}

impl Scope {
    /// The key of a space-relative path (`buckets.path`).
    pub fn key(&self, relative: &str) -> Result<String, Problems> {
        self.join(relative, false)
    }

    /// The listing prefix of a space-relative prefix, empty for all (`buckets.path`).
    pub fn listing_prefix(&self, relative: &str) -> Result<String, Problems> {
        self.join(relative, true)
    }

    fn join(&self, relative: &str, allow_empty: bool) -> Result<String, Problems> {
        let bad = |why: &str| Problems::one(Problem::error(codes::PATH, why).at_path("path"));
        if !relative_path(relative, allow_empty) {
            return Err(bad("a relative object path without dot segments"));
        }
        if self.prefix.len() + relative.len() > MAX_PATH {
            return Err(bad("the scoped object path is over 1024 bytes"));
        }
        Ok(format!("{}{relative}", self.prefix))
    }

    /// The provider's page kept to the exact requested prefix, its names made space-relative.
    pub fn filter_listing(&self, requested: &str, listing: &mut Listing) {
        let relative = |key: &str| {
            key.starts_with(requested)
                .then(|| key.strip_prefix(self.prefix.as_str()))
                .flatten()
                .filter(|key| relative_path(key, false))
                .map(str::to_string)
        };
        listing
            .objects
            .retain_mut(|object| match relative(&object.key) {
                Some(key) => {
                    object.key = key;
                    true
                }
                None => false,
            });
        listing.prefixes = listing
            .prefixes
            .iter()
            .filter_map(|prefix| relative(prefix))
            .collect();
    }

    /// A provider continuation bound to `space`, this scope and one listing.
    pub fn page<'a>(
        &'a self,
        space: &'a str,
        endpoint: &'a str,
        region: &'a str,
        prefix: &'a str,
        delimiter: Option<&'a str>,
    ) -> PageScope<'a> {
        PageScope {
            instance: space,
            store: &self.store,
            bucket: &self.bucket,
            approved_prefix: &self.prefix,
            endpoint,
            region,
            prefix,
            delimiter,
        }
    }
}

/// What a continuation token is bound to. The field names are the platform's, so its tokens
/// still read.
#[derive(Serialize)]
pub struct PageScope<'a> {
    instance: &'a str,
    store: &'a str,
    bucket: &'a str,
    approved_prefix: &'a str,
    endpoint: &'a str,
    region: &'a str,
    prefix: &'a str,
    delimiter: Option<&'a str>,
}

fn mac(secret: &[u8], msg: &[u8]) -> Hmac<Sha256> {
    // HMAC takes a key of any length.
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(secret)
        .unwrap_or_else(|_| <Hmac<Sha256> as Mac>::new(&Default::default()));
    m.update(msg);
    m
}

impl PageScope<'_> {
    fn message(&self, token: &str) -> Vec<u8> {
        serde_json::json!(["pigeon-storage-page-v1", self, token])
            .to_string()
            .into_bytes()
    }

    /// The cursor for the provider's `token`: the token, base64url, and an HMAC over it and
    /// this scope.
    pub fn encode(&self, secret: &[u8], token: &str) -> String {
        let tag = mac(secret, &self.message(token)).finalize().into_bytes();
        format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(token.as_bytes()),
            hex::encode(tag)
        )
    }

    /// The provider's token in `cursor`, if this scope made it (`buckets.cursor`).
    pub fn decode(&self, secret: &[u8], cursor: &str) -> Result<String, Problems> {
        let bad = || {
            Problems::one(Problem::error(
                codes::CURSOR,
                "the continuation token was not made for this space and listing",
            ))
        };
        if cursor.len() > MAX_CURSOR {
            return Err(bad());
        }
        let (data, tag) = cursor.split_once('.').ok_or_else(bad)?;
        let token = URL_SAFE_NO_PAD
            .decode(data)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .ok_or_else(bad)?;
        let tag = hex::decode(tag).map_err(|_| bad())?;
        if token.is_empty()
            || mac(secret, &self.message(&token))
                .verify_slice(&tag)
                .is_err()
        {
            return Err(bad());
        }
        Ok(token)
    }
}
