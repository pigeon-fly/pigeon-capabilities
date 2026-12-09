//! An import's job: everything a run needs except the password (`job.json`; never a secret).
//! The source is an IMAP server by preset (`email.imap`'s gmail, fastmail, icloud and
//! generic, or `email.protonmail`'s Bridge, which needs its certificate pinned) or a Proton
//! Mail export the host can read.

use pigeon_content_manifest::valid_run;
use pigeon_email::valid_account;
use pigeon_email_imap::{Endpoint, Selection, Which};
use pigeon_email_protonmail::{Pin, Shape, bridge, export_id, safe_path};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// The largest message read unless the job says: 50 MiB.
pub const MAX_MESSAGE: u64 = 50 << 20;
/// The largest a job may set: 150 MiB (the platform's large-message path).
pub const MAX_MESSAGE_CEILING: u64 = 150 << 20;
/// The preset of Proton Mail Bridge.
pub const BRIDGE: &str = "protonmail";

/// Where a run reads. On the wire: `{"kind": "imap" | "export", …}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceSpec {
    /// An IMAP server, by preset.
    Imap {
        /// `gmail`, `fastmail`, `icloud`, `generic` or `protonmail` (Bridge).
        preset: String,
        /// The host, for `generic` (or to override a preset's).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
        /// Which mailboxes: all (the default), the inbox, or those chosen.
        #[serde(default)]
        selection: Selection,
        /// Bridge's certificate, by SHA-256 (`email.protonmail`'s pin); Bridge only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pin: Option<Pin>,
    },
    /// A Proton Mail export the host lists and reads under `root`.
    Export {
        /// Names the export in each message's place (`mail-exports/<id>/` on the platform).
        export_id: String,
        /// Where the host finds it: a directory, a zip, or an upload prefix. Opaque here.
        root: String,
        /// What the listing holds (`email.protonmail`'s `plan`).
        shape: Shape,
    },
}

/// Everything a run needs but the password. The wire names are the platform's (`instance`
/// for the space).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSpec {
    pub run: String,
    /// The space written to.
    #[serde(rename = "instance")]
    pub space: String,
    /// The account at the provider: the login, or the export's owner.
    pub account: String,
    pub source: SourceSpec,
    /// Decide and record only; write nothing under `blobs/`.
    #[serde(default)]
    pub dry_run: bool,
    /// Messages larger than this many bytes are not read: skipped `too_large`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_message: Option<u64>,
    /// The approved run time: the run stops itself, checkpointed, shortly before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_minutes: Option<u64>,
    /// At most this many messages in this run (a batch); the next run continues.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_messages: Option<u64>,
}

impl Default for JobSpec {
    fn default() -> Self {
        JobSpec {
            run: String::new(),
            space: String::new(),
            account: String::new(),
            source: SourceSpec::Imap {
                preset: String::new(),
                host: None,
                port: None,
                selection: Selection::default(),
                pin: None,
            },
            dry_run: false,
            max_message: None,
            max_minutes: None,
            max_messages: None,
        }
    }
}

impl JobSpec {
    /// The provider word of its places (`mail:<provider>:<mailbox>`), as the platform has
    /// them: the preset's name, `proton` for Bridge and exports, `imap` for a generic server.
    pub fn provider(&self) -> &str {
        match &self.source {
            SourceSpec::Imap { preset, .. } => match preset.as_str() {
                BRIDGE => pigeon_email_protonmail::PROVIDER,
                "generic" => "imap",
                p => p,
            },
            SourceSpec::Export { .. } => pigeon_email_protonmail::PROVIDER,
        }
    }

    /// The largest message read.
    pub fn max_message(&self) -> u64 {
        self.max_message.unwrap_or(MAX_MESSAGE)
    }

    /// Where to connect, for an IMAP source.
    pub fn endpoint(&self) -> Result<Option<Endpoint>, Problems> {
        let SourceSpec::Imap {
            preset, host, port, ..
        } = &self.source
        else {
            return Ok(None);
        };
        let e = if preset == BRIDGE {
            bridge::endpoint(host.as_deref(), *port)?
        } else {
            pigeon_email_imap::preset(preset)?.endpoint(host.as_deref(), *port)?
        };
        Ok(Some(e))
    }

    /// When a run started at `started_ms` stops itself: five minutes or a tenth of the
    /// approved time before its end, whichever is less (as `buckets.import`).
    pub fn stop_at_ms(&self, started_ms: i64) -> Option<i64> {
        let total = i64::try_from(self.max_minutes?)
            .ok()?
            .saturating_mul(60_000);
        let margin = (total / 10).min(5 * 60_000);
        Some(started_ms.saturating_add(total - margin))
    }

    /// What is wrong with it (`email.backfill.job`, and the providers' own codes).
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        let mut bad = |at: &str, msg: &str| out.push(Problem::error(codes::JOB, msg).at_path(at));
        if !valid_run(&self.run) {
            bad("run", "a run id is 1 to 96 of a-z, 0-9 and -");
        }
        if self.space.is_empty() {
            bad("instance", "the space is named");
        }
        if !valid_account(&self.account) {
            bad(
                "account",
                "an account is 1 to 254 printable ASCII characters, with no slash",
            );
        }
        if self
            .max_message
            .is_some_and(|m| m == 0 || m > MAX_MESSAGE_CEILING)
        {
            bad("max_message", "1 byte to 150 MiB");
        }
        if self.max_minutes == Some(0) {
            bad("max_minutes", "more than none");
        }
        if self.max_messages == Some(0) {
            bad("max_messages", "more than none");
        }
        match &self.source {
            SourceSpec::Imap {
                preset,
                selection,
                pin,
                ..
            } => {
                if preset == BRIDGE && pin.is_none() {
                    bad(
                        "source.pin",
                        "Bridge's certificate is pinned: give its SHA-256",
                    );
                }
                if preset != BRIDGE && pin.is_some() {
                    bad("source.pin", "only Bridge's certificate is pinned");
                }
                if selection.mailboxes == Which::Chosen && selection.chosen.is_empty() {
                    bad("source.selection.chosen", "name the mailboxes chosen");
                }
                if let Err(p) = self.endpoint() {
                    out.extend(p.under("source"));
                }
            }
            SourceSpec::Export {
                export_id: id,
                root,
                ..
            } => {
                if export_id(&format!("mail-exports/{id}/")).is_none() {
                    bad("source.export_id", "1 to 80 of letters, digits, - and _");
                }
                if root.is_empty() || root.chars().any(char::is_control) {
                    bad("source.root", "where the host finds the export");
                }
            }
        }
        out
    }
}

/// `root/path`, for a file of an export: `path` checked safe, joined with one slash.
pub fn joined(root: &str, path: &str) -> Option<String> {
    safe_path(path).then(|| format!("{}/{path}", root.trim_end_matches('/')))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn job(source: serde_json::Value) -> JobSpec {
        serde_json::from_value(json!({
            "run": "email-backfill-a", "instance": "home-a", "account": "user@example.test",
            "source": source
        }))
        .expect("a job")
    }

    #[test]
    fn a_gmail_job_checks() {
        let j = job(json!({"kind": "imap", "preset": "gmail"}));
        assert!(j.check().is_empty(), "{}", j.check());
        assert_eq!(j.provider(), "gmail");
        assert_eq!(j.max_message(), MAX_MESSAGE);
    }

    #[test]
    fn bridge_needs_a_pin_and_loopback() {
        let j = job(json!({"kind": "imap", "preset": "protonmail"}));
        assert_eq!(j.check().codes(), ["email.backfill.job"]);
        let j = job(
            json!({"kind": "imap", "preset": "protonmail", "host": "example.test", "pin": {"sha256": "AA"}}),
        );
        assert_eq!(j.check().codes(), ["email.protonmail.host"]);
        assert_eq!(j.provider(), "proton");
    }

    #[test]
    fn an_export_job_checks() {
        let j = job(
            json!({"kind": "export", "export_id": "export-a", "root": "/exports/a", "shape": "proton"}),
        );
        assert!(j.check().is_empty(), "{}", j.check());
        let j = job(json!({"kind": "export", "export_id": "a/b", "root": "", "shape": "tree"}));
        assert_eq!(j.check().len(), 2);
        assert_eq!(joined("/x/", "a.eml").as_deref(), Some("/x/a.eml"));
        assert_eq!(joined("/x", "../a.eml"), None);
    }
}
