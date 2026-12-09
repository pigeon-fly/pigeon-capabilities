//! Each mailbox's cursor: where its reading is, by UIDVALIDITY and UID, and what it held.
//! Ported from the platform's `FolderCursor` (`ingest/mail_backfill/imap.rs`): `observe`
//! starts a mailbox again when its UIDVALIDITY changes, and `refresh` keeps every cursor
//! across a new listing, marking a mailbox that is gone `disappeared`.

use std::collections::{BTreeMap, BTreeSet};

use pigeon_email::{Mailbox, Skip};
use serde::{Deserialize, Serialize};

/// What a mailbox held, in this and earlier runs of the import.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Counts {
    pub examined: u64,
    pub stored: u64,
    pub duplicates: u64,
    pub failed: u64,
    pub skipped: u64,
    pub bytes_read: u64,
    pub bytes_written: u64,
}

/// One mailbox's cursor, by its raw name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    /// The name shown.
    pub mailbox: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub special_use: Vec<String>,
    /// Why it is not read, if it is not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip: Option<Skip>,
    /// The skip a manifest line already says (the platform's `manifest_skip_reason`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub noted: Option<Skip>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uid_validity: Option<u32>,
    /// The highest UID of this epoch: messages after it are the next run's.
    pub high_uid: u32,
    /// Every UID at or below it is finished.
    pub last_uid: u32,
    /// The messages it held when examined (this epoch).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<u64>,
    /// Messages finished this epoch.
    pub epoch_examined: u64,
    pub done: bool,
    pub counts: Counts,
}

impl Folder {
    /// A cursor for a mailbox shown as `mailbox`, not yet examined.
    pub fn new(mailbox: &str) -> Self {
        Folder {
            mailbox: mailbox.to_owned(),
            ..Folder::default()
        }
    }

    /// Takes an `EXAMINE`'s answer. A first look or a changed UIDVALIDITY starts an epoch:
    /// the high-water mark is `uid_next - 1` and reading starts at the first UID. A cursor
    /// that knows its UIDVALIDITY but not its epoch (the CLI's) keeps its place and takes the
    /// high-water mark. Answers whether a known UIDVALIDITY changed.
    pub fn observe(&mut self, uid_validity: u32, uid_next: u32, exists: u32) -> bool {
        if self.uid_validity == Some(uid_validity) {
            if self.expected.is_none() {
                self.high_uid = uid_next.saturating_sub(1).max(self.last_uid);
                self.expected = Some(u64::from(exists));
                self.done = false;
            }
            return false;
        }
        let changed = self.uid_validity.is_some();
        self.uid_validity = Some(uid_validity);
        self.high_uid = uid_next.saturating_sub(1);
        self.last_uid = 0;
        self.expected = Some(u64::from(exists));
        self.epoch_examined = 0;
        self.done = false;
        changed
    }
}

/// Takes a new listing, keeping every cursor's place: a mailbox listed again keeps it, one
/// that returns from a skip is read again, one that is gone is `disappeared` (and done).
/// Answers whether every mailbox is done.
pub fn refresh(folders: &mut BTreeMap<String, Folder>, listing: Vec<Mailbox>) -> bool {
    let mut found = BTreeSet::new();
    for m in listing {
        if !found.insert(m.raw.clone()) {
            continue;
        }
        let f = folders.entry(m.raw).or_insert_with(|| Folder::new(&m.name));
        f.mailbox = m.name;
        f.special_use = m.special_use;
        if f.skip.is_some() && m.skip.is_none() {
            f.done = false;
        }
        f.skip = m.skip;
        if f.skip.is_some() {
            f.done = true;
        }
    }
    for (raw, f) in folders.iter_mut() {
        if !found.contains(raw) {
            f.done = true;
            f.skip = Some(Skip::Disappeared);
        }
    }
    folders.values().all(|f| f.done)
}

/// One mailbox, for a report or the console.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub raw: String,
    pub mailbox: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub special_use: Vec<String>,
    /// The messages it held when examined; none before.
    #[serde(default)]
    pub expected: Option<u64>,
    pub done: bool,
    /// Why it is left out; none when it is read.
    #[serde(default)]
    pub skip: Option<Skip>,
    pub counts: Counts,
}

/// Every mailbox's summary, by raw name.
pub fn summaries(folders: &BTreeMap<String, Folder>) -> Vec<Summary> {
    folders
        .iter()
        .map(|(raw, f)| Summary {
            raw: raw.clone(),
            mailbox: f.mailbox.clone(),
            special_use: f.special_use.clone(),
            expected: f.expected,
            done: f.done,
            skip: f.skip,
            counts: f.counts.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_uidvalidity_starts_again() {
        let mut cli = Folder::new("INBOX");
        cli.uid_validity = Some(7);
        cli.last_uid = 4;
        assert!(!cli.observe(7, 11, 10));
        assert_eq!((cli.high_uid, cli.last_uid), (10, 4));
        let mut f = Folder::new("INBOX");
        assert!(!f.observe(7, 11, 10));
        assert_eq!((f.high_uid, f.last_uid), (10, 0));
        f.last_uid = 6;
        f.epoch_examined = 6;
        assert!(!f.observe(7, 20, 19));
        assert_eq!((f.high_uid, f.last_uid), (10, 6));
        assert!(f.observe(8, 5, 4));
        assert_eq!((f.high_uid, f.last_uid, f.epoch_examined), (4, 0, 0));
    }

    #[test]
    fn a_listing_keeps_cursors_and_marks_the_gone() {
        let mut folders = BTreeMap::new();
        folders.insert("Old".to_owned(), Folder::new("Old"));
        let mut junk = Mailbox::plain("Junk");
        junk.skip = Some(Skip::Excluded);
        let all_done = refresh(&mut folders, vec![Mailbox::plain("INBOX"), junk]);
        assert!(!all_done);
        assert_eq!(folders["Old"].skip, Some(Skip::Disappeared));
        assert!(folders["Junk"].done);
        assert!(!folders["INBOX"].done);
    }
}
