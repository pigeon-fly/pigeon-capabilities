//! Object Lock retention, sans I/O (0.1.5): a file's retention set and read through the S3
//! API (`PUT`/`GET ?retention`), the lock headers a HEAD answers, and the rule that a lock is
//! only ever kept or lengthened ([`never_shortens`]).
//!
//! Only GOVERNANCE is ever set, and `x-amz-bypass-governance-retention` is never sent: a
//! request built here cannot shorten or remove a lock. PutObjectRetention carries a
//! `Content-MD5` of its body, which S3 requires of the call (B2 follows S3's API); the body
//! is also signed through `x-amz-content-sha256`. The MD5 is this crate's own ([`md5`]), so
//! no dependency is added for sixteen bytes.

use std::collections::BTreeMap;

use pigeon_buckets::Keys;
use pigeon_kit::env::parse_time;
use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::request::{MAX_KEY, Request, signed};
use crate::sign::{EMPTY_SHA256, Endpoint, Payload, object_path};
use crate::throttle::answer_problem;
use crate::xml::{parse_http_date, rfc3339_millis, unescape};

/// The latest retain-until date a request is built for: the last millisecond of 9999.
pub const MAX_RETAIN_UNTIL_MS: i64 = 253_402_300_799_999;

/// The S3 error code of a GetObjectRetention for a file that has no retention.
pub const NO_RETENTION_CODE: &str = "NoSuchObjectLockConfiguration";
/// What Backblaze B2 answers for it instead, as seen live ("The specified object does not have a
/// ObjectLock configuration").
pub const NO_RETENTION_CODE_B2: &str = "ObjectLockConfigurationNotFoundError";

/// An Object Lock mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Mode {
    /// Lifted or shortened only by a key that may bypass governance.
    Governance,
    /// Lifted or shortened by no one until it ends.
    Compliance,
}

impl Mode {
    /// As S3 writes it: `GOVERNANCE` or `COMPLIANCE`.
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Governance => "GOVERNANCE",
            Mode::Compliance => "COMPLIANCE",
        }
    }

    /// `GOVERNANCE` or `COMPLIANCE`, in any case.
    pub fn parse(s: &str) -> Option<Mode> {
        match s.trim().to_ascii_uppercase().as_str() {
            "GOVERNANCE" => Some(Mode::Governance),
            "COMPLIANCE" => Some(Mode::Compliance),
            _ => None,
        }
    }
}

/// A file's retention: its mode and the time it holds until, in ms since the epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retention {
    pub mode: Mode,
    pub retain_until_ms: i64,
}

/// What a HEAD answer says of a file's lock and user metadata.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HeadLock {
    /// `x-amz-object-lock-mode`, when sent and known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_mode: Option<Mode>,
    /// `x-amz-object-lock-retain-until-date`, in ms since the epoch, when sent and readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retain_until_ms: Option<i64>,
    /// `x-amz-object-lock-legal-hold`: `ON` is true, `OFF` false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legal_hold: Option<bool>,
    /// The `x-amz-meta-*` headers, named without the prefix and lowercased (`sha256`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub meta: BTreeMap<String, String>,
}

impl HeadLock {
    /// The retention the headers prove: a known mode and a readable date, both.
    pub fn retention(&self) -> Option<Retention> {
        Some(Retention {
            mode: self.lock_mode?,
            retain_until_ms: self.retain_until_ms?,
        })
    }
}

/// What to do about a file's retention so it holds until a wanted time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum Decision {
    /// It already holds until then or later, locked: send nothing.
    Keep,
    /// Set GOVERNANCE until `retain_until_ms`: the file has no lock, one that has ended, or a
    /// GOVERNANCE one that ends sooner (lengthening needs no bypass).
    Set { retain_until_ms: i64 },
}

fn refuse(path: &str, why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::RETENTION, why).at_path(path))
}

/// A time the S3 API writes: RFC 3339 (`2027-03-04T10:00:00.000Z`), or an HTTP date.
pub fn parse_lock_date(s: &str) -> Option<i64> {
    parse_time(s.trim())
        .ok()
        .filter(|_| s.contains(['T', 't']))
        .or_else(|| parse_http_date(s))
}

/// The lock and user metadata of a HEAD answer's `headers` (any case). An unknown mode or an
/// unreadable date reads as absent, never as a lock.
pub fn parse_head_lock(headers: &[(String, String)]) -> HeadLock {
    let mut out = HeadLock::default();
    for (name, value) in headers {
        let name = name.trim().to_ascii_lowercase();
        match name.as_str() {
            "x-amz-object-lock-mode" => out.lock_mode = Mode::parse(value),
            "x-amz-object-lock-retain-until-date" => out.retain_until_ms = parse_lock_date(value),
            "x-amz-object-lock-legal-hold" => {
                out.legal_hold = match value.trim().to_ascii_uppercase().as_str() {
                    "ON" => Some(true),
                    "OFF" => Some(false),
                    _ => None,
                }
            }
            _ => {
                if let Some(m) = name.strip_prefix("x-amz-meta-").filter(|m| !m.is_empty()) {
                    out.meta.insert(m.to_string(), value.trim().to_string());
                }
            }
        }
    }
    out
}

/// The rule a lock follows: never shortened, never weakened. Keep a lock of either mode that
/// holds until `wanted_until_ms` or later; set GOVERNANCE until `wanted_until_ms` when there
/// is none, it has ended (at `now_ms`), or it is GOVERNANCE and ends sooner. A COMPLIANCE lock
/// that ends sooner is refused (`buckets.s3.retention`): it is lengthened only in COMPLIANCE,
/// which this crate never sets. A wanted time not after `now_ms` is refused too.
pub fn never_shortens(
    current: Option<&Retention>,
    wanted_until_ms: i64,
    now_ms: i64,
) -> Result<Decision, Problems> {
    if wanted_until_ms <= now_ms || wanted_until_ms > MAX_RETAIN_UNTIL_MS {
        return Err(refuse(
            "retain_until_ms",
            "a retention holds until a time after now, at most the year 9999",
        ));
    }
    match current {
        Some(c) if c.retain_until_ms >= wanted_until_ms => Ok(Decision::Keep),
        Some(c) if c.mode == Mode::Compliance && c.retain_until_ms > now_ms => Err(refuse(
            "current",
            "a COMPLIANCE lock ends sooner than wanted, and only COMPLIANCE lengthens it",
        )),
        _ => Ok(Decision::Set {
            retain_until_ms: wanted_until_ms,
        }),
    }
}

/// The body of a PutObjectRetention: GOVERNANCE until `retain_until_ms`, written as RFC 3339
/// in UTC with milliseconds.
pub fn retention_body(retain_until_ms: i64) -> String {
    format!(
        "<Retention xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Mode>GOVERNANCE</Mode>\
         <RetainUntilDate>{}</RetainUntilDate></Retention>",
        rfc3339_millis(retain_until_ms)
    )
}

fn check_target(p: &mut Problems, key: &str, version_id: Option<&str>) {
    if key.is_empty() || key.len() > MAX_KEY {
        p.push(
            Problem::error(codes::KEY, format!("an object key is 1 to {MAX_KEY} bytes"))
                .at_path("key"),
        );
    }
    if version_id.is_some_and(|v| v.is_empty() || v.len() > MAX_KEY || v.contains(char::is_control))
    {
        p.push(
            Problem::error(codes::KEY, format!("a version id is 1 to {MAX_KEY} bytes"))
                .at_path("version_id"),
        );
    }
}

fn query(version_id: Option<&str>) -> Vec<(String, String)> {
    let mut q = vec![("retention".to_string(), String::new())];
    if let Some(v) = version_id {
        q.push(("versionId".into(), v.into()));
    }
    q
}

/// PutObjectRetention (`PUT ?retention`, with `versionId` when given): GOVERNANCE until
/// `retain_until_ms`, which is after `env`'s now (else `buckets.s3.retention`). Answers the
/// request and the body to send with it ([`retention_body`]). Signed with the body's SHA-256;
/// `content-length` and `content-md5` (the body's MD5 in base64) are signed too. Never sends
/// `x-amz-bypass-governance-retention`: a provider refuses it when it would shorten a
/// GOVERNANCE lock, which [`never_shortens`] keeps from being asked.
#[allow(clippy::too_many_arguments)]
pub fn put_object_retention(
    env: &Env,
    endpoint: &Endpoint,
    bucket: &str,
    key: &str,
    version_id: Option<&str>,
    retain_until_ms: i64,
    keys: &Keys,
) -> Result<(Request, String), Problems> {
    let mut p = Problems::new();
    check_target(&mut p, key, version_id);
    if retain_until_ms <= env.now_ms || retain_until_ms > MAX_RETAIN_UNTIL_MS {
        p.push(
            Problem::error(
                codes::RETENTION,
                "a retention holds until a time after now, at most the year 9999",
            )
            .at_path("retain_until_ms"),
        );
    }
    if !p.is_empty() {
        return Err(p);
    }
    let body = retention_body(retain_until_ms);
    let headers = vec![
        ("content-length".to_string(), body.len().to_string()),
        ("content-md5".to_string(), content_md5(body.as_bytes())),
    ];
    let payload = Payload::of(body.as_bytes());
    let r = signed(
        env,
        "PUT",
        endpoint,
        &object_path(bucket, key),
        &query(version_id),
        &headers,
        payload.hash(),
        keys,
    );
    Ok((r, body))
}

/// GetObjectRetention (`GET ?retention`, with `versionId` when given). Its answer is read by
/// [`parse_object_retention`].
pub fn get_object_retention(
    env: &Env,
    endpoint: &Endpoint,
    bucket: &str,
    key: &str,
    version_id: Option<&str>,
    keys: &Keys,
) -> Result<Request, Problems> {
    let mut p = Problems::new();
    check_target(&mut p, key, version_id);
    if !p.is_empty() {
        return Err(p);
    }
    Ok(signed(
        env,
        "GET",
        endpoint,
        &object_path(bucket, key),
        &query(version_id),
        &[],
        EMPTY_SHA256,
        keys,
    ))
}

fn tag(xml: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{name}>"))? + start;
    Some(unescape(xml[start..end].trim()))
}

/// The answer of [`get_object_retention`], of `status`: a 2xx `<Retention>` is the file's
/// retention (`None` when it holds no mode, as for a file never locked); a `404
/// NoSuchObjectLockConfiguration` or `ObjectLockConfigurationNotFoundError` (B2's) is `None`
/// too. Any other answer is [`answer_problem`]'s (a
/// throttle is `buckets.s3.slow_down`, with `retry_after` read at `now_ms`). A `<Retention>`
/// with an unknown mode or an unreadable date is `buckets.s3.answer`: never read as a lock.
pub fn parse_object_retention(
    status: u16,
    xml: &str,
    retry_after: Option<&str>,
    now_ms: i64,
) -> Result<Option<Retention>, Problems> {
    if !(200..300).contains(&status) {
        let none = [NO_RETENTION_CODE, NO_RETENTION_CODE_B2];
        if status == 404 && tag(xml, "Code").is_some_and(|c| none.contains(&c.as_str())) {
            return Ok(None);
        }
        return Err(Problems::one(answer_problem(
            status,
            xml,
            retry_after,
            now_ms,
        )));
    }
    let bad = |why: &str| Problems::one(Problem::error(codes::ANSWER, why));
    if !xml.contains("<Retention") {
        return Err(bad("the answer is not a retention"));
    }
    let Some(mode) = tag(xml, "Mode").filter(|m| !m.is_empty()) else {
        return Ok(None);
    };
    let mode = Mode::parse(&mode).ok_or_else(|| bad("the retention's mode is not known"))?;
    let retain_until_ms = tag(xml, "RetainUntilDate")
        .and_then(|d| parse_lock_date(&d))
        .ok_or_else(|| bad("the retention's date does not read"))?;
    Ok(Some(Retention {
        mode,
        retain_until_ms,
    }))
}

/// The answer of [`put_object_retention`], of `status`: a 2xx is done; any other is
/// [`answer_problem`]'s.
pub fn parse_put_retention(
    status: u16,
    xml: &str,
    retry_after: Option<&str>,
    now_ms: i64,
) -> Result<(), Problems> {
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(Problems::one(answer_problem(
            status,
            xml,
            retry_after,
            now_ms,
        )))
    }
}

/// `Content-MD5`: the MD5 of `data`, in base64.
pub fn content_md5(data: &[u8]) -> String {
    base64(&md5(data))
}

fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(A[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The MD5 (RFC 1321) of `data`. Only for `Content-MD5`, which a provider checks a body
/// against; never for anything that must resist tampering.
pub fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    // floor(abs(sin(i + 1)) × 2^32), as RFC 1321 tabulates it.
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_le_bytes());
    let mut h: [u32; 4] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476];
    for block in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, w) in block.chunks_exact(4).enumerate() {
            m[i] = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
        }
        let [mut a, mut b, mut c, mut d] = h;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
    }
    let mut out = [0u8; 16];
    for (i, w) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_meets_rfc_1321s_test_suite() {
        for (input, want) in [
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("a", "0cc175b9c0f1b6a831c399e269772661"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            (
                "abcdefghijklmnopqrstuvwxyz",
                "c3fcd3d76192e4007dfb496cca67e13b",
            ),
            (
                "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
                "d174ab98d277d9f5a5611c2c9f419d9f",
            ),
            (
                "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                "57edf4a22be3c955ac49da2e2107b67a",
            ),
        ] {
            assert_eq!(hex::encode(md5(input.as_bytes())), want, "{input:?}");
        }
    }

    #[test]
    fn base64_pads() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        // The Content-MD5 of an empty body, as S3 documents it.
        assert_eq!(content_md5(b""), "1B2M2Y8AsgTpgAmY7PhCfg==");
    }
}
