//! The mail import as a [`Machine`]. Over IMAP: connect, list the mailboxes and apply the
//! preset and the person's choice, then each mailbox in turn: examine it (a new UIDVALIDITY
//! starts it again), search a window of UIDs, and for each message size it, stage it (the host
//! fetches it in chunks and hashes it), decide, upload and record its manifest line. From a
//! Proton export: read the labels, then page through the listing (or the platform's
//! manifest), each message's metadata placing it in its mailbox. Manifest parts are cut with a
//! checkpoint between them, and the run ends with a report and each mailbox's summary.
//!
//! It stops itself, checkpointed, before its approved time ends, when its write budget runs
//! out, or after its batch of messages. It retries the host's failures with a pause (two
//! minutes when the server throttles), opens the connection again when it dropped (and
//! examines the mailbox again, checking its UIDVALIDITY), and stops for the person when the
//! password or the certificate is refused. Ported from the platform's `mail_backfill` (the
//! Data Worker's run) and `pigeon-cli`'s `mail-sync`, one message at a time.
//!
//! Every write it asks for is create-only: a message's key is its SHA-256, a conflict goes
//! aside under `quarantine/`, and a manifest part is written once under its run. The
//! password is the host's secret: it is in no effect, answer or snapshot.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use pigeon_content::{Decision, Head, Kind, Lookup, Metrics, Reason, Verdict, blob_key, decide};
use pigeon_content_archive::Flag;
use pigeon_content_manifest::{
    Checkpoint, DUP_CAP, Ending, MailLocation, MailOrigin, ManifestLine, Origin, PART_LINES,
    Report, RunState, Status, Tally, checkpoint_key, cut, line_id, rate, report_key, status_key,
};
use pigeon_email::{INBOX, Skip, bucket, sha256_hex};
use pigeon_email_imap::codes as imap_codes;
use pigeon_email_imap::{Endpoint, Request, UID_WINDOW};
use pigeon_email_protonmail::{
    File as Listed, Labels, Metadata, Pin, Shape, export::MAX_METADATA_BYTES, manifest_entries,
};
use pigeon_kit::machine::{Common, Machine, Progress, Reply, SchemaRange, Snapshot, Step};
use pigeon_kit::problem::Next;
use pigeon_kit::{Declaration, Env, Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::codes;
use crate::folders::{Folder, Summary, refresh, summaries};
use crate::job::{BRIDGE, JobSpec, SourceSpec, joined};

/// Tries of one effect before it counts as failed.
pub const ATTEMPTS: u32 = 3;
/// The pause before each retry, by retry, unless the problem names one.
pub const BACKOFF_MS: [u64; 2] = [2_000, 10_000];
/// Files an export listing page asks for.
pub const PAGE_FILES: u32 = 1000;
/// Bytes of the platform's manifest read at a time.
pub const MANIFEST_CHUNK: u64 = 1 << 20;
/// The largest labels file read.
pub const MAX_LABELS_BYTES: u64 = 1 << 20;
/// Messages larger than this are uploaded in parts.
pub const SINGLE_MAX: u64 = pigeon_transfer::PART_BYTES;
/// A message's media type in its line.
pub const MIME: &str = "message/rfc822";

/// Which run file a [`Ask::Record`] writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunFile {
    Status,
    Checkpoint,
    Report,
}

/// Which message a [`Ask::Stage`] reads. On the wire: `{"kind": "imap" | "file", …}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Message {
    /// A message by UID in the mailbox examined (the raw name); the host refuses
    /// (`email.imap.not_selected`) if the mailbox open is not this one at this UIDVALIDITY.
    Imap {
        mailbox: String,
        uid_validity: u32,
        uid: u32,
    },
    /// A file of the export, by its path under the export's root.
    File { path: String },
}

/// What the import asks its host. On the wire: `{"effect": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum Ask {
    /// Open a session: TLS (or STARTTLS), accepting only `pin`'s certificate when given, then
    /// log in as `account` with the secret `password`. Answered `done`.
    Connect {
        endpoint: Endpoint,
        account: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pin: Option<Pin>,
    },
    /// One `email.imap` request on the session (`list`, `examine`, `search`, `size`).
    /// Answered [`Answer::Mail`].
    Mail { request: Request },
    /// One page of the export's files under `root`, by path, after `after`. Answered
    /// [`Answer::Files`].
    Files {
        root: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
        max: u32,
    },
    /// Read a text file, from `offset`, at most `max_bytes` (ending at a whole character).
    /// `optional`: a file that is not there is answered with no text. Answered
    /// [`Answer::Text`].
    Read {
        path: String,
        #[serde(default, skip_serializing_if = "is_zero")]
        offset: u64,
        max_bytes: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        optional: bool,
    },
    /// Read one message into the host's scratch and hash it. Answered [`Answer::Staged`].
    Stage { message: Message, size: u64 },
    /// `HEAD` a key in the space. Answered [`Answer::Head`].
    Head { key: String },
    /// Write the staged bytes of `from` to `key`, create-only, single or in parts, and
    /// verify size and SHA-256. Answered `done`.
    Put {
        from: Message,
        key: String,
        size: u64,
        sha256: String,
        multipart: bool,
    },
    /// Write a manifest part, create-only. Answered `done`.
    Write { key: String, body: String },
    /// Write a run file. Answered `done`.
    Record {
        file: RunFile,
        key: String,
        value: Value,
    },
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Every effect: the kit's common ones and the import's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Effect {
    Common(Common),
    Ask(Ask),
}

/// What the host answers to an [`Ask`] that reads. On the wire: `{"answer": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Answer {
    /// The session's reply to a [`Ask::Mail`].
    Mail { reply: pigeon_email_imap::Reply },
    /// A page of files; `more` when the listing goes on.
    Files {
        files: Vec<Listed>,
        #[serde(default)]
        more: bool,
    },
    /// The text read; none when an optional file is not there.
    Text {
        #[serde(default)]
        text: Option<String>,
    },
    /// The staged message's bytes.
    Staged { metrics: Metrics },
    /// The space's answer; none when nothing is at the key.
    Head {
        #[serde(default)]
        head: Option<Head>,
    },
}

/// Every outcome: a common reply (`done`, `failed`) or an [`Answer`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Outcome {
    Reply(Reply),
    Answer(Answer),
}

/// What a run may still write, from its grant: none is no limit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Budget {
    pub writes: Option<u64>,
    pub bytes: Option<u64>,
}

/// What a run has written.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spent {
    pub writes: u64,
    pub bytes: u64,
}

/// Where the run is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Start,
    Starting,
    Connecting,
    Listing,
    Examining,
    Searching,
    Sizing,
    ReadingLabels,
    ListingFiles,
    ReadingManifest,
    ReadingMetadata,
    Staging,
    Heading,
    Putting,
    /// Pausing before asking again.
    Retrying,
    /// Opening the session again before a retry.
    Reconnecting,
    /// Examining the mailbox again before a retry.
    Reselecting,
    Flushing,
    Reporting,
    Done,
}

impl Phase {
    /// Whether its effects need the mailbox examined.
    fn needs_mailbox(self) -> bool {
        matches!(self, Phase::Searching | Phase::Sizing | Phase::Staging)
    }
}

/// An export message waiting to be read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub file: String,
    #[serde(default)]
    pub size: u64,
    /// Its metadata file (Proton's shape).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<String>,
    /// Its mailbox, when known before the metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mailbox: Option<String>,
    /// The SHA-256 the platform's manifest names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The manifest offset after its line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
}

/// The message in hand.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Current {
    pub message: Message,
    /// The listed size (0 until known).
    pub size: u64,
    /// The mailbox's raw name, its cursor's key.
    pub raw: String,
    pub mailbox: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub special_use: Vec<String>,
    /// The export item, for an export.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Item>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Metrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// Something the person should know that did not fail the run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mailbox: Option<String>,
    pub message: String,
}

/// How the run is ending.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct End {
    pub state: RunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub budget_spent: bool,
}

/// What a run ends with: the content report, each mailbox's summary and the notices.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    #[serde(flatten)]
    pub report: Report,
    pub provider: String,
    pub folders: Vec<Summary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<Notice>,
    /// Export files passed over (a message without its metadata).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub left: u64,
}

/// An import run's state (snapshot schema 2). Only `job` is needed to start one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Import {
    pub job: JobSpec,
    pub budget: Budget,
    pub spent: Spent,
    pub phase: Phase,
    pub started_ms: i64,
    pub stop_at_ms: Option<i64>,
    /// The checkpoint at the end of the last part written.
    pub settled: Checkpoint,
    pub tally: Tally,
    /// Lines not yet in a part.
    pub open: Vec<ManifestLine>,
    /// SHA-256 values stored or confirmed in this run.
    pub seen: BTreeSet<String>,
    /// Each mailbox's cursor, by raw name.
    pub folders: BTreeMap<String, Folder>,
    /// Messages read in this run (for `max_messages`).
    pub read: u64,
    // IMAP.
    pub connected: bool,
    pub listed: bool,
    /// The mailbox being read, by raw name.
    pub folder: Option<String>,
    /// The mailbox the session has examined.
    pub selected: Option<String>,
    /// UIDs of the window searched, not yet read.
    pub queue: VecDeque<u32>,
    /// The last UID of the window searched.
    pub window_last: u32,
    // An export.
    pub labels: Option<Labels>,
    pub items: VecDeque<Item>,
    /// The listing's cursor: the next page starts after it.
    pub listed_after: Option<String>,
    pub more: bool,
    pub listing_started: bool,
    /// The platform's manifest: the offset finished and its last file.
    pub offset: u64,
    pub previous: Option<String>,
    pub export_done: bool,
    pub left: u64,
    // The step.
    pub current: Option<Current>,
    pub attempt: u32,
    /// The phase and effects a retry asks again.
    pub retry: Option<(Phase, Vec<Effect>)>,
    /// The effects asked and not yet answered.
    pub asked: Vec<Effect>,
    pub notices: Vec<Notice>,
    pub ending: Option<End>,
    pub report: Option<Report>,
}

impl Default for Import {
    fn default() -> Self {
        Import::new(JobSpec::default(), Budget::default())
    }
}

type Go = Step<Effect, Receipt>;

fn first_error(problems: &Problems) -> String {
    problems
        .iter()
        .next()
        .map(|p| format!("{}: {}", p.code, p.message))
        .unwrap_or_default()
}

fn has(problems: &Problems, code: &str) -> bool {
    problems.iter().any(|p| p.code.as_str() == code)
}

impl Import {
    /// A run of `job` within `budget`.
    pub fn new(job: JobSpec, budget: Budget) -> Self {
        Import {
            job,
            budget,
            spent: Spent::default(),
            phase: Phase::Start,
            started_ms: 0,
            stop_at_ms: None,
            settled: Checkpoint::default(),
            tally: Tally::default(),
            open: Vec::new(),
            seen: BTreeSet::new(),
            folders: BTreeMap::new(),
            read: 0,
            connected: false,
            listed: false,
            folder: None,
            selected: None,
            queue: VecDeque::new(),
            window_last: 0,
            labels: None,
            items: VecDeque::new(),
            listed_after: None,
            more: true,
            listing_started: false,
            offset: 0,
            previous: None,
            export_done: false,
            left: 0,
            current: None,
            attempt: 0,
            retry: None,
            asked: Vec::new(),
            notices: Vec::new(),
            ending: None,
            report: None,
        }
    }

    fn imap(&self) -> bool {
        matches!(self.job.source, SourceSpec::Imap { .. })
    }

    fn ask(&mut self, phase: Phase, effects: Vec<Effect>) -> Go {
        self.phase = phase;
        self.asked = effects.clone();
        Step::Do(effects)
    }

    fn ask_one(&mut self, phase: Phase, ask: Ask) -> Go {
        self.ask(phase, vec![Effect::Ask(ask)])
    }

    fn checkpoint_now(&self) -> Checkpoint {
        Checkpoint {
            seq: self.settled.seq,
            after_key: None,
            counters: self.tally.counters.clone(),
            inside: None,
        }
    }

    /// The checkpoint file: the content checkpoint and the mail cursors.
    fn checkpoint_value(&self, c: &Checkpoint) -> Value {
        let mut v = json!(c);
        v["mail"] = json!({
            "folders": self.folders,
            "listed_after": self.listed_after,
            "offset": self.offset,
            "previous": self.previous,
        });
        v
    }

    fn status(&self, env: &Env, state: RunState) -> Status {
        let c = &self.tally.counters;
        Status {
            run: self.job.run.clone(),
            state,
            dry_run: self.job.dry_run,
            counters: c.clone(),
            started_ms: self.started_ms,
            updated_ms: env.now_ms,
            read_rate: rate(
                c.bytes_read.saturating_sub(self.tally.base.2),
                env.now_ms - self.started_ms,
            ),
            eta_s: None,
            last_error: self.ending.as_ref().and_then(|e| e.error.clone()),
            timings: None,
            activity: None,
            log: Vec::new(),
        }
    }

    fn record(&self, file: RunFile, value: Value) -> Effect {
        let run = &self.job.run;
        let key = match file {
            RunFile::Status => status_key(run),
            RunFile::Checkpoint => checkpoint_key(run),
            RunFile::Report => report_key(run),
        };
        Effect::Ask(Ask::Record { file, key, value })
    }

    fn notice(&mut self, code: &pigeon_kit::problem::Code, mailbox: Option<&str>, message: String) {
        self.notices.push(Notice {
            code: code.as_str().to_owned(),
            mailbox: mailbox.map(str::to_owned),
            message,
        });
    }

    // Starting.

    fn start(&mut self, env: &Env) -> Go {
        self.started_ms = env.now_ms;
        let problems = self.job.check();
        if !problems.is_empty() {
            let codes: Vec<&str> = problems.codes();
            return self.end(
                env,
                RunState::Failed,
                Some(format!("the job is not well formed: {}", codes.join(", "))),
                false,
            );
        }
        self.stop_at_ms = self.job.stop_at_ms(self.started_ms);
        self.tally = Tally::resume(self.settled.counters.clone(), DUP_CAP);
        let status = self.status(env, RunState::Running);
        let effects = vec![self.record(RunFile::Status, json!(status))];
        self.ask(Phase::Starting, effects)
    }

    fn started(&mut self, env: &Env) -> Go {
        self.attempt = 0;
        if self.imap() {
            self.connect(env, Phase::Connecting)
        } else {
            self.next(env)
        }
    }

    fn connect(&mut self, env: &Env, phase: Phase) -> Go {
        let SourceSpec::Imap { pin, .. } = &self.job.source else {
            return self.next(env);
        };
        let pin = pin.clone();
        let endpoint = match self.job.endpoint() {
            Ok(Some(e)) => e,
            Ok(None) => return self.next(env),
            Err(p) => return self.end(env, RunState::Failed, Some(first_error(&p)), false),
        };
        self.selected = None;
        let account = self.job.account.clone();
        self.ask_one(
            phase,
            Ask::Connect {
                endpoint,
                account,
                pin,
            },
        )
    }

    fn connected(&mut self, env: &Env) -> Go {
        self.connected = true;
        if self.phase == Phase::Reconnecting {
            return self.after_reconnect(env);
        }
        self.attempt = 0;
        if self.listed {
            self.next(env)
        } else {
            self.ask_one(
                Phase::Listing,
                Ask::Mail {
                    request: Request::List { special_use: false },
                },
            )
        }
    }

    fn after_reconnect(&mut self, env: &Env) -> Go {
        let needs = self.retry.as_ref().is_some_and(|(p, _)| p.needs_mailbox());
        if let (true, Some(raw)) = (needs, self.folder.clone()) {
            return self.ask_one(
                Phase::Reselecting,
                Ask::Mail {
                    request: Request::Examine { mailbox: raw },
                },
            );
        }
        self.ask_again(env)
    }

    fn ask_again(&mut self, env: &Env) -> Go {
        match self.retry.take() {
            Some((phase, effects)) => self.ask(phase, effects),
            None => self.next(env),
        }
    }

    fn listed(&mut self, env: &Env, mailboxes: Vec<pigeon_email::Mailbox>) -> Go {
        self.attempt = 0;
        let SourceSpec::Imap {
            preset, selection, ..
        } = self.job.source.clone()
        else {
            return self.next(env);
        };
        let preset = if preset == BRIDGE {
            pigeon_email_protonmail::bridge::preset()
        } else {
            pigeon_email_imap::preset(&preset)
        };
        let preset = match preset {
            Ok(p) => p,
            Err(p) => return self.end(env, RunState::Failed, Some(first_error(&p)), false),
        };
        let plan = preset.plan(mailboxes, &selection);
        for m in &plan.missing {
            self.notice(
                &codes::MISSING_MAILBOX,
                Some(m),
                format!("the mailbox {m} was chosen and is not on the server"),
            );
        }
        refresh(&mut self.folders, plan.mailboxes);
        self.listed = true;
        self.note_skips(env);
        self.next(env)
    }

    /// A line for each mailbox newly left out (the platform's skipped-folder line).
    fn note_skips(&mut self, env: &Env) {
        let provider = self.job.provider().to_owned();
        let account = self.job.account.clone();
        let mut lines = Vec::new();
        for (raw, f) in &mut self.folders {
            if f.skip == f.noted {
                continue;
            }
            f.noted = f.skip;
            let Some(skip) = f.skip else { continue };
            let origin = Origin {
                account: account.clone(),
                bucket: bucket(&provider, raw),
                key: "folder".into(),
                etag: None,
                listed_size: 0,
                modified: None,
                mail: Some(MailOrigin {
                    provider: provider.clone(),
                    mailbox: f.mailbox.clone(),
                    special_use: f.special_use.clone(),
                    location: MailLocation::Folder,
                }),
            };
            let mut line = line_of(env, origin, Verdict::Skipped, Reason::Flagged);
            line.error = Some(skip.word().to_owned());
            lines.push(line);
        }
        self.open.extend(lines);
    }

    // The loop.

    fn next(&mut self, env: &Env) -> Go {
        loop {
            if self.open.len() >= PART_LINES {
                return self.flush();
            }
            if self.stop_at_ms.is_some_and(|s| env.now_ms >= s) {
                return self.end(env, RunState::Stopped, None, false);
            }
            if self.job.max_messages.is_some_and(|m| self.read >= m) {
                return self.end(env, RunState::Stopped, None, false);
            }
            if self.imap() {
                if let Some(step) = self.next_imap(env) {
                    return step;
                }
            } else if let Some(step) = self.next_export(env) {
                return step;
            }
        }
    }

    /// The next IMAP effect, or none to loop again.
    fn next_imap(&mut self, env: &Env) -> Option<Go> {
        if !self.connected {
            return Some(self.connect(env, Phase::Connecting));
        }
        if let Some(raw) = self.folder.clone() {
            let Some(f) = self.folders.get(&raw) else {
                self.folder = None;
                return None;
            };
            let uid_validity = f.uid_validity.unwrap_or(0);
            if let Some(uid) = self.queue.pop_front() {
                self.current = Some(Current {
                    message: Message::Imap {
                        mailbox: raw.clone(),
                        uid_validity,
                        uid,
                    },
                    size: 0,
                    raw: raw.clone(),
                    mailbox: f.mailbox.clone(),
                    special_use: f.special_use.clone(),
                    item: None,
                    metrics: None,
                    decision: None,
                    key: None,
                });
                return Some(self.ask_one(
                    Phase::Sizing,
                    Ask::Mail {
                        request: Request::Size { uid },
                    },
                ));
            }
            let (last, high) = (f.last_uid.max(self.window_last), f.high_uid);
            if let Some(f) = self.folders.get_mut(&raw) {
                f.last_uid = last;
            }
            if last < high {
                let first = last + 1;
                let to = last.saturating_add(UID_WINDOW).min(high);
                self.window_last = to;
                return Some(self.ask_one(
                    Phase::Searching,
                    Ask::Mail {
                        request: Request::Search { first, last: to },
                    },
                ));
            }
            if let Some(f) = self.folders.get_mut(&raw) {
                f.done = true;
            }
            self.folder = None;
            return None;
        }
        let next = self
            .folders
            .iter()
            .find(|(_, f)| !f.done && f.skip.is_none())
            .map(|(raw, _)| raw.clone());
        let Some(raw) = next else {
            return Some(self.end(env, RunState::Done, None, false));
        };
        self.folder = Some(raw.clone());
        self.window_last = 0;
        self.queue.clear();
        let total: u64 = self.folders.values().filter_map(|f| f.expected).sum();
        let progress = Common::Progress(Progress {
            unit: "messages".into(),
            done: self.tally.counters.files,
            total: (total > 0).then_some(total),
            label: pigeon_kit::env::format_time(env.now_ms),
        });
        Some(self.ask(
            Phase::Examining,
            vec![
                Effect::Ask(Ask::Mail {
                    request: Request::Examine { mailbox: raw },
                }),
                Effect::Common(progress),
            ],
        ))
    }

    /// Takes an `EXAMINE`'s answer for the mailbox being read.
    fn examined(&mut self, env: &Env, uid_validity: u32, uid_next: u32, exists: u32) -> Go {
        let reselecting = self.phase == Phase::Reselecting;
        if !reselecting {
            self.attempt = 0;
        }
        let Some(raw) = self.folder.clone() else {
            return self.next(env);
        };
        self.selected = Some(raw.clone());
        let Some(f) = self.folders.get_mut(&raw) else {
            return self.next(env);
        };
        let before = f.uid_validity;
        if f.observe(uid_validity, uid_next, exists) {
            let mailbox = f.mailbox.clone();
            self.notice(
                &codes::UIDVALIDITY_CHANGED,
                Some(&mailbox),
                format!(
                    "UIDVALIDITY of {mailbox} changed from {} to {uid_validity}: it is read again from its start; the space keeps one copy of each message",
                    before.unwrap_or(0)
                ),
            );
            self.queue.clear();
            self.window_last = 0;
            self.current = None;
            self.retry = None;
            return self.next(env);
        }
        if reselecting {
            return self.ask_again(env);
        }
        self.next(env)
    }

    fn found(&mut self, env: &Env, uids: Vec<u32>) -> Go {
        self.attempt = 0;
        let first = self
            .folder
            .as_ref()
            .and_then(|r| self.folders.get(r))
            .map_or(0, |f| f.last_uid);
        let mut uids: Vec<u32> = uids
            .into_iter()
            .filter(|u| *u > first && *u <= self.window_last)
            .collect();
        uids.sort_unstable();
        uids.dedup();
        self.queue = uids.into();
        self.next(env)
    }

    fn sized(&mut self, env: &Env, size: u64) -> Go {
        self.attempt = 0;
        let Some(c) = self.current.as_mut() else {
            return self.next(env);
        };
        c.size = size;
        self.stage_current(env)
    }

    /// Stages the message in hand, or records it too large.
    fn stage_current(&mut self, env: &Env) -> Go {
        let max = self.job.max_message();
        let Some(c) = self.current.as_ref() else {
            return self.next(env);
        };
        if c.size > max {
            let c = self
                .current
                .take()
                .unwrap_or_else(|| unreachable!("in hand"));
            let mut line = self.line(env, &c, Verdict::Skipped, Reason::Flagged);
            line.flags = vec![Flag::TooLarge];
            self.finish(&c, line, false);
            return self.next(env);
        }
        let stage = Ask::Stage {
            message: c.message.clone(),
            size: c.size,
        };
        self.ask_one(Phase::Staging, stage)
    }

    /// The next export effect, or none to loop again.
    fn next_export(&mut self, env: &Env) -> Option<Go> {
        let SourceSpec::Export { root, shape, .. } = self.job.source.clone() else {
            return Some(self.end(env, RunState::Failed, None, false));
        };
        if let Some(item) = self.items.pop_front() {
            return Some(self.take_item(env, &root, item));
        }
        if shape == Shape::Proton && self.labels.is_none() {
            let path =
                joined(&root, pigeon_email_protonmail::export::LABELS_FILE).unwrap_or_default();
            return Some(self.ask_one(
                Phase::ReadingLabels,
                Ask::Read {
                    path,
                    offset: 0,
                    max_bytes: MAX_LABELS_BYTES,
                    optional: true,
                },
            ));
        }
        if shape == Shape::Manifest {
            if self.export_done {
                return Some(self.end_export(env));
            }
            let path =
                joined(&root, pigeon_email_protonmail::export::MANIFEST_FILE).unwrap_or_default();
            return Some(self.ask_one(
                Phase::ReadingManifest,
                Ask::Read {
                    path,
                    offset: self.offset,
                    max_bytes: MANIFEST_CHUNK,
                    optional: false,
                },
            ));
        }
        if self.listing_started && !self.more {
            return Some(self.end_export(env));
        }
        self.listing_started = true;
        Some(self.ask_one(
            Phase::ListingFiles,
            Ask::Files {
                root,
                after: self.listed_after.clone(),
                max: PAGE_FILES,
            },
        ))
    }

    fn end_export(&mut self, env: &Env) -> Go {
        for f in self.folders.values_mut() {
            f.done = true;
        }
        self.end(env, RunState::Done, None, false)
    }

    fn take_item(&mut self, env: &Env, root: &str, item: Item) -> Go {
        let Some(path) = joined(root, &item.file) else {
            self.left += 1;
            return self.next(env);
        };
        let mailbox = item.mailbox.clone().unwrap_or_else(|| INBOX.to_owned());
        self.current = Some(Current {
            message: Message::File { path },
            size: item.size,
            raw: mailbox.clone(),
            mailbox,
            special_use: Vec::new(),
            item: Some(item.clone()),
            metrics: None,
            decision: None,
            key: None,
        });
        match item.metadata.as_deref().and_then(|m| joined(root, m)) {
            Some(path) => self.ask_one(
                Phase::ReadingMetadata,
                Ask::Read {
                    path,
                    offset: 0,
                    max_bytes: MAX_METADATA_BYTES,
                    optional: false,
                },
            ),
            None => self.stage_current(env),
        }
    }

    fn labels_read(&mut self, env: &Env, text: Option<String>) -> Go {
        self.attempt = 0;
        let labels = match text {
            Some(t) => Labels::parse(&t),
            None => Ok(Labels::system()),
        };
        match labels {
            Ok(l) => {
                self.labels = Some(l);
                self.next(env)
            }
            Err(p) => self.end(env, RunState::Failed, Some(first_error(&p)), false),
        }
    }

    fn metadata_read(&mut self, env: &Env, text: Option<String>) -> Go {
        self.attempt = 0;
        let parsed = Metadata::parse(text.as_deref().unwrap_or_default()).map(|m| {
            let place = match &self.labels {
                Some(l) => m.place(l),
                None => m.place(&Labels::system()),
            };
            (m.size, place)
        });
        let Some(c) = self.current.as_mut() else {
            return self.next(env);
        };
        match parsed {
            Ok((size, (mailbox, special, _labels))) => {
                c.raw = mailbox.clone();
                c.mailbox = mailbox;
                c.special_use = special.into_iter().collect();
                if let Some(size) = size.filter(|_| c.size == 0) {
                    c.size = size;
                }
                self.stage_current(env)
            }
            Err(p) => self.failed_object(env, &p),
        }
    }

    fn files_listed(&mut self, env: &Env, files: Vec<Listed>, more: bool) -> Go {
        self.attempt = 0;
        let SourceSpec::Export { shape, .. } = &self.job.source else {
            return self.next(env);
        };
        let (items, after, left) = page(files, *shape, self.listed_after.as_deref(), more);
        self.more = more && after.is_some();
        if after.is_some() {
            self.listed_after = after;
        }
        self.left += left;
        self.items = items.into();
        self.next(env)
    }

    fn manifest_read(&mut self, env: &Env, text: Option<String>) -> Go {
        self.attempt = 0;
        let text = text.unwrap_or_default();
        if text.is_empty() {
            self.export_done = true;
            return self.next(env);
        }
        match manifest_entries(&text, 0, self.previous.as_deref()) {
            Ok(entries) if entries.is_empty() => self.end(
                env,
                RunState::Failed,
                Some(format!(
                    "{}: a manifest line is longer than {MANIFEST_CHUNK} bytes",
                    codes::SOURCE
                )),
                false,
            ),
            Ok(entries) => {
                let base = self.offset;
                if let Some((e, _)) = entries.last() {
                    self.previous = Some(e.file.clone());
                }
                self.items = entries
                    .into_iter()
                    .map(|(e, end)| Item {
                        mailbox: Some(e.mailbox().to_owned()),
                        file: e.file,
                        size: 0,
                        metadata: None,
                        sha256: Some(e.sha256),
                        end: Some(base + end as u64),
                    })
                    .collect();
                // The offset moves as each message finishes; `previous` guards the order.
                self.next(env)
            }
            Err(p) => self.end(env, RunState::Failed, Some(first_error(&p)), false),
        }
    }

    // A message.

    fn staged(&mut self, env: &Env, metrics: Metrics) -> Go {
        self.attempt = 0;
        let sha = metrics.sha256.clone();
        let Some(c) = self.current.as_mut() else {
            return self.next(env);
        };
        if c.size == 0 {
            c.size = metrics.size;
        }
        let expected = c.item.as_ref().and_then(|i| i.sha256.clone());
        c.metrics = Some(metrics);
        if expected.is_some_and(|e| e != sha) {
            let p = Problems::one(Problem::error(
                codes::CHECKSUM,
                "the message's SHA-256 is not the one its manifest names",
            ));
            return self.failed_object(env, &p);
        }
        if self.seen.contains(&sha) {
            return self.decided(env, &Lookup::SeenInRun);
        }
        match blob_key(&sha) {
            Ok(key) => self.ask_one(Phase::Heading, Ask::Head { key }),
            Err(p) => self.failed_object(env, &p),
        }
    }

    fn decided(&mut self, env: &Env, lookup: &Lookup) -> Go {
        self.attempt = 0;
        let dry = self.job.dry_run;
        let run = self.job.run.clone();
        let Some(c) = self.current.as_mut() else {
            return self.next(env);
        };
        let Some(m) = c.metrics.clone() else {
            return self.next(env);
        };
        let d = decide(&m, lookup, dry);
        c.decision = Some(d);
        let blob = blob_key(&m.sha256).ok();
        let write = match (d.verdict, dry) {
            (Verdict::Upload, false) => blob.clone(),
            (Verdict::Conflict, false) => pigeon_content::quarantine_key(&run, &m.sha256).ok(),
            _ => None,
        };
        let Some(key) = write else {
            c.key = blob;
            return self.settle(env);
        };
        c.key = Some(key.clone());
        let over_writes = self
            .budget
            .writes
            .is_some_and(|w| self.spent.writes.saturating_add(1) > w);
        let over_bytes = self
            .budget
            .bytes
            .is_some_and(|b| self.spent.bytes.saturating_add(m.size) > b);
        if over_writes || over_bytes {
            // Not finished: put back, so the cursor stops before it.
            self.put_back();
            return self.end(env, RunState::Stopped, None, true);
        }
        let put = Ask::Put {
            from: c.message.clone(),
            key,
            size: m.size,
            sha256: m.sha256.clone(),
            multipart: m.size > SINGLE_MAX,
        };
        self.ask_one(Phase::Putting, put)
    }

    fn put_back(&mut self) {
        let Some(c) = self.current.take() else { return };
        match (c.message, c.item) {
            (Message::Imap { uid, .. }, _) => self.queue.push_front(uid),
            (Message::File { .. }, Some(item)) => self.items.push_front(item),
            (Message::File { .. }, None) => {}
        }
    }

    fn put_done(&mut self, env: &Env) -> Go {
        self.attempt = 0;
        if let Some(m) = self.current.as_ref().and_then(|c| c.metrics.as_ref()) {
            self.spent.writes += 1;
            self.spent.bytes += m.size;
        }
        self.settle(env)
    }

    fn settle(&mut self, env: &Env) -> Go {
        let Some(c) = self.current.take() else {
            return self.next(env);
        };
        let Some(d) = c.decision else {
            return self.next(env);
        };
        let line = self.line(env, &c, d.verdict, d.reason);
        self.finish(&c, line, true);
        self.next(env)
    }

    fn failed_object(&mut self, env: &Env, problems: &Problems) -> Go {
        self.attempt = 0;
        let Some(c) = self.current.take() else {
            return self.next(env);
        };
        let mut line = self.line(env, &c, Verdict::Failed, Reason::Error);
        line.error = Some(first_error(problems));
        self.finish(&c, line, c.metrics.is_some());
        self.next(env)
    }

    /// Where the message in hand was seen.
    fn origin(&self, c: &Current) -> Origin {
        let provider = self.job.provider().to_owned();
        let (key, location) = match (&c.message, &self.job.source) {
            (
                Message::Imap {
                    uid_validity, uid, ..
                },
                _,
            ) => (
                format!("{uid_validity}/{uid}"),
                MailLocation::Imap {
                    uid_validity: *uid_validity,
                    uid: *uid,
                },
            ),
            (Message::File { .. }, SourceSpec::Export { export_id, .. }) => {
                let entry = c.item.as_ref().map_or("", |i| i.file.as_str());
                let entry_sha256 = sha256_hex(entry.as_bytes());
                (
                    format!("{export_id}/{entry_sha256}"),
                    MailLocation::ProtonExport {
                        export_id: export_id.clone(),
                        entry_sha256,
                    },
                )
            }
            (Message::File { path }, _) => (path.clone(), MailLocation::Folder),
        };
        Origin {
            account: self.job.account.clone(),
            bucket: bucket(&provider, &c.raw),
            key,
            etag: None,
            listed_size: c.size,
            modified: None,
            mail: Some(MailOrigin {
                provider,
                mailbox: c.mailbox.clone(),
                special_use: c.special_use.clone(),
                location,
            }),
        }
    }

    fn line(&self, env: &Env, c: &Current, verdict: Verdict, reason: Reason) -> ManifestLine {
        let mut line = line_of(env, self.origin(c), verdict, reason);
        if let Some(m) = &c.metrics {
            line.sha256.clone_from(&m.sha256);
            line.blake3 = m.blake3.clone().unwrap_or_default();
            line.size = m.size;
        }
        line.r2_key = if verdict.held() {
            c.key.clone().or_else(|| blob_key(&line.sha256).ok())
        } else {
            c.key.clone().filter(|_| verdict == Verdict::Conflict)
        };
        line
    }

    /// Records a finished message's line and moves its cursor past it.
    fn finish(&mut self, c: &Current, line: ManifestLine, read: bool) {
        let counters = &mut self.tally.counters;
        counters.listed += 1;
        counters.listed_bytes += c.size.max(line.size);
        if read {
            counters.bytes_read += line.size;
        }
        self.tally.record(&line, false, false);
        if line.verdict.held() && !line.sha256.is_empty() {
            self.seen.insert(line.sha256.clone());
        }
        let f = self
            .folders
            .entry(c.raw.clone())
            .or_insert_with(|| Folder::new(&c.mailbox));
        f.epoch_examined += 1;
        f.counts.examined += 1;
        if read {
            f.counts.bytes_read += line.size;
        }
        match line.verdict {
            Verdict::Upload => {
                f.counts.stored += 1;
                f.counts.bytes_written += line.size;
            }
            Verdict::WouldUpload => f.counts.stored += 1,
            Verdict::Duplicate => f.counts.duplicates += 1,
            Verdict::Skipped => f.counts.skipped += 1,
            Verdict::Failed => f.counts.failed += 1,
            _ => {}
        }
        match &c.message {
            Message::Imap { uid, .. } => f.last_uid = f.last_uid.max(*uid),
            Message::File { .. } => {
                if let Some(end) = c.item.as_ref().and_then(|i| i.end) {
                    self.offset = end;
                }
            }
        }
        self.read += 1;
        self.open.push(line);
    }

    // Parts, the ending.

    fn flush(&mut self) -> Go {
        let now = self.checkpoint_now();
        let parts = cut(&self.job.run, &self.open, self.open.len(), &now, Some(&now));
        let next = parts.last().map_or(now, |p| p.checkpoint.clone());
        let mut effects: Vec<Effect> = parts
            .into_iter()
            .map(|p| {
                Effect::Ask(Ask::Write {
                    key: p.key,
                    body: p.body,
                })
            })
            .collect();
        effects.push(self.record(RunFile::Checkpoint, self.checkpoint_value(&next)));
        effects.push(Effect::Common(Common::Checkpoint));
        self.ask(Phase::Flushing, effects)
    }

    fn flushed(&mut self, env: &Env) -> Go {
        self.attempt = 0;
        let now = self.checkpoint_now();
        let parts = cut(&self.job.run, &self.open, self.open.len(), &now, Some(&now)).len();
        self.settled = Checkpoint {
            seq: self.settled.seq + parts as u64,
            ..now
        };
        self.open.clear();
        if self.ending.is_some() {
            return self.report(env);
        }
        self.next(env)
    }

    fn end(&mut self, env: &Env, state: RunState, error: Option<String>, budget_spent: bool) -> Go {
        self.ending = Some(End {
            state,
            error,
            budget_spent,
        });
        if !self.open.is_empty() {
            return self.flush();
        }
        self.report(env)
    }

    fn ending_of(&self, finished_ms: i64) -> Ending {
        let end = self.ending.clone().unwrap_or(End {
            state: RunState::Failed,
            error: Some("the run ended without a report".into()),
            budget_spent: false,
        });
        Ending {
            run: self.job.run.clone(),
            state: end.state,
            dry_run: self.job.dry_run,
            started_ms: self.started_ms,
            finished_ms,
            continues: None,
            budget_spent: end.budget_spent,
            error: end.error,
        }
    }

    fn report(&mut self, env: &Env) -> Go {
        let report = self.tally.report(&self.ending_of(env.now_ms));
        let status = self.status(env, report.state);
        self.report = Some(report);
        let receipt = self.receipt();
        let effects = vec![
            self.record(RunFile::Status, json!(status)),
            self.record(RunFile::Report, json!(receipt)),
        ];
        self.ask(Phase::Reporting, effects)
    }

    fn receipt(&self) -> Receipt {
        Receipt {
            report: self
                .report
                .clone()
                .unwrap_or_else(|| self.tally.report(&self.ending_of(self.started_ms))),
            provider: self.job.provider().to_owned(),
            folders: summaries(&self.folders),
            notices: self.notices.clone(),
            left: self.left,
        }
    }

    /// A failed effect: the person is asked when only they can answer; a message gone is that
    /// message's failure; otherwise asked again after a pause (with a new session when it
    /// dropped), up to [`ATTEMPTS`] tries, then what the phase does with a failure.
    fn failed(&mut self, env: &Env, asked: Vec<Effect>, problems: Problems) -> Go {
        let first = first_error(&problems);
        if imap_codes::for_the_person(&problems)
            || has(&problems, pigeon_email_protonmail::codes::PIN.as_str())
            || has(&problems, pigeon_email_protonmail::codes::HOST.as_str())
        {
            return self.end(env, RunState::Failed, Some(first), false);
        }
        if has(&problems, imap_codes::DISAPPEARED.as_str())
            && matches!(self.phase, Phase::Sizing | Phase::Staging)
        {
            return self.failed_object(env, &problems);
        }
        if self.phase == Phase::Examining && has(&problems, imap_codes::MAILBOX.as_str()) {
            self.attempt = 0;
            if let Some(raw) = self.folder.take()
                && let Some(f) = self.folders.get_mut(&raw)
            {
                f.skip = Some(Skip::Nonexistent);
                f.done = true;
            }
            self.note_skips(env);
            return self.next(env);
        }
        self.attempt += 1;
        if self.attempt < ATTEMPTS {
            let i = usize::try_from(self.attempt - 1).unwrap_or(0);
            let ms = problems
                .iter()
                .filter_map(|p| match p.next {
                    Some(Next::Retry { after_ms }) => Some(after_ms),
                    _ => None,
                })
                .max()
                .unwrap_or(BACKOFF_MS[i.min(BACKOFF_MS.len() - 1)]);
            if self.imap() && imap_codes::needs_reconnect(&problems) {
                self.connected = false;
                self.selected = None;
            }
            if !matches!(
                self.phase,
                Phase::Connecting | Phase::Reconnecting | Phase::Reselecting
            ) {
                self.retry = Some((self.phase, asked));
            }
            return self.ask(Phase::Retrying, vec![Effect::Common(Common::Sleep { ms })]);
        }
        self.attempt = 0;
        self.retry = None;
        match self.phase {
            Phase::Sizing
            | Phase::Staging
            | Phase::Heading
            | Phase::Putting
            | Phase::ReadingMetadata => self.failed_object(env, &problems),
            Phase::Starting => self.started(env),
            Phase::Flushing => {
                self.open.clear();
                self.ending = Some(End {
                    state: RunState::Failed,
                    error: Some(format!("the manifest could not be written ({first})")),
                    budget_spent: false,
                });
                self.report(env)
            }
            Phase::Reporting | Phase::Done | Phase::Start | Phase::Retrying => {
                self.phase = Phase::Done;
                Step::Done(self.receipt())
            }
            _ => {
                // The message in hand is not finished: the cursor stops before it.
                self.put_back();
                self.end(
                    env,
                    RunState::Failed,
                    Some(format!(
                        "{}: the source could not be reached ({first})",
                        codes::SOURCE
                    )),
                    false,
                )
            }
        }
    }
}

/// A line of a message (or a mailbox) at `origin`, before its bytes are known.
fn line_of(env: &Env, origin: Origin, verdict: Verdict, reason: Reason) -> ManifestLine {
    ManifestLine {
        id: line_id(&origin, &[]),
        size: origin.listed_size,
        origin,
        member: None,
        sha256: String::new(),
        blake3: String::new(),
        mime: MIME.into(),
        kind: Kind::Email,
        norm_name: String::new(),
        simhash: None,
        verdict,
        reason,
        flags: Vec::new(),
        hints: Vec::new(),
        r2_key: None,
        error: None,
        at_ms: env.now_ms,
        not_opened: None,
        transform: Vec::new(),
        extracted: None,
    }
}

fn stem(path: &str) -> &str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".metadata.json") {
        &path[..path.len() - ".metadata.json".len()]
    } else if lower.ends_with(".eml") {
        &path[..path.len() - 4]
    } else {
        path
    }
}

/// The messages of one listing page: safe paths after `after`, sorted; with `more`, the last
/// stem's files wait for the next page (so a message and its metadata are read together).
/// Answers the items, the cursor to list after, and how many files were passed over.
pub fn page(
    files: Vec<Listed>,
    shape: Shape,
    after: Option<&str>,
    more: bool,
) -> (Vec<Item>, Option<String>, u64) {
    let mut files: Vec<Listed> = files
        .into_iter()
        .filter(|f| pigeon_email_protonmail::safe_path(&f.path))
        .filter(|f| after.is_none_or(|a| f.path.as_str() > a))
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files.dedup_by(|a, b| a.path == b.path);
    if more && let Some(last) = files.last().map(|f| stem(&f.path).to_owned()) {
        let keep = files
            .iter()
            .rposition(|f| stem(&f.path) != last)
            .map_or(files.len(), |i| i + 1);
        files.truncate(keep);
    }
    let cursor = files.last().map(|f| f.path.clone());
    let eml = |p: &str| p.to_ascii_lowercase().ends_with(".eml");
    let paths: BTreeSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
    let mut items = Vec::new();
    let mut left = 0;
    for f in files.iter().filter(|f| eml(&f.path)) {
        match shape {
            Shape::Proton => {
                let metadata = format!("{}.metadata.json", stem(&f.path));
                if paths.contains(metadata.as_str()) {
                    items.push(Item {
                        file: f.path.clone(),
                        size: f.size,
                        metadata: Some(metadata),
                        mailbox: None,
                        sha256: None,
                        end: None,
                    });
                } else {
                    left += 1;
                }
            }
            _ => {
                let mailbox = f
                    .path
                    .rsplit_once('/')
                    .map_or(INBOX, |(dir, _)| dir)
                    .to_owned();
                if pigeon_email::valid_mailbox_name(&mailbox) {
                    items.push(Item {
                        file: f.path.clone(),
                        size: f.size,
                        metadata: None,
                        mailbox: Some(mailbox),
                        sha256: None,
                        end: None,
                    });
                } else {
                    left += 1;
                }
            }
        }
    }
    (items, cursor, left)
}

impl Machine for Import {
    type Effect = Effect;
    type Outcome = Outcome;
    type Receipt = Receipt;
    const SNAPSHOT_SCHEMA: u32 = 2;
    const RESUMES: SchemaRange = SchemaRange::new(1, 2);

    fn declaration() -> Declaration {
        crate::declaration()
    }

    fn step(&mut self, env: &Env, outcome: Option<Outcome>) -> Go {
        let Some(outcome) = outcome else {
            if !self.asked.is_empty() {
                return Step::Do(self.asked.clone());
            }
            return match self.phase {
                Phase::Start => self.start(env),
                Phase::Done => Step::Done(self.receipt()),
                _ => Step::Wait,
            };
        };
        let asked = std::mem::take(&mut self.asked);
        use pigeon_email_imap::Reply as Imap;
        match (self.phase, outcome) {
            (Phase::Done, _) => Step::Done(self.receipt()),
            (_, Outcome::Reply(Reply::Failed { problems })) if !asked.is_empty() => {
                self.failed(env, asked, problems)
            }
            (Phase::Starting, Outcome::Reply(Reply::Done)) => self.started(env),
            (Phase::Connecting | Phase::Reconnecting, Outcome::Reply(Reply::Done)) => {
                self.connected(env)
            }
            (
                Phase::Listing,
                Outcome::Answer(Answer::Mail {
                    reply: Imap::Listed { mailboxes },
                }),
            ) => self.listed(env, mailboxes),
            (
                Phase::Examining | Phase::Reselecting,
                Outcome::Answer(Answer::Mail {
                    reply:
                        Imap::Examined {
                            exists,
                            uid_validity,
                            uid_next,
                        },
                }),
            ) => self.examined(env, uid_validity, uid_next, exists),
            (
                Phase::Searching,
                Outcome::Answer(Answer::Mail {
                    reply: Imap::Found { uids },
                }),
            ) => self.found(env, uids),
            (
                Phase::Sizing,
                Outcome::Answer(Answer::Mail {
                    reply: Imap::Sized { size, .. },
                }),
            ) => self.sized(env, size),
            (Phase::ReadingLabels, Outcome::Answer(Answer::Text { text })) => {
                self.labels_read(env, text)
            }
            (Phase::ReadingMetadata, Outcome::Answer(Answer::Text { text })) => {
                self.metadata_read(env, text)
            }
            (Phase::ReadingManifest, Outcome::Answer(Answer::Text { text })) => {
                self.manifest_read(env, text)
            }
            (Phase::ListingFiles, Outcome::Answer(Answer::Files { files, more })) => {
                self.files_listed(env, files, more)
            }
            (Phase::Staging, Outcome::Answer(Answer::Staged { metrics })) => {
                self.staged(env, metrics)
            }
            (Phase::Heading, Outcome::Answer(Answer::Head { head })) => {
                let lookup = head.map_or(Lookup::Absent, Lookup::Present);
                self.decided(env, &lookup)
            }
            (Phase::Putting, Outcome::Reply(Reply::Done)) => self.put_done(env),
            (Phase::Retrying, Outcome::Reply(Reply::Done)) => {
                if self.imap() && !self.connected {
                    let phase = if self.retry.is_some() {
                        Phase::Reconnecting
                    } else {
                        Phase::Connecting
                    };
                    self.connect(env, phase)
                } else {
                    self.ask_again(env)
                }
            }
            (Phase::Flushing, Outcome::Reply(Reply::Done)) => self.flushed(env),
            (Phase::Reporting, Outcome::Reply(Reply::Done)) => {
                self.phase = Phase::Done;
                Step::Done(self.receipt())
            }
            (_, _) => {
                // An answer this point does not expect: ask again for what it waits on.
                if asked.is_empty() {
                    Step::Wait
                } else {
                    self.asked = asked.clone();
                    Step::Do(asked)
                }
            }
        }
    }

    fn save(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    fn load(state: Value) -> Result<Self, Problems> {
        serde_json::from_value(state).map_err(|e| {
            Problems::one(Problem::error(
                codes::STATE,
                format!("an import's state does not read: {e}"),
            ))
        })
    }

    /// Schema 1 is today's state, from before this machine: the platform's run record
    /// (`{"from": "platform", "job", "run"}`) or the CLI's cursors (`{"from": "cli", "job",
    /// "cursors"}`). It becomes a run that resumes from those cursors ([`crate::migrate`]).
    fn migrate(snapshot: Snapshot) -> Result<Snapshot, Problems> {
        if snapshot.schema != 1 {
            return Err(Problems::one(Problem::error(
                pigeon_kit::problem::codes::snapshot::NO_MIGRATION,
                format!("there is no migration from schema {}", snapshot.schema),
            )));
        }
        let state = crate::migrate::from_one(snapshot.state.clone())?.save();
        Ok(Snapshot {
            schema: 2,
            state,
            pending: false,
            ..snapshot
        })
    }
}
