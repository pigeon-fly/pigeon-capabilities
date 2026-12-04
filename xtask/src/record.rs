//! `cargo xtask record`: fixtures with placeholders in place of real names.

use std::collections::BTreeMap;
use std::path::Path;

use pigeon_kit_problem::Problems;
use regex_lite::Regex;

use crate::problem;

/// Top-level domains a host name is recognised by (not `rs`, `md`, `py`, …: file names).
const TLDS: &str = "com|net|org|io|dev|me|app|co|uk|de|fr|ch|nl|eu|info|xyz|us|ca|au|jp|it|es|\
                    se|no|fi|be|at|pl|email|cloud|ai|so|tech|page|site|online|mail";

/// What [`scrub`] changed, by kind.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub emails: usize,
    pub hosts: usize,
    pub ids: usize,
}

/// `text` with every email address, host name (and, with `ids`, 32-hex account id) replaced by
/// a placeholder: the first distinct one by `user@example.test`, `example.test`,
/// `00000000000000000000000000000001`, the next by `user-2@…`, `host-2.example.test`, `…0002`.
/// Placeholders already in the text are left alone.
pub fn scrub(text: &str, ids: bool) -> (String, Counts) {
    let mut counts = Counts::default();
    let email = Regex::new(r"(?i)\b[a-z0-9._%+-]+@([a-z0-9-]+\.)+[a-z]{2,24}\b").ok();
    let host = Regex::new(&format!(
        r"(?i)\b(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+(?:{TLDS})\b"
    ))
    .ok();
    let id = Regex::new(r"\b[0-9a-f]{32}\b").ok();

    let mut out = text.to_owned();
    if let Some(re) = email {
        let mut seen: BTreeMap<String, String> = BTreeMap::new();
        out = re
            .replace_all(&out, |c: &regex_lite::Captures<'_>| {
                let m = c[0].to_ascii_lowercase();
                if is_placeholder_email(&m) {
                    return c[0].to_owned();
                }
                let n = seen.len() + 1;
                let to = seen
                    .entry(m)
                    .or_insert_with(|| {
                        if n == 1 {
                            "user@example.test".into()
                        } else {
                            format!("user-{n}@example.test")
                        }
                    })
                    .clone();
                counts.emails += 1;
                to
            })
            .into_owned();
    }
    if let Some(re) = host {
        let mut seen: BTreeMap<String, String> = BTreeMap::new();
        out = re
            .replace_all(&out, |c: &regex_lite::Captures<'_>| {
                let m = c[0].to_ascii_lowercase();
                if is_placeholder_host(&m) {
                    return c[0].to_owned();
                }
                let n = seen.len() + 1;
                let to = seen
                    .entry(m)
                    .or_insert_with(|| {
                        if n == 1 {
                            "example.test".into()
                        } else {
                            format!("host-{n}.example.test")
                        }
                    })
                    .clone();
                counts.hosts += 1;
                to
            })
            .into_owned();
    }
    if ids {
        if let Some(re) = id {
            let mut seen: BTreeMap<String, String> = BTreeMap::new();
            out = re
                .replace_all(&out, |c: &regex_lite::Captures<'_>| {
                    let m = c[0].to_owned();
                    if m.trim_start_matches('0').len() <= 4 {
                        return m;
                    }
                    let n = seen.len() + 1;
                    let to = seen.entry(m).or_insert_with(|| format!("{n:032}")).clone();
                    counts.ids += 1;
                    to
                })
                .into_owned();
        }
    }
    (out, counts)
}

fn is_placeholder_host(h: &str) -> bool {
    h == "example.test" || h.ends_with(".example.test") || h.ends_with(".test")
}

fn is_placeholder_email(e: &str) -> bool {
    e.rsplit_once('@')
        .is_some_and(|(_, h)| is_placeholder_host(h))
}

pub fn run(root: &Path, args: &[String]) -> Result<Problems, Problems> {
    let check = args.iter().any(|a| a == "--check");
    let ids = args.iter().any(|a| a == "--account-ids");
    let files: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    if files.is_empty() {
        return Err(Problems::one(problem(
            "xtask.usage",
            "usage: cargo xtask record [--check] [--account-ids] <file>...",
        )));
    }
    let mut out = Problems::new();
    for f in files {
        let path = root.join(f);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| Problems::one(problem("xtask.read", format!("{f}: {e}"))))?;
        let (scrubbed, c) = scrub(&text, ids);
        if scrubbed == text {
            println!("{f}: clean");
            continue;
        }
        let what = format!(
            "{} email address(es), {} host name(s), {} id(s)",
            c.emails, c.hosts, c.ids
        );
        if check {
            out.push(problem(
                "xtask.record",
                format!("{f}: would replace {what}"),
            ));
        } else {
            std::fs::write(&path, scrubbed)
                .map_err(|e| Problems::one(problem("xtask.read", format!("{f}: {e}"))))?;
            println!("{f}: replaced {what}");
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_to_placeholders() {
        let text = "From: Ann <ann@mail.example.info>\nTo: bob@corp.example.xyz, ann@mail.example.info\n\
                    Received: from mx1.example.info by imap.example.xyz\n\
                    file: src/lib.rs, input.json; ok: user@example.test, home-a.example.test\n\
                    account: 0123456789abcdef0123456789abcdef";
        let (out, c) = scrub(text, true);
        assert!(out.contains("Ann <user@example.test>"));
        assert!(out.contains("To: user-2@example.test, user@example.test"));
        assert!(out.contains("from example.test by host-2.example.test"));
        assert!(out.contains("src/lib.rs, input.json"));
        assert!(out.contains("ok: user@example.test, home-a.example.test"));
        assert!(out.contains("account: 00000000000000000000000000000001"));
        assert_eq!(
            c,
            Counts {
                emails: 3,
                hosts: 2,
                ids: 1
            }
        );
        assert_eq!(scrub(&out, true).0, out, "scrubbing is idempotent");
    }
}
