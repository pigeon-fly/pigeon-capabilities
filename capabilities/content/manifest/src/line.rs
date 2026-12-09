//! One manifest line per file or member: where it came from, what it is, and what was decided.
//! Ported from the platform's `ingest/manifest.rs` (decision 13.3); the wire names are kept, so
//! a line written by an older run reads.

use pigeon_content::{Kind, Reason, Source, Verdict, sighting_id};
use pigeon_content_archive::{Flag, NotOpened};
use serde::{Deserialize, Serialize};

/// Bytes of one line (its JSON) at most: a longer one is cut by [`bound_line`].
pub const LINE_BYTES: usize = 1024 * 1024;
/// What [`bound_line`] keeps of each long text field of a line.
pub const FIELD_BYTES: usize = 16 * 1024;

/// Where a file or member came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    /// The storage account id, such as `digitalocean:home-a`.
    pub account: String,
    pub bucket: String,
    pub key: String,
    pub etag: Option<String>,
    /// The listing's size of the top-level object.
    pub listed_size: u64,
    pub modified: Option<String>,
    /// Where a message came from, for a line `email.backfill` writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail: Option<MailOrigin>,
}

impl Origin {
    /// The source the line's id hashes.
    pub fn source(&self) -> Source {
        Source {
            account: self.account.clone(),
            bucket: self.bucket.clone(),
            key: self.key.clone(),
        }
    }
}

/// Where a message came from: its provider, mailbox and place in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailOrigin {
    pub provider: String,
    pub mailbox: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub special_use: Vec<String>,
    #[serde(flatten)]
    pub location: MailLocation,
}

/// A message's place in its mailbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MailLocation {
    Imap {
        uid_validity: u32,
        uid: u32,
    },
    ProtonExport {
        export_id: String,
        /// Export filenames can hold a message subject: the digest names the entry.
        entry_sha256: String,
    },
    Folder,
}

/// Where a member sits in its archives, outermost first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    /// The SHA-256 of the archive directly holding it.
    pub parent_sha256: String,
    /// Its normalised path in that archive.
    pub path: String,
    /// Its raw name, escaped.
    pub raw_name: String,
    /// Its index in that archive's directory.
    pub index: u64,
    /// 1 for a member of a top-level archive.
    pub depth: u32,
    /// The indexes from the top-level archive down to this one, for the line's id.
    pub chain: Vec<u64>,
}

/// A weaker metric's match, recorded and never decisive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hint {
    /// `same_name_size` or `near_text`.
    pub kind: String,
    /// The other file's SHA-256.
    pub other: String,
    /// Bits apart for `near_text`; none for `same_name_size`.
    pub score: Option<f64>,
}

/// How sure a transform link is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strength {
    /// The original's own name, and no collision of that name was found.
    Exact,
    /// A collision name, or the own name while a collision of it also exists.
    Ambiguous,
}

/// A listed original's link to a transform output the index holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub bucket: String,
    pub key: String,
    /// The transform output's blob.
    pub sha256: String,
    pub size: u64,
    pub strength: Strength,
}

/// The strongest of `links`: exact if any is, none if there are none.
pub fn strength(links: &[Link]) -> Option<Strength> {
    if links.iter().any(|l| l.strength == Strength::Exact) {
        Some(Strength::Exact)
    } else if links.is_empty() {
        None
    } else {
        Some(Strength::Ambiguous)
    }
}

/// One manifest line: one file or member and what was decided.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManifestLine {
    /// Stable: see [`line_id`].
    pub id: String,
    pub origin: Origin,
    pub member: Option<Member>,
    /// Empty when the bytes were not read (a skipped member).
    pub sha256: String,
    pub blake3: String,
    pub size: u64,
    pub mime: String,
    pub kind: Kind,
    pub norm_name: String,
    pub simhash: Option<String>,
    pub verdict: Verdict,
    pub reason: Reason,
    pub flags: Vec<Flag>,
    pub hints: Vec<Hint>,
    /// The key written or found, if any (the wire name predates other destinations).
    pub r2_key: Option<String>,
    pub error: Option<String>,
    pub at_ms: i64,
    /// Why a zip was kept whole rather than opened, beside flag `not_opened`, when it is a
    /// document or package format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_opened: Option<NotOpened>,
    /// A listed original's links to transform outputs, exact first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transform: Vec<Link>,
    /// On a zip's line recorded `not_kept`, and only there: the proof that it was opened
    /// completely ([`complete`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extracted: Option<Extracted>,
}

/// The proof on a `not_kept` zip's line that it was opened completely: no flag stopped its
/// walk and every direct member's line ended held ([`Verdict::held`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extracted {
    /// The number of its direct members' lines, every one of them held.
    pub members: u64,
    /// Their sizes, added up.
    pub member_bytes: u64,
    /// It was stored whole by an earlier run and opened again by this one: the space still
    /// holds its blob, which nothing in this run needs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reopened: bool,
}

/// A line's stable id: the SHA-256 hex of account, bucket, key and the member chain, so a
/// line written twice is one sighting ([`pigeon_content::sighting_id`]).
pub fn line_id(origin: &Origin, chain: &[u64]) -> String {
    sighting_id(&origin.source(), chain)
}

/// Keeps a line's JSON within [`LINE_BYTES`]: its long text fields (the error, the normalised
/// name, the member's path and raw name) are cut to [`FIELD_BYTES`] each, then, if it is still
/// over, its hints and transform links are dropped. Its id, origin, hashes and decision are
/// kept. Answers its JSON.
pub fn bound_line(line: &mut ManifestLine) -> String {
    let json = |l: &ManifestLine| serde_json::to_string(l).unwrap_or_default();
    let mut text = json(line);
    if text.len() <= LINE_BYTES {
        return text;
    }
    let cut = |s: &mut String| {
        if s.len() > FIELD_BYTES {
            let mut end = FIELD_BYTES;
            while !s.is_char_boundary(end) {
                end -= 1;
            }
            s.truncate(end);
        }
    };
    if let Some(e) = line.error.as_mut() {
        cut(e);
    }
    cut(&mut line.norm_name);
    if let Some(m) = line.member.as_mut() {
        cut(&mut m.path);
        cut(&mut m.raw_name);
    }
    text = json(line);
    if text.len() > LINE_BYTES {
        line.hints.clear();
        line.transform.clear();
        text = json(line);
    }
    text
}

/// Whether the archive whose line is first in `lines` (the rest being its members, nested ones
/// included, at member chains one longer than its `chain_len` for its own) was opened
/// completely with every member held: then its own bytes need not be kept, and the answer is
/// the proof, its direct members counted. `reopened`: it is a zip kept whole by an earlier run,
/// opened again.
pub fn complete(lines: &[ManifestLine], chain_len: usize, reopened: bool) -> Option<Extracted> {
    let (own, rest) = lines.split_first()?;
    if own.flags.iter().any(|f| f.breaks()) {
        return None;
    }
    let mut proof = Extracted {
        members: 0,
        member_bytes: 0,
        reopened,
    };
    for l in rest.iter().filter(|l| {
        l.member
            .as_ref()
            .is_some_and(|m| m.chain.len() == chain_len + 1)
    }) {
        if !l.verdict.held() {
            return None;
        }
        proof.members += 1;
        proof.member_bytes += l.size;
    }
    Some(proof)
}
