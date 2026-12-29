//! The job a person approves (`start`): which of the space's buckets to copy from, under which
//! prefix, into which Backblaze B2 bucket and prefix, with which key, within which budget.
//! Never a secret: the destination's key is the Worker secrets the selection names.

use pigeon_buckets_backblaze::Destination;
use pigeon_buckets_s3::{MAX_KEY, valid_prefix};
use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::codes;

/// The longest a job may be approved for: 7 days.
pub const MAX_MINUTES: u64 = 7 * 24 * 60;
/// Most shards of one run (as `buckets.hydrate`'s).
pub const MAX_SHARDS: u32 = 32;
/// Longest parent run id, so every shard's run id (`<parent>-s31`) is a run id.
pub const MAX_PARENT_RUN: usize = 88;
/// The prefix of the destination account's label: B2 is the only destination.
pub const ACCOUNT_PREFIX: &str = "backblaze:";

/// The source: one of the space's bound R2 buckets (`[buckets] imported`, or the data bucket),
/// named as the account holds it. The host resolves the name to its binding and refuses a
/// bucket the space does not bind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceSpec {
    pub bucket: String,
    /// Only keys under it; empty is the whole bucket.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
}

/// The destination: a Backblaze B2 bucket and prefix, and the label its write key is kept
/// under. On the wire: `{"account", "name", "region", "bucket", "prefix"}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DestSpec {
    /// The storage account whose key writes, such as `backblaze:home-a`: the key the
    /// selection's `key_id` and `secret` name.
    pub account: String,
    /// The B2 account's name, such as `home-a`.
    pub name: String,
    /// Such as `us-west-004`.
    pub region: String,
    pub bucket: String,
    /// Where the copied keys go: each source key, less the source's prefix, after this one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
}

impl DestSpec {
    /// The destination as `buckets.backblaze` checks it.
    pub fn destination(&self) -> Destination {
        Destination {
            name: self.name.clone(),
            region: self.region.clone(),
            bucket: self.bucket.clone(),
            prefix: self.prefix.clone(),
        }
    }
}

/// One shard of a sharded run: the keys whose [`shard_of`] is `index` of `count`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shard {
    pub index: u32,
    pub count: u32,
    /// The approved run this shard belongs to.
    pub parent: String,
}

/// Where a stopped run left off: the run, and the last source key it decided. A run that
/// continues it lists the source after that key.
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
    /// The space whose bucket it reads.
    pub space: String,
    /// The run's id: 1 to 96 of `a-z`, `0-9` and `-` ([`new_run`]).
    pub run: String,
    pub source: SourceSpec,
    pub dest: DestSpec,
    /// Check the key and the lock, list and HEAD only: say what would be copied, write nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    /// The approved time, from the run's start: the run stops itself, checkpointed, before
    /// it ends.
    pub max_minutes: u64,
    /// The most bytes the run may copy; none is no bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// The most objects the run may copy; none is no bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_writes: Option<u64>,
    /// Run it as this many shards (1 to [`MAX_SHARDS`]); none is one. The approved job is
    /// the parent; the host runs [`JobSpec::shards`] in its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shards: Option<u32>,
    /// This run is one shard of a sharded run (set by [`JobSpec::shards`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard: Option<Shard>,
    /// The stopped run this one continues.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
    /// The stopped shards a sharded run continues, one by shard index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumes: Option<Vec<Resume>>,
    /// Copy into a bucket whose Object Lock sets a default retention: every object copied is
    /// then locked for that time. Refused (`buckets.export.retention`) unless set.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub accept_retention: bool,
    /// Only the source keys that, less the source's prefix, start with one of these (0.1.4);
    /// empty: every key. The selection's: what is left out is never copied, nor compared.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
}

/// The most prefixes [`JobSpec::include`] names.
pub const MAX_INCLUDE: usize = 32;

/// Whether `run` is a run id: 1 to 96 of `a-z`, `0-9` and `-`.
pub fn valid_run(run: &str) -> bool {
    !run.is_empty()
        && run.len() <= 96
        && run
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A new run id: `<YYYYMMDD>-export-<source bucket>-<6 hex>`, from the day and randomness of
/// `env`. Short enough to be sharded ([`MAX_PARENT_RUN`]).
pub fn new_run(env: &Env, bucket: &str) -> String {
    let day = env.day_utc().to_string().replace('-', "");
    let nonce = env.below("buckets.export.run", 1 << 24);
    let mut b = String::new();
    for c in bucket.to_ascii_lowercase().chars() {
        let c = if c.is_ascii_alphanumeric() { c } else { '-' };
        if !(c == '-' && (b.is_empty() || b.ends_with('-'))) {
            b.push(c);
        }
    }
    b.truncate(63);
    let b = b.trim_end_matches('-');
    let b = if b.is_empty() { "bucket" } else { b };
    format!("{day}-export-{b}-{nonce:06x}")
}

/// The shard of `count` that takes a key: the first 8 bytes of the SHA-256 of `relative`
/// (the key less the source's prefix, which is also the destination's key less its prefix, so
/// both listings split alike), big-endian, modulo `count`. 0 when `count` is 0 or 1.
pub fn shard_of(relative: &str, count: u32) -> u32 {
    if count <= 1 {
        return 0;
    }
    let digest = Sha256::digest(relative.as_bytes());
    let mut head = [0u8; 8];
    head.copy_from_slice(&digest[..8]);
    u32::try_from(u64::from_be_bytes(head) % u64::from(count)).unwrap_or(0)
}

/// The run id of shard `index` of `parent`.
pub fn shard_run(parent: &str, index: u32) -> String {
    format!("{parent}-s{index}")
}

/// Shard `index`'s part of an approved `total` split between `count` shards: the floor, and
/// one more for each of the first `total % count`, so the parts add up to the total.
pub fn split(total: u64, count: u32, index: u32) -> u64 {
    if count <= 1 {
        return total;
    }
    let n = u64::from(count);
    total / n + u64::from(u64::from(index) < total % n)
}

fn problem(at: &str, message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::JOB, message).at_path(at))
}

impl JobSpec {
    /// The approved time in milliseconds.
    pub fn max_ms(&self) -> i64 {
        i64::try_from(self.max_minutes.saturating_mul(60_000)).unwrap_or(i64::MAX)
    }

    /// When a run started at `started_ms` stops itself between objects: five minutes or a
    /// tenth of the approved time before its end, whichever is less. An object in hand goes
    /// on to the end itself ([`JobSpec::deadline_ms`]).
    pub fn stop_at_ms(&self, started_ms: i64) -> i64 {
        let total = self.max_ms();
        let margin = (total / 10).min(5 * 60_000);
        started_ms.saturating_add(total - margin)
    }

    /// When the approved time ends for a run started at `started_ms`.
    pub fn deadline_ms(&self, started_ms: i64) -> i64 {
        started_ms.saturating_add(self.max_ms())
    }

    /// `key` less the source's prefix: the part both buckets share. None for a key outside
    /// the prefix.
    pub fn relative<'a>(&self, key: &'a str) -> Option<&'a str> {
        key.strip_prefix(self.source.prefix.as_str())
    }

    /// The destination key of source key `key`: the destination's prefix, then `key` less the
    /// source's prefix. None for a key outside the source's prefix.
    pub fn dest_key(&self, key: &str) -> Option<String> {
        self.relative(key)
            .map(|rel| format!("{}{rel}", self.dest.prefix))
    }

    /// A destination key less the destination's prefix. None for a key outside it.
    pub fn dest_relative<'a>(&self, dest_key: &'a str) -> Option<&'a str> {
        dest_key.strip_prefix(self.dest.prefix.as_str())
    }

    /// Whether this run takes the key whose relative part is `relative`: one `include` names,
    /// and its shard's.
    pub fn takes(&self, relative: &str) -> bool {
        (self.include.is_empty() || self.include.iter().any(|p| relative.starts_with(p)))
            && self
                .shard
                .as_ref()
                .is_none_or(|s| shard_of(relative, s.count) == s.index)
    }

    /// The key the source's listing starts after: the resumed run's.
    pub fn start_after(&self) -> Option<String> {
        self.resume.as_ref().and_then(|r| r.after.clone())
    }

    /// How many shards it runs as: `shards`, else 1.
    pub fn shard_count(&self) -> u32 {
        self.shards.unwrap_or(1)
    }

    /// The jobs of `count` shards of this one: each with its shard's run id, its part of the
    /// approved bytes and writes ([`split`]: they add up to this job's), the full approved
    /// minutes, and the resume `resumes` names for it. A shard's job carries no `shards` or
    /// `resumes`. This job, unchanged, for a count of 1.
    pub fn shards(&self, count: u32) -> Result<Vec<JobSpec>, Problems> {
        if !(1..=MAX_SHARDS).contains(&count)
            || self.run.len() > MAX_PARENT_RUN
            || !valid_run(&self.run)
        {
            return Err(problem(
                "shards",
                format!("1 to {MAX_SHARDS} shards of a run id of at most {MAX_PARENT_RUN}"),
            ));
        }
        if count == 1 {
            return Ok(vec![self.clone()]);
        }
        if self.shard.is_some() {
            return Err(problem("shard", "a shard is not split again"));
        }
        if self
            .resumes
            .as_ref()
            .is_some_and(|r| r.len() != count as usize)
        {
            return Err(problem("resumes", "one resume for each shard"));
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
                max_bytes: self.max_bytes.map(|b| split(b, count, index)),
                max_writes: self.max_writes.map(|w| split(w, count, index)),
                ..self.clone()
            })
            .collect())
    }

    /// What is wrong with it (`buckets.export.job`, and `buckets.backblaze.destination` for
    /// the destination's own rules).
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
        if !pigeon_buckets::valid_bucket(&self.source.bucket) {
            bad(
                "source.bucket",
                format!("`{}` is not a bucket's name", self.source.bucket),
            );
        }
        if !valid_prefix(&self.source.prefix) || self.source.prefix.len() >= MAX_KEY {
            bad("source.prefix", "not a prefix".into());
        }
        if self.include.len() > MAX_INCLUDE
            || self
                .include
                .iter()
                .any(|p| p.is_empty() || !valid_prefix(p))
        {
            bad(
                "include",
                format!("at most {MAX_INCLUDE} prefixes, none empty"),
            );
        }
        let d = &self.dest;
        let label = d.account.strip_prefix(ACCOUNT_PREFIX).unwrap_or_default();
        if label.is_empty()
            || label.len() > 128
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            bad(
                "dest.account",
                format!(
                    "the destination's account is `{ACCOUNT_PREFIX}<label>`, not `{}`",
                    d.account
                ),
            );
        }
        if !(1..=MAX_MINUTES).contains(&self.max_minutes) {
            bad(
                "max_minutes",
                format!(
                    "a job is approved for 1 to {MAX_MINUTES} minutes, not {}",
                    self.max_minutes
                ),
            );
        }
        if self.max_bytes == Some(0) {
            bad("max_bytes", "a byte budget, when given, is not 0".into());
        }
        if self.max_writes == Some(0) {
            bad("max_writes", "a write budget, when given, is not 0".into());
        }
        if let Some(n) = self.shards
            && (!(1..=MAX_SHARDS).contains(&n) || self.run.len() > MAX_PARENT_RUN)
        {
            bad(
                "shards",
                format!("1 to {MAX_SHARDS} shards of a run id of at most {MAX_PARENT_RUN}"),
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
            if !valid_run(&r.run) {
                bad(at, "a resume names the run it continues".into());
            }
            if r.after
                .as_ref()
                .is_some_and(|a| !a.starts_with(self.source.prefix.as_str()))
            {
                bad(at, "a resume's key is under the source's prefix".into());
            }
        }
        if let Err(p) = d.destination().validate() {
            out.extend(p.under("dest"));
        }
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
            "run": "20261221-export-home-a-photos-0a1b2c",
            "source": { "bucket": "home-a-photos", "prefix": "2024/" },
            "dest": {
                "account": "backblaze:home-a",
                "name": "home-a",
                "region": "us-west-004",
                "bucket": "photos-copy-a",
                "prefix": "from-r2/"
            },
            "max_minutes": 2880
        }))
        .expect("a job")
    }

    fn at(j: &JobSpec) -> Vec<String> {
        j.check()
            .iter()
            .filter_map(|p| match &p.at {
                Some(pigeon_kit::Location::Path(p)) => Some(p.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_good_job() {
        let j = job();
        assert!(j.check().is_empty(), "{}", j.check());
        assert_eq!(j.max_ms(), 2880 * 60_000);
        assert!(!j.dry_run && !j.accept_retention);
    }

    #[test]
    fn a_job_takes_only_what_it_includes() {
        let mut j = job();
        assert!(j.takes("mail/1.eml"));
        assert!(
            serde_json::to_value(&j)
                .expect("json")
                .get("include")
                .is_none()
        );
        j.include = vec!["blobs/".into(), "renditions/sha256/".into()];
        assert!(j.check().is_empty());
        for (key, taken) in [
            ("blobs/sha256/aa", true),
            ("renditions/sha256/aa", true),
            ("renditions/work/aa", false),
            ("mail/blobs/1.eml", false),
            ("_pigeon/ledger.json", false),
        ] {
            assert_eq!(j.takes(key), taken, "{key}");
        }
        // Every shard leaves it out too, and each included key is one shard's.
        let shards = j.shards(4).expect("shards");
        assert!(shards.iter().all(|s| !s.takes("mail/1.eml")));
        assert_eq!(shards.iter().filter(|s| s.takes("blobs/x")).count(), 1);
        j.include.push(String::new());
        assert_eq!(at(&j), vec!["include"]);
    }

    #[test]
    fn keys_map_by_the_two_prefixes() {
        let j = job();
        assert_eq!(
            j.dest_key("2024/a/1.jpg").as_deref(),
            Some("from-r2/a/1.jpg")
        );
        assert_eq!(j.dest_key("2023/a.jpg"), None);
        assert_eq!(j.relative("2024/a/1.jpg"), Some("a/1.jpg"));
        assert_eq!(j.dest_relative("from-r2/a/1.jpg"), Some("a/1.jpg"));
        assert_eq!(j.dest_relative("elsewhere/a/1.jpg"), None);
        let mut whole = job();
        whole.source.prefix = String::new();
        whole.dest.prefix = String::new();
        assert_eq!(whole.dest_key("x/y").as_deref(), Some("x/y"));
    }

    #[test]
    fn what_is_wrong_is_said_where() {
        let mut j = job();
        j.space = String::new();
        j.run = "Run 1".into();
        j.source.bucket = "A".into();
        j.dest.account = "r2:home-a".into();
        j.max_minutes = 0;
        j.max_bytes = Some(0);
        j.max_writes = Some(0);
        j.shards = Some(33);
        assert_eq!(
            at(&j),
            [
                "space",
                "run",
                "source.bucket",
                "dest.account",
                "max_minutes",
                "max_bytes",
                "max_writes",
                "shards"
            ]
        );
        let mut j = job();
        j.max_minutes = MAX_MINUTES + 1;
        assert_eq!(at(&j), ["max_minutes"]);
        j.max_minutes = MAX_MINUTES;
        assert!(at(&j).is_empty());
        let mut j = job();
        j.dest.bucket = "x".into();
        assert!(j.check().codes().contains(&"buckets.backblaze.destination"));
        let mut j = job();
        j.resume = Some(Resume {
            run: "20261220-export-a-000000".into(),
            after: Some("2023/z".into()),
        });
        assert_eq!(at(&j), ["resume"]);
    }

    #[test]
    fn a_job_takes_no_unknown_field() {
        let mut v = serde_json::to_value(job()).expect("json");
        v["overwrite"] = json!(true);
        assert!(serde_json::from_value::<JobSpec>(v).is_err());
        let mut v = serde_json::to_value(job()).expect("json");
        v["dest"]["delete"] = json!(true);
        assert!(serde_json::from_value::<JobSpec>(v).is_err());
    }

    #[test]
    fn shards_split_the_keys_and_the_budget() {
        let mut j = job();
        j.max_bytes = Some(1001);
        j.max_writes = Some(10);
        j.shards = Some(3);
        let s = j.shards(3).expect("shards");
        assert_eq!(s.len(), 3);
        assert_eq!(
            s.iter().filter_map(|s| s.max_bytes).sum::<u64>(),
            1001,
            "the parts add up"
        );
        assert_eq!(
            s.iter().map(|s| s.max_writes).collect::<Vec<_>>(),
            [Some(4), Some(3), Some(3)]
        );
        for (i, sj) in s.iter().enumerate() {
            assert_eq!(sj.run, format!("{}-s{i}", j.run));
            assert!(sj.check().is_empty(), "{}", sj.check());
            assert_eq!(sj.max_minutes, j.max_minutes);
        }
        // Every key is taken by exactly one shard.
        for k in ["a", "b/c.jpg", "d", "e.txt", "f/g/h"] {
            assert_eq!(s.iter().filter(|sj| sj.takes(k)).count(), 1, "{k}");
        }
        assert!(s[0].shards(2).is_err());
        assert_eq!(j.shards(1).expect("one"), vec![j.clone()]);
    }

    #[test]
    fn a_new_run_id_is_a_run_id_and_shards() {
        let r = new_run(&Env::test(), "Home A Photos!!");
        assert!(valid_run(&r), "{r}");
        assert!(r.contains("-export-home-a-photos-"), "{r}");
        let long = new_run(&Env::test(), &"b".repeat(63));
        assert!(long.len() <= MAX_PARENT_RUN, "{long}");
    }
}
