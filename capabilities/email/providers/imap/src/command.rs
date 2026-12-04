//! The requests this client sends, as data, and their bytes. Every request is read-only or
//! concerns the session itself: mailboxes are opened with `EXAMINE` and bodies read with
//! `BODY.PEEK`, so no flag is ever set, and there is no request that stores, copies, moves,
//! expunges or deletes. Merged from `pigeon-cli`'s `mail-sync::proto::Command` and the Data
//! Worker's `mail_backfill_imap` commands.

use pigeon_email::MAX_MAILBOX_BYTES;
use pigeon_kit::Problems;
use serde::{Deserialize, Serialize};

use crate::codes::{self, problem};

/// Bytes fetched per range request (the Data Worker's staged upload takes ranges of this size).
pub const CHUNK_BYTES: u64 = 1024 * 1024;
/// UIDs searched per window.
pub const UID_WINDOW: u32 = 1024;
/// The longest login name or password sent.
pub const MAX_CREDENTIAL_BYTES: usize = 512;

/// A request. On the wire: `{"op": "<kind>", …}`. A login's password is never in it: the host
/// passes the secret to [`render`] (and a snapshot never holds it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// `STARTTLS` (Proton Mail Bridge); the host upgrades the socket on `OK`.
    StartTls,
    /// `CAPABILITY`.
    Capability,
    /// `LOGIN "user" "<the secret>"`.
    Login { user: String },
    /// `LIST "" "*"`, with `RETURN (SPECIAL-USE)` when the server has `SPECIAL-USE`.
    List {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        special_use: bool,
    },
    /// `EXAMINE "<raw name>"`: opens a mailbox read-only.
    Examine { mailbox: String },
    /// `UID SEARCH UID first:last`, at most [`UID_WINDOW`] UIDs.
    Search { first: u32, last: u32 },
    /// `UID FETCH uid (UID RFC822.SIZE)`.
    Size { uid: u32 },
    /// `UID FETCH uid (UID BODY.PEEK[]<offset.len>)`, `len` at most [`CHUNK_BYTES`].
    Fetch { uid: u32, offset: u64, len: u64 },
    /// `LOGOUT`.
    Logout,
}

impl Request {
    /// Its kind's name.
    pub fn op(&self) -> &'static str {
        match self {
            Request::StartTls => "start_tls",
            Request::Capability => "capability",
            Request::Login { .. } => "login",
            Request::List { .. } => "list",
            Request::Examine { .. } => "examine",
            Request::Search { .. } => "search",
            Request::Size { .. } => "size",
            Request::Fetch { .. } => "fetch",
            Request::Logout => "logout",
        }
    }

    /// Whether it needs an open mailbox.
    pub fn needs_mailbox(&self) -> bool {
        matches!(
            self,
            Request::Search { .. } | Request::Size { .. } | Request::Fetch { .. }
        )
    }

    /// The command line without its tag and line end, with the password shown as `***`: for
    /// logs and fixtures.
    pub fn shown(&self) -> Result<String, Problems> {
        self.body(Some("***"))
    }

    fn body(&self, password: Option<&str>) -> Result<String, Problems> {
        Ok(match self {
            Request::StartTls => "STARTTLS".to_owned(),
            Request::Capability => "CAPABILITY".to_owned(),
            Request::Login { user } => {
                let Some(password) = password else {
                    return Err(problem(
                        codes::REQUEST,
                        "a login needs its password from the host",
                    ));
                };
                if user.len() > MAX_CREDENTIAL_BYTES || password.len() > MAX_CREDENTIAL_BYTES {
                    return Err(problem(
                        codes::AUTH,
                        "the login name or password is too long",
                    ));
                }
                let password = quote(password).map_err(|_| {
                    problem(codes::AUTH, "the password must be plain printable ASCII")
                })?;
                format!("LOGIN {} {password}", quote(user)?)
            }
            Request::List { special_use } => {
                if *special_use {
                    "LIST \"\" \"*\" RETURN (SPECIAL-USE)".to_owned()
                } else {
                    "LIST \"\" \"*\"".to_owned()
                }
            }
            Request::Examine { mailbox } => {
                if mailbox.len() > MAX_MAILBOX_BYTES {
                    return Err(problem(codes::REQUEST, "the mailbox name is too long"));
                }
                format!("EXAMINE {}", quote(mailbox)?)
            }
            Request::Search { first, last } => {
                if *first == 0 || first > last || last - first >= UID_WINDOW {
                    return Err(problem(
                        codes::REQUEST,
                        format!(
                            "a UID search is 1 to {UID_WINDOW} UIDs from 1, not {first}:{last}"
                        ),
                    ));
                }
                format!("UID SEARCH UID {first}:{last}")
            }
            Request::Size { uid } => {
                nonzero(*uid)?;
                format!("UID FETCH {uid} (UID RFC822.SIZE)")
            }
            Request::Fetch { uid, offset, len } => {
                nonzero(*uid)?;
                if *len == 0 || *len > CHUNK_BYTES || offset.checked_add(*len).is_none() {
                    return Err(problem(
                        codes::REQUEST,
                        format!("a fetch takes 1 to {CHUNK_BYTES} bytes, not {len}"),
                    ));
                }
                format!("UID FETCH {uid} (UID BODY.PEEK[]<{offset}.{len}>)")
            }
            Request::Logout => "LOGOUT".to_owned(),
        })
    }
}

fn nonzero(uid: u32) -> Result<(), Problems> {
    if uid == 0 {
        Err(problem(codes::REQUEST, "IMAP UIDs start at 1"))
    } else {
        Ok(())
    }
}

/// The bytes to send for `request` under `tag`, CRLF included. `password` is the secret for a
/// login, and nothing else.
pub fn render(request: &Request, tag: &str, password: Option<&str>) -> Result<Vec<u8>, Problems> {
    let body = request.body(password)?;
    Ok(format!("{tag} {body}\r\n").into_bytes())
}

/// An IMAP quoted string: non-empty printable ASCII, with `\` and `"` escaped.
pub fn quote(value: &str) -> Result<String, Problems> {
    if value.is_empty() || !value.bytes().all(|b| (32..=126).contains(&b)) {
        return Err(problem(
            codes::REQUEST,
            "IMAP identifiers must use plain ASCII or modified UTF-7",
        ));
    }
    Ok(format!(
        "\"{}\"",
        value.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(r: &Request) -> String {
        String::from_utf8(render(r, "A1", Some("pass \"word\"")).expect("renders")).expect("ascii")
    }

    #[test]
    fn requests_render_as_the_platform_sends_them() {
        assert_eq!(
            line(&Request::Login {
                user: "user@example.test".into()
            }),
            "A1 LOGIN \"user@example.test\" \"pass \\\"word\\\"\"\r\n"
        );
        assert_eq!(
            line(&Request::List { special_use: true }),
            "A1 LIST \"\" \"*\" RETURN (SPECIAL-USE)\r\n"
        );
        assert_eq!(
            line(&Request::Examine {
                mailbox: "[Gmail]/All Mail".into()
            }),
            "A1 EXAMINE \"[Gmail]/All Mail\"\r\n"
        );
        assert_eq!(
            line(&Request::Fetch {
                uid: 9,
                offset: 1_048_576,
                len: 10
            }),
            "A1 UID FETCH 9 (UID BODY.PEEK[]<1048576.10>)\r\n"
        );
    }

    #[test]
    fn bad_requests_are_refused_before_anything_is_sent() {
        let refused = |r: Request| {
            render(&r, "A1", None)
                .err()
                .map(|p| p.codes().join(","))
                .unwrap_or_default()
        };
        assert_eq!(
            refused(Request::Search { first: 0, last: 5 }),
            "email.imap.request"
        );
        assert_eq!(
            refused(Request::Search {
                first: 1,
                last: 1025
            }),
            "email.imap.request"
        );
        assert_eq!(
            refused(Request::Fetch {
                uid: 1,
                offset: 0,
                len: CHUNK_BYTES + 1
            }),
            "email.imap.request"
        );
        assert_eq!(
            refused(Request::Examine {
                mailbox: "Entw\u{fc}rfe".into()
            }),
            "email.imap.request"
        );
        assert_eq!(
            refused(Request::Login { user: "u".into() }),
            "email.imap.request"
        );
        assert!(
            Request::Login { user: "u".into() }
                .shown()
                .expect("shown")
                .ends_with("\"***\"")
        );
    }
}
