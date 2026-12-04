//! `buckets.backblaze`: Backblaze B2 as a source (mapping.md, `ingest/backblaze.rs`). A
//! connection names a bucket and prefix in a region; its key must be read-only and scoped to
//! exactly them, which only B2's native authorization answer proves (an S3 listing proves
//! access, not that the key cannot write). Ported from the platform's `ingest/backblaze.rs`
//! and `core/s3.rs` (`backblaze_read_scope`).
#![forbid(unsafe_code)]

use pigeon_buckets_s3::{Source as S3Source, narrow, valid_prefix};
use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::problem::Code;
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A connection that is not well formed.
pub const SOURCE: Code = Code::new("buckets.backblaze.source");
/// A key that is not read-only for exactly the approved bucket and prefix.
pub const KEY: Code = Code::new("buckets.backblaze.key");

/// B2's native authorization call. The host sends it with `Authorization: Basic` over the
/// key id and secret, follows no redirect, and passes [`check_authorization`] the JSON; the
/// session token in it is never kept.
pub const AUTHORIZE_URL: &str = "https://api.backblazeb2.com/b2api/v4/b2_authorize_account";

/// The capabilities a read-only key may carry.
pub const READ_CAPABILITIES: &[&str] = &[
    "listFiles",
    "readFiles",
    "listBuckets",
    "readBuckets",
    "readBucketEncryption",
    "readBucketRetentions",
    "readFileLegalHolds",
    "readFileRetentions",
];

/// An approved Backblaze source.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// The account name, such as `home-a`.
    pub name: String,
    /// Such as `us-west-004`.
    pub region: String,
    pub bucket: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
}

fn label(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.len())
        && !value.starts_with('-')
        && !value.ends_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn bad(why: &str) -> Problems {
    Problems::one(Problem::error(SOURCE, why))
}

impl Source {
    /// Checks the connection (`buckets.backblaze.source`).
    pub fn validate(&self) -> Result<(), Problems> {
        if !label(&self.name, 1, 32) {
            return Err(bad(
                "the name must be a lowercase label of at most 32 characters",
            ));
        }
        let r = &self.region;
        if !label(r, 5, 32)
            || !r.rsplit_once('-').is_some_and(|(_, suffix)| {
                suffix.len() == 3 && suffix.bytes().all(|b| b.is_ascii_digit())
            })
            || !r.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        {
            return Err(bad("the region must be an S3 region such as us-west-004"));
        }
        if !(6..=63).contains(&self.bucket.len())
            || !self
                .bucket
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || self.bucket.starts_with('-')
            || self.bucket.ends_with('-')
        {
            return Err(bad("the connection must name a valid B2 bucket"));
        }
        if !valid_prefix(&self.prefix) {
            return Err(bad(
                "the prefix holds control characters or is over 1024 bytes",
            ));
        }
        Ok(())
    }

    /// Its S3 endpoint.
    pub fn endpoint(&self) -> String {
        format!("https://s3.{}.backblazeb2.com", self.region)
    }

    /// The run's source, narrowed to `narrowed` within the approved prefix.
    pub fn bind(&self, narrowed: Option<&str>) -> Result<S3Source, Problems> {
        self.validate()?;
        let prefix = narrow(&self.prefix, narrowed)?;
        Ok(S3Source {
            account: format!("backblaze:{}", self.name),
            endpoint: self.endpoint(),
            region: self.region.clone(),
            bucket: self.bucket.clone(),
            prefix: prefix.to_string(),
        })
    }
}

/// Whether B2's `apiInfo.storageApi` says the key reads exactly `bucket` under `prefix` at
/// `endpoint` and can do nothing else.
pub fn read_scope(access: &Value, endpoint: &str, bucket: &str, prefix: &str) -> bool {
    if access["s3ApiUrl"].as_str() != Some(endpoint) {
        return false;
    }
    let allowed = &access["allowed"];
    let Some(buckets) = allowed["buckets"].as_array() else {
        return false;
    };
    let [only_bucket] = buckets.as_slice() else {
        return false;
    };
    if only_bucket["name"].as_str() != Some(bucket) {
        return false;
    }
    let prefix_matches = match allowed.get("namePrefix") {
        Some(value) if value.is_null() => prefix.is_empty(),
        Some(value) => value.as_str() == Some(prefix),
        None => false,
    };
    let Some(capabilities) = allowed["capabilities"].as_array() else {
        return false;
    };
    prefix_matches
        && ["listFiles", "readFiles"]
            .iter()
            .all(|c| capabilities.iter().any(|v| v.as_str() == Some(c)))
        && capabilities
            .iter()
            .all(|v| v.as_str().is_some_and(|c| READ_CAPABILITIES.contains(&c)))
}

/// Checks the answer of [`AUTHORIZE_URL`] for `source` (`buckets.backblaze.key`).
pub fn check_authorization(source: &Source, answer: &Value) -> Result<(), Problems> {
    source.validate()?;
    if read_scope(
        &answer["apiInfo"]["storageApi"],
        &source.endpoint(),
        &source.bucket,
        &source.prefix,
    ) {
        Ok(())
    } else {
        Err(Problems::one(Problem::error(
            KEY,
            "use a Backblaze read-only application key for exactly the approved bucket and prefix",
        )))
    }
}

/// What `buckets.backblaze` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    Declaration::new(
        "buckets.backblaze",
        "Backblaze B2 as a source: connections, their read-only keys, and the run's source.",
        pigeon_kit::version!(),
    )
    .depends("buckets.s3", "^0.1")
    .tool(
        tool("bind")
            .read()
            .describe("Checks a connection and answers the run's source, its prefix narrowed.")
            .input(json!({
                "type": "object",
                "required": ["source"],
                "properties": { "source": { "type": "object" }, "prefix": { "type": "string" } }
            })),
    )
    .tool(
        tool("check_key")
            .read()
            .describe(
                "Whether B2's authorization answer proves a read-only key for the connection.",
            )
            .input(json!({
                "type": "object",
                "required": ["source", "answer"],
                "properties": { "source": { "type": "object" }, "answer": { "type": "object" } }
            })),
    )
    .placement(Placement::Inline)
    .problem(code(SOURCE).summary("A Backblaze connection that is not well formed."))
    .problem(code(KEY).summary("A Backblaze key that is not read-only for exactly the source."))
}

/// `buckets.backblaze`'s tools.
pub struct Backblaze;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BindArgs {
    source: Source,
    #[serde(default)]
    prefix: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckArgs {
    source: Source,
    answer: Value,
}

impl Pure for Backblaze {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "bind" => {
                let a: BindArgs = args(input)?;
                output(&a.source.bind(a.prefix.as_deref())?)
            }
            "check_key" => {
                let a: CheckArgs = args(input)?;
                check_authorization(&a.source, &a.answer)?;
                output(&json!({ "ok": true }))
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
