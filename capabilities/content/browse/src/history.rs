//! A run's history: each manifest line as a page entry, filtered and paged by a cursor. It
//! never attests that bytes are stored. Ported from the platform's `ingest/browse_run.rs`.

use pigeon_content::{Kind, Reason, Verdict};
use pigeon_content_archive::{Flag, NotOpened};
use pigeon_content_manifest::{MailOrigin, ManifestLine, PART_LINES, valid_run};
use serde::{Deserialize, Serialize};

/// The most entries in a page.
pub const MAX_PAGE: usize = 50;
/// Lines a replay frame takes at most.
pub const REPLAY_LINES: usize = 256;
/// Parts past this many lines are browsed from the part itself, not indexed.
pub const LIVE_LINES: usize = PART_LINES;
pub const MAX_PART: u32 = 99_999_999;
/// The most lines a part may hold, for a cursor.
pub const MAX_LINE: usize = 10 * 1024 * 1024;
/// Longer paths are shown cut, and marked so.
pub const PATH_BYTES: usize = 2048;

/// A place in a run's history: a part and a line in it.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Cursor {
    pub part: u32,
    pub line: usize,
}

/// The history verdict names: `upload` reads `stored` (or `would_upload` in a dry run).
pub const VERDICTS: &[&str] = &[
    "stored",
    "duplicate",
    "unchanged",
    "failed",
    "skipped",
    "conflict",
    "would_upload",
    "not_kept",
];

/// A page asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub run: String,
    #[serde(default)]
    pub cursor: Cursor,
    pub verdict: Option<String>,
    /// A reason, a flag or a `not_opened` reason.
    pub reason: Option<String>,
    pub limit: Option<usize>,
    pub replay: Option<bool>,
}

fn atom(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

impl Query {
    /// Whether it is well formed.
    pub fn valid(&self) -> bool {
        valid_run(&self.run)
            && self.cursor.part <= MAX_PART
            && self.cursor.line <= MAX_LINE
            && self.limit.is_none_or(|n| (1..=MAX_PAGE).contains(&n))
            && self
                .verdict
                .as_deref()
                .is_none_or(|s| VERDICTS.contains(&s))
            && self.reason.as_deref().is_none_or(atom)
    }

    /// Whether `entry` is one it asks for.
    pub fn matches(&self, entry: &RunEntry) -> bool {
        self.verdict
            .as_deref()
            .is_none_or(|wanted| entry.verdict == wanted)
            && self.reason.as_deref().is_none_or(|wanted| {
                name(&entry.reason) == wanted
                    || entry.not_opened.is_some_and(|n| name(&n.reason) == wanted)
                    || entry.flags.iter().any(|f| name(f) == wanted)
            })
    }
}

fn name<T: Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::String(s)) => s,
        _ => String::new(),
    }
}

fn path(s: &str) -> &str {
    if s.len() <= PATH_BYTES {
        return s;
    }
    let mut boundary = PATH_BYTES;
    while !s.is_char_boundary(boundary) {
        boundary -= 1;
    }
    &s[..boundary]
}

/// Where an entry came from, its paths cut to [`PATH_BYTES`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryOrigin {
    pub account: String,
    pub bucket: String,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail: Option<MailOrigin>,
}

/// Where a member entry sits in its archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryMember {
    pub path: String,
    pub index: u64,
    pub depth: u32,
}

/// One line of a run's history as a page shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunEntry {
    pub cursor: Cursor,
    pub sighting: String,
    /// One of [`VERDICTS`].
    pub verdict: String,
    pub reason: Reason,
    pub dry_run: bool,
    pub origin: EntryOrigin,
    pub member: Option<EntryMember>,
    pub path_truncated: bool,
    pub sha256: Option<String>,
    pub size: u64,
    pub kind: Kind,
    pub flags: Vec<Flag>,
    /// `extracted_not_kept`, `not_opened` or `flagged`, for an archive.
    pub archive_disposition: Option<String>,
    pub not_opened: Option<NotOpened>,
    pub at_ms: i64,
}

/// The history verdict name of a line's verdict.
pub fn verdict_name(v: Verdict, dry_run: bool) -> &'static str {
    match v {
        Verdict::Upload if dry_run => "would_upload",
        Verdict::Upload => "stored",
        Verdict::WouldUpload => "would_upload",
        Verdict::Duplicate => "duplicate",
        Verdict::Conflict => "conflict",
        Verdict::Failed => "failed",
        Verdict::Skipped => "skipped",
        Verdict::Unchanged => "unchanged",
        Verdict::NotKept => "not_kept",
    }
}

/// The history entry of `line` at `cursor`.
pub fn entry(cursor: Cursor, line: &ManifestLine, dry_run: bool) -> RunEntry {
    let archive_disposition = if line.verdict == Verdict::NotKept {
        Some("extracted_not_kept")
    } else if line.not_opened.is_some() || line.flags.contains(&Flag::NotOpened) {
        Some("not_opened")
    } else if line.kind == Kind::Archive && !line.flags.is_empty() {
        Some("flagged")
    } else {
        None
    };
    RunEntry {
        cursor,
        sighting: line.id.clone(),
        verdict: verdict_name(line.verdict, dry_run).into(),
        reason: line.reason,
        dry_run,
        origin: EntryOrigin {
            account: path(&line.origin.account).into(),
            bucket: path(&line.origin.bucket).into(),
            key: path(&line.origin.key).into(),
            mail: line.origin.mail.clone(),
        },
        member: line.member.as_ref().map(|m| EntryMember {
            path: path(&m.path).into(),
            index: m.index,
            depth: m.depth,
        }),
        path_truncated: line.origin.key.len() > PATH_BYTES
            || line
                .member
                .as_ref()
                .is_some_and(|m| m.path.len() > PATH_BYTES),
        sha256: (line.sha256.len() == 64).then(|| line.sha256.clone()),
        size: line.size,
        kind: line.kind,
        flags: line.flags.clone(),
        archive_disposition: archive_disposition.map(str::to_string),
        not_opened: line.not_opened,
        at_ms: line.at_ms,
    }
}

/// A part's history: its entries, and how many lines it had and how many did not read. A part
/// of more than [`LIVE_LINES`] lines is not indexed (`None`): it is browsed from the part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartHistory {
    pub entries: Vec<RunEntry>,
    pub lines: usize,
    pub invalid: usize,
}

/// The history of part `part`, whose text is `text`.
pub fn part_history(part: u32, text: &str, dry_run: bool) -> Option<PartHistory> {
    let mut out = PartHistory {
        entries: Vec::new(),
        lines: 0,
        invalid: 0,
    };
    for (line, raw) in text.split_inclusive('\n').enumerate() {
        if line == LIVE_LINES {
            return None;
        }
        out.lines += 1;
        let text = raw.strip_suffix('\n').unwrap_or(raw);
        match serde_json::from_str::<ManifestLine>(text) {
            Ok(value) => out
                .entries
                .push(entry(Cursor { part, line }, &value, dry_run)),
            Err(_) => out.invalid += 1,
        }
    }
    Some(out)
}

/// One page of `part`'s history from `query.cursor` (inclusive): the matching entries, at
/// most the query's limit, and the cursor after the last line looked at, if the part goes on.
pub fn page(query: &Query, history: &PartHistory) -> (Vec<RunEntry>, Option<Cursor>) {
    let limit = query.limit.unwrap_or(MAX_PAGE);
    let mut out = Vec::new();
    for e in history
        .entries
        .iter()
        .filter(|e| e.cursor.line >= query.cursor.line)
    {
        if out.len() == limit {
            return (out, Some(e.cursor));
        }
        if query.matches(e) {
            out.push(e.clone());
        }
    }
    (out, None)
}

/// Frames one bounded byte-range read: whole lines, at most [`REPLAY_LINES`], and the bytes
/// consumed. A final partial line waits for the next range unless `eof`.
pub fn replay_frame(bytes: &[u8], eof: bool) -> (Vec<&[u8]>, usize) {
    let mut consumed = 0;
    let mut lines = Vec::new();
    for raw in bytes
        .split_inclusive(|&byte| byte == b'\n')
        .take(REPLAY_LINES)
    {
        if let Some(line) = raw.strip_suffix(b"\n") {
            lines.push(line);
        } else if eof {
            lines.push(raw);
        } else {
            break;
        }
        consumed += raw.len();
    }
    (lines, consumed)
}
