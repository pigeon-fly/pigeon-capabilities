//! B2 as a destination: a bucket and prefix an export writes to, and the write key for it,
//! which only B2's native authorization answer proves is scoped to exactly them.

use pigeon_buckets_s3::Source as S3Source;
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{DESTINATION, READ_CAPABILITIES, WRITE_KEY, connection, endpoint};

/// The capabilities an export's key must hold: it finds the bucket, lists and reads what is
/// already there, and writes. Any of [`READ_CAPABILITIES`] may come with them.
pub const WRITE_CAPABILITIES: &[&str] = &["listBuckets", "listFiles", "readFiles", "writeFiles"];

/// The capability that deletes files: refused unless the export may delete.
pub const DELETE_CAPABILITY: &str = "deleteFiles";

/// Capabilities a destination key never carries: they change retention, the bucket or keys,
/// or share files. A capability B2 adds later is refused too, as unknown.
pub const REFUSED_CAPABILITIES: &[&str] = &[
    "bypassGovernance",
    "writeBucketRetentions",
    "writeFileRetentions",
    "writeFileLegalHolds",
    "writeBuckets",
    "deleteBuckets",
    "writeKeys",
    "deleteKeys",
    "listKeys",
    "shareFiles",
    "writeBucketEncryption",
    "writeBucketReplications",
    "writeBucketNotifications",
];

/// An approved Backblaze destination.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    /// The account name, such as `home-a`.
    pub name: String,
    /// Such as `us-west-004`.
    pub region: String,
    pub bucket: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
}

impl Destination {
    /// Checks the connection (`buckets.backblaze.destination`), by a source's rules.
    pub fn validate(&self) -> Result<(), Problems> {
        connection(
            &DESTINATION,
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

    /// The bucket and prefix the export writes to, as a `buckets.s3` address.
    pub fn bind(&self) -> Result<S3Source, Problems> {
        self.validate()?;
        Ok(S3Source {
            account: format!("backblaze:{}", self.name),
            endpoint: self.endpoint(),
            region: self.region.clone(),
            bucket: self.bucket.clone(),
            prefix: self.prefix.clone(),
        })
    }
}

fn refuse(why: impl Into<String>) -> Problem {
    Problem::error(WRITE_KEY, why)
}

/// A capability as a message may name it: B2's names are short camel-case words; anything
/// else is not repeated.
pub(crate) fn shown(capability: &Value) -> String {
    match capability.as_str() {
        Some(c) if (1..=64).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            c.to_string()
        }
        _ => "(a capability that is not a plain name)".to_string(),
    }
}

/// The scope a key's authorization answer must show for `dest`, each problem made by
/// `refuse`: the destination's S3 endpoint, exactly its bucket, and exactly its prefix (a
/// wider one reaches outside it, a narrower one not all of it).
pub(crate) fn scope_problems(
    dest: &Destination,
    answer: &Value,
    refuse: fn(String) -> Problem,
) -> Problems {
    let access = &answer["apiInfo"]["storageApi"];
    let allowed = &access["allowed"];
    let mut out = Problems::new();

    if access["s3ApiUrl"].as_str() != Some(dest.endpoint().as_str()) {
        out.push(refuse(
            "the key's S3 endpoint is not the destination's region".into(),
        ));
    }

    match allowed["buckets"].as_array().map(Vec::as_slice) {
        Some([only]) if only["name"].as_str() == Some(dest.bucket.as_str()) => {}
        _ => out.push(refuse(
            "the key must be restricted to exactly the destination bucket".into(),
        )),
    }

    let key_prefix = match allowed.get("namePrefix") {
        Some(Value::Null) => Some(""),
        Some(Value::String(p)) => Some(p.as_str()),
        _ => None,
    };
    match key_prefix {
        Some(p) if p == dest.prefix => {}
        Some(p) if dest.prefix.starts_with(p) => out.push(refuse(
            "the key's prefix is wider than the destination's: it could reach outside it".into(),
        )),
        Some(p) if p.starts_with(&dest.prefix) => out.push(refuse(
            "the key's prefix is narrower than the destination's: it cannot reach all of it".into(),
        )),
        Some(_) => out.push(refuse(
            "the key's prefix is outside the destination's".into(),
        )),
        None => out.push(refuse(
            "B2's answer does not say which prefix the key is restricted to".into(),
        )),
    }
    out
}

/// Checks the answer of [`crate::AUTHORIZE_URL`] for a key that writes to `dest`
/// (`buckets.backblaze.write_key`): restricted to exactly its bucket and prefix, holding every
/// one of [`WRITE_CAPABILITIES`], and nothing but them and [`READ_CAPABILITIES`] (and
/// [`DELETE_CAPABILITY`] when `allow_delete`). Each problem names what is wrong, never the key.
pub fn check_write_authorization(
    dest: &Destination,
    answer: &Value,
    allow_delete: bool,
) -> Result<(), Problems> {
    dest.validate()?;
    let mut out = scope_problems(dest, answer, refuse);
    let allowed = &answer["apiInfo"]["storageApi"]["allowed"];

    let Some(capabilities) = allowed["capabilities"].as_array() else {
        out.push(refuse("B2's answer does not list the key's capabilities"));
        return Err(out);
    };
    let holds = |c: &str| capabilities.iter().any(|v| v.as_str() == Some(c));

    let missing: Vec<&str> = WRITE_CAPABILITIES
        .iter()
        .copied()
        .filter(|c| !holds(c))
        .collect();
    if !missing.is_empty() {
        out.push(
            refuse(format!("the key lacks {}", missing.join(", "))).with("missing", json!(missing)),
        );
    }

    let mut dangerous = Vec::new();
    let mut unknown = Vec::new();
    for v in capabilities {
        match v.as_str() {
            Some(c) if WRITE_CAPABILITIES.contains(&c) || READ_CAPABILITIES.contains(&c) => {}
            Some(DELETE_CAPABILITY) if allow_delete => {}
            Some(c) if c == DELETE_CAPABILITY || REFUSED_CAPABILITIES.contains(&c) => {
                dangerous.push(c.to_string());
            }
            _ => unknown.push(shown(v)),
        }
    }
    if !dangerous.is_empty() {
        out.push(
            refuse(format!(
                "the key may also {}: an export's key must not",
                dangerous.join(", ")
            ))
            .with("refused", json!(dangerous)),
        );
    }
    if !unknown.is_empty() {
        out.push(
            refuse(format!(
                "the key holds capabilities this check does not know, so refuses: {}",
                unknown.join(", ")
            ))
            .with("unknown", json!(unknown)),
        );
    }

    if out.is_empty() { Ok(()) } else { Err(out) }
}
