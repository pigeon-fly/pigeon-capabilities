//! Storing the mail the lender hands over: `email.receive` decides (`handover`) and plans,
//! this module does the I/O against the mail bucket ([`Bucket`]) and the message's bytes
//! ([`Source`]).
//!
//! - [`receive`]: a message Email Routing hands over (a lender's own zone): the envelope
//!   decided (`decide`) and the bytes streamed.
//! - [`handover`]: the message as the lender POSTed it to `/_pigeon/mail` (raw, its envelope
//!   in the signed headers), decided by `email.receive::handover` (only `mail@` and
//!   `mail+tag@` the lent name, in the `mail` mailbox); a rejection is answered at once. A
//!   message up to 8 MiB is stored by [`pigeon_email_receive::store::plan`]; a larger one is
//!   driven through the [`Large`] machine (staged in 1 MiB chunks, published by its SHA-256 in
//!   16 MiB parts, parsed by range reads), exactly as a message from Email Routing.
//! - The crate's keys hold the bytes (`blobs/sha256/…`) and the derived objects
//!   (`derived/<id>/…`). It names no keys for the manifest lines, the record or the delivery:
//!   this host keeps them at [`line_key`], [`record_key`] and [`delivery_key`], as every space's.
//! - [`delivered`]: the delivery record, once the runtime has forwarded (or not); a borrower
//!   forwards nothing (the lender forwards copies).

use std::collections::BTreeMap;

use pigeon_content::Head;
use pigeon_email::ContentRef;
use pigeon_email_receive::decide::NOT_STORED;
use pigeon_email_receive::large::{Answer, Ask, Effect, Outcome, PartRange};
use pigeon_email_receive::store::{Arrival, Held as HeldContent, Record, What};

use pigeon_email_receive::{
    Context, Decision, Envelope, Forward, Handover, Large, Path, Settings, decide,
};
use pigeon_kit::machine::{Common, Reply};
use pigeon_kit::{Env, Machine, Problem, Problems, Step};
/// Mail for a lent name, and a lease's copy of it (`spaces.names::lend`).
pub use pigeon_spaces_names::lend::{copy_to, lent_recipient};
use serde::Serialize;
use sha2::{Digest, Sha256};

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

/// The mail bucket, as this module needs it. Errors are short texts, never message content.
#[allow(async_fn_in_trait)]
pub trait Bucket {
    /// The object's size and its stored SHA-256, if anything is at `key`.
    async fn head(&self, key: &str) -> Result<Option<Head>, String>;
    /// Writes `bytes` at `key`, recording `sha256` in its metadata.
    async fn put(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        sha256: &str,
    ) -> Result<(), String>;
    /// `length` bytes of `key` from `offset`.
    async fn read(&self, key: &str, offset: u64, length: u64) -> Result<Vec<u8>, String>;
    async fn delete(&self, key: &str) -> Result<(), String>;
    /// Starts a multipart upload; answers its id.
    async fn start_multipart(
        &self,
        key: &str,
        content_type: &str,
        sha256: &str,
    ) -> Result<String, String>;
    /// Uploads part `number` (from 1); answers its etag.
    async fn upload_part(
        &self,
        key: &str,
        upload: &str,
        number: u16,
        bytes: Vec<u8>,
    ) -> Result<String, String>;
    async fn complete_multipart(
        &self,
        key: &str,
        upload: &str,
        parts: Vec<(u16, String)>,
    ) -> Result<(), String>;
}

/// The message's bytes as Email Routing streams them.
#[allow(async_fn_in_trait)]
pub trait Source {
    /// The next chunk, or `None` at the end.
    async fn next(&mut self) -> Result<Option<Vec<u8>>, String>;
}

/// One message as the lender handed it over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrived {
    /// The SMTP envelope sender (`X-Pigeon-Mail-From`).
    pub from: String,
    /// The SMTP envelope recipient (`X-Pigeon-Mail-To`).
    pub to: String,
    /// The lent name: the receiving domain.
    pub domain: String,
    pub at_ms: i64,
}

/// What became of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Done {
    /// Refused, with a reason safe to send back.
    Rejected { code: String, reason: String },
    /// Stored; forward it now when `forward` says so.
    Stored {
        item_id: String,
        duplicate: bool,
        forward: Option<Forward>,
        looped: bool,
        record: Box<Record>,
    },
}

impl Done {
    fn not_stored() -> Done {
        Done::Rejected {
            code: pigeon_email_receive::codes::NOT_STORED.as_str().to_owned(),
            reason: NOT_STORED.to_owned(),
        }
    }
}

/// The space's mail settings from its (filled) options; none when mail is off or the options
/// do not hold (then every message is refused as not set up).
pub fn settings(options: Option<&serde_json::Map<String, serde_json::Value>>) -> Option<Settings> {
    let o = options?;
    Settings::from_options(&serde_json::Value::Object(o.clone())).ok()
}

fn content_type(what: What) -> &'static str {
    match what {
        What::Raw => "message/rfc822",
        What::Html => "text/html; charset=utf-8",
        What::Attachment => "application/octet-stream",
        What::Text => "text/plain; charset=utf-8",
        What::Message => "application/json",
    }
}

fn json<T: Serialize>(v: &T) -> Result<Vec<u8>, String> {
    serde_json::to_vec(v).map_err(|e| format!("encode: {e}"))
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

async fn put_json<B: Bucket, T: Serialize>(b: &B, key: &str, v: &T) -> Result<(), String> {
    let bytes = json(v)?;
    let sha = sha256_hex(&bytes);
    b.put(key, bytes, "application/json", &sha).await
}

/// The bytes of a message held whole, in chunks.
pub struct Held {
    raw: Vec<u8>,
    at: usize,
}

impl Held {
    pub fn new(raw: Vec<u8>) -> Held {
        Held { raw, at: 0 }
    }
}

impl Source for Held {
    async fn next(&mut self) -> Result<Option<Vec<u8>>, String> {
        const CHUNK: usize = 1024 * 1024;
        if self.at >= self.raw.len() {
            return Ok(None);
        }
        let end = (self.at + CHUNK).min(self.raw.len());
        let chunk = self.raw[self.at..end].to_vec();
        self.at = end;
        Ok(Some(chunk))
    }
}

/// One message as Email Routing hands it over.
#[derive(Clone, Debug)]
pub struct Incoming {
    pub from: String,
    pub to: String,
    pub size: u64,
    pub loop_marks: Vec<String>,
    pub at_ms: i64,
}

/// Receives one message from Email Routing: decided, then stored (or refused).
pub async fn receive<B: Bucket, S: Source>(
    bucket: &B,
    settings: Option<&Settings>,
    cx: &Context,
    a: &Incoming,
    source: &mut S,
) -> Done {
    let envelope = Envelope {
        from: a.from.clone(),
        to: a.to.clone(),
        size: a.size,
        loop_marks: a.loop_marks.clone(),
    };
    match decide(settings, cx, &envelope) {
        Decision::Reject { code, reason } => Done::Rejected { code, reason },
        Decision::Accept {
            domain,
            mailbox,
            to,
            path,
            forward,
            looped,
            ..
        } => {
            let arrival = Arrival {
                domain,
                mailbox,
                to,
                from: a.from.clone(),
                at_ms: a.at_ms,
            };
            let stored = match path {
                Path::Buffered => buffered(bucket, &arrival, source).await,
                Path::Large => {
                    large(
                        bucket,
                        cx,
                        &arrival,
                        a.size,
                        forward.clone(),
                        looped,
                        source,
                    )
                    .await
                }
            };
            match stored {
                Ok((record, duplicate)) => Done::Stored {
                    item_id: record.item_id.clone(),
                    duplicate,
                    forward,
                    looped,
                    record: Box::new(record),
                },
                Err(_) => Done::not_stored(),
            }
        }
    }
}

/// Receives one message the lender handed over: decided, then stored (or refused).
pub async fn handover<B: Bucket>(
    bucket: &B,
    settings: Option<&Settings>,
    cx: &Context,
    a: &Arrived,
    raw: Vec<u8>,
) -> Done {
    let h = Handover {
        from: a.from.clone(),
        to: a.to.clone(),
        domain: a.domain.clone(),
    };
    let size = raw.len() as u64;
    match pigeon_email_receive::handover(settings, cx, &h, &raw) {
        Decision::Reject { code, reason } => Done::Rejected { code, reason },
        Decision::Accept {
            domain,
            mailbox,
            to,
            path,
            forward,
            looped,
            ..
        } => {
            let arrival = Arrival {
                domain,
                mailbox,
                to,
                from: a.from.clone(),
                at_ms: a.at_ms,
            };
            let mut source = Held::new(raw);
            let stored = match path {
                Path::Buffered => buffered(bucket, &arrival, &mut source).await,
                Path::Large => {
                    large(
                        bucket,
                        cx,
                        &arrival,
                        size,
                        forward.clone(),
                        looped,
                        &mut source,
                    )
                    .await
                }
            };
            match stored {
                Ok((record, duplicate)) => Done::Stored {
                    item_id: record.item_id.clone(),
                    duplicate,
                    forward,
                    looped,
                    record: Box::new(record),
                },
                Err(_) => Done::not_stored(),
            }
        }
    }
}

/// The settings the own lease's mail is received with (plan.md L4): its zone's, as the
/// apex's mail is (`Settings::for_domain`); the settings' own when they name no row for the
/// zone. Its forward is the apex's forward.
pub fn own_lease_settings(settings: Option<&Settings>, domain: &str) -> Option<Settings> {
    let s = settings?;
    let domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    let zone = domain.split_once('.').map_or(domain.as_str(), |(_, z)| z);
    Some(s.for_domain(zone, Some(zone)).unwrap_or_else(|| Settings {
        domains: Default::default(),
        ..s.clone()
    }))
}

/// Receives one message for the space's own lease (`mail@<id>.<zone>` and `mail+tag@`,
/// `MailForwarding::Own`): kept in the space's own store, in the `mail` mailbox, as a
/// lender's handover is, and forwarded with the apex's forward ([`own_lease_settings`]), its
/// loop header naming the space. Anything else at the name is refused as unknown.
pub async fn own_lease<B: Bucket>(
    bucket: &B,
    settings: Option<&Settings>,
    cx: &Context,
    a: &Arrived,
    raw: Vec<u8>,
) -> Done {
    let own = own_lease_settings(settings, &a.domain);
    handover(bucket, own.as_ref(), cx, a, raw).await
}

async fn read_all<S: Source>(source: &mut S, max: u64) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(chunk) = source.next().await? {
        out.extend_from_slice(&chunk);
        if out.len() as u64 > max {
            return Err("larger than stated".into());
        }
    }
    Ok(out)
}

async fn held<B: Bucket>(bucket: &B, refs: &[&ContentRef]) -> Result<HeldContent, String> {
    let mut held = HeldContent::new();
    for c in refs {
        if let Some(h) = bucket.head(&c.key()).await? {
            held.insert(c.sha256.clone(), h);
        }
    }
    Ok(held)
}

/// A message read whole: parsed, what the space holds asked, then the crate's plan written.
async fn buffered<B: Bucket, S: Source>(
    bucket: &B,
    arrival: &Arrival,
    source: &mut S,
) -> Result<(Record, bool), String> {
    let raw = read_all(source, pigeon_email_receive::BUFFERED_MAX).await?;
    let content = ContentRef::of(&raw);
    let parsed = pigeon_email::parse(&raw, arrival.source());
    let mut refs: Vec<&ContentRef> = vec![&content];
    if let Ok(p) = &parsed {
        refs.extend(p.message.html.iter());
        refs.extend(p.message.attachments.iter().map(|a| &a.content));
    }
    let held = held(bucket, &refs).await?;
    let (plan, blobs) = pigeon_email_receive::store::plan(arrival, &content, &held, parsed)
        .map_err(|p| p.to_string())?;
    let mut blobs: BTreeMap<String, Vec<u8>> =
        blobs.into_iter().map(|b| (b.key, b.bytes)).collect();
    let mut raw = Some(raw);
    for put in &plan.puts {
        let bytes = match put.what {
            What::Raw => raw.take().ok_or("the raw bytes twice")?,
            _ => blobs.remove(&put.key).ok_or("a put without its bytes")?,
        };
        bucket
            .put(&put.key, bytes, content_type(put.what), &put.sha256)
            .await?;
    }
    for line in &plan.lines {
        put_json(bucket, &line_key(&line.id), line).await?;
    }
    put_json(bucket, &record_key(&plan.record.item_id), &plan.record).await?;
    Ok((plan.record, plan.duplicate))
}

fn failed(why: String) -> Outcome {
    Outcome::Reply(Reply::Failed {
        problems: Problems::one(Problem::error(pigeon_email_receive::codes::NOT_STORED, why)),
    })
}

fn done() -> Outcome {
    Outcome::Reply(Reply::Done)
}

/// A message too large to read whole, through the crate's machine.
#[allow(clippy::too_many_arguments)]
async fn large<B: Bucket, S: Source>(
    bucket: &B,
    cx: &Context,
    arrival: &Arrival,
    size: u64,
    forward: Option<Forward>,
    looped: bool,
    source: &mut S,
) -> Result<(Record, bool), String> {
    let start = serde_json::json!({
        "space": cx.space, "arrival": arrival, "size": size,
        "forward": forward, "looped": looped,
    });
    let mut machine = Large::load(start).map_err(|p| p.to_string())?;
    let env = Env {
        now_ms: arrival.at_ms,
        entropy: [0; 32],
    };
    let mut outcome: Option<Outcome> = None;
    // Each step asks for one effect; a bound keeps a confused machine from spinning.
    for _ in 0..100_000 {
        match machine.step(&env, outcome.take()) {
            Step::Do(effects) => {
                let Some(effect) = effects.into_iter().next() else {
                    return Err("a step asked for nothing".into());
                };
                outcome = Some(match effect {
                    Effect::Common(Common::Checkpoint | Common::Progress(_)) => done(),
                    Effect::Common(_) => failed("an effect this host does not run".into()),
                    Effect::Ask(ask) => match run(bucket, source, ask).await {
                        Ok(o) => o,
                        Err(e) => failed(e),
                    },
                });
            }
            Step::Wait => return Err("the machine waits on nothing".into()),
            Step::Done(receipt) => {
                return match receipt.record {
                    Some(record) => Ok((record, receipt.duplicate)),
                    None => Err(receipt.reason.unwrap_or_default()),
                };
            }
        }
    }
    Err("the machine did not end".into())
}

fn chunk_key(prefix: &str, index: u64) -> String {
    format!("{prefix}{index:08}")
}

/// Reads `length` bytes of the staged message from `offset`, across its chunks.
async fn read_staged<B: Bucket>(
    bucket: &B,
    prefix: &str,
    chunk_bytes: u64,
    offset: u64,
    length: u64,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(length as usize);
    let mut at = offset;
    let end = offset + length;
    while at < end {
        let index = at / chunk_bytes;
        let within = at % chunk_bytes;
        let take = (chunk_bytes - within).min(end - at);
        out.extend(bucket.read(&chunk_key(prefix, index), within, take).await?);
        at += take;
    }
    Ok(out)
}

/// Runs one of the machine's asks.
async fn run<B: Bucket, S: Source>(
    bucket: &B,
    source: &mut S,
    ask: Ask,
) -> Result<Outcome, String> {
    Ok(match ask {
        Ask::Stage {
            prefix,
            chunk_bytes,
            max_bytes,
        } => {
            let mut hasher = Sha256::new();
            let mut size: u64 = 0;
            let mut chunks: u64 = 0;
            let mut pending: Vec<u8> = Vec::new();
            loop {
                let next = source.next().await?;
                let end = next.is_none();
                if let Some(c) = next {
                    size += c.len() as u64;
                    if size > max_bytes {
                        return Ok(Outcome::Answer(Answer::TooLarge { size, chunks }));
                    }
                    hasher.update(&c);
                    pending.extend_from_slice(&c);
                }
                while pending.len() as u64 >= chunk_bytes || (end && !pending.is_empty()) {
                    let n = (chunk_bytes as usize).min(pending.len());
                    let rest = pending.split_off(n);
                    let sha = sha256_hex(&pending);
                    bucket
                        .put(
                            &chunk_key(&prefix, chunks),
                            std::mem::replace(&mut pending, rest),
                            "application/octet-stream",
                            &sha,
                        )
                        .await?;
                    chunks += 1;
                }
                if end {
                    break;
                }
            }
            let content = ContentRef {
                sha256: hex::encode(hasher.finalize()),
                size,
            };
            Outcome::Answer(Answer::Staged { content, chunks })
        }
        Ask::Head { key } => Outcome::Answer(Answer::Head {
            head: bucket.head(&key).await?,
        }),
        Ask::Publish {
            prefix,
            chunk_bytes,
            key,
            sha256,
            size,
            parts,
        } => {
            publish(bucket, &prefix, chunk_bytes, &key, &sha256, size, &parts).await?;
            done()
        }
        Ask::Read {
            key,
            offset,
            length,
        } => {
            let bytes = bucket.read(&key, offset, length).await?;
            Outcome::Answer(match std::str::from_utf8(&bytes) {
                Ok(t) if t.is_ascii() => Answer::Bytes {
                    text: Some(t.to_owned()),
                    base64: None,
                },
                _ => {
                    use base64::Engine;
                    Answer::Bytes {
                        text: None,
                        base64: Some(base64::engine::general_purpose::STANDARD.encode(&bytes)),
                    }
                }
            })
        }
        Ask::Extract {
            key,
            start,
            end,
            encoding,
            what,
        } => {
            let mut decoder = pigeon_email::stream::Decode::default();
            let mut decoded = Vec::new();
            let mut at = start;
            let step = pigeon_email_receive::large::CHUNK_BYTES;
            while at < end {
                let take = step.min(end - at);
                let bytes = bucket.read(&key, at, take).await?;
                at += take;
                decoded.extend(decoder.update(encoding, &bytes, at >= end));
            }
            if start >= end {
                decoded.extend(decoder.update(encoding, &[], true));
            }
            let content = ContentRef::of(&decoded);
            let there = bucket.head(&content.key()).await?;
            let held = there
                .as_ref()
                .is_some_and(|h| h.matches_bytes(content.size, &content.sha256, None));
            if there.is_some() && !held {
                return Err("other bytes at a part's key".into());
            }
            if !held {
                bucket
                    .put(&content.key(), decoded, content_type(what), &content.sha256)
                    .await?;
            }
            Outcome::Answer(Answer::Extracted {
                content,
                held,
                malformed: decoder.malformed,
            })
        }
        Ask::Write {
            objects,
            lines,
            record,
        } => {
            for o in objects {
                let bytes = o.text.into_bytes();
                let sha = sha256_hex(&bytes);
                let kind = if o.key.ends_with(".json") {
                    "application/json"
                } else {
                    "text/plain; charset=utf-8"
                };
                bucket.put(&o.key, bytes, kind, &sha).await?;
            }
            for line in &lines {
                put_json(bucket, &line_key(&line.id), line).await?;
            }
            put_json(bucket, &record_key(&record.item_id), &*record).await?;
            done()
        }
        Ask::Cleanup { prefix, chunks } => {
            for i in 0..chunks {
                bucket.delete(&chunk_key(&prefix, i)).await?;
            }
            done()
        }
    })
}

/// Publishes the staged message at `key`: one put when it fits one part, else a multipart
/// upload; each part is read from the chunks.
async fn publish<B: Bucket>(
    bucket: &B,
    prefix: &str,
    chunk_bytes: u64,
    key: &str,
    sha256: &str,
    size: u64,
    parts: &[PartRange],
) -> Result<(), String> {
    let kind = content_type(What::Raw);
    if parts.len() <= 1 {
        let bytes = read_staged(bucket, prefix, chunk_bytes, 0, size).await?;
        if sha256_hex(&bytes) != sha256 {
            return Err("the staged bytes changed".into());
        }
        return bucket.put(key, bytes, kind, sha256).await;
    }
    let upload = bucket.start_multipart(key, kind, sha256).await?;
    let mut done = Vec::new();
    for p in parts {
        let bytes = read_staged(bucket, prefix, chunk_bytes, p.offset, p.length).await?;
        let number = u16::try_from(p.number).map_err(|_| "too many parts")?;
        let etag = bucket.upload_part(key, &upload, number, bytes).await?;
        done.push((number, etag));
    }
    bucket.complete_multipart(key, &upload, done).await
}

/// Records the delivery: stored, and forwarded or not (`refused`: why a forward failed).
pub async fn delivered<B: Bucket>(
    bucket: &B,
    record: &Record,
    forward_to: Option<&str>,
    looped: bool,
    refused: Option<&str>,
) -> Result<(), String> {
    let d = pigeon_email_receive::store::delivery(record, forward_to, looped, refused);
    put_json(bucket, &delivery_key(&d.item_id, d.at_ms), &d).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// The mail bucket in memory.
    #[derive(Default)]
    struct Mem {
        objects: RefCell<BTreeMap<String, (Vec<u8>, String)>>,
        uploads: RefCell<BTreeMap<String, BTreeMap<u16, Vec<u8>>>>,
    }

    impl Bucket for Mem {
        async fn head(&self, key: &str) -> Result<Option<Head>, String> {
            Ok(self.objects.borrow().get(key).map(|(b, sha)| Head {
                size: b.len() as u64,
                sha256: Some(sha.clone()),
                blake3: None,
            }))
        }
        async fn put(
            &self,
            key: &str,
            bytes: Vec<u8>,
            _: &str,
            sha256: &str,
        ) -> Result<(), String> {
            self.objects
                .borrow_mut()
                .insert(key.into(), (bytes, sha256.into()));
            Ok(())
        }
        async fn read(&self, key: &str, offset: u64, length: u64) -> Result<Vec<u8>, String> {
            let o = self.objects.borrow();
            let (b, _) = o.get(key).ok_or("missing")?;
            let end = ((offset + length) as usize).min(b.len());
            Ok(b[offset as usize..end].to_vec())
        }
        async fn delete(&self, key: &str) -> Result<(), String> {
            self.objects.borrow_mut().remove(key);
            Ok(())
        }
        async fn start_multipart(&self, key: &str, _: &str, _: &str) -> Result<String, String> {
            self.uploads
                .borrow_mut()
                .insert(key.into(), BTreeMap::new());
            Ok(format!("upload-{key}"))
        }
        async fn upload_part(
            &self,
            key: &str,
            _: &str,
            n: u16,
            b: Vec<u8>,
        ) -> Result<String, String> {
            self.uploads
                .borrow_mut()
                .get_mut(key)
                .ok_or("no upload")?
                .insert(n, b);
            Ok(format!("etag-{n}"))
        }
        async fn complete_multipart(
            &self,
            key: &str,
            _: &str,
            parts: Vec<(u16, String)>,
        ) -> Result<(), String> {
            let up = self.uploads.borrow_mut().remove(key).ok_or("no upload")?;
            let mut all = Vec::new();
            for (n, _) in parts {
                all.extend(up.get(&n).ok_or("missing part")?);
            }
            let sha = sha256_hex(&all);
            self.objects.borrow_mut().insert(key.into(), (all, sha));
            Ok(())
        }
    }

    fn settings() -> Settings {
        super::settings(Some(
            serde_json::json!({"addresses": ["mail"]})
                .as_object()
                .expect("object"),
        ))
        .expect("settings hold")
    }

    const NAME: &str = "lent.example.test";

    fn cx() -> Context {
        Context {
            space: "borrower".into(),
            primary_zone: Some(NAME.into()),
            verified: None,
        }
    }

    fn message(body: &str) -> Vec<u8> {
        format!(
            "From: Person B <user@example-b.test>\r\nTo: mail@lent.example.test\r\nSubject: Hi\r\n\
             Message-ID: <0001@example-b.test>\r\nDate: Thu, 03 Dec 2026 10:00:00 +0000\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n"
        )
        .into_bytes()
    }

    fn arrived(to: &str) -> Arrived {
        Arrived {
            from: "user@example-b.test".into(),
            to: to.into(),
            domain: NAME.into(),
            at_ms: 1_796_464_800_000,
        }
    }

    /// plan.md L4: `mail@` the space's own lease is kept in its own store and forwarded with
    /// the apex's forward, the loop header naming the space; another address there is refused
    /// as unknown, and a loop is kept, not forwarded again.
    #[test]
    fn mail_to_the_own_lease_is_stored_and_forwarded_as_the_apex_s() {
        let b = Mem::default();
        let own = "rough-pear.example-b.test";
        let cx = Context {
            space: "rough-pear".into(),
            primary_zone: Some("example-b.test".into()),
            verified: None,
        };
        let at = |to: &str| Arrived {
            domain: own.into(),
            ..arrived(to)
        };
        for options in [
            serde_json::json!({"catch_all": true, "forward_to": "owner@example.org",
                               "forward_scope": "all"}),
            // Mail on several zones: the apex's row gives the forward.
            serde_json::json!({"catch_all": true, "forward_scope": "all",
                               "forward_to": "other@example.org",
                               "domains": {"example-b.test": {"forward_to": "owner@example.org"},
                                           "example-c.test": {}}}),
        ] {
            let settings = super::settings(options.as_object()).expect("settings hold");
            let done = pollster::block_on(own_lease(
                &b,
                Some(&settings),
                &cx,
                &at("mail+news@rough-pear.example-b.test"),
                message("To the own lease."),
            ));
            let Done::Stored {
                forward: Some(f),
                record,
                looped: false,
                ..
            } = done
            else {
                panic!("stored and forwarded: {done:?}");
            };
            assert_eq!(record.mailbox, "mail");
            assert_eq!(f.to, "owner@example.org");
            assert_eq!(f.header.name, pigeon_email_receive::LOOP_HEADER);
            assert_eq!(f.header.value, "rough-pear");
            assert!(
                b.objects
                    .borrow()
                    .keys()
                    .any(|k| k == &record_key(&record.item_id))
            );

            let other = pollster::block_on(own_lease(
                &b,
                Some(&settings),
                &cx,
                &at("hello@rough-pear.example-b.test"),
                message("Not the lease's address."),
            ));
            assert!(matches!(other, Done::Rejected { ref code, .. }
                if code == pigeon_email_receive::codes::UNKNOWN_ADDRESS.as_str()));
        }
        // Back from the forward (the loop header names the space): kept, not sent again.
        let settings = super::settings(
            serde_json::json!({"catch_all": true, "forward_to": "owner@example.org",
                               "forward_scope": "all"})
            .as_object(),
        )
        .unwrap();
        let looped = format!(
            "{}: rough-pear\r\n{}",
            pigeon_email_receive::LOOP_HEADER,
            String::from_utf8(message("Once more.")).unwrap()
        );
        let done = pollster::block_on(own_lease(
            &b,
            Some(&settings),
            &cx,
            &at("mail@rough-pear.example-b.test"),
            looped.into_bytes(),
        ));
        assert!(matches!(
            done,
            Done::Stored {
                forward: None,
                looped: true,
                ..
            }
        ));
        let unset = pollster::block_on(own_lease(
            &b,
            None,
            &cx,
            &at("mail@rough-pear.example-b.test"),
            message("x"),
        ));
        assert!(matches!(unset, Done::Rejected { .. }), "{unset:?}");
    }

    #[test]
    fn mail_at_the_name_is_stored() {
        let b = Mem::default();
        let raw = message("A first message.");
        let done = pollster::block_on(handover(
            &b,
            Some(&settings()),
            &cx(),
            &arrived("mail@lent.example.test"),
            raw.clone(),
        ));
        let Done::Stored {
            item_id,
            forward,
            record,
            duplicate,
            ..
        } = done
        else {
            panic!("stored: {done:?}");
        };
        assert!(!duplicate);
        assert_eq!(forward, None, "the lender forwards; this space does not");
        assert_eq!(record.mailbox, "mail");
        let keys: Vec<String> = b.objects.borrow().keys().cloned().collect();
        assert!(keys.contains(&ContentRef::of(&raw).key()));
        assert!(keys.contains(&record_key(&item_id)));
        assert!(keys.contains(&format!("derived/{item_id}/message.json")));
        assert!(keys.iter().any(|k| k.starts_with("index/lines/")));

        // The same bytes again, to a +tag: a duplicate, nothing raw written twice.
        let again = pollster::block_on(handover(
            &b,
            Some(&settings()),
            &cx(),
            &arrived("mail+news@lent.example.test"),
            raw,
        ));
        assert!(matches!(
            again,
            Done::Stored {
                duplicate: true,
                ..
            }
        ));
        pollster::block_on(delivered(&b, &record, None, false, None)).expect("delivery");
        assert!(
            b.objects
                .borrow()
                .keys()
                .any(|k| k.starts_with("index/deliveries/"))
        );
    }

    #[test]
    fn any_other_address_is_refused() {
        let b = Mem::default();
        for to in [
            "hello@lent.example.test",
            "mail@example.test",
            "mail@other-name.example.test",
        ] {
            let done = pollster::block_on(handover(
                &b,
                Some(&settings()),
                &cx(),
                &arrived(to),
                message("x"),
            ));
            assert!(
                matches!(done, Done::Rejected { ref code, .. } if code == "email.receive.unknown_address"),
                "{to}: {done:?}"
            );
        }
        assert!(b.objects.borrow().is_empty());
    }

    #[test]
    fn mail_off_or_empty_is_refused() {
        let b = Mem::default();
        let to = arrived("mail@lent.example.test");
        let off = pollster::block_on(handover(&b, None, &cx(), &to, message("x")));
        assert!(matches!(off, Done::Rejected { .. }));
        let empty = pollster::block_on(handover(&b, Some(&settings()), &cx(), &to, vec![]));
        assert!(matches!(empty, Done::Rejected { .. }));
        assert!(b.objects.borrow().is_empty());
    }

    #[test]
    fn a_large_message_takes_the_machine() {
        let b = Mem::default();
        // Over 16 MiB: the large path, staged in 1 MiB chunks and published in two parts.
        let body = "0123456789abcdef".repeat(17 * 1024 * 1024 / 16);
        let raw = message(&body);
        let done = pollster::block_on(handover(
            &b,
            Some(&settings()),
            &cx(),
            &arrived("mail@lent.example.test"),
            raw.clone(),
        ));
        let Done::Stored { record, .. } = done else {
            panic!("stored: {done:?}");
        };
        assert_eq!(record.size, raw.len() as u64);
        assert_eq!(record.mailbox, "mail");
        let o = b.objects.borrow();
        let (stored, _) = o.get(&ContentRef::of(&raw).key()).expect("raw published");
        assert_eq!(stored.len(), raw.len());
        assert!(
            !o.keys().any(|k| k.starts_with("email-receive-staging/")),
            "scratch cleaned"
        );
    }
}
