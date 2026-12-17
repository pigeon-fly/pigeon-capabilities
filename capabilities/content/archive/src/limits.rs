//! Limits and flags: what opening one archive may cost, and why a file or member was treated
//! specially.

use serde::{Deserialize, Serialize};

/// How many times its own size an archive may inflate to in all, nested archives included,
/// when that is more than [`Limits::max_total_bytes`]. Four: photos and videos store about 1:1
/// and a nested zip counts twice, while many small members each under the ratio floor still
/// stop.
pub const EXPANSION_FACTOR: u64 = 4;

/// The limits for one top-level archive, nested archives included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Archives nested deeper than this are kept as files. The top level is depth 0.
    pub max_depth: u32,
    pub max_entries: u64,
    pub max_member_bytes: u64,
    /// Inflated over compressed, checked for members over [`Limits::ratio_floor`] bytes.
    pub max_ratio: u64,
    /// 64 MiB: a member no larger costs little whatever its ratio (the host stops it at its
    /// declared size, and the budget still counts it). Mostly-empty files (a database, a disk
    /// image) often compress past 200:1.
    pub ratio_floor: u64,
    /// Inflated bytes in all: the floor of an archive's budget ([`Limits::for_archive`]).
    pub max_total_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_depth: 3,
            max_entries: 100_000,
            max_member_bytes: 8 << 30,
            max_ratio: 200,
            ratio_floor: 64 << 20,
            max_total_bytes: 32 << 30,
        }
    }
}

impl Limits {
    /// The limits a top-level archive of `compressed` bytes opens under, in a scratch of
    /// `capacity` bytes: its total may reach `max_total_bytes` (no more than the scratch
    /// holds) or [`EXPANSION_FACTOR`] times its own size, whichever is more.
    pub fn for_archive(&self, compressed: u64, capacity: u64) -> Limits {
        let mut limits = self.clone();
        limits.max_total_bytes = self
            .max_total_bytes
            .min(capacity)
            .max(compressed.saturating_mul(EXPANSION_FACTOR));
        limits
    }
}

/// Why a file or member was treated specially. Snake case; joined by commas in the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Flag {
    Encrypted,
    UnsafePath,
    Symlink,
    BombSuspect,
    TooManyEntries,
    MemberTooLarge,
    DepthLimit,
    CrcMismatch,
    Unreadable,
    /// An archive type not opened (tar, gzip, 7z, rar), or a document container.
    NotOpened,
    /// Larger than the scratch: hashed while streaming, not opened.
    OverSpool,
    /// Larger than the destination takes in this run: not read, listed in the report.
    TooLarge,
    /// An original with an exact link to its transform output, in a run that skips those.
    Transformed,
    /// A zip whose directory names the same name twice, so not every member was extracted.
    DuplicateNames,
    /// A zip that fits the scratch but whose walk does not.
    OverScratch,
    /// A historical message stored whole whose MIME details could not be extracted.
    ParseFailed,
    /// A historical message over the live routing limit, read with bounded I/O.
    OversizeStreamed,
}

impl Flag {
    /// Whether a zip's own line with this flag says it was kept whole, not opened completely,
    /// so a run that reopens kept archives reads it again rather than skipping it unchanged.
    pub fn reopens(self) -> bool {
        matches!(
            self,
            Flag::NotOpened
                | Flag::OverSpool
                | Flag::OverScratch
                | Flag::BombSuspect
                | Flag::TooManyEntries
        )
    }

    /// Whether a flag on an archive's own line means it was not opened completely.
    pub fn breaks(self) -> bool {
        matches!(
            self,
            Flag::Unreadable
                | Flag::BombSuspect
                | Flag::TooManyEntries
                | Flag::DuplicateNames
                | Flag::OverScratch
        )
    }

    /// The flags of an index's comma-separated column; unknown names are left out.
    pub fn parse_list(text: &str) -> Vec<Flag> {
        text.split(',')
            .filter(|f| !f.is_empty())
            .filter_map(|f| serde_json::from_value(serde_json::Value::String(f.to_string())).ok())
            .collect()
    }
}

/// One entry of an archive's central directory, as the host's reader lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Its position in the directory, from 0.
    pub index: u64,
    /// The name as stored, escaped for display ([`escape_name`]).
    pub raw_name: String,
    /// The normalised path ([`safe_path`]).
    pub path: String,
    pub declared_size: u64,
    pub compressed_size: u64,
    #[serde(default)]
    pub is_dir: bool,
    /// Flags from the directory alone: `encrypted`, `unsafe_path`, `symlink`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<Flag>,
}

/// The inflated bytes budget shared by an archive and the archives nested in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    pub limits: Limits,
    /// Inflated bytes admitted so far.
    pub used: u64,
    /// Entries seen so far.
    pub entries: u64,
}

impl Budget {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            used: 0,
            entries: 0,
        }
    }

    /// Counts one more entry: `too_many_entries` once the limit is reached.
    pub fn take_entry(&mut self) -> Result<(), Flag> {
        if self.entries >= self.limits.max_entries {
            return Err(Flag::TooManyEntries);
        }
        self.entries += 1;
        Ok(())
    }

    /// Admits a member before it is inflated, from its directory entry: `encrypted` and
    /// `symlink` are not opened; over `max_member_bytes` is `member_too_large`; a ratio over
    /// `max_ratio` above the floor, or a total over the budget, is `bomb_suspect`. An admitted
    /// member's declared size counts against the budget (the host stops it at that size).
    pub fn admit(&mut self, entry: &Entry) -> Result<(), Flag> {
        for f in [Flag::Encrypted, Flag::Symlink] {
            if entry.flags.contains(&f) {
                return Err(f);
            }
        }
        if entry.declared_size > self.limits.max_member_bytes {
            return Err(Flag::MemberTooLarge);
        }
        if entry.declared_size > self.limits.ratio_floor
            && entry.declared_size
                > entry
                    .compressed_size
                    .max(1)
                    .saturating_mul(self.limits.max_ratio)
        {
            return Err(Flag::BombSuspect);
        }
        let total = self.used.saturating_add(entry.declared_size);
        if total > self.limits.max_total_bytes {
            return Err(Flag::BombSuspect);
        }
        self.used = total;
        Ok(())
    }
}

/// Normalises a stored member name: `\` to `/`, no leading `/` or drive letter, no `.` or `..`
/// segments. Answers the path and whether the name was unsafe (it needed any of that, or holds
/// a control character). A member name is never used as a path on any host.
pub fn safe_path(raw: &str) -> (String, bool) {
    let flat = raw.replace('\\', "/");
    let mut rest = flat.as_str();
    let b = rest.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        rest = &rest[2..];
    }
    let parts: Vec<&str> = rest
        .split('/')
        .filter(|p| !p.is_empty() && *p != "." && *p != "..")
        .collect();
    let path = parts.join("/");
    let trimmed = raw.strip_suffix('/').unwrap_or(raw);
    let unsafe_path = path != trimmed || raw.chars().any(|c| c.is_control());
    (path, unsafe_path)
}

/// Control characters escaped, so a raw name is safe to print and store.
pub fn escape_name(raw: &str) -> String {
    raw.chars()
        .flat_map(|c| {
            if c.is_control() {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

impl Limits {
    /// Problems with limits that would open nothing (`content.archive.limits`).
    pub fn check(&self) -> pigeon_kit::Problems {
        let mut p = pigeon_kit::Problems::new();
        for (field, v) in [
            ("max_entries", self.max_entries),
            ("max_member_bytes", self.max_member_bytes),
            ("max_ratio", self.max_ratio),
            ("max_total_bytes", self.max_total_bytes),
        ] {
            if v == 0 {
                p.push(
                    pigeon_kit::Problem::error(
                        crate::codes::LIMITS,
                        format!("`{field}` must be more than 0"),
                    )
                    .at_path(format!("limits.{field}")),
                );
            }
        }
        p
    }
}
