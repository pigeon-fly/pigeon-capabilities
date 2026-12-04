//! Signed requests a host sends as they are: method, URL and headers. A request never holds
//! the secret key, only the signature it made.

use pigeon_buckets::Keys;
use pigeon_kit::Env;
use serde::{Deserialize, Serialize};

use crate::sign::{EMPTY_SHA256, Endpoint, amz_date, object_path, query_string, sign};

/// A request to send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
}

/// The query of a ListObjectsV2 call. `max_keys` is held to 1..=1000.
pub fn list_objects_query(
    prefix: Option<&str>,
    delimiter: Option<&str>,
    max_keys: u32,
    token: Option<&str>,
) -> Vec<(String, String)> {
    let mut q = vec![
        ("list-type".to_string(), "2".to_string()),
        ("max-keys".to_string(), max_keys.clamp(1, 1000).to_string()),
    ];
    if let Some(p) = prefix.filter(|p| !p.is_empty()) {
        q.push(("prefix".into(), p.into()));
    }
    if let Some(d) = delimiter.filter(|d| !d.is_empty()) {
        q.push(("delimiter".into(), d.into()));
    }
    if let Some(t) = token.filter(|t| !t.is_empty()) {
        q.push(("continuation-token".into(), t.into()));
    }
    q
}

/// The query of a ListObjectVersions call for one entry: whether a bucket has ever held
/// anything.
pub fn versions_query() -> Vec<(String, String)> {
    vec![
        ("versions".into(), String::new()),
        ("max-keys".into(), "1".into()),
    ]
}

/// One signed request.
#[allow(clippy::too_many_arguments)]
pub fn signed(
    env: &Env,
    method: &str,
    endpoint: &Endpoint,
    path: &str,
    query: &[(String, String)],
    headers: &[(String, String)],
    payload_sha256: &str,
    keys: &Keys,
) -> Request {
    let headers = sign(
        method,
        endpoint,
        path,
        query,
        headers,
        payload_sha256,
        keys,
        &amz_date(env.now_ms),
    );
    let qs = query_string(query);
    let url = if qs.is_empty() {
        format!("{}{path}", endpoint.base)
    } else {
        format!("{}{path}?{qs}", endpoint.base)
    };
    Request {
        method: method.into(),
        url,
        headers,
    }
}

/// ListBuckets.
pub fn list_buckets(env: &Env, endpoint: &Endpoint, keys: &Keys) -> Request {
    signed(env, "GET", endpoint, "/", &[], &[], EMPTY_SHA256, keys)
}

/// ListObjectsV2 of `bucket`.
#[allow(clippy::too_many_arguments)]
pub fn list_objects(
    env: &Env,
    endpoint: &Endpoint,
    bucket: &str,
    prefix: Option<&str>,
    delimiter: Option<&str>,
    max_keys: u32,
    token: Option<&str>,
    keys: &Keys,
) -> Request {
    let q = list_objects_query(prefix, delimiter, max_keys, token);
    let path = object_path(bucket, "");
    signed(env, "GET", endpoint, &path, &q, &[], EMPTY_SHA256, keys)
}

/// ListObjectVersions of `bucket`, one entry.
pub fn list_versions(env: &Env, endpoint: &Endpoint, bucket: &str, keys: &Keys) -> Request {
    let path = object_path(bucket, "");
    signed(
        env,
        "GET",
        endpoint,
        &path,
        &versions_query(),
        &[],
        EMPTY_SHA256,
        keys,
    )
}

/// HeadObject.
pub fn head_object(
    env: &Env,
    endpoint: &Endpoint,
    bucket: &str,
    key: &str,
    keys: &Keys,
) -> Request {
    let path = object_path(bucket, key);
    signed(env, "HEAD", endpoint, &path, &[], &[], EMPTY_SHA256, keys)
}

/// GetObject, the whole of it or `range` (`offset`, `len`).
pub fn get_object(
    env: &Env,
    endpoint: &Endpoint,
    bucket: &str,
    key: &str,
    range: Option<(u64, u64)>,
    keys: &Keys,
) -> Request {
    let path = object_path(bucket, key);
    let headers: Vec<(String, String)> = range
        .filter(|(_, len)| *len > 0)
        .map(|(offset, len)| {
            (
                "range".to_string(),
                format!("bytes={offset}-{}", offset + len - 1),
            )
        })
        .into_iter()
        .collect();
    signed(
        env,
        "GET",
        endpoint,
        &path,
        &[],
        &headers,
        EMPTY_SHA256,
        keys,
    )
}
