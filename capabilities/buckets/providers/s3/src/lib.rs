//! `buckets.s3`: S3-compatible object storage, sans I/O (design.md, "Domains and roles";
//! mapping.md, `data.read.*`). Builds signed requests a host sends as they are, and reads the
//! answers. Path-style addressing only. Ported from the platform's `core/s3.rs` and
//! `cloud/s3api.rs`; the signing time comes from [`pigeon_kit::Env`].
//!
//! - [`sign`] (AWS Signature Version 4), [`presign_get`], [`uri_encode`], [`object_path`],
//!   [`amz_date`].
//! - [`Request`] builders: [`list_buckets`], [`list_objects`], [`list_versions`],
//!   [`head_object`], [`get_object`].
//! - Readers: [`parse_list_buckets`], [`parse_list_objects`], [`versions_empty`],
//!   [`parse_head_object`] (with its own HTTP-date reader), [`parse_error`].
//! - [`Source`]: a run's bucket and prefix; [`narrow`] and [`probe_in_scope`].
#![forbid(unsafe_code)]

pub mod codes;
pub mod request;
pub mod sign;
pub mod source;
pub mod xml;

pub use request::{
    Request, get_object, head_object, list_buckets, list_objects, list_objects_query,
    list_versions, signed, versions_query,
};
pub use sign::{
    EMPTY_SHA256, Endpoint, PRESIGN_MAX_S, UNSIGNED_PAYLOAD, amz_date, object_path, presign_get,
    presign_url, query_string, sign, uri_encode,
};
pub use source::{MAX_PREFIX, Source, narrow, probe_in_scope, valid_prefix};
pub use xml::{
    decode_numeric_refs, parse_error, parse_head_object, parse_http_date, parse_list_buckets,
    parse_list_objects, rfc3339_millis, unescape, versions_empty,
};

use pigeon_buckets::Keys;
use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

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
                "A signed request to send: list buckets, list objects or versions, head, get.",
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
                "Reads a provider's answer: a listing, a version list, HEAD headers or an error.",
            )
            .input(json!({
                "type": "object",
                "required": ["answer"],
                "properties": { "answer": { "type": "object" } }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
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
    },
    Error {
        status: u16,
        xml: String,
    },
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
                    } => output(&parse_head_object(
                        &key,
                        &content_length,
                        &etag,
                        &last_modified,
                    )?),
                    Answer::Error { status, xml } => {
                        output(&json!({ "text": parse_error(status, &xml) }))
                    }
                }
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
