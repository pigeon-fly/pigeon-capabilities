//! The rules: whether one blob's bytes may leave the space's bucket.
//!
//! A blob is [`Verdict::Dehydratable`] only when every one of these holds, in this order (the
//! first that fails is its [`Reason`]):
//!
//! 1. no tombstone of another reason is open or purged (`tombstoned_other`);
//! 2. no mail line references it (`mail`): a message's bytes stay;
//! 3. it is not quarantined (`quarantined`);
//!    and, where the policy asks it ([`Policy::require_rendition`], 0.1.3), the space's bucket
//!    holds its checked lighter copy (`no_rendition`);
//! 4. a sighting maps to a B2 location ([`crate::SourceMap`]), and B2 holds an object there
//!    (`no_copy`);
//! 5. of the size expected (`size_differs`): the blob's, or for a member its zip's;
//! 6. whose SHA-256, read or claimed, is the one expected (`hash_differs`);
//! 7. proven to the level the policy requires (`unverified`): `hashed` (the default) is the
//!    bytes read back by this space and hashed, and for a member also a stored manifest member
//!    line; `sized` a HEAD's size;
//! 8. locked (Object Lock, governance or compliance) until at least `min_lock_days` from now
//!    (`unlocked`).

use std::collections::BTreeSet;

use pigeon_content::{State, Tombstone};
use pigeon_content_manifest::ManifestLine;
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::codes;
use crate::map::{Location, SourceMap, split_member};

/// A day.
pub const DAY_MS: i64 = 24 * 3_600_000;
/// The reason a dehydrate's tombstones carry.
pub const DEHYDRATED: &str = "dehydrated";
/// Days past the policy's lock and grace a lock sets, so a purge after the grace still finds
/// the lock long enough.
pub const LOCK_SLACK_DAYS: u32 = 7;

/// How a copy's bytes were proven.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// A HEAD's size (and, if any, a claimed SHA-256: metadata or the export's record).
    Sized,
    /// The bytes read back and hashed by this space.
    Hashed,
}

/// What was found of a copy in B2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub level: Level,
    pub size: u64,
    /// `hashed`: the SHA-256 of the bytes read. `sized`: the one claimed, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The Object Lock's retain-until, if locked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retain_until_ms: Option<i64>,
    /// The Object Lock's mode (`governance`, `compliance`), if locked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    pub at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_run: Option<String>,
}

fn hashed() -> Level {
    Level::Hashed
}
fn ninety() -> u32 {
    90
}
fn seven() -> u32 {
    7
}

/// What a dehydrate requires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    #[serde(default = "hashed")]
    pub require: Level,
    /// 1 to 3650.
    #[serde(default = "ninety")]
    pub min_lock_days: u32,
    /// The grace before a purge: 0 to 365 (0 since 0.1.2). A tombstone is never written with
    /// less than a day ([`MIN_TOMBSTONE_GRACE_DAYS`]): a grace of 0 only shortens tombstones
    /// already written (`buckets.dehydrate`'s shorten), purgeable at once.
    #[serde(default = "seven")]
    pub grace_days: u32,
    /// Only a blob whose checked lighter copy the space's bucket holds ([`Blob::rendition`])
    /// may leave it (0.1.3). Left out of the wire while false, so a policy without it reads
    /// and digests as before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_rendition: bool,
}

/// The least grace a tombstone is written with (0.1.2): a grace of 0 only shortens.
pub const MIN_TOMBSTONE_GRACE_DAYS: u32 = 1;

impl Default for Policy {
    fn default() -> Self {
        Policy {
            require: Level::Hashed,
            min_lock_days: 90,
            grace_days: 7,
            require_rendition: false,
        }
    }
}

impl Policy {
    /// What is wrong with it (`content.dehydrate.policy`).
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        if !(1..=3650).contains(&self.min_lock_days) {
            out.push(
                Problem::error(codes::POLICY, "a lock of 1 to 3650 days").at_path("min_lock_days"),
            );
        }
        if self.grace_days > 365 {
            out.push(
                Problem::error(codes::POLICY, "a grace of 0 to 365 days").at_path("grace_days"),
            );
        }
        out
    }

    /// The grace in milliseconds.
    pub fn grace_ms(&self) -> u64 {
        u64::from(self.grace_days) * 24 * 3_600_000
    }

    /// The earliest retain-until that passes at `now_ms`.
    pub fn locked_from(&self, now_ms: i64) -> i64 {
        now_ms.saturating_add(i64::from(self.min_lock_days) * DAY_MS)
    }

    /// The retain-until a lock sets at `now_ms`: the lock, the grace and [`LOCK_SLACK_DAYS`].
    pub fn lock_until(&self, now_ms: i64) -> i64 {
        let days = self.min_lock_days + self.grace_days + LOCK_SLACK_DAYS;
        now_ms.saturating_add(i64::from(days) * DAY_MS)
    }
}

/// A member's zip, for a member sighting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberOf {
    /// The SHA-256 and size of the object at the sighting's key (the outermost zip).
    pub zip_sha256: String,
    pub zip_size: u64,
    /// Its path in the zip.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// Whether a stored manifest line records the member with this blob's SHA-256 in that zip
    /// ([`member_proven`]).
    #[serde(default)]
    pub in_manifest: bool,
}

/// Where the blob was seen, as the content index keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sighting {
    pub account: String,
    pub bucket: String,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<MemberOf>,
}

/// A blob's lighter copy (`content.renditions`), as the host found it in the space's bucket:
/// named only once `content.renditions::replaced` passed on it, whole and by its SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rendition {
    pub sha256: String,
    pub size: u64,
}

/// What the index holds of one blob.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blob {
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub sightings: Vec<Sighting>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quarantined: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tombstones: Vec<Tombstone>,
    /// Its lighter copy, checked in the space's bucket; none when there is none, or it was not
    /// looked for (0.1.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendition: Option<Rendition>,
}

impl Blob {
    /// Its open tombstone of a dehydrate, if any.
    pub fn dehydrated(&self) -> Option<&Tombstone> {
        self.tombstones
            .iter()
            .find(|t| t.reason == DEHYDRATED && t.state == State::Open)
    }

    /// Whether a dehydrate purged its bytes.
    pub fn purged(&self) -> bool {
        self.tombstones
            .iter()
            .any(|t| t.reason == DEHYDRATED && t.state == State::Purged)
    }

    /// Whether another tombstone hides it.
    pub fn tombstoned_other(&self) -> bool {
        self.tombstones
            .iter()
            .any(|t| t.reason != DEHYDRATED && t.hides())
    }
}

/// The copy to prove: where, and what it must be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    /// The map's rule it goes by.
    pub rule: usize,
    pub location: Location,
    /// The size and SHA-256 the object there must have: the blob's, or its zip's.
    pub size: u64,
    pub sha256: String,
    /// For a member: its path in the zip, and whether a manifest line proves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub member_proven: bool,
}

/// The copy of `blob` to prove: a whole object's sighting first, then a member proven by a
/// manifest line, then any member; the least location of each kind. None when no sighting
/// maps.
pub fn target(blob: &Blob, map: &SourceMap) -> Option<Target> {
    if let Some(location) = map.exported_at(&blob.sha256) {
        // The blob itself, at its own key: a zip's member too. Counted after the rules.
        return Some(Target {
            rule: map.rules.len(),
            location,
            size: blob.size,
            sha256: blob.sha256.clone(),
            member: None,
            member_proven: false,
        });
    }
    let mut best: Option<(u8, Target)> = None;
    for s in &blob.sightings {
        let Some((rule, location)) = map.locate(&s.account, &s.bucket, &s.key) else {
            continue;
        };
        let (_, path) = split_member(&s.key);
        let t = match (&s.member, path) {
            (None, None) => Target {
                rule,
                location,
                size: blob.size,
                sha256: blob.sha256.clone(),
                member: None,
                member_proven: false,
            },
            (Some(m), _) => Target {
                rule,
                location,
                size: m.zip_size,
                sha256: m.zip_sha256.clone(),
                member: Some(if m.path.is_empty() {
                    path.unwrap_or_default().to_owned()
                } else {
                    m.path.clone()
                }),
                member_proven: m.in_manifest,
            },
            // A member key with nothing known of its zip: it cannot be proven.
            (None, Some(_)) => continue,
        };
        let rank = match (&t.member, t.member_proven) {
            (None, _) => 0,
            (Some(_), true) => 1,
            (Some(_), false) => 2,
        };
        if best
            .as_ref()
            .is_none_or(|(r, b)| (rank, &t.location) < (*r, &b.location))
        {
            best = Some((rank, t));
        }
    }
    best.map(|(_, t)| t)
}

/// Why a blob stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Mail,
    NoCopy,
    SizeDiffers,
    HashDiffers,
    Unverified,
    Unlocked,
    Quarantined,
    TombstonedOther,
    /// The policy asks for a lighter copy in the space's bucket, and none is there (0.1.3).
    NoRendition,
}

impl Reason {
    /// Its wire name.
    pub fn name(self) -> &'static str {
        match self {
            Reason::Mail => "mail",
            Reason::NoCopy => "no_copy",
            Reason::SizeDiffers => "size_differs",
            Reason::HashDiffers => "hash_differs",
            Reason::Unverified => "unverified",
            Reason::Unlocked => "unlocked",
            Reason::Quarantined => "quarantined",
            Reason::TombstonedOther => "tombstoned_other",
            Reason::NoRendition => "no_rendition",
        }
    }
}

/// What the rules decide of one blob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Verdict {
    Dehydratable {
        location: Location,
        evidence: Evidence,
        /// [`evidence_digest`]: what the person approves.
        digest: String,
    },
    Kept {
        reason: Reason,
        detail: String,
    },
}

impl Verdict {
    /// Its reason, if kept.
    pub fn reason(&self) -> Option<Reason> {
        match self {
            Verdict::Kept { reason, .. } => Some(*reason),
            Verdict::Dehydratable { .. } => None,
        }
    }
}

/// What a blob kept for want of a lighter copy says.
pub const NO_RENDITION: &str = "the space's bucket holds no checked lighter copy of it";

fn kept(reason: Reason, detail: impl Into<String>) -> Verdict {
    Verdict::Kept {
        reason,
        detail: detail.into(),
    }
}

/// The SHA-256 of what a dehydrate is decided on: the blob, its location, and the copy's level,
/// size and SHA-256 (not when it was seen, nor its lock, which a later lock only lengthens).
pub fn evidence_digest(blob_sha256: &str, location: &Location, evidence: &Evidence) -> String {
    let v = serde_json::json!({
        "blob": blob_sha256,
        "location": location,
        "level": evidence.level,
        "size": evidence.size,
        "sha256": evidence.sha256,
    });
    hex::encode(Sha256::digest(v.to_string().as_bytes()))
}

/// The rules on `blob`, given the SHA-256 of every blob mail lines reference, what was found at
/// its copy's location (none: nothing there) and the policy, at `now_ms`.
pub fn judge(
    blob: &Blob,
    map: &SourceMap,
    mail_refs: &BTreeSet<String>,
    facts: Option<&Evidence>,
    policy: &Policy,
    now_ms: i64,
) -> Verdict {
    if blob.tombstoned_other() {
        return kept(Reason::TombstonedOther, "another tombstone holds it");
    }
    if mail_refs.contains(&blob.sha256) {
        return kept(Reason::Mail, "a mail line references it");
    }
    if blob.quarantined {
        return kept(Reason::Quarantined, "it is quarantined");
    }
    if policy.require_rendition && blob.rendition.is_none() {
        return kept(Reason::NoRendition, NO_RENDITION);
    }
    let Some(t) = target(blob, map) else {
        return kept(Reason::NoCopy, "no sighting maps to a B2 location");
    };
    let at = format!("{}/{}", t.location.bucket, t.location.key);
    let Some(e) = facts else {
        return kept(Reason::NoCopy, format!("B2 holds nothing at {at}"));
    };
    if e.size != t.size {
        return kept(
            Reason::SizeDiffers,
            format!("B2 holds {} bytes at {at}, not {}", e.size, t.size),
        );
    }
    if let Some(sha) = &e.sha256
        && *sha != t.sha256
    {
        return kept(
            Reason::HashDiffers,
            format!("the copy at {at} has SHA-256 {sha}, not {}", t.sha256),
        );
    }
    let level = match (e.level, &e.sha256) {
        (Level::Hashed, Some(_)) => Level::Hashed,
        _ => Level::Sized,
    };
    if t.member.is_some() && !t.member_proven && policy.require == Level::Hashed {
        return kept(
            Reason::Unverified,
            "no stored manifest line proves the member in its zip",
        );
    }
    if level < policy.require {
        return kept(
            Reason::Unverified,
            format!("the copy at {at} is sized, not hashed"),
        );
    }
    let locked = e.mode.as_deref().is_some_and(|m| {
        m.eq_ignore_ascii_case("governance") || m.eq_ignore_ascii_case("compliance")
    });
    let until = e.retain_until_ms.filter(|_| locked);
    if until.is_none_or(|u| u < policy.locked_from(now_ms)) {
        return kept(
            Reason::Unlocked,
            format!(
                "the copy at {at} is not locked for {} days from now",
                policy.min_lock_days
            ),
        );
    }
    let mut evidence = e.clone();
    evidence.level = level;
    Verdict::Dehydratable {
        digest: evidence_digest(&blob.sha256, &t.location, &evidence),
        location: t.location,
        evidence,
    }
}

/// Whether stored manifest `lines` record a member of SHA-256 `member` in the object at
/// `account` / `bucket` / `key`, held (not failed or lost): what [`MemberOf::in_manifest`]
/// says.
pub fn member_proven(
    lines: &[ManifestLine],
    account: &str,
    bucket: &str,
    key: &str,
    member: &str,
) -> bool {
    use pigeon_content::Verdict as V;
    lines.iter().any(|l| {
        l.member.is_some()
            && l.sha256 == member
            && l.error.is_none()
            && l.origin.account == account
            && l.origin.bucket == bucket
            && l.origin.key == key
            && matches!(l.verdict, V::Upload | V::Duplicate | V::Unchanged)
    })
}
