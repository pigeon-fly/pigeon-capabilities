//! Builds a site from a repository on disk into a folder, to look at it in a browser:
//! `cargo run -p pigeon-site --example build -- <repo> <out> [commit] [canonical]`.
//! Reads `.pigeon/site.toml` and `content/**` as text and lists `static/`; writes every public
//! file, then copies `static/` as it is. Private files are left out.
//!
//! A developer's tool on their own machine, not part of the crate: the crate reads no files.
#![allow(clippy::disallowed_methods, clippy::print_stdout, clippy::print_stderr)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pigeon_site::{Options, build};
use pigeon_web::Repo;

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn rel(p: &Path, base: &Path) -> String {
    p.strip_prefix(base)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(root), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("usage: build <repo> <out> [commit] [canonical]");
        return ExitCode::FAILURE;
    };
    let (root, out) = (PathBuf::from(root), PathBuf::from(out));
    let mut repo = Repo::default();
    let mut files = Vec::new();
    walk(&root.join(".pigeon"), &mut files);
    walk(&root.join("content"), &mut files);
    for f in files {
        if let Ok(text) = std::fs::read_to_string(&f) {
            repo.files.insert(rel(&f, &root), text);
        }
    }
    let mut statics = Vec::new();
    walk(&root.join("static"), &mut statics);
    for f in &statics {
        repo.statics.insert(rel(f, &root.join("static")));
    }
    let options = Options {
        canonical: args.get(3).cloned(),
        commit: args.get(2).cloned().unwrap_or_else(|| "local".into()),
        ..Options::default()
    };
    let built = match build(&repo, &options) {
        Ok(b) => b,
        Err(p) => {
            eprintln!("{p}");
            return ExitCode::FAILURE;
        }
    };
    for (path, file) in &built.output.files {
        let to = out.join(path);
        if let Some(d) = to.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if std::fs::write(&to, &file.body).is_err() {
            eprintln!("cannot write {}", to.display());
            return ExitCode::FAILURE;
        }
    }
    for f in &statics {
        let to = out.join(rel(f, &root.join("static")));
        if let Some(d) = to.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::copy(f, &to);
    }
    if !built.notes.is_empty() {
        eprintln!("{}", built.notes);
    }
    println!(
        "{} {}: {} files, {} static",
        built.output.template,
        built.output.version,
        built.output.files.len(),
        statics.len()
    );
    ExitCode::SUCCESS
}
