//! The workspace, from `cargo metadata`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use pigeon_kit_problem::Problems;
use serde::Deserialize;

use crate::problem;

#[derive(Debug, Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    workspace_members: Vec<String>,
    resolve: Option<Resolve>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Package {
    pub id: String,
    pub name: String,
    pub version: String,
    pub manifest_path: PathBuf,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Dependency {
    pub name: String,
    /// `None` for normal, `dev`, `build`.
    pub kind: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

#[derive(Debug, Deserialize)]
struct Node {
    id: String,
    #[serde(default)]
    deps: Vec<NodeDep>,
}

#[derive(Debug, Deserialize)]
struct NodeDep {
    pkg: String,
    #[serde(default)]
    dep_kinds: Vec<DepKind>,
}

#[derive(Debug, Deserialize)]
struct DepKind {
    kind: Option<String>,
}

/// A workspace crate.
#[derive(Clone, Debug)]
pub struct Crate {
    pub package: Package,
    /// Its folder, from the root (`kit/env`, `capabilities/email/imap`).
    pub rel: String,
    pub dir: PathBuf,
}

impl Crate {
    pub fn name(&self) -> &str {
        &self.package.name
    }

    /// Whether it is the dev tool (not held to the capability rules).
    pub fn is_xtask(&self) -> bool {
        self.rel == "xtask"
    }

    /// Its normal and build dependencies (not dev).
    pub fn linked(&self) -> impl Iterator<Item = &Dependency> {
        self.package
            .dependencies
            .iter()
            .filter(|d| d.kind.as_deref() != Some("dev"))
    }
}

/// The workspace's crates, and every package's normal and build edges.
#[derive(Debug)]
pub struct Workspace {
    pub crates: Vec<Crate>,
    /// Package id → name.
    pub names: BTreeMap<String, String>,
    /// Package id → the ids it links (normal and build dependencies).
    pub links: BTreeMap<String, Vec<String>>,
}

impl Workspace {
    pub fn find(&self, name: &str) -> Option<&Crate> {
        self.crates.iter().find(|c| c.name() == name)
    }
}

/// Runs `cargo metadata` at `root`.
pub fn load(root: &Path) -> Result<Workspace, Problems> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--manifest-path"])
        .arg(root.join("Cargo.toml"))
        .output()
        .map_err(|e| Problems::one(problem("xtask.read", format!("cargo metadata: {e}"))))?;
    if !out.status.success() {
        return Err(Problems::one(problem(
            "xtask.read",
            format!(
                "cargo metadata failed:\n{}",
                String::from_utf8_lossy(&out.stderr)
            ),
        )));
    }
    let m: Metadata = serde_json::from_slice(&out.stdout)
        .map_err(|e| Problems::one(problem("xtask.read", format!("cargo metadata: {e}"))))?;
    let names = m
        .packages
        .iter()
        .map(|p| (p.id.clone(), p.name.clone()))
        .collect();
    let mut crates = Vec::new();
    for p in &m.packages {
        if !m.workspace_members.contains(&p.id) {
            continue;
        }
        let dir = p
            .manifest_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let rel = dir
            .strip_prefix(root)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| dir.to_string_lossy().into_owned());
        crates.push(Crate {
            package: p.clone(),
            rel,
            dir,
        });
    }
    crates.sort_by(|a, b| a.rel.cmp(&b.rel));
    let links = m
        .resolve
        .map(|r| {
            r.nodes
                .into_iter()
                .map(|n| {
                    let ids = n
                        .deps
                        .into_iter()
                        .filter(|d| d.dep_kinds.iter().any(|k| k.kind.as_deref() != Some("dev")))
                        .map(|d| d.pkg)
                        .collect();
                    (n.id, ids)
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Workspace {
        crates,
        names,
        links,
    })
}
