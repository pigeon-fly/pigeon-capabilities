//! Repository tasks: `cargo xtask check | graph | new | record | release | swift`. See README.md.
#![forbid(unsafe_code)]
// A dev tool: it reads files, runs cargo and git, and prints.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::print_stdout,
    clippy::print_stderr
)]

mod check;
mod graph;
mod independence;
mod new;
mod record;
mod release;
mod swift;
mod workspace;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pigeon_kit_problem::Problems;

const USAGE: &str = "\
usage: cargo xtask <task>

  check                          names, files, string errors, banned crates, layers, folders,
                                 the old platform's names, the generated Swift
  graph [--dot]                  crates, layers and edges; fails on a breach or a cycle
  new <path> [--summary <text>]  scaffold a crate at kit/<name> or capabilities/<domain>/...
  record [--check] [--account-ids] <file>...
                                 scrub fixtures: emails, host names (and account ids)
  release [--stand-up]           print the release plan; tag only with --stand-up
  swift [--check]                write the app's Swift types and colours from the console's
                                 contract, or say they are not up to date";

/// The repository's root (xtask's parent).
pub fn root() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    here.parent().unwrap_or(here).to_path_buf()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (task, rest) = match args.split_first() {
        Some((t, r)) => (t.as_str(), r),
        None => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let root = root();
    let result: Result<Problems, Problems> = match task {
        "check" => check::run(&root),
        "graph" => graph::run(&root, rest.iter().any(|a| a == "--dot")),
        "new" => new::run(&root, rest),
        "record" => record::run(&root, rest),
        "release" => release::run(&root, rest.iter().any(|a| a == "--stand-up")),
        "swift" => swift::run(&root, rest.iter().any(|a| a == "--check")),
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        other => {
            eprintln!("unknown task `{other}`\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let problems = result.unwrap_or_else(|p| p);
    if !problems.is_empty() {
        eprintln!("{problems}");
    }
    if problems.has_errors() {
        eprintln!("\n{task}: {} error(s)", problems.errors().count());
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// A problem with no particular code family: xtask's own (`xtask.<what>`).
pub fn problem(what: &'static str, message: impl Into<String>) -> pigeon_kit_problem::Problem {
    pigeon_kit_problem::Problem::error(pigeon_kit_problem::Code::new(what), message)
}
