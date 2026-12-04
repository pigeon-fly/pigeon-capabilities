//! An access key pair. Its `Debug` never shows the secret, and it never serializes: a host
//! hands it to a signer and nowhere else.

use pigeon_kit::{Problem, Problems};
use serde::Deserialize;

use crate::codes;

/// An access key pair.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keys {
    pub access_key_id: String,
    pub secret_access_key: String,
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keys")
            .field("access_key_id", &self.access_key_id)
            .field("secret_access_key", &"<hidden>")
            .finish()
    }
}

/// Reads keys from the stored form `ACCESS_KEY_ID:SECRET_ACCESS_KEY`. The problem never holds
/// the value (`buckets.keys`).
pub fn parse_keys(value: &str) -> Result<Keys, Problems> {
    let bad = |why: &str| {
        Problems::one(Problem::error(
            codes::KEYS,
            format!("the storage key is not `ACCESS_KEY_ID:SECRET_ACCESS_KEY`: {why}"),
        ))
    };
    let (id, secret) = value
        .trim()
        .split_once(':')
        .ok_or_else(|| bad("there is no `:`"))?;
    let (id, secret) = (id.trim(), secret.trim());
    if id.is_empty() || secret.is_empty() {
        return Err(bad("one part is empty"));
    }
    if id.chars().any(char::is_whitespace) || secret.chars().any(char::is_whitespace) {
        return Err(bad("a part holds whitespace"));
    }
    Ok(Keys {
        access_key_id: id.into(),
        secret_access_key: secret.into(),
    })
}
