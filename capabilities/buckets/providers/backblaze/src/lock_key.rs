//! The lock key (0.1.2): a key, apart from an export's write key, that sets and reads files'
//! Object Lock retention in exactly one destination bucket and prefix, and can do nothing that
//! would shorten, lift or get around a lock, or touch the files themselves. With it, a file
//! proven in B2 is locked in GOVERNANCE before its copy elsewhere is removed (dehydrate).
//!
//! The write key and the lock key cannot be the same key: the write key refuses
//! `writeFileRetentions`, and the lock key refuses `writeFiles` and `deleteFiles`.
//!
//! Also here: whether a bucket's default retention is long enough ([`check_default_retention`];
//! the owner sets it with the `b2` CLI, never a key Pigeon holds), and a file's retention as
//! B2's native API answers it ([`parse_file_retention`]).

use pigeon_buckets_s3::{Mode, Retention};
use pigeon_kit::{Problem, Problems};
use serde_json::{Value, json};

use crate::destination::{scope_problems, shown};
use crate::{Destination, LOCK, LOCK_KEY, Lock, READ_CAPABILITIES};

/// The capabilities a lock key must hold: it lists and HEADs the files, and reads and sets
/// their retention. Any of [`READ_CAPABILITIES`] may come with them (`listBuckets` and
/// `readBucketRetentions` let it read the bucket's default retention too).
pub const LOCK_CAPABILITIES: &[&str] = &[
    "listFiles",
    "readFiles",
    "readFileRetentions",
    "writeFileRetentions",
];

/// Capabilities a lock key never carries. `bypassGovernance` with `writeFileRetentions` would
/// shorten or lift a GOVERNANCE lock: the one pair that undoes what the key is for.
/// `writeFiles` and `deleteFiles` touch the files the lock protects (a new version, a hide
/// marker, an unlocked version deleted). `writeFileLegalHolds` can lift a hold as well as set
/// one. `writeBucketRetentions` could lower the bucket's default retention. The rest change
/// the bucket or keys, or share files, as for a destination key. A capability B2 adds later is
/// refused too, as unknown.
pub const LOCK_REFUSED_CAPABILITIES: &[&str] = &[
    "bypassGovernance",
    "writeFiles",
    "deleteFiles",
    "writeFileLegalHolds",
    "writeBucketRetentions",
    "writeBuckets",
    "deleteBuckets",
    "writeKeys",
    "deleteKeys",
    "listKeys",
    "shareFiles",
    "writeBucketEncryption",
    "writeBucketReplications",
    "writeBucketNotifications",
];

/// The days a dehydrated file's backup is locked for, at least: its retain-until is set this
/// far past the time it is locked, and a bucket's default retention is checked against it.
pub const LOCK_DAYS: u32 = 90;

fn refuse(why: impl Into<String>) -> Problem {
    Problem::error(LOCK_KEY, why)
}

/// Checks the answer of [`crate::AUTHORIZE_URL`] for the lock key of `dest`
/// (`buckets.backblaze.lock_key`): restricted to exactly its bucket and prefix, at its S3
/// endpoint, holding every one of [`LOCK_CAPABILITIES`], and nothing but them and
/// [`READ_CAPABILITIES`]; [`LOCK_REFUSED_CAPABILITIES`] and unknown ones are refused. Each
/// problem names what is wrong (in `data` too), never the key or token.
pub fn check_lock_authorization(dest: &Destination, answer: &Value) -> Result<(), Problems> {
    dest.validate()?;
    let mut out = scope_problems(dest, answer, refuse);
    let allowed = &answer["apiInfo"]["storageApi"]["allowed"];

    let Some(capabilities) = allowed["capabilities"].as_array() else {
        out.push(refuse("B2's answer does not list the key's capabilities"));
        return Err(out);
    };
    let holds = |c: &str| capabilities.iter().any(|v| v.as_str() == Some(c));

    let missing: Vec<&str> = LOCK_CAPABILITIES
        .iter()
        .copied()
        .filter(|c| !holds(c))
        .collect();
    if !missing.is_empty() {
        out.push(
            refuse(format!("the key lacks {}", missing.join(", "))).with("missing", json!(missing)),
        );
    }

    let mut dangerous = Vec::new();
    let mut unknown = Vec::new();
    for v in capabilities {
        match v.as_str() {
            Some(c) if LOCK_CAPABILITIES.contains(&c) || READ_CAPABILITIES.contains(&c) => {}
            Some(c) if LOCK_REFUSED_CAPABILITIES.contains(&c) => dangerous.push(c.to_string()),
            _ => unknown.push(shown(v)),
        }
    }
    if !dangerous.is_empty() {
        out.push(
            refuse(format!(
                "the key may also {}: a lock key must not",
                dangerous.join(", ")
            ))
            .with("refused", json!(dangerous)),
        );
    }
    if !unknown.is_empty() {
        out.push(
            refuse(format!(
                "the key holds capabilities this check does not know, so refuses: {}",
                unknown.join(", ")
            ))
            .with("unknown", json!(unknown)),
        );
    }

    if out.is_empty() { Ok(()) } else { Err(out) }
}

fn lock_problem(why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(LOCK, why))
}

/// Whether a bucket's [`Lock`] (from [`crate::parse_lock`]) gives every new file a default
/// retention of at least `min_days` (`buckets.backblaze.lock`): readable, Object Lock on, and
/// a default of either mode that long. Each problem says what to set, with `data.min_days`.
pub fn check_default_retention(lock: &Lock, min_days: u32) -> Result<(), Problems> {
    let fail = |why: &str| {
        Err(Problems::one(
            Problem::error(LOCK, why.to_string()).with("min_days", json!(min_days)),
        ))
    };
    if !lock.readable {
        return fail("the key may not read the bucket's Object Lock: give it readBucketRetentions");
    }
    if !lock.enabled {
        return fail("the bucket does not have Object Lock on");
    }
    match &lock.default_retention {
        None => fail("the bucket has no default retention"),
        Some(r) if r.days < min_days => fail("the bucket's default retention is too short"),
        Some(_) => Ok(()),
    }
}

/// A file's retention from B2's native answer for one file (`b2_get_file_info`, or one of
/// `b2_list_file_versions`' `files`): its `fileRetention`. `None` when it holds no mode (never
/// locked). A retention the key may not read, an unknown mode, or a missing or negative
/// `retainUntilTimestamp` is `buckets.backblaze.lock`: never read as a lock.
pub fn parse_file_retention(file: &Value) -> Result<Option<Retention>, Problems> {
    let r = &file["fileRetention"];
    match r["isClientAuthorizedToRead"].as_bool() {
        Some(true) => {}
        Some(false) => {
            return Err(lock_problem(
                "the key may not read the file's retention: give it readFileRetentions",
            ));
        }
        None => return Err(lock_problem("B2's answer has no retention for the file")),
    }
    let value = &r["value"];
    if value.is_null() || value["mode"].is_null() {
        return Ok(None);
    }
    let mode = value["mode"]
        .as_str()
        .and_then(Mode::parse)
        .ok_or_else(|| {
            lock_problem("the file's retention mode is neither governance nor compliance")
        })?;
    let retain_until_ms = value["retainUntilTimestamp"]
        .as_i64()
        .filter(|t| *t >= 0)
        .ok_or_else(|| lock_problem("the file's retention has no time it holds until"))?;
    Ok(Some(Retention {
        mode,
        retain_until_ms,
    }))
}
