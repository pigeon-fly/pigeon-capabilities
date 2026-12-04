//! Proton Mail's export, read without I/O: the host lists the files (a directory, or a zip's
//! entries) and reads the ones asked for; this says what the listing holds and where each
//! message goes. Three shapes are read:
//!
//! - **Proton's export** (Proton Mail Export, or Bridge's "Export"): `<id>.eml` beside
//!   `<id>.metadata.json` (`{"Version":1,"Payload":{"ID","LabelIDs","Time","Size",…}}`), and a
//!   `labels.json` naming the account's labels. A message's mailbox comes from its labels
//!   ([`crate::labels`]), as Bridge would show it.
//! - **A tree of `.eml` files**: a message's mailbox is its directory (`INBOX` at the top).
//! - **The platform's manifest** (`manifest.jsonl` under `mail-exports/<id>/`): one
//!   `{file, sha256, mailbox}` line per message, files sorted, checked as the Data Worker's
//!   `valid_export_entry` checks them.
//!
//! Every path is checked before it names anything: relative, at most 512 bytes, no control
//! characters or backslashes, no empty, `.` or `..` parts.

use std::collections::BTreeMap;

use pigeon_email::{INBOX, valid_mailbox_name};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codes;
use crate::labels::Labels;

/// The longest path taken, in bytes (the platform's limit).
pub const MAX_PATH_BYTES: usize = 512;
/// The most entries one listing may hold.
pub const MAX_ENTRIES: usize = 1_000_000;
/// The longest metadata file read, in bytes.
pub const MAX_METADATA_BYTES: u64 = 1 << 20;
/// The file naming the account's labels.
pub const LABELS_FILE: &str = "labels.json";
/// The platform's manifest of an uploaded export.
pub const MANIFEST_FILE: &str = "manifest.jsonl";

fn problem(message: impl Into<String>, at: &str) -> Problems {
    Problems::one(Problem::error(codes::EXPORT, message).at_path(at))
}

/// Whether `path` is a safe relative path: at most [`MAX_PATH_BYTES`], no control characters
/// or backslashes, no empty, `.` or `..` parts (so no leading slash).
pub fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_BYTES
        && !path.chars().any(char::is_control)
        && !path.contains('\\')
        && path.split('/').all(|p| !matches!(p, "" | "." | ".."))
}

/// The export id of an upload prefix, `mail-exports/<id>/`: 1 to 80 letters, digits, `-` or
/// `_` (the platform's `export_id`).
pub fn export_id(prefix: &str) -> Option<&str> {
    let id = prefix.strip_prefix("mail-exports/")?.strip_suffix('/')?;
    ((1..=80).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
    .then_some(id)
}

/// One file of a listing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    pub path: String,
    pub size: u64,
}

/// What a listing is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    /// `<id>.eml` with `<id>.metadata.json`.
    Proton,
    /// `.eml` files in directories.
    Tree,
    /// The platform's `manifest.jsonl`.
    Manifest,
}

/// One message to read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// The `.eml` file.
    pub file: String,
    pub size: u64,
    /// Its metadata file (Proton's shape); the mailbox is known once that is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<String>,
    /// Its mailbox, when the listing says (a tree).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mailbox: Option<String>,
}

/// A file of the listing that is not read, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Left {
    pub path: String,
    pub reason: String,
}

/// What a listing holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub shape: Shape,
    /// The messages, by file, ascending.
    pub items: Vec<Item>,
    /// The labels file, if there is one (Proton's shape).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<String>,
    /// The manifest, if there is one (the platform's shape): the items come from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<String>,
    /// Files not read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<Left>,
    pub bytes: u64,
}

/// The root a listing's paths share once a single top directory (a zip's) is removed.
fn strip_root(files: &[File]) -> Option<String> {
    let first = files.first()?.path.split_once('/')?.0;
    files
        .iter()
        .all(|f| {
            f.path
                .strip_prefix(first)
                .is_some_and(|r| r.starts_with('/'))
        })
        .then(|| format!("{first}/"))
}

fn lower_ends(path: &str, suffix: &str) -> bool {
    path.len() >= suffix.len()
        && path.is_char_boundary(path.len() - suffix.len())
        && path[path.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// What a listing holds and what to read: `email.protonmail.export` for a listing with an
/// unsafe path, too many entries, or nothing to read.
pub fn plan(mut files: Vec<File>) -> Result<Plan, Problems> {
    if files.len() > MAX_ENTRIES {
        return Err(problem(
            format!("a listing holds at most {MAX_ENTRIES} files"),
            "files",
        ));
    }
    for (i, f) in files.iter().enumerate() {
        if !safe_path(&f.path) {
            return Err(problem(
                "a path is relative, at most 512 bytes, with no control characters, backslashes, or empty, '.' or '..' parts",
                &format!("files.{i}.path"),
            ));
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    if let Some(w) = files.windows(2).find(|w| w[0].path == w[1].path) {
        return Err(problem(format!("{} is listed twice", w[0].path), "files"));
    }
    let root = strip_root(&files).unwrap_or_default();
    let rel = |p: &str| p[root.len()..].to_owned();
    let find = |name: &str| {
        files
            .iter()
            .find(|f| rel(&f.path) == name)
            .map(|f| f.path.clone())
    };

    if let Some(manifest) = find(MANIFEST_FILE) {
        let left = files
            .iter()
            .filter(|f| f.path != manifest && !lower_ends(&f.path, ".eml"))
            .map(|f| Left {
                path: f.path.clone(),
                reason: "not_a_message".into(),
            })
            .collect();
        return Ok(Plan {
            shape: Shape::Manifest,
            items: Vec::new(),
            labels: None,
            manifest: Some(manifest),
            left,
            bytes: 0,
        });
    }

    let by_path: BTreeMap<&str, &File> = files.iter().map(|f| (f.path.as_str(), f)).collect();
    let proton = files.iter().any(|f| lower_ends(&f.path, ".metadata.json"));
    let labels = find(LABELS_FILE);
    let mut items = Vec::new();
    let mut left = Vec::new();
    let mut paired = std::collections::BTreeSet::new();
    for f in &files {
        if lower_ends(&f.path, ".eml") {
            let stem = &f.path[..f.path.len() - 4];
            let metadata = format!("{stem}.metadata.json");
            if proton {
                match by_path.get(metadata.as_str()) {
                    Some(m) if m.size <= MAX_METADATA_BYTES => {
                        paired.insert(metadata.clone());
                        items.push(Item {
                            file: f.path.clone(),
                            size: f.size,
                            metadata: Some(metadata),
                            mailbox: None,
                        });
                    }
                    Some(_) => left.push(Left {
                        path: f.path.clone(),
                        reason: "metadata_too_large".into(),
                    }),
                    None => left.push(Left {
                        path: f.path.clone(),
                        reason: "no_metadata".into(),
                    }),
                }
            } else {
                let r = rel(&f.path);
                let mailbox = r.rsplit_once('/').map_or(INBOX, |(dir, _)| dir).to_owned();
                if !valid_mailbox_name(&mailbox) {
                    left.push(Left {
                        path: f.path.clone(),
                        reason: "bad_mailbox".into(),
                    });
                    continue;
                }
                items.push(Item {
                    file: f.path.clone(),
                    size: f.size,
                    metadata: None,
                    mailbox: Some(mailbox),
                });
            }
        }
    }
    for f in &files {
        let used = lower_ends(&f.path, ".eml")
            || paired.contains(&f.path)
            || labels.as_deref() == Some(f.path.as_str());
        if !used {
            left.push(Left {
                path: f.path.clone(),
                reason: if lower_ends(&f.path, ".metadata.json") {
                    "no_message".into()
                } else {
                    "not_a_message".into()
                },
            });
        }
    }
    left.sort_by(|a, b| a.path.cmp(&b.path));
    if items.is_empty() {
        return Err(problem("the listing holds no message to read", "files"));
    }
    let bytes = items.iter().map(|i| i.size).sum();
    Ok(Plan {
        shape: if proton { Shape::Proton } else { Shape::Tree },
        items,
        labels,
        manifest: None,
        left,
        bytes,
    })
}

/// A message's metadata, as Proton's export writes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metadata {
    pub id: String,
    pub label_ids: Vec<String>,
    /// Seconds since the epoch, as Proton has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default)]
    pub unread: bool,
}

#[derive(Deserialize)]
struct RawMetadata {
    #[serde(rename = "ID")]
    id: String,
    #[serde(rename = "LabelIDs", default)]
    label_ids: Vec<String>,
    #[serde(rename = "Time", default)]
    time: Option<i64>,
    #[serde(rename = "Size", default)]
    size: Option<u64>,
    #[serde(rename = "Unread", default)]
    unread: Option<u8>,
}

impl Metadata {
    /// Reads `<id>.metadata.json` (the `Payload` of a versioned file, or the bare object).
    pub fn parse(text: &str) -> Result<Self, Problems> {
        let bad = |why: String| {
            Problems::one(
                Problem::error(
                    codes::METADATA,
                    format!("the metadata does not read: {why}"),
                )
                .at_path("metadata"),
            )
        };
        let v: Value = serde_json::from_str(text).map_err(|e| bad(e.to_string()))?;
        let payload = v.get("Payload").cloned().unwrap_or(v);
        let raw: RawMetadata = serde_json::from_value(payload).map_err(|e| bad(e.to_string()))?;
        if raw.id.is_empty() || raw.id.len() > 256 || raw.id.chars().any(char::is_control) {
            return Err(bad("the ID is 1 to 256 printable characters".into()));
        }
        Ok(Metadata {
            id: raw.id,
            label_ids: raw.label_ids,
            time: raw.time,
            size: raw.size,
            unread: raw.unread.unwrap_or(0) == 1,
        })
    }

    /// Where the message sits: its mailbox, that mailbox's special use, and its labels.
    pub fn place(&self, labels: &Labels) -> (String, Option<String>, Vec<String>) {
        labels.place(&self.label_ids)
    }
}

/// One line of the platform's `manifest.jsonl`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub file: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mailbox: Option<String>,
}

impl Entry {
    /// Its mailbox, `INBOX` unless named.
    pub fn mailbox(&self) -> &str {
        self.mailbox.as_deref().unwrap_or(INBOX)
    }

    /// Whether the entry is one the Data Worker takes after `previous`: a safe `.eml` path in
    /// ascending order, a mailbox name, a lower-case hex SHA-256.
    pub fn valid(&self, previous: Option<&str>) -> bool {
        safe_path(&self.file)
            && lower_ends(&self.file, ".eml")
            && previous.is_none_or(|p| p < self.file.as_str())
            && valid_mailbox_name(self.mailbox())
            && self.sha256.len() == 64
            && self
                .sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    }
}

/// The entries of a manifest's text, from byte `offset` (the import's cursor) to the last
/// whole line, each with the offset after it. `email.protonmail.export` at the first entry
/// that does not read or is out of order.
pub fn manifest_entries(
    text: &str,
    offset: usize,
    previous: Option<&str>,
) -> Result<Vec<(Entry, usize)>, Problems> {
    let mut out: Vec<(Entry, usize)> = Vec::new();
    let mut at = offset;
    let rest = text
        .get(offset..)
        .ok_or_else(|| problem("the offset is past the manifest", "offset"))?;
    for line in rest.split_inclusive('\n') {
        if !line.ends_with('\n') {
            break;
        }
        at += line.len();
        if line.trim().is_empty() {
            continue;
        }
        let e: Entry = serde_json::from_str(line).map_err(|_| {
            problem(
                "a manifest line does not read",
                &format!("manifest@{}", at - line.len()),
            )
        })?;
        let prev = out.last().map(|(e, _)| e.file.as_str()).or(previous);
        if !e.valid(prev) {
            return Err(problem(
                "a manifest entry is not a sorted, safe .eml path with a mailbox and a SHA-256",
                &format!("manifest@{}", at - line.len()),
            ));
        }
        out.push((e, at));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(path: &str, size: u64) -> File {
        File {
            path: path.into(),
            size,
        }
    }

    #[test]
    fn paths_are_checked() {
        assert!(safe_path("a/b.eml"));
        for bad in [
            "",
            "/a.eml",
            "a//b.eml",
            "../a.eml",
            "a/./b.eml",
            "a\\b.eml",
            "a\nb.eml",
        ] {
            assert!(!safe_path(bad), "{bad:?}");
        }
        assert!(!safe_path(&"a".repeat(513)));
        assert_eq!(export_id("mail-exports/export-a/"), Some("export-a"));
        assert_eq!(export_id("mail-exports/a.b/"), None);
        assert_eq!(export_id("other/export-a/"), None);
    }

    #[test]
    fn a_proton_export_pairs_messages_with_metadata() {
        let p = plan(vec![
            f("export/labels.json", 10),
            f("export/b.eml", 5),
            f("export/b.metadata.json", 2),
            f("export/a.eml", 3),
            f("export/a.metadata.json", 2),
            f("export/c.eml", 3),
            f("export/d.metadata.json", 2),
        ])
        .expect("a plan");
        assert_eq!(p.shape, Shape::Proton);
        assert_eq!(p.labels.as_deref(), Some("export/labels.json"));
        let files: Vec<&str> = p.items.iter().map(|i| i.file.as_str()).collect();
        assert_eq!(files, ["export/a.eml", "export/b.eml"]);
        assert_eq!(p.bytes, 8);
        let reasons: Vec<&str> = p.left.iter().map(|l| l.reason.as_str()).collect();
        assert_eq!(reasons, ["no_metadata", "no_message"]);
    }

    #[test]
    fn a_tree_names_mailboxes_by_directory() {
        let p = plan(vec![
            f("a.eml", 1),
            f("Archive/2025/b.eml", 1),
            f("notes.txt", 1),
        ])
        .expect("a plan");
        assert_eq!(p.shape, Shape::Tree);
        let boxes: Vec<_> = p.items.iter().map(|i| i.mailbox.as_deref()).collect();
        assert_eq!(boxes, [Some("Archive/2025"), Some("INBOX")]);
        assert!(plan(vec![f("../a.eml", 1)]).is_err());
        assert!(plan(vec![f("notes.txt", 1)]).is_err());
    }

    #[test]
    fn a_manifest_is_read_in_order() {
        let sha = "a".repeat(64);
        let text = format!(
            "{{\"file\":\"a.eml\",\"sha256\":\"{sha}\"}}\n{{\"file\":\"b.eml\",\"sha256\":\"{sha}\",\"mailbox\":\"Sent\"}}\n{{\"file\":\"c.eml\""
        );
        let all = manifest_entries(&text, 0, None).expect("entries");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].0.mailbox(), "INBOX");
        let next = manifest_entries(&text, all[0].1, Some("a.eml")).expect("entries");
        assert_eq!(next.len(), 1);
        assert!(manifest_entries(&text, all[0].1, Some("b.eml")).is_err());
        let p = plan(vec![f("manifest.jsonl", 9), f("a.eml", 1)]).expect("a plan");
        assert_eq!(p.shape, Shape::Manifest);
    }

    #[test]
    fn metadata_reads() {
        let m = Metadata::parse(
            r#"{"Version":1,"Payload":{"ID":"m1","LabelIDs":["0","5"],"Time":1700000000,"Size":12,"Unread":1}}"#,
        )
        .expect("it reads");
        assert_eq!(m.label_ids, ["0", "5"]);
        assert!(m.unread);
        assert_eq!(m.place(&Labels::system()).0, "INBOX");
        assert!(Metadata::parse(r#"{"ID":""}"#).is_err());
    }
}
