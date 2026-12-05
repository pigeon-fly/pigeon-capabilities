//! Requests and answers as values: what a host's transport sends to
//! `https://api.cloudflare.com/client/v4` and hands back. A transport adds the token's
//! `Authorization` header and nothing else; it never sees a call's meaning.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use pigeon_kit::Problems;
use sha2::{Digest as _, Sha256};

/// The API's base URL; a [`Request`]'s path goes after it.
pub const BASE: &str = "https://api.cloudflare.com/client/v4";

/// An API token. It never prints: `Debug` shows a placeholder and there is no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    pub fn new(s: impl Into<String>) -> Self {
        Token(s.into())
    }

    /// The value, for a transport's `Authorization` header only.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Whether it holds nothing (a run that needs no token).
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(…)")
    }
}

/// A secret value to send (a Worker secret). It never prints, and leaves only in a request's
/// body ([`crate::Account::put_secret`]).
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Self {
        Secret(s.into())
    }

    pub(crate) fn value(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Delete => "DELETE",
        }
    }
}

/// One part of a multipart body.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    pub filename: Option<String>,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// A request body.
#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    None,
    Json(serde_json::Value),
    Bytes {
        bytes: Vec<u8>,
        headers: Vec<(String, String)>,
    },
    /// A transport that sends bytes encodes it with [`multipart`]; one with a form type of its
    /// own (reqwest's) may build that instead.
    Multipart(Vec<Part>),
}

/// One request: a method, a path under [`BASE`] (with its query) and a body.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub method: Method,
    pub path: String,
    pub body: Body,
}

impl Request {
    pub fn new(method: Method, path: impl Into<String>, body: Body) -> Self {
        Request {
            method,
            path: path.into(),
            body,
        }
    }

    /// `METHOD path`, the account id redacted ([`redact`]): what a message may name.
    pub fn what(&self) -> String {
        format!("{} {}", self.method.as_str(), redact(&self.path))
    }
}

/// One answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Response {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Response {
            status,
            body: body.into(),
        }
    }
}

const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');
const KEY: &AsciiSet = &SEGMENT.remove(b'/');

/// One path segment, escaped.
pub fn seg(s: &str) -> String {
    utf8_percent_encode(s, SEGMENT).to_string()
}

/// An object key, escaped (its slashes kept).
pub fn key(s: &str) -> String {
    utf8_percent_encode(s, KEY).to_string()
}

/// A path as it may be printed: the account id replaced (`<account>`).
pub fn redact(path: &str) -> String {
    let mut out = String::new();
    let mut parts = path.split('/').peekable();
    let mut first = true;
    while let Some(p) = parts.next() {
        if !first {
            out.push('/');
        }
        first = false;
        out.push_str(p);
        if p == "accounts" && parts.peek().is_some() {
            parts.next();
            out.push_str("/<account>");
        }
    }
    out
}

fn holds(bytes: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && bytes.windows(needle.len()).any(|w| w == needle)
}

/// A boundary none of `parts` holds: from a hash of the parts, salted until it is absent.
/// Never a fixed string: a Worker that uploads itself would carry it in its own module.
pub fn boundary_for(parts: &[Part]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.name.as_bytes());
        h.update((p.bytes.len() as u64).to_be_bytes());
        h.update(&p.bytes);
    }
    let seed = h.finalize();
    let mut salt: u32 = 0;
    loop {
        let mut s = Sha256::new();
        s.update(seed);
        s.update(salt.to_be_bytes());
        let b = format!("pigeon-{}", &hex::encode(s.finalize())[..40]);
        if !parts.iter().any(|p| holds(&p.bytes, b.as_bytes())) {
            return b;
        }
        salt = salt.wrapping_add(1);
    }
}

/// A multipart body's `content-type` and bytes, for a transport that sends bytes (a Worker's
/// `fetch`). The boundary is made for the parts ([`boundary_for`]).
pub fn multipart(parts: &[Part]) -> Result<(String, Vec<u8>), Problems> {
    let boundary = boundary_for(parts);
    let mut out = Vec::new();
    for p in parts {
        if p.name.contains(['"', '\r', '\n']) {
            return Err(crate::invalid("a part's name cannot be sent"));
        }
        out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        let disposition = match &p.filename {
            Some(f) if !f.contains(['"', '\r', '\n']) => {
                format!("form-data; name=\"{}\"; filename=\"{f}\"", p.name)
            }
            Some(_) => return Err(crate::invalid("a part's file name cannot be sent")),
            None => format!("form-data; name=\"{}\"", p.name),
        };
        out.extend_from_slice(
            format!(
                "Content-Disposition: {disposition}\r\nContent-Type: {}\r\n\r\n",
                p.content_type
            )
            .as_bytes(),
        );
        out.extend_from_slice(&p.bytes);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Ok((format!("multipart/form-data; boundary={boundary}"), out))
}
