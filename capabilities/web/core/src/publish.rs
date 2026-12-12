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

/// Whether `content_type` is a page's (HTML).
pub fn is_page(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("text/html"))
}

/// The order a publish writes `put` in: every object that is not a page first, in key order
/// (stylesheets, scripts, images, feeds: what pages name), then the pages, the home page
/// (`index.html`) last. A run that stops partway never serves a page naming an object not yet
/// written. A key `new` does not hold keeps its place among the objects.
pub fn put_order(put: &[String], new: &Manifest) -> Vec<String> {
    let page = |k: &String| new.objects.get(k).is_some_and(|e| is_page(&e.content_type));
    let mut assets: Vec<String> = put.iter().filter(|k| !page(k)).cloned().collect();
    let mut pages: Vec<String> = put.iter().filter(|k| page(k)).cloned().collect();
    assets.sort();
    pages.sort_by_key(|k| (k.as_str() == "index.html", k.clone()));
    assets.extend(pages);
    assets
}

/// What `bucket` holds partway through a publish of `new` over `old` with `landed` written:
/// kept as the manifest while the publish is under way, so a run that stops partway is
/// resumed by [`diff_to`] (only what did not land is put again), not published whole.
///
/// Each key `landed` names has `new`'s object. Every other key has `old`'s object where `old`
/// was published to `bucket`; where it was not, only `old`'s keys `new` drops are kept (to be
/// deleted, harmless where absent), as `bucket` may hold none of the rest. The template,
/// version and output are `old`'s (the site is the old one until the publish ends), `new`'s
/// with no output when there is none.
pub fn landed(old: Option<&Manifest>, new: &Manifest, bucket: &str, landed: &[String]) -> Manifest {
    let here = old.is_some_and(|o| o.bucket.as_deref() == Some(bucket));
    let mut objects: BTreeMap<String, Entry> = old
        .map(|o| {
            o.objects
                .iter()
                .filter(|(k, _)| here || !new.objects.contains_key(*k))
                .map(|(k, e)| (k.clone(), e.clone()))
                .collect()
        })
        .unwrap_or_default();
    for k in landed {
        if let Some(e) = new.objects.get(k) {
            objects.insert(k.clone(), e.clone());
        }
    }
    let (template, version, output) = match old {
        Some(o) => (o.template.clone(), o.version.clone(), o.output.clone()),
        None => (new.template.clone(), new.version.clone(), String::new()),
    };
    Manifest {
        template,
        version,
        output,
        objects,
        bucket: Some(bucket.to_owned()),
    }
}

/// How far a publish got, kept beside its manifest ([`landed_key`]) while it is under way:
/// `put` of the `of` objects it writes had landed when the run named `run` last kept it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Landed {
    /// The run (a proposal's id) whose publish this is.
    pub run: String,
    /// The output of the build being published.
    pub output: String,
    pub put: u64,
    pub of: u64,
}

impl Landed {
    /// In words: `stopped after 3 of 11 uploads`.
    pub fn words(&self) -> String {
        format!("stopped after {} of {} uploads", self.put, self.of)
    }
}

/// Where a publish's progress ([`Landed`]) is kept, beside its manifest at `manifest_key`.
pub fn landed_key(manifest_key: &str) -> String {
    match manifest_key.strip_suffix(".json") {
        Some(stem) => format!("{stem}-landed.json"),
        None => format!("{manifest_key}-landed"),
    }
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
/// `static_cache`, and those in `output.private_statics` are stored under [`PRIVATE_PREFIX`]
/// with `private, no-store`.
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
            Output::stored_path(path, output.private_statics.contains(path)),
            b.clone(),
            static_content_type(path),
            if output.private_statics.contains(path) {
                "private, no-store"
            } else {
                static_cache
            },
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

/// Who a site path is served to in a manifest: [`Audience::Public`] when its key is there (a
/// signed-in reader may also have a private copy of it under [`PRIVATE_PREFIX`], the owner's
/// overlay), [`Audience::Private`] when only its private key is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Audience {
    Public,
    Private,
}

/// Each site path a manifest serves (keys under [`HOST_PREFIX`] left out), with its audience.
pub fn audiences(m: &Manifest) -> BTreeMap<String, Audience> {
    let mut out = BTreeMap::new();
    for k in m.objects.keys().filter(|k| !k.starts_with(HOST_PREFIX)) {
        match k.strip_prefix(PRIVATE_PREFIX) {
            Some(path) => {
                out.entry(path.to_owned()).or_insert(Audience::Private);
            }
            None => {
                out.insert(k.clone(), Audience::Public);
            }
        }
    }
    out
}

/// The site paths whose audience a publish changes, from the last manifest to the new one,
/// each list in path order. A path new and private is in none: nobody could read it before,
/// and only a signed-in reader can now.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudienceChanges {
    /// Private before, public now: anyone can read what only a signed-in reader could.
    pub made_public: Vec<String>,
    /// Public before, private now.
    pub made_private: Vec<String>,
    /// Not served before, public now.
    pub new_public: Vec<String>,
    /// Served before (to either audience), not at all now.
    pub removed: Vec<String>,
}

impl AudienceChanges {
    /// Whether the publish changes no path's audience.
    pub fn is_empty(&self) -> bool {
        self.made_public.is_empty()
            && self.made_private.is_empty()
            && self.new_public.is_empty()
            && self.removed.is_empty()
    }
}

/// What a publish of `new` over `old` (none: a first publish) changes in who may read each site
/// path ([`audiences`]). Pure: the host and the CLI show it, `made_public` first.
pub fn audience_changes(old: Option<&Manifest>, new: &Manifest) -> AudienceChanges {
    let before = old.map(audiences).unwrap_or_default();
    let after = audiences(new);
    let mut out = AudienceChanges::default();
    for (path, now) in &after {
        match (before.get(path), now) {
            (Some(Audience::Private), Audience::Public) => out.made_public.push(path.clone()),
            (Some(Audience::Public), Audience::Private) => out.made_private.push(path.clone()),
            (None, Audience::Public) => out.new_public.push(path.clone()),
            _ => {}
        }
    }
    out.removed = before
        .keys()
        .filter(|p| !after.contains_key(*p))
        .cloned()
        .collect();
    out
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

    fn typed(s: &str, content_type: &str) -> Entry {
        Entry {
            content_type: content_type.into(),
            ..e(s)
        }
    }

    #[test]
    fn a_publish_writes_pages_last_and_the_home_page_after_them() {
        let html = "text/html; charset=utf-8";
        let new = Manifest {
            objects: BTreeMap::from([
                ("404.html".into(), typed("1", html)),
                ("about/index.html".into(), typed("2", html)),
                ("index.html".into(), typed("3", html)),
                (
                    "page.ab12.css".into(),
                    typed("4", "text/css; charset=utf-8"),
                ),
                ("robots.txt".into(), typed("5", "text/plain")),
                ("story/photo.webp".into(), typed("6", "image/webp")),
            ]),
            ..Default::default()
        };
        let put: Vec<String> = new.objects.keys().cloned().collect();
        assert_eq!(
            put_order(&put, &new),
            [
                "page.ab12.css",
                "robots.txt",
                "story/photo.webp",
                "404.html",
                "about/index.html",
                "index.html"
            ]
        );
        let some = vec!["index.html".to_owned(), "page.ab12.css".to_owned()];
        assert_eq!(put_order(&some, &new), ["page.ab12.css", "index.html"]);
    }

    #[test]
    fn a_publish_stopped_partway_resumes_by_diff() {
        let old = |bucket: Option<&str>| Manifest {
            template: "site@1".into(),
            version: "0.2.3".into(),
            output: "v1:old".into(),
            objects: BTreeMap::from([
                ("index.html".into(), e("1")),
                ("page.old.css".into(), e("2")),
                ("robots.txt".into(), e("3")),
            ]),
            bucket: bucket.map(str::to_owned),
        };
        let new = Manifest {
            template: "site@1".into(),
            version: "0.2.4".into(),
            output: "v1:new".into(),
            objects: BTreeMap::from([
                ("index.html".into(), e("4")),
                ("page.new.css".into(), e("5")),
                ("robots.txt".into(), e("3")),
            ]),
            bucket: None,
        };

        // Published to this bucket before: a diff, of which the stylesheet landed.
        let here = old(Some("site-a"));
        let (put, delete) = diff_to(Some(&here), &new, "site-a");
        assert_eq!((put.len(), delete.len()), (2, 1));
        let kept = landed(Some(&here), &new, "site-a", &["page.new.css".into()]);
        assert_eq!(
            kept.version, "0.2.3",
            "the site is the old one until the end"
        );
        assert_eq!(
            diff_to(Some(&kept), &new, "site-a"),
            (vec!["index.html".into()], vec!["page.old.css".into()])
        );

        // A whole publish (the manifest named no bucket): what landed is not put again, the
        // rest is, and what the old site had that the new one drops is still deleted.
        for whole in [old(None), old(Some("site-b"))] {
            let kept = landed(Some(&whole), &new, "site-a", &["page.new.css".into()]);
            assert_eq!(
                diff_to(Some(&kept), &new, "site-a"),
                (
                    vec!["index.html".into(), "robots.txt".into()],
                    vec!["page.old.css".into()]
                )
            );
        }

        // A first publish: only what landed is there.
        let kept = landed(None, &new, "site-a", &["robots.txt".into()]);
        assert_eq!((kept.version.as_str(), kept.output.as_str()), ("0.2.4", ""));
        assert_eq!(
            diff_to(Some(&kept), &new, "site-a").0,
            ["index.html", "page.new.css"]
        );

        // Everything landed: nothing left but the deletes.
        let all: Vec<String> = new.objects.keys().cloned().collect();
        let kept = landed(Some(&here), &new, "site-a", &all);
        assert_eq!(
            diff_to(Some(&kept), &new, "site-a"),
            (vec![], vec!["page.old.css".into()])
        );
    }

    #[test]
    fn a_publishs_progress_is_kept_beside_its_manifest() {
        assert_eq!(
            landed_key("_pigeon/site-manifest.json"),
            "_pigeon/site-manifest-landed.json"
        );
        assert_eq!(landed_key("_pigeon/manifest"), "_pigeon/manifest-landed");
        let l = Landed {
            run: "p1".into(),
            output: "v1:new".into(),
            put: 3,
            of: 11,
        };
        assert_eq!(l.words(), "stopped after 3 of 11 uploads");
        let back: Landed = serde_json::from_value(serde_json::to_value(&l).unwrap()).unwrap();
        assert_eq!(back, l);
    }

    #[test]
    fn a_publish_lists_the_paths_whose_audience_changes() {
        let m = |keys: &[&str]| Manifest {
            objects: keys.iter().map(|k| ((*k).to_owned(), e("1"))).collect(),
            ..Default::default()
        };
        let old = m(&[
            "index.html",
            "_private/index.html",
            "_private/secret/index.html",
            "open/index.html",
            "gone/index.html",
            "_private/gone-too/index.html",
            "_private/img/a.png",
            "_pigeon/site-manifest.json",
        ]);
        let new = m(&[
            "index.html",
            "secret/index.html",
            "_private/open/index.html",
            "_private/img/a.png",
            "fresh/index.html",
            "_private/fresh-private/index.html",
            "_pigeon/other.json",
        ]);
        let c = audience_changes(Some(&old), &new);
        assert_eq!(c.made_public, ["secret/index.html"]);
        assert_eq!(c.made_private, ["open/index.html"]);
        assert_eq!(c.new_public, ["fresh/index.html"]);
        assert_eq!(c.removed, ["gone-too/index.html", "gone/index.html"]);
        assert!(!c.is_empty());
        // The overlay (a public key and its private copy) is public; a private copy going away
        // leaves the path public.
        assert_eq!(audiences(&old)["index.html"], Audience::Public);
        assert!(audience_changes(Some(&new), &new).is_empty());
        let first = audience_changes(None, &new);
        assert_eq!(
            first.new_public,
            ["fresh/index.html", "index.html", "secret/index.html"]
        );
        assert!(first.made_public.is_empty() && first.removed.is_empty());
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
            private_statics: Default::default(),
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
        // A static only private pages name is stored under the private prefix.
        let mut private = output.clone();
        private.private_statics.insert("icon.svg".into());
        let (m, bytes) = lay_out(&private.sealed(), &statics, "public, max-age=60").expect("laid");
        assert!(!m.objects.contains_key("icon.svg"));
        assert_eq!(
            m.objects["_private/icon.svg"].cache_control,
            "private, no-store"
        );
        assert_eq!(bytes["_private/icon.svg"], b"<svg/>");
        assert_eq!(local_path("_private/notes.html"), "private/notes.html");
        assert_eq!(local_path("index.html"), "public/index.html");
    }
}
