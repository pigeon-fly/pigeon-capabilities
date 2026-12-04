//! Mailboxes as a listing names them: the name sent to the server, the name shown, the
//! RFC 6154 special-use attributes and, for one that is left out, why. Shared by every
//! provider (`email.imap`, `email.protonmail`) and the import.

use serde::{Deserialize, Serialize};

/// The mailbox every IMAP server has, in its canonical spelling.
pub const INBOX: &str = "INBOX";

/// The longest mailbox name taken, raw or shown, in bytes (the platform's limit).
pub const MAX_MAILBOX_BYTES: usize = 1024;

/// RFC 6154 SPECIAL-USE attributes, in their canonical spelling.
pub const SPECIAL_USE: [&str; 7] = [
    "\\All",
    "\\Archive",
    "\\Drafts",
    "\\Flagged",
    "\\Junk",
    "\\Sent",
    "\\Trash",
];

/// The canonical spelling of a special-use attribute (`\sent` → `\Sent`), if it is one.
pub fn special_use(flag: &str) -> Option<&'static str> {
    SPECIAL_USE
        .iter()
        .find(|s| s.eq_ignore_ascii_case(flag))
        .copied()
}

/// Why a mailbox is left out of an import.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Skip {
    /// `\Noselect`: a level of the hierarchy, not a mailbox.
    Noselect,
    /// `\NonExistent`.
    Nonexistent,
    /// It was listed before and is gone now.
    Disappeared,
    /// Left out by the preset or the person (junk, trash).
    Excluded,
    /// Its messages are all in another mailbox read instead (Gmail's labels, under All Mail).
    Covered,
    /// Not among the mailboxes the person chose.
    NotChosen,
}

impl Skip {
    /// Its wire word, as the platform's `skip_reason` has it.
    pub fn word(self) -> &'static str {
        match self {
            Skip::Noselect => "noselect",
            Skip::Nonexistent => "nonexistent",
            Skip::Disappeared => "disappeared",
            Skip::Excluded => "excluded",
            Skip::Covered => "covered",
            Skip::NotChosen => "not_chosen",
        }
    }
}

/// One mailbox of a listing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mailbox {
    /// The name as the server sent it, used to open it (modified UTF-7 over IMAP).
    pub raw: String,
    /// The name to show, decoded.
    pub name: String,
    /// Its special-use attributes, canonical, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub special_use: Vec<String>,
    /// Why it is not read, if it is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<Skip>,
}

impl Mailbox {
    /// A selectable mailbox whose raw and shown names are the same.
    pub fn plain(name: &str) -> Self {
        Mailbox {
            raw: name.to_owned(),
            name: name.to_owned(),
            special_use: Vec::new(),
            skip: None,
        }
    }

    /// Whether it is the inbox (`INBOX`, in any case).
    pub fn is_inbox(&self) -> bool {
        self.raw.eq_ignore_ascii_case(INBOX)
    }

    /// Whether it has the special-use attribute `attr` (any case).
    pub fn has(&self, attr: &str) -> bool {
        self.special_use
            .iter()
            .any(|s| s.eq_ignore_ascii_case(attr))
    }
}

/// Whether `name` can name a mailbox: non-empty, at most [`MAX_MAILBOX_BYTES`], no control
/// characters.
pub fn valid_mailbox_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_MAILBOX_BYTES && !name.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_use_is_canonical() {
        assert_eq!(special_use("\\sent"), Some("\\Sent"));
        assert_eq!(special_use("\\ALL"), Some("\\All"));
        assert_eq!(special_use("\\HasNoChildren"), None);
    }

    #[test]
    fn names_are_bounded() {
        assert!(valid_mailbox_name("Archive/2025"));
        assert!(!valid_mailbox_name(""));
        assert!(!valid_mailbox_name("a\nb"));
        assert!(!valid_mailbox_name(&"a".repeat(MAX_MAILBOX_BYTES + 1)));
        assert!(Mailbox::plain("inbox").is_inbox());
    }
}
