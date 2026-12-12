//! `content`: what pigeon keeps, whatever it came from (design.md, "Domains and roles").
//!
//! - **Addresses**: one blob per SHA-256 at [`blob_key`]; conflicting bytes aside at
//!   [`quarantine_key`].
//! - **Kinds**: [`sniff`] by bytes, never by name; [`normalise`] a path for hints.
//! - **Hashes**: [`Blake3`] (pure, incremental) beside SHA-256; [`simhash()`] of a text, a
//!   hint and never decisive. Both can be saved and taken up again ([`Blake3State`],
//!   [`Sha256Hash`], [`Sha256State`]): a large object hashed across alarms (plan.md V6).
//! - **Dedupe**: [`decide`] leaves a file behind only when the space certainly holds the same
//!   bytes ([`Lookup`], [`Head`], [`Verdict`], [`Reason`]).
//! - **Sightings**: [`sighting_id`] is stable across runs; [`unchanged`] skips a source object
//!   the index holds with the same ETag and size.
//! - **Deletes are tombstones** ([`Tombstone`]): hidden, the bytes kept and restorable; a
//!   purge is separate, only after the grace ([`Tombstone::purgeable`]). `content.retention`
//!   plans both, as two writes.
#![forbid(unsafe_code)]

pub mod address;
pub mod blake3;
pub mod codes;
pub mod decide;
pub mod kind;
pub mod sha256;
pub mod sighting;
pub mod simhash;
pub mod tombstone;

pub use address::{BLOBS, QUARANTINE, blob_key, blob_sha256, quarantine_key, valid_sha256};
pub use blake3::{Blake3, Blake3State, blake3_hex};
pub use decide::{Decision, Head, Lookup, Reason, Verdict, decide};
pub use kind::{Kind, Metrics, SNIFF_BYTES, is_zip, normalise, sniff};
pub use sha256::{Sha256Hash, Sha256State};
pub use sighting::{Known, Source, sighting_id, unchanged};
pub use simhash::{NEAR_BITS, SHINGLE, distance, near, simhash};
pub use tombstone::{DEFAULT_GRACE_MS, State, Tombstone, visible};

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// What `content` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "content",
        "What pigeon keeps, whatever it came from: blob addresses, sightings, dedupe decisions and tombstones.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("address")
            .read()
            .shareable()
            .describe("The blob key of a SHA-256, or the SHA-256 a blob key names.")
            .input(json!({
                "type": "object",
                "properties": { "sha256": { "type": "string" }, "key": { "type": "string" } }
            })),
    )
    .tool(
        tool("decide")
            .read()
            .describe("Whether a file is copied, left behind as a duplicate, or a conflict.")
            .input(json!({
                "type": "object",
                "required": ["metrics", "lookup"],
                "properties": {
                    "metrics": { "type": "object" },
                    "lookup": { "type": "object" },
                    "dry_run": { "type": "boolean" }
                }
            })),
    )
    .tool(
        tool("unchanged")
            .read()
            .describe("Whether a listed object is the one the index recorded (same ETag and size).")
            .input(json!({
                "type": "object",
                "required": ["known", "size"],
                "properties": {
                    "known": { "type": "object" },
                    "etag": { "type": "string" },
                    "size": { "type": "integer" }
                }
            })),
    )
    .tool(
        tool("sighting")
            .read()
            .describe("The stable id of a sighting, and its path normalised.")
            .input(json!({
                "type": "object",
                "required": ["source"],
                "properties": {
                    "source": { "type": "object" },
                    "chain": { "type": "array", "items": { "type": "integer" } }
                }
            })),
    )
    .tool(
        tool("fingerprint")
            .read()
            .shareable()
            .describe("A text's BLAKE3 and SimHash, as a host computes them for a file.")
            .input(json!({
                "type": "object",
                "required": ["text"],
                "properties": { "text": { "type": "string" } }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `content`'s tools.
pub struct Content;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddressArgs {
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecideArgs {
    metrics: Metrics,
    lookup: Lookup,
    #[serde(default)]
    dry_run: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnchangedArgs {
    known: Known,
    #[serde(default)]
    etag: Option<String>,
    size: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FingerprintArgs {
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SightingArgs {
    source: Source,
    #[serde(default)]
    chain: Vec<u64>,
}

impl Pure for Content {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "address" => {
                let a: AddressArgs = args(input)?;
                match (a.sha256, a.key) {
                    (Some(sha), None) => Ok(json!({ "key": blob_key(&sha)?, "sha256": sha })),
                    (None, Some(key)) => {
                        let sha = blob_sha256(&key)?.to_owned();
                        Ok(json!({ "key": key, "sha256": sha }))
                    }
                    _ => Err(Problems::one(
                        pigeon_kit::Problem::error(
                            pigeon_kit::codes::wire::BAD_REQUEST,
                            "give exactly one of sha256 and key",
                        )
                        .at_path("args"),
                    )),
                }
            }
            "decide" => {
                let a: DecideArgs = args(input)?;
                output(&decide(&a.metrics, &a.lookup, a.dry_run))
            }
            "unchanged" => {
                let a: UnchangedArgs = args(input)?;
                Ok(json!({ "unchanged": unchanged(&a.known, a.etag.as_deref(), a.size) }))
            }
            "sighting" => {
                let a: SightingArgs = args(input)?;
                let (name, path) = normalise(&a.source.key);
                Ok(json!({
                    "id": sighting_id(&a.source, &a.chain),
                    "norm_name": name,
                    "norm_path": path,
                }))
            }
            "fingerprint" => {
                let a: FingerprintArgs = args(input)?;
                Ok(json!({
                    "blake3": blake3_hex(a.text.as_bytes()),
                    "simhash": simhash(&a.text),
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
