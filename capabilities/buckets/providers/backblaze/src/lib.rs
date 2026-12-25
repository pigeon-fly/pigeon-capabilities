//! `buckets.backblaze`: Backblaze B2 as a source and a destination. A connection names a
//! bucket and prefix in a region; its key must be scoped to exactly them (read-only for a
//! source, writing without deleting for a destination unless allowed), which only B2's native
//! authorization answer proves (an S3 listing proves access, not what else the key can do).
//! A destination may also have a lock key (0.1.2), which only sets and reads its files'
//! retention: see [`check_lock_authorization`].
#![forbid(unsafe_code)]

mod destination;
mod lock;
mod lock_key;

pub use destination::{
    DELETE_CAPABILITY, Destination, REFUSED_CAPABILITIES, WRITE_CAPABILITIES,
    check_write_authorization,
};
pub use lock::{LIST_BUCKETS_PATH, Lock, Request, Retention, list_buckets, parse_lock};
pub use lock_key::{
    LOCK_CAPABILITIES, LOCK_DAYS, LOCK_REFUSED_CAPABILITIES, check_default_retention,
    check_lock_authorization, parse_file_retention,
};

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
/// A destination that is not well formed.
pub const DESTINATION: Code = Code::new("buckets.backblaze.destination");
/// A key that does not write to exactly the approved destination, or may do more.
pub const WRITE_KEY: Code = Code::new("buckets.backblaze.write_key");
/// A key that does not set retention in exactly the approved destination, or may do more
/// (0.1.2).
pub const LOCK_KEY: Code = Code::new("buckets.backblaze.lock_key");
/// An authorization or bucket answer that says nothing usable of a bucket's Object Lock.
pub const LOCK: Code = Code::new("buckets.backblaze.lock");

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

fn bad(code: &Code, why: &str) -> Problems {
    Problems::one(Problem::error(code.clone(), why))
}

/// Whether `bucket` is a B2 bucket name.
fn valid_bucket(bucket: &str) -> bool {
    (6..=63).contains(&bucket.len())
        && bucket
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !bucket.starts_with('-')
        && !bucket.ends_with('-')
}

/// The rules a source and a destination share, their problems under `code`.
fn connection(
    code: &Code,
    name: &str,
    region: &str,
    bucket: &str,
    prefix: &str,
) -> Result<(), Problems> {
    if !label(name, 1, 32) {
        return Err(bad(
            code,
            "the name must be a lowercase label of at most 32 characters",
        ));
    }
    if !label(region, 5, 32)
        || !region.rsplit_once('-').is_some_and(|(_, suffix)| {
            suffix.len() == 3 && suffix.bytes().all(|b| b.is_ascii_digit())
        })
        || !region
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_lowercase)
    {
        return Err(bad(
            code,
            "the region must be an S3 region such as us-west-004",
        ));
    }
    if !valid_bucket(bucket) {
        return Err(bad(code, "the connection must name a valid B2 bucket"));
    }
    if !valid_prefix(prefix) {
        return Err(bad(
            code,
            "the prefix holds control characters or is over 1024 bytes",
        ));
    }
    Ok(())
}

/// B2's S3 endpoint in `region`.
fn endpoint(region: &str) -> String {
    format!("https://s3.{region}.backblazeb2.com")
}

impl Source {
    /// Checks the connection (`buckets.backblaze.source`).
    pub fn validate(&self) -> Result<(), Problems> {
        connection(
            &SOURCE,
            &self.name,
            &self.region,
            &self.bucket,
            &self.prefix,
        )
    }

    /// Its S3 endpoint.
    pub fn endpoint(&self) -> String {
        endpoint(&self.region)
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
        "Backblaze B2 as a source and a destination: connections, their scoped keys, and the \
         run's buckets.",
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
    .tool(
        tool("bind_destination")
            .read()
            .describe("Checks a destination and answers the bucket and prefix an export writes to.")
            .input(json!({
                "type": "object",
                "required": ["destination"],
                "properties": { "destination": { "type": "object" } }
            })),
    )
    .tool(
        tool("check_write_key")
            .read()
            .describe(
                "Whether B2's authorization answer proves a key that writes to exactly the \
                 destination and can do nothing more (deleting only when allowed).",
            )
            .input(json!({
                "type": "object",
                "required": ["destination", "answer"],
                "properties": {
                    "destination": { "type": "object" },
                    "answer": { "type": "object" },
                    "allow_delete": { "type": "boolean" }
                }
            })),
    )
    .tool(
        tool("lock_request")
            .read()
            .describe(
                "The b2_list_buckets request for one bucket, from B2's authorization answer; \
                 the host adds the session token.",
            )
            .input(json!({
                "type": "object",
                "required": ["answer", "bucket"],
                "properties": { "answer": { "type": "object" }, "bucket": { "type": "string" } }
            })),
    )
    .tool(
        tool("lock")
            .read()
            .describe("A bucket's Object Lock and default retention from b2_list_buckets' answer.")
            .input(json!({
                "type": "object",
                "required": ["answer", "bucket"],
                "properties": { "answer": { "type": "object" }, "bucket": { "type": "string" } }
            })),
    )
    .tool(
        tool("check_lock_key")
            .read()
            .describe(
                "Whether B2's authorization answer proves a lock key: one that reads and sets \
                 file retention in exactly the destination, and cannot bypass governance, \
                 write or delete files, or change the bucket or keys.",
            )
            .input(json!({
                "type": "object",
                "required": ["destination", "answer"],
                "properties": {
                    "destination": { "type": "object" },
                    "answer": { "type": "object" }
                }
            })),
    )
    .tool(
        tool("default_retention")
            .read()
            .describe(
                "Whether b2_list_buckets' answer shows a bucket whose default retention is at \
                 least `min_days` (90 unless given).",
            )
            .input(json!({
                "type": "object",
                "required": ["answer", "bucket"],
                "properties": {
                    "answer": { "type": "object" },
                    "bucket": { "type": "string" },
                    "min_days": { "type": "integer" }
                }
            })),
    )
    .tool(
        tool("file_retention")
            .read()
            .describe("A file's retention from B2's native answer for it (b2_get_file_info).")
            .input(json!({
                "type": "object",
                "required": ["file"],
                "properties": { "file": { "type": "object" } }
            })),
    )
    .placement(Placement::Inline)
    .problem(code(SOURCE).summary("A Backblaze connection that is not well formed."))
    .problem(code(KEY).summary("A Backblaze key that is not read-only for exactly the source."))
    .problem(code(DESTINATION).summary("A Backblaze destination that is not well formed."))
    .problem(
        code(WRITE_KEY).summary(
            "A Backblaze key that does not write to exactly the destination, or may do more.",
        ),
    )
    .problem(code(LOCK_KEY).summary(
        "A Backblaze key that does not set retention in exactly the destination, or may do more.",
    ))
    .problem(
        code(LOCK)
            .summary("A Backblaze answer that says nothing usable of a bucket's Object Lock."),
    )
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BindDestinationArgs {
    destination: Destination,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckWriteArgs {
    destination: Destination,
    answer: Value,
    #[serde(default)]
    allow_delete: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LockArgs {
    answer: Value,
    bucket: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckLockArgs {
    destination: Destination,
    answer: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DefaultRetentionArgs {
    answer: Value,
    bucket: String,
    #[serde(default = "lock_days")]
    min_days: u32,
}

fn lock_days() -> u32 {
    LOCK_DAYS
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRetentionArgs {
    file: Value,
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
            "bind_destination" => {
                let a: BindDestinationArgs = args(input)?;
                output(&a.destination.bind()?)
            }
            "check_write_key" => {
                let a: CheckWriteArgs = args(input)?;
                check_write_authorization(&a.destination, &a.answer, a.allow_delete)?;
                output(&json!({ "ok": true }))
            }
            "lock_request" => {
                let a: LockArgs = args(input)?;
                output(&list_buckets(&a.answer, &a.bucket)?)
            }
            "lock" => {
                let a: LockArgs = args(input)?;
                output(&parse_lock(&a.answer, &a.bucket)?)
            }
            "check_lock_key" => {
                let a: CheckLockArgs = args(input)?;
                check_lock_authorization(&a.destination, &a.answer)?;
                output(&json!({ "ok": true }))
            }
            "default_retention" => {
                let a: DefaultRetentionArgs = args(input)?;
                let lock = parse_lock(&a.answer, &a.bucket)?;
                check_default_retention(&lock, a.min_days)?;
                output(&json!({ "ok": true, "lock": lock }))
            }
            "file_retention" => {
                let a: FileRetentionArgs = args(input)?;
                output(&match parse_file_retention(&a.file)? {
                    Some(r) => json!({ "locked": true, "retention": r }),
                    None => json!({ "locked": false }),
                })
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
