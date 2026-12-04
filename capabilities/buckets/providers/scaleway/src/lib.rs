//! `buckets.scaleway`: Scaleway Object Storage as a source (mapping.md,
//! `ingest/scaleway_source.rs`, `cloud/s3api.rs`). A connection names a project, a region, a
//! bucket and a prefix; the space reads it read-only through an account of its own. Running a
//! job on a Scaleway Instance is `cloud`'s, not this crate's.
#![forbid(unsafe_code)]

use pigeon_buckets::{Account, Mode};
use pigeon_buckets_s3::{Source as S3Source, narrow, valid_prefix};
use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::problem::Code;
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A connection that is not well formed.
pub const SOURCE: Code = Code::new("buckets.scaleway.source");

/// The regions a connection may name.
pub const REGIONS: [&str; 3] = ["fr-par", "nl-ams", "pl-waw"];

/// An approved Scaleway source.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// The project's UUID.
    pub project: String,
    pub region: String,
    pub bucket: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
}

/// Whether `s` is a lowercase UUID, as Scaleway writes project ids.
pub fn valid_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && parts.iter().zip([8, 4, 4, 4, 12]).all(|(p, n)| {
            p.len() == n
                && p.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

/// Whether `name` is a bucket name a source may use: 3 to 63 of `a-z0-9.-`.
pub fn valid_bucket(name: &str) -> bool {
    (3..=63).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.')
}

/// A space id as a short label: itself when it is plain and at most 24 characters, else the
/// first 24 hex digits of its SHA-256.
pub fn slug(space: &str) -> String {
    let normalized: String = space
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if normalized == space && normalized.len() <= 24 {
        return normalized;
    }
    hex::encode(Sha256::digest(space.as_bytes()))[..24].to_string()
}

/// The name of the secret holding `space`'s source key.
pub fn source_slot(space: &str) -> String {
    format!(
        "INGEST_SCALEWAY_SOURCE_{}",
        slug(space).to_ascii_uppercase().replace('-', "_")
    )
}

impl Source {
    /// Checks the connection (`buckets.scaleway.source`).
    pub fn validate(&self) -> Result<(), Problems> {
        let bad = |why: &str| Problems::one(Problem::error(SOURCE, why));
        if !valid_uuid(&self.project) {
            return Err(bad("a Scaleway source needs a valid project UUID"));
        }
        if !REGIONS.contains(&self.region.as_str()) {
            return Err(bad("the region must be fr-par, nl-ams or pl-waw"));
        }
        if !valid_bucket(&self.bucket) || !valid_prefix(&self.prefix) {
            return Err(bad("a Scaleway source needs a valid bucket and prefix"));
        }
        Ok(())
    }

    /// The read-only account `space` reads it through, limited to its bucket.
    pub fn account(&self, space: &str) -> Account {
        let mut account = Account::scaleway(&format!("data-{}", slug(space)), &self.region);
        account.mode = Mode::ReadOnly;
        account.buckets = vec![self.bucket.clone()];
        account
    }

    /// The run's source for `space`, narrowed to `narrowed` within the approved prefix.
    pub fn bind(&self, space: &str, narrowed: Option<&str>) -> Result<S3Source, Problems> {
        self.validate()?;
        let prefix = narrow(&self.prefix, narrowed)?;
        let account = self.account(space);
        Ok(S3Source {
            account: account.id(),
            endpoint: account.endpoint,
            region: account.region,
            bucket: self.bucket.clone(),
            prefix: prefix.into(),
        })
    }
}

/// What `buckets.scaleway` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    Declaration::new(
        "buckets.scaleway",
        "Scaleway Object Storage as a source: connections, regions and the run's source.",
        pigeon_kit::version!(),
    )
    .depends("buckets", "^0.1")
    .depends("buckets.s3", "^0.1")
    .tool(
        tool("bind")
            .read()
            .describe("Checks a connection and answers the run's source for a space.")
            .input(json!({
                "type": "object",
                "required": ["space", "source"],
                "properties": {
                    "space": { "type": "string" },
                    "source": { "type": "object" },
                    "prefix": { "type": "string" }
                }
            })),
    )
    .placement(Placement::Inline)
    .problem(code(SOURCE).summary("A Scaleway connection that is not well formed."))
}

/// `buckets.scaleway`'s tools.
pub struct Scaleway;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BindArgs {
    space: String,
    source: Source,
    #[serde(default)]
    prefix: Option<String>,
}

impl Pure for Scaleway {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "bind" => {
                let a: BindArgs = args(input)?;
                output(&json!({
                    "source": a.source.bind(&a.space, a.prefix.as_deref())?,
                    "key_secret": source_slot(&a.space),
                }))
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
