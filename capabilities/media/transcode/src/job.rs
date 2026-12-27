//! The job a person approves (`start`): which kinds of file, with which container image, for how
//! long, and at most how many files and bytes.

use pigeon_content::{Kind, valid_sha256};
use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// The longest a job may be approved for: 7 days.
pub const MAX_MINUTES: u64 = 7 * 24 * 60;
/// Most shards of one run: each has a container of its own.
pub const MAX_SHARDS: u32 = 16;
/// Longest parent run id, so every shard's (`<parent>-s15`) is a run id.
pub const MAX_PARENT_RUN: usize = 88;

/// One shard of a run: the files whose [`shard_of`] is `index` of `count`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shard {
    pub index: u32,
    pub count: u32,
    /// The approved run it belongs to.
    pub parent: String,
}

/// Where a stopped run left off: the last source it decided. One that continues it begins after.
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
    /// The space whose files it reads and whose bucket it writes to.
    pub space: String,
    /// The run's id ([`new_run`]).
    pub run: String,
    /// The container image the tools run in, by its digest: `sha256:<64>`. Every record names it.
    pub image: String,
    /// Which of `video`, `audio` and `image`.
    pub kinds: Vec<Kind>,
    /// Look only: say what would be made. It starts no container and writes nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    /// The approved time, from the run's start.
    pub max_minutes: u64,
    /// The most files it may take in hand; none is no bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_files: Option<u64>,
    /// The most bytes of source it may take in hand; none is no bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// Pass over larger files; none is no bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_size: Option<u64>,
    /// Run as this many shards (1 to [`MAX_SHARDS`]); none is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shards: Option<u32>,
    /// This run is one shard (set by [`JobSpec::shards`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard: Option<Shard>,
    /// The stopped run this one continues.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
    /// The stopped shards a sharded run continues, one by shard index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumes: Option<Vec<Resume>>,
}

/// Whether `run` is a run id: 1 to 96 of `a-z`, `0-9` and `-`.
pub fn valid_run(run: &str) -> bool {
    (1..=96).contains(&run.len())
        && run
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A new run id: `<YYYYMMDD>-transcode-<6 hex>`.
pub fn new_run(env: &Env) -> String {
    let day = env.day_utc().to_string().replace('-', "");
    let nonce = env.below("media.transcode.run", 1 << 24);
    format!("{day}-transcode-{nonce:06x}")
}

/// The shard of `count` that takes a source: its SHA-256's first 8 hex digits, modulo `count`.
pub fn shard_of(sha256: &str, count: u32) -> u32 {
    let head = sha256
        .get(..8)
        .and_then(|h| u32::from_str_radix(h, 16).ok());
    head.unwrap_or(0) % count.max(1)
}

/// Shard `index`'s part of an approved `total`: the parts add up to it.
pub fn split(total: u64, count: u32, index: u32) -> u64 {
    let n = u64::from(count.max(1));
    total / n + u64::from(u64::from(index) < total % n)
}

impl JobSpec {
    fn max_ms(&self) -> i64 {
        i64::try_from(self.max_minutes.saturating_mul(60_000)).unwrap_or(i64::MAX)
    }

    /// When the approved time ends for a run started at `started_ms`.
    pub fn deadline_ms(&self, started_ms: i64) -> i64 {
        started_ms.saturating_add(self.max_ms())
    }

    /// When it takes no other file or piece in hand: ten minutes or a tenth of the approved
    /// time before the end, whichever is less.
    pub fn stop_at_ms(&self, started_ms: i64) -> i64 {
        let margin = (self.max_ms() / 10).min(10 * 60_000);
        self.deadline_ms(started_ms).saturating_sub(margin)
    }

    /// Whether this run takes the source: its shard's.
    pub fn takes(&self, sha256: &str) -> bool {
        self.shard
            .as_ref()
            .is_none_or(|s| shard_of(sha256, s.count) == s.index)
    }

    pub fn shard_count(&self) -> u32 {
        self.shards.unwrap_or(1)
    }

    /// The jobs of its shards, each with its part of the files and bytes and the whole time.
    /// The job itself when it has one.
    pub fn split_up(&self) -> Result<Vec<JobSpec>, Problems> {
        self.check().into_result(())?;
        let count = self.shard_count();
        if count == 1 {
            return Ok(vec![self.clone()]);
        }
        Ok((0..count)
            .map(|index| JobSpec {
                run: format!("{}-s{index}", self.run),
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
                max_files: self.max_files.map(|n| split(n, count, index)),
                max_bytes: self.max_bytes.map(|n| split(n, count, index)),
                ..self.clone()
            })
            .collect())
    }

    /// What is wrong with it (`media.transcode.job`).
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
        if !self.image.strip_prefix("sha256:").is_some_and(valid_sha256) {
            bad(
                "image",
                "an image is named by its digest: sha256:<64>".into(),
            );
        }
        let media = |k: &Kind| matches!(k, Kind::Video | Kind::Audio | Kind::Image);
        if self.kinds.is_empty() || !self.kinds.iter().all(media) {
            bad("kinds", "one or more of video, audio and image".into());
        }
        if !(1..=MAX_MINUTES).contains(&self.max_minutes) {
            bad(
                "max_minutes",
                format!("a job is approved for 1 to {MAX_MINUTES} minutes"),
            );
        }
        let shards = self.shard_count();
        if !(1..=MAX_SHARDS).contains(&shards) {
            bad("shards", format!("1 to {MAX_SHARDS} shards"));
        }
        for (at, n) in [
            ("max_files", self.max_files),
            ("max_bytes", self.max_bytes),
            ("max_size", self.max_size),
        ] {
            // A shard's own part may be 0: it then takes nothing in hand.
            if n == Some(0) && self.shard.is_none() {
                bad(at, "a bound of 0 allows nothing".into());
            }
        }
        if shards > 1 && self.run.len() > MAX_PARENT_RUN {
            bad(
                "run",
                format!("a sharded run's id is at most {MAX_PARENT_RUN} long"),
            );
        }
        if shards > 1 && self.shard.is_some() {
            bad("shard", "a shard is not split again".into());
        }
        if let Some(s) = &self.shard
            && (!(1..=MAX_SHARDS).contains(&s.count) || s.index >= s.count)
        {
            bad("shard", "no such shard".into());
        }
        if self
            .resumes
            .as_ref()
            .is_some_and(|r| r.len() != shards as usize || shards == 1)
        {
            bad("resumes", "one for each shard of a sharded run".into());
        }
        let all = self.resume.iter().chain(self.resumes.iter().flatten());
        if all
            .filter_map(|r| r.after.as_deref())
            .any(|a| !valid_sha256(a))
        {
            bad("resume.after", "a source is named by its SHA-256".into());
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn job() -> JobSpec {
        JobSpec {
            space: "home-a".into(),
            run: "20261227-transcode-00000a".into(),
            image: format!("sha256:{}", "ab".repeat(32)),
            kinds: vec![Kind::Video, Kind::Audio, Kind::Image],
            dry_run: false,
            max_minutes: 600,
            max_files: None,
            max_bytes: None,
            max_size: None,
            shards: None,
            shard: None,
            resume: None,
            resumes: None,
        }
    }

    #[test]
    fn shards_share_the_files_and_add_up() {
        let whole = JobSpec {
            shards: Some(3),
            max_files: Some(500),
            max_bytes: Some(10),
            ..job()
        };
        let parts = whole.split_up().unwrap();
        assert_eq!(parts.iter().filter_map(|p| p.max_files).sum::<u64>(), 500);
        assert_eq!(parts.iter().filter_map(|p| p.max_bytes).sum::<u64>(), 10);
        for p in &parts {
            assert!(p.check().is_empty(), "{}", p.check());
        }
        for lead in ["00000000", "00000001", "ffffffff", "8a7b6c5d"] {
            let sha = format!("{lead}{}", "0".repeat(56));
            assert_eq!(parts.iter().filter(|p| p.takes(&sha)).count(), 1);
        }
    }

    #[test]
    fn a_job_nobody_could_approve_is_refused() {
        let bad = [
            JobSpec {
                space: String::new(),
                ..job()
            },
            JobSpec {
                run: "Not a run".into(),
                ..job()
            },
            JobSpec {
                image: "media:latest".into(),
                ..job()
            },
            JobSpec {
                kinds: vec![],
                ..job()
            },
            JobSpec {
                kinds: vec![Kind::Document],
                ..job()
            },
            JobSpec {
                max_minutes: 0,
                ..job()
            },
            JobSpec {
                max_minutes: MAX_MINUTES + 1,
                ..job()
            },
            JobSpec {
                max_files: Some(0),
                ..job()
            },
            JobSpec {
                shards: Some(17),
                ..job()
            },
            JobSpec {
                resumes: Some(vec![]),
                ..job()
            },
        ];
        for b in bad {
            assert!(b.check().codes().contains(&codes::JOB.as_str()), "{b:?}");
        }
        assert!(job().check().is_empty());
    }
}
