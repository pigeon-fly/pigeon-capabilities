//! `email.imap`: IMAP4rev1, sans-I/O (design.md, "Two shapes": "the IMAP protocol crate is
//! itself sans-I/O: it turns `Request`s into bytes and parses bytes into replies, so each host
//! owns only its socket"). The CLI's parser (`pigeon-cli`'s `mail-sync`) and the platform's
//! (`ingest/mail_backfill/imap.rs` and the Data Worker's `mail_backfill_imap.rs`) merged into
//! one.
//!
//! - [`Request`] and [`render`]: read-only requests (`EXAMINE`, `BODY.PEEK`, never a write) as
//!   bytes; the login's password comes from the host's secret, never from a request.
//! - [`ResponseReader`] and [`parse()`](parse::parse): bounded reading and parsing of responses,
//!   literals included.
//! - [`Session`]: one connection's protocol state; `send` → bytes, `receive(bytes)` →
//!   [`Reply`] (`Listed`, `Examined`, `Found`, `Sized`, `Fetched`, …) or problems whose code
//!   says what to do next ([`codes`]).
//! - [`names`]: modified UTF-7 both ways, a `LIST` entry as a [`pigeon_email::Mailbox`],
//!   throttle recognition.
//! - [`presets`]: gmail, fastmail, icloud and generic, and [`Preset::plan`], which applies one
//!   to a listing and the person's [`Selection`].
//! - Tools, with fixtures: `render`, `exchange`, `presets`, `plan`, `name`.
#![forbid(unsafe_code)]

pub mod codes;
pub mod command;
pub mod names;
pub mod parse;
pub mod presets;
pub mod session;

pub use command::{CHUNK_BYTES, Request, UID_WINDOW, quote, render};
pub use names::{decode_name, encode_name, mailbox, rejection};
pub use parse::{Response, ResponseReader};
pub use presets::{
    Endpoint, NamedUse, PasswordKind, Plan, Preset, Selection, Tls, Which, parse_preset, preset,
    valid_host,
};
pub use session::{Reply, Session};

use pigeon_email::Mailbox;
use pigeon_kit::declare::{code, secret};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "email.imap";

/// What `email.imap` is: its tools, the secret it needs and its problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        NAME,
        "IMAP, sans-I/O: read-only requests as bytes, responses as replies, mailbox names, and the gmail, fastmail, icloud and generic presets.",
        pigeon_kit::version!(),
    )
    .depends("email", "^0.1")
    .secret(secret("password").purpose(
        "The IMAP password: an app password at Gmail, Fastmail and iCloud. The host passes it to the login and nowhere else.",
    ))
    .tool(
        tool("render")
            .read()
            .describe("A request's command line, as sent (a login's password shown as ***).")
            .input(obj(&["request"])),
    )
    .tool(
        tool("exchange")
            .read()
            .describe("Replays one request against the server's bytes: the reply, or the problems.")
            .input(obj(&["request", "received"])),
    )
    .tool(
        tool("presets")
            .read()
            .describe("The IMAP presets: host, port, TLS, password kind and what each leaves out.")
            .input(obj(&[])),
    )
    .tool(
        tool("plan")
            .read()
            .describe("Which listed mailboxes an import reads, by preset and choice, and why each other is left out.")
            .input(obj(&["preset", "mailboxes"])),
    )
    .tool(
        tool("name")
            .read()
            .describe("A mailbox name both ways: raw (modified UTF-7) and shown.")
            .input(obj(&[])),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `email.imap`'s tools.
pub struct Tools;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenderArgs {
    request: Request,
    #[serde(default)]
    tag: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExchangeArgs {
    request: Request,
    /// What the server sent, lines ending `\n` (sent as CRLF).
    received: String,
    /// The mailbox already examined, for a request that needs one.
    #[serde(default)]
    selected: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanArgs {
    preset: String,
    mailboxes: Vec<Mailbox>,
    #[serde(default)]
    selection: Selection,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NameArgs {
    #[serde(default)]
    raw: Option<String>,
    #[serde(default)]
    shown: Option<String>,
}

/// CRLF line ends for text written with `\n`.
pub fn crlf(text: &str) -> Vec<u8> {
    text.replace("\r\n", "\n")
        .replace('\n', "\r\n")
        .into_bytes()
}

/// A session past its greeting and, with `selected`, with that mailbox examined.
pub fn opened(selected: Option<&str>) -> Result<Session, Problems> {
    let mut s = Session::new();
    s.greeting(b"* OK ready\r\n")?;
    if let Some(m) = selected {
        let examine = Request::Examine {
            mailbox: m.to_owned(),
        };
        s.send(&examine, None)?;
        s.receive(&crlf(
            "* 1 EXISTS\n* OK [UIDVALIDITY 1] v\n* OK [UIDNEXT 2] n\nA1 OK done\n",
        ))?;
    }
    Ok(s)
}

impl Pure for Tools {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "render" => {
                let a: RenderArgs = args(input)?;
                let tag = a.tag.unwrap_or_else(|| "A1".to_owned());
                output(&json!({ "line": format!("{tag} {}", a.request.shown()?) }))
            }
            "exchange" => {
                let a: ExchangeArgs = args(input)?;
                let mut s = opened(a.selected.as_deref())?;
                let password = matches!(a.request, Request::Login { .. }).then_some("***");
                let sent = s.send(&a.request, password)?;
                let reply = s.receive(&crlf(&a.received))?;
                output(&json!({
                    "sent": String::from_utf8_lossy(&sent).trim_end(),
                    "reply": reply,
                    "open": s.is_open(),
                }))
            }
            "presets" => output(&json!({ "presets": presets::all()? })),
            "plan" => {
                let a: PlanArgs = args(input)?;
                let p = preset(&a.preset)?;
                output(&p.plan(a.mailboxes, &a.selection))
            }
            "name" => {
                let a: NameArgs = args(input)?;
                match (a.raw, a.shown) {
                    (Some(raw), None) => {
                        let shown = decode_name(&raw).ok_or_else(|| {
                            codes::problem(codes::REQUEST, "the raw name is not modified UTF-7")
                        })?;
                        output(&json!({ "raw": raw, "shown": shown }))
                    }
                    (None, Some(shown)) => {
                        output(&json!({ "raw": encode_name(&shown), "shown": shown }))
                    }
                    _ => Err(codes::problem(
                        codes::REQUEST,
                        "give raw or shown, one of them",
                    )),
                }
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
