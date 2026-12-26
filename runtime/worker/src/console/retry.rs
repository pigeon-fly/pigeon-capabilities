//! An ended run's failures, and their retry (0.22.1; `web.console::host::imports`'s
//! [`RUN_FAILURES`] and [`RUN_RETRY`]): for the owner's session and a proposer key alike.
//!
//! **Failures** read, for the run and each of its shards, its failures parts
//! (`content.manifest::failures_key`: every failure, written as the run flushed); a run from
//! before them answers its report's, at most `content.manifest::LIST_CAP`, and says the list
//! is not `complete`. Only the keys, their sizes and the problems are answered: never an
//! object's bytes, nor anything else of the report. A zip's member's failure is its zip's key.
//!
//! **Retry** proposes runs reading exactly those keys (a missing scan's: its missing keys,
//! `content.manifest::missing_key`), with the run's source and archive settings, its approved
//! minutes (60 unless asked) and shards (none unless asked), each of at most
//! `buckets.hydrate::MAX_KEYS` keys (`-p1`, `-p2` … after one new run id when there are more).
//! A request proposes one part (`part`, from 1; 0.22.2) and answers how many `parts` there are.
//! Only proposals: each takes the passkey of whoever approves this space's writes.

use futures_util::stream::{self, StreamExt as _};
use pigeon_buckets_hydrate::{JobSpec, MAX_KEYS};
use pigeon_kit::Env;
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::console::WriteSubmission;
use pigeon_runtime_transport::imports;
use pigeon_web_console::host::imports::manifest::{self, Failure, Report};
use pigeon_web_console::host::imports::{self as view, FailedKey, Failures, RetryAsk, RunAsk};
use serde_json::{Value, json};

use super::index;
use super::writes::import_start::Queued;
use super::{Console, Reply, Req, internal, parse};
use crate::store::{Store, get_json};

pub use view::{RUN_FAILURES, RUN_RETRY};

/// What one run (a shard, or a run of none) wrote of its failures.
struct RunFailures {
    failures: Vec<FailedKey>,
    counted: u64,
    complete: bool,
}

/// The jobs of a retry of `keys` (sorted, distinct) after run `of`'s job: its source,
/// destination and archive settings; `minutes` approved (60 unless given); `shards` when more
/// than one. More than [`MAX_KEYS`] are several jobs, their run ids `<run>-p1`, `-p2` …
pub fn retry_jobs(
    of: &JobSpec,
    keys: &[String],
    minutes: Option<u64>,
    shards: Option<u32>,
    env: &Env,
) -> Result<Vec<JobSpec>, String> {
    let (account, bucket) = of.source.account_bucket();
    let run = manifest::new_run(env, account, bucket);
    let chunks: Vec<&[String]> = keys.chunks(MAX_KEYS).collect();
    let many = chunks.len() > 1;
    chunks
        .into_iter()
        .enumerate()
        .map(|(i, chunk)| {
            let job = JobSpec {
                run: if many {
                    format!("{run}-p{}", i + 1)
                } else {
                    run.clone()
                },
                keys: Some(chunk.to_vec()),
                max_minutes: Some(minutes.unwrap_or(60)),
                shards: shards.filter(|n| *n > 1),
                max_bytes: None,
                max_writes: None,
                resume: None,
                resumes: None,
                shard: None,
                only_keys: None,
                only_over: None,
                scan: false,
                missing: false,
                seen_in: Vec::new(),
                revalidate: false,
                ..of.clone()
            };
            imports::start_subject(&job)?;
            Ok(job)
        })
        .collect()
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// [`RUN_FAILURES`]: run `{run}`'s failed keys.
    pub(super) async fn run_failures(&self, req: &Req<'_>) -> Result<Reply, Reply> {
        let ask: RunAsk = parse(req.body)?;
        let q = self.kept_run(&ask.run).await?;
        let f = self.failures_of(&q).await?;
        Ok(Reply::json(200, json!(f)))
    }

    /// Run `q`'s failures: its own, or its shards' together.
    pub async fn failures_of(&self, q: &Queued) -> Result<Failures, Reply> {
        let runs = self.runs_of(q);
        let mut all = Vec::new();
        let mut counted = 0;
        let mut complete = true;
        for r in &runs {
            let f = self.failures_of_run(r).await?;
            all.extend(f.failures);
            counted += f.counted;
            complete &= f.complete;
        }
        let failures = view::distinct_failures(all);
        Ok(Failures {
            run: q.run.clone(),
            listed: failures.len() as u64,
            failures,
            counted,
            complete,
        })
    }

    /// The run's own id, or its shards'.
    fn runs_of(&self, q: &Queued) -> Vec<String> {
        let shards = q.shard_runs();
        if shards.is_empty() {
            vec![q.run.clone()]
        } else {
            shards
        }
    }

    /// One run's failures: its failures parts, else its report's.
    async fn failures_of_run(&self, run: &str) -> Result<RunFailures, Reply> {
        let content = self.content.ok_or_else(|| {
            Reply::error(
                409,
                "the content bucket is not bound to this Worker: the run's failures are not read",
            )
        })?;
        let report = get_json::<S, Report>(content, &manifest::report_key(run))
            .await
            .map_err(internal)?
            .map(|(r, _)| r);
        let parts: Vec<Vec<Failure>> = self.parts(&manifest::failures_prefix(run)).await?;
        if !parts.is_empty() {
            let failures: Vec<Failure> = parts.into_iter().flatten().collect();
            let counted = report
                .as_ref()
                .map_or(failures.len() as u64, |r| r.counters.failed);
            return Ok(RunFailures {
                failures,
                counted,
                complete: report.is_some(),
            });
        }
        Ok(match report {
            Some(r) => RunFailures {
                complete: r.counters.failed <= r.failures.len() as u64,
                counted: r.counters.failed,
                failures: r.failures.iter().map(Failure::of).collect(),
            },
            None => RunFailures {
                failures: Vec::new(),
                counted: 0,
                complete: false,
            },
        })
    }

    /// The parts under `prefix` in the content bucket, in order, each a JSON array of `T`.
    async fn parts<T: serde::de::DeserializeOwned>(
        &self,
        prefix: &str,
    ) -> Result<Vec<Vec<T>>, Reply> {
        let Some(content) = self.content else {
            return Ok(Vec::new());
        };
        let mut keys: Vec<String> = content
            .list(prefix)
            .await
            .map_err(internal)?
            .into_iter()
            .map(|l| l.key)
            .filter(|k| k.ends_with(".json"))
            .collect();
        keys.sort();
        let read: Vec<Result<Option<Vec<T>>, String>> = stream::iter(&keys)
            .map(|k| async move {
                get_json::<S, Vec<T>>(content, k)
                    .await
                    .map(|g| g.map(|(v, _)| v))
            })
            .buffered(index::PARALLEL)
            .collect()
            .await;
        let mut out = Vec::new();
        for r in read {
            if let Some(v) = r.map_err(internal)? {
                out.push(v);
            }
        }
        Ok(out)
    }

    /// A missing scan's missing keys, its shards' together.
    async fn missing_of(&self, q: &Queued) -> Result<Vec<String>, Reply> {
        let mut out = Vec::new();
        for r in self.runs_of(q) {
            let parts: Vec<Vec<String>> = self.parts(&manifest::missing_prefix(&r)).await?;
            out.extend(parts.into_iter().flatten());
        }
        Ok(out)
    }

    /// A kept run (not a shard), by id.
    async fn kept_run(&self, run: &str) -> Result<Queued, Reply> {
        if !manifest::valid_run(run) {
            return Err(Reply::error(422, "a run id is 1 to 96 of a-z, 0-9 and -"));
        }
        get_json::<S, Queued>(self.state, &super::writes::run_key(run))
            .await
            .map_err(internal)?
            .map(|(q, _)| q)
            .ok_or_else(|| Reply::error(404, format!("no run {run} is kept here")))
    }

    /// [`RUN_RETRY`]: proposes, as `by`, runs of run `{run}`'s failed keys (a missing scan's:
    /// its missing keys). Answers each proposal with its run and keys, and whether the keys
    /// were every one (`complete`).
    pub(super) async fn run_retry(
        &self,
        by: &str,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let ask: RetryAsk = parse(req.body)?;
        let q = self.kept_run(&ask.run).await?;
        if view::moving(&q.status) {
            return Err(Reply::error(
                409,
                format!("run {} is {}: it is retried once it ends", q.run, q.status),
            ));
        }
        if q.job.scan {
            return Err(Reply::error(
                409,
                format!("run {} is a scan: it read nothing", q.run),
            ));
        }
        let (mut keys, complete, what) = if q.job.missing {
            (self.missing_of(&q).await?, true, "missing keys")
        } else {
            let f = self.failures_of(&q).await?;
            (
                f.failures.into_iter().map(|f| f.key).collect(),
                f.complete,
                "failed keys",
            )
        };
        let prefix = q.job.source.prefix();
        keys.retain(|k| !k.is_empty() && k.starts_with(prefix));
        keys.sort();
        keys.dedup();
        if keys.is_empty() {
            return Err(Reply::error(
                409,
                format!("run {} lists no {what} to read again", q.run),
            ));
        }
        let jobs = retry_jobs(&q.job, &keys, ask.minutes, ask.shards, env)
            .map_err(|e| Reply::error(422, e))?;
        // One part a request (0.22.2): two 10,000-key proposals in one request passed the
        // Worker's limits, the first filed and the rest not.
        let parts = jobs.len();
        let part = ask.part.unwrap_or(1) as usize;
        if part == 0 || part > parts {
            return Err(Reply::error(
                422,
                format!(
                    "run {}'s {what} are {parts} part(s) of at most {MAX_KEYS}: part {part} is none",
                    q.run
                ),
            ));
        }
        let mut proposals = Vec::new();
        for job in &jobs[part - 1..part] {
            let n = job.keys.as_ref().map_or(0, Vec::len);
            let subject = imports::start_subject(job).map_err(|e| Reply::error(422, e))?;
            let reason = if ask.reason.trim().is_empty() {
                format!("read the {n} {what} of run {} again", q.run)
            } else {
                ask.reason.clone()
            };
            let r = self
                .file_write(
                    by,
                    WriteSubmission {
                        subject,
                        reason,
                        also: Vec::new(),
                    },
                    env,
                )
                .await?;
            let Reply::Json { body, .. } = r else {
                return Err(internal("a proposal was not answered"));
            };
            let mut p: Value = body;
            p["run"] = json!(job.run);
            p["keys"] = json!(n);
            proposals.push(p);
        }
        Ok(Reply::json(
            200,
            json!({
                "ok": true,
                "run": q.run,
                "missing": q.job.missing,
                "keys": keys.len(),
                "complete": complete,
                "parts": parts,
                "part": part,
                "proposals": proposals,
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn job() -> JobSpec {
        serde_json::from_value(json!({
            "run": "20261204-backblaze-home-a-photos-a-0a1b2c", "space": "home-a",
            "source": {"kind": "s3", "account": "backblaze:home-a",
              "endpoint": "https://s3.example.test", "region": "us-west-004",
              "bucket": "photos-a", "prefix": "2024/"},
            "dest": {"endpoint": "https://00000000000000000000000000000001.r2.cloudflarestorage.com",
              "bucket": "home-a-data"},
            "keep_archives": false, "shards": 4, "max_bytes": 100, "only_over": 5,
            "resumes": [], "max_minutes": 600
        }))
        .unwrap()
    }

    /// A retry keeps the run's source and archive settings, reads exactly the keys, for the
    /// minutes and shards asked, and past `MAX_KEYS` is several runs.
    #[test]
    fn a_retry_reads_exactly_the_keys_with_the_run_s_settings() {
        let env = Env::test();
        let keys: Vec<String> = (0..3).map(|i| format!("2024/{i}.jpg")).collect();
        let jobs = retry_jobs(&job(), &keys, None, None, &env).unwrap();
        assert_eq!(jobs.len(), 1);
        let j = &jobs[0];
        assert_eq!(j.keys.as_deref(), Some(keys.as_slice()));
        assert!(!j.keep_archives);
        assert_eq!(j.source, job().source);
        assert_eq!(
            (j.max_minutes, j.shards, j.max_bytes),
            (Some(60), None, None)
        );
        assert!(j.only_over.is_none() && j.resumes.is_none());
        assert_ne!(j.run, job().run);
        let two = retry_jobs(&job(), &keys, Some(30), Some(4), &env).unwrap();
        assert_eq!((two[0].max_minutes, two[0].shards), (Some(30), Some(4)));

        let many: Vec<String> = (0..MAX_KEYS + 5).map(|i| format!("2024/{i:06}")).collect();
        let jobs = retry_jobs(&job(), &many, None, None, &env).unwrap();
        assert_eq!(jobs.len(), 2);
        assert!(jobs[0].run.ends_with("-p1") && jobs[1].run.ends_with("-p2"));
        assert_eq!(jobs[0].keys.as_ref().unwrap().len(), MAX_KEYS);
        assert_eq!(jobs[1].keys.as_ref().unwrap().len(), 5);
    }
}
