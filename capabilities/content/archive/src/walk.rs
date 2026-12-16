//! A zip's central directory, as the host's reader lists it, turned into what to do with each
//! member: before a byte is inflated.

use serde::{Deserialize, Serialize};

use crate::limits::{Budget, Entry, Flag, escape_name, safe_path};

/// One directory entry as the host's zip reader saw it, before this crate names its path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Raw {
    /// The name as stored.
    pub name: String,
    pub size: u64,
    pub compressed: u64,
    #[serde(default)]
    pub dir: bool,
    #[serde(default)]
    pub encrypted: bool,
    #[serde(default)]
    pub symlink: bool,
}

/// The [`Entry`] at `index` for `raw`: its safe path and the flags its directory entry alone
/// gives (`encrypted`, `unsafe_path`, `symlink`).
pub fn entry(index: u64, raw: &Raw) -> Entry {
    let (path, unsafe_path) = safe_path(&raw.name);
    let mut flags = Vec::new();
    if raw.encrypted {
        flags.push(Flag::Encrypted);
    }
    if unsafe_path {
        flags.push(Flag::UnsafePath);
    }
    if raw.symlink {
        flags.push(Flag::Symlink);
    }
    Entry {
        index,
        raw_name: escape_name(&raw.name),
        path,
        declared_size: raw.size,
        compressed_size: raw.compressed,
        is_dir: raw.dir,
        flags,
    }
}

/// The largest declared size among the entries that would be extracted (not directories,
/// encrypted members or symlinks): the spool room a walk needs for one member at once.
pub fn largest_member(entries: &[Entry]) -> u64 {
    entries
        .iter()
        .filter(|e| {
            !e.is_dir
                && !e
                    .flags
                    .iter()
                    .any(|f| matches!(f, Flag::Encrypted | Flag::Symlink))
        })
        .map(|e| e.declared_size)
        .max()
        .unwrap_or(0)
}

/// Whether a zip of `own` bytes cannot be walked in a scratch of `capacity` bytes: its own
/// bytes and its largest member together are more than the scratch holds. Such a zip is kept
/// whole (`over_scratch`) rather than opened.
pub fn over_scratch(own: u64, entries: &[Entry], capacity: u64) -> bool {
    own.saturating_add(largest_member(entries)) > capacity
}

/// What to do with one member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Member {
    /// Inflate it (at most `entry.declared_size` bytes) and decide it.
    Read { entry: Entry },
    /// Record it unread, with the flag that stopped it.
    Skip { entry: Entry, flag: Flag },
}

/// The walk of one zip: flags on the zip's own line, and each member in directory order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Walk {
    /// Flags for the zip's own line (`over_scratch`, `duplicate_names`, `too_many_entries`,
    /// `bomb_suspect`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<Flag>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Member>,
}

impl Walk {
    /// Whether the zip was opened completely: no flag on its own line that [`Flag::breaks`].
    pub fn complete(&self) -> bool {
        !self.flags.iter().any(|f| f.breaks())
    }
}

/// Plans the walk of a zip of `own` bytes whose directory lists `raws`, in a scratch of
/// `capacity` bytes, charging `budget` (shared with the archives around it). `hides`: the
/// directory's own count is more than its entries (a name repeats), so some bytes cannot be
/// extracted; unless the run keeps archives, the zip's line says so (`duplicate_names`).
/// The walk stops at the first `too_many_entries` or `bomb_suspect`; other refusals
/// (`encrypted`, `symlink`, `member_too_large`) skip the one member.
pub fn plan(
    own: u64,
    raws: &[Raw],
    capacity: u64,
    budget: &mut Budget,
    hides: bool,
    keep_archives: bool,
) -> Walk {
    let entries: Vec<Entry> = raws
        .iter()
        .enumerate()
        .map(|(i, r)| entry(i as u64, r))
        .collect();
    let mut walk = Walk::default();
    if over_scratch(own, &entries, capacity) {
        walk.flags.push(Flag::OverScratch);
        return walk;
    }
    if hides && !keep_archives {
        walk.flags.push(Flag::DuplicateNames);
    }
    let (members, stop) = admit_all(entries, budget);
    walk.members = members;
    walk.flags.extend(stop);
    walk
}

/// One page of a zip's directory walked by ranges (a zip of any size, plan.md X): `raws` its
/// entries in order, the first at index `first`, each admitted against `budget` (kept from
/// page to page) as [`plan`] admits them. Answers the members, and the flag that stops the
/// walk (`too_many_entries`, `bomb_suspect`) when one does: the members before it stand.
pub fn plan_page(first: u64, raws: &[Raw], budget: &mut Budget) -> (Vec<Member>, Option<Flag>) {
    let entries = raws
        .iter()
        .enumerate()
        .map(|(i, r)| entry(first + i as u64, r))
        .collect();
    admit_all(entries, budget)
}

fn admit_all(entries: Vec<Entry>, budget: &mut Budget) -> (Vec<Member>, Option<Flag>) {
    let mut members = Vec::new();
    for entry in entries.into_iter().filter(|e| !e.is_dir) {
        if let Some(flag) = entry
            .flags
            .iter()
            .copied()
            .find(|f| matches!(f, Flag::Encrypted | Flag::Symlink))
        {
            members.push(Member::Skip { entry, flag });
            continue;
        }
        if let Err(flag) = budget.take_entry().and_then(|()| budget.admit(&entry)) {
            if matches!(flag, Flag::TooManyEntries | Flag::BombSuspect) {
                return (members, Some(flag));
            }
            members.push(Member::Skip { entry, flag });
            continue;
        }
        members.push(Member::Read { entry });
    }
    (members, None)
}
