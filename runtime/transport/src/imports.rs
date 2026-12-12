//! A hosted import's start, made one way for the console's start form and for `pigeon hydrate
//! start` (plan.md B5, I2): the job the form describes, what `buckets.hydrate`'s `check`
//! answers for it, and the `buckets.hydrate.start` subject proposed.
//!
//! Both read the same fields (`web.console`'s [`StartForm`]: the selection's source, the
//! prefix, a dry run, the approved minutes, the size objects are skipped over and the archive
//! limits) and the same settings (the space, its Cloudflare account and its content bucket),
//! so a start proposed from a repository is the subject the console's form proposes for the
//! same fields. Only the run id differs between two calls: it is new each time
//! (`content.manifest::new_run`, from the date, the source and the [`Env`]'s randomness).
//!
//! Pure: no I/O. The console's Worker calls it with its own settings; the command line with the
//! repository's, and checks the job here before proposing it, as the Worker checks it again
//! when it is proposed.

use pigeon_buckets_hydrate::{DestSpec, JobSpec, R2Source, SourceSpec};
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::{Env, Pure as _};
use pigeon_spaces::host::HostSettings;
use pigeon_web_console::host::imports::{StartForm, manifest};
use serde_json::{Value, json};

/// The S3 endpoint of R2 in Cloudflare account `account`: where a hosted run writes.
pub fn r2_endpoint(account: &str) -> String {
    format!("https://{account}.r2.cloudflarestorage.com")
}

/// The job start form `f` describes for `space`: from its S3 source (or the imported bucket it
/// names, one of the settings' `[buckets] imported`) into the settings'
/// content bucket (the data bucket unless `[buckets] content` names one) in Cloudflare
/// account `account`, under a new run id. Objects over `skip_over_mib` MiB are not read; the
/// archive limits the form leaves empty keep the job's defaults; `shards` (plan.md T4) runs
/// it as that many shards stepped together, the count part of the job the passkey approves;
/// `scan` (plan.md V0) makes it a scan, which its check refuses as a dry run or in shards.
pub fn start_job(
    f: &StartForm,
    space: &str,
    account: &str,
    settings: &HostSettings,
    env: &Env,
) -> Result<JobSpec, String> {
    let bucket = settings
        .content_bucket()
        .ok_or("the settings name no data bucket ([buckets]) to import into")?;
    let source: SourceSpec = if f.imported.is_empty() {
        serde_json::from_value(json!({
            "kind": "s3",
            "account": f.account,
            "endpoint": f.endpoint,
            "region": f.region,
            "bucket": f.bucket,
            "prefix": f.prefix,
        }))
        .map_err(|e| format!("the source: {e}"))?
    } else {
        // One of the space's imported buckets (plan.md S2, S5), read through its binding.
        let bound = settings
            .buckets
            .as_ref()
            .is_some_and(|b| b.imported.contains(&f.imported));
        if !bound {
            return Err(format!(
                "{} is not one of the space's imported buckets ([buckets] imported)",
                f.imported
            ));
        }
        SourceSpec::R2(R2Source {
            account: format!("r2:{space}"),
            bucket: f.imported.clone(),
            prefix: f.prefix.clone(),
        })
    };
    let (source_account, source_bucket) = source.account_bucket();
    let run = manifest::new_run(env, source_account, source_bucket);
    let mut job = JobSpec {
        run,
        space: space.to_owned(),
        source,
        dest: DestSpec {
            endpoint: r2_endpoint(account),
            bucket: bucket.to_owned(),
        },
        dry_run: f.dry_run,
        max_minutes: f.max_minutes,
        skip_over: f.skip_over_mib.map(|m| m.saturating_mul(1 << 20)),
        // One shard is no shards: the job stays as it was before shards (plan.md T4).
        shards: f.shards.filter(|n| *n != 1),
        // A scan (plan.md V0): the source listed and counted, nothing read or written.
        scan: f.scan,
        ..JobSpec::default()
    };
    if let Some(d) = f.max_depth {
        job.limits.max_depth = d;
    }
    if let Some(n) = f.max_entries {
        job.limits.max_entries = n;
    }
    Ok(job)
}

/// `buckets.hydrate.start`'s subject for `job`, as its `start` tool makes it: the job checked.
pub fn start_subject(job: &JobSpec) -> Result<Subject, String> {
    job.check()
        .into_result(())
        .map_err(|p| format!("the job: {p}"))?;
    Subject::typed(
        Address::new(&job.space, pigeon_buckets_hydrate::NAME, "start"),
        job,
    )
    .map_err(|p| p.to_string())
}

/// What `buckets.hydrate`'s `check` answers for `job`: whether it picks up chosen keys, where
/// listing starts (`start_after`, a continued run) and when it stops itself if it started now
/// (`stop_at_ms`).
pub fn check_job(job: &JobSpec, env: &Env) -> Result<Value, String> {
    pigeon_buckets_hydrate::Tools::call(env, "check", &json!({ "job": job }))
        .map_err(|p| p.to_string())
}

/// The start form's job, what `check` answers for it, and its subject: what the console's
/// Check shows and its Propose files, and what `pigeon hydrate start` prints and proposes.
pub fn check_start(
    f: &StartForm,
    space: &str,
    account: &str,
    settings: &HostSettings,
    env: &Env,
) -> Result<(JobSpec, Value, Subject), String> {
    let job = start_job(f, space, account, settings, env)?;
    let answer = check_job(&job, env)?;
    let subject = start_subject(&job)?;
    Ok((job, answer, subject))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    const ACCOUNT: &str = "00000000000000000000000000000001";

    fn settings(content: Option<&str>) -> HostSettings {
        let mut s = HostSettings::parse(
            "host.toml",
            &format!(
                "runtime = \"0.8.1\"\naccount = \"{ACCOUNT}\"\n\
                 compatibility_date = \"2026-11-01\"\n[buckets]\npublic = \"home-a-site\"\n\
                 gated = \"home-a-gated\"\ndata = \"home-a-data\"\naudit = \"home-a-audit\"\n"
            ),
        )
        .expect("settings");
        if let Some(c) = content
            && let Some(b) = s.buckets.as_mut()
        {
            b.content = Some(c.to_owned());
        }
        s
    }

    fn form() -> StartForm {
        StartForm {
            account: "backblaze:home-a".into(),
            endpoint: "https://s3.example.test".into(),
            region: "us-west-004".into(),
            bucket: "photos-a".into(),
            prefix: "2024/".into(),
            dry_run: true,
            max_minutes: Some(30),
            skip_over_mib: Some(2),
            max_depth: Some(1),
            max_entries: Some(50),
            reason: "why".into(),
            shards: None,
            scan: false,
            ..StartForm::default()
        }
    }

    /// An imported bucket (plan.md S5) is read through its binding: an `r2` source; one the
    /// settings do not bind is refused.
    #[test]
    fn an_imported_bucket_is_an_r2_source() {
        let env = Env::test();
        let mut s = settings(None);
        s.buckets.as_mut().unwrap().imported = vec!["home-a-temp-photos-a-2026-12-13".into()];
        let f = StartForm {
            imported: "home-a-temp-photos-a-2026-12-13".into(),
            ..form()
        };
        let job = start_job(&f, "home-a", ACCOUNT, &s, &env).unwrap();
        assert_eq!(
            serde_json::to_value(&job.source).unwrap(),
            json!({"kind": "r2", "account": "r2:home-a",
                   "bucket": "home-a-temp-photos-a-2026-12-13", "prefix": "2024/"})
        );
        assert!(
            job.run.contains("-r2-home-a-home-a-temp-photos-a"),
            "{}",
            job.run
        );
        let e = start_job(&f, "home-a", ACCOUNT, &settings(None), &env).unwrap_err();
        assert!(e.contains("[buckets] imported"), "{e}");
    }

    /// The form's fields land where the job reads them; the run id is the date, the source
    /// and six hex digits; the destination is the account's R2 and the data bucket.
    #[test]
    fn the_form_s_fields_make_the_job() {
        let env = Env::test();
        let job = start_job(&form(), "home-a", ACCOUNT, &settings(None), &env).unwrap();
        assert_eq!(job.space, "home-a");
        assert_eq!(
            job.dest,
            DestSpec {
                endpoint: format!("https://{ACCOUNT}.r2.cloudflarestorage.com"),
                bucket: "home-a-data".into(),
            }
        );
        assert!(job.dry_run);
        assert_eq!(job.max_minutes, Some(30));
        assert_eq!(job.skip_over, Some(2 << 20));
        assert_eq!((job.limits.max_depth, job.limits.max_entries), (1, 50));
        assert!(
            job.run.contains("-backblaze-home-a-photos-a-"),
            "{}",
            job.run
        );
        assert_eq!(
            serde_json::to_value(&job.source).unwrap(),
            json!({"kind": "s3", "account": "backblaze:home-a",
                   "endpoint": "https://s3.example.test", "region": "us-west-004",
                   "bucket": "photos-a", "prefix": "2024/"})
        );
        // The same env, the same job: only the randomness makes the run id new.
        assert_eq!(
            start_job(&form(), "home-a", ACCOUNT, &settings(None), &env).unwrap(),
            job
        );
        // A content bucket the settings still name is the one written.
        let named = start_job(
            &form(),
            "home-a",
            ACCOUNT,
            &settings(Some("home-a-c")),
            &env,
        );
        assert_eq!(named.unwrap().dest.bucket, "home-a-c");
    }

    /// Empty archive limits keep the job's defaults; the check answers when it stops.
    #[test]
    fn the_check_says_when_it_stops_and_the_subject_is_the_start() {
        let env = Env::test();
        let f = StartForm {
            max_depth: None,
            max_entries: None,
            ..form()
        };
        let (job, answer, subject) =
            check_start(&f, "home-a", ACCOUNT, &settings(None), &env).unwrap();
        let d = JobSpec::default();
        assert_eq!(job.limits, d.limits);
        assert_eq!(answer["ok"], true);
        assert!(answer["stop_at_ms"].is_i64(), "{answer}");
        assert_eq!(subject.to.to_string(), "home-a:buckets.hydrate.start");
        assert_eq!(
            serde_json::from_value::<JobSpec>(subject.change.clone()).unwrap(),
            job
        );
        // A form with no source is refused by the job's own check.
        let empty = StartForm {
            bucket: String::new(),
            ..form()
        };
        assert!(check_start(&empty, "home-a", ACCOUNT, &settings(None), &env).is_err());
    }

    /// Shards are part of the job, so of its subject: the passkey approves the count. One
    /// shard is the job as before; more than eight is refused by the job's check.
    #[test]
    fn shards_are_in_the_subject() {
        let env = Env::test();
        let at = |n: Option<u32>| {
            check_start(
                &StartForm {
                    shards: n,
                    ..form()
                },
                "home-a",
                ACCOUNT,
                &settings(None),
                &env,
            )
        };
        let (job, _, subject) = at(Some(4)).unwrap();
        assert_eq!(job.shards, Some(4));
        assert_eq!(subject.change["shards"], 4);
        let (one, _, plain) = at(Some(1)).unwrap();
        assert_eq!(one.shards, None);
        assert_eq!(plain.digest(), at(None).unwrap().2.digest());
        assert_ne!(plain.digest(), subject.digest());
        assert!(at(Some(32)).is_ok());
        assert!(at(Some(33)).is_err());
    }

    /// A scan is part of the job, so of its subject (plan.md V0); a form without it keeps its
    /// subject's digest; a scan as a dry run or in shards is refused by the job's check.
    #[test]
    fn a_scan_is_in_the_subject_and_not_a_dry_run() {
        let env = Env::test();
        let at = |f: StartForm| check_start(&f, "home-a", ACCOUNT, &settings(None), &env);
        let live = StartForm {
            dry_run: false,
            ..form()
        };
        let (job, answer, subject) = at(StartForm {
            scan: true,
            ..live.clone()
        })
        .unwrap();
        assert!(job.scan);
        assert_eq!(subject.change["scan"], true);
        assert_eq!(answer["scan"], true);
        let (_, _, plain) = at(live.clone()).unwrap();
        assert!(plain.change.get("scan").is_none());
        assert!(
            at(StartForm {
                scan: true,
                ..form()
            })
            .is_err()
        );
        assert!(
            at(StartForm {
                scan: true,
                shards: Some(4),
                ..live
            })
            .is_err()
        );
    }
}
