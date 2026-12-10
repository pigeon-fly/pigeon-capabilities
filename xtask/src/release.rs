//! `cargo xtask release`: the release plan; tags only at the stand-up.

use std::path::Path;
use std::process::Command;

use pigeon_kit_declare::names_for_path;
use pigeon_kit_problem::Problems;
use pigeon_kit_version::Version;

use crate::problem;
use crate::workspace;

pub fn run(root: &Path, stand_up: bool) -> Result<Problems, Problems> {
    let ws = workspace::load(root)?;
    let mut out = Problems::new();
    let mut plan = Vec::new();
    for c in ws.crates.iter().filter(|c| !c.is_xtask()) {
        let names = match names_for_path(&c.rel) {
            Ok(n) => n,
            Err(p) => {
                out.extend(p);
                continue;
            }
        };
        let version = match Version::parse(&c.package.version) {
            Ok(v) => v,
            Err(p) => {
                out.extend(p);
                continue;
            }
        };
        let tag = names.tag(&version);
        let exists = git(
            root,
            &["rev-parse", "-q", "--verify", &format!("refs/tags/{tag}")],
        )
        .is_some_and(|o| !o.is_empty());
        plan.push((tag, exists, names.component, c.rel.clone()));
    }
    println!("release plan ({} crates):", plan.len());
    for (tag, exists, component, rel) in &plan {
        println!(
            "  {tag:40} {component:24} {rel}{}",
            if *exists { "  (tagged)" } else { "" }
        );
    }
    if !stand_up {
        println!(
            "\nnot tagging: releases are cut once, at the stand-up (`cargo xtask release --stand-up`)."
        );
        return Ok(out);
    }
    if out.has_errors() {
        return Ok(out);
    }
    let dirty = git(root, &["status", "--porcelain"]).is_none_or(|s| !s.trim().is_empty());
    if dirty {
        out.push(problem(
            "xtask.release",
            "the working tree is not clean: commit first",
        ));
        return Ok(out);
    }
    for (tag, exists, component, _) in &plan {
        if *exists {
            continue;
        }
        if git(
            root,
            &["tag", "-a", tag, "-m", &format!("{component} {tag}")],
        )
        .is_none()
        {
            out.push(problem("xtask.release", format!("could not tag {tag}")));
        } else {
            println!("tagged {tag}");
        }
    }
    println!("tags are local: push them yourself when the plan is right.");
    Ok(out)
}

/// git's output, or none when it fails.
pub fn git(root: &Path, args: &[&str]) -> Option<String> {
    let o = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}
