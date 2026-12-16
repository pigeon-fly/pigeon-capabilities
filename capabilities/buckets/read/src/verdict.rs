//! What `buckets.hydrate` would do with a zip, from its size and its directory alone: open
//! it completely, or keep it whole, and why. Its constants are hydrate's own, kept here, in a
//! part both may use (a job is never a dependency): hydrate's tests check that the two agree
//! (`buckets.hydrate`'s `tests/read_verdict.rs`), so they cannot drift apart unseen.

use pigeon_content_archive::{
    Budget, Directory, Flag, Limits, Member, NotOpened, NotOpenedReason, classify, plan,
};
use serde::{Deserialize, Serialize};

/// `buckets.hydrate::SINGLE_MAX`: objects larger than this are uploaded in parts, and a zip
/// larger than this is never held whole to open (`over_spool`).
pub const SINGLE_MAX: u64 = pigeon_transfer::PART_BYTES;
/// `buckets.hydrate::ARCHIVE_SCRATCH`: what a host holds to walk a zip, the zip and one
/// member at once (`over_scratch` past it).
pub const ARCHIVE_SCRATCH: u64 = 2 * SINGLE_MAX;
/// `buckets.hydrate::MEMBERS_MAX`: members walked in one zip at most (`too_many_entries`).
pub const MEMBERS_MAX: u64 = 2000;

/// What hydrate would do with a zip.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    /// Opened completely: every member read or skipped one by one, none stopping the walk.
    pub opened: bool,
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
    /// In a word: `opened`, or its first flag (`over_spool`, `too_many_entries`, …).
    pub fn word(&self) -> String {
        if self.opened {
            return "opened".into();
        }
        self.flags
            .first()
            .and_then(|f| serde_json::to_value(f).ok())
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "kept".into())
    }
}

/// What hydrate (0.5) would do with the zip `key` of `size` bytes whose directory reads as
/// `directory` (or does not, with its flag), its first member `mimetype` when stored, under
/// a job's `limits` and `keep_archives`. As hydrate decides it (`Import::opened`,
/// `Import::settle`): a zip over [`SINGLE_MAX`] is `over_spool`; one whose directory does
/// not read (ZIP64, split, a header that does not read) is `unreadable`; a document or
/// package format is `not_opened`; any other is walked by `content.archive::plan` within
/// [`ARCHIVE_SCRATCH`] and at most [`MEMBERS_MAX`] members.
pub fn hydrate(
    key: &str,
    size: u64,
    directory: Result<&Directory, Flag>,
    mimetype: Option<&str>,
    limits: &Limits,
    keep_archives: bool,
) -> Verdict {
    let mut v = Verdict::default();
    if size > SINGLE_MAX {
        v.flags.push(Flag::OverSpool);
        return v;
    }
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
    let mut limits = limits.clone();
    limits.max_entries = limits.max_entries.min(MEMBERS_MAX);
    let mut budget = Budget::new(limits.for_archive(size, ARCHIVE_SCRATCH));
    let walk = plan(
        size,
        &dir.raws(),
        ARCHIVE_SCRATCH,
        &mut budget,
        dir.hides,
        keep_archives,
    );
    v.opened = walk.complete();
    v.flags = walk.flags.clone();
    for m in &walk.members {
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
    fn a_zip_over_a_part_is_kept_over_spool() {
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
        assert!(!v.opened);
        assert_eq!(v.flags, [Flag::OverSpool]);
        assert_eq!(v.word(), "over_spool");
    }

    #[test]
    fn too_many_members_and_an_unreadable_directory_keep_it_whole() {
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
        assert!(!v.opened);
        assert_eq!(v.flags, [Flag::TooManyEntries]);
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
