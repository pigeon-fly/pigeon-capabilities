//! `transfer.signing`: signed transfer requests and run grants (design.md, the goal tree's
//! `transfer/signing`: "HMAC now, grants later").
//!
//! - [`sign`] and [`verify`] a request between a space's Workers: HMAC-SHA256 over method,
//!   path, time and body digest, within [`MAX_SKEW_MS`] of now (from the [`Env`]).
//! - [`issue`] and [`verify_grant`] a run's [`Grant`] to write the space's managed
//!   destination: its space, run, bounds and lifetime, signed by the space.
//!
//! Keys are arguments, never kept, logged or put in a problem. Ported from the platform's
//! `ingest/protocol.rs` and the grant of `ingest/managed_destination.rs`.
#![forbid(unsafe_code)]

pub mod codes;
pub mod grant;
pub mod request;

pub use grant::{Grant, MAX_GRANT_MS, MAX_SAFE, issue, valid_run, verify as verify_grant};
pub use request::{MAX_SKEW_MS, SIGNATURE_HEADER, message, sign, verify, verify_digest};

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// What `transfer.signing` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "transfer.signing",
        "Signed transfer requests and run grants: HMAC over method, path, time and body digest.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("message")
            .read()
            .describe("The text a request's signature covers (no key involved).")
            .input(json!({
                "type": "object",
                "required": ["method", "path", "at_ms", "body"],
                "properties": {
                    "method": { "type": "string" },
                    "path": { "type": "string" },
                    "at_ms": { "type": "integer" },
                    "body": { "type": "string" }
                }
            })),
    )
    .tool(
        tool("grant")
            .read()
            .describe("Whether a run's grant is well formed and live now.")
            .input(json!({
                "type": "object",
                "required": ["grant"],
                "properties": { "grant": { "type": "object" } }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `transfer.signing`'s tools.
pub struct Signing;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MessageArgs {
    method: String,
    path: String,
    at_ms: i64,
    body: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantArgs {
    grant: Grant,
}

impl Pure for Signing {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "message" => {
                let a: MessageArgs = args(input)?;
                Ok(json!({ "message": message(&a.method, &a.path, a.at_ms, a.body.as_bytes()) }))
            }
            "grant" => {
                let a: GrantArgs = args(input)?;
                a.grant.check(env.now_ms)?;
                Ok(json!({ "ok": true, "left_ms": a.grant.expires_ms - env.now_ms }))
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
