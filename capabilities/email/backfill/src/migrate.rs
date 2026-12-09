//! Schema 1: today's state, from before this machine, as the host hands it over.
//!
//! - `{"from": "platform", "job": …, "run": …}`: the Data Worker's run record
//!   (`mail_backfill.rs`'s `Run`): its folder cursors, counts, manifest sequence and export
//!   offset. Its sealed password is never read; the host passes the password as the secret.
//! - `{"from": "cli", "job": …, "cursors": […]}`: `pigeon-cli`'s `cursors` table (endpoint,
//!   provider, account, mailbox, UIDVALIDITY, last UID), the account's rows.
//!
//! Either becomes a run of `job` that resumes from those cursors: its counts carried, its next
//! manifest part the platform's next.

use std::collections::BTreeMap;

use pigeon_content_manifest::{Checkpoint, Counters};
use pigeon_email::Skip;
use pigeon_email_imap::decode_name;
use pigeon_kit::{Problem, Problems};
use serde::Deserialize;

use crate::codes;
use crate::folders::{Counts, Folder};
use crate::job::JobSpec;
use crate::machine::{Budget, Backfill};

fn bad(why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::STATE, why))
}

/// The platform's `PipelineCounts`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PipelineCounts {
    pub examined: u64,
    pub stored: u64,
    pub duplicates: u64,
    pub failed: u64,
    pub bytes_read: u64,
    pub bytes_written: u64,
}

impl PipelineCounts {
    fn counts(&self) -> Counts {
        Counts {
            examined: self.examined,
            stored: self.stored,
            duplicates: self.duplicates,
            failed: self.failed,
            skipped: 0,
            bytes_read: self.bytes_read,
            bytes_written: self.bytes_written,
        }
    }
}

/// The platform's `FolderCursor`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct FolderCursor {
    pub mailbox: String,
    pub special_use: Vec<String>,
    pub skip_reason: Option<String>,
    pub manifest_skip_reason: Option<String>,
    pub uid_validity: Option<u32>,
    pub high_uid: u32,
    pub last_uid: u32,
    pub expected: Option<u64>,
    pub epoch_examined: u64,
    pub done: bool,
    pub counts: PipelineCounts,
}

/// The platform's manifest progress.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Progress {
    pub seq: u64,
}

/// The platform's run record: the fields the import takes.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PlatformRun {
    pub id: String,
    pub provider: String,
    pub account: String,
    pub dry_run: bool,
    pub started_ms: i64,
    /// The Inbox-only worker's cursor, before folders.
    pub uid_validity: Option<u32>,
    pub max_uid: u32,
    pub last_uid: u32,
    pub expected: Option<u64>,
    pub folders: BTreeMap<String, FolderCursor>,
    pub listed_folders: bool,
    pub export_offset: u64,
    pub export_last_file: Option<String>,
    pub counts: PipelineCounts,
    pub manifest: Progress,
    /// A finished run is not resumed.
    pub finished: Option<serde_json::Value>,
}

/// One row of the CLI's `cursors` table.
#[derive(Clone, Debug, Deserialize)]
pub struct CliCursor {
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub provider: String,
    pub account: String,
    pub mailbox: String,
    pub uid_validity: u32,
    pub uid: u32,
}

/// Schema 1's state.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum One {
    Platform {
        job: JobSpec,
        run: Box<PlatformRun>,
    },
    Cli {
        job: JobSpec,
        cursors: Vec<CliCursor>,
    },
}

fn skip(word: Option<&str>) -> Option<Skip> {
    serde_json::from_value(serde_json::Value::String(word?.to_owned())).ok()
}

/// The import a schema 1 state resumes as. `email.backfill.state` if it does not read, is
/// finished, or is another run's or account's.
pub fn from_one(state: serde_json::Value) -> Result<Backfill, Problems> {
    let one: One = serde_json::from_value(state)
        .map_err(|e| bad(format!("a schema 1 import does not read: {e}")))?;
    match one {
        One::Platform { job, run } => platform(job, *run),
        One::Cli { job, cursors } => Ok(cli(job, &cursors)),
    }
}

fn platform(mut job: JobSpec, mut run: PlatformRun) -> Result<Backfill, Problems> {
    if run.id != job.run {
        return Err(bad("the platform's run is not the job's run"));
    }
    if run.account != job.account || run.provider != job.provider() {
        return Err(bad("the platform's run is another account's or provider's"));
    }
    if run.finished.is_some() {
        return Err(bad("the platform's run is finished: start a new one"));
    }
    if let Some(uid_validity) = run.uid_validity.take() {
        // `migrate_inbox`: the Inbox-only worker's cursor becomes the INBOX folder's.
        run.folders.insert(
            "INBOX".into(),
            FolderCursor {
                mailbox: "INBOX".into(),
                uid_validity: Some(uid_validity),
                high_uid: run.max_uid,
                last_uid: run.last_uid,
                expected: run.expected,
                epoch_examined: run.counts.examined,
                counts: run.counts.clone(),
                ..FolderCursor::default()
            },
        );
    }
    job.dry_run = run.dry_run;
    let c = &run.counts;
    let counters = Counters {
        listed: c.examined,
        files: c.examined,
        bytes_read: c.bytes_read,
        uploaded: if run.dry_run { 0 } else { c.stored },
        uploaded_bytes: if run.dry_run { 0 } else { c.bytes_written },
        would_upload: if run.dry_run { c.stored } else { 0 },
        duplicates: c.duplicates,
        failed: c.failed,
        ..Counters::default()
    };
    let mut import = Backfill::new(job, Budget::default());
    import.settled = Checkpoint {
        seq: run.manifest.seq,
        after_key: None,
        counters,
        inside: None,
    };
    import.listed = false;
    import.folders = run
        .folders
        .into_iter()
        .map(|(raw, f)| {
            (
                raw,
                Folder {
                    mailbox: f.mailbox,
                    special_use: f.special_use,
                    skip: skip(f.skip_reason.as_deref()),
                    noted: skip(f.manifest_skip_reason.as_deref()),
                    uid_validity: f.uid_validity,
                    high_uid: f.high_uid,
                    last_uid: f.last_uid,
                    expected: f.expected,
                    epoch_examined: f.epoch_examined,
                    done: f.done,
                    counts: f.counts.counts(),
                },
            )
        })
        .collect();
    import.offset = run.export_offset;
    import.previous = run.export_last_file;
    import.export_done = false;
    Ok(import)
}

fn cli(job: JobSpec, cursors: &[CliCursor]) -> Backfill {
    let mut import = Backfill::new(job, Budget::default());
    for c in cursors.iter().filter(|c| c.account == import.job.account) {
        let shown = decode_name(&c.mailbox).unwrap_or_else(|| c.mailbox.clone());
        let mut f = Folder::new(&shown);
        f.uid_validity = Some(c.uid_validity);
        f.last_uid = c.uid;
        import.folders.insert(c.mailbox.clone(), f);
    }
    import
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_kit::Machine;
    use serde_json::json;

    fn job() -> serde_json::Value {
        json!({"run": "email-backfill-a", "instance": "home-a", "account": "user@example.test",
               "source": {"kind": "imap", "preset": "fastmail"}})
    }

    #[test]
    fn cli_cursors_become_folders() {
        let i = from_one(json!({"from": "cli", "job": job(), "cursors": [
            {"endpoint": "imap.example.test:993", "provider": "fastmail", "account": "user@example.test", "mailbox": "INBOX", "uid_validity": 7, "uid": 40},
            {"account": "other@example.test", "mailbox": "INBOX", "uid_validity": 1, "uid": 1}
        ]}))
        .expect("it migrates");
        assert_eq!(i.folders.len(), 1);
        assert_eq!(i.folders["INBOX"].last_uid, 40);
        assert_eq!(i.folders["INBOX"].expected, None);
    }

    #[test]
    fn a_platform_run_keeps_its_place() {
        let i = from_one(json!({"from": "platform", "job": job(), "run": {
            "id": "email-backfill-a", "provider": "fastmail", "account": "user@example.test",
            "sealed_password": "never read",
            "uid_validity": 9, "max_uid": 30, "last_uid": 12, "expected": 30,
            "counts": {"examined": 12, "stored": 10, "duplicates": 2, "failed": 0, "bytes_read": 1200, "bytes_written": 1000},
            "manifest": {"seq": 2}
        }}))
        .expect("it migrates");
        assert_eq!(i.settled.seq, 2);
        assert_eq!(i.settled.counters.uploaded, 10);
        assert_eq!(i.folders["INBOX"].last_uid, 12);
        assert_eq!(i.folders["INBOX"].high_uid, 30);
        assert!(!i.save().to_string().contains("never read"));
    }

    #[test]
    fn another_run_is_refused() {
        let e = from_one(json!({"from": "platform", "job": job(), "run": {
            "id": "email-other", "provider": "fastmail", "account": "user@example.test"}}));
        assert_eq!(
            e.err().map(|p| p.codes().join(",")),
            Some("email.backfill.state".into())
        );
    }
}
