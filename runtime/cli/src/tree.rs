//! `pigeon hydrate tree` (runtime 0.21.0): a run's tree, as hydrate keeps it in the space's
//! content bucket under `trees/<run>/` (one CSV part beside each manifest part), read through
//! the console under a read grant (`buckets.read`, 1 MiB a read) and summed up here.
//!
//! - `tree <run>`: files, bytes, by verdict, top-level folders and the count of duplicate
//!   groups (rows sharing a SHA-256). No path list is printed.
//! - `--against <bucket> [--map old=new]...`: each row's path (mapped by the first matching
//!   prefix) looked up among the bucket's keys: new, the same path and size, or the same path
//!   with a different size. Counts only are printed.
//! - `--out <dir>`: `tree.csv` (the parts joined) and, with `--against`, `against.csv`.
//! - `tree --write <run>`: the tree of a run that ran before trees were written proposed as
//!   `buckets.hydrate.tree`, for the approver; the Importer writes it from the run's manifest.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use base64::Engine as _;
use pigeon_buckets_read::RANGE_MAX;
use pigeon_content_browse::{TREE_HEADER, tree_prefix};
use pigeon_runtime_transport::buckets::{BYTES_PATH, BytesAsk, ObjectView};
use pigeon_runtime_transport::console::{FEATURE_BUCKET_READ, FEATURE_WRITES, WRITE_PATH};
use serde_json::json;

use crate::bucket::{ask, every_key};
use crate::{
    confirm_proposal, console_at, load, settings, waits_for, worker_with, write_proposed_text,
    write_submission,
};

/// `pigeon hydrate tree`'s arguments.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct TreeArgs {
    /// The run (as `pigeon status` lists it).
    pub run: String,
    /// Propose writing the run's tree (for a run from before trees were written), for the
    /// approver; nothing is read.
    #[arg(long)]
    pub write: bool,
    /// Compare each path with this bucket's keys.
    #[arg(long)]
    pub against: Option<String>,
    /// With --against: a path starting `old` is looked up as starting `new` (repeat for more;
    /// the first that matches is used).
    #[arg(long = "map", value_name = "OLD=NEW")]
    pub maps: Vec<String>,
    /// Write tree.csv (and with --against, against.csv) into this folder.
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// The bucket the tree is in (default: the space's content bucket).
    #[arg(long)]
    pub bucket: Option<String>,
    /// Why, as the card shows it (with --write).
    #[arg(long, default_value = "")]
    pub reason: String,
    /// Propose without asking (with --write).
    #[arg(long)]
    pub yes: bool,
    /// Show the approved tree write of the run (and of its shards) as the console keeps it:
    /// its state, the parts written, the part it reads next and its last error.
    #[arg(long, conflicts_with_all = ["write", "against", "out"])]
    pub status: bool,
    /// Where the console answers (default: https://<the lent name>).
    #[arg(long)]
    pub origin: Option<String>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// The approved tree writes the console's status lists (runtime 0.21.1), one line each: those
/// of run `only` and its shards (`<run>-s<n>`), or all.
pub fn tree_lines(st: &serde_json::Value, only: Option<&str>, now_ms: i64) -> String {
    let str_of = |v: &serde_json::Value| v.as_str().unwrap_or("").to_owned();
    let mut out = String::new();
    for t in st["trees"].as_array().into_iter().flatten() {
        let run = str_of(&t["run"]);
        if let Some(o) = only
            && run != o
            && !run
                .strip_prefix(o)
                .and_then(|r| r.strip_prefix("-s"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            continue;
        }
        let at = t["updated_ms"].as_i64().or(t["queued_ms"].as_i64());
        let ago = at
            .map(|a| format!(", {} min ago", (now_ms - a).max(0) / 60_000))
            .unwrap_or_default();
        out.push_str(&format!(
            "tree {run}: {}, {} part(s) written, next part {}{ago}\n",
            str_of(&t["status"]),
            t["parts"].as_u64().unwrap_or_default(),
            t["next"].as_u64().unwrap_or_default(),
        ));
        if let Some(e) = t["error"].as_str() {
            out.push_str(&format!("  last error: {e}\n"));
        }
    }
    out
}

/// The space's `Importer` as it last noted itself (runtime 0.21.2): its last alarm, its last
/// order and its last error, one line each; nothing when the status has none.
pub fn importer_lines(st: &serde_json::Value, now_ms: i64) -> String {
    let h = &st["importer"];
    if !h.is_object() {
        return String::new();
    }
    let ago = |k: &str| {
        h[k].as_i64()
            .map(|t| format!("{} min ago", (now_ms - t).max(0) / 60_000))
    };
    let mut out = String::new();
    match (ago("alarm_began_ms"), ago("alarm_ended_ms")) {
        (Some(b), Some(e)) => {
            let next = h["next_ms"]
                .as_i64()
                .map(|n| format!(", next in {} min", (n - now_ms).max(0) / 60_000))
                .unwrap_or_default();
            out.push_str(&format!("importer: alarm began {b}, ended {e}{next}\n"));
        }
        (Some(b), None) => out.push_str(&format!("importer: alarm began {b}, not ended\n")),
        _ => out.push_str("importer: no alarm noted\n"),
    }
    if let Some(a) = ago("lost_began_ms") {
        out.push_str(&format!(
            "  an alarm begun {a} never ended, last at stage {}\n",
            h["lost_stage"].as_str().unwrap_or("(none noted)")
        ));
    }
    if let (Some(w), Some(a)) = (h["wake"].as_str(), ago("wake_ms")) {
        out.push_str(&format!("  last woken {a}: {w}\n"));
    }
    if let (Some(o), Some(a)) = (h["order"].as_str(), ago("order_ms")) {
        out.push_str(&format!(
            "  last order {o} ({a}): {}\n",
            h["order_said"].as_str().unwrap_or("")
        ));
    }
    if let (Some(e), Some(a)) = (h["error"].as_str(), ago("error_ms")) {
        out.push_str(&format!("  last error ({a}): {e}\n"));
    }
    out
}

/// One row of a tree, the columns a summary and a comparison use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub verdict: String,
}

/// The fields of one CSV record, as RFC 4180 quotes them; `None` past the last record.
fn record(s: &str, at: &mut usize) -> Option<Vec<String>> {
    let b = s.as_bytes();
    if *at >= b.len() {
        return None;
    }
    let mut fields = Vec::new();
    let mut f = String::new();
    let mut quoted = false;
    let mut i = *at;
    let mut start = i;
    while i < b.len() {
        let c = b[i];
        if quoted {
            if c == b'"' {
                if b.get(i + 1) == Some(&b'"') {
                    f.push_str(&s[start..=i]);
                    i += 2;
                    start = i;
                    continue;
                }
                f.push_str(&s[start..i]);
                quoted = false;
                i += 1;
                start = i;
                continue;
            }
            i += 1;
            continue;
        }
        match c {
            b'"' => {
                f.push_str(&s[start..i]);
                quoted = true;
                i += 1;
                start = i;
            }
            b',' => {
                f.push_str(&s[start..i]);
                fields.push(std::mem::take(&mut f));
                i += 1;
                start = i;
            }
            b'\n' => break,
            _ => i += 1,
        }
    }
    let end = i;
    f.push_str(s[start..end].strip_suffix('\r').unwrap_or(&s[start..end]));
    fields.push(f);
    *at = end + 1;
    Some(fields)
}

/// Every record of `csv`, its header among them.
pub fn records(csv: &str) -> Vec<Vec<String>> {
    let mut at = 0;
    let mut out = Vec::new();
    while let Some(r) = record(csv, &mut at) {
        if !(r.len() == 1 && r[0].is_empty()) {
            out.push(r);
        }
    }
    out
}

/// The parts joined into one CSV: the header once, then each part's rows in order.
pub fn join_parts(parts: &[String]) -> String {
    let mut out = String::from(TREE_HEADER);
    for p in parts {
        let body = p.strip_prefix(TREE_HEADER).unwrap_or(p);
        out.push_str(body);
        if !body.is_empty() && !body.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

/// The rows of a joined tree (its header skipped; a record too short is skipped).
pub fn rows(csv: &str) -> Vec<Row> {
    records(csv)
        .into_iter()
        .filter(|r| r.len() >= 5 && r[0] != "path")
        .map(|r| Row {
            path: r[0].clone(),
            size: r[1].parse().unwrap_or(0),
            sha256: r[2].clone(),
            verdict: r[4].clone(),
        })
        .collect()
}

/// What `tree` prints of a tree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub files: u64,
    pub bytes: u64,
    pub by_verdict: BTreeMap<String, u64>,
    /// Files and bytes under each top-level folder (`(top)` for a key with no folder).
    pub top: BTreeMap<String, (u64, u64)>,
    /// Digests that more than one row has.
    pub duplicate_groups: u64,
    /// Rows in those groups.
    pub duplicate_rows: u64,
}

/// `rows` summed up.
pub fn summary(rows: &[Row]) -> Summary {
    let mut s = Summary::default();
    let mut digests: HashMap<&str, u64> = HashMap::new();
    for r in rows {
        s.files += 1;
        s.bytes += r.size;
        *s.by_verdict.entry(r.verdict.clone()).or_default() += 1;
        let top = match r.path.split_once('/') {
            Some((t, _)) => format!("{t}/"),
            None => "(top)".to_owned(),
        };
        let t = s.top.entry(top).or_default();
        t.0 += 1;
        t.1 += r.size;
        if !r.sha256.is_empty() {
            *digests.entry(r.sha256.as_str()).or_default() += 1;
        }
    }
    for n in digests.values().filter(|n| **n > 1) {
        s.duplicate_groups += 1;
        s.duplicate_rows += n;
    }
    s
}

/// What `tree` prints of a summary.
pub fn summary_text(run: &str, parts: usize, s: &Summary) -> String {
    let mut out = format!(
        "run {run}: {} files, {} bytes, in {parts} part(s)\n",
        s.files, s.bytes
    );
    let verdicts: Vec<String> = s
        .by_verdict
        .iter()
        .map(|(v, n)| format!("{v} {n}"))
        .collect();
    out.push_str(&format!("  by verdict: {}\n", verdicts.join(", ")));
    out.push_str(&format!(
        "  duplicate groups: {} ({} files share a digest)\n",
        s.duplicate_groups, s.duplicate_rows
    ));
    out.push_str("  top-level folders:\n");
    for (t, (n, b)) in &s.top {
        out.push_str(&format!("    {n:>9} files {b:>16} bytes  {t}\n"));
    }
    out
}

/// `--map old=new`s, checked.
pub fn maps(args: &[String]) -> Result<Vec<(String, String)>> {
    args.iter()
        .map(|m| {
            m.split_once('=')
                .map(|(a, b)| (a.to_owned(), b.to_owned()))
                .ok_or_else(|| anyhow!("--map {m}: it is OLD=NEW"))
        })
        .collect()
}

/// `path` with the first of `maps` whose old prefix it starts with replaced by its new one.
pub fn mapped(path: &str, maps: &[(String, String)]) -> String {
    maps.iter()
        .find_map(|(old, new)| {
            path.strip_prefix(old.as_str())
                .map(|rest| format!("{new}{rest}"))
        })
        .unwrap_or_else(|| path.to_owned())
}

/// How a row's path compares with the other bucket's keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Match {
    /// No key at the (mapped) path.
    New,
    /// A key at the path, the same size.
    Same,
    /// A key at the path, a different size.
    SizeDiffers,
}

impl Match {
    pub fn name(self) -> &'static str {
        match self {
            Match::New => "new",
            Match::Same => "same",
            Match::SizeDiffers => "size_differs",
        }
    }
}

/// Each row's (mapped) path looked up among `objects`.
pub fn against(rows: &[Row], objects: &[ObjectView], maps: &[(String, String)]) -> Vec<Match> {
    let sizes: HashMap<&str, u64> = objects.iter().map(|o| (o.key.as_str(), o.size)).collect();
    rows.iter()
        .map(|r| match sizes.get(mapped(&r.path, maps).as_str()) {
            None => Match::New,
            Some(s) if *s == r.size => Match::Same,
            Some(_) => Match::SizeDiffers,
        })
        .collect()
}

/// `against.csv`: each row's path, the path looked up, its size, and how it compares.
pub fn against_csv(rows: &[Row], matches: &[Match], maps: &[(String, String)]) -> String {
    use pigeon_content_browse::paths::field;
    let mut out = String::from("path,mapped,size,match\n");
    for (r, m) in rows.iter().zip(matches) {
        out.push_str(&format!(
            "{},{},{},{}\n",
            field(&r.path),
            field(&mapped(&r.path, maps)),
            r.size,
            m.name()
        ));
    }
    out
}

/// What `--against` prints: the count of each.
pub fn against_text(bucket: &str, matches: &[Match]) -> String {
    let mut n: BTreeMap<Match, u64> = BTreeMap::new();
    for m in matches {
        *n.entry(*m).or_default() += 1;
    }
    let c = |m| n.get(&m).copied().unwrap_or(0);
    format!(
        "against {bucket}: {} new, {} the same path and size, {} the same path with a different size\n",
        c(Match::New),
        c(Match::Same),
        c(Match::SizeDiffers)
    )
}

/// `pigeon hydrate tree`.
pub async fn run(root: &Path, a: &TreeArgs) -> Result<()> {
    let r = load(root)?;
    if !settings(&r).runs_executor() {
        bail!(
            "{} names no console: a run's tree is read through a space's console",
            pigeon_spaces::host::PATH
        );
    }
    if !pigeon_content_manifest::valid_run(&a.run) {
        bail!("{} is not a run id", a.run);
    }
    let c = console_at(&r, a.origin.as_deref())?;
    if a.status {
        let st: serde_json::Value = c
            .get(pigeon_runtime_transport::console::STATUS_PATH)
            .await?;
        print!("{}", importer_lines(&st, now_ms()));
        let lines = tree_lines(&st, Some(&a.run), now_ms());
        if lines.is_empty() {
            if st.get("trees").is_none() {
                bail!("the Worker does not show trees (runtime 0.21.1 or later does)");
            }
            println!("no tree write of run {} is kept", a.run);
        } else {
            print!("{lines}");
        }
        return Ok(());
    }
    if a.write {
        worker_with(&c, FEATURE_WRITES, "a capability write as a proposal").await?;
        let space = &r.space.record.id;
        let change = json!({"space": space, "run": a.run}).to_string();
        let reason = if a.reason.trim().is_empty() {
            format!("write run {}'s tree", a.run)
        } else {
            a.reason.clone()
        };
        let sub = write_submission(
            space,
            pigeon_buckets_hydrate::NAME,
            "tree",
            &change,
            &reason,
        )?;
        confirm_proposal(a.yes, &format!("propose writing run {}'s tree?", a.run))?;
        let (status, answer) = c.post_any(WRITE_PATH, &sub).await?;
        if !(200..300).contains(&status) {
            bail!(
                "the console refused it (HTTP {status}): {}",
                answer["error"].as_str().unwrap_or("no reason given")
            );
        }
        print!("{}", write_proposed_text(&answer, &waits_for(&r, &c)));
        return Ok(());
    }
    worker_with(&c, FEATURE_BUCKET_READ, "reads under a read grant").await?;
    let bucket = match &a.bucket {
        Some(b) => b.clone(),
        None => settings(&r)
            .content_bucket()
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("the settings name no content bucket: give --bucket"))?,
    };
    let maps = maps(&a.maps)?;
    let mut keys = every_key(&c, &bucket, &tree_prefix(&a.run)).await?;
    keys.retain(|o| o.key.ends_with(".csv"));
    keys.sort_by(|x, y| x.key.cmp(&y.key));
    if keys.is_empty() {
        bail!(
            "run {} has no tree in {bucket}: propose one with `pigeon hydrate tree --write {}`",
            a.run,
            a.run
        );
    }
    let mut parts = Vec::with_capacity(keys.len());
    for o in &keys {
        parts.push(read_whole(&c, &bucket, o).await?);
    }
    let csv = join_parts(&parts);
    let rows = rows(&csv);
    print!("{}", summary_text(&a.run, parts.len(), &summary(&rows)));
    let compared = match &a.against {
        Some(other) => {
            let objects = every_key(&c, other, "").await?;
            let m = against(&rows, &objects, &maps);
            print!("{}", against_text(other, &m));
            Some(against_csv(&rows, &m, &maps))
        }
        None => None,
    };
    if let Some(dir) = &a.out {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join("tree.csv"), &csv)?;
        eprintln!("tree.csv written to {}", dir.display());
        if let Some(text) = compared {
            std::fs::write(dir.join("against.csv"), text)?;
            eprintln!("against.csv written to {}", dir.display());
        }
    }
    Ok(())
}

/// One object's bytes as text, read 1 MiB at a time.
async fn read_whole(c: &crate::http::Console, bucket: &str, o: &ObjectView) -> Result<String> {
    let mut bytes = Vec::with_capacity(o.size as usize);
    while (bytes.len() as u64) < o.size {
        let offset = bytes.len() as u64;
        let a = ask(
            c,
            BYTES_PATH,
            &BytesAsk {
                bucket: bucket.to_owned(),
                key: o.key.clone(),
                offset,
                length: RANGE_MAX.min(o.size - offset),
                lighter: false,
            },
        )
        .await?;
        let got = base64::engine::general_purpose::STANDARD
            .decode(a["base64"].as_str().unwrap_or(""))
            .map_err(|e| anyhow!("the bytes do not read: {e}"))?;
        if got.is_empty() {
            bail!("{} read short at {offset} of {} bytes", o.key, o.size);
        }
        bytes.extend(got);
    }
    String::from_utf8(bytes).map_err(|_| anyhow!("{} is not UTF-8", o.key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn o(key: &str, size: u64) -> ObjectView {
        ObjectView {
            key: key.to_owned(),
            size,
            ..Default::default()
        }
    }

    const PART_0: &str = "path,size,sha256,blob,verdict,reason,flags,depth,parent\n\
        example/a.jpg,10,bb,blobs/x,upload,new,,0,\n\
        \"example/b, c.txt\",5,cc,blobs/y,upload,new,,0,\n";
    const PART_1: &str = "path,size,sha256,blob,verdict,reason,flags,depth,parent\n\
        other/a.jpg,10,bb,,duplicate,seen_in_run,,0,\n\
        \"say \"\"hi\"\".txt\",3,,,skipped,flagged,\"encrypted,too_large\",0,\n";

    #[test]
    fn parts_join_under_one_header_and_quoted_fields_read_back() {
        let csv = join_parts(&[PART_0.to_owned(), PART_1.to_owned()]);
        assert_eq!(csv.matches("path,size").count(), 1);
        let rows = rows(&csv);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1].path, "example/b, c.txt");
        assert_eq!(rows[3].path, "say \"hi\".txt");
        assert_eq!(rows[3].verdict, "skipped");
        assert_eq!(records(&csv)[4][6], "encrypted,too_large");
    }

    #[test]
    fn a_summary_counts_verdicts_top_folders_and_duplicate_groups() {
        let s = summary(&rows(&join_parts(&[PART_0.into(), PART_1.into()])));
        assert_eq!((s.files, s.bytes), (4, 28));
        assert_eq!(s.by_verdict["upload"], 2);
        assert_eq!(s.by_verdict["duplicate"], 1);
        assert_eq!(s.top["example/"], (2, 15));
        assert_eq!(s.top["(top)"], (1, 3));
        assert_eq!((s.duplicate_groups, s.duplicate_rows), (1, 2));
        let text = summary_text("run-1", 2, &s);
        assert!(text.contains("4 files, 28 bytes, in 2 part(s)"));
        assert!(!text.contains("a.jpg"), "no path is printed");
    }

    #[test]
    fn paths_map_by_the_first_prefix_and_compare_by_size() {
        let maps = maps(&["example/=photos/".into(), "other/=x/".into()]).unwrap();
        assert!(super::maps(&["nope".into()]).is_err());
        assert_eq!(mapped("example/a.jpg", &maps), "photos/a.jpg");
        assert_eq!(mapped("say.txt", &maps), "say.txt");
        let rows = rows(&join_parts(&[PART_0.into(), PART_1.into()]));
        let objects = [o("photos/a.jpg", 10), o("photos/b, c.txt", 6)];
        let m = against(&rows, &objects, &maps);
        assert_eq!(m, [Match::Same, Match::SizeDiffers, Match::New, Match::New]);
        assert!(against_text("b", &m).contains("2 new, 1 the same path and size, 1 "));
        let csv = against_csv(&rows, &m, &maps);
        assert!(csv.contains("\"example/b, c.txt\",\"photos/b, c.txt\",5,size_differs\n"));
    }

    #[test]
    fn the_status_lists_a_runs_trees_and_its_shards_with_the_last_error() {
        let st = serde_json::json!({"trees": [
            {"run": "run-1-s0", "status": "running", "parts": 8, "next": 8,
             "queued_ms": 0, "updated_ms": 60_000, "error": "x: not written: refused"},
            {"run": "run-1-s1", "status": "done", "parts": 3, "next": 3, "queued_ms": 0},
            {"run": "run-1-sx", "status": "queued", "parts": 0, "next": 0, "queued_ms": 0},
            {"run": "run-2", "status": "queued", "parts": 0, "next": 0, "queued_ms": 0},
        ]});
        let only = tree_lines(&st, Some("run-1"), 180_000);
        assert_eq!(
            only,
            "tree run-1-s0: running, 8 part(s) written, next part 8, 2 min ago\n  \
             last error: x: not written: refused\n\
             tree run-1-s1: done, 3 part(s) written, next part 3, 3 min ago\n"
        );
        assert_eq!(tree_lines(&st, None, 0).lines().count(), 5);
        assert_eq!(tree_lines(&serde_json::json!({}), None, 0), "");
    }

    #[test]
    fn the_importer_s_health_is_a_line_each() {
        let st = serde_json::json!({"importer": {
            "alarm_began_ms": 0, "alarm_ended_ms": 60_000, "next_ms": 360_000,
            "order": "/tree run-1", "order_ms": 120_000, "order_said": "run run-1's tree is queued; more to write",
            "error": "the alarm: boom", "error_ms": 0,
        }});
        assert_eq!(
            importer_lines(&st, 180_000),
            "importer: alarm began 3 min ago, ended 2 min ago, next in 3 min\n  \
             last order /tree run-1 (1 min ago): run run-1's tree is queued; more to write\n  \
             last error (3 min ago): the alarm: boom\n"
        );
        assert_eq!(
            importer_lines(&serde_json::json!({"importer": {}}), 0),
            "importer: no alarm noted\n"
        );
        assert_eq!(importer_lines(&serde_json::json!({}), 0), "");
        let st = serde_json::json!({"importer": {
            "alarm_began_ms": 0, "lost_began_ms": 0, "lost_stage": "slices",
            "wake": "overdue", "wake_ms": 60_000,
        }});
        assert_eq!(
            importer_lines(&st, 120_000),
            "importer: alarm began 2 min ago, not ended\n  \
             an alarm begun 2 min ago never ended, last at stage slices\n  \
             last woken 1 min ago: overdue\n"
        );
    }
}
