//! Where a message sits, as a sighting: the account, a bucket naming the provider and mailbox,
//! and a key naming its place there. A message read twice from the same place is one sighting;
//! its raw bytes, by SHA-256, are one blob (the dedupe key). Ported from the Data Worker's
//! `mail_backfill_manifest::origin` and `skipped_folder`, so the platform's lines keep their ids.

use pigeon_content::{Source as Sighting, sighting_id};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::codes;
use crate::mailbox::INBOX;
use crate::message::Source;

/// A message's (or a mailbox's) place in its mailbox, as `content.manifest`'s `MailLocation`
/// has it on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Location {
    Imap {
        uid_validity: u32,
        uid: u32,
    },
    ProtonExport {
        export_id: String,
        /// Export file names can hold a subject: the digest names the entry.
        entry_sha256: String,
    },
    /// The mailbox itself (a line saying it was left out).
    Folder,
}

/// Where a message was seen: the sighting (`account`, `bucket`, `key`) and the mail details a
/// manifest line keeps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// The account at the provider (its login).
    pub account: String,
    /// `mail:<provider>:<raw mailbox>`.
    pub bucket: String,
    /// `<uid_validity>/<uid>`, `<export id>/<sha256 of the entry>`, or `folder`.
    pub key: String,
    pub provider: String,
    /// The mailbox's shown name.
    pub mailbox: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub special_use: Vec<String>,
    pub location: Location,
}

impl Place {
    /// The sighting this place is.
    pub fn sighting(&self) -> Sighting {
        Sighting {
            account: self.account.clone(),
            bucket: self.bucket.clone(),
            key: self.key.clone(),
        }
    }

    /// The sighting's stable id (`content::sighting_id`, no member chain).
    pub fn id(&self) -> String {
        sighting_id(&self.sighting(), &[])
    }
}

/// The lower-case hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The bucket of a mailbox: `mail:<provider>:<raw mailbox>`.
pub fn bucket(provider: &str, raw_mailbox: &str) -> String {
    format!("mail:{provider}:{raw_mailbox}")
}

/// Where a message from `source` was seen, for `provider` (`gmail`, `proton`, …). Only IMAP
/// and Proton export sources have a place (`email.source` otherwise).
pub fn place(provider: &str, source: &Source) -> Result<Place, Problems> {
    match source {
        Source::Imap {
            account,
            mailbox,
            mailbox_raw,
            special_use,
            uid_validity,
            uid,
            ..
        } => {
            let raw = mailbox_raw.clone().unwrap_or_else(|| mailbox.clone());
            Ok(Place {
                account: account.clone(),
                bucket: bucket(provider, &raw),
                key: format!("{uid_validity}/{uid}"),
                provider: provider.to_owned(),
                mailbox: mailbox.clone(),
                special_use: special_use.clone(),
                location: Location::Imap {
                    uid_validity: *uid_validity,
                    uid: *uid,
                },
            })
        }
        Source::ProtonExport {
            account,
            export_id,
            entry,
            mailbox,
        } => {
            let mailbox = mailbox.clone().unwrap_or_else(|| INBOX.to_owned());
            let entry_sha256 = sha256_hex(entry.as_bytes());
            Ok(Place {
                account: account.clone(),
                bucket: bucket(provider, &mailbox),
                key: format!("{export_id}/{entry_sha256}"),
                provider: provider.to_owned(),
                mailbox,
                special_use: Vec::new(),
                location: Location::ProtonExport {
                    export_id: export_id.clone(),
                    entry_sha256,
                },
            })
        }
        other => Err(Problems::one(
            Problem::error(
                codes::SOURCE,
                "only IMAP and Proton export messages have a place in a mailbox",
            )
            .with("kind", source_kind(other)),
        )),
    }
}

/// The place of a mailbox itself, for a line saying it was left out.
pub fn folder_place(
    provider: &str,
    account: &str,
    mailbox: &str,
    raw_mailbox: &str,
    special_use: Vec<String>,
) -> Place {
    Place {
        account: account.to_owned(),
        bucket: bucket(provider, raw_mailbox),
        key: "folder".to_owned(),
        provider: provider.to_owned(),
        mailbox: mailbox.to_owned(),
        special_use,
        location: Location::Folder,
    }
}

fn source_kind(source: &Source) -> &'static str {
    match source {
        Source::EmailRouting { .. } => "email_routing",
        Source::Imap { .. } => "imap",
        Source::ProtonExport { .. } => "proton_export",
        Source::Gmail { .. } => "gmail",
        Source::Jmap { .. } => "jmap",
        Source::Upload { .. } => "upload",
    }
}

/// A Message-ID as a key: angle brackets and spaces trimmed, hashed (`message-id\n<id>`). The
/// same message stored twice with different bytes (a provider added a header) shares it; it
/// is a hint, never a dedupe decision, which is by the raw bytes' SHA-256. None for an empty id.
pub fn message_id_key(id: &str) -> Option<String> {
    let id = id.trim().trim_matches(['<', '>']).trim();
    (!id.is_empty()).then(|| sha256_hex(format!("message-id\n{id}").as_bytes()))
}

/// Whether `account` can name an account at a provider: 1 to 254 printable ASCII bytes, no
/// slash or backslash (the platform's `valid_account`).
pub fn valid_account(account: &str) -> bool {
    (1..=254).contains(&account.len())
        && account
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'/' && b != b'\\')
}

/// `email.account` unless [`valid_account`].
pub fn check_account(account: &str, at: &str) -> Result<(), Problems> {
    if valid_account(account) {
        Ok(())
    } else {
        Err(Problems::one(
            Problem::error(
                codes::ACCOUNT,
                "an account is 1 to 254 printable ASCII characters, with no slash",
            )
            .at_path(at),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn imap(raw: Option<&str>) -> Source {
        Source::Imap {
            server: "imap.example.test".into(),
            account: "user@example.test".into(),
            mailbox: "Archive".into(),
            mailbox_raw: raw.map(str::to_owned),
            special_use: vec!["\\Archive".into()],
            uid_validity: 7,
            uid: 42,
        }
    }

    #[test]
    fn an_imap_message_is_placed_by_raw_mailbox_and_uid() {
        let p = place("fastmail", &imap(Some("Arch&AOk-ve"))).expect("a place");
        assert_eq!(p.bucket, "mail:fastmail:Arch&AOk-ve");
        assert_eq!(p.key, "7/42");
        assert_eq!(p.mailbox, "Archive");
        let again = place("fastmail", &imap(Some("Arch&AOk-ve"))).expect("a place");
        assert_eq!(p.id(), again.id());
        assert_ne!(p.id(), place("gmail", &imap(None)).expect("a place").id());
    }

    #[test]
    fn an_export_entry_is_named_by_its_digest() {
        let s = Source::ProtonExport {
            account: "user@example.test".into(),
            export_id: "export-a".into(),
            entry: "Inbox/a subject.eml".into(),
            mailbox: None,
        };
        let p = place("proton", &s).expect("a place");
        assert_eq!(p.bucket, "mail:proton:INBOX");
        assert!(p.key.starts_with("export-a/"));
        assert!(!p.key.contains("subject"));
    }

    #[test]
    fn other_sources_have_no_place() {
        let s = Source::Upload { name: None };
        assert_eq!(
            place("upload", &s).err().map(|p| p.codes().join(",")),
            Some("email.source".into())
        );
    }

    #[test]
    fn message_ids_are_trimmed() {
        assert_eq!(
            message_id_key("<a@example.test>"),
            message_id_key(" a@example.test ")
        );
        assert_eq!(message_id_key("<>"), None);
    }

    #[test]
    fn accounts_are_checked() {
        assert!(valid_account("user@example.test"));
        assert!(!valid_account("a/b"));
        assert!(!valid_account(""));
        assert!(!valid_account("a b"));
    }
}
