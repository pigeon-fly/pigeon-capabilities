//! Runs a crate's fixture files in its tests (a dev-dependency only).
//!
//! ```ignore
//! #[test]
//! fn fixtures() {
//!     pigeon_kit_testing::check_tools!(Math, "fixtures/tools");
//!     pigeon_kit_testing::check_transcripts!(Import, "fixtures/runs");
//!     pigeon_kit_testing::check_snapshots!(Import, "fixtures/snapshots");
//! }
//! ```
//!
//! The folders are relative to the crate (`CARGO_MANIFEST_DIR`). Each macro panics with every
//! problem found, in the CLI form. The formats and runners are `pigeon-kit-fixtures`'; this
//! crate only reads the files.
#![forbid(unsafe_code)]
// The one kit crate that reads files: fixture folders, in tests. Never a normal dependency
// (`xtask check` refuses one).
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::path::Path;

use pigeon_kit_fixtures::{ToolFixture, Transcript, parse, replay, replay_from, run_pure};
use pigeon_kit_machine::{Machine, Pure, Snapshot};
use pigeon_kit_problem::{Problem, Problems, codes};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Fixture file extensions.
pub const TEXT: [&str; 2] = ["toml", "json"];

/// The files directly in `dir` with one of `extensions`, as (file name, text), by name. A
/// missing folder has none.
pub fn read_dir(dir: &Path, extensions: &[&str]) -> Result<Vec<(String, String)>, Problems> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let wanted = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| extensions.contains(&e));
        if !wanted || !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&path).map_err(|e| {
            Problems::one(
                Problem::error(
                    codes::fixtures::PARSE,
                    format!("{name} cannot be read: {e}"),
                )
                .at_file(path.display().to_string(), 0, 0),
            )
        })?;
        out.push((name, text));
    }
    out.sort();
    Ok(out)
}

/// The sub-folders of `dir`, by name.
fn folders(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

fn named(file: &str, problems: Problems) -> Problems {
    problems
        .into_iter()
        .map(|mut p| {
            p.message = format!("{file}: {}", p.message);
            p.with("fixture", file)
        })
        .collect()
}

fn none_in(dir: &Path) -> Problems {
    Problems::one(Problem::error(
        codes::fixtures::PARSE,
        format!("there are no fixtures in {}", dir.display()),
    ))
}

/// Every tool fixture in `dir`, through `P`.
pub fn check_tools<P: Pure>(dir: &Path) -> Problems {
    let files = match read_dir(dir, &TEXT) {
        Ok(f) => f,
        Err(p) => return p,
    };
    if files.is_empty() {
        return none_in(dir);
    }
    let mut out = Problems::new();
    for (name, text) in files {
        let found = parse::<ToolFixture>(&name, &text)
            .map(|f| run_pure::<P>(&f))
            .unwrap_or_else(|p| p);
        out.extend(named(&name, found));
    }
    out
}

/// Every transcript in `dir`, replayed on `M` from its `start`.
pub fn check_transcripts<M>(dir: &Path) -> Problems
where
    M: Machine,
    M::Effect: Serialize,
    M::Outcome: DeserializeOwned,
    M::Receipt: Serialize,
{
    let files = match read_dir(dir, &TEXT) {
        Ok(f) => f,
        Err(p) => return p,
    };
    if files.is_empty() {
        return none_in(dir);
    }
    let mut out = Problems::new();
    for (name, text) in files {
        let found = parse::<Transcript>(&name, &text)
            .map(|t| replay::<M>(&t))
            .unwrap_or_else(|p| p);
        out.extend(named(&name, found));
    }
    out
}

/// Every recorded snapshot under `dir` (`<version>/<name>.snap`) resumes on `M`, and, where a
/// transcript `<name>.toml` or `<name>.json` sits beside it, runs to its end. No snapshots is
/// fine (nothing recorded yet).
pub fn check_snapshots<M>(dir: &Path) -> Problems
where
    M: Machine,
    M::Effect: Serialize,
    M::Outcome: DeserializeOwned,
    M::Receipt: Serialize,
{
    let mut out = Problems::new();
    for version in folders(dir) {
        let here = dir.join(&version);
        let snaps = match read_dir(&here, &["snap"]) {
            Ok(f) => f,
            Err(p) => return p,
        };
        let transcripts = read_dir(&here, &TEXT).unwrap_or_default();
        for (name, text) in snaps {
            let file = format!("{version}/{name}");
            let snapshot = match parse::<Snapshot>(&file, &text) {
                Ok(s) => s,
                Err(p) => {
                    out.extend(named(&file, p));
                    continue;
                }
            };
            let stem = name.trim_end_matches(".snap");
            let transcript = transcripts
                .iter()
                .find(|(t, _)| t.rsplit_once('.').map(|(s, _)| s) == Some(stem));
            let found = match transcript {
                Some((t, text)) => parse::<Transcript>(t, text)
                    .map(|t| replay_from::<M>(snapshot, &t))
                    .unwrap_or_else(|p| p),
                None => match pigeon_kit_machine::Run::<M>::resume(snapshot) {
                    Ok(_) => Problems::new(),
                    Err(p) => p,
                },
            };
            out.extend(named(&file, found));
        }
    }
    out
}

/// Panics with every problem, in the CLI form, unless there are none.
#[track_caller]
pub fn assert_clean(what: &str, problems: Problems) {
    assert!(
        problems.is_empty(),
        "{what}: {} problem(s)\n\n{problems}",
        problems.len()
    );
}

/// Runs every tool fixture in a folder of this crate through a [`Pure`] capability.
#[macro_export]
macro_rules! check_tools {
    ($capability:ty, $dir:expr) => {
        $crate::assert_clean(
            $dir,
            $crate::check_tools::<$capability>(
                &::std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join($dir),
            ),
        )
    };
}

/// Replays every transcript in a folder of this crate on a machine.
#[macro_export]
macro_rules! check_transcripts {
    ($machine:ty, $dir:expr) => {
        $crate::assert_clean(
            $dir,
            $crate::check_transcripts::<$machine>(
                &::std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join($dir),
            ),
        )
    };
}

/// Resumes every recorded snapshot in a folder of this crate on a machine, and runs each to the
/// end of its transcript.
#[macro_export]
macro_rules! check_snapshots {
    ($machine:ty, $dir:expr) => {
        $crate::assert_clean(
            $dir,
            $crate::check_snapshots::<$machine>(
                &::std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join($dir),
            ),
        )
    };
}
