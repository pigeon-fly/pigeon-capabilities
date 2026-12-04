//! `email.protonmail`: Proton Mail, two ways in, both without I/O.
//!
//! - [`bridge`]: Proton Mail Bridge is an IMAP server on this machine, so it is an `email.imap`
//!   preset (`presets/bridge.toml`) with its quirks: loopback only, STARTTLS on 1143, and its
//!   own certificate pinned by SHA-256 ([`Pin`]); a host connects only after the pin checks.
//! - [`labels`]: Proton's label IDs (system, folders, labels) and the mailbox Bridge shows for
//!   each, so a message read from an export sits where Bridge would have it.
//! - [`export`]: the export, as a listing the host gives (a directory or a zip's entries):
//!   Proton's `<id>.eml` and `<id>.metadata.json` pairs with `labels.json`, a plain tree of
//!   `.eml` files, or the platform's `manifest.jsonl`. Paths are checked before they name
//!   anything.
//! - Tools, with fixtures: `bridge`, `pin`, `labels`, `plan`, `metadata`, `manifest`.
#![forbid(unsafe_code)]

pub mod bridge;
pub mod codes;
pub mod export;
pub mod labels;

pub use bridge::{Pin, fingerprint, loopback, pem_certificate};
pub use export::{
    Entry, File, Item, Metadata, Plan, Shape, export_id, manifest_entries, safe_path,
};
pub use labels::{Kind, Label, Labels, of_bridge_mailbox};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use pigeon_kit::declare::{code, secret};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "email.protonmail";
/// The provider word in a message's place (`mail:proton:<mailbox>`), as the platform has it.
pub const PROVIDER: &str = "proton";

/// What `email.protonmail` is: its tools, the secret Bridge needs and its problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        NAME,
        "Proton Mail: Bridge as an IMAP preset with a pinned certificate, Proton's labels, and the .eml export.",
        pigeon_kit::version!(),
    )
    .depends("email", "^0.1")
    .depends("email.imap", "^0.1")
    .secret(secret("password").purpose(
        "The password Bridge generates for the account (not the Proton password). The host passes it to Bridge's login and nowhere else.",
    ))
    .tool(
        tool("bridge")
            .read()
            .describe("Bridge as an IMAP preset: the endpoint (loopback only), TLS and what an import reads.")
            .input(obj(&[])),
    )
    .tool(
        tool("pin")
            .read()
            .describe("The pin of Bridge's certificate (PEM), and whether a presented certificate matches it.")
            .input(obj(&["pem"])),
    )
    .tool(
        tool("labels")
            .read()
            .describe("An export's labels (labels.json) as mailboxes, and where a message with given label IDs sits.")
            .input(obj(&[])),
    )
    .tool(
        tool("plan")
            .read()
            .describe("What an export's listing holds: its shape, the messages to read and the files left.")
            .input(obj(&["files"])),
    )
    .tool(
        tool("metadata")
            .read()
            .describe("A message's metadata file read, and its mailbox and labels.")
            .input(obj(&["metadata"])),
    )
    .tool(
        tool("manifest")
            .read()
            .describe("The entries of the platform's manifest.jsonl from an offset, each checked.")
            .input(obj(&["text"])),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `email.protonmail`'s tools.
pub struct Tools;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BridgeArgs {
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    port: Option<u16>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PinArgs {
    pem: String,
    /// A presented certificate's DER, base64.
    #[serde(default)]
    presented: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LabelsArgs {
    #[serde(default)]
    labels: Option<String>,
    #[serde(default)]
    ids: Option<Vec<String>>,
    #[serde(default)]
    mailbox: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanArgs {
    files: Vec<File>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MetadataArgs {
    metadata: String,
    #[serde(default)]
    labels: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestArgs {
    text: String,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    previous: Option<String>,
}

fn labels_of(text: Option<&str>) -> Result<Labels, Problems> {
    text.map_or_else(|| Ok(Labels::system()), Labels::parse)
}

impl Pure for Tools {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "bridge" => {
                let a: BridgeArgs = args(input)?;
                let endpoint = bridge::endpoint(a.host.as_deref(), a.port)?;
                output(&json!({ "endpoint": endpoint, "preset": bridge::preset()? }))
            }
            "pin" => {
                let a: PinArgs = args(input)?;
                let pin = Pin::of_pem(&a.pem)?;
                let matches = match a.presented {
                    Some(b64) => {
                        let der = STANDARD.decode(b64.trim()).map_err(|_| {
                            Problems::one(
                                Problem::error(
                                    codes::PIN,
                                    "the presented certificate is not base64",
                                )
                                .at_path("presented"),
                            )
                        })?;
                        pin.check(&der)?;
                        Some(true)
                    }
                    None => None,
                };
                output(&json!({ "pin": pin, "matches": matches }))
            }
            "labels" => {
                let a: LabelsArgs = args(input)?;
                let labels = labels_of(a.labels.as_deref())?;
                let mut out = json!({ "labels": labels.0.values().collect::<Vec<_>>() });
                if let Some(ids) = a.ids {
                    let (mailbox, special_use, names) = labels.place(&ids);
                    out["place"] =
                        json!({ "mailbox": mailbox, "special_use": special_use, "labels": names });
                }
                if let Some(m) = a.mailbox {
                    out["mailbox"] = json!(of_bridge_mailbox(&m));
                }
                output(&out)
            }
            "plan" => {
                let a: PlanArgs = args(input)?;
                output(&export::plan(a.files)?)
            }
            "metadata" => {
                let a: MetadataArgs = args(input)?;
                let m = Metadata::parse(&a.metadata)?;
                let (mailbox, special_use, labels) = m.place(&labels_of(a.labels.as_deref())?);
                output(&json!({
                    "metadata": m,
                    "mailbox": mailbox,
                    "special_use": special_use,
                    "labels": labels,
                }))
            }
            "manifest" => {
                let a: ManifestArgs = args(input)?;
                let entries = manifest_entries(&a.text, a.offset, a.previous.as_deref())?;
                let next = entries.last().map_or(a.offset, |(_, at)| *at);
                let entries: Vec<&Entry> = entries.iter().map(|(e, _)| e).collect();
                output(&json!({ "entries": entries, "offset": next }))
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
