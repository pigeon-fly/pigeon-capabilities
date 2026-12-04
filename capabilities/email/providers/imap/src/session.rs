//! A session, sans-I/O: the host owns the socket and feeds bytes; the session renders each
//! [`Request`], reads the server's answer to its tagged completion, and gives one [`Reply`] or
//! `email.imap.*` problems. One command is outstanding at a time.
//!
//! Merged from `pigeon-cli`'s `mail-sync::session::Client` (the blocking driver) and the Data
//! Worker's `mail_backfill_imap::Session` (the async one): the same bounds (a `LIST` answer of
//! at most 4 MiB and 16,384 responses, any other of at most 16 MiB; a fetch's literal exactly
//! the range asked), the same refusals, and the same classes of failure.
//!
//! ```text
//! host                                     Session
//!   connect (TLS, or plain then STARTTLS)
//!   read bytes ──────────────────────────► greeting(bytes) → Greeted
//!   write ◄─────────────────────────────── send(Login, password)
//!   read bytes ──────────────────────────► receive(bytes) → None (more) … Some(Done)
//! ```
//!
//! After a failure other than a refused command the session is out of step and answers
//! `email.imap.closed` to every later request: the host opens a new connection and a new
//! session.

use pigeon_email::{MAX_MAILBOX_BYTES, Mailbox};
use pigeon_kit::Problems;
use serde::{Deserialize, Serialize};

use crate::codes::{self, problem};
use crate::command::{CHUNK_BYTES, Request, UID_WINDOW, render};
use crate::names::{mailbox, rejection};
use crate::parse::{self, Response, ResponseReader, Status, Untagged};

/// The most bytes a whole `LIST` answer may take (the platform's limit).
pub const MAX_LIST_BYTES: usize = 4 * 1024 * 1024;
/// The most untagged responses a whole answer may hold (the platform's `LIST` limit).
pub const MAX_RESPONSES: usize = 16_384;
/// The most bytes the answer to any other command may take.
pub const MAX_COMMAND_BYTES: usize = 16 * CHUNK_BYTES as usize;

/// What a request answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    /// The greeting was `OK`; the capabilities it advertised, if any.
    Greeted {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        capabilities: Vec<String>,
    },
    /// `STARTTLS`, `LOGIN` or `LOGOUT` completed.
    Done,
    /// `CAPABILITY`.
    Capabilities { capabilities: Vec<String> },
    /// `LIST`: every mailbox, those that cannot be opened with their reason.
    Listed { mailboxes: Vec<Mailbox> },
    /// `EXAMINE`.
    Examined {
        exists: u32,
        uid_validity: u32,
        uid_next: u32,
    },
    /// `UID SEARCH`: the UIDs found in the window, ascending, once each.
    Found { uids: Vec<u32> },
    /// `RFC822.SIZE` of a message.
    Sized { uid: u32, size: u64 },
    /// Exactly the bytes asked, from `offset`. On the wire, `data` is base64.
    Fetched {
        uid: u32,
        offset: u64,
        #[serde(with = "b64")]
        data: Vec<u8>,
    },
}

mod b64 {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(data: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(data))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Waiting for the server's greeting.
    Greeting,
    Open,
    /// Out of step: every request is refused.
    Broken,
}

#[derive(Debug)]
struct Pending {
    tag: String,
    request: Request,
    untagged: Vec<Untagged>,
    bytes: usize,
    responses: usize,
}

/// One IMAP session's protocol state.
#[derive(Debug)]
pub struct Session {
    state: State,
    next_tag: u32,
    reader: ResponseReader,
    pending: Option<Pending>,
    selected: Option<String>,
    capabilities: Vec<String>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// A session before the server's greeting.
    pub fn new() -> Self {
        Session {
            state: State::Greeting,
            next_tag: 1,
            reader: ResponseReader::new(MAX_MAILBOX_BYTES as u64),
            pending: None,
            selected: None,
            capabilities: Vec::new(),
        }
    }

    /// Whether requests can be sent.
    pub fn is_open(&self) -> bool {
        self.state == State::Open && self.pending.is_none()
    }

    /// The raw name of the mailbox examined, if one is.
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Whether the server advertised `name` (`SPECIAL-USE`, `STARTTLS`, …).
    pub fn has_capability(&self, name: &str) -> bool {
        self.capabilities
            .iter()
            .any(|c| c.eq_ignore_ascii_case(name))
    }

    fn broken(&mut self, problems: Problems) -> Problems {
        self.state = State::Broken;
        self.pending = None;
        self.selected = None;
        problems
    }

    /// Feeds bytes before the greeting has come: `Some(Greeted)` once it has. `PREAUTH` is
    /// refused (a session authenticated before `STARTTLS` cannot be upgraded); `BYE` is
    /// transient.
    pub fn greeting(&mut self, bytes: &[u8]) -> Result<Option<Reply>, Problems> {
        if self.state != State::Greeting {
            return Err(problem(codes::PROTOCOL, "the greeting has already come"));
        }
        self.reader.feed(bytes);
        let raw = match self.reader.next() {
            Ok(Some(raw)) => raw,
            Ok(None) => return Ok(None),
            Err(p) => return Err(self.broken(p)),
        };
        let response = parse::parse(raw).map_err(|p| self.broken(p))?;
        match response {
            Response::Untagged(Untagged::Status(s)) => match s.status {
                Status::Ok => {
                    if let Some(code) = s.code.filter(|c| c.name == "CAPABILITY") {
                        self.capabilities =
                            parse::capabilities(code.value.unwrap_or_default().as_bytes());
                    }
                    self.state = State::Open;
                    Ok(Some(Reply::Greeted {
                        capabilities: self.capabilities.clone(),
                    }))
                }
                Status::Bye => Err(self.broken(problem(
                    codes::TRANSIENT,
                    "the IMAP server refused the connection",
                ))),
                Status::Preauth => Err(self.broken(problem(
                    codes::PROTOCOL,
                    "the IMAP server skipped authentication before TLS",
                ))),
                _ => Err(self.broken(problem(codes::PROTOCOL, "the IMAP server sent no greeting"))),
            },
            _ => Err(self.broken(problem(codes::PROTOCOL, "the IMAP server sent no greeting"))),
        }
    }

    /// The bytes of `request`, to write; the session then waits for its answer. `password` is
    /// the login's secret, and given for nothing else. Refused, with nothing sent, when the
    /// session is not open (`email.imap.closed`), when a command is outstanding, when the
    /// request needs an open mailbox and none is (`email.imap.not_selected`), and for a request
    /// that cannot be rendered.
    pub fn send(&mut self, request: &Request, password: Option<&str>) -> Result<Vec<u8>, Problems> {
        match self.state {
            State::Open => {}
            State::Greeting => {
                return Err(problem(codes::CLOSED, "the IMAP greeting has not come yet"));
            }
            State::Broken => return Err(problem(codes::CLOSED, "the IMAP session is closed")),
        }
        if self.pending.is_some() {
            return Err(problem(
                codes::PROTOCOL,
                "an IMAP command is still outstanding",
            ));
        }
        if request.needs_mailbox() && self.selected.is_none() {
            return Err(problem(codes::NOT_SELECTED, "no IMAP mailbox is open"));
        }
        let tag = format!("A{}", self.next_tag);
        let bytes = render(request, &tag, password)?;
        self.next_tag = self.next_tag.wrapping_add(1).max(1);
        if matches!(request, Request::Examine { .. }) {
            self.selected = None;
        }
        self.reader.limit(match request {
            Request::Fetch { len, .. } => *len,
            _ => MAX_MAILBOX_BYTES as u64,
        });
        self.pending = Some(Pending {
            tag,
            request: request.clone(),
            untagged: Vec::new(),
            bytes: 0,
            responses: 0,
        });
        Ok(bytes)
    }

    /// Feeds bytes of the answer: `None` until the tagged completion has come, then the
    /// reply. A refused command (`NO`) leaves the session open; anything else that fails
    /// closes it.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<Option<Reply>, Problems> {
        if self.pending.is_none() {
            return Err(self.broken(problem(
                codes::PROTOCOL,
                "the IMAP server sent data with no command outstanding",
            )));
        }
        self.reader.feed(bytes);
        loop {
            let raw = match self.reader.next() {
                Ok(Some(raw)) => raw,
                Ok(None) => return Ok(None),
                Err(p) => return Err(self.broken(p)),
            };
            let Some(pending) = self.pending.as_mut() else {
                return Ok(None);
            };
            pending.bytes = pending.bytes.saturating_add(raw.wire_len());
            pending.responses += 1;
            let max = if matches!(pending.request, Request::List { .. }) {
                MAX_LIST_BYTES
            } else {
                MAX_COMMAND_BYTES
            };
            let over = pending.bytes > max || pending.responses > MAX_RESPONSES;
            let logout = matches!(pending.request, Request::Logout);
            let tag = pending.tag.clone();
            if over {
                return Err(self.broken(problem(
                    codes::PROTOCOL,
                    "the IMAP response exceeds the import limit",
                )));
            }
            let response = parse::parse(raw).map_err(|p| self.broken(p))?;
            match response {
                Response::Tagged { tag: got, status } => {
                    if got != tag {
                        return Err(self.broken(problem(
                            codes::PROTOCOL,
                            "the IMAP server answered an unknown command",
                        )));
                    }
                    let Some(done) = self.pending.take() else {
                        return Ok(None);
                    };
                    return self.complete(done, status).map(Some);
                }
                Response::Continuation => {
                    return Err(self.broken(problem(
                        codes::PROTOCOL,
                        "the IMAP server asked for a continuation",
                    )));
                }
                Response::Untagged(Untagged::Status(s)) if s.status == Status::Bye && !logout => {
                    let code = rejection(&s.text, codes::TRANSIENT);
                    return Err(self.broken(problem(code, "the IMAP server closed the connection")));
                }
                Response::Untagged(u) => {
                    if let Some(p) = self.pending.as_mut() {
                        p.untagged.push(u);
                    }
                }
            }
        }
    }

    fn complete(
        &mut self,
        done: Pending,
        status: parse::StatusResponse,
    ) -> Result<Reply, Problems> {
        let Pending {
            request, untagged, ..
        } = done;
        match status.status {
            Status::Ok => {}
            Status::No => {
                let text = status
                    .code
                    .as_ref()
                    .map(|c| format!("[{}] {}", c.name, status.text))
                    .unwrap_or(status.text);
                let (fallback, what) = match &request {
                    Request::Login { .. } => (codes::AUTH, "the IMAP login was refused"),
                    Request::StartTls => (codes::TLS, "the IMAP server refused STARTTLS"),
                    Request::Examine { .. } => (codes::MAILBOX, "the mailbox could not be opened"),
                    Request::Logout => return Ok(Reply::Done),
                    _ => (codes::TRANSIENT, "the IMAP server refused the command"),
                };
                return Err(problem(rejection(&text, fallback), what));
            }
            _ => {
                return Err(self.broken(problem(
                    codes::PROTOCOL,
                    format!("the IMAP server called the {} command bad", request.op()),
                )));
            }
        }
        match request {
            Request::StartTls => {
                if !self.reader.is_empty() {
                    return Err(self.broken(problem(
                        codes::TLS,
                        "the IMAP server sent data before the TLS handshake",
                    )));
                }
                Ok(Reply::Done)
            }
            Request::Login { .. } => {
                if let Some(code) = status.code.filter(|c| c.name == "CAPABILITY") {
                    self.capabilities =
                        parse::capabilities(code.value.unwrap_or_default().as_bytes());
                }
                Ok(Reply::Done)
            }
            Request::Logout => {
                self.state = State::Broken;
                self.selected = None;
                Ok(Reply::Done)
            }
            Request::Capability => {
                let mut found = Vec::new();
                for u in untagged {
                    if let Untagged::Capability(c) = u {
                        found.extend(c);
                    }
                }
                self.capabilities.clone_from(&found);
                Ok(Reply::Capabilities {
                    capabilities: found,
                })
            }
            Request::List { .. } => {
                let mut mailboxes = Vec::new();
                for u in untagged {
                    if let Untagged::List(entry) = u {
                        let m = mailbox(&entry).map_err(|p| self.broken(p))?;
                        if !mailboxes.iter().any(|b: &Mailbox| b.raw == m.raw) {
                            mailboxes.push(m);
                        }
                    }
                }
                Ok(Reply::Listed { mailboxes })
            }
            Request::Examine { mailbox } => {
                let (mut exists, mut uid_validity, mut uid_next) = (None, None, None);
                for u in untagged {
                    match u {
                        Untagged::Exists(n) => exists = Some(n),
                        Untagged::Status(s) if s.status == Status::Ok => {
                            // The last report wins; a malformed one counts as none.
                            if let Some(code) = s.code {
                                match code.name.as_str() {
                                    "UIDVALIDITY" => uid_validity = Some(code.number()),
                                    "UIDNEXT" => uid_next = Some(code.number()),
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
                let missing = |name: &str| {
                    problem(
                        codes::PROTOCOL,
                        format!("the IMAP server did not report {name}"),
                    )
                };
                let reply = Reply::Examined {
                    exists: exists.ok_or_else(|| missing("EXISTS"))?,
                    uid_validity: uid_validity
                        .flatten()
                        .ok_or_else(|| missing("UIDVALIDITY"))?,
                    uid_next: uid_next.flatten().ok_or_else(|| missing("UIDNEXT"))?,
                };
                self.selected = Some(mailbox);
                Ok(reply)
            }
            Request::Search { first, last } => {
                let mut uids = Vec::new();
                for u in untagged {
                    if let Untagged::Search(found) = u {
                        if found.iter().any(|uid| !(first..=last).contains(uid)) {
                            return Err(self.broken(parse::search_out_of_range()));
                        }
                        uids.extend(found);
                    }
                }
                uids.sort_unstable();
                uids.dedup();
                if uids.len() > UID_WINDOW as usize {
                    return Err(self.broken(problem(
                        codes::PROTOCOL,
                        "the IMAP search found more UIDs than its window holds",
                    )));
                }
                Ok(Reply::Found { uids })
            }
            Request::Size { uid } => {
                let size = untagged.into_iter().find_map(|u| match u {
                    Untagged::Fetch(f) if f.uid == Some(uid) => f.size,
                    _ => None,
                });
                match size {
                    None => Err(problem(
                        codes::DISAPPEARED,
                        "the message is gone since it was listed",
                    )),
                    Some(0) => Err(problem(
                        codes::PROTOCOL,
                        "the IMAP server did not report a positive message size",
                    )),
                    Some(size) => Ok(Reply::Sized { uid, size }),
                }
            }
            Request::Fetch { uid, offset, len } => {
                let body = untagged.into_iter().find_map(|u| match u {
                    Untagged::Fetch(f) if f.uid == Some(uid) => f.body,
                    _ => None,
                });
                match body {
                    None => Err(problem(
                        codes::DISAPPEARED,
                        "the message is gone since it was listed",
                    )),
                    Some(b) => match b.data {
                        Some(data) if b.origin == Some(offset) && data.len() as u64 == len => {
                            Ok(Reply::Fetched { uid, offset, data })
                        }
                        _ => Err(problem(
                            codes::TRANSIENT,
                            "the IMAP server returned an incomplete message",
                        )),
                    },
                }
            }
        }
    }
}
