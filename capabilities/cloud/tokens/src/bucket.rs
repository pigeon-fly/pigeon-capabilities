//! A bucket token (plan.md S4): R2 object read and write on one bucket alone, for a job that
//! runs outside the executor (Super Slurper's target), lasting the job's approved time at
//! most ([`BUCKET_TTL_MAX_MS`]) and revoked when the job ends. Its body ([`bucket_mint_body`]),
//! its name ([`bucket_name`], [`parse_bucket`]; the sweep revokes it once expired or
//! [`BUCKET_TTL_MAX_MS`] old), and the S3 credentials R2 derives from it ([`s3_credentials`]).
//!
//! From Cloudflare's docs (developers.cloudflare.com/r2/api/tokens/): the group is
//! `Workers R2 Storage Bucket Item Write` (the dashboard's "Object Read & Write"), the
//! resource `com.cloudflare.edge.r2.bucket.<ACCOUNT_ID>_<JURISDICTION>_<BUCKET_NAME>`
//! (`default` for a bucket in no jurisdiction), and a token's S3 credentials are its `id`
//! (Access Key ID) and the SHA-256 of its value (Secret Access Key). Unconfirmed on a live
//! account: that the permission groups list the group at scope [`BUCKET_SCOPE`].

use std::fmt;

use pigeon_kit::env::{format_time, parse_time};
use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::codes;
use crate::mint::{PermissionGroups, TTL_MIN_MS};
use crate::name::{SPACE_MAX, is_time, space_ok};
use crate::needs::is_id;

/// R2 object read and write on the buckets a token names.
pub const BUCKET_ITEM_WRITE: &str = "Workers R2 Storage Bucket Item Write";

/// The scope of a bucket's permission groups, and the stem of its resource keys.
pub const BUCKET_SCOPE: &str = "com.cloudflare.edge.r2.bucket";

/// The longest a bucket token lives: 7 days. A job longer than this is approved again.
pub const BUCKET_TTL_MAX_MS: i64 = 7 * 24 * 3_600_000;

/// The start of a bucket token's name. Not [`crate::name::PREFIX`], so a host that knows only
/// plan tokens never sweeps one at 30 minutes.
pub const BUCKET_PREFIX: &str = "pigeon-r2:";

/// A bucket token's purpose, as [`crate::TokenUse`] keeps it (beside `read` and `write`).
pub const PURPOSE_BUCKET: &str = "bucket";

/// The jurisdictions R2 names in a bucket's resource.
pub const JURISDICTIONS: &[&str] = &["default", "eu", "fedramp"];

/// Whether `s` is an R2 bucket name: 3 to 63 of `a-z`, `0-9` and `-`, no hyphen at either end.
pub fn valid_bucket(s: &str) -> bool {
    (3..=63).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

/// The resource key of one bucket: `com.cloudflare.edge.r2.bucket.<account>_<jurisdiction>_<bucket>`.
pub fn bucket_resource(account: &str, jurisdiction: &str, bucket: &str) -> String {
    format!("{BUCKET_SCOPE}.{account}_{jurisdiction}_{bucket}")
}

/// The name of a bucket token minted for `space` at `at_ms`: `pigeon-r2:<space>:<RFC 3339>`.
pub fn bucket_name(space: &str, at_ms: i64) -> Result<String, Problems> {
    if !space_ok(space) {
        return Err(Problems::one(
            Problem::error(
                codes::INVALID,
                format!(
                    "`{space}` cannot name a token: a space id of 1 to {SPACE_MAX} letters, \
                     digits, `-`, `.` or `_`"
                ),
            )
            .with("space", space),
        ));
    }
    Ok(format!(
        "{BUCKET_PREFIX}{space}:{}",
        format_time(at_ms - at_ms.rem_euclid(1000))
    ))
}

/// What a bucket token's name says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BucketMinted {
    pub space: String,
    /// When it was minted, UTC milliseconds (whole seconds).
    pub at_ms: i64,
}

/// What a name of exactly [`bucket_name`]'s shape says; `None` for any other.
pub fn parse_bucket(name: &str) -> Option<BucketMinted> {
    let rest = name.strip_prefix(BUCKET_PREFIX)?;
    let (space, time) = rest.split_once(':')?;
    if !space_ok(space) || !is_time(time) {
        return None;
    }
    Some(BucketMinted {
        space: space.to_owned(),
        at_ms: parse_time(time).ok()?,
    })
}

/// The body of `POST /accounts/{account}/tokens` for a bucket token: one policy, the group
/// [`BUCKET_ITEM_WRITE`] on `bucket` alone, valid from `env`'s now for `ttl_ms`. Refused: a bad
/// account id, bucket name, jurisdiction or space, the group not listed at [`BUCKET_SCOPE`],
/// a TTL under [`TTL_MIN_MS`] or over [`BUCKET_TTL_MAX_MS`].
pub fn bucket_mint_body(
    account: &str,
    bucket: &str,
    jurisdiction: &str,
    groups: &PermissionGroups,
    space: &str,
    ttl_ms: i64,
    env: &Env,
) -> Result<Value, Problems> {
    let mut out = Problems::new();
    if !is_id(account) {
        out.push(
            Problem::error(
                codes::INVALID,
                format!("`{account}` is not an account id: 32 lowercase hex digits"),
            )
            .with("account", account),
        );
    }
    if !valid_bucket(bucket) {
        out.push(
            Problem::error(
                codes::INVALID,
                format!(
                    "`{bucket}` is not a bucket name: 3 to 63 of a-z, 0-9 and -, no hyphen at \
                     either end"
                ),
            )
            .with("bucket", bucket),
        );
    }
    if !JURISDICTIONS.contains(&jurisdiction) {
        out.push(
            Problem::error(
                codes::INVALID,
                format!(
                    "`{jurisdiction}` is not a jurisdiction: one of {}",
                    JURISDICTIONS.join(", ")
                ),
            )
            .with("jurisdiction", jurisdiction),
        );
    }
    if !(TTL_MIN_MS..=BUCKET_TTL_MAX_MS).contains(&ttl_ms) {
        out.push(
            Problem::error(
                codes::TTL,
                format!(
                    "a bucket token lives from {} minute to {} days, not {ttl_ms} ms",
                    TTL_MIN_MS / 60_000,
                    BUCKET_TTL_MAX_MS / 86_400_000
                ),
            )
            .with("ttl_ms", ttl_ms),
        );
    }
    let now = env.now_ms - env.now_ms.rem_euclid(1000);
    let token_name = match bucket_name(space, now) {
        Ok(n) => n,
        Err(p) => {
            out.extend(p);
            String::new()
        }
    };
    let group = match groups.find_at(BUCKET_ITEM_WRITE, BUCKET_SCOPE) {
        Some(g) => g.id.clone(),
        None => {
            out.push(
                Problem::error(
                    codes::GROUP,
                    format!("no `{BUCKET_ITEM_WRITE}` permission group at {BUCKET_SCOPE}"),
                )
                .with("group", BUCKET_ITEM_WRITE)
                .with("scope", BUCKET_SCOPE),
            );
            String::new()
        }
    };
    if out.has_errors() {
        return Err(out);
    }
    let end = now.saturating_add(ttl_ms);
    Ok(json!({
        "name": token_name,
        "policies": [{
            "effect": "allow",
            "permission_groups": [{ "id": group }],
            "resources": { bucket_resource(account, jurisdiction, bucket): "*" },
        }],
        "not_before": format_time(now),
        "expires_on": format_time(end - end.rem_euclid(1000)),
    }))
}

/// R2's S3 credentials of an API token. Never kept: made when a job is started, from the
/// minted token's value, and given only to the call that starts it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct S3Credentials {
    /// The token's id.
    #[serde(rename = "accessKeyId")]
    pub access_key_id: String,
    /// The SHA-256 of the token's value, in lowercase hex.
    #[serde(rename = "secretAccessKey")]
    pub secret_access_key: String,
}

impl fmt::Debug for S3Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3Credentials")
            .field("access_key_id", &self.access_key_id)
            .field("secret_access_key", &"<redacted>")
            .finish()
    }
}

/// The S3 credentials of the API token `id` whose value is `value`: Access Key ID = the
/// token's id, Secret Access Key = the SHA-256 of its value in hex (Cloudflare's docs, R2,
/// "Get S3 API credentials from an API token").
pub fn s3_credentials(id: &str, value: &str) -> S3Credentials {
    let digest = Sha256::digest(value.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    S3Credentials {
        access_key_id: id.to_owned(),
        secret_access_key: hex,
    }
}
