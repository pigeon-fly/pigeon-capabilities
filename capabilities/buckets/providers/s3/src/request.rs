//! Signed requests a host sends as they are: method, URL and headers. A request never holds
//! the secret key, only the signature it made. Reads first, then writes: a put, and a
//! multipart upload's create, part, complete, abort and part list.

use pigeon_buckets::Keys;
use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::sign::{EMPTY_SHA256, Endpoint, Payload, amz_date, object_path, query_string, sign};
use crate::xml::escape;

/// The highest part number of a multipart upload; the lowest is 1.
pub const MAX_PART: u32 = 10_000;
/// The largest body of one put or one part, in bytes (5 GiB).
pub const MAX_PUT: u64 = 5 * 1024 * 1024 * 1024;
/// The most bytes of user metadata on an object: its names and values together.
pub const MAX_META: usize = 2048;
/// The longest object key, in bytes.
pub const MAX_KEY: usize = 1024;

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

/// GetObject, the whole of it or `range` (`offset`, `len`). The `range` header is sent but
/// not signed: SigV4 asks only `host` and the `x-amz-*` headers to be, and a proxy on the way
/// (a Worker's fetch, a cache) may drop a `range` it does not keep, after which a provider
/// refuses a signature that names it (`SignatureDoesNotMatch`). A provider that is not sent
/// the range answers the whole object, `200`, which the reader can tell from a `206`.
pub fn get_object(
    env: &Env,
    endpoint: &Endpoint,
    bucket: &str,
    key: &str,
    range: Option<(u64, u64)>,
    keys: &Keys,
) -> Request {
    let path = object_path(bucket, key);
    let mut r = signed(env, "GET", endpoint, &path, &[], &[], EMPTY_SHA256, keys);
    if let Some((offset, len)) = range.filter(|(_, len)| *len > 0) {
        r.headers.push((
            "range".to_string(),
            format!("bytes={offset}-{}", offset + len - 1),
        ));
    }
    r
}

fn problem(code: pigeon_kit::problem::Code, path: &str, message: impl Into<String>) -> Problem {
    Problem::error(code, message).at_path(path)
}

fn done<T>(problems: Problems, value: impl FnOnce() -> T) -> Result<T, Problems> {
    if problems.is_empty() {
        Ok(value())
    } else {
        Err(problems)
    }
}

fn check_key(p: &mut Problems, key: &str) {
    if key.is_empty() || key.len() > MAX_KEY {
        p.push(problem(
            codes::KEY,
            "key",
            format!("an object key is 1 to {MAX_KEY} bytes"),
        ));
    }
}

fn check_upload_id(p: &mut Problems, upload_id: &str) {
    if upload_id.is_empty() || upload_id.len() > MAX_KEY {
        p.push(problem(
            codes::KEY,
            "upload_id",
            format!("an upload id is 1 to {MAX_KEY} bytes"),
        ));
    }
}

fn check_part_number(p: &mut Problems, path: &str, n: u32) {
    if !(1..=MAX_PART).contains(&n) {
        p.push(problem(
            codes::PART,
            path,
            format!("a part number is 1 to {MAX_PART}"),
        ));
    }
}

fn check_body(p: &mut Problems, content_length: u64, payload: &Payload) {
    if !payload.is_valid() {
        p.push(problem(
            codes::HEADER,
            "payload",
            "a payload's SHA-256 is 64 lowercase hex digits",
        ));
    }
    if *payload == Payload::Empty && content_length != 0 {
        p.push(problem(
            codes::HEADER,
            "content_length",
            "an empty payload has a length of 0",
        ));
    }
    if content_length > MAX_PUT {
        p.push(problem(
            codes::HEADER,
            "content_length",
            format!("one put or part holds at most {MAX_PUT} bytes"),
        ));
    }
}

/// User metadata as headers: each `(name, value)` becomes `x-amz-meta-{name}`, the name
/// lowercased. A name is ASCII letters, digits and `-`, and no two are the same once
/// lowercased; a value is printable ASCII with no space at either end and no two spaces
/// together (which signing would fold). Names and values together are at most [`MAX_META`]
/// bytes. Else `buckets.s3.header`, at `meta[i]`.
pub fn meta_headers(meta: &[(String, String)]) -> Result<Vec<(String, String)>, Problems> {
    let mut p = Problems::new();
    let mut out: Vec<(String, String)> = Vec::with_capacity(meta.len());
    let mut size = 0usize;
    for (i, (name, value)) in meta.iter().enumerate() {
        let at = format!("meta[{i}]");
        let name = name.to_ascii_lowercase();
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            p.push(problem(
                codes::HEADER,
                &at,
                "a metadata name is ASCII letters, digits and `-`",
            ));
            continue;
        }
        let header = format!("x-amz-meta-{name}");
        if out.iter().any(|(h, _)| *h == header) {
            p.push(problem(
                codes::HEADER,
                &at,
                format!("the metadata name `{name}` is given twice"),
            ));
            continue;
        }
        if !value.bytes().all(|b| (0x20..=0x7e).contains(&b))
            || value.starts_with(' ')
            || value.ends_with(' ')
            || value.contains("  ")
        {
            p.push(problem(
                codes::HEADER,
                &at,
                "a metadata value is printable ASCII, with no space at either end or two together",
            ));
            continue;
        }
        size += name.len() + value.len();
        out.push((header, value.clone()));
    }
    if size > MAX_META {
        p.push(problem(
            codes::HEADER,
            "meta",
            format!("metadata holds at most {MAX_META} bytes"),
        ));
    }
    done(p, || out)
}

fn write_headers(
    p: &mut Problems,
    meta: &[(String, String)],
    if_none_match: bool,
) -> Vec<(String, String)> {
    let mut headers = match meta_headers(meta) {
        Ok(h) => h,
        Err(e) => {
            p.extend(e);
            Vec::new()
        }
    };
    if if_none_match {
        headers.push(("if-none-match".into(), "*".into()));
    }
    headers
}

/// PutObject of `content_length` bytes, signed as `payload`, with user metadata `meta` (see
/// [`meta_headers`]). With `if_none_match`, `if-none-match: *`: the put fails, `412`, when
/// the key already exists. The host sends exactly `content_length` bytes.
#[allow(clippy::too_many_arguments)]
pub fn put_object(
    env: &Env,
    endpoint: &Endpoint,
    bucket: &str,
    key: &str,
    content_length: u64,
    payload: &Payload,
    meta: &[(String, String)],
    if_none_match: bool,
    keys: &Keys,
) -> Result<Request, Problems> {
    let mut p = Problems::new();
    check_key(&mut p, key);
    check_body(&mut p, content_length, payload);
    let mut headers = write_headers(&mut p, meta, if_none_match);
    headers.push(("content-length".into(), content_length.to_string()));
    let path = object_path(bucket, key);
    done(p, || {
        signed(
            env,
            "PUT",
            endpoint,
            &path,
            &[],
            &headers,
            payload.hash(),
            keys,
        )
    })
}

/// CreateMultipartUpload (`POST ?uploads`), with user metadata `meta` and, with
/// `if_none_match`, `if-none-match: *`. Its answer is read by
/// [`crate::parse_initiate_multipart`].
pub fn create_multipart_upload(
    env: &Env,
    endpoint: &Endpoint,
    bucket: &str,
    key: &str,
    meta: &[(String, String)],
    if_none_match: bool,
    keys: &Keys,
) -> Result<Request, Problems> {
    let mut p = Problems::new();
    check_key(&mut p, key);
    let headers = write_headers(&mut p, meta, if_none_match);
    let path = object_path(bucket, key);
    let q = vec![("uploads".to_string(), String::new())];
    done(p, || {
        signed(
            env,
            "POST",
            endpoint,
            &path,
            &q,
            &headers,
            EMPTY_SHA256,
            keys,
        )
    })
}

/// UploadPart `part_number` (1 to [`MAX_PART`]) of `upload_id`: `content_length` bytes,
/// signed as `payload`. Its answer's `etag` header (see [`crate::etag_of`]) names the part in
/// [`complete_multipart_upload`].
#[allow(clippy::too_many_arguments)]
pub fn upload_part(
    env: &Env,
    endpoint: &Endpoint,
    bucket: &str,
    key: &str,
    upload_id: &str,
    part_number: u32,
    content_length: u64,
    payload: &Payload,
    keys: &Keys,
) -> Result<Request, Problems> {
    let mut p = Problems::new();
    check_key(&mut p, key);
    check_upload_id(&mut p, upload_id);
    check_part_number(&mut p, "part_number", part_number);
    check_body(&mut p, content_length, payload);
    let path = object_path(bucket, key);
    let q = vec![
        ("partNumber".to_string(), part_number.to_string()),
        ("uploadId".to_string(), upload_id.to_string()),
    ];
    let headers = vec![("content-length".to_string(), content_length.to_string())];
    done(p, || {
        signed(
            env,
            "PUT",
            endpoint,
            &path,
            &q,
            &headers,
            payload.hash(),
            keys,
        )
    })
}

/// The body of a CompleteMultipartUpload: each `(part number, etag)` as a `<Part>`, the ETag
/// as the part's answer gave it (quotes and all), XML-escaped. The parts are not empty, their
/// numbers 1 to [`MAX_PART`] and strictly ascending, and no ETag is empty or holds a control
/// character; else `buckets.s3.part`.
pub fn complete_body(parts: &[(u32, String)]) -> Result<String, Problems> {
    let mut p = Problems::new();
    if parts.is_empty() {
        p.push(problem(
            codes::PART,
            "parts",
            "a multipart upload completes with at least one part",
        ));
    }
    let mut last = 0u32;
    for (i, (n, etag)) in parts.iter().enumerate() {
        let at = format!("parts[{i}]");
        check_part_number(&mut p, &at, *n);
        if *n <= last {
            p.push(problem(
                codes::PART,
                &at,
                "part numbers are strictly ascending",
            ));
        }
        last = last.max(*n);
        if etag.trim().is_empty() || etag.len() > MAX_KEY || etag.chars().any(char::is_control) {
            p.push(problem(
                codes::PART,
                &at,
                "a part's ETag is as its answer gave it, not empty",
            ));
        }
    }
    done(p, || {
        let mut body = String::from("<CompleteMultipartUpload>");
        for (n, etag) in parts {
            body.push_str(&format!(
                "<Part><PartNumber>{n}</PartNumber><ETag>{}</ETag></Part>",
                escape(etag)
            ));
        }
        body.push_str("</CompleteMultipartUpload>");
        body
    })
}

/// CompleteMultipartUpload (`POST ?uploadId=`) of `parts` (see [`complete_body`]): the
/// request and the body to send with it, which it is signed with. Its answer is read by
/// [`crate::parse_complete_multipart`]: an `<Error>` can come back with status 200.
pub fn complete_multipart_upload(
    env: &Env,
    endpoint: &Endpoint,
    bucket: &str,
    key: &str,
    upload_id: &str,
    parts: &[(u32, String)],
    keys: &Keys,
) -> Result<(Request, String), Problems> {
    let mut p = Problems::new();
    check_key(&mut p, key);
    check_upload_id(&mut p, upload_id);
    let body = match complete_body(parts) {
        Ok(b) => b,
        Err(e) => {
            p.extend(e);
            String::new()
        }
    };
    let path = object_path(bucket, key);
    let q = vec![("uploadId".to_string(), upload_id.to_string())];
    let headers = vec![("content-length".to_string(), body.len().to_string())];
    let payload = Payload::of(body.as_bytes());
    done(p, || {
        let r = signed(
            env,
            "POST",
            endpoint,
            &path,
            &q,
            &headers,
            payload.hash(),
            keys,
        );
        (r, body)
    })
}

/// AbortMultipartUpload (`DELETE ?uploadId=`): the provider drops the parts it holds.
pub fn abort_multipart_upload(
    env: &Env,
    endpoint: &Endpoint,
    bucket: &str,
    key: &str,
    upload_id: &str,
    keys: &Keys,
) -> Result<Request, Problems> {
    let mut p = Problems::new();
    check_key(&mut p, key);
    check_upload_id(&mut p, upload_id);
    let path = object_path(bucket, key);
    let q = vec![("uploadId".to_string(), upload_id.to_string())];
    done(p, || {
        signed(env, "DELETE", endpoint, &path, &q, &[], EMPTY_SHA256, keys)
    })
}

/// ListParts (`GET ?uploadId=`) of `upload_id`, after `part_number_marker` (0 to
/// [`MAX_PART`]) when given: the parts a resumed upload already holds. Its answer is read by
/// [`crate::parse_list_parts`].
pub fn list_parts(
    env: &Env,
    endpoint: &Endpoint,
    bucket: &str,
    key: &str,
    upload_id: &str,
    part_number_marker: Option<u32>,
    keys: &Keys,
) -> Result<Request, Problems> {
    let mut p = Problems::new();
    check_key(&mut p, key);
    check_upload_id(&mut p, upload_id);
    let mut q = vec![("uploadId".to_string(), upload_id.to_string())];
    if let Some(m) = part_number_marker {
        if m > MAX_PART {
            p.push(problem(
                codes::PART,
                "part_number_marker",
                format!("a part number marker is 0 to {MAX_PART}"),
            ));
        }
        q.push(("part-number-marker".into(), m.to_string()));
    }
    let path = object_path(bucket, key);
    done(p, || {
        signed(env, "GET", endpoint, &path, &q, &[], EMPTY_SHA256, keys)
    })
}
