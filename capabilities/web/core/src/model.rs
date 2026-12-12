//! The site model, as data: a repository in, pages and entries in between, rendered files out.
//! A template reads a [`Repo`] and answers an [`Output`]; the host stores the files and serves
//! them. Static files are seen by path only, never by their bytes.

use std::collections::{BTreeMap, BTreeSet};

use pigeon_kit::Digest;
use serde::{Deserialize, Serialize};

use crate::date::Date;
use crate::image::ImageFacts;

/// Where the host keeps private files: a separate prefix it serves only after the visitor's
/// passkey check (design.md, "Private paths").
pub const PRIVATE_PREFIX: &str = "_private/";

/// A site's repository, as the template reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repo {
    /// Text files the template reads, by repository path: `.pigeon/site.toml`,
    /// `content/**`.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    /// Paths under `static/`, relative to it (`img/mark.svg`), served at `/img/mark.svg`.
    #[serde(default)]
    pub statics: BTreeSet<String>,
    /// What the host read from the pictures among `statics` ([`crate::image::facts`]), by the
    /// same path: their size and whether they carry a GPS location. A picture missing here is
    /// drawn without a size and not checked for a location.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub images: BTreeMap<String, ImageFacts>,
}

impl Repo {
    /// A file's text.
    pub fn file(&self, path: &str) -> Option<&str> {
        self.files.get(path).map(String::as_str)
    }
}

/// One entry of a collection: a Markdown file, parsed and rendered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Its collection's key, such as `posts`.
    pub collection: String,
    /// Its repository path.
    pub file: String,
    pub slug: String,
    /// Its site path, from the collection's permalink.
    pub path: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<Date>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<Date>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// The body as HTML.
    pub html: String,
    /// The body's text, shortened, for lists and search.
    pub summary: String,
    /// Under a private path: kept out of every public file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
    /// `unlisted = true` in its front matter: built at its path, but in no list.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unlisted: bool,
}

impl Entry {
    /// Whether lists may name it: the collection's list, posts blocks, year groups, tag pages,
    /// a timeline's posts, feeds, the sitemap and the search index. An unlisted entry is not;
    /// its own page is still built and public.
    pub fn listed(&self) -> bool {
        !self.unlisted
    }

    /// When it was last changed: `updated`, else `date`.
    pub fn changed(&self) -> Option<&Date> {
        self.updated.as_ref().or(self.date.as_ref())
    }
}

/// Newest first, ties and undated by path: the order lists and feeds use.
pub fn newest_first(entries: &mut [Entry]) {
    let instant = |e: &Entry| e.date.as_ref().map(Date::instant);
    entries.sort_by(|a, b| {
        instant(b)
            .cmp(&instant(a))
            .then_with(|| a.path.cmp(&b.path))
    });
}

/// A rendered file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    pub body: String,
    pub content_type: String,
    /// The `Cache-Control` the host sends: `private, no-store` for private files.
    pub cache_control: String,
}

impl File {
    pub const HTML: &'static str = "text/html; charset=utf-8";
    pub const CSS: &'static str = "text/css; charset=utf-8";
    pub const JS: &'static str = "text/javascript; charset=utf-8";
    pub const XML: &'static str = "application/xml; charset=utf-8";
    pub const ATOM: &'static str = "application/atom+xml; charset=utf-8";
    pub const RSS: &'static str = "application/rss+xml; charset=utf-8";
    pub const JSON: &'static str = "application/json";
    pub const TEXT: &'static str = "text/plain; charset=utf-8";

    /// A public file.
    pub fn public(body: impl Into<String>, content_type: &str) -> File {
        File {
            body: body.into(),
            content_type: content_type.to_owned(),
            cache_control: "public, max-age=300".into(),
        }
    }

    /// A private file: never cached by others.
    pub fn private(body: impl Into<String>, content_type: &str) -> File {
        File {
            body: body.into(),
            content_type: content_type.to_owned(),
            cache_control: "private, no-store".into(),
        }
    }
}

/// A built site: what the host stores and serves.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Output {
    /// Public files by site path without the leading slash (`index.html`,
    /// `blog/posts/hi/index.html`, `sitemap.xml`).
    pub files: BTreeMap<String, File>,
    /// Private files by site path; the host stores each under [`PRIVATE_PREFIX`] and serves it
    /// only after the access check.
    pub private: BTreeMap<String, File>,
    /// Paths under `static/` to serve as they are, at the same path (those in
    /// [`Output::private_statics`] under [`PRIVATE_PREFIX`]). The host reads the bytes of each.
    pub statics: Vec<String>,
    /// Of [`Output::statics`], those only private pages name: the host stores each under
    /// [`PRIVATE_PREFIX`], as it does a private file.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub private_statics: BTreeSet<String>,
    /// The template and its exact version, such as `site@1` and `0.1.0`.
    pub template: String,
    pub version: String,
    /// The digest over every file, public and private, and the static paths.
    pub digest: String,
}

impl Output {
    /// The digest of the files as they are now (`v1:…`). `private_statics` counts only when
    /// there are some, so an output without them digests as before.
    pub fn compute_digest(&self) -> String {
        let mut value = serde_json::json!({
            "files": self.files,
            "private": self.private,
            "statics": self.statics,
            "template": self.template,
            "version": self.version,
        });
        if !self.private_statics.is_empty() {
            value["private_statics"] = serde_json::json!(self.private_statics);
        }
        Digest::of("web.output", &value).to_string()
    }

    /// Fills in [`Output::digest`].
    pub fn sealed(mut self) -> Output {
        self.digest = self.compute_digest();
        self
    }

    /// Where the host stores a file: public ones at their path, private ones under
    /// [`PRIVATE_PREFIX`].
    pub fn stored_path(path: &str, private: bool) -> String {
        if private {
            format!("{PRIVATE_PREFIX}{path}")
        } else {
            path.to_owned()
        }
    }
}

/// The file that serves a site path: `/blog/posts/x/` is `blog/posts/x/index.html`.
pub fn file_of(path: &str) -> String {
    let p = path.trim_matches('/');
    if p.is_empty() {
        "index.html".into()
    } else {
        format!("{p}/index.html")
    }
}

/// `/a/b` as a directory path: `/a/b/`.
pub fn dir_path(path: &str) -> String {
    let p = path.trim_matches('/');
    if p.is_empty() {
        "/".into()
    } else {
        format!("/{p}/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert_eq!(file_of("/"), "index.html");
        assert_eq!(file_of("/blog/posts/x/"), "blog/posts/x/index.html");
        assert_eq!(dir_path("abc"), "/abc/");
        assert_eq!(
            Output::stored_path("abc/index.html", true),
            "_private/abc/index.html"
        );
    }

    #[test]
    fn digests_change_with_files() {
        let mut o = Output::default().sealed();
        let first = o.digest.clone();
        assert!(first.starts_with("v1:"));
        o.files
            .insert("index.html".into(), File::public("x", File::HTML));
        let second = o.compute_digest();
        assert_ne!(second, first);
        o.statics.push("a.png".into());
        let third = o.compute_digest();
        o.private_statics.insert("a.png".into());
        assert_ne!(o.compute_digest(), third);
    }
}
