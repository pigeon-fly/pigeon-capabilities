//! The site: read from the repository, built by `site`, laid out for the bucket with a
//! manifest.
//!
//! Layout in the bucket: public files at their site path (`index.html`, `story/photo.webp`),
//! private files under `_private/` (not served yet), the runtime's own objects under
//! `_pigeon/` (never part of a publish).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};
use pigeon_web::{Output, Repo};
use pigeon_web_routes::Compiled;

use pigeon_web::publish;
pub use pigeon_web::publish::Manifest;

/// A built site: its objects' bytes and the manifest.
#[derive(Clone, Debug)]
pub struct Built {
    pub manifest: Manifest,
    pub bytes: BTreeMap<String, Vec<u8>>,
    pub notes: pigeon_kit::Problems,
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
    Ok(Repo {
        files,
        statics: statics.iter().map(|p| slash(p)).collect::<BTreeSet<_>>(),
    })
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
    lay_out(root, &built.output, static_cache).map(|(manifest, bytes)| Built {
        manifest,
        bytes,
        notes: built.notes,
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
