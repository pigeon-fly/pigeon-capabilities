//! AWS Signature Version 4 for S3-compatible providers, path-style addressing only. Ported
//! from the platform's `core/s3.rs`; the time comes from [`pigeon_kit::Env`].

use hmac::{Hmac, Mac};
use pigeon_buckets::Keys;
use pigeon_kit::env::Day;
use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::codes;

/// The SHA-256 of an empty body, for requests that carry none.
pub const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
/// The payload hash sent when the body is not hashed.
pub const UNSIGNED_PAYLOAD: &str = "UNSIGNED-PAYLOAD";
/// The longest a presigned link may live through the tools, in seconds.
pub const PRESIGN_MAX_S: u32 = 3600;

/// Where a provider's S3 API is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    /// Such as `https://s3.fr-par.scw.cloud`, with no trailing slash.
    pub base: String,
    /// The region requests are signed for.
    pub region: String,
}

impl Endpoint {
    /// The host part of `base`, which is what the `host` header carries.
    pub fn host(&self) -> &str {
        let rest = self.base.split_once("://").map_or(&*self.base, |(_, r)| r);
        rest.split('/').next().unwrap_or(rest)
    }
}

/// Percent-encodes `s` as AWS asks: `A-Za-z0-9-._~` stay, all else is `%XX` in capitals. A `/`
/// stays when `encode_slash` is false.
pub fn uri_encode(s: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(b));
            }
            b'/' if !encode_slash => out.push('/'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The path-style request path for `key` in `bucket`: `/{bucket}/{encoded key}`; `/{bucket}`
/// for an empty key.
pub fn object_path(bucket: &str, key: &str) -> String {
    if key.is_empty() {
        format!("/{bucket}")
    } else {
        format!("/{bucket}/{}", uri_encode(key, false))
    }
}

/// `ms` since the epoch as `YYYYMMDDTHHMMSSZ`.
pub fn amz_date(ms: i64) -> String {
    let day = Day::of_ms(ms.max(0));
    let (y, m, d) = day.ymd();
    let rem = (ms.max(0) - day.start_ms()) / 1000;
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key)
        .unwrap_or_else(|_| <Hmac<Sha256> as Mac>::new(&Default::default()));
    m.update(data);
    m.finalize().into_bytes().into()
}

fn scope(amz_date: &str, region: &str) -> String {
    let day = amz_date.get(..8).unwrap_or(amz_date);
    format!("{day}/{region}/s3/aws4_request")
}

fn signing_key(keys: &Keys, amz_date: &str, region: &str) -> [u8; 32] {
    let day = amz_date.get(..8).unwrap_or(amz_date);
    let k = hmac(
        format!("AWS4{}", keys.secret_access_key).as_bytes(),
        day.as_bytes(),
    );
    let k = hmac(&k, region.as_bytes());
    let k = hmac(&k, b"s3");
    hmac(&k, b"aws4_request")
}

/// The query as it is signed and sent: each name and value encoded, the pairs sorted.
pub fn query_string(query: &[(String, String)]) -> String {
    let mut pairs: Vec<(String, String)> = query
        .iter()
        .map(|(k, v)| (uri_encode(k, true), uri_encode(v, true)))
        .collect();
    pairs.sort();
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn signature(canonical: &str, keys: &Keys, amz_date: &str, region: &str) -> String {
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{}\n{}",
        scope(amz_date, region),
        sha256_hex(canonical.as_bytes())
    );
    hex::encode(hmac(
        &signing_key(keys, amz_date, region),
        to_sign.as_bytes(),
    ))
}

/// Signs a request. `path` is the encoded request path. Answers the headers to send: `headers`
/// (lowercased, trimmed) plus `host`, `x-amz-date`, `x-amz-content-sha256` and `authorization`.
/// `payload_sha256` is the body's hash, or [`UNSIGNED_PAYLOAD`].
#[allow(clippy::too_many_arguments)]
pub fn sign(
    method: &str,
    endpoint: &Endpoint,
    path: &str,
    query: &[(String, String)],
    headers: &[(String, String)],
    payload_sha256: &str,
    keys: &Keys,
    amz_date: &str,
) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    all.push(("host".into(), endpoint.host().into()));
    all.push(("x-amz-date".into(), amz_date.into()));
    all.push(("x-amz-content-sha256".into(), payload_sha256.into()));
    all.sort();
    let canonical_headers: String = all.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed = all
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let canonical = format!(
        "{method}\n{path}\n{}\n{canonical_headers}\n{signed}\n{payload_sha256}",
        query_string(query)
    );
    let sig = signature(&canonical, keys, amz_date, &endpoint.region);
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{},SignedHeaders={signed},Signature={sig}",
        keys.access_key_id,
        scope(amz_date, &endpoint.region)
    );
    all.push(("authorization".into(), authorization));
    all
}

/// A presigned GET link for `path`, valid for `expires_s` seconds from `env`'s time (1 to
/// [`PRESIGN_MAX_S`], else `buckets.s3.expiry`).
pub fn presign_get(
    env: &Env,
    endpoint: &Endpoint,
    path: &str,
    keys: &Keys,
    expires_s: u32,
) -> Result<String, Problems> {
    if !(1..=PRESIGN_MAX_S).contains(&expires_s) {
        return Err(Problems::one(
            Problem::error(
                codes::EXPIRY,
                format!("`expires_s` must be 1 to {PRESIGN_MAX_S}"),
            )
            .at_path("expires_s"),
        ));
    }
    Ok(presign_url(
        endpoint,
        path,
        keys,
        &amz_date(env.now_ms),
        expires_s,
    ))
}

/// Like [`presign_get`], without the limit, at `amz_date`.
pub fn presign_url(
    endpoint: &Endpoint,
    path: &str,
    keys: &Keys,
    amz_date: &str,
    expires_s: u32,
) -> String {
    let query = vec![
        (
            "X-Amz-Algorithm".to_string(),
            "AWS4-HMAC-SHA256".to_string(),
        ),
        (
            "X-Amz-Credential".to_string(),
            format!(
                "{}/{}",
                keys.access_key_id,
                scope(amz_date, &endpoint.region)
            ),
        ),
        ("X-Amz-Date".to_string(), amz_date.to_string()),
        ("X-Amz-Expires".to_string(), expires_s.to_string()),
        ("X-Amz-SignedHeaders".to_string(), "host".to_string()),
    ];
    let cq = query_string(&query);
    let canonical = format!(
        "GET\n{path}\n{cq}\nhost:{}\n\nhost\n{UNSIGNED_PAYLOAD}",
        endpoint.host()
    );
    let sig = signature(&canonical, keys, amz_date, &endpoint.region);
    format!("{}{path}?{cq}&X-Amz-Signature={sig}", endpoint.base)
}
