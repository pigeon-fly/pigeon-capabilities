//! Serving a published site from its bucket: the inverse of [`lay_out`](crate::publish::lay_out).
//! A path `web.routes` answers with `Serve` names one object: a page at its file
//! ([`model::file_of`](crate::model::file_of)), anything else at its path. A path without a
//! slash whose last segment has no extension may name a directory, redirected to with its
//! slash when its index exists. Private files (under [`PRIVATE_PREFIX`]) and a host's own
//! objects (under `_pigeon/`) are never served from here, nor a key that leaves the site.
//! Moved from the hosts' own Workers (plan.md, "H: hosts as data", H1).

use crate::model::{PRIVATE_PREFIX, file_of};

/// The site's 404 page.
pub const NOT_FOUND_PAGE: &str = "404.html";

/// A path without its slash that may name a directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Directory {
    /// The key of its index file.
    pub key: String,
    /// Where to redirect: the path with a slash, and its query.
    pub location: String,
}

/// The object a served path reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Object {
    pub key: String,
    /// When `key` is missing: the directory it may name.
    pub index: Option<Directory>,
}

fn bad_key(key: &str) -> bool {
    key.starts_with(PRIVATE_PREFIX)
        || key.starts_with("_pigeon/")
        || key.split('/').any(|s| s == ".." || s == ".")
        || key.contains('\\')
}

/// Decodes `%XX` escapes; `None` when one is broken or the result is not UTF-8.
pub fn decode(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = path.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The object the served path `rel` (with its `?query`) reads; none when it names nothing
/// that may be served (a broken escape, an empty key, a private or reserved key, a key that
/// leaves the site).
pub fn object(rel: &str) -> Option<Object> {
    let (bare, query) = match rel.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (rel, None),
    };
    let bare = bare.split('#').next().unwrap_or("/");
    let bare = decode(bare)?;
    if bare.ends_with('/') {
        let key = file_of(&bare);
        return (!bad_key(&key)).then_some(Object { key, index: None });
    }
    let key = bare.trim_start_matches('/').to_owned();
    if key.is_empty() || bad_key(&key) {
        return None;
    }
    let last = key.rsplit('/').next().unwrap_or("");
    let index = (!last.contains('.')).then(|| Directory {
        key: format!("{key}/index.html"),
        location: match query {
            Some(q) => format!("{bare}/?{q}"),
            None => format!("{bare}/"),
        },
    });
    Some(Object { key, index })
}

/// The content type of a key served, when the object carries none.
pub fn content_type(key: &str) -> &'static str {
    let ext = key.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("xml") => "application/xml; charset=utf-8",
        Some("txt") => "text/plain; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("pdf") => "application/pdf",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    fn key(rel: &str) -> Option<String> {
        object(rel).map(|o| o.key)
    }

    #[test]
    fn a_page_is_its_file_and_a_file_its_path() {
        assert_eq!(key("/"), Some("index.html".into()));
        assert_eq!(key("/story/"), Some("story/index.html".into()));
        assert_eq!(
            key("/story/photo.webp?x=1"),
            Some("story/photo.webp".into())
        );
        assert_eq!(key("/a%20b.txt"), Some("a b.txt".into()));
    }

    #[test]
    fn a_path_without_a_slash_may_be_a_directory() {
        let o = object("/story?a=1").unwrap();
        assert_eq!(o.key, "story");
        assert_eq!(
            o.index,
            Some(Directory {
                key: "story/index.html".into(),
                location: "/story/?a=1".into()
            })
        );
        assert_eq!(object("/robots.txt").unwrap().index, None);
    }

    #[test]
    fn nothing_private_reserved_or_outside_is_served() {
        for rel in [
            "/_private/a.html",
            "/_pigeon/leases.json",
            "/a/../b",
            "/a/./b",
            "/a\\b",
            "/%2e%2e/x",
            "/%zz",
            "/%ff",
            "",
        ] {
            assert_eq!(key(rel), None, "{rel}");
        }
        assert_eq!(decode("%41b"), Some("Ab".into()));
    }

    #[test]
    fn content_types_by_extension() {
        assert_eq!(content_type("a/B.HTML"), "text/html; charset=utf-8");
        assert_eq!(content_type("v.mp4"), "video/mp4");
        assert_eq!(content_type("noext"), "application/octet-stream");
    }
}
