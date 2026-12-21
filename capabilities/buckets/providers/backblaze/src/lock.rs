//! A bucket's Object Lock, sans I/O: the `b2_list_buckets` request for one bucket and what its
//! answer says of the lock and its default retention.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::LOCK;

/// The path of B2's native `b2_list_buckets` under the authorization answer's `apiUrl`.
pub const LIST_BUCKETS_PATH: &str = "/b2api/v4/b2_list_buckets";

/// Days in a year of retention, as Object Lock counts them.
const DAYS_PER_YEAR: u64 = 365;

/// A request for the host to send. It adds `Authorization` with the session token of the
/// authorization answer; the request never holds it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Request {
    pub method: String,
    pub url: String,
    /// The JSON body.
    pub body: Value,
}

/// What B2 says of a bucket's Object Lock.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Lock {
    /// Whether files in the bucket can be locked.
    pub enabled: bool,
    /// Whether the key may read the lock configuration; when not, `enabled` and
    /// `default_retention` say nothing.
    pub readable: bool,
    /// The retention a new file gets unless it asks for another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_retention: Option<Retention>,
}

/// A default retention.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Retention {
    /// `governance` or `compliance`.
    pub mode: String,
    pub days: u32,
}

fn bad(why: &str) -> Problems {
    Problems::one(Problem::error(LOCK, why))
}

/// Whether `url` is `https://<host>.backblazeb2.com` and nothing more: the host sends the
/// session token there, so it goes nowhere else.
fn b2_api_url(url: &str) -> bool {
    url.strip_prefix("https://")
        .and_then(|host| host.strip_suffix(".backblazeb2.com"))
        .is_some_and(|sub| {
            !sub.is_empty()
                && !sub.starts_with(['.', '-'])
                && sub
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        })
}

/// The `b2_list_buckets` request for `bucket`, from the answer of [`crate::AUTHORIZE_URL`]
/// (`buckets.backblaze.lock`): its `apiInfo.storageApi.apiUrl` and `accountId`, not its token.
pub fn list_buckets(answer: &Value, bucket: &str) -> Result<Request, Problems> {
    if !crate::valid_bucket(bucket) {
        return Err(bad("the bucket is not a valid B2 bucket name"));
    }
    let api_url = answer["apiInfo"]["storageApi"]["apiUrl"]
        .as_str()
        .filter(|u| b2_api_url(u))
        .ok_or_else(|| bad("B2's authorization answer has no Backblaze API URL"))?;
    let account = answer["accountId"]
        .as_str()
        .filter(|a| (1..=64).contains(&a.len()) && a.bytes().all(|b| b.is_ascii_alphanumeric()))
        .ok_or_else(|| bad("B2's authorization answer has no account id"))?;
    Ok(Request {
        method: "POST".into(),
        url: format!("{api_url}{LIST_BUCKETS_PATH}"),
        body: json!({ "accountId": account, "bucketName": bucket }),
    })
}

/// The default retention in `value.defaultRetention`, if one is set.
fn retention(value: &Value) -> Result<Option<Retention>, Problems> {
    let r = &value["defaultRetention"];
    if r.is_null() || r["mode"].is_null() {
        return Ok(None);
    }
    let mode = match r["mode"].as_str() {
        Some("governance") => "governance",
        Some("compliance") => "compliance",
        _ => {
            return Err(bad(
                "the default retention's mode is neither governance nor compliance",
            ));
        }
    };
    let period = &r["period"];
    let duration = period["duration"]
        .as_u64()
        .filter(|d| *d > 0)
        .ok_or_else(|| bad("the default retention has no period"))?;
    let days = match period["unit"].as_str() {
        Some("days") => Some(duration),
        Some("years") => duration.checked_mul(DAYS_PER_YEAR),
        _ => {
            return Err(bad(
                "the default retention's unit is neither days nor years",
            ));
        }
    }
    .and_then(|d| u32::try_from(d).ok())
    .ok_or_else(|| bad("the default retention is too long"))?;
    Ok(Some(Retention {
        mode: mode.into(),
        days,
    }))
}

/// `bucket`'s Object Lock from the answer of [`list_buckets`] (`buckets.backblaze.lock`). A
/// configuration the key may not read is `readable: false`, not a problem.
pub fn parse_lock(answer: &Value, bucket: &str) -> Result<Lock, Problems> {
    let found = answer["buckets"]
        .as_array()
        .and_then(|all| {
            all.iter()
                .find(|b| b["bucketName"].as_str() == Some(bucket))
        })
        .ok_or_else(|| bad("B2's answer does not list the bucket"))?;
    let config = &found["fileLockConfiguration"];
    let readable = config["isClientAuthorizedToRead"]
        .as_bool()
        .ok_or_else(|| bad("B2's answer has no Object Lock configuration for the bucket"))?;
    if !readable {
        return Ok(Lock {
            enabled: false,
            readable: false,
            default_retention: None,
        });
    }
    let value = &config["value"];
    let enabled = value["isFileLockEnabled"]
        .as_bool()
        .ok_or_else(|| bad("B2's answer does not say whether Object Lock is on"))?;
    Ok(Lock {
        enabled,
        readable: true,
        default_retention: retention(value)?,
    })
}
