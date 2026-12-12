//! The job a person approves (`start`): where to copy from, into which temporary bucket, and
//! for how long. Never a secret: the source's keys are the space's, the target's are minted.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::name::{temp_prefix, valid_bucket};
use crate::slurper::https;

/// The longest a job may be approved for: 7 days (a bucket token's longest life,
/// `cloud.tokens::BUCKET_TTL_MAX_MS`).
pub const MAX_MINUTES: u64 = 7 * 24 * 60;

/// The source: an S3-compatible bucket (Super Slurper's vendor `s3`; Backblaze B2 by its S3
/// endpoint).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceSpec {
    /// The space's source account its keys are kept under (such as `backblaze:home-a`).
    pub account: String,
    /// The S3 endpoint, `https://` (such as `https://s3.eu-central-003.backblazeb2.com`).
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    pub bucket: String,
    /// Only keys under it; none is the whole bucket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
}

/// The job (`job.json`). On the wire: `{"space", "run", "source", "bucket", "max_minutes"}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobSpec {
    /// The space whose bucket it fills.
    pub space: String,
    /// The run's id: 1 to 96 of `a-z`, `0-9` and `-`.
    pub run: String,
    pub source: SourceSpec,
    /// The temporary bucket, created by the run (`name::temp_bucket`, named when the job is
    /// proposed): `<space>-temp-…`.
    pub bucket: String,
    /// The approved time, from the run's start: the bucket token lasts it at most, and a job
    /// not completed by then is aborted.
    pub max_minutes: u64,
}

/// Whether `run` is a run id: 1 to 96 of `a-z`, `0-9` and `-`.
pub fn valid_run(run: &str) -> bool {
    !run.is_empty()
        && run.len() <= 96
        && run
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl JobSpec {
    /// The approved time in milliseconds.
    pub fn max_ms(&self) -> i64 {
        i64::try_from(self.max_minutes.saturating_mul(60_000)).unwrap_or(i64::MAX)
    }

    /// What is wrong with it (`buckets.import.job`).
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
        let s = &self.source;
        if s.account.is_empty() {
            bad("source.account", "the source's account is named".into());
        }
        if !https(&s.endpoint) {
            bad(
                "source.endpoint",
                format!("`{}` is not an https:// endpoint", s.endpoint),
            );
        }
        if s.bucket.is_empty() || s.bucket.len() > 255 || s.bucket.contains('/') {
            bad(
                "source.bucket",
                format!("`{}` is not a bucket's name", s.bucket),
            );
        }
        if s.region.as_deref().is_some_and(str::is_empty) {
            bad("source.region", "a region, when given, is named".into());
        }
        if s.prefix.as_deref().is_some_and(str::is_empty) {
            bad("source.prefix", "a prefix, when given, is not empty".into());
        }
        let prefix = temp_prefix(&self.space);
        if !valid_bucket(&self.bucket) || !self.bucket.starts_with(&prefix) {
            bad(
                "bucket",
                format!(
                    "`{}` is not a temporary bucket of the space: an R2 name starting `{prefix}`",
                    self.bucket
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
            "run": "20261213-import-home-a-photos-a-0a1b2c",
            "source": {
                "account": "backblaze:home-a",
                "endpoint": "https://s3.eu-central-003.backblazeb2.com",
                "region": "eu-central-003",
                "bucket": "photos-a"
            },
            "bucket": "home-a-temp-photos-a-2026-12-13",
            "max_minutes": 2880
        }))
        .expect("a job")
    }

    #[test]
    fn a_good_job() {
        let j = job();
        assert!(j.check().is_empty(), "{}", j.check());
        assert_eq!(j.max_ms(), 2880 * 60_000);
    }

    #[test]
    fn what_is_wrong_is_said_where() {
        let at = |j: &JobSpec| -> Vec<String> {
            j.check()
                .iter()
                .filter_map(|p| match &p.at {
                    Some(pigeon_kit::Location::Path(p)) => Some(p.clone()),
                    _ => None,
                })
                .collect()
        };
        let mut j = job();
        j.space = String::new();
        j.run = "Run 1".into();
        j.source.account = String::new();
        j.source.endpoint = "http://s3.example.test".into();
        j.source.bucket = "a/b".into();
        j.source.region = Some(String::new());
        j.source.prefix = Some(String::new());
        j.max_minutes = 0;
        assert_eq!(
            at(&j),
            [
                "space",
                "run",
                "source.account",
                "source.endpoint",
                "source.bucket",
                "source.region",
                "source.prefix",
                "bucket",
                "max_minutes"
            ]
        );
        let mut j = job();
        j.bucket = "home-b-temp-photos-a-2026-12-13".into();
        assert_eq!(at(&j), ["bucket"]);
        j.bucket = "home-a-temp-Photos".into();
        assert_eq!(at(&j), ["bucket"]);
        let mut j = job();
        j.max_minutes = MAX_MINUTES + 1;
        assert_eq!(at(&j), ["max_minutes"]);
        j.max_minutes = MAX_MINUTES;
        assert!(at(&j).is_empty());
    }

    #[test]
    fn a_job_takes_no_unknown_field() {
        let mut v = serde_json::to_value(job()).expect("json");
        v["overwrite"] = json!(true);
        assert!(serde_json::from_value::<JobSpec>(v).is_err());
    }
}
