//! The job a person approves (`start`): which space, what the run does ([`Mode`]), where the
//! space's blobs are in B2 ([`SourceMap`]), the rules' [`Policy`], and its time, reads, bytes
//! and shards. Never a secret: the B2 key is the host's.

use pigeon_content::valid_sha256;
use pigeon_content_dehydrate::{Policy, SourceMap};
use pigeon_content_manifest::{NEW_RUN_MAX, valid_run};
use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// The longest a job may be approved for: 7 days.
pub const MAX_MINUTES: u64 = 7 * 24 * 60;
/// Most shards of one run.
pub const MAX_SHARDS: u32 = 32;
/// Longest parent run id, so every shard's run id (`<parent>-s31`) is a run id.
pub const MAX_PARENT_RUN: usize = 88;
/// Most blobs a job may name (`only`).
pub const MAX_ONLY: usize = 10_000;

/// What a run does with each blob it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// HEAD each blob's copy: what could be dehydrated, by rule. Writes nothing.
    Inventory,
    /// Read each copy back and hash it; mark each blob verified or kept.
    Verify,
    /// Lock each verified copy (Object Lock, governance) long enough; never shortens a lock.
    Lock,
    /// Tombstone each verified, locked blob as dehydrated: hidden, its bytes kept.
    Tombstone,
    /// Past the grace, read each tombstoned copy again and, on equal evidence, delete the
    /// blob's bytes from the space's bucket.
    Purge,
    /// Undo: reopen tombstones not purged; name the B2 keys of purged blobs for a hydrate.
    Restore,
    /// Bring open dehydrate tombstones' purge forward to the policy's grace after each was
    /// written (0.1.2), never later than it was: after the owner lowers `grace_days`, the
    /// tombstones already written take it too. Asks B2 nothing and changes no mark.
    Shorten,
}

impl Mode {
    /// Its wire name, and the `content.dehydrate` write it needs approved (none for
    /// `inventory`).
    pub fn name(self) -> &'static str {
        match self {
            Mode::Inventory => "inventory",
            Mode::Verify => "verify",
            Mode::Lock => "lock",
            Mode::Tombstone => "tombstone",
            Mode::Purge => "purge",
            Mode::Restore => "restore",
            Mode::Shorten => "shorten",
        }
    }

    /// Whether it reads copies' bytes back from B2.
    pub fn reads(self) -> bool {
        matches!(self, Mode::Verify | Mode::Purge)
    }

    /// Whether it asks B2 anything.
    pub fn heads(self) -> bool {
        !matches!(self, Mode::Restore | Mode::Shorten)
    }
}

/// One shard of a sharded run: the blobs whose SHA-256 falls in its part of the space
/// ([`JobSpec::range`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shard {
    pub index: u32,
    pub count: u32,
    /// The approved run this shard belongs to.
    pub parent: String,
}

/// Where a stopped run left off: the run, and the last SHA-256 it decided.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resume {
    pub run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// The job (`job.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobSpec {
    pub space: String,
    /// The run's id ([`new_run`]).
    pub run: String,
    pub mode: Mode,
    /// Where the space's blobs are in B2.
    pub sources: SourceMap,
    #[serde(default)]
    pub policy: Policy,
    /// Read and judge, write nothing (no lock, mark, tombstone or delete).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    /// The approved time, from the run's start.
    pub max_minutes: u64,
    /// The most copies the run may read back; none is no bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_reads: Option<u64>,
    /// The most bytes it may read back; none is no bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// Run it as this many shards (1 to [`MAX_SHARDS`]), by SHA-256.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shards: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard: Option<Shard>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumes: Option<Vec<Resume>>,
    /// Only these blobs (SHA-256, sorted, distinct, at most [`MAX_ONLY`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Vec<String>>,
}

/// A new run id: `<YYYYMMDD>-dehydrate-<space>-<6 hex>`, at most
/// [`pigeon_content_manifest::NEW_RUN_MAX`] (80) characters, from the day and randomness of
/// `env`.
pub fn new_run(env: &Env, space: &str) -> String {
    let day = env.day_utc().to_string().replace('-', "");
    let nonce = env.below("buckets.dehydrate.run", 1 << 24);
    let mut s = String::new();
    for c in space.to_ascii_lowercase().chars() {
        let c = if c.is_ascii_alphanumeric() { c } else { '-' };
        if !(c == '-' && (s.is_empty() || s.ends_with('-'))) {
            s.push(c);
        }
    }
    // `<8>-dehydrate-` is 19, `-<6>` is 7.
    s.truncate(NEW_RUN_MAX - 26);
    let s = s.trim_end_matches('-');
    let s = if s.is_empty() { "space" } else { s };
    format!("{day}-dehydrate-{s}-{nonce:06x}")
}

/// The run id of shard `index` of `parent`.
pub fn shard_run(parent: &str, index: u32) -> String {
    format!("{parent}-s{index}")
}

/// Shard `index`'s part of an approved `total`: the parts add up to it.
pub fn split(total: u64, count: u32, index: u32) -> u64 {
    if count <= 1 {
        return total;
    }
    let n = u64::from(count);
    total / n + u64::from(u64::from(index) < total % n)
}

/// The part of the SHA-256 space shard `index` of `count` takes: from its first eight hex
/// digits `from` (inclusive), below `below` (exclusive; none for the last). The parts are
/// contiguous and cover every SHA-256 once.
pub fn range(index: u32, count: u32) -> (String, Option<String>) {
    if count <= 1 {
        return ("00000000".into(), None);
    }
    let bound = |i: u32| (u64::from(i) << 32) / u64::from(count);
    let from = format!("{:08x}", bound(index));
    let below = (index + 1 < count).then(|| format!("{:08x}", bound(index + 1)));
    (from, below)
}

impl JobSpec {
    /// The approved time in milliseconds.
    pub fn max_ms(&self) -> i64 {
        i64::try_from(self.max_minutes.saturating_mul(60_000)).unwrap_or(i64::MAX)
    }

    /// When a run started at `started_ms` stops between blobs: five minutes or a tenth of the
    /// approved time before its end, whichever is less.
    pub fn stop_at_ms(&self, started_ms: i64) -> i64 {
        let total = self.max_ms();
        started_ms.saturating_add(total - (total / 10).min(5 * 60_000))
    }

    /// When the approved time ends.
    pub fn deadline_ms(&self, started_ms: i64) -> i64 {
        started_ms.saturating_add(self.max_ms())
    }

    /// How many shards it runs as.
    pub fn shard_count(&self) -> u32 {
        self.shards.unwrap_or(1)
    }

    /// This run's part of the SHA-256 space ([`range`]). All of it for a job that names its
    /// blobs: a shard of one holds its own part of `only` ([`Self::shards`]).
    pub fn range(&self) -> (String, Option<String>) {
        match &self.shard {
            Some(s) if self.only.is_none() => range(s.index, s.count),
            _ => range(0, 1),
        }
    }

    /// Whether this run takes the blob `sha256`: its shard's, and named by `only` if set.
    pub fn takes(&self, sha256: &str) -> bool {
        let (from, below) = self.range();
        sha256 >= from.as_str()
            && below.as_deref().is_none_or(|b| sha256 < b)
            && self
                .only
                .as_ref()
                .is_none_or(|o| o.binary_search_by(|s| s.as_str().cmp(sha256)).is_ok())
    }

    /// The blobs of `only` this run takes, if `only` is set.
    pub fn only_here(&self) -> Option<Vec<String>> {
        let (from, below) = self.range();
        self.only.as_ref().map(|o| {
            o.iter()
                .filter(|s| {
                    s.as_str() >= from.as_str() && below.as_deref().is_none_or(|b| s.as_str() < b)
                })
                .cloned()
                .collect()
        })
    }

    /// The jobs of `count` shards of this one: each with its run id, its part of the reads and
    /// bytes, the full time, and the resume `resumes` names for it. `only`, if set, is cut into
    /// even parts: named blobs may all start with the same digits. This job for 1.
    pub fn shards(&self, count: u32) -> Result<Vec<JobSpec>, Problems> {
        let bad = |at: &str, m: &str| Problems::one(Problem::error(codes::JOB, m).at_path(at));
        if !(1..=MAX_SHARDS).contains(&count)
            || self.run.len() > MAX_PARENT_RUN
            || !valid_run(&self.run)
        {
            return Err(bad(
                "shards",
                "1 to 32 shards of a run id of at most 88 characters",
            ));
        }
        if count == 1 {
            return Ok(vec![self.clone()]);
        }
        if self.shard.is_some() {
            return Err(bad("shard", "a shard is not split again"));
        }
        if self
            .resumes
            .as_ref()
            .is_some_and(|r| r.len() != count as usize)
        {
            return Err(bad("resumes", "one resume for each shard"));
        }
        if self.only.as_ref().is_some_and(|o| o.len() < count as usize) {
            return Err(bad("shards", "no more shards than the blobs `only` names"));
        }
        Ok((0..count)
            .map(|index| JobSpec {
                run: shard_run(&self.run, index),
                shard: Some(Shard {
                    index,
                    count,
                    parent: self.run.clone(),
                }),
                shards: None,
                resumes: None,
                resume: self
                    .resumes
                    .as_ref()
                    .and_then(|r| r.get(index as usize).cloned())
                    .or_else(|| self.resume.clone()),
                only: self.only.as_ref().map(|o| {
                    let at = |i: u32| o.len() * i as usize / count as usize;
                    o[at(index)..at(index + 1)].to_vec()
                }),
                max_reads: self.max_reads.map(|b| split(b, count, index)),
                max_bytes: self.max_bytes.map(|b| split(b, count, index)),
                ..self.clone()
            })
            .collect())
    }

    /// What is wrong with it (`buckets.dehydrate.job`, and `content.dehydrate.map` and
    /// `.policy` for the rules' own).
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        let mut bad = |at: &str, message: String| {
            out.push(Problem::error(codes::JOB, message).at_path(at));
        };
        if self.space.is_empty() {
            bad("space", "the space is named".into());
        }
        if !valid_run(&self.run) {
            bad("run", "a run id is 1 to 96 of a-z, 0-9 and -".into());
        }
        if !(1..=MAX_MINUTES).contains(&self.max_minutes) {
            bad(
                "max_minutes",
                format!("a job is approved for 1 to {MAX_MINUTES} minutes"),
            );
        }
        if self.max_reads == Some(0) {
            bad("max_reads", "a read budget, when given, is not 0".into());
        }
        if self.max_bytes == Some(0) {
            bad("max_bytes", "a byte budget, when given, is not 0".into());
        }
        if let Some(n) = self.shards
            && (!(1..=MAX_SHARDS).contains(&n) || self.run.len() > MAX_PARENT_RUN)
        {
            bad(
                "shards",
                format!("1 to {MAX_SHARDS} shards of a run id of at most {MAX_PARENT_RUN}"),
            );
        }
        if let (Some(n), Some(o)) = (self.shards, &self.only)
            && o.len() < n as usize
        {
            bad(
                "shards",
                "no more shards than the blobs `only` names".into(),
            );
        }
        if let Some(s) = &self.shard
            && (s.count < 2 || s.count > MAX_SHARDS || s.index >= s.count || self.shards.is_some())
        {
            bad(
                "shard",
                "a shard is index < count, of 2 to 32, and not split again".into(),
            );
        }
        if let Some(r) = &self.resumes {
            if self.resume.is_some() {
                bad(
                    "resumes",
                    "a run continues by `resume` or `resumes`, not both".into(),
                );
            }
            if r.len() != self.shard_count() as usize {
                bad("resumes", "one resume for each shard".into());
            }
        }
        for (at, r) in self
            .resume
            .iter()
            .map(|r| ("resume", r))
            .chain(self.resumes.iter().flatten().map(|r| ("resumes", r)))
        {
            if !valid_run(&r.run) || r.after.as_deref().is_some_and(|a| !valid_sha256(a)) {
                bad(
                    at,
                    "a resume names the run it continues and a SHA-256".into(),
                );
            }
        }
        if let Some(o) = &self.only
            && (o.is_empty()
                || o.len() > MAX_ONLY
                || !o.iter().all(|s| valid_sha256(s))
                || o.windows(2).any(|w| w[0] >= w[1]))
        {
            bad(
                "only",
                format!("1 to {MAX_ONLY} SHA-256s, sorted and distinct"),
            );
        }
        if self.mode == Mode::Tombstone
            && self.policy.grace_days < pigeon_content_dehydrate::MIN_TOMBSTONE_GRACE_DAYS
        {
            bad(
                "policy.grace_days",
                pigeon_content_dehydrate::NO_GRACE.into(),
            );
        }
        out.extend(self.sources.check().under("sources"));
        out.extend(self.policy.check().under("policy"));
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;

    use super::*;

    pub(crate) fn job() -> JobSpec {
        serde_json::from_value(json!({
            "space": "home-a",
            "run": "20261204-dehydrate-home-a-0a1b2c",
            "mode": "verify",
            "sources": { "rules": [ {
                "from_account": "r2:home-a",
                "from_bucket": "photos-a",
                "to": { "account": "backblaze:home-a", "bucket": "photos-copy-a", "prefix": "from-r2/" }
            } ] },
            "max_minutes": 600
        }))
        .expect("a job")
    }

    #[test]
    fn a_good_job_with_the_default_policy() {
        let j = job();
        assert!(j.check().is_empty(), "{}", j.check());
        assert_eq!(j.policy, Policy::default());
        assert_eq!(j.policy.min_lock_days, 90);
    }

    #[test]
    fn shards_split_the_sha256_space() {
        let mut j = job();
        j.max_reads = Some(10);
        let s = j.shards(3).expect("shards");
        assert_eq!(
            s.iter().map(|s| s.max_reads).collect::<Vec<_>>(),
            [Some(4), Some(3), Some(3)]
        );
        assert_eq!(range(0, 3), ("00000000".into(), Some("55555555".into())));
        assert_eq!(range(2, 3), ("aaaaaaaa".into(), None));
        for sha in [
            "0".repeat(64),
            "5".repeat(64),
            format!("55555554{}", "f".repeat(56)),
            "a".repeat(64),
            "f".repeat(64),
        ] {
            assert_eq!(s.iter().filter(|j| j.takes(&sha)).count(), 1, "{sha}");
        }
        assert!(s[0].takes(&format!("55555554{}", "f".repeat(56))));
        assert!(s[1].takes(&"5".repeat(64)));
        for (i, sj) in s.iter().enumerate() {
            assert!(sj.check().is_empty(), "{}", sj.check());
            assert_eq!(sj.run, format!("{}-s{i}", j.run));
        }
        assert!(s[0].shards(2).is_err());
    }

    #[test]
    fn only_is_sorted_hashes_and_split_by_shard() {
        let mut j = job();
        j.only = Some(vec!["b".repeat(64), "a".repeat(64)]);
        assert_eq!(j.check().codes(), ["buckets.dehydrate.job"]);
        j.only = Some(vec!["1".repeat(64), "c".repeat(64)]);
        assert!(j.check().is_empty());
        let s = j.shards(2).expect("shards");
        assert_eq!(s[0].only_here(), Some(vec!["1".repeat(64)]));
        assert_eq!(s[1].only_here(), Some(vec!["c".repeat(64)]));
        assert!(!s[0].takes(&"2".repeat(64)));
    }

    #[test]
    fn named_blobs_of_one_first_digit_are_spread_over_the_shards() {
        let mut j = job();
        let all: Vec<String> = (0..10).map(|i| format!("4{i:063x}")).collect();
        j.only = Some(all.clone());
        let s = j.shards(3).expect("shards");
        let parts: Vec<Vec<String>> = s.iter().map(|s| s.only_here().expect("only")).collect();
        assert_eq!(parts.iter().map(Vec::len).collect::<Vec<_>>(), [3, 3, 4]);
        assert_eq!(parts.concat(), all);
        for sha in &all {
            assert_eq!(s.iter().filter(|s| s.takes(sha)).count(), 1, "{sha}");
        }
        assert!(s.iter().all(|s| s.check().is_empty()));
        // No shard is left without a blob.
        j.only = Some(all[..2].to_vec());
        assert!(j.shards(3).is_err());
        j.shards = Some(3);
        assert_eq!(j.check().codes(), ["buckets.dehydrate.job"]);
    }

    #[test]
    fn what_is_wrong_is_said_where() {
        let mut j = job();
        j.policy.min_lock_days = 0;
        j.max_minutes = 0;
        j.sources.rules[0].to.account = "r2:home-a".into();
        let checked = j.check();
        let codes = checked.codes();
        assert!(codes.contains(&"buckets.dehydrate.job"));
        assert!(codes.contains(&"content.dehydrate.policy"));
        assert!(codes.contains(&"content.dehydrate.map"));
        let mut v = serde_json::to_value(job()).expect("json");
        v["delete_everything"] = json!(true);
        assert!(serde_json::from_value::<JobSpec>(v).is_err());
    }

    #[test]
    fn a_grace_of_zero_only_shortens() {
        let mut j = job();
        j.policy.grace_days = 0;
        for (mode, ok) in [
            (Mode::Shorten, true),
            (Mode::Purge, true),
            (Mode::Verify, true),
            (Mode::Tombstone, false),
        ] {
            j.mode = mode;
            assert_eq!(j.check().is_empty(), ok, "{mode:?}: {}", j.check());
        }
        j.policy.grace_days = 1;
        assert!(j.check().is_empty(), "{}", j.check());
    }

    #[test]
    fn a_new_run_id_fits_and_shards() {
        let r = new_run(&Env::test(), "Home A");
        assert!(valid_run(&r), "{r}");
        assert!(r.starts_with("20261204-dehydrate-home-a-"), "{r}");
        let long = new_run(&Env::test(), &"s".repeat(200));
        assert!(long.len() <= NEW_RUN_MAX, "{long}");
        assert!(valid_run(&shard_run(&long, 31)));
    }
}
