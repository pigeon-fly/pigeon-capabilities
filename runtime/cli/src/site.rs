//! The site: read from the repository, built by `site`, laid out for the bucket with a
//! manifest.
//!
//! Layout in the bucket: public files at their site path (`index.html`, `story/photo.webp`),
//! private files under `_private/` (served only to a signed-in owner), the runtime's own
//! objects under `_pigeon/` (never part of a publish, never served).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};
use pigeon_web::{Output, Repo};
use pigeon_web_routes::Compiled;

pub use pigeon_web::publish::Manifest;
use pigeon_web::{image, publish};

/// A built site: its objects' bytes and the manifest.
#[derive(Clone, Debug)]
pub struct Built {
    pub manifest: Manifest,
    pub bytes: BTreeMap<String, Vec<u8>>,
    pub notes: pigeon_kit::Problems,
    /// The outside origins its pages load (`site`'s answer: the analytics beacon's), which the
    /// host's `csp` must allow and, on a console host, `console_host_scripts` must name.
    pub origins: Vec<String>,
}

impl Built {
    /// Its objects' bytes, kept in `staged` by their hashes.
    pub fn add_to(&self, staged: &mut pigeon_runtime_transport::Memory) {
        for b in self.bytes.values() {
            staged.keep(b.clone());
        }
    }
}

fn text_file(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn walk(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .collect::<std::io::Result<_>>()?;
    entries.sort_by_key(std::fs::DirEntry::path);
    for e in entries {
        let p = e.path();
        if p.is_dir() {
            walk(&p, base, out)?;
        } else {
            out.push(p.strip_prefix(base).unwrap_or(&p).to_path_buf());
        }
    }
    Ok(())
}

fn slash(p: &Path) -> String {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// The repository as the template reads it: `.pigeon/site.toml` and `content/**` as text,
/// `static/**` as paths.
pub fn repo(root: &Path) -> Result<Repo> {
    let mut files = BTreeMap::new();
    let site = root.join(".pigeon/site.toml");
    files.insert(
        ".pigeon/site.toml".to_owned(),
        text_file(&site).ok_or_else(|| anyhow!("{} is missing", site.display()))?,
    );
    let mut content = Vec::new();
    walk(&root.join("content"), root, &mut content)?;
    for p in content {
        if let Some(t) = text_file(&root.join(&p)) {
            files.insert(slash(&p), t);
        }
    }
    let mut statics = Vec::new();
    walk(&root.join("static"), &root.join("static"), &mut statics)?;
    let statics = statics.iter().map(|p| slash(p)).collect::<BTreeSet<_>>();
    let images = image_facts(&root.join("static"), &statics)?;
    Ok(Repo {
        files,
        statics,
        images,
    })
}

/// What the pictures among `statics` say of themselves (`web.core`'s `image::facts`): read from
/// each `.jpg`, `.jpeg`, `.png` and `.webp` file's first 64 KiB, never the whole file. A picture
/// whose header does not say is left out.
fn image_facts(
    dir: &Path,
    statics: &BTreeSet<String>,
) -> Result<BTreeMap<String, pigeon_web::ImageFacts>> {
    use std::io::Read as _;
    let mut out = BTreeMap::new();
    for path in statics.iter().filter(|p| image::is_picture(p)) {
        let file = dir.join(path);
        let mut head = Vec::with_capacity(image::HEAD);
        std::fs::File::open(&file)
            .and_then(|f| f.take(image::HEAD as u64).read_to_end(&mut head))
            .with_context(|| format!("reading {}", file.display()))?;
        if let Some(f) = image::facts(&head) {
            out.insert(path.clone(), f);
        }
    }
    Ok(out)
}

/// Builds site `name` as the route table serves it: its canonical URL and private paths from
/// the table, its static files read from `static/`.
/// `commit` seeds what the pages draw at random (the hero's walks, the typed words' order):
/// the commit that last changed the site, so they move only when the site does.
pub fn build(
    root: &Path,
    table: &Compiled,
    name: &str,
    static_cache: &str,
    commit: &str,
) -> Result<Built> {
    let r = repo(root)?;
    let options = pigeon_site::Options {
        canonical: pigeon_web_routes::canonical(table, name),
        private: pigeon_web_routes::private_paths(table, name),
        console: None,
        commit: commit.to_owned(),
    };
    let built =
        pigeon_site::build(&r, &options).map_err(|p| anyhow!("the site does not build:\n{p}"))?;
    // The Worker's content policy allows no script (`serve::CSP`).
    if let Some(js) = built
        .output
        .files
        .keys()
        .find(|k| k.ends_with(".js") || k.ends_with(".mjs"))
    {
        bail!(
            "the site ships {js}, but its Worker allows no script: set `scripts = false` in .pigeon/site.toml"
        );
    }
    let origins = built
        .origins
        .script
        .iter()
        .chain(&built.origins.connect)
        .cloned()
        .collect();
    lay_out(root, &built.output, static_cache).map(|(manifest, bytes)| Built {
        manifest,
        bytes,
        notes: built.notes,
        origins,
    })
}

/// The output as bucket objects: the static files read from `static/`, then laid out by
/// `web.core`'s `publish::lay_out`.
pub fn lay_out(
    root: &Path,
    output: &Output,
    static_cache: &str,
) -> Result<(Manifest, BTreeMap<String, Vec<u8>>)> {
    let mut statics = BTreeMap::new();
    for path in &output.statics {
        let file = root.join("static").join(path);
        let b = std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
        statics.insert(path.clone(), b);
    }
    publish::lay_out(output, &statics, static_cache).map_err(|p| anyhow!("{p}"))
}

/// The lines `check` and `propose` print for the paths a publish of `new` over `old` makes
/// public that only a signed-in reader could read before (`web.core`'s
/// `publish::audience_changes`); none when there are none. `against` names `old`.
pub fn made_public(old: Option<&Manifest>, new: &Manifest, against: &str) -> Vec<String> {
    let changes = publish::audience_changes(old, new);
    if changes.made_public.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![format!(
        "made public, against {against}: {} path(s) only a signed-in reader could read",
        changes.made_public.len()
    )];
    lines.extend(changes.made_public.iter().map(|p| format!("  + /{p}")));
    lines
}

/// Writes a build under `out`: `public/` (what is served), `private/` (kept apart), and
/// `manifest.json`.
pub fn write(out: &Path, built: &Built) -> Result<()> {
    if out.exists() {
        std::fs::remove_dir_all(out).with_context(|| format!("clearing {}", out.display()))?;
    }
    for (key, b) in &built.bytes {
        let to = out.join(publish::local_path(key));
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&to, b)?;
    }
    std::fs::write(
        out.join("manifest.json"),
        serde_json::to_vec_pretty(&built.manifest)?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    #[test]
    fn a_path_made_public_is_named() {
        let entry = pigeon_web::publish::Entry {
            sha256: "0".repeat(64),
            size: 1,
            content_type: "text/html".into(),
            cache_control: "x".into(),
        };
        let m = |keys: &[&str]| super::Manifest {
            objects: keys
                .iter()
                .map(|k| ((*k).to_owned(), entry.clone()))
                .collect(),
            ..Default::default()
        };
        let old = m(&["index.html", "_private/notes/index.html"]);
        let new = m(&["index.html", "notes/index.html"]);
        assert_eq!(
            super::made_public(Some(&old), &new, "the live site"),
            [
                "made public, against the live site: 1 path(s) only a signed-in reader could read",
                "  + /notes/index.html"
            ]
        );
        assert!(super::made_public(Some(&new), &new, "x").is_empty());
        assert!(super::made_public(None, &new, "x").is_empty());
    }

    use pigeon_web::ImageFacts;

    /// A PNG's signature and `IHDR` chunk (its CRC not checked), then `tail` bytes.
    fn png(width: u32, height: u32, tail: usize) -> Vec<u8> {
        let mut p = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        p.extend(width.to_be_bytes());
        p.extend(height.to_be_bytes());
        p.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        p.resize(p.len() + tail, 0);
        p
    }

    #[test]
    fn the_repo_holds_its_pictures_facts() {
        let root = std::env::temp_dir().join(format!("pigeon-site-images-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".pigeon")).unwrap();
        std::fs::create_dir_all(root.join("static/photos")).unwrap();
        std::fs::write(root.join(".pigeon/site.toml"), "title = \"x\"\n").unwrap();
        // Larger than what is read: only the head matters.
        std::fs::write(root.join("static/photos/a.PNG"), png(640, 480, 200 * 1024)).unwrap();
        std::fs::write(root.join("static/photos/b.jpg"), b"not a picture").unwrap();
        std::fs::write(root.join("static/notes.txt"), png(1, 1, 0)).unwrap();
        let repo = super::repo(&root);
        std::fs::remove_dir_all(&root).unwrap();
        let repo = repo.unwrap();
        assert_eq!(repo.statics.len(), 3);
        assert_eq!(
            repo.images.into_iter().collect::<Vec<_>>(),
            [(
                "photos/a.PNG".to_owned(),
                ImageFacts {
                    width: 640,
                    height: 480,
                    gps: false
                }
            )]
        );
    }
}
