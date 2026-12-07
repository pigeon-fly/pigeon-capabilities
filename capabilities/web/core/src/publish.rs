//! A built site as a bucket holds it: every object by key with its SHA-256 ([`Manifest`]),
//! laid out from an [`Output`] and the bytes of its static files ([`lay_out`]), checked before
//! a host writes it ([`Manifest::check`]), and what a publish changes ([`diff`]).
//!
//! Layout: public files at their site path (`index.html`), private ones under
//! [`PRIVATE_PREFIX`], static files at their path. Keys under [`HOST_PREFIX`] are the host's
//! own (its ledger, its console) and never part of a publish.

use std::collections::BTreeMap;

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::model::{Output, PRIVATE_PREFIX};

/// The prefix a host keeps for itself in a site's bucket.
pub const HOST_PREFIX: &str = "_pigeon/";

/// The type a manifest's digest is taken as.
pub const MANIFEST_DIGEST: &str = "space.site.manifest";

fn problem(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(crate::codes::PUBLISH, message))
}

/// One object of a publish.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Hex SHA-256 of its bytes: also where a host stages it.
    pub sha256: String,
    pub size: u64,
    pub content_type: String,
    pub cache_control: String,
}

/// Every object a publish holds, by key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub template: String,
    pub version: String,
    /// The site output's own digest.
    pub output: String,
    pub objects: BTreeMap<String, Entry>,
    /// The bucket a publish wrote it to, as the host keeps it; none in a build, and none in a
    /// manifest kept before hosts wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<String>,
}

impl Manifest {
    /// Its digest, taken as [`MANIFEST_DIGEST`].
    pub fn digest(&self) -> String {
        pigeon_kit::Digest::of_typed(MANIFEST_DIGEST, self)
            .map(|d| d.to_string())
            .unwrap_or_default()
    }

    /// Whether every key is one a publish may write (not the host's own, no `.` or `..`
    /// segment, not absolute, no backslash) and every object names a SHA-256.
    pub fn check(&self) -> Result<(), Problems> {
        for (k, e) in &self.objects {
            if k.is_empty()
                || k.starts_with(HOST_PREFIX)
                || k.starts_with('/')
                || k.split('/').any(|s| s == ".." || s == ".")
                || k.contains('\\')
            {
                return Err(problem(format!(
                    "the manifest writes `{k}`, which a publish may not"
                )));
            }
            if !is_sha256(&e.sha256) {
                return Err(problem(format!("`{k}` has no SHA-256")));
            }
        }
        Ok(())
    }
}

/// Whether `s` is 64 lowercase hex digits.
pub fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// What a publish changes: keys to put (new or changed) and keys to delete (in the last
/// manifest, gone now). Never a key under [`HOST_PREFIX`].
pub fn diff(old: Option<&Manifest>, new: &Manifest) -> (Vec<String>, Vec<String>) {
    let put = new
        .objects
        .iter()
        .filter(|(k, e)| old.and_then(|o| o.objects.get(*k)) != Some(*e))
        .map(|(k, _)| k.clone())
        .collect();
    let delete = old
        .map(|o| {
            o.objects
                .keys()
                .filter(|k| !new.objects.contains_key(*k) && !k.starts_with(HOST_PREFIX))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    (put, delete)
}

/// What a publish to `bucket` changes. As [`diff`] when `old` was published there; else every
/// object is put, since `bucket` may hold none of them (a site moved to another bucket, or a
/// manifest that does not say where it went), and what `old` had that the build has not is
/// still deleted, which is harmless where it is absent.
pub fn diff_to(old: Option<&Manifest>, new: &Manifest, bucket: &str) -> (Vec<String>, Vec<String>) {
    let (put, delete) = diff(old, new);
    if old.is_some_and(|o| o.bucket.as_deref() != Some(bucket)) {
        return (new.objects.keys().cloned().collect(), delete);
    }
    (put, delete)
}

/// The content type of a static file, by its extension.
pub fn static_content_type(key: &str) -> &'static str {
    let ext = key.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("txt") => "text/plain; charset=utf-8",
        Some("xml") => "application/xml; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("pdf") => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// `output` as bucket objects: the manifest and every object's bytes. `statics` holds the
/// bytes of each of `output.statics`, by its path (the host reads them); they are served with
/// `static_cache`.
pub fn lay_out(
    output: &Output,
    statics: &BTreeMap<String, Vec<u8>>,
    static_cache: &str,
) -> Result<(Manifest, BTreeMap<String, Vec<u8>>), Problems> {
    let mut objects = BTreeMap::new();
    let mut bytes = BTreeMap::new();
    let mut add = |key: String, b: Vec<u8>, content_type: &str, cache: &str| {
        if key.starts_with(HOST_PREFIX) {
            return Err(problem(format!(
                "the site writes {key}, under the host's own prefix"
            )));
        }
        objects.insert(
            key.clone(),
            Entry {
                sha256: sha256_hex(&b),
                size: b.len() as u64,
                content_type: content_type.to_owned(),
                cache_control: cache.to_owned(),
            },
        );
        bytes.insert(key, b);
        Ok(())
    };
    for (path, f) in &output.files {
        add(
            Output::stored_path(path, false),
            f.body.clone().into_bytes(),
            &f.content_type,
            &f.cache_control,
        )?;
    }
    for (path, f) in &output.private {
        add(
            Output::stored_path(path, true),
            f.body.clone().into_bytes(),
            &f.content_type,
            &f.cache_control,
        )?;
    }
    for path in &output.statics {
        let b = statics
            .get(path)
            .ok_or_else(|| problem(format!("static/{path} was not read")))?;
        add(
            path.clone(),
            b.clone(),
            static_content_type(path),
            static_cache,
        )?;
    }
    Ok((
        Manifest {
            template: output.template.clone(),
            version: output.version.clone(),
            output: output.digest.clone(),
            objects,
            bucket: None,
        },
        bytes,
    ))
}

/// Where a key of a publish is written out locally: `private/…` for a private object,
/// `public/…` for the rest.
pub fn local_path(key: &str) -> String {
    match key.strip_prefix(PRIVATE_PREFIX) {
        Some(k) => format!("private/{k}"),
        None => format!("public/{key}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::File;

    fn e(s: &str) -> Entry {
        Entry {
            sha256: s.into(),
            size: 1,
            content_type: "text/plain".into(),
            cache_control: "x".into(),
        }
    }

    #[test]
    fn a_diff_puts_changes_and_deletes_only_what_is_gone() {
        let old = Manifest {
            objects: BTreeMap::from([
                ("a".into(), e("1")),
                ("b".into(), e("2")),
                ("_pigeon/x".into(), e("3")),
            ]),
            ..Default::default()
        };
        let new = Manifest {
            objects: BTreeMap::from([("a".into(), e("1")), ("c".into(), e("4"))]),
            ..Default::default()
        };
        assert_eq!(diff(Some(&old), &new), (vec!["c".into()], vec!["b".into()]));
        assert_eq!(diff(None, &new).0.len(), 2);
    }

    #[test]
    fn a_publish_to_another_bucket_puts_everything() {
        let old = |bucket: Option<&str>| Manifest {
            objects: BTreeMap::from([("a".into(), e("1")), ("b".into(), e("2"))]),
            bucket: bucket.map(str::to_owned),
            ..Default::default()
        };
        let new = Manifest {
            objects: BTreeMap::from([("a".into(), e("1")), ("c".into(), e("4"))]),
            ..Default::default()
        };
        let here = old(Some("site-a"));
        assert_eq!(
            diff_to(Some(&here), &new, "site-a"),
            (vec!["c".into()], vec!["b".into()])
        );
        let everything = (vec!["a".into(), "c".into()], vec!["b".into()]);
        assert_eq!(
            diff_to(Some(&old(Some("site-b"))), &new, "site-a"),
            everything
        );
        assert_eq!(diff_to(Some(&old(None)), &new, "site-a"), everything);
        assert_eq!(diff_to(None, &new, "site-a").0.len(), 2);
    }

    #[test]
    fn a_manifest_writes_only_the_sites_keys() {
        let ok = "0".repeat(64);
        let m = |k: &str| Manifest {
            objects: BTreeMap::from([(k.to_owned(), e(&ok))]),
            ..Default::default()
        };
        assert!(m("index.html").check().is_ok());
        for bad in ["_pigeon/ledger.json", "a/../b", "./a", "/x", "a\\b", ""] {
            assert!(m(bad).check().is_err(), "{bad}");
        }
        let no_hash = Manifest {
            objects: BTreeMap::from([("a".into(), e("zz"))]),
            ..Default::default()
        };
        assert_eq!(
            no_hash
                .check()
                .expect_err("refused")
                .codes()
                .into_iter()
                .map(|c| c.to_string())
                .collect::<Vec<_>>(),
            ["web.publish"]
        );
    }

    #[test]
    fn an_output_lays_out_with_its_statics_and_digests_the_same_twice() {
        let output = Output {
            files: BTreeMap::from([("index.html".into(), File::public("<p>hi</p>", "text/html"))]),
            private: BTreeMap::from([("notes.html".into(), File::private("n", "text/html"))]),
            statics: vec!["icon.svg".into()],
            template: "site@1".into(),
            version: "0.2.0".into(),
            digest: String::new(),
        }
        .sealed();
        let statics = BTreeMap::from([("icon.svg".to_owned(), b"<svg/>".to_vec())]);
        let (m, bytes) = lay_out(&output, &statics, "public, max-age=60").expect("laid out");
        assert_eq!(
            m.objects.keys().map(String::as_str).collect::<Vec<_>>(),
            ["_private/notes.html", "icon.svg", "index.html"]
        );
        assert_eq!(m.objects["icon.svg"].content_type, "image/svg+xml");
        assert_eq!(m.objects["icon.svg"].cache_control, "public, max-age=60");
        assert_eq!(m.objects["index.html"].sha256, sha256_hex(b"<p>hi</p>"));
        assert_eq!(bytes["icon.svg"], b"<svg/>");
        assert!(m.check().is_ok());
        let (again, _) = lay_out(&output, &statics, "public, max-age=60").expect("again");
        assert_eq!(m.digest(), again.digest());
        assert!(m.digest().starts_with("v1:"));

        assert!(
            lay_out(&output, &BTreeMap::new(), "x").is_err(),
            "a static unread"
        );
        assert_eq!(local_path("_private/notes.html"), "private/notes.html");
        assert_eq!(local_path("index.html"), "public/index.html");
    }
}
