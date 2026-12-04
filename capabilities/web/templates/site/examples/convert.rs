//! Converts an old template's repository on disk into site@1's form, in another folder:
//! `cargo run -p pigeon-site --example convert -- <repo> <out>`.
//! Reads `.pigeon/site.toml` and `content/**` as text and lists `static/`; writes every file
//! `convert` answers, copies `static/` as it is, and prints the notes.
//!
//! A developer's tool on their own machine, not part of the crate: the crate reads no files.
#![allow(clippy::disallowed_methods, clippy::print_stdout, clippy::print_stderr)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pigeon_site::convert;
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

fn write(to: &Path, bytes: &[u8]) -> bool {
    if let Some(d) = to.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    std::fs::write(to, bytes).is_ok()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(root), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("usage: convert <repo> <out>");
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
    let converted = match convert(&repo) {
        Ok(c) => c,
        Err(p) => {
            eprintln!("{p}");
            return ExitCode::FAILURE;
        }
    };
    for (path, text) in &converted.files {
        if !write(&out.join(path), text.as_bytes()) {
            eprintln!("cannot write {path}");
            return ExitCode::FAILURE;
        }
    }
    for f in &statics {
        let Ok(bytes) = std::fs::read(f) else {
            continue;
        };
        let to = out.join("static").join(rel(f, &root.join("static")));
        if !write(&to, &bytes) {
            eprintln!("cannot write {}", to.display());
            return ExitCode::FAILURE;
        }
    }
    if !converted.notes.is_empty() {
        eprintln!("{}", converted.notes);
    }
    println!(
        "{} to site@1: {} files, {} static",
        converted.from,
        converted.files.len(),
        statics.len()
    );
    ExitCode::SUCCESS
}
