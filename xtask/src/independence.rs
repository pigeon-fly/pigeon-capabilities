//! The old platform stays out: no tracked text file names it (`xtask.independence`).
//!
//! This file lists the names, so it is exempt itself, as is xtask's README.md, which documents
//! them.

use std::path::Path;

use pigeon_kit_problem::Problems;

use crate::problem;

/// The old platform's names. `pigeon.dev` is a domain: it matches only when no letter, digit,
/// `_` or `-` follows (so `pigeon.devices` is not one).
pub const TERMS: [&str; 8] = [
    "pigeon_core",
    "pigeon-core",
    "pigeon_ingest",
    "pigeon-ingest",
    "pigeon-contract",
    "pigeon_contract",
    "pigeon-security",
    "pigeon.dev",
];

/// Files that may name it: the lineage record, history (every `CHANGELOG.toml`), released
/// bundles (immutable), build output, git's own folder, and this rule's own files.
pub fn exempt(path: &str) -> bool {
    let mut parts = path.split('/');
    let file = path.rsplit('/').next().unwrap_or(path);
    path == "docs/lineage.md"
        || file == "CHANGELOG.toml"
        || path.starts_with("runtime/releases/")
        || parts.any(|p| p == "target" || p == ".git")
        || path == "xtask/src/independence.rs"
        || path == "xtask/README.md"
}

/// The terms on one line, each once, in [`TERMS`] order.
pub fn terms_in(line: &str) -> Vec<&'static str> {
    TERMS
        .iter()
        .copied()
        .filter(|t| {
            line.match_indices(t).any(|(i, _)| {
                *t != "pigeon.dev"
                    || line[i + t.len()..]
                        .chars()
                        .next()
                        .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '-'))
            })
        })
        .collect()
}

/// Every hit in one file's text.
pub fn hits(path: &str, text: &str) -> Problems {
    let mut out = Problems::new();
    if exempt(path) {
        return out;
    }
    for (n, line) in text.lines().enumerate() {
        let n = n + 1;
        for t in terms_in(line) {
            out.push(
                problem(
                    "xtask.independence",
                    format!(
                        "{path}:{n}: {t}: the old platform's name; this repository replaces it \
                         (its record is docs/lineage.md)"
                    ),
                )
                .at_file(path, u32::try_from(n).unwrap_or(0), 1),
            );
        }
    }
    out
}

/// Every tracked text file (from `git ls-files`; files that are not UTF-8 are not text).
pub fn run(root: &Path) -> Problems {
    let Some(list) = crate::release::git(root, &["ls-files", "-z"]) else {
        return Problems::one(problem(
            "xtask.read",
            "git ls-files failed: the old-platform rule needs the tracked files",
        ));
    };
    let mut out = Problems::new();
    for path in list.split('\0').filter(|p| !p.is_empty() && !exempt(p)) {
        if let Ok(text) = std::fs::read_to_string(root.join(path)) {
            out.extend(hits(path, &text));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_old_names_at_a_boundary() {
        assert_eq!(terms_in("use pigeon_core::x;"), ["pigeon_core"]);
        assert_eq!(
            terms_in("ci@pigeon.dev and pigeon-security/pigeon"),
            ["pigeon-security", "pigeon.dev"]
        );
        assert_eq!(terms_in("https://platform.pigeon.dev/x"), ["pigeon.dev"]);
        assert_eq!(terms_in("end of pigeon.dev."), ["pigeon.dev"]);
        assert!(terms_in("pigeon.devices and pigeon.dev_x and pigeon.fly").is_empty());
        assert_eq!(terms_in("pigeon.devices, pigeon.dev"), ["pigeon.dev"]);

        let p = hits("README.md", "one\nland@pigeon.dev\n");
        assert_eq!(p.len(), 1, "{p}");
        assert!(p.to_string().contains("README.md:2: pigeon.dev"), "{p}");
        assert_eq!(
            p.iter().next().and_then(|p| p.at.clone()),
            Some(pigeon_kit_problem::Location::file("README.md", 2, 1))
        );
    }

    #[test]
    fn leaves_the_exempt_files_alone() {
        for path in [
            "docs/lineage.md",
            "CHANGELOG.toml",
            "kit/problem/CHANGELOG.toml",
            "runtime/releases/0.4.3/index.js",
            "target/debug/x.d",
            "runtime/target/x",
            ".git/config",
            "xtask/src/independence.rs",
            "xtask/README.md",
        ] {
            assert!(exempt(path), "{path}");
            assert!(hits(path, "pigeon_core").is_empty(), "{path}");
        }
        for path in ["docs/mapping.md", "README.md", "runtime/worker/src/lib.rs"] {
            assert!(!exempt(path), "{path}");
        }
    }
}
