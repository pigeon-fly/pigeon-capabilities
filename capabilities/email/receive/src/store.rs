//! Storing a received message as content: its raw bytes once by SHA-256, its HTML and files
//! as blobs, its text and parsed message as derived objects, a manifest line for the message
//! and one for each file, and the record the space's index keeps. Pure: it answers what to
//! write; the host writes it. Ported from the Data Worker's `mail.rs` (`store_message`,
//! `prepare_message`, `fingerprint`, `auth_of`, `forward_error`, the delivery row), with its
//! D1 rows becoming `content.manifest` lines and one [`Record`].

use std::collections::BTreeMap;

use pigeon_content::{Decision, Head, Kind, Lookup, Metrics, Reason, Verdict, decide, normalise};
use pigeon_content_manifest::{ManifestLine, Member, Origin, line_id};
use pigeon_email::{ContentRef, Message, Parsed, Source, bucket, message_id_key, sha256_hex};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::decide::NOT_STORED;

/// The provider a received message's lines name (`mail:email_routing:<mailbox>`).
pub const PROVIDER: &str = "email_routing";
/// The authserv-id whose `Authentication-Results` are trusted: Email Routing's own.
pub const TRUSTED_AUTHSERV: &str = "mx.cloudflare.net";
/// The longest reason [`forward_error`] keeps, in characters.
pub const FORWARD_ERROR_MAX: usize = 160;

/// Where and when a message arrived, as the decision found it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arrival {
    /// The receiving domain.
    pub domain: String,
    pub mailbox: String,
    /// The envelope recipient, normalised.
    pub to: String,
    /// The envelope sender, as given.
    #[serde(default)]
    pub from: String,
    /// When it arrived.
    pub at_ms: i64,
}

impl Arrival {
    /// The source the parser records.
    pub fn source(&self) -> Source {
        Source::EmailRouting {
            envelope_from: self.from.clone(),
            envelope_to: self.to.clone(),
        }
    }
}

/// The SPF, DKIM and DMARC results Email Routing wrote.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Auth {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spf: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dkim: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmarc: Option<String>,
}

/// What an object written is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    /// The message as received.
    Raw,
    /// The first HTML body, decoded.
    Html,
    /// A file the message carries, decoded.
    Attachment,
    /// The plain text, derived.
    Text,
    /// The parsed message (`email`'s `Message` as JSON), derived.
    Message,
}

impl What {
    /// The content type an object of this kind is stored with.
    pub fn content_type(self) -> &'static str {
        match self {
            What::Raw => "message/rfc822",
            What::Html => "text/html; charset=utf-8",
            What::Attachment => "application/octet-stream",
            What::Text => "text/plain; charset=utf-8",
            What::Message => "application/json",
        }
    }
}

/// One object to write.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Put {
    pub key: String,
    pub sha256: String,
    pub size: u64,
    pub what: What,
    /// Written only if nothing is at the key (blobs); a derived message is replaced by a
    /// reparse.
    pub create_only: bool,
}

/// The record of a stored message the space's index keeps (the platform's `items`,
/// `emails` and `sightings` rows, in one).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The raw bytes' SHA-256: the message's id.
    pub item_id: String,
    pub size: u64,
    pub mailbox: String,
    /// The envelope recipient (the sighting's locator).
    pub to: String,
    pub at_ms: i64,
    /// Parsed: the parsed message is at `message_key`. Not parsed: the bytes are kept and a
    /// reparse can try again.
    pub parsed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_failure: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// The tier-2 dedupe hint ([`fingerprint`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<Auth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_key: Option<String>,
    #[serde(default)]
    pub attachments: u32,
}

/// What storing one message writes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub raw: ContentRef,
    /// The raw bytes' decision: `upload`, or `duplicate` when the space holds them already.
    pub decision: Decision,
    /// The space already held the message (a duplicate delivery).
    pub duplicate: bool,
    /// In order; only what is not held.
    pub puts: Vec<Put>,
    pub lines: Vec<ManifestLine>,
    pub record: Record,
}

/// The bytes of a [`Put`] that is not the raw message (the host holds that).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blob {
    pub key: String,
    pub bytes: Vec<u8>,
}

/// The object metadata key holding an object's SHA-256 (as `content`'s `Head` reads it).
pub const SHA256_META: &str = "sha256";

/// The key of a message's record (the index row).
pub fn record_key(item_id: &str) -> String {
    format!("index/records/{item_id}.json")
}

/// The key of one manifest line.
pub fn line_key(line_id: &str) -> String {
    format!("index/lines/{line_id}.json")
}

/// The key of a delivery record.
pub fn delivery_key(item_id: &str, at_ms: i64) -> String {
    format!("index/deliveries/{item_id}/{at_ms}.json")
}

/// The key of a message's plain text.
pub fn text_key(item_id: &str) -> String {
    format!("derived/{item_id}/text.txt")
}

/// The key of a message's parsed form.
pub fn message_key(item_id: &str) -> String {
    format!("derived/{item_id}/message.json")
}

/// The kind of an item of media type `t` (the platform's `kind_of`).
pub fn kind_of(t: &str) -> Kind {
    let t = t.to_ascii_lowercase();
    match t.split('/').next().unwrap_or("") {
        "image" => Kind::Image,
        "video" => Kind::Video,
        "audio" => Kind::Audio,
        _ if t == "message/rfc822" => Kind::Email,
        _ if t.contains("zip") || t.contains("tar") || t.contains("compressed") => Kind::Archive,
        "text" | "application" => Kind::Document,
        _ => Kind::Other,
    }
}

/// The message fingerprint (tier 2): SHA-256 of the normalised Message-ID, else of From,
/// Date, Subject and the text's hash.
pub fn fingerprint(m: &Message) -> String {
    let basis = match &m.message_id {
        Some(id) => format!("id:{}", id.trim().to_ascii_lowercase()),
        None => format!(
            "from:{}\ndate:{}\nsubject:{}\ntext:{}",
            m.from
                .iter()
                .map(|a| a.normalized.as_str())
                .collect::<Vec<_>>()
                .join(","),
            m.date.as_deref().unwrap_or(""),
            m.subject.as_deref().unwrap_or("").trim(),
            sha256_hex(m.text.as_deref().unwrap_or("").as_bytes()),
        ),
    };
    sha256_hex(basis.as_bytes())
}

/// The results of the first `Authentication-Results` value written by [`TRUSTED_AUTHSERV`];
/// values from other servers came with the message and are not trusted.
pub fn auth_results(values: &[String]) -> Option<Auth> {
    let trusted = values.iter().find(|v| {
        let v = v.trim_start();
        let id = v.split([';', ' ', '\t', '\r', '\n']).next().unwrap_or("");
        id.eq_ignore_ascii_case(TRUSTED_AUTHSERV)
    })?;
    let mut auth = Auth::default();
    for part in trusted.split(';').skip(1) {
        let Some((method, rest)) = part.trim().split_once('=') else {
            continue;
        };
        let result = rest
            .split(|c: char| c.is_whitespace() || c == '(')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let slot = match method.trim().to_ascii_lowercase().as_str() {
            "spf" => &mut auth.spf,
            "dkim" => &mut auth.dkim,
            "dmarc" => &mut auth.dmarc,
            _ => continue,
        };
        if slot.is_none() || result == "pass" {
            *slot = Some(result);
        }
    }
    Some(auth)
}

/// The trusted sender checks of `m`.
pub fn auth_of(m: &Message) -> Option<Auth> {
    let values: Vec<String> = m
        .headers
        .iter()
        .filter(|h| h.name.eq_ignore_ascii_case("authentication-results"))
        .map(|h| {
            h.decoded
                .clone()
                .unwrap_or_else(|| h.value.clone())
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    auth_results(&values)
}

/// The reason recorded for a forward Email Routing refused: its own message, on one line and
/// cut to [`FORWARD_ERROR_MAX`] characters, with any word holding an address (the destination
/// above all) replaced by `[address]`.
pub fn forward_error(message: &str, to: &str) -> String {
    const PREFIX: &str = "Email Routing refused the forward";
    let to = to.trim().to_ascii_lowercase();
    let words: Vec<String> = message
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .map(|w| {
            if w.contains('@') || (!to.is_empty() && w.to_ascii_lowercase().contains(&to)) {
                "[address]".to_string()
            } else {
                w.to_string()
            }
        })
        .collect();
    let reason = words.join(" ");
    let reason = reason.trim_start_matches("Error:").trim();
    let full = if reason.is_empty() {
        PREFIX.to_string()
    } else {
        format!("{PREFIX}: {reason}")
    };
    match full.char_indices().nth(FORWARD_ERROR_MAX) {
        Some((cut, _)) => format!("{}…", &full[..cut]),
        None => full,
    }
}

/// What happened to a stored message once it was stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Nothing to forward.
    Stored,
    Forwarded,
    ForwardFailed,
    /// It came back through this space's own forward.
    Loop,
}

/// The record of a delivery (the platform's `email_deliveries` row).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub item_id: String,
    pub to: String,
    pub at_ms: i64,
    pub mailbox: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_to: Option<String>,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The one log line of a message: its id, size, mailbox and outcome, never its content or
/// addresses.
pub fn log_line(id: &str, size: u64, mailbox: &str, outcome: &str) -> String {
    format!("email {id} size={size} mailbox={mailbox} outcome={outcome}")
}

/// What the space holds at a key, by the SHA-256 the key names (from `HEAD`s).
pub type Held = BTreeMap<String, Head>;

fn lookup(held: &Held, sha256: &str) -> Lookup {
    held.get(sha256)
        .map_or(Lookup::Absent, |h| Lookup::Present(h.clone()))
}

fn metrics(c: &ContentRef, mime: &str) -> Metrics {
    Metrics {
        size: c.size,
        sha256: c.sha256.clone(),
        blake3: None,
        mime: mime.to_owned(),
        kind: kind_of(mime),
    }
}

fn not_stored(why: &str) -> Problems {
    Problems::one(Problem::error(codes::NOT_STORED, NOT_STORED).with("why", why))
}

/// The origin of a received message's lines: the receiving domain as the account, the
/// mailbox as the bucket, the recipient and the raw SHA-256 as the key, so the same bytes
/// delivered twice to one address are one sighting.
pub fn origin(a: &Arrival, raw: &ContentRef) -> Origin {
    Origin {
        account: a.domain.clone(),
        bucket: bucket(PROVIDER, &a.mailbox),
        key: format!("{}/{}", a.to, raw.sha256),
        etag: None,
        listed_size: raw.size,
        modified: None,
        mail: None,
    }
}

/// What one line is about: the bytes, their type and name, and where they sit.
struct Item<'a> {
    member: Option<Member>,
    c: &'a ContentRef,
    mime: &'a str,
    norm_name: String,
}

fn line(
    origin: &Origin,
    item: Item<'_>,
    decision: Decision,
    error: Option<String>,
    at_ms: i64,
) -> ManifestLine {
    let Item {
        member,
        c,
        mime,
        norm_name,
    } = item;
    let chain = member.as_ref().map(|m| m.chain.clone()).unwrap_or_default();
    ManifestLine {
        id: line_id(origin, &chain),
        origin: origin.clone(),
        member,
        sha256: c.sha256.clone(),
        blake3: String::new(),
        size: c.size,
        mime: mime.to_owned(),
        kind: kind_of(mime),
        norm_name,
        simhash: None,
        verdict: decision.verdict,
        reason: decision.reason,
        flags: Vec::new(),
        hints: Vec::new(),
        r2_key: decision.verdict.held().then(|| ContentRef::key(c)),
        error,
        at_ms,
        not_opened: None,
        transform: Vec::new(),
        extracted: None,
    }
}

/// Stores a message read whole: hashes and parses `raw`, then [`plan`]s.
pub fn store(a: &Arrival, raw: &[u8], held: &Held) -> Result<(Plan, Vec<Blob>), Problems> {
    let content = ContentRef::of(raw);
    let parsed = pigeon_email::parse(raw, a.source());
    plan(a, &content, held, parsed)
}

/// The writes for a message whose raw bytes are `raw` and whose parse is `parsed` (whole, or
/// put together by the large path). `held` answers what the space already holds. A parse that
/// failed never rejects the mail: the bytes are kept for a reparse.
pub fn plan(
    a: &Arrival,
    raw: &ContentRef,
    held: &Held,
    parsed: Result<Parsed, Problems>,
) -> Result<(Plan, Vec<Blob>), Problems> {
    plan_with(a, raw, held, parsed, false)
}

/// [`plan`], writing the derived text and parsed message even when the raw bytes are held
/// (`rederive`: a reparse).
pub fn plan_with(
    a: &Arrival,
    raw: &ContentRef,
    held: &Held,
    parsed: Result<Parsed, Problems>,
    rederive: bool,
) -> Result<(Plan, Vec<Blob>), Problems> {
    let decision = decide(
        &metrics(raw, "message/rfc822"),
        &lookup(held, &raw.sha256),
        false,
    );
    if decision.verdict == Verdict::Conflict {
        return Err(not_stored(
            "the space holds other bytes at the message's key",
        ));
    }
    let duplicate = decision.verdict == Verdict::Duplicate;
    let origin = origin(a, raw);
    let id = raw.sha256.clone();
    let mut puts = Vec::new();
    let mut blobs = Vec::new();
    if !duplicate {
        puts.push(Put {
            key: raw.key(),
            sha256: raw.sha256.clone(),
            size: raw.size,
            what: What::Raw,
            create_only: true,
        });
    }
    let mut record = Record {
        item_id: id.clone(),
        size: raw.size,
        mailbox: a.mailbox.clone(),
        to: a.to.clone(),
        at_ms: a.at_ms,
        parsed: false,
        parse_failure: None,
        warnings: Vec::new(),
        fingerprint: None,
        message_id_key: None,
        auth: None,
        message_key: None,
        text_key: None,
        attachments: 0,
    };
    let mut lines = Vec::new();
    match parsed {
        Err(problems) => {
            let code = problems.iter().next().map_or_else(
                || "email.not_mime".to_owned(),
                |p| p.code.as_str().to_owned(),
            );
            record.parse_failure = Some(code.clone());
            lines.push(line(
                &origin,
                Item {
                    member: None,
                    c: raw,
                    mime: "message/rfc822",
                    norm_name: String::new(),
                },
                decision,
                Some(code),
                a.at_ms,
            ));
        }
        Ok(p) => {
            let m = &p.message;
            record.parsed = true;
            record.warnings = p.warnings.iter().map(|w| (*w).to_owned()).collect();
            record.fingerprint = Some(fingerprint(m));
            record.message_id_key = m.message_id.as_deref().and_then(message_id_key);
            record.auth = auth_of(m);
            record.attachments = u32::try_from(m.attachments.len()).unwrap_or(u32::MAX);
            lines.push(line(
                &origin,
                Item {
                    member: None,
                    c: raw,
                    mime: "message/rfc822",
                    norm_name: String::new(),
                },
                decision,
                None,
                a.at_ms,
            ));
            let bytes_of: BTreeMap<&str, &Vec<u8>> = p
                .blobs
                .iter()
                .map(|(c, b)| (c.sha256.as_str(), b))
                .collect();
            let mut seen: Vec<String> = Vec::new();
            let mut blob = |c: &ContentRef, mime: &str, what: What, puts: &mut Vec<Put>| {
                let d = if seen.contains(&c.sha256) {
                    Decision {
                        verdict: Verdict::Duplicate,
                        reason: Reason::SeenInRun,
                    }
                } else {
                    decide(&metrics(c, mime), &lookup(held, &c.sha256), false)
                };
                seen.push(c.sha256.clone());
                if d.verdict == Verdict::Upload {
                    puts.push(Put {
                        key: c.key(),
                        sha256: c.sha256.clone(),
                        size: c.size,
                        what,
                        create_only: true,
                    });
                    if let Some(b) = bytes_of.get(c.sha256.as_str()) {
                        blobs.push(Blob {
                            key: c.key(),
                            bytes: (*b).clone(),
                        });
                    }
                }
                d
            };
            if let Some(h) = &m.html {
                let d = blob(h, "text/html", What::Html, &mut puts);
                if d.verdict == Verdict::Conflict {
                    return Err(not_stored("the space holds other bytes at a part's key"));
                }
            }
            for (index, att) in m.attachments.iter().enumerate() {
                let d = blob(&att.content, &att.content_type, What::Attachment, &mut puts);
                if d.verdict == Verdict::Conflict {
                    return Err(not_stored("the space holds other bytes at a file's key"));
                }
                let raw_name = att.filename.clone().unwrap_or_default();
                let (norm_name, path) = if raw_name.is_empty() {
                    (String::new(), format!("part-{}", att.part))
                } else {
                    normalise(&raw_name)
                };
                let member = Member {
                    parent_sha256: id.clone(),
                    path,
                    raw_name,
                    index: index as u64,
                    depth: 1,
                    chain: vec![index as u64],
                };
                lines.push(line(
                    &origin,
                    Item {
                        member: Some(member),
                        c: &att.content,
                        mime: &att.content_type,
                        norm_name,
                    },
                    d,
                    None,
                    a.at_ms,
                ));
            }
            if rederive || !duplicate {
                if let Some(t) = &m.text {
                    let key = text_key(&id);
                    puts.push(Put {
                        key: key.clone(),
                        sha256: sha256_hex(t.as_bytes()),
                        size: t.len() as u64,
                        what: What::Text,
                        create_only: false,
                    });
                    blobs.push(Blob {
                        key,
                        bytes: t.as_bytes().to_vec(),
                    });
                }
                let json = m
                    .to_json()
                    .map_err(|_| not_stored("the message does not encode"))?;
                let key = message_key(&id);
                puts.push(Put {
                    key: key.clone(),
                    sha256: sha256_hex(json.as_bytes()),
                    size: json.len() as u64,
                    what: What::Message,
                    create_only: false,
                });
                blobs.push(Blob {
                    key,
                    bytes: json.into_bytes(),
                });
            }
            record.text_key = m.text.as_ref().map(|_| text_key(&id));
            record.message_key = Some(message_key(&id));
        }
    }
    Ok((
        Plan {
            raw: raw.clone(),
            decision,
            duplicate,
            puts,
            lines,
            record,
        },
        blobs,
    ))
}

/// The delivery record once the host has forwarded (or not): `error` is Email Routing's
/// refusal, cleaned by [`forward_error`].
pub fn delivery(
    record: &Record,
    forward_to: Option<&str>,
    looped: bool,
    refused: Option<&str>,
) -> Delivery {
    let (outcome, error) = match (looped, forward_to, refused) {
        (true, _, _) => (Outcome::Loop, None),
        (false, Some(to), Some(msg)) => (Outcome::ForwardFailed, Some(forward_error(msg, to))),
        (false, Some(_), None) => (Outcome::Forwarded, None),
        (false, None, _) => (Outcome::Stored, None),
    };
    Delivery {
        item_id: record.item_id.clone(),
        to: record.to.clone(),
        at_ms: record.at_ms,
        mailbox: record.mailbox.clone(),
        forward_to: forward_to.map(str::to_owned),
        outcome,
        error,
    }
}
