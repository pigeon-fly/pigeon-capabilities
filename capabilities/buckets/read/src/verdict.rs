//! What `buckets.hydrate` would do with a zip, from its size and its directory alone: open
//! it completely, or keep it whole, and why. Its constants are hydrate's own, kept here, in a
//! part both may use (a job is never a dependency): hydrate's tests check that the two agree
//! (`buckets.hydrate`'s `tests/read_verdict.rs`), so they cannot drift apart unseen.

use pigeon_content_archive::{
    Budget, Directory, Flag, Limits, Member, NotOpened, NotOpenedReason, Raw, classify, plan,
};
use serde::{Deserialize, Serialize};

/// `buckets.hydrate::SINGLE_MAX`: objects larger than this are uploaded in parts, and a zip
/// larger than this is never held whole: it is walked by ranges (plan.md X).
pub const SINGLE_MAX: u64 = pigeon_transfer::PART_BYTES;
/// `buckets.hydrate::ARCHIVE_SCRATCH`: what a host holds to walk a zip, the zip and one
/// member at once (walked by ranges past it).
pub const ARCHIVE_SCRATCH: u64 = 2 * SINGLE_MAX;
/// `buckets.hydrate::MEMBERS_MAX`: members walked from the snapshot at most; a zip with
/// more is walked by ranges, its lines given to the manifest as they are decided.
pub const MEMBERS_MAX: u64 = 2000;

/// What hydrate would do with a zip.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    /// Opened completely: every member read or skipped one by one, none stopping the walk.
    pub opened: bool,
    /// Walked by ranges, never held whole (plan.md X): over one part, more members than
    /// [`MEMBERS_MAX`], or a member that does not fit beside it in [`ARCHIVE_SCRATCH`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_ranges: bool,
    /// The flags on the zip's own line: why it is kept whole, if it is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<Flag>,
    /// A document or package format, kept whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_opened: Option<NotOpened>,
    /// Members it would read, and skip (each with its flag: encrypted, a symlink, too large).
    pub read: u64,
    pub skipped: u64,
}

impl Verdict {
    /// In a word: `opened`, `opened by ranges`, or its first flag (`encrypted`, …).
    pub fn word(&self) -> String {
        if self.opened {
            return if self.by_ranges {
                "opened by ranges"
            } else {
                "opened"
            }
            .into();
        }
        if self.by_ranges && self.flags.is_empty() {
            return "by ranges, not checked".into();
        }
        self.flags
            .first()
            .and_then(|f| serde_json::to_value(f).ok())
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "kept".into())
    }
}

/// What hydrate (0.5.2) would do with the zip `key` of `size` bytes whose directory reads
/// as `directory` (or does not, with its flag), its first member `mimetype` when stored,
/// under a job's `limits` and `keep_archives`. As hydrate decides it (`Import::opened`,
/// `Import::paged`): one whose directory does not read (split, a header that does not
/// read) is `unreadable`; a document or package format is `not_opened`; one over
/// [`SINGLE_MAX`], over [`MEMBERS_MAX`] members or not fitting [`ARCHIVE_SCRATCH`] with its
/// largest member is walked by ranges under a budget that only the job's limits bound;
/// any other is walked whole by `content.archive::plan`.
pub fn hydrate(
    key: &str,
    size: u64,
    directory: Result<&Directory, Flag>,
    mimetype: Option<&str>,
    limits: &Limits,
    keep_archives: bool,
) -> Verdict {
    let mut v = Verdict::default();
    let dir = match directory {
        Ok(d) => d,
        Err(flag) => {
            v.flags.push(flag);
            return v;
        }
    };
    let mimetype = mimetype.or(dir.mimetype.as_deref());
    if let Some(found) = classify(key, &dir.names(), mimetype) {
        v.flags.push(Flag::NotOpened);
        v.not_opened = Some(NotOpened {
            reason: NotOpenedReason::DocumentContainer,
            format: found.container,
        });
        return v;
    }
    let raws = dir.raws();
    let entries: Vec<_> = raws
        .iter()
        .enumerate()
        .map(|(i, r)| pigeon_content_archive::entry(i as u64, r))
        .collect();
    let files = entries.iter().filter(|e| !e.is_dir).count() as u64;
    let members = if size > SINGLE_MAX
        || files > MEMBERS_MAX
        || pigeon_content_archive::over_scratch(size, &entries, ARCHIVE_SCRATCH)
    {
        let walked = ranged(&raws, dir.hides, limits, keep_archives, size);
        v.by_ranges = true;
        v.flags = walked.0;
        v.opened = !v.flags.iter().any(|f| f.breaks());
        walked.1
    } else {
        let mut limits = limits.clone();
        limits.max_entries = limits.max_entries.min(MEMBERS_MAX);
        let mut budget = Budget::new(limits.for_archive(size, ARCHIVE_SCRATCH));
        let walk = plan(
            size,
            &raws,
            ARCHIVE_SCRATCH,
            &mut budget,
            dir.hides,
            keep_archives,
        );
        v.opened = walk.complete();
        v.flags = walk.flags.clone();
        walk.members
    };
    for m in &members {
        match m {
            Member::Read { .. } => v.read += 1,
            Member::Skip { .. } => v.skipped += 1,
        }
    }
    v
}

/// A zip walked by ranges: its own line's flags and its members, under a budget that only
/// the job's limits bound (plan.md X).
fn ranged(
    raws: &[Raw],
    hides: bool,
    limits: &Limits,
    keep_archives: bool,
    size: u64,
) -> (Vec<Flag>, Vec<Member>) {
    let mut flags = Vec::new();
    if hides && !keep_archives {
        flags.push(Flag::DuplicateNames);
    }
    let mut budget = Budget::new(limits.for_archive(size, u64::MAX));
    let (members, stop) = pigeon_content_archive::plan_page(0, raws, &mut budget);
    flags.extend(stop);
    (flags, members)
}

/// What hydrate would do with a ZIP64 zip over [`SINGLE_MAX`], whose directory
/// `content.archive` reads only by ranges: it is walked by ranges, its entries `raws` read
/// from the directory with their ZIP64 fields (`hides`: a name repeats).
pub fn hydrate_zip64(
    key: &str,
    raws: &[Raw],
    hides: bool,
    limits: &Limits,
    keep_archives: bool,
    size: u64,
) -> Verdict {
    let mut v = Verdict {
        by_ranges: true,
        ..Verdict::default()
    };
    let names: Vec<String> = raws.iter().map(|r| r.name.clone()).collect();
    if let Some(found) = classify(key, &names, None) {
        v.flags.push(Flag::NotOpened);
        v.not_opened = Some(NotOpened {
            reason: NotOpenedReason::DocumentContainer,
            format: found.container,
        });
        return v;
    }
    let (flags, members) = ranged(raws, hides, limits, keep_archives, size);
    v.flags = flags;
    v.opened = !v.flags.iter().any(|f| f.breaks());
    for m in &members {
        match m {
            Member::Read { .. } => v.read += 1,
            Member::Skip { .. } => v.skipped += 1,
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_content_archive::{directory, zip::stored};

    fn zip(n: usize) -> Vec<u8> {
        let names: Vec<String> = (0..n).map(|i| format!("p/{i}.txt")).collect();
        let members: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"hi"[..])).collect();
        stored(&members)
    }

    #[test]
    fn a_small_zip_is_opened() {
        let z = zip(3);
        let d = directory(&z).expect("reads");
        let v = hydrate(
            "a.zip",
            z.len() as u64,
            Ok(&d),
            None,
            &Limits::default(),
            false,
        );
        assert!(v.opened, "{v:?}");
        assert_eq!((v.read, v.skipped), (3, 0));
        assert_eq!(v.word(), "opened");
    }

    #[test]
    fn a_zip_over_a_part_is_opened_by_ranges() {
        let z = zip(1);
        let d = directory(&z).expect("reads");
        let v = hydrate(
            "a.zip",
            SINGLE_MAX + 1,
            Ok(&d),
            None,
            &Limits::default(),
            false,
        );
        assert!(v.opened && v.by_ranges, "{v:?}");
        assert!(v.flags.is_empty(), "{v:?}");
        assert_eq!(v.read, 1);
        assert_eq!(v.word(), "opened by ranges");
    }

    #[test]
    fn many_members_are_walked_by_ranges_and_an_unreadable_directory_keeps_it_whole() {
        let z = zip(MEMBERS_MAX as usize + 1);
        let d = directory(&z).expect("reads");
        let v = hydrate(
            "a.zip",
            z.len() as u64,
            Ok(&d),
            None,
            &Limits::default(),
            false,
        );
        assert!(v.opened && v.by_ranges, "{v:?}");
        assert_eq!(v.read, MEMBERS_MAX + 1);
        let v = hydrate(
            "a.zip",
            100,
            Err(Flag::Unreadable),
            None,
            &Limits::default(),
            false,
        );
        assert_eq!(v.word(), "unreadable");
    }

    #[test]
    fn a_document_container_is_not_opened() {
        let z = stored(&[
            ("mimetype", b"application/epub+zip"),
            ("META-INF/container.xml", b"<x/>"),
        ]);
        let d = directory(&z).expect("reads");
        let v = hydrate(
            "b.epub",
            z.len() as u64,
            Ok(&d),
            None,
            &Limits::default(),
            false,
        );
        assert!(!v.opened);
        assert_eq!(v.flags, [Flag::NotOpened]);
        assert!(v.not_opened.is_some());
    }
}
