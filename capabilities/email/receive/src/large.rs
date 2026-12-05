//! The large-message path, as a machine: a message too large to read whole in memory is
//! streamed into the bucket's scratch in chunks and hashed as it comes, published once by its
//! SHA-256 (in parts above one part's size), then parsed by bounded range reads (`email`'s
//! [`MimeWalk`]); each HTML body or file is decoded from its range and published by the host
//! ([`Ask::Extract`]). It ends by writing the derived text, the parsed message, the lines and
//! the record, and cleaning the scratch. Ported from the Data Worker's `mail_large.rs`
//! (`Staged`: stage, publish, cleanup) and `mail_large_mime.rs` (`Extraction`). Started on a
//! message the space already holds (`held`), it is the reparse of a large message.

use base64::Engine;
use pigeon_content::Head;
use pigeon_content_manifest::ManifestLine;
use pigeon_email::stream::{BodyRange, Decode, MimeWalk, Role, TransferEncoding};
use pigeon_email::{Attachment, ContentRef, Parsed, sha256_hex};
use pigeon_kit::declare::Declaration;
use pigeon_kit::machine::{Common, Reply};
use pigeon_kit::{Env, Machine, Problem, Problems, SchemaRange, Step};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codes;
use crate::decide::{Forward, NOT_STORED, ROUTING_MAX_MESSAGE, TOO_LARGE};
use crate::store::{Arrival, Held, Record, What, plan_with};

/// The scratch prefix; private, never backed up.
pub const STAGING_PREFIX: &str = "email-receive-staging/";
/// One scratch chunk and one range read, in bytes (1 MiB).
pub const CHUNK_BYTES: u64 = 1024 * 1024;
/// The fewest bytes a chunk may be (a whole SHA-256 block).
pub const MIN_CHUNK_BYTES: u64 = 64;
/// The most plain text kept from a large message (16 KiB).
pub const TEXT_BYTES: u64 = 16 * 1024;
/// One part of a multipart publish.
pub const PART_BYTES: u64 = pigeon_transfer::PART_BYTES;

/// The key of scratch chunk `index` under `prefix`: `<prefix>00000000` on.
pub fn chunk_key(prefix: &str, index: u64) -> String {
    format!("{prefix}{index:08}")
}

/// The reads that answer `length` bytes of a message staged in chunks of `chunk_bytes`, from
/// `offset`: each as its chunk's index, the offset within it and the bytes taken, in order.
pub fn staged_reads(chunk_bytes: u64, offset: u64, length: u64) -> Vec<(u64, u64, u64)> {
    let mut out = Vec::new();
    let mut at = offset;
    let end = offset + length;
    while at < end {
        let index = at / chunk_bytes;
        let within = at % chunk_bytes;
        let take = (chunk_bytes - within).min(end - at);
        out.push((index, within, take));
        at += take;
    }
    out
}

/// One part of a publish: its number (from 1) and the range of the message it carries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartRange {
    pub number: u32,
    pub offset: u64,
    pub length: u64,
}

/// What the machine asks of its host. On the wire: `{"effect": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum Ask {
    /// Stream the incoming message into scratch objects `<prefix><index, 8 digits>` of
    /// `chunk_bytes` each (the last shorter), hashing it as it comes; stop, writing no more,
    /// once it passes `max_bytes`. Answered [`Answer::Staged`] or [`Answer::TooLarge`].
    Stage {
        prefix: String,
        chunk_bytes: u64,
        max_bytes: u64,
    },
    /// `HEAD` a key in the space. Answered [`Answer::Head`].
    Head { key: String },
    /// Publish the staged message at `key`, create-only, from the scratch chunks: one put, or
    /// a multipart upload of `parts`; verify size and SHA-256. Answered `done`.
    Publish {
        prefix: String,
        chunk_bytes: u64,
        key: String,
        sha256: String,
        size: u64,
        parts: Vec<PartRange>,
    },
    /// Read `length` bytes of the object at `key` from `offset`. Answered [`Answer::Bytes`].
    Read {
        key: String,
        offset: u64,
        length: u64,
    },
    /// Decode the range `start..end` of the object at `key` from its transfer `encoding`
    /// (`email`'s `Decode`, in reads of at most a chunk) and publish the decoded bytes
    /// create-only at their SHA-256's blob key. Answered [`Answer::Extracted`].
    Extract {
        key: String,
        start: u64,
        end: u64,
        encoding: TransferEncoding,
        what: What,
    },
    /// Write the derived objects (replacing any), then the manifest lines and the record.
    /// Answered `done`.
    Write {
        objects: Vec<Object>,
        lines: Vec<ManifestLine>,
        record: Box<Record>,
    },
    /// Delete the scratch chunks `<prefix>00000000` to `chunks - 1`. Answered `done`.
    Cleanup { prefix: String, chunks: u64 },
}

/// A derived object, as text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Object {
    pub key: String,
    pub text: String,
}

/// Every effect: a kit [`Common`] one, or an [`Ask`].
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
    /// The message is staged: its identity, and how many chunks hold it.
    Staged { content: ContentRef, chunks: u64 },
    /// The stream passed the limit after `size` bytes and `chunks` chunks.
    TooLarge { size: u64, chunks: u64 },
    /// The space's answer; none when nothing is at the key.
    Head {
        #[serde(default)]
        head: Option<Head>,
    },
    /// The bytes read: ASCII as `text`, anything else as `base64`.
    Bytes {
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        base64: Option<String>,
    },
    /// The decoded part: its identity, and whether the space held it already.
    Extracted {
        content: ContentRef,
        #[serde(default)]
        held: bool,
        /// Its transfer encoding was damaged.
        #[serde(default)]
        malformed: bool,
    },
}

/// Every outcome: a common reply (`done`, `failed`) or an [`Answer`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Outcome {
    Reply(Reply),
    Answer(Answer),
}

/// Where the machine is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Start,
    Staging,
    Saving,
    Heading,
    Publishing,
    Walking,
    Text,
    Extracting,
    Writing,
    Cleaning,
    Done,
}

/// How a received message ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    Stored,
    Rejected,
}

/// What the machine ends with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    /// `stored` or `rejected`.
    pub outcome: Ended,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// For a rejection: the reason safe to send back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(default)]
    pub duplicate: bool,
    #[serde(default)]
    pub parsed: bool,
    /// The forward the host makes now (none for a reparse or a rejection).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward: Option<Forward>,
    #[serde(default)]
    pub looped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<Record>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The large-message machine. Its start is `{space, arrival, size}`, with the decision's
/// `forward` and `looped`, and optionally `chunk_bytes` (a multiple of 64; 1 MiB unless set)
/// and `held` (the message's identity, when the space holds it: a reparse).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Large {
    pub space: String,
    pub arrival: Arrival,
    /// The size Email Routing stated.
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward: Option<Forward>,
    #[serde(default)]
    pub looped: bool,
    #[serde(default = "chunk_default")]
    pub chunk_bytes: u64,
    /// A reparse of a message the space holds: no staging, no publish, no lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<ContentRef>,

    #[serde(default)]
    pub phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<ContentRef>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub chunks: u64,
    #[serde(default)]
    pub duplicate: bool,
    #[serde(default)]
    pub walk: MimeWalk,
    #[serde(default)]
    pub body: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default)]
    pub text_truncated: bool,
    #[serde(default)]
    pub invalid_encoding: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<ContentRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// Parts the space held before this run (by SHA-256): their lines say `duplicate`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_parts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ending: Option<Receipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<Effect>,
}

fn chunk_default() -> u64 {
    CHUNK_BYTES
}

type Go = Step<Effect, Receipt>;

fn state_problem(why: &str) -> Problems {
    Problems::one(Problem::error(codes::STATE, why.to_owned()))
}

/// The parts a message of `size` bytes is published in: one when it fits one part.
pub fn parts(size: u64) -> Vec<PartRange> {
    let mut out = Vec::new();
    let mut offset = 0;
    let mut number = 1;
    while offset < size {
        let length = PART_BYTES.min(size - offset);
        out.push(PartRange {
            number,
            offset,
            length,
        });
        offset += length;
        number += 1;
    }
    out
}

/// The cleaned text of the first `TEXT_BYTES` decoded, cut at a character boundary.
fn text_preview(decoded: &[u8]) -> (String, bool) {
    let text = String::from_utf8_lossy(decoded);
    let mut end = text.len().min(TEXT_BYTES as usize);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), end < text.len())
}

/// The walk's warnings `email` keeps as stable classes.
fn stable_warning(class: &str) -> Option<&'static str> {
    match class {
        "resource_limit" => Some("resource_limit"),
        "malformed_part" => Some("malformed_part"),
        "missing_boundary" => Some("missing_boundary"),
        "missing_closing_boundary" => Some("missing_closing_boundary"),
        "truncated_part" => Some("truncated_part"),
        "unknown_transfer_encoding" => Some("unknown_transfer_encoding"),
        _ => None,
    }
}

impl Large {
    fn prefix(&self) -> String {
        let id = sha256_hex(
            format!(
                "{}\n{}\n{}",
                self.space, self.arrival.to, self.arrival.at_ms
            )
            .as_bytes(),
        );
        format!("{STAGING_PREFIX}{}/", &id[..32])
    }

    fn ask(&mut self, phase: Phase, effects: Vec<Effect>) -> Go {
        self.phase = phase;
        self.asked = effects.clone();
        Step::Do(effects)
    }

    fn one(&mut self, phase: Phase, a: Ask) -> Go {
        self.ask(phase, vec![Effect::Ask(a)])
    }

    fn reject(&mut self, code: pigeon_kit::Code, reason: &str) -> Go {
        let receipt = Receipt {
            outcome: Ended::Rejected,
            code: Some(code.as_str().to_owned()),
            reason: Some(reason.to_owned()),
            item_id: self.raw.as_ref().map(|r| r.sha256.clone()),
            duplicate: false,
            parsed: false,
            forward: None,
            looped: self.looped,
            record: None,
        };
        self.end(receipt)
    }

    /// Ends with `receipt`, cleaning the scratch first when there is any.
    fn end(&mut self, receipt: Receipt) -> Go {
        self.ending = Some(receipt);
        if self.chunks > 0 && self.held.is_none() {
            let a = Ask::Cleanup {
                prefix: self.prefix(),
                chunks: self.chunks,
            };
            self.chunks = 0;
            return self.one(Phase::Cleaning, a);
        }
        self.finish()
    }

    fn finish(&mut self) -> Go {
        self.phase = Phase::Done;
        self.asked.clear();
        match &self.ending {
            Some(r) => Step::Done(r.clone()),
            None => Step::Wait,
        }
    }

    fn key(&self) -> String {
        self.raw.as_ref().map(ContentRef::key).unwrap_or_default()
    }

    fn start(&mut self) -> Go {
        if self.chunk_bytes < MIN_CHUNK_BYTES || self.chunk_bytes % MIN_CHUNK_BYTES != 0 {
            self.chunk_bytes = CHUNK_BYTES;
        }
        if let Some(held) = self.held.clone() {
            self.raw = Some(held);
            self.duplicate = true;
            return self.walk_next();
        }
        if self.size > ROUTING_MAX_MESSAGE {
            return self.reject(codes::TOO_LARGE, TOO_LARGE);
        }
        let a = Ask::Stage {
            prefix: self.prefix(),
            chunk_bytes: self.chunk_bytes,
            max_bytes: ROUTING_MAX_MESSAGE,
        };
        self.one(Phase::Staging, a)
    }

    fn staged(&mut self, content: ContentRef, chunks: u64) -> Go {
        self.chunks = chunks;
        if content.size == 0 {
            return self.reject(codes::EMPTY, crate::decide::EMPTY);
        }
        self.raw = Some(content);
        self.ask(Phase::Saving, vec![Effect::Common(Common::Checkpoint)])
    }

    fn head(&mut self) -> Go {
        let a = Ask::Head { key: self.key() };
        self.one(Phase::Heading, a)
    }

    fn headed(&mut self, head: Option<Head>) -> Go {
        let Some(raw) = self.raw.clone() else {
            return self.reject(codes::NOT_STORED, NOT_STORED);
        };
        match head {
            Some(h) if h.matches_bytes(raw.size, &raw.sha256, None) => {
                self.duplicate = true;
                self.walk_next()
            }
            Some(h) if h.sha256.is_some() => self.reject(codes::NOT_STORED, NOT_STORED),
            _ => {
                let a = Ask::Publish {
                    prefix: self.prefix(),
                    chunk_bytes: self.chunk_bytes,
                    key: raw.key(),
                    sha256: raw.sha256.clone(),
                    size: raw.size,
                    parts: parts(raw.size),
                };
                self.one(Phase::Publishing, a)
            }
        }
    }

    fn size(&self) -> u64 {
        self.raw.as_ref().map_or(0, |r| r.size)
    }

    /// The next step of the parse: a range of the walk, a body, or the end.
    fn walk_next(&mut self) -> Go {
        let size = self.size();
        if self.walk.offset < size {
            let offset = self.walk.offset;
            let a = Ask::Read {
                key: self.key(),
                offset,
                length: (size - offset).min(self.chunk_bytes),
            };
            return self.one(Phase::Walking, a);
        }
        while let Some(body) = self.walk.bodies.get(self.body).cloned() {
            match body.role {
                Role::Text if self.text.is_none() => {
                    let a = Ask::Read {
                        key: self.key(),
                        offset: body.start,
                        length: (body.end - body.start).min(TEXT_BYTES),
                    };
                    return self.one(Phase::Text, a);
                }
                Role::Html if self.html.is_none() => return self.extract(&body, What::Html),
                Role::Attachment => return self.extract(&body, What::Attachment),
                _ => self.body += 1,
            }
        }
        self.write()
    }

    fn extract(&mut self, body: &BodyRange, what: What) -> Go {
        let a = Ask::Extract {
            key: self.key(),
            start: body.start,
            end: body.end,
            encoding: body.encoding,
            what,
        };
        self.one(Phase::Extracting, a)
    }

    fn bytes(text: Option<String>, b64: Option<String>) -> Option<Vec<u8>> {
        match (text, b64) {
            (Some(t), None) => Some(t.into_bytes()),
            (None, Some(b)) => base64::engine::general_purpose::STANDARD.decode(b).ok(),
            _ => None,
        }
    }

    fn walked(&mut self, bytes: Vec<u8>) -> Go {
        let Some(Effect::Ask(Ask::Read { length, offset, .. })) = self.asked.first().cloned()
        else {
            return self.reject(codes::NOT_STORED, NOT_STORED);
        };
        if bytes.len() as u64 != length || offset != self.walk.offset {
            return self.reject(codes::NOT_STORED, NOT_STORED);
        }
        let eof = offset + length == self.size();
        self.walk.update(&bytes, eof);
        self.walk_next()
    }

    fn texted(&mut self, bytes: Vec<u8>) -> Go {
        let Some(body) = self.walk.bodies.get(self.body).cloned() else {
            return self.reject(codes::NOT_STORED, NOT_STORED);
        };
        let length = body.end - body.start;
        if bytes.len() as u64 != length.min(TEXT_BYTES) {
            return self.reject(codes::NOT_STORED, NOT_STORED);
        }
        let mut decoder = Decode::default();
        let decoded = decoder.update(body.encoding, &bytes, length <= TEXT_BYTES);
        self.invalid_encoding |= decoder.malformed;
        let (text, cut) = text_preview(&decoded);
        self.text_truncated |= length > TEXT_BYTES || cut;
        self.text = Some(text);
        self.body += 1;
        self.walk_next()
    }

    fn extracted(&mut self, content: ContentRef, held: bool, malformed: bool) -> Go {
        let Some(body) = self.walk.bodies.get(self.body).cloned() else {
            return self.reject(codes::NOT_STORED, NOT_STORED);
        };
        self.invalid_encoding |= malformed;
        if held || self.held.is_some() {
            self.held_parts.push(content.sha256.clone());
        }
        if body.role == Role::Html {
            self.html = Some(content);
        } else {
            self.attachments.push(body.attachment(content));
        }
        self.body += 1;
        self.walk_next()
    }

    /// The message put together from the walk, as `email`'s parser would give it.
    fn parsed(&self, raw: &ContentRef) -> Result<Parsed, Problems> {
        if self.walk.root_headers.is_empty() {
            let resource = self.walk.warnings.iter().any(|w| w == "resource_limit");
            let why = if resource {
                "resource_limit"
            } else {
                "no header section"
            };
            return Err(Problems::one(
                Problem::error(
                    pigeon_email::codes::NOT_MIME,
                    format!("not a MIME message: {why}"),
                )
                .with("why", why),
            ));
        }
        pigeon_email::parse(&self.walk.root_headers, self.arrival.source()).map(|mut p| {
            p.message.raw = raw.clone();
            p.message.text.clone_from(&self.text);
            p.message.html.clone_from(&self.html);
            p.message.attachments.clone_from(&self.attachments);
            p.message.taxonomy.signals.has_attachments = !self.attachments.is_empty();
            p.blobs.clear();
            for w in &self.walk.warnings {
                if let Some(class) = stable_warning(w)
                    && !p.warnings.contains(&class)
                {
                    p.warnings.push(class);
                }
            }
            if self.invalid_encoding && !p.warnings.contains(&"invalid_transfer_encoding") {
                p.warnings.push("invalid_transfer_encoding");
            }
            if self.text_truncated {
                p.warnings.push("text_preview_truncated");
            }
            p
        })
    }

    fn write(&mut self) -> Go {
        let Some(raw) = self.raw.clone() else {
            return self.reject(codes::NOT_STORED, NOT_STORED);
        };
        let head = |c: &ContentRef| Head {
            size: c.size,
            sha256: Some(c.sha256.clone()),
            blake3: None,
        };
        let mut held = Held::new();
        if self.duplicate {
            held.insert(raw.sha256.clone(), head(&raw));
        }
        let parts: Vec<ContentRef> = self
            .html
            .iter()
            .cloned()
            .chain(self.attachments.iter().map(|a| a.content.clone()))
            .collect();
        for c in parts {
            if self.held_parts.contains(&c.sha256) {
                held.insert(c.sha256.clone(), head(&c));
            }
        }
        let parsed = self.parsed(&raw);
        let rederive = self.held.is_some();
        let (plan, blobs) = match plan_with(&self.arrival, &raw, &held, parsed, rederive) {
            Ok(p) => p,
            Err(_) => return self.reject(codes::NOT_STORED, NOT_STORED),
        };
        let objects: Vec<Object> = blobs
            .into_iter()
            .filter(|b| {
                plan.puts
                    .iter()
                    .any(|p| p.key == b.key && matches!(p.what, What::Text | What::Message))
            })
            .map(|b| Object {
                key: b.key,
                text: String::from_utf8_lossy(&b.bytes).into_owned(),
            })
            .collect();
        let lines = if rederive { Vec::new() } else { plan.lines };
        let record = plan.record.clone();
        self.ending = Some(Receipt {
            outcome: Ended::Stored,
            code: None,
            reason: None,
            item_id: Some(raw.sha256.clone()),
            duplicate: self.duplicate,
            parsed: record.parsed,
            forward: if rederive { None } else { self.forward.clone() },
            looped: self.looped,
            record: Some(record.clone()),
        });
        let a = Ask::Write {
            objects,
            lines,
            record: Box::new(record),
        };
        self.one(Phase::Writing, a)
    }

    fn failed(&mut self) -> Go {
        // A reparse keeps the message as it was; a receipt rejects it for now, so Email
        // Routing tries again.
        if self.phase == Phase::Cleaning {
            return self.finish();
        }
        self.reject(codes::NOT_STORED, NOT_STORED)
    }
}

impl Machine for Large {
    type Effect = Effect;
    type Outcome = Outcome;
    type Receipt = Receipt;
    const SNAPSHOT_SCHEMA: u32 = 1;
    const RESUMES: SchemaRange = SchemaRange::only(1);

    fn declaration() -> Declaration {
        crate::declaration()
    }

    fn step(&mut self, _env: &Env, outcome: Option<Outcome>) -> Go {
        let Some(outcome) = outcome else {
            if !self.asked.is_empty() {
                return Step::Do(self.asked.clone());
            }
            return match self.phase {
                Phase::Start => self.start(),
                Phase::Done => self.finish(),
                _ => Step::Wait,
            };
        };
        match (self.phase, outcome) {
            (Phase::Done, _) => self.finish(),
            (_, Outcome::Reply(Reply::Failed { .. })) => self.failed(),
            (Phase::Staging, Outcome::Answer(Answer::Staged { content, chunks })) => {
                self.staged(content, chunks)
            }
            (Phase::Staging, Outcome::Answer(Answer::TooLarge { chunks, .. })) => {
                self.chunks = chunks;
                self.reject(codes::TOO_LARGE, TOO_LARGE)
            }
            (Phase::Saving, Outcome::Reply(Reply::Done)) => self.head(),
            (Phase::Heading, Outcome::Answer(Answer::Head { head })) => self.headed(head),
            (Phase::Publishing, Outcome::Reply(Reply::Done)) => self.walk_next(),
            (Phase::Walking, Outcome::Answer(Answer::Bytes { text, base64 })) => {
                match Self::bytes(text, base64) {
                    Some(b) => self.walked(b),
                    None => self.failed(),
                }
            }
            (Phase::Text, Outcome::Answer(Answer::Bytes { text, base64 })) => {
                match Self::bytes(text, base64) {
                    Some(b) => self.texted(b),
                    None => self.failed(),
                }
            }
            (
                Phase::Extracting,
                Outcome::Answer(Answer::Extracted {
                    content,
                    held,
                    malformed,
                }),
            ) => self.extracted(content, held, malformed),
            (Phase::Writing, Outcome::Reply(Reply::Done)) => {
                let receipt = self.ending.clone();
                match receipt {
                    Some(r) => self.end(r),
                    None => self.failed(),
                }
            }
            (Phase::Cleaning, Outcome::Reply(Reply::Done)) => self.finish(),
            // An answer the step did not ask for: ask again.
            _ => match self.asked.is_empty() {
                true => Step::Wait,
                false => Step::Do(self.asked.clone()),
            },
        }
    }

    fn save(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    fn load(state: Value) -> Result<Self, Problems> {
        serde_json::from_value(state)
            .map_err(|e| state_problem(&format!("the state does not read: {e}")))
    }
}

/// How long a large message's snapshot may idle: one day (Email Routing has long given up).
pub const MAX_IDLE_MS: u64 = 24 * 3_600_000;
