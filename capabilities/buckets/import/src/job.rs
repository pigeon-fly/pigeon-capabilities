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

/// The job (`job.json`). On the wire: `{"space", "run", "source", "bucket", "max_minutes"}`,
/// and `retry_of` for a retry (never written otherwise, so a first run's job reads and digests
/// as before).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobSpec {
    /// The space whose bucket it fills.
    pub space: String,
    /// The run's id: 1 to 96 of `a-z`, `0-9` and `-`.
    pub run: String,
    pub source: SourceSpec,
    /// The temporary bucket, created by the run (`name::temp_bucket`, named when the job is
    /// proposed): `<space>-temp-…`. For a retry, the bucket the earlier run created.
    pub bucket: String,
    /// The approved time, from the run's start: the bucket token lasts it at most, and a job
    /// not completed by then is aborted.
    pub max_minutes: u64,
    /// A retry: the run whose temporary bucket (`bucket`) this run fills again. Its bucket is
    /// not created but checked (it exists, and the host kept that run of this space with that
    /// bucket); Super Slurper never overwrites, so only what is missing is copied. None for a
    /// first run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_of: Option<String>,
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
    /// A retry of this job's run under run id `run`: the same source and temporary bucket,
    /// for `max_minutes` (this job's when none), continuing this run (`retry_of`).
    pub fn retry(&self, run: &str, max_minutes: Option<u64>) -> JobSpec {
        JobSpec {
            run: run.to_owned(),
            max_minutes: max_minutes.unwrap_or(self.max_minutes),
            retry_of: Some(self.run.clone()),
            ..self.clone()
        }
    }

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
        if let Some(of) = &self.retry_of {
            if !valid_run(of) {
                bad(
                    "retry_of",
                    "the run retried is a run id: 1 to 96 of a-z, 0-9 and -".into(),
                );
            } else if *of == self.run {
                bad(
                    "retry_of",
                    "a retry has a run id of its own, not the run it retries".into(),
                );
            }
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

    /// A first run's job is written, and so digested, exactly as before `retry_of` was: an
    /// approval of one made by an earlier version holds.
    #[test]
    fn a_first_run_s_job_is_written_as_before() {
        let written = serde_json::to_string(&job()).expect("json");
        assert_eq!(
            written,
            "{\"space\":\"home-a\",\"run\":\"20261213-import-home-a-photos-a-0a1b2c\",\
             \"source\":{\"account\":\"backblaze:home-a\",\
             \"endpoint\":\"https://s3.eu-central-003.backblazeb2.com\",\
             \"region\":\"eu-central-003\",\"bucket\":\"photos-a\"},\
             \"bucket\":\"home-a-temp-photos-a-2026-12-13\",\"max_minutes\":2880}"
        );
        assert_eq!(job().retry_of, None);
        let before: serde_json::Value = serde_json::from_str(&written).expect("json");
        let to = || pigeon_kit::address::Address::new("home-a", crate::NAME, "start");
        let typed = pigeon_kit::change::Subject::typed(to(), &job()).expect("subject");
        let raw = pigeon_kit::change::Subject::new(to(), before);
        assert_eq!(typed.digest(), raw.digest());
        assert_eq!(
            typed.digest().to_string(),
            "v1:f72cc217754f3bdf709dfba6966d73d0019ff78c6a5d0f9f8c53da1dc4585406"
        );
    }

    #[test]
    fn a_retry_fills_the_same_bucket_under_a_run_of_its_own() {
        let first = job();
        let r = first.retry("20261221-import-photos-a-d4e5f6", None);
        assert_eq!(r.retry_of.as_deref(), Some(first.run.as_str()));
        assert_eq!((&r.bucket, &r.source), (&first.bucket, &first.source));
        assert_eq!(r.max_minutes, first.max_minutes);
        assert!(r.check().is_empty(), "{}", r.check());
        assert_eq!(
            serde_json::to_value(&r).expect("json")["retry_of"],
            first.run.as_str()
        );
        assert_eq!(first.retry("r2", Some(60)).max_minutes, 60);
        // Its own run id, a valid one, and a bucket of the space.
        let codes = |j: &JobSpec| -> Vec<String> {
            j.check()
                .iter()
                .filter_map(|p| match &p.at {
                    Some(pigeon_kit::Location::Path(p)) => Some(p.clone()),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(codes(&first.retry(&first.run, None)), ["retry_of"]);
        let mut bad = r.clone();
        bad.retry_of = Some("Run 1".into());
        assert_eq!(codes(&bad), ["retry_of"]);
        let mut other = r;
        other.bucket = "home-b-temp-photos-a-2026-12-13".into();
        assert_eq!(codes(&other), ["bucket"]);
    }

    #[test]
    fn a_job_takes_no_unknown_field() {
        let mut v = serde_json::to_value(job()).expect("json");
        v["overwrite"] = json!(true);
        assert!(serde_json::from_value::<JobSpec>(v).is_err());
    }
}
