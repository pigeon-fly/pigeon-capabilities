//! Proton's labels. In Proton a message has label IDs: system ones (Inbox, Sent, All Mail, …),
//! folders (a message is in one) and labels (any number). Bridge shows each as a mailbox:
//! folders under `Folders/`, labels under `Labels/`; an export names them by ID in each
//! message's metadata and in `labels.json`. Both map to the same mailbox names here, so a
//! message imported from an export sits where Bridge would have shown it.

use std::collections::BTreeMap;

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codes;

/// What a label is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// One of Proton's own (Inbox, Sent, All Mail, …).
    System,
    /// A folder: a message is in one.
    Folder,
    /// A label: a message has any number.
    Label,
}

/// One label, with the mailbox Bridge shows for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// The mailbox's raw name in Bridge (`INBOX`, `Folders/Work`, `Labels/Receipts`).
    pub mailbox: String,
    /// Whether a message is "in" it, as in a folder (system folders and folders).
    pub folder: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub special_use: Option<String>,
}

/// Proton's system labels: ID, name, Bridge's mailbox, whether a folder, special use.
pub const SYSTEM: [(&str, &str, &str, bool, Option<&str>); 14] = [
    ("0", "Inbox", "INBOX", true, None),
    ("1", "All Drafts", "All Drafts", false, None),
    ("2", "All Sent", "All Sent", false, None),
    ("3", "Trash", "Trash", true, Some("\\Trash")),
    ("4", "Spam", "Spam", true, Some("\\Junk")),
    ("5", "All Mail", "All Mail", false, Some("\\All")),
    ("6", "Archive", "Archive", true, Some("\\Archive")),
    ("7", "Sent", "Sent", true, Some("\\Sent")),
    ("8", "Drafts", "Drafts", true, Some("\\Drafts")),
    ("9", "Outbox", "Outbox", false, None),
    ("10", "Starred", "Starred", false, Some("\\Flagged")),
    ("12", "All Scheduled", "Scheduled", false, None),
    ("15", "Almost All Mail", "Almost All Mail", false, None),
    ("16", "Snoozed", "Snoozed", false, None),
];

/// A system label by ID.
pub fn system(id: &str) -> Option<Label> {
    SYSTEM
        .iter()
        .find(|(i, ..)| *i == id)
        .map(|(id, name, mailbox, folder, special)| Label {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
            kind: Kind::System,
            mailbox: (*mailbox).to_owned(),
            folder: *folder,
            special_use: special.map(str::to_owned),
        })
}

/// What a Bridge mailbox is: a folder (`Folders/…`), a label (`Labels/…`) or a system one.
pub fn of_bridge_mailbox(raw: &str) -> Label {
    let (kind, name) = if let Some(n) = raw.strip_prefix("Folders/") {
        (Kind::Folder, n)
    } else if let Some(n) = raw.strip_prefix("Labels/") {
        (Kind::Label, n)
    } else if let Some(s) = SYSTEM
        .iter()
        .find(|(_, _, m, ..)| m.eq_ignore_ascii_case(raw))
    {
        return system(s.0).unwrap_or_else(|| unreachable!("a system label"));
    } else {
        (Kind::Folder, raw)
    };
    Label {
        id: String::new(),
        name: name.to_owned(),
        kind,
        mailbox: raw.to_owned(),
        folder: kind == Kind::Folder,
        special_use: None,
    }
}

/// An export's labels, by ID: Proton's system labels and the account's own from
/// `labels.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Labels(pub BTreeMap<String, Label>);

#[derive(Deserialize)]
struct Raw {
    #[serde(rename = "ID")]
    id: String,
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Path", default)]
    path: Option<String>,
    /// 1: a label; 3: a folder; anything else (contact groups, system) is not a mailbox.
    #[serde(rename = "Type", default)]
    kind: Option<u8>,
}

impl Labels {
    /// The system labels alone.
    pub fn system() -> Self {
        Labels(
            SYSTEM
                .iter()
                .filter_map(|(id, ..)| system(id))
                .map(|l| (l.id.clone(), l))
                .collect(),
        )
    }

    /// The system labels and those of a `labels.json` (`{"Version":1,"Payload":[…]}` or a bare
    /// list). `email.protonmail.metadata` if it does not read.
    pub fn parse(text: &str) -> Result<Self, Problems> {
        let bad = |why: String| {
            Problems::one(
                Problem::error(codes::METADATA, format!("labels.json does not read: {why}"))
                    .at_path("labels"),
            )
        };
        let v: Value = serde_json::from_str(text).map_err(|e| bad(e.to_string()))?;
        let list = v.get("Payload").cloned().unwrap_or(v);
        let raw: Vec<Raw> = serde_json::from_value(list).map_err(|e| bad(e.to_string()))?;
        let mut out = Self::system();
        for r in raw {
            if out.0.contains_key(&r.id) {
                continue;
            }
            let path = r.path.filter(|p| !p.is_empty()).unwrap_or(r.name.clone());
            let (kind, prefix) = match r.kind {
                Some(1) => (Kind::Label, "Labels/"),
                Some(3) => (Kind::Folder, "Folders/"),
                _ => continue,
            };
            if path.chars().any(char::is_control) || path.len() > pigeon_email::MAX_MAILBOX_BYTES {
                return Err(bad(format!(
                    "label {} has a name that cannot be a mailbox",
                    r.id
                )));
            }
            out.0.insert(
                r.id.clone(),
                Label {
                    id: r.id,
                    name: r.name,
                    kind,
                    mailbox: format!("{prefix}{path}"),
                    folder: kind == Kind::Folder,
                    special_use: None,
                },
            );
        }
        Ok(out)
    }

    /// Where a message with these label IDs sits: its folder's mailbox (a custom folder before
    /// a system one; `All Mail` when it has none), that folder's special use, and the names
    /// of its labels. Unknown IDs are left out.
    pub fn place(&self, ids: &[String]) -> (String, Option<String>, Vec<String>) {
        let known: Vec<&Label> = ids.iter().filter_map(|i| self.0.get(i)).collect();
        let folder = known
            .iter()
            .find(|l| l.kind == Kind::Folder)
            .or_else(|| known.iter().find(|l| l.kind == Kind::System && l.folder));
        let (mailbox, special) = match folder {
            Some(l) => (l.mailbox.clone(), l.special_use.clone()),
            None => ("All Mail".to_owned(), Some("\\All".to_owned())),
        };
        let mut labels: Vec<String> = known
            .iter()
            .filter(|l| l.kind == Kind::Label)
            .map(|l| l.name.clone())
            .collect();
        labels.sort();
        (mailbox, special, labels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_mailboxes_are_labels() {
        assert_eq!(of_bridge_mailbox("Folders/Work").kind, Kind::Folder);
        assert_eq!(of_bridge_mailbox("Labels/Receipts").kind, Kind::Label);
        let all = of_bridge_mailbox("All Mail");
        assert_eq!(
            (all.id.as_str(), all.special_use.as_deref()),
            ("5", Some("\\All"))
        );
        assert_eq!(of_bridge_mailbox("inbox").mailbox, "INBOX");
    }

    #[test]
    fn a_message_sits_in_its_folder_with_its_labels() {
        let labels = Labels::parse(
            r#"{"Version":1,"Payload":[{"ID":"f1","Name":"Work","Path":"Work","Type":3},{"ID":"l1","Name":"Receipts","Type":1},{"ID":"g1","Name":"Friends","Type":2}]}"#,
        )
        .expect("it reads");
        let ids = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            labels.place(&ids(&["5", "0", "l1", "f1"])),
            ("Folders/Work".to_owned(), None, vec!["Receipts".to_owned()])
        );
        assert_eq!(
            labels.place(&ids(&["5", "7"])),
            ("Sent".to_owned(), Some("\\Sent".to_owned()), vec![])
        );
        assert_eq!(labels.place(&ids(&["5"])).0, "All Mail");
        assert!(!labels.0.contains_key("g1"));
        assert!(Labels::parse("[{").is_err());
    }
}
