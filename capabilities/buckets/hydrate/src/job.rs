//! An import's job: everything a run needs except its keys (`job.json`; never a secret), and
//! the rules that pick which objects it takes.

use pigeon_buckets_s3::{Source, valid_prefix};
use pigeon_content::Known;
use pigeon_content_archive::{Flag, Limits};
use pigeon_content_manifest::{Resume, is_fenced, valid_run};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::codes;

/// Where a run reads from. On the wire: `{"kind": "s3" | "r2" | "local", …}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceSpec {
    /// An S3-compatible bucket ([`pigeon_buckets_s3::Source`]).
    S3(Source),
    /// A bucket of the space's own, bound to its Worker (plan.md S2): read through the
    /// binding, with no signing and no key.
    R2(R2Source),
    /// A folder on the machine the host runs on.
    Local {
        /// The account id to record, such as `local:home-a`.
        account: String,
        /// An absolute path.
        root: String,
    },
}

impl SourceSpec {
    /// The account and bucket its lines record (a local folder's root stands for the bucket).
    pub fn account_bucket(&self) -> (&str, &str) {
        match self {
            SourceSpec::S3(s) => (&s.account, &s.bucket),
            SourceSpec::R2(s) => (&s.account, &s.bucket),
            SourceSpec::Local { account, root } => (account, root),
        }
    }

    /// The prefix listed: an S3 source's, none for a folder.
    pub fn prefix(&self) -> &str {
        match self {
            SourceSpec::S3(s) => &s.prefix,
            SourceSpec::R2(s) => &s.prefix,
            SourceSpec::Local { .. } => "",
        }
    }
}

/// A bucket bound to the space's Worker (plan.md S2, S5): one of the host settings' `[buckets]
/// imported`, named as the account holds it; the host resolves the name to its binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct R2Source {
    /// The account id its lines record, such as `r2:home-a`.
    pub account: String,
    /// The bucket's name.
    pub bucket: String,
    #[serde(default)]
    pub prefix: String,
}

/// Where a run writes: the space's bucket, through its S3 API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DestSpec {
    /// Such as `https://00000000000000000000000000000001.r2.cloudflarestorage.com`.
    pub endpoint: String,
    pub bucket: String,
}

/// Which previously stored ZIPs to read again instead of recording them unchanged. On the
/// wire: `false`, `true` or `"all"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReopenKeptArchives {
    /// Leave stored ZIPs unchanged (the default).
    #[default]
    Off,
    /// Reopen only ZIPs flagged as not opened completely.
    Incomplete,
    /// Reopen stored ZIPs even if they were opened completely; needs `keep_archives` false.
    All,
}

impl ReopenKeptArchives {
    /// Whether it is off.
    pub fn is_off(&self) -> bool {
        *self == Self::Off
    }

    /// Whether this mode reads `known` again rather than leave it unchanged.
    pub fn reopens(self, known: &Known) -> bool {
        let zip = known.mime == "application/zip";
        match self {
            Self::Off => false,
            Self::Incomplete => {
                zip && Flag::parse_list(&known.flags.join(","))
                    .iter()
                    .any(|f| f.reopens())
            }
            Self::All => zip,
        }
    }
}

impl Serialize for ReopenKeptArchives {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Off => serializer.serialize_bool(false),
            Self::Incomplete => serializer.serialize_bool(true),
            Self::All => serializer.serialize_str("all"),
        }
    }
}

impl<'de> Deserialize<'de> for ReopenKeptArchives {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Bool(bool),
            Text(String),
        }
        match Wire::deserialize(deserializer)? {
            Wire::Bool(false) => Ok(Self::Off),
            Wire::Bool(true) => Ok(Self::Incomplete),
            Wire::Text(s) if s == "all" => Ok(Self::All),
            // `true` by the name the plan gives it (plan.md X): the zips kept whole, flagged.
            Wire::Text(s) if s == "flagged" => Ok(Self::Incomplete),
            Wire::Text(_) => Err(serde::de::Error::custom(
                "reopen_kept_archives must be true, false, \"flagged\" or \"all\"",
            )),
        }
    }
}

/// Most shards of one run: 32 since 0.5.1 (plan.md V3: each shard steps in a Durable Object of
/// its own), 8 before.
pub const MAX_SHARDS: u32 = 32;
/// Longest parent run id, so every shard's run id is a valid run id.
pub const MAX_PARENT_RUN: usize = 88;
/// Most keys one job names (`keys`, 0.5.6): a longer list is proposed as several runs.
pub const MAX_KEYS: usize = 10_000;

/// One shard of a sharded run: the keys whose [`shard_of`] is `index` of `count`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shard {
    pub index: u32,
    pub count: u32,
    /// The approved run this shard belongs to.
    pub parent: String,
}

/// The shard of `count` that takes `key`: the first 8 bytes of the key's SHA-256, big-endian,
/// modulo `count`. Every key has exactly one; 0 when `count` is 0 or 1.
pub fn shard_of(key: &str, count: u32) -> u32 {
    if count <= 1 {
        return 0;
    }
    let digest = Sha256::digest(key.as_bytes());
    let mut head = [0u8; 8];
    head.copy_from_slice(&digest[..8]);
    u32::try_from(u64::from_be_bytes(head) % u64::from(count)).unwrap_or(0)
}

/// The run id of shard `index` of `parent`.
pub fn shard_run(parent: &str, index: u32) -> String {
    format!("{parent}-s{index}")
}

/// Shard `index`'s part of an approved `total` split between `count` shards: the floor, and
/// one more for each of the first `total % count`, so the parts add up to the total exactly
/// (plan.md T4). The total itself for a count of 0 or 1.
pub fn split(total: u64, count: u32, index: u32) -> u64 {
    if count <= 1 {
        return total;
    }
    let n = u64::from(count);
    total / n + u64::from(u64::from(index) < total % n)
}

/// Whether `count` shards are allowed for a parent run id `parent`.
pub fn valid_shards(parent: &str, count: u32) -> bool {
    (1..=MAX_SHARDS).contains(&count) && parent.len() <= MAX_PARENT_RUN && valid_run(parent)
}

fn yes() -> bool {
    true
}

/// Everything a run needs except its keys. Written to `job.json`; never holds a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSpec {
    pub run: String,
    /// The space written to.
    pub space: String,
    pub source: SourceSpec,
    pub dest: DestSpec,
    /// Decide and record only; write nothing under `blobs/` or `quarantine/`.
    #[serde(default)]
    pub dry_run: bool,
    /// Keep a zip's own bytes as well as its members.
    #[serde(default = "yes")]
    pub keep_archives: bool,
    /// Compute SimHash for text-like files (the host's work).
    #[serde(default)]
    pub fingerprints: bool,
    #[serde(default)]
    pub limits: Limits,
    /// Worker threads the host may use.
    #[serde(default)]
    pub threads: u32,
    /// What the host was built from.
    #[serde(default)]
    pub commit: String,
    /// The approved run time: the run stops itself, checkpointed, shortly before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_minutes: Option<u64>,
    /// The most bytes the run may write, as approved: its budget's bytes. A delegation grant
    /// bounds it (`approvals.grants`); none is no bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// The most objects the run may write, as approved: its budget's writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_writes: Option<u64>,
    /// The stopped run this one continues, and its checkpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
    /// Objects larger than this many bytes are not read: skipped `too_large`, in the report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_over: Option<u64>,
    /// This run is one shard of a sharded run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard: Option<Shard>,
    /// Run it as this many shards stepped together (plan.md T4): 1 to [`MAX_SHARDS`]; none
    /// is one. The approved job is the parent; the host runs [`JobSpec::shards`] in its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shards: Option<u32>,
    /// The stopped shards a sharded run continues, by shard index, each with its checkpoint:
    /// a restart of a sharded run continues each shard where it stopped (in place of
    /// `resume`, which a sharded run does not carry).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumes: Option<Vec<Resume>>,
    /// Only objects larger than this are taken; the rest are passed over unlisted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_over: Option<u64>,
    /// Only these source keys are taken (sorted, distinct).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_keys: Option<Vec<String>>,
    /// Read exactly these keys without listing the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<Vec<String>>,
    /// Read and hash every object even when the index says it is unchanged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub revalidate: bool,
    /// Transform links: kept, not yet acted on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform_links: Option<serde_json::Value>,
    /// Reopen listed ZIPs instead of recording them unchanged.
    #[serde(default, skip_serializing_if = "ReopenKeptArchives::is_off")]
    pub reopen_kept_archives: ReopenKeptArchives,
    /// A scan (plan.md V0): list the whole source under its prefix and nothing else (no
    /// lookup, stage, head, put or manifest line), and report its count, bytes, sizes and
    /// top-level prefixes (`content.manifest::Scan`). Approved as any start: it reads the
    /// source with the space's key. Not a dry run, and of one shard, every key, from the start.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scan: bool,
    /// A missing scan (0.5.6): list the source under its prefix, look each key up in the
    /// index, read no object, and write the keys with no sighting to the run's missing parts
    /// (`content.manifest::missing_key`), counted `missing` and `missing_bytes`. May be
    /// sharded; not a dry run, a scan, or a run of named keys.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
    /// A missing scan's other buckets (0.5.7): a key the index holds no sighting of at the
    /// source is not missing when it holds one at the same key in one of these, a copy the
    /// space hydrated from instead (an imported bucket, Super Slurper's copy of the source,
    /// its keys the source's). At most [`MAX_SEEN_IN`]; only with `missing`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seen_in: Vec<SeenIn>,
}

/// The most buckets a missing scan's [`JobSpec::seen_in`] names.
pub const MAX_SEEN_IN: usize = 8;

/// A bucket whose sightings a missing scan also counts ([`JobSpec::seen_in`]): its account
/// as the index records it (`r2:<space>` for an imported bucket) and its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenIn {
    pub account: String,
    pub bucket: String,
}

impl JobSpec {
    /// Whether this run takes a listed object of `key` and `size`: its shard's, and picked by
    /// `only_keys` or `only_over` when it has either.
    pub fn takes(&self, key: &str, size: u64) -> bool {
        let shard = self
            .shard
            .as_ref()
            .is_none_or(|s| shard_of(key, s.count) == s.index);
        let picked = match (&self.only_keys, self.only_over) {
            (None, None) => true,
            (Some(keys), over) => {
                keys.binary_search_by(|k| k.as_str().cmp(key)).is_ok()
                    || over.is_some_and(|min| size > min)
            }
            (None, Some(min)) => size > min,
        };
        shard && picked
    }

    /// Whether every object after `key` is passed over: only listed keys, none after `key`,
    /// and no size pick-up.
    pub fn past_last_key(&self, key: &str) -> bool {
        self.only_over.is_none()
            && self
                .only_keys
                .as_ref()
                .is_some_and(|keys| keys.last().is_none_or(|last| last.as_str() <= key))
    }

    /// Whether this run picks up chosen objects from the start, so a fenced resume is not a
    /// place to resume from.
    pub fn picks_up(&self) -> bool {
        self.only_over.is_some() || self.only_keys.is_some() || self.keys.is_some()
    }

    /// When a run started at `started_ms` stops itself: five minutes or a tenth of the
    /// approved time before its end, whichever is less. None with no approved time.
    pub fn stop_at_ms(&self, started_ms: i64) -> Option<i64> {
        let total = i64::try_from(self.max_minutes?)
            .ok()?
            .saturating_mul(60_000);
        let margin = (total / 10).min(5 * 60_000);
        Some(started_ms.saturating_add(total - margin))
    }

    /// The key listing starts after, and the run continued: from `resume`'s checkpoint, unless
    /// it is fenced and this run picks up from the start.
    pub fn start_after(&self) -> Option<String> {
        let r = self.resume.as_ref()?;
        if is_fenced(r) && self.picks_up() {
            return None;
        }
        r.checkpoint.after_key.clone()
    }

    /// How many shards it runs as: `shards`, else 1.
    pub fn shard_count(&self) -> u32 {
        self.shards.unwrap_or(1)
    }

    /// The jobs of `count` shards of this one: each with its shard's run id, its part of the
    /// approved bytes and writes ([`split`]: they add up to this job's), the full approved
    /// minutes, and the checkpoint `resumes` names for it. A shard's job carries no `shards`
    /// or `resumes` of its own. This job, unchanged, for a count of 1.
    pub fn shards(&self, count: u32) -> Result<Vec<JobSpec>, Problems> {
        if !valid_shards(&self.run, count) {
            return Err(job_problem(
                "shard",
                format!("1 to {MAX_SHARDS} shards of a run id of at most {MAX_PARENT_RUN}"),
            ));
        }
        if count == 1 {
            return Ok(vec![self.clone()]);
        }
        if self.shard.is_some() {
            return Err(job_problem("shard", "a shard is not split again"));
        }
        if self
            .resumes
            .as_ref()
            .is_some_and(|r| r.len() != count as usize)
        {
            return Err(job_problem("resumes", "one resume for each shard"));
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
                // Named keys (0.5.6): each shard names its own, by `shard_of`.
                keys: self.keys.as_ref().map(|keys| {
                    keys.iter()
                        .filter(|k| shard_of(k, count) == index)
                        .cloned()
                        .collect()
                }),
                ..self.clone()
            })
            .collect())
    }

    /// The run this one continues: its `resume`'s, or for a sharded run continuing another,
    /// the parent of its first shard's resume.
    pub fn continues(&self) -> Option<String> {
        if let Some(r) = &self.resume {
            return Some(r.run.clone());
        }
        let first = self.resumes.as_ref()?.first()?;
        let parent = first.run.strip_suffix("-s0").unwrap_or(&first.run);
        Some(parent.to_owned())
    }

    /// What is wrong with it (`buckets.hydrate.job`, and the limits' own codes).
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        let mut bad = |at: &str, msg: &str| out.push(Problem::error(codes::JOB, msg).at_path(at));
        if !valid_run(&self.run) {
            bad("run", "a run id is 1 to 96 of a-z, 0-9 and -");
        }
        if self.space.is_empty() {
            bad("space", "the space is named");
        }
        match &self.source {
            SourceSpec::S3(s) => {
                if !s.endpoint.starts_with("https://") || s.endpoint.ends_with('/') {
                    bad("source.endpoint", "https:// with no trailing /");
                }
                if s.region.is_empty() {
                    bad("source.region", "a region is named");
                }
                if !pigeon_buckets::valid_bucket(&s.bucket) {
                    bad("source.bucket", "not a bucket name");
                }
                if !valid_prefix(&s.prefix) {
                    bad("source.prefix", "not a prefix");
                }
                if s.account.is_empty() {
                    bad("source.account", "the account is named");
                }
            }
            SourceSpec::R2(s) => {
                if !pigeon_buckets::valid_bucket(&s.bucket) {
                    bad("source.bucket", "not a bucket name");
                }
                if !valid_prefix(&s.prefix) {
                    bad("source.prefix", "not a prefix");
                }
                if s.account.is_empty() {
                    bad("source.account", "the account is named");
                }
            }
            SourceSpec::Local { account, root } => {
                if account.is_empty() {
                    bad("source.account", "the account is named");
                }
                if !root.starts_with('/') {
                    bad("source.root", "an absolute path");
                }
            }
        }
        if !self.dest.endpoint.starts_with("https://") || self.dest.endpoint.ends_with('/') {
            bad("dest.endpoint", "https:// with no trailing /");
        }
        if self.dest.bucket.is_empty() {
            bad("dest.bucket", "the destination bucket is named");
        }
        if self.reopen_kept_archives == ReopenKeptArchives::All && self.keep_archives {
            bad(
                "reopen_kept_archives",
                "reopen_kept_archives \"all\" requires keep_archives false",
            );
        }
        if let Some(keys) = &self.only_keys
            && keys.windows(2).any(|w| w[0] >= w[1])
        {
            bad("only_keys", "sorted and distinct");
        }
        if let Some(keys) = &self.keys {
            if keys.len() > MAX_KEYS {
                bad(
                    "keys",
                    &format!("at most {MAX_KEYS} keys: a longer list is several runs"),
                );
            }
            if keys.iter().any(String::is_empty) {
                bad("keys", "no key is empty");
            }
        }
        if let Some(s) = &self.shard
            && (s.index >= s.count || !valid_shards(&s.parent, s.count))
        {
            bad(
                "shard",
                &format!("an index below a count of 1 to {MAX_SHARDS}, of a valid parent run"),
            );
        }
        if let Some(n) = self.shards {
            if !valid_shards(&self.run, n) {
                bad(
                    "shards",
                    &format!(
                        "1 to {MAX_SHARDS} shards, of a run id of at most {MAX_PARENT_RUN} \
                         characters"
                    ),
                );
            }
            if self.shard.is_some() {
                bad(
                    "shards",
                    "a shard is not split again: shards or shard, not both",
                );
            }
            if n > 1 {
                if self.resume.is_some() {
                    bad(
                        "resume",
                        "a sharded run continues each shard by resumes, not resume",
                    );
                }
                let n = u64::from(n);
                if self.max_bytes.is_some_and(|b| b < n) {
                    bad("max_bytes", "at least one byte for each shard");
                }
                if self.max_writes.is_some_and(|w| w < n) {
                    bad("max_writes", "at least one write for each shard");
                }
            }
        }
        if let Some(r) = &self.resumes
            && (self.shards.is_none_or(|n| n <= 1 || r.len() != n as usize))
        {
            bad("resumes", "one resume for each of its shards");
        }
        if self.scan {
            // A scan counts the whole source once: nothing that picks, splits or continues.
            let refused: [(&str, bool); 9] = [
                ("dry_run", self.dry_run),
                ("shards", self.shard_count() > 1),
                ("shard", self.shard.is_some()),
                ("keys", self.keys.is_some()),
                ("only_keys", self.only_keys.is_some()),
                ("only_over", self.only_over.is_some()),
                ("resume", self.resume.is_some() || self.resumes.is_some()),
                ("revalidate", self.revalidate),
                ("reopen_kept_archives", !self.reopen_kept_archives.is_off()),
            ];
            for (at, set) in refused {
                if set {
                    bad(
                        at,
                        "a scan lists the whole source once and writes nothing: not with this",
                    );
                }
            }
        }
        if self.missing {
            // A missing scan lists and looks up, and reads nothing.
            let refused: [(&str, bool); 7] = [
                ("dry_run", self.dry_run),
                ("scan", self.scan),
                ("keys", self.keys.is_some()),
                ("only_keys", self.only_keys.is_some()),
                ("only_over", self.only_over.is_some()),
                ("revalidate", self.revalidate),
                ("reopen_kept_archives", !self.reopen_kept_archives.is_off()),
            ];
            for (at, set) in refused {
                if set {
                    bad(
                        at,
                        "a missing scan lists, looks up and reads nothing: not with this",
                    );
                }
            }
        }
        if !self.seen_in.is_empty() && !self.missing {
            bad(
                "seen_in",
                "only a missing scan counts other buckets' sightings",
            );
        }
        if self.seen_in.len() > MAX_SEEN_IN {
            bad("seen_in", "at most 8 buckets");
        }
        if self
            .seen_in
            .iter()
            .any(|s| s.account.is_empty() || s.bucket.is_empty())
        {
            bad("seen_in", "each an account and a bucket");
        }
        if self.max_minutes == Some(0) {
            bad("max_minutes", "more than none");
        }
        if self.max_bytes == Some(0) {
            bad("max_bytes", "more than none");
        }
        if self.max_writes == Some(0) {
            bad("max_writes", "more than none");
        }
        out.extend(self.limits.check().under("limits"));
        out
    }
}

fn job_problem(at: &str, msg: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::JOB, msg).at_path(at))
}
