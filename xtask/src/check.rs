//! `cargo xtask check`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use pigeon_kit_declare::{Names, dependency_problem, names_for_path};
use pigeon_kit_problem::{Problem, Problems, codes};
use pigeon_kit_version::Changelog;
use regex_lite::Regex;
use serde::Deserialize;

use crate::problem;
use crate::workspace::{self, Crate, Workspace};

/// Folders never looked into.
const SKIP: [&str; 4] = ["target", ".git", "node_modules", ".cargo"];

pub fn run(root: &Path) -> Result<Problems, Problems> {
    // Folders first: a stray `src` breaks `cargo metadata` itself.
    let mut out = folders(root);
    let ws = match workspace::load(root) {
        Ok(ws) => ws,
        Err(p) => {
            out.extend(p);
            return Ok(out);
        }
    };
    let bans = read_bans(root)?;
    let mut components: BTreeMap<String, String> = BTreeMap::new();
    for c in &ws.crates {
        out.extend(files(c));
        if c.is_xtask() {
            continue;
        }
        match names_for_path(&c.rel) {
            Ok(n) => {
                if n.crate_name != c.name() {
                    out.push(
                        Problem::error(
                            codes::declare::NAME,
                            format!(
                                "the crate at {} must be named {}, not {}",
                                c.rel,
                                n.crate_name,
                                c.name()
                            ),
                        )
                        .at_file(format!("{}/Cargo.toml", c.rel), 0, 0),
                    );
                }
                if let Some(other) = components.insert(n.component.clone(), c.rel.clone()) {
                    out.push(problem(
                        "xtask.duplicate",
                        format!("{} and {} are both component {}", other, c.rel, n.component),
                    ));
                }
                out.extend(layers(&ws, c, &n));
            }
            Err(p) => out.extend(p),
        }
        out.extend(sources(c));
        for d in c.linked() {
            if d.name == "pigeon-kit-testing" {
                out.push(
                    problem(
                        "xtask.testing",
                        format!(
                            "{} links pigeon-kit-testing: take it as a dev-dependency",
                            c.name()
                        ),
                    )
                    .at_file(format!("{}/Cargo.toml", c.rel), 0, 0),
                );
            }
        }
    }
    out.extend(banned(&ws, &bans));
    out.extend(kit_codes());
    if !out.has_errors() {
        println!(
            "check: {} crates, {} components, no errors",
            ws.crates.len(),
            components.len()
        );
    }
    Ok(out)
}

/// README.md, CHANGELOG.toml (parsing, its top entry the crate's version), and
/// `#![forbid(unsafe_code)]`.
fn files(c: &Crate) -> Problems {
    let mut out = Problems::new();
    if !c.dir.join("README.md").is_file() {
        out.push(
            problem("xtask.files", format!("{} has no README.md", c.rel)).at_file(
                format!("{}/README.md", c.rel),
                0,
                0,
            ),
        );
    }
    let file = format!("{}/CHANGELOG.toml", c.rel);
    match std::fs::read_to_string(c.dir.join("CHANGELOG.toml")) {
        Err(_) => out.push(
            problem("xtask.files", format!("{} has no CHANGELOG.toml", c.rel)).at_file(&file, 0, 0),
        ),
        Ok(text) => match Changelog::parse(&file, &text) {
            Err(p) => out.extend(p),
            Ok(log) => {
                let top = log.newest().map(|e| e.version.to_string());
                if top.as_deref() != Some(c.package.version.as_str()) {
                    out.push(
                        Problem::error(
                            codes::version::CHANGELOG,
                            format!(
                                "{}'s newest changelog entry is {}, but the crate is {}",
                                c.name(),
                                top.unwrap_or_else(|| "missing".into()),
                                c.package.version
                            ),
                        )
                        .at_file(&file, 0, 0),
                    );
                }
                let component = names_for_path(&c.rel)
                    .map(|n| n.component)
                    .unwrap_or_else(|_| c.name().to_owned());
                out.extend(log.problems(&component, &c.package.version));
            }
        },
    }
    let lib = ["src/lib.rs", "src/main.rs"]
        .iter()
        .map(|f| (f, c.dir.join(f)))
        .find(|(_, p)| p.is_file());
    match lib {
        Some((f, p)) => {
            let text = std::fs::read_to_string(p).unwrap_or_default();
            if !text.contains("#![forbid(unsafe_code)]") {
                out.push(
                    problem(
                        "xtask.unsafe",
                        format!("{}/{f} must start with #![forbid(unsafe_code)]", c.rel),
                    )
                    .at_file(format!("{}/{f}", c.rel), 1, 1),
                );
            }
        }
        None => out.push(problem(
            "xtask.files",
            format!("{} has no src/lib.rs", c.rel),
        )),
    }
    out
}

/// No public function returns `Result<_, String>`, in any source file of the crate.
fn sources(c: &Crate) -> Problems {
    let mut out = Problems::new();
    let mut files = Vec::new();
    walk(&c.dir.join("src"), &mut |p| {
        if p.extension().is_some_and(|e| e == "rs") {
            files.push(p.to_path_buf());
        }
    });
    files.sort();
    for f in files {
        let rel = f
            .strip_prefix(&c.dir)
            .map(|r| format!("{}/{}", c.rel, r.to_string_lossy()))
            .unwrap_or_else(|_| f.to_string_lossy().into_owned());
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        out.extend(string_errors(&rel, &text));
    }
    out
}

/// Public functions in `text` that return `Result<_, String>`.
pub fn string_errors(file: &str, text: &str) -> Problems {
    let result_string = Regex::new(r"Result\s*<.*,\s*(std::string::)?String\s*>").ok();
    let mut out = Problems::new();
    // Comments out; keep line numbers.
    let code: Vec<&str> = text
        .lines()
        .map(|l| {
            if l.trim_start().starts_with("//") {
                ""
            } else {
                l
            }
        })
        .collect();
    let joined = code.join("\n");
    let mut from = 0;
    while let Some(i) = joined[from..].find("pub fn ") {
        let start = from + i;
        let end = joined[start..]
            .find(['{', ';'])
            .map_or(joined.len(), |e| start + e);
        let signature: String = joined[start..end]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if let Some(ret) = signature.split_once("->").map(|(_, r)| r) {
            if result_string.as_ref().is_some_and(|re| re.is_match(ret)) {
                let line = joined[..start].matches('\n').count() + 1;
                out.push(
                    problem(
                        "xtask.string_error",
                        format!(
                            "a public function returns Result<_, String>: return Problems \
                             (`{}`)",
                            signature.trim()
                        ),
                    )
                    .at_file(file, u32::try_from(line).unwrap_or(0), 1),
                );
            }
        }
        from = end.max(start + 1);
    }
    out
}

/// The layer rule, over a crate's normal and build dependencies within the workspace.
fn layers(ws: &Workspace, c: &Crate, from: &Names) -> Problems {
    let mut out = Problems::new();
    for d in c.linked() {
        let Some(dep) = ws.find(&d.name) else {
            continue;
        };
        if dep.is_xtask() {
            continue;
        }
        if let Ok(to) = names_for_path(&dep.rel) {
            if let Some(p) = dependency_problem(from, &to) {
                out.push(p.at_file(format!("{}/Cargo.toml", c.rel), 0, 0));
            }
        }
    }
    out
}

/// One `[bans].deny` entry of deny.toml.
#[derive(Clone, Debug, Deserialize)]
pub struct Ban {
    #[serde(rename = "crate", alias = "name")]
    pub krate: String,
    #[serde(default)]
    pub wrappers: Vec<String>,
    #[serde(default)]
    pub reason: String,
}

impl Ban {
    pub fn name(&self) -> &str {
        &self.krate
    }
}

#[derive(Debug, Default, Deserialize)]
struct DenyFile {
    #[serde(default)]
    bans: Bans,
}

#[derive(Debug, Default, Deserialize)]
struct Bans {
    #[serde(default)]
    deny: Vec<Ban>,
}

/// deny.toml's banned crates.
pub fn read_bans(root: &Path) -> Result<Vec<Ban>, Problems> {
    let text = std::fs::read_to_string(root.join("deny.toml")).map_err(|e| {
        Problems::one(problem(
            "xtask.read",
            format!("deny.toml cannot be read: {e}"),
        ))
    })?;
    let f: DenyFile = toml::from_str(&text).map_err(|e| {
        Problems::one(problem(
            "xtask.read",
            format!("deny.toml does not parse: {e}"),
        ))
    })?;
    Ok(f.bans.deny)
}

/// Banned crates anywhere in a crate's normal or build dependencies. A ban with wrappers allows
/// the crate only as a direct dependency of one of them.
pub fn banned(ws: &Workspace, bans: &[Ban]) -> Problems {
    let mut out = Problems::new();
    let ban_of: BTreeMap<&str, &Ban> = bans.iter().map(|b| (b.name(), b)).collect();
    for c in ws.crates.iter().filter(|c| !c.is_xtask()) {
        let mut seen = BTreeSet::new();
        let mut found = BTreeSet::new();
        let mut queue = VecDeque::from([c.package.id.clone()]);
        while let Some(id) = queue.pop_front() {
            if !seen.insert(id.clone()) {
                continue;
            }
            let parent = ws.names.get(&id).map_or("", String::as_str);
            for child in ws.links.get(&id).into_iter().flatten() {
                let name = ws.names.get(child).map_or("", String::as_str);
                if let Some(ban) = ban_of.get(name) {
                    if !ban.wrappers.iter().any(|w| w == parent) {
                        found.insert((name.to_owned(), parent.to_owned(), ban.reason.clone()));
                    }
                }
                queue.push_back(child.clone());
            }
        }
        for (name, via, reason) in found {
            out.push(
                problem(
                    "xtask.banned",
                    format!("{} links {name} (through {via}): {reason}", c.name()),
                )
                .at_file(format!("{}/Cargo.toml", c.rel), 0, 0),
            );
        }
    }
    out
}

fn walk(dir: &Path, f: &mut dyn FnMut(&Path)) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        f(&p);
        let name = e.file_name();
        if p.is_dir() && !SKIP.iter().any(|s| name == *s) {
            walk(&p, f);
        }
    }
}

/// Folders the workspace glob would get wrong: a `src` folder inside a crate other than its
/// own; a folder under `kit/` or `capabilities/` that is neither a crate (`Cargo.toml` and
/// `src/`, which the workspace glob takes) nor `providers/` or `templates/` holding crates.
fn folders(root: &Path) -> Problems {
    let mut out = Problems::new();
    let is_crate = |d: &Path| d.join("Cargo.toml").is_file() && d.join("src").is_dir();
    let rel = |p: &Path| {
        p.strip_prefix(root)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default()
    };
    let mut crates = Vec::new();
    for top in ["kit", "capabilities"] {
        walk(&root.join(top), &mut |p| {
            if p.is_dir() && is_crate(p) {
                crates.push(p.to_path_buf());
            }
        });
    }
    crates.retain(|c| !c.ends_with("src"));
    for dir in &crates {
        let own = dir.join("src");
        walk(dir, &mut |p| {
            if p.is_dir() && p.file_name().is_some_and(|n| n == "src") && p != own {
                out.push(problem(
                    "xtask.folder",
                    format!(
                        "{}: no folder named src may sit inside a crate (the workspace glob \
                         would take its parent for a crate)",
                        rel(p)
                    ),
                ));
            }
        });
    }
    let not_a_crate = |path: &str, why: &str| problem("xtask.folder", format!("{path}: {why}"));
    let check_crate = |dir: &Path, out: &mut Problems| {
        let r = rel(dir);
        if is_crate(dir) {
            return;
        }
        if dir.join("Cargo.toml").is_file() {
            out.push(not_a_crate(
                &r,
                "has a Cargo.toml but is not in the workspace (no src/?)",
            ));
        } else {
            out.push(not_a_crate(
                &r,
                "is not a crate: make one with `cargo xtask new`, or remove the folder",
            ));
        }
    };
    for top in ["kit", "capabilities"] {
        for d in subdirs(&root.join(top)) {
            if top == "kit" {
                check_crate(&d, &mut out);
                continue;
            }
            let domain = subdirs(&d);
            if domain.is_empty() {
                out.push(not_a_crate(&rel(&d), "a domain folder with no crates"));
            }
            for role in domain {
                let name = role.file_name().map(|n| n.to_string_lossy().into_owned());
                if matches!(name.as_deref(), Some("providers" | "templates")) {
                    let inner = subdirs(&role);
                    if inner.is_empty() {
                        out.push(not_a_crate(&rel(&role), "holds no crates"));
                    }
                    for c in inner {
                        check_crate(&c, &mut out);
                    }
                } else {
                    check_crate(&role, &mut out);
                }
            }
        }
    }
    out
}

fn subdirs(dir: &Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    out.sort();
    out
}

/// kit's problem codes: each valid, none twice.
fn kit_codes() -> Problems {
    let mut out = Problems::new();
    let mut seen = BTreeSet::new();
    for c in codes::all() {
        if !c.is_valid() {
            out.push(problem(
                "xtask.code",
                format!("`{}` is not a valid code", c.as_str()),
            ));
        }
        if !seen.insert(c.as_str().to_owned()) {
            out.push(problem(
                "xtask.code",
                format!("`{}` is defined twice", c.as_str()),
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_string_errors_in_public_signatures_only() {
        let text = "\
//! pub fn doc() -> Result<(), String> {}
pub fn good() -> Result<(), Problems> { Ok(()) }
pub fn bad(x: u8)
    -> Result<Vec<u8>, String>
{
    todo!()
}
fn private() -> Result<(), String> { Ok(()) }
pub fn also_bad() -> std::result::Result<u8, std::string::String>;
pub fn takes(s: Result<u8, String>) -> u8 { 0 }
";
        let p = string_errors("a.rs", text);
        assert_eq!(p.len(), 2, "{p}");
        assert_eq!(
            p.iter().next().and_then(|p| p.at.clone()),
            Some(pigeon_kit_problem::Location::file("a.rs", 3, 1))
        );
    }

    #[test]
    fn reads_bans_with_wrappers() {
        let f: DenyFile = toml::from_str(
            "[bans]\ndeny = [{ crate = \"rand\", reason = \"r\" }, \
             { crate = \"rand_core\", wrappers = [\"pigeon-kit-env\"] }]\n",
        )
        .expect("parses");
        assert_eq!(f.bans.deny[0].name(), "rand");
        assert_eq!(f.bans.deny[1].wrappers, ["pigeon-kit-env"]);
    }
}
