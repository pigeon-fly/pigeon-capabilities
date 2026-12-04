//! `transfer`: moving bytes into a space (design.md, "Domains and roles"; mapping.md, "upload
//! paths"). Hosts move the bytes; this crate says how to cut them and proves what arrived.
//!
//! - [`parts`] cuts a size into numbered [`Part`]s ([`PART_BYTES`], at most [`MAX_PARTS`]);
//!   [`frames`] cuts a small body into hashed 1 MiB [`Frame`]s.
//! - [`ChainDigest`] is a SHA-256 whose state saves at a block boundary, so a transfer resumes
//!   where it stopped; [`Resumable`] is such a transfer, refusing bytes out of order and
//!   proving the whole at its end.
//! - [`check`] compares what was expected with what was observed (`transfer.size_mismatch`,
//!   `transfer.digest_mismatch`).
//!
//! Ported from the platform's `ingest/backup_digest.rs` and the chunking of
//! `ingest/immutable_multipart.rs` and `ingest/protocol.rs`.
#![forbid(unsafe_code)]

pub mod codes;
pub mod hash;
pub mod parts;
pub mod verify;

pub use hash::{BLOCK_BYTES, ChainDigest, EMPTY_SHA256, check_sha256, sha256_hex, valid_sha256};
pub use parts::{
    FRAME_BYTES, Frame, MAX_BYTES, MAX_PARTS, PART_BYTES, Part, Range, frames, is_multipart,
    part_bytes, parts,
};
pub use verify::{Expected, Observed, Resumable, check};

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// What `transfer` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "transfer",
        "Moving bytes into a space: parts, frames, resumable hashing and integrity checks.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("parts")
            .read()
            .describe("The numbered parts of a body of `size` bytes (16 MiB parts by default).")
            .input(json!({
                "type": "object",
                "required": ["size"],
                "properties": {
                    "size": { "type": "integer", "minimum": 1 },
                    "part_bytes": { "type": "integer", "minimum": 64 }
                }
            })),
    )
    .tool(
        tool("check")
            .read()
            .describe("Whether what was observed of a body is what was expected.")
            .input(json!({
                "type": "object",
                "required": ["expected", "observed"],
                "properties": {
                    "expected": { "type": "object" },
                    "observed": { "type": "object" }
                }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `transfer`'s tools.
pub struct Transfer;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PartsArgs {
    size: u64,
    #[serde(default)]
    part_bytes: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckArgs {
    expected: Expected,
    observed: Observed,
}

impl Pure for Transfer {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "parts" => {
                let a: PartsArgs = args(input)?;
                let p = parts(a.size, a.part_bytes.unwrap_or(PART_BYTES))?;
                Ok(json!({ "count": p.len(), "parts": p }))
            }
            "check" => {
                let a: CheckArgs = args(input)?;
                check_sha256(&a.expected.sha256, "expected.sha256")?;
                check(&a.expected, &a.observed).into_result(json!({ "ok": true }))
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
