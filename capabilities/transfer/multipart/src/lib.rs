//! `transfer.multipart`: create-only multipart publishing that resumes (mapping.md, "upload
//! paths": `immutable_multipart.rs`).
//!
//! An object over one 16 MiB part is published by one multipart upload whose completion is
//! create-only. The sender and the destination keep a [`Checkpoint`]: the parts verified so
//! far as a chain of SHA-256 states (`pigeon_transfer::ChainDigest`), and parts pinned ahead
//! with the state their sender says comes before them. Each part is pinned before it is sent,
//! so a retried or delayed request can only send the same bytes for its number; the last part
//! must finish the object's digest; only a fully verified list completes
//! ([`Checkpoint::completion_xml`]). A resumed upload asks [`Checkpoint::next_parts`].
//!
//! The destination's slot ([`Saved`]) is changed by compare-and-swap: [`begin`] and
//! [`after_head`] decide each start; [`reconcile`] says whether an object at the key is this
//! upload's own (its write id); [`Completion::of`] reads the provider's answer.
#![forbid(unsafe_code)]

pub mod checkpoint;
pub mod codes;
pub mod completion;
pub mod slot;
pub mod write;

pub use checkpoint::{AHEAD, Checkpoint, PARALLEL, PREFIX_HEADER, PartAction, Proof};
pub use completion::{
    CREATE_ONLY, Completion, Reconciliation, completion_headers, error_code, reconcile,
};
pub use slot::{
    AfterHead, Begin, STARTING_LEASE_MS, STARTING_PAUSES_MS, Saved, Started, after_head, begin,
    initiation_pending, opened,
};
pub use write::{
    CANARY_BYTES, CANARY_PREFIX, CANARY_RESULT, MAX_BYTES, Write, canary_key, canary_part,
    canary_sha256, is_canary_key,
};

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// What `transfer.multipart` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "transfer.multipart",
        "Create-only multipart publishing that resumes: verified part chains, completion and reconciliation.",
        pigeon_kit::version!(),
    )
    .depends("transfer", "^0.1")
    .depends("content", "^0.1")
    .tool(
        tool("plan")
            .read()
            .describe("The write, its parts and its metadata for a blob over one part.")
            .input(json!({
                "type": "object",
                "required": ["key", "size", "write_id"],
                "properties": {
                    "key": { "type": "string" },
                    "size": { "type": "integer" },
                    "write_id": { "type": "string" }
                }
            })),
    )
    .tool(
        tool("start")
            .read()
            .describe("What a start of a write answers, given the slot's row and, when it asked, the bucket's object.")
            .input(json!({
                "type": "object",
                "required": ["write", "now_ms"],
                "properties": {
                    "write": { "type": "object" },
                    "prior": { "type": ["object", "null"] },
                    "head": { "type": "string", "enum": ["ours", "already_present", "unresolved"] },
                    "now_ms": { "type": "integer" }
                }
            })),
    )
    .tool(
        tool("completion")
            .read()
            .describe("What a create-only completion's answer means.")
            .input(json!({
                "type": "object",
                "required": ["status", "body"],
                "properties": { "status": { "type": "integer" }, "body": { "type": "string" } }
            })),
    )
    .tool(
        tool("reconcile")
            .read()
            .describe("Whether the object at a write's key is that write's own.")
            .input(json!({
                "type": "object",
                "required": ["write"],
                "properties": { "write": { "type": "object" }, "observed": { "type": ["object", "null"] } }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `transfer.multipart`'s tools.
pub struct Multipart;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanArgs {
    key: String,
    size: u64,
    write_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartArgs {
    write: Write,
    #[serde(default)]
    prior: Option<Saved>,
    #[serde(default)]
    head: Option<Reconciliation>,
    now_ms: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompletionArgs {
    status: u16,
    body: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observed {
    size: u64,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    write_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReconcileArgs {
    write: Write,
    #[serde(default)]
    observed: Option<Observed>,
}

impl Pure for Multipart {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "plan" => {
                let a: PlanArgs = args(input)?;
                let w = Write::new(&a.key, a.size, &a.write_id)?;
                let parts = pigeon_transfer::parts(w.size, pigeon_transfer::PART_BYTES)?;
                Ok(json!({
                    "key": w.key(),
                    "metadata": w.metadata(),
                    "count": parts.len(),
                    "parts": parts,
                    "parallel": PARALLEL,
                    "write": w,
                }))
            }
            "start" => {
                let a: StartArgs = args(input)?;
                match (begin(a.prior.as_ref(), &a.write, a.now_ms), a.head) {
                    (Begin::Answer(s), _) => {
                        let (status, state) = s.reply();
                        Ok(json!({ "answer": s, "status": status, "state": state }))
                    }
                    (Begin::Head(w), None) => Ok(json!({ "head": w.key(), "write": w })),
                    (Begin::Head(w), Some(h)) => {
                        match after_head(a.prior.as_ref(), &w, h, a.now_ms) {
                            AfterHead::Answer { next, started } => {
                                let (status, state) = started.reply();
                                Ok(
                                    json!({ "answer": started, "status": status, "state": state, "next": next }),
                                )
                            }
                            AfterHead::Initiate(next) => Ok(json!({ "initiate": next })),
                        }
                    }
                }
            }
            "completion" => {
                let a: CompletionArgs = args(input)?;
                let c = Completion::of(a.status, &a.body);
                Ok(json!({
                    "completion": c,
                    "definitive": c.definitive(),
                    "refused": c.refused(),
                    "detail": c.detail(),
                }))
            }
            "reconcile" => {
                let a: ReconcileArgs = args(input)?;
                let observed = a
                    .observed
                    .as_ref()
                    .map(|o| (o.size, o.sha256.as_deref(), o.write_id.as_deref()));
                output(&json!({ "reconciliation": reconcile(&a.write, observed) }))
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
