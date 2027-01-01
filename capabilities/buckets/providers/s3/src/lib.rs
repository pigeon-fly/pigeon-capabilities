//! `buckets.s3`: S3-compatible object storage, sans I/O (design.md, "Domains and roles"). Builds
//! signed requests a host sends as they are, and reads the answers. Path-style addressing only.
//! The signing time comes from [`pigeon_kit::Env`].
//!
//! - [`sign`] (AWS Signature Version 4), [`canonical_request`], [`Payload`] (what a body is
//!   signed as), [`presign_get`], [`uri_encode`], [`object_path`], [`amz_date`].
//! - [`Request`] builders: [`list_buckets`], [`list_objects`], [`list_versions`],
//!   [`head_object`], [`get_object`]; writes: [`put_object`], [`create_multipart_upload`],
//!   [`upload_part`], [`complete_multipart_upload`] (with its body, [`complete_body`]),
//!   [`abort_multipart_upload`], [`list_parts`], with [`meta_headers`].
//! - Readers: [`parse_list_buckets`], [`parse_list_objects`], [`versions_empty`],
//!   [`parse_head_object`] (with its own HTTP-date reader), [`parse_error`];
//!   [`parse_initiate_multipart`], [`parse_complete_multipart`] (an `<Error>` with status 200
//!   is an error), [`parse_list_parts`], [`etag_of`].
//! - [`Source`]: a run's bucket and prefix; [`narrow`] and [`probe_in_scope`].
//! - Throttles ([`throttle`], 0.1.4): [`answer_problem`] makes an answer that asks for fewer
//!   requests (`503 SlowDown`, `429`, …) a `buckets.s3.slow_down` problem carrying its
//!   `Retry-After`, any other a `buckets.s3.answer` one; [`throttled`] tells them apart, and
//!   [`throttle_wait`] is the patient wait before a throttled try is asked again.
//! - Object Lock retention ([`retention`], 0.1.5): [`put_object_retention`] (GOVERNANCE only,
//!   with its `Content-MD5`; never a governance bypass) and [`get_object_retention`], read by
//!   [`parse_object_retention`] and [`parse_put_retention`] (through [`answer_problem`]);
//!   [`parse_head_lock`] (a HEAD's lock headers and `x-amz-meta-*`); [`never_shortens`], the
//!   rule that a lock is only kept or lengthened.
#![forbid(unsafe_code)]

pub mod codes;
pub mod request;
pub mod retention;
pub mod sign;
pub mod source;
pub mod throttle;
pub mod xml;

pub use request::{
    MAX_KEY, MAX_META, MAX_PART, MAX_PUT, Request, abort_multipart_upload, complete_body,
    complete_multipart_upload, create_multipart_upload, get_object, head_object, list_buckets,
    list_objects, list_objects_query, list_parts, list_versions, meta_headers, put_object, signed,
    upload_part, versions_query,
};
pub use retention::{
    Decision, HeadLock, MAX_RETAIN_UNTIL_MS, Mode, NO_RETENTION_CODE, NO_RETENTION_CODE_B2,
    Retention, content_md5, get_object_retention, md5, never_shortens, parse_head_lock,
    parse_lock_date, parse_object_retention, parse_put_retention, put_object_retention,
    retention_body,
};
pub use sign::{
    EMPTY_SHA256, Endpoint, PRESIGN_MAX_S, Payload, UNSIGNED_PAYLOAD, amz_date, canonical_request,
    object_path, presign_get, presign_url, query_string, sha256_hex, sign, uri_encode,
};
pub use source::{MAX_PREFIX, Source, narrow, probe_in_scope, valid_prefix};
pub use throttle::{
    RETRY_AFTER_MAX_MS, THROTTLE_BASE_MS, THROTTLE_CAP_MS, THROTTLE_CODES, THROTTLE_HINT_MAX_MS,
    THROTTLE_MIN_MS, answer_problem, is_throttle, retry_after_ms, throttle_or_answer,
    throttle_wait, throttled,
};
pub use xml::{
    Part, Parts, decode_numeric_refs, escape, etag_of, parse_complete_multipart, parse_error,
    parse_head_object, parse_http_date, parse_initiate_multipart, parse_list_buckets,
    parse_list_objects, parse_list_parts, rfc3339_millis, unescape, versions_empty,
};

use pigeon_buckets::Keys;
use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Checks an endpoint: `https://` with no trailing `/`, and a region (`buckets.s3.endpoint`).
pub fn check_endpoint(e: &Endpoint) -> Result<(), Problems> {
    if e.base.starts_with("https://")
        && !e.base.ends_with('/')
        && e.host().len() > 1
        && !e.region.is_empty()
    {
        Ok(())
    } else {
        Err(Problems::one(
            Problem::error(
                codes::ENDPOINT,
                "an endpoint is https:// with no trailing `/`, and has a region",
            )
            .at_path("endpoint"),
        ))
    }
}

/// What `buckets.s3` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "buckets.s3",
        "S3-compatible requests: SigV4 signing, presigned links, request plans and XML answers.",
        pigeon_kit::version!(),
    )
    .depends("buckets", "^0.1")
    .tool(
        tool("request")
            .read()
            .describe(
                "A signed request to send: list buckets, list objects or versions, head, get; \
                 put, and a multipart upload's create, part, complete (with its body), abort \
                 and part list; a file's retention, set (GOVERNANCE, with its body) or read.",
            )
            .input(json!({
                "type": "object",
                "required": ["endpoint", "call", "keys"],
                "properties": {
                    "endpoint": { "type": "object" },
                    "call": { "type": "object" },
                    "keys": { "type": "object" }
                }
            })),
    )
    .tool(
        tool("presign")
            .read()
            .describe("A presigned GET link, valid for 1 to 3600 seconds.")
            .input(json!({
                "type": "object",
                "required": ["endpoint", "bucket", "key", "keys", "expires_s"],
                "properties": {
                    "endpoint": { "type": "object" },
                    "bucket": { "type": "string" },
                    "key": { "type": "string" },
                    "keys": { "type": "object" },
                    "expires_s": { "type": "integer" }
                }
            })),
    )
    .tool(
        tool("parse")
            .read()
            .describe(
                "Reads a provider's answer: a listing, a version list, HEAD headers (with their \
                 lock and metadata), an error, a started or completed multipart upload, a part \
                 list, an ETag header, or a retention read or set.",
            )
            .input(json!({
                "type": "object",
                "required": ["answer"],
                "properties": { "answer": { "type": "object" } }
            })),
    )
    .tool(
        tool("retention")
            .read()
            .describe(
                "Whether a file's retention is kept or set to hold until a wanted time: a lock \
                 is never shortened or weakened.",
            )
            .input(json!({
                "type": "object",
                "required": ["retain_until_ms"],
                "properties": {
                    "current": { "type": ["object", "null"] },
                    "retain_until_ms": { "type": "integer" }
                }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        let spec = code(c.clone()).summary(*summary);
        d = d.problem(if *c == codes::SLOW_DOWN {
            spec.retry()
        } else {
            spec
        });
    }
    d
}

/// `buckets.s3`'s tools.
pub struct S3;

/// A call to sign.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Call {
    ListBuckets,
    ListObjects {
        bucket: String,
        #[serde(default)]
        prefix: Option<String>,
        #[serde(default)]
        delimiter: Option<String>,
        #[serde(default = "thousand")]
        max_keys: u32,
        #[serde(default)]
        token: Option<String>,
    },
    ListVersions {
        bucket: String,
    },
    Head {
        bucket: String,
        key: String,
    },
    Get {
        bucket: String,
        key: String,
        #[serde(default)]
        offset: Option<u64>,
        #[serde(default)]
        len: Option<u64>,
    },
    Put {
        bucket: String,
        key: String,
        content_length: u64,
        payload: Payload,
        #[serde(default)]
        meta: BTreeMap<String, String>,
        #[serde(default)]
        if_none_match: bool,
    },
    CreateMultipart {
        bucket: String,
        key: String,
        #[serde(default)]
        meta: BTreeMap<String, String>,
        #[serde(default)]
        if_none_match: bool,
    },
    UploadPart {
        bucket: String,
        key: String,
        upload_id: String,
        part_number: u32,
        content_length: u64,
        payload: Payload,
    },
    CompleteMultipart {
        bucket: String,
        key: String,
        upload_id: String,
        parts: Vec<PartArg>,
    },
    AbortMultipart {
        bucket: String,
        key: String,
        upload_id: String,
    },
    ListParts {
        bucket: String,
        key: String,
        upload_id: String,
        #[serde(default)]
        part_number_marker: Option<u32>,
    },
    PutRetention {
        bucket: String,
        key: String,
        #[serde(default)]
        version_id: Option<String>,
        retain_until_ms: i64,
    },
    GetRetention {
        bucket: String,
        key: String,
        #[serde(default)]
        version_id: Option<String>,
    },
}

/// A part to complete an upload with.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PartArg {
    number: u32,
    etag: String,
}

fn pairs(meta: BTreeMap<String, String>) -> Vec<(String, String)> {
    meta.into_iter().collect()
}

fn thousand() -> u32 {
    1000
}

/// An answer to read.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Answer {
    Buckets {
        xml: String,
    },
    Objects {
        xml: String,
    },
    Versions {
        xml: String,
    },
    Head {
        key: String,
        content_length: String,
        etag: String,
        last_modified: String,
        /// All the answer's headers (0.1.5): read for its lock and `x-amz-meta-*`.
        #[serde(default)]
        headers: Option<Vec<(String, String)>>,
    },
    Error {
        status: u16,
        xml: String,
    },
    Initiate {
        xml: String,
    },
    Complete {
        xml: String,
    },
    Parts {
        xml: String,
    },
    Etag {
        headers: Vec<(String, String)>,
    },
    Retention {
        #[serde(default = "ok")]
        status: u16,
        #[serde(default)]
        xml: String,
        #[serde(default)]
        retry_after: Option<String>,
    },
    RetentionSet {
        #[serde(default = "ok")]
        status: u16,
        #[serde(default)]
        xml: String,
        #[serde(default)]
        retry_after: Option<String>,
    },
}

fn ok() -> u16 {
    200
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RetentionArgs {
    #[serde(default)]
    current: Option<Retention>,
    retain_until_ms: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestArgs {
    endpoint: Endpoint,
    call: Call,
    keys: Keys,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PresignArgs {
    endpoint: Endpoint,
    bucket: String,
    key: String,
    keys: Keys,
    expires_s: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParseArgs {
    answer: Answer,
}

impl Pure for S3 {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "request" => {
                let a: RequestArgs = args(input)?;
                check_endpoint(&a.endpoint)?;
                let (e, k) = (&a.endpoint, &a.keys);
                let r = match a.call {
                    Call::ListBuckets => list_buckets(env, e, k),
                    Call::ListObjects {
                        bucket,
                        prefix,
                        delimiter,
                        max_keys,
                        token,
                    } => list_objects(
                        env,
                        e,
                        &bucket,
                        prefix.as_deref(),
                        delimiter.as_deref(),
                        max_keys,
                        token.as_deref(),
                        k,
                    ),
                    Call::ListVersions { bucket } => list_versions(env, e, &bucket, k),
                    Call::Head { bucket, key } => head_object(env, e, &bucket, &key, k),
                    Call::Get {
                        bucket,
                        key,
                        offset,
                        len,
                    } => get_object(
                        env,
                        e,
                        &bucket,
                        &key,
                        len.map(|l| (offset.unwrap_or(0), l)),
                        k,
                    ),
                    Call::Put {
                        bucket,
                        key,
                        content_length,
                        payload,
                        meta,
                        if_none_match,
                    } => put_object(
                        env,
                        e,
                        &bucket,
                        &key,
                        content_length,
                        &payload,
                        &pairs(meta),
                        if_none_match,
                        k,
                    )?,
                    Call::CreateMultipart {
                        bucket,
                        key,
                        meta,
                        if_none_match,
                    } => create_multipart_upload(
                        env,
                        e,
                        &bucket,
                        &key,
                        &pairs(meta),
                        if_none_match,
                        k,
                    )?,
                    Call::UploadPart {
                        bucket,
                        key,
                        upload_id,
                        part_number,
                        content_length,
                        payload,
                    } => upload_part(
                        env,
                        e,
                        &bucket,
                        &key,
                        &upload_id,
                        part_number,
                        content_length,
                        &payload,
                        k,
                    )?,
                    Call::CompleteMultipart {
                        bucket,
                        key,
                        upload_id,
                        parts,
                    } => {
                        let parts: Vec<(u32, String)> =
                            parts.into_iter().map(|p| (p.number, p.etag)).collect();
                        let (r, body) = complete_multipart_upload(
                            env, e, &bucket, &key, &upload_id, &parts, k,
                        )?;
                        return output(&json!({
                            "method": r.method,
                            "url": r.url,
                            "headers": r.headers,
                            "body": body,
                        }));
                    }
                    Call::AbortMultipart {
                        bucket,
                        key,
                        upload_id,
                    } => abort_multipart_upload(env, e, &bucket, &key, &upload_id, k)?,
                    Call::ListParts {
                        bucket,
                        key,
                        upload_id,
                        part_number_marker,
                    } => list_parts(env, e, &bucket, &key, &upload_id, part_number_marker, k)?,
                    Call::PutRetention {
                        bucket,
                        key,
                        version_id,
                        retain_until_ms,
                    } => {
                        let (r, body) = put_object_retention(
                            env,
                            e,
                            &bucket,
                            &key,
                            version_id.as_deref(),
                            retain_until_ms,
                            k,
                        )?;
                        return output(&json!({
                            "method": r.method,
                            "url": r.url,
                            "headers": r.headers,
                            "body": body,
                        }));
                    }
                    Call::GetRetention {
                        bucket,
                        key,
                        version_id,
                    } => get_object_retention(env, e, &bucket, &key, version_id.as_deref(), k)?,
                };
                output(&r)
            }
            "presign" => {
                let a: PresignArgs = args(input)?;
                check_endpoint(&a.endpoint)?;
                let path = object_path(&a.bucket, &a.key);
                let url = presign_get(env, &a.endpoint, &path, &a.keys, a.expires_s)?;
                output(&json!({ "url": url }))
            }
            "parse" => {
                let a: ParseArgs = args(input)?;
                match a.answer {
                    Answer::Buckets { xml } => {
                        output(&json!({ "buckets": parse_list_buckets(&xml)? }))
                    }
                    Answer::Objects { xml } => output(&parse_list_objects(&xml)?),
                    Answer::Versions { xml } => output(&json!({ "empty": versions_empty(&xml)? })),
                    Answer::Head {
                        key,
                        content_length,
                        etag,
                        last_modified,
                        headers,
                    } => {
                        let object =
                            parse_head_object(&key, &content_length, &etag, &last_modified)?;
                        let mut v = serde_json::to_value(&object).map_err(|_| {
                            Problems::one(Problem::error(codes::ANSWER, "unreadable metadata"))
                        })?;
                        if let (Some(h), Some(map)) = (headers, v.as_object_mut()) {
                            if let Value::Object(lock) = json!(parse_head_lock(&h)) {
                                map.extend(lock);
                            }
                        }
                        output(&v)
                    }
                    Answer::Error { status, xml } => {
                        output(&json!({ "text": parse_error(status, &xml) }))
                    }
                    Answer::Initiate { xml } => {
                        output(&json!({ "upload_id": parse_initiate_multipart(&xml)? }))
                    }
                    Answer::Complete { xml } => {
                        output(&json!({ "etag": parse_complete_multipart(&xml)? }))
                    }
                    Answer::Parts { xml } => output(&parse_list_parts(&xml)?),
                    Answer::Etag { headers } => output(&json!({ "etag": etag_of(&headers)? })),
                    Answer::Retention {
                        status,
                        xml,
                        retry_after,
                    } => {
                        let r = parse_object_retention(
                            status,
                            &xml,
                            retry_after.as_deref(),
                            env.now_ms,
                        )?;
                        output(&match r {
                            Some(r) => json!({ "locked": true, "retention": r }),
                            None => json!({ "locked": false }),
                        })
                    }
                    Answer::RetentionSet {
                        status,
                        xml,
                        retry_after,
                    } => {
                        parse_put_retention(status, &xml, retry_after.as_deref(), env.now_ms)?;
                        output(&json!({ "ok": true }))
                    }
                }
            }
            "retention" => {
                let a: RetentionArgs = args(input)?;
                output(&never_shortens(
                    a.current.as_ref(),
                    a.retain_until_ms,
                    env.now_ms,
                )?)
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&super::declaration());
        assert!(problems.is_empty(), "{problems}");
    }
}
