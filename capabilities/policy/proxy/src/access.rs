//! Which bearer reaches which path, which host serves which path, and the audit line.

use serde::{Deserialize, Serialize};
use serde_json::json;

/// What every proxy credential starts with.
pub const CREDENTIAL_PREFIX: &str = "pgn_px_";

/// Whether `path` holds an encoded separator or dot, a backslash, or a dot segment.
fn suspicious(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.contains("%2f")
        || lower.contains("%5c")
        || lower.contains("%2e")
        || path.contains('\\')
        || path.split('/').any(|seg| seg == ".." || seg == ".")
}

/// Whether a bearer token of `kind` may reach raw `path`: a `proxy` token only the proxies
/// under `/git/` and `/cf/`, an `access` token only `/mcp`, any other kind nothing. No kind
/// reaches a path with an encoded separator or dot, a backslash, or a dot segment.
pub fn reaches(kind: &str, path: &str) -> bool {
    if suspicious(path) {
        return false;
    }
    match kind {
        "proxy" => path.starts_with("/git/") || path.starts_with("/cf/"),
        "access" => path == "/mcp",
        _ => false,
    }
}

/// Whether a request for `path` on `host` is served, when the proxies have `proxy_host` to
/// themselves: there, only the proxies and `/health`; anywhere else, everything but the
/// proxies. So the credential a cloud session's network proxy adds for the proxy host never
/// reaches the platform's other paths, and the proxies never answer on its other hosts.
pub fn host_serves(host: &str, proxy_host: &str, path: &str) -> bool {
    let proxied = path.starts_with("/git/") || path.starts_with("/cf/");
    if host.eq_ignore_ascii_case(proxy_host) {
        proxied || path == "/health"
    } else {
        !proxied
    }
}

/// What came of a proxied request.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// Sent on.
    Forwarded,
    /// Refused before anything was sent on.
    Refused,
    /// Sent on, or about to be, and it failed.
    Failed,
    /// Refused as rate limited, and answered with an answer the proxy remembered.
    Replayed,
}

/// One proxied request, for the audit line.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Audit {
    /// `git` or `cf`.
    pub route: String,
    /// The credential's id, never its value or hash.
    #[serde(default)]
    pub token: Option<String>,
    pub method: String,
    /// The request's path; a query string is cut off before it is logged.
    pub path: String,
    pub outcome: Outcome,
    #[serde(default)]
    pub status: Option<u16>,
    /// Why, when refused or failed.
    #[serde(default)]
    pub why: Option<String>,
}

/// `a` as one JSON audit line. It holds the credential's id, never its value, label or the
/// person's name, since logs are kept.
pub fn audit_line(a: &Audit) -> String {
    let path = a.path.split_once('?').map_or(a.path.as_str(), |(p, _)| p);
    json!({
        "audit": "proxy",
        "route": a.route,
        "token": a.token,
        "method": a.method,
        "path": path,
        "outcome": a.outcome,
        "status": a.status,
        "why": a.why,
    })
    .to_string()
}
