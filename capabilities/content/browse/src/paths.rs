//! A run's tree as CSV: every line's source path beside the blob it was stored as. Hydrate
//! writes one CSV part beside each manifest part, `trees/{run}/{seq:08}.csv`, so a run's tree
//! reads without its manifest: one row per line, in the manifest's order.
//!
//! Columns: `path,size,sha256,blob,verdict,reason,flags,depth,parent`.
//!
//! - `path`: the source key; a member's is its zip's path, `!/` and its path in that zip. A
//!   member of a nested zip (depth 2 and more) is placed under the nested zip's own path when
//!   that zip's line is among the same lines; else under the top-level key, as
//!   [`crate::path`] places it, and `depth` and `parent` (the SHA-256 of the zip holding it)
//!   let a reader place it.
//! - `blob`: the line's `r2_key` when it has one; else, for a verdict that leaves the bytes
//!   held (`upload`, `would_upload`, `duplicate`, `unchanged`; not `not_kept`, whose own bytes
//!   were not written), the blob key of its SHA-256. A dry run's `would_upload` names the key
//!   a real run would write.
//! - `verdict`, `reason` and `flags` are their wire names; flags are joined by `,`.
//!
//! Fields are quoted as RFC 4180 says: one holding a comma, a quote, CR or LF is quoted, its
//! quotes doubled. Lines end with `\n`.

use std::collections::HashMap;

use pigeon_content::{Verdict, blob_key};
use pigeon_content_manifest::{ManifestLine, manifest_part};

use crate::view::{IN_ZIP, path};

/// Where runs' trees are kept in the content bucket, beside `index/` and `ingest/`.
pub const TREES: &str = "trees/";
/// A tree part's header line.
pub const TREE_HEADER: &str = "path,size,sha256,blob,verdict,reason,flags,depth,parent\n";

/// The key of the tree part beside manifest part `seq` of `run`: `trees/{run}/{seq:08}.csv`.
pub fn tree_key(run: &str, seq: u64) -> String {
    format!("{}{seq:08}.csv", tree_prefix(run))
}

/// `trees/{run}/`.
pub fn tree_prefix(run: &str) -> String {
    format!("{TREES}{run}/")
}

/// The blob a line names: its `r2_key`, else the blob key of its digest when its verdict
/// leaves the bytes held (not `not_kept`). Empty when neither.
pub fn blob_of(l: &ManifestLine) -> String {
    if let Some(k) = l.r2_key.as_deref().filter(|k| !k.is_empty()) {
        return k.to_owned();
    }
    if l.verdict.held() && l.verdict != Verdict::NotKept {
        return blob_key(&l.sha256).unwrap_or_default();
    }
    String::new()
}

fn wire<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// One CSV field, quoted when it must be.
pub fn field(s: &str) -> String {
    if s.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

/// The tree rows of `lines`, with the header, in their order.
pub fn tree_csv(lines: &[ManifestLine]) -> String {
    // A nested zip's own path, by its digest, from the lines given.
    let mut zips: HashMap<&str, String> = HashMap::new();
    let mut out = String::from(TREE_HEADER);
    for l in lines {
        let p = match &l.member {
            Some(m) if m.depth > 1 => match zips.get(m.parent_sha256.as_str()) {
                Some(zip) => format!("{zip}{IN_ZIP}{}", m.path),
                None => path(l),
            },
            _ => path(l),
        };
        if l.member.is_some() && !l.sha256.is_empty() {
            zips.entry(l.sha256.as_str()).or_insert_with(|| p.clone());
        }
        let flags: Vec<String> = l.flags.iter().map(wire).collect();
        let (depth, parent) = match &l.member {
            Some(m) => (m.depth.to_string(), m.parent_sha256.clone()),
            None => ("0".to_owned(), String::new()),
        };
        let row = [
            field(&p),
            l.size.to_string(),
            l.sha256.clone(),
            field(&blob_of(l)),
            wire(&l.verdict),
            wire(&l.reason),
            field(&flags.join(",")),
            depth,
            parent,
        ];
        out.push_str(&row.join(","));
        out.push('\n');
    }
    out
}

/// The tree part beside manifest part `part_key` of `run`, from the part's text: its key and
/// its CSV. Lines that do not read as manifest lines are left out. None when `part_key` is not
/// one of `run`'s manifest parts.
pub fn tree_part(run: &str, part_key: &str, body: &str) -> Option<(String, String)> {
    let (of, seq) = manifest_part(part_key)?;
    if of != run {
        return None;
    }
    let lines: Vec<ManifestLine> = body
        .lines()
        .filter_map(|t| serde_json::from_str(t).ok())
        .collect();
    Some((tree_key(run, seq), tree_csv(&lines)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

    fn line(key: &str, member: Option<(&str, &str, u32)>, sha: &str, verdict: &str) -> Value {
        let mut l = json!({
            "id": "1111111111111111111111111111111111111111111111111111111111111111",
            "origin": { "account": "backblaze:home-a", "bucket": "example-source-bucket",
                        "key": key, "listed_size": 10 },
            "sha256": sha, "blake3": "", "size": 10, "mime": "image/jpeg", "kind": "image",
            "norm_name": "x", "verdict": verdict, "reason": "new", "flags": [], "hints": [],
            "at_ms": 1796378400000i64
        });
        if let Some((parent, p, depth)) = member {
            l["member"] = json!({ "parent_sha256": parent, "path": p, "raw_name": p,
                                  "index": 0, "depth": depth, "chain": [0] });
        }
        l
    }
    use serde_json::Value;

    fn lines(v: Vec<Value>) -> Vec<ManifestLine> {
        v.into_iter()
            .map(|v| serde_json::from_value(v).expect("a line"))
            .collect()
    }

    #[test]
    fn a_file_a_duplicate_a_skipped_member_and_a_zip_not_kept() {
        let mut skipped = line("x/p.zip", Some((A, "s.txt", 1)), "", "skipped");
        skipped["flags"] = json!(["encrypted"]);
        skipped["reason"] = json!("flagged");
        let mut kept = line("x/p.zip", None, A, "not_kept");
        kept["reason"] = json!("extracted");
        let csv = tree_csv(&lines(vec![
            line("x/a.jpg", None, B, "upload"),
            line("x/b.jpg", None, B, "duplicate"),
            skipped,
            kept,
        ]));
        let rows: Vec<&str> = csv.lines().collect();
        assert_eq!(rows[0], TREE_HEADER.trim_end());
        let blob = format!("blobs/sha256/bb/bb/{B}");
        assert_eq!(rows[1], format!("x/a.jpg,10,{B},{blob},upload,new,,0,"));
        assert_eq!(rows[2], format!("x/b.jpg,10,{B},{blob},duplicate,new,,0,"));
        assert_eq!(
            rows[3],
            format!("x/p.zip!/s.txt,10,,,skipped,flagged,encrypted,1,{A}")
        );
        assert_eq!(rows[4], format!("x/p.zip,10,{A},,not_kept,extracted,,0,"));
    }

    #[test]
    fn a_nested_member_sits_under_its_zip() {
        let csv = tree_csv(&lines(vec![
            line("x/p.zip", Some((A, "in/q.zip", 1)), C, "upload"),
            line("x/p.zip", Some((C, "deep.txt", 2)), B, "upload"),
            line("x/p.zip", Some((A, "other.txt", 2)), B, "duplicate"),
        ]));
        let rows: Vec<&str> = csv.lines().collect();
        assert!(
            rows[2].starts_with("x/p.zip!/in/q.zip!/deep.txt,"),
            "{}",
            rows[2]
        );
        assert!(rows[2].ends_with(&format!(",2,{C}")));
        // Its zip's line not among them: under the top-level key, depth and parent given.
        assert!(rows[3].starts_with("x/p.zip!/other.txt,"), "{}", rows[3]);
    }

    #[test]
    fn fields_with_commas_quotes_and_newlines_are_quoted() {
        let csv = tree_csv(&lines(vec![line("x/a, \"b\"\nc.txt", None, B, "upload")]));
        assert!(csv.contains("\"x/a, \"\"b\"\"\nc.txt\",10,"), "{csv}");
        assert_eq!(field("plain"), "plain");
        assert_eq!(field("a\rb"), "\"a\rb\"");
    }

    #[test]
    fn a_part_is_read_as_its_manifest_part() {
        let run = "20261213-backblaze-home-a-example-0a1b2c";
        let body = format!(
            "{}\nnot json\n{}\n",
            serde_json::to_string(&line("x/a.jpg", None, B, "upload")).unwrap(),
            serde_json::to_string(&line("x/c.jpg", None, C, "would_upload")).unwrap()
        );
        let key = pigeon_content_manifest::part_key(run, 3);
        let (tk, csv) = tree_part(run, &key, &body).expect("a part");
        assert_eq!(tk, format!("trees/{run}/00000003.csv"));
        assert_eq!(csv.lines().count(), 3);
        assert!(csv.contains(&format!("blobs/sha256/cc/cc/{C},would_upload")));
        assert!(tree_part("another-run", &key, &body).is_none());
        assert!(tree_part(run, "trees/x/00000001.csv", &body).is_none());
    }
}
