//! Hostnames, paths, redirect targets and who may enter: the small parsers the table's checks
//! use (from the platform's `instances/record.rs`: `label`, `dns_name`, `redirect_target`).

use std::fmt;

use serde::{Deserialize, Serialize};

/// A DNS label of 1 to 63 lowercase letters, digits and inner dashes.
pub fn label(s: &str) -> bool {
    (1..=63).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

/// A lowercase DNS name of at least two labels.
pub fn dns_name(s: &str) -> bool {
    (1..=253).contains(&s.len()) && s.split('.').count() >= 2 && s.split('.').all(label)
}

/// Whether `host` is `zone` or a name under it.
pub fn in_zone(host: &str, zone: &str) -> bool {
    host == zone
        || host
            .strip_suffix(zone)
            .is_some_and(|rest| rest.ends_with('.') && rest.len() > 1)
}

/// A request's host as the table keys it: lowercase, no port, no trailing dot.
pub fn normal_host(host: &str) -> String {
    let h = host.trim().trim_end_matches('.');
    let h = match h.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => h,
    };
    h.to_ascii_lowercase()
}

/// Labels that are never lent: they mean something on every zone.
pub const RESERVED_LABELS: &[&str] = &[
    "www", "mail", "mx", "api", "app", "console", "admin", "login", "auth", "oauth", "id", "sso",
    "status", "cdn",
];

/// Paths no route may take: the Worker's own. `/.well-known/` (ACME, WebAuthn, security.txt)
/// and `/_pigeon/` (visitor sign-in and the origin check).
pub const RESERVED_PATHS: &[&str] = &["/.well-known/", "/_pigeon/"];

/// The path the console's calls go to when it is mounted on a path.
pub const CONSOLE_API: &str = "/api/";

/// A route or access path, checked: starts with `/`, no empty, `.` or `..` segment, no query
/// or fragment; written as a directory, `/blog/`. `None` when it is not one.
pub fn dir_path(s: &str) -> Option<String> {
    if !s.starts_with('/') || s.contains(['?', '#', '\\']) || s.chars().any(char::is_whitespace) {
        return None;
    }
    let inner = s.trim_matches('/');
    if inner.is_empty() {
        return Some("/".into());
    }
    if inner
        .split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return None;
    }
    Some(format!("/{inner}/"))
}

/// Whether request path `path` is at or under directory `dir` (`/blog/` holds `/blog`,
/// `/blog/` and `/blog/x`, not `/blogs`).
pub fn under(path: &str, dir: &str) -> bool {
    dir == "/" || path.starts_with(dir) || path == dir.trim_end_matches('/')
}

/// Checks a redirect's `to`: an `https://` URL with a valid host, no user, query or fragment,
/// and no `..`. Answers its host, or why it is not one.
pub(crate) fn redirect_target(to: &str) -> Result<String, &'static str> {
    let rest = to
        .strip_prefix("https://")
        .ok_or("must start with https://")?;
    if to.len() > 2048 {
        return Err("must be at most 2048 characters long");
    }
    if to
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>' | '\\'))
    {
        return Err("must not contain spaces, quotes, angle brackets or backslashes");
    }
    if to.contains(['?', '#']) {
        return Err("must not have a query or a fragment");
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    if authority.contains('@') {
        return Err("must not name a user");
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    let host = host.to_ascii_lowercase();
    if !dns_name(&host) {
        return Err("names a host that is not a valid DNS name");
    }
    if let Some(p) = port
        && (p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("has a port that is not a number");
    }
    if path.split('/').any(|seg| seg == "..") {
        return Err("must not have .. in its path");
    }
    Ok(host)
}

/// Who may enter a private path (open question 22, decided: the space's members, invited
/// visitors, and named groups of them; people of federated spaces are invited as visitors,
/// since a share grants tools, not entry).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Who {
    /// The space's members, whatever their role.
    Members,
    /// An invited visitor with a passkey on the path's host.
    Visitor(String),
    /// A named group of members and visitors.
    Group(String),
}

fn ident(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
}

impl Who {
    /// Parses `members`, `visitor:<id>` or `group:<name>`, or `web.routes.who` saying why not.
    pub fn parse(s: &str) -> Result<Who, pigeon_kit::Problems> {
        Self::parse_why(s).map_err(|why| {
            pigeon_kit::Problems::one(
                pigeon_kit::Problem::error(crate::codes::WHO, why).with("who", s),
            )
        })
    }

    pub(crate) fn parse_why(s: &str) -> Result<Who, String> {
        match s.split_once(':') {
            None if s == "members" => Ok(Who::Members),
            Some(("visitor", id)) if ident(id) => Ok(Who::Visitor(id.to_owned())),
            Some(("group", name)) if ident(name) => Ok(Who::Group(name.to_owned())),
            Some(("space", _)) => Err(format!(
                "`{s}`: people of another space are invited as visitors (`visitor:<id>`); a share grants tools, not entry"
            )),
            _ => Err(format!(
                "`{s}` is not `members`, `visitor:<id>` or `group:<name>` (lowercase letters, digits, - and _)"
            )),
        }
    }
}

impl fmt::Display for Who {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Who::Members => f.write_str("members"),
            Who::Visitor(id) => write!(f, "visitor:{id}"),
            Who::Group(g) => write!(f, "group:{g}"),
        }
    }
}

impl TryFrom<String> for Who {
    type Error = String;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        Who::parse_why(&s)
    }
}

impl From<Who> for String {
    fn from(w: Who) -> String {
        w.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_and_paths() {
        assert!(in_zone("www.example.test", "example.test"));
        assert!(in_zone("example.test", "example.test"));
        assert!(!in_zone("badexample.test", "example.test"));
        assert_eq!(normal_host("Example.TEST:443"), "example.test");
        assert_eq!(normal_host("example.test."), "example.test");
        assert_eq!(dir_path("/blog").as_deref(), Some("/blog/"));
        assert_eq!(dir_path("/"), Some("/".into()));
        assert_eq!(dir_path("/a/../b"), None);
        assert_eq!(dir_path("blog"), None);
        assert!(under("/blog", "/blog/"));
        assert!(under("/blog/x/", "/blog/"));
        assert!(!under("/blogs/", "/blog/"));
    }

    #[test]
    fn redirect_targets() {
        assert_eq!(
            redirect_target("https://example.test").as_deref(),
            Ok("example.test")
        );
        assert!(redirect_target("http://example.test").is_err());
        assert!(redirect_target("https://example.test/?q").is_err());
        assert!(redirect_target("https://user@example.test").is_err());
    }

    #[test]
    fn who() {
        assert_eq!(Who::parse("members"), Ok(Who::Members));
        assert_eq!(
            Who::parse("visitor:person-c"),
            Ok(Who::Visitor("person-c".into()))
        );
        assert!(Who::parse("space:tenant-a").is_err());
        assert!(Who::parse("everyone").is_err());
    }
}
