//! `email`: mail as pigeon keeps it (design.md, "Domains and roles"; mapping.md, `src/email`
//! and `ingest/mail_digest.rs`).
//!
//! - [`message`]: [`Message`] (schema 1), [`Source`] (where a message came from: Email
//!   Routing, IMAP, a Proton export, …), [`Address`], [`Header`], [`Attachment`], [`Taxonomy`]
//!   and [`ContentRef`]. Ported whole from the platform's `pigeon-email`, wire names kept.
//! - [`mime::parse`]: raw MIME to a [`Parsed`] message, its blobs and its warnings
//!   (mail-parser), deterministic; [`stream`]: the resumable range walk and transfer decoding
//!   for a message too large to parse whole.
//! - [`mailbox`]: [`Mailbox`] as a listing names it, special-use attributes and [`Skip`].
//! - [`keys`]: where a message sits as a sighting ([`Place`], [`place`]), the Message-ID hint
//!   key, and account names. The dedupe key is the raw bytes' SHA-256 (`content`'s blob).
//! - Tools, with fixtures: `parse`, `address`, `place`.
#![forbid(unsafe_code)]

pub mod codes;
pub mod keys;
pub mod mailbox;
pub mod message;
pub mod mime;
pub mod stream;

pub use keys::{
    Location, Place, bucket, check_account, folder_place, message_id_key, place, sha256_hex,
    valid_account,
};
pub use mailbox::{
    INBOX, MAX_MAILBOX_BYTES, Mailbox, SPECIAL_USE, Skip, special_use, valid_mailbox_name,
};
pub use message::{
    Address, Attachment, AuthResult, ContentRef, DOC_TYPES, Field, Header, Label, Message, Parsed,
    Role, SCHEMA_VERSION, Signals, Source, Taxonomy,
};
pub use mime::parse;

use base64::Engine;
use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "email";

/// What `email` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        NAME,
        "Mail as pigeon keeps it: messages, sources, mailboxes, addresses, MIME parsing and dedupe keys.",
        pigeon_kit::version!(),
    )
    .depends("content", "^0.1")
    .tool(
        tool("parse")
            .read()
            .describe("Parses one message's raw MIME (text, or base64) into the message pigeon keeps.")
            .input(obj(&[])),
    )
    .tool(
        tool("address")
            .read()
            .describe("An address as pigeon keeps it: normalised, with its domain.")
            .input(obj(&["address"])),
    )
    .tool(
        tool("place")
            .read()
            .describe("Where a message from a source sits, as a sighting, and its dedupe keys.")
            .input(obj(&["provider", "source"])),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `email`'s tools.
pub struct Tools;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParseArgs {
    #[serde(default)]
    raw: Option<String>,
    #[serde(default)]
    raw_base64: Option<String>,
    #[serde(default)]
    source: Option<Source>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddressArgs {
    address: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlaceArgs {
    provider: String,
    source: Source,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    message_id: Option<String>,
}

fn raw_bytes(a: &ParseArgs) -> Result<Vec<u8>, Problems> {
    match (&a.raw, &a.raw_base64) {
        (Some(text), None) => Ok(text.as_bytes().to_vec()),
        (None, Some(b64)) => base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| {
                Problems::one(
                    Problem::error(codes::RAW, format!("raw_base64 does not decode: {e}"))
                        .at_path("raw_base64"),
                )
            }),
        _ => Err(Problems::one(
            Problem::error(
                codes::RAW,
                "give the message as raw or raw_base64, one of them",
            )
            .at_path("raw"),
        )),
    }
}

impl Pure for Tools {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "parse" => {
                let a: ParseArgs = args(input)?;
                let raw = raw_bytes(&a)?;
                let source = a.source.unwrap_or(Source::Upload { name: None });
                let parsed = parse(&raw, source)?;
                let blobs: Vec<&ContentRef> = parsed.blobs.iter().map(|(c, _)| c).collect();
                output(&json!({
                    "message": parsed.message,
                    "blobs": blobs,
                    "warnings": parsed.warnings,
                    "message_key": parsed.message.message_id.as_deref().and_then(message_id_key),
                }))
            }
            "address" => {
                let a: AddressArgs = args(input)?;
                output(&Address::new(a.name, &a.address))
            }
            "place" => {
                let a: PlaceArgs = args(input)?;
                let place = place(&a.provider, &a.source)?;
                let mut out = json!({ "place": place, "sighting": place.id() });
                if let Some(sha) = &a.sha256 {
                    out["blob_key"] =
                        json!(pigeon_content::blob_key(sha).map_err(|p| p.under("sha256"))?);
                }
                if let Some(id) = &a.message_id {
                    out["message_key"] = json!(message_id_key(id));
                }
                output(&out)
            }
            _ => Err(unknown_tool(&declaration(), name)),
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
