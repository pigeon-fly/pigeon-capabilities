//! A bucket import's start (plan.md S4), made one way for the console's card "Copy a bucket into
//! R2" and for `pigeon import start`: the `buckets.import` job the space's options describe,
//! and the `<space>:buckets.import.start` subject proposed.
//!
//! The source is the `buckets.import` selection's options, each one it leaves unset the
//! `buckets.hydrate` selection's of the same name (the source the space hydrates from); its
//! keys are always that selection's `key_id` and `secret` slots, read by the Worker, never
//! here. The temporary bucket is named for the day of the start (`buckets.import::temp_bucket`),
//! never one of `existing` (the temporary buckets of runs kept before).
//!
//! Pure: no I/O.

use pigeon_buckets_import::{DEFAULT_MINUTES, JobSpec, NAME, SourceSpec, sanitize, temp_bucket};
use pigeon_kit::Env;
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_spaces::Record;
use pigeon_web_console::host::copies::{CopyForm, SourceView};
use serde_json::{Map, Value};

/// The `buckets.hydrate` selection's name, whose source and keys a start falls back to.
pub const HYDRATE: &str = "buckets.hydrate";

/// A selection's options, when the record selects it.
type Options<'a> = Option<&'a Map<String, Value>>;

fn option<'a>(own: Options<'a>, hydrate: Options<'a>, name: &str) -> Option<&'a str> {
    let read = |m: Options<'a>| {
        m.and_then(|m| m.get(name))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    read(own).or_else(|| read(hydrate))
}

fn options(record: &Record) -> (Options<'_>, Options<'_>) {
    (
        record.selection(NAME).map(|s| &s.options),
        record.selection(HYDRATE).map(|s| &s.options),
    )
}

/// The source the record's options name, and the approved minutes they give a start.
pub fn source_of(record: &Record) -> Result<(SourceSpec, u64), String> {
    if record.selection(NAME).is_none() {
        return Err(format!(
            "the record selects no {NAME}: [capabilities.\"{NAME}\"] pin = \"^0.1\""
        ));
    }
    let (own, hydrate) = options(record);
    let need = |name: &str| {
        option(own, hydrate, name)
            .map(str::to_owned)
            .ok_or_else(|| {
                format!(
                    "no source {name}: set it in [capabilities.\"{NAME}\".options] or \
                 [capabilities.\"{HYDRATE}\".options]"
                )
            })
    };
    let source = SourceSpec {
        account: need("source")?,
        endpoint: need("endpoint")?,
        region: option(own, hydrate, "region").map(str::to_owned),
        bucket: need("bucket")?,
        prefix: option(own, hydrate, "prefix").map(str::to_owned),
    };
    let minutes = own
        .and_then(|m| m.get("max_minutes"))
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_MINUTES);
    Ok((source, minutes))
}

/// The start card's source, from the record's options.
pub fn source_view(record: &Record) -> Result<SourceView, String> {
    let (s, minutes) = source_of(record)?;
    Ok(SourceView {
        account: s.account,
        endpoint: s.endpoint,
        bucket: s.bucket,
        prefix: s.prefix.unwrap_or_default(),
        max_minutes: minutes,
    })
}

/// A new run id: `<YYYYMMDD>-import-<source bucket>-<6 hex>`, from the day and randomness of
/// `env`.
pub fn new_run(env: &Env, bucket: &str) -> String {
    let day = env.day_utc().to_string().replace('-', "");
    let nonce = env.below("buckets.import.run", 1 << 24);
    let mut b = sanitize(bucket);
    b.truncate(64);
    let b = b.trim_end_matches('-');
    format!("{day}-import-{b}-{nonce:06x}")
}

/// The job form `f` asks of `space`'s record: its source with `f`'s prefix (when given),
/// into a new temporary bucket not among `existing`, for `f`'s minutes or the options'.
pub fn start_job(
    record: &Record,
    f: &CopyForm,
    existing: &[String],
    env: &Env,
) -> Result<JobSpec, String> {
    let (mut source, minutes) = source_of(record)?;
    if let Some(p) = &f.prefix {
        source.prefix = Some(p.clone()).filter(|p| !p.is_empty());
    }
    let space = record.id.clone();
    let bucket = temp_bucket(&space, &source.bucket, env.day_utc(), existing)
        .map_err(|p| format!("the temporary bucket: {p}"))?;
    let job = JobSpec {
        run: new_run(env, &source.bucket),
        space,
        source,
        bucket,
        max_minutes: f.max_minutes.unwrap_or(minutes),
    };
    job.check()
        .into_result(())
        .map_err(|p| format!("the job: {p}"))?;
    Ok(job)
}

/// `<space>:buckets.import.start` with `job` as its change.
pub fn start_subject(job: &JobSpec) -> Result<Subject, String> {
    Subject::typed(Address::new(&job.space, NAME, "start"), job).map_err(|p| p.to_string())
}

/// The job and its subject, as the card's check and `pigeon import start` make them.
pub fn check_start(
    record: &Record,
    f: &CopyForm,
    existing: &[String],
    env: &Env,
) -> Result<(JobSpec, Subject), String> {
    let job = start_job(record, f, existing, env)?;
    let subject = start_subject(&job)?;
    Ok((job, subject))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const RECORD: &str = r#"
id = "home-a"
title = "home-a"
account = { kind = "home" }

[capabilities."buckets.hydrate"]
pin = "^0.5"

[capabilities."buckets.hydrate".options]
source = "backblaze:home-a"
endpoint = "https://s3.eu-central-003.backblazeb2.com"
region = "eu-central-003"
bucket = "photos-a"
key_id = "${SOURCE_KEY_ID}"
secret = "${SOURCE_SECRET}"

[capabilities."buckets.import"]
pin = "^0.1"

[capabilities."buckets.import".options]
prefix = "2024/"
max_minutes = 600
"#;

    fn record(text: &str) -> Record {
        pigeon_spaces::parse_file(".pigeon/space.toml", text).unwrap()
    }

    fn env() -> Env {
        Env::test().with_now(1_765_584_000_000)
    }

    #[test]
    fn a_start_takes_the_hydrate_source_and_its_own_options() {
        let r = record(RECORD);
        let (job, subject) = check_start(&r, &CopyForm::default(), &[], &env()).unwrap();
        assert_eq!(job.space, "home-a");
        assert_eq!(job.source.bucket, "photos-a");
        assert_eq!(job.source.region.as_deref(), Some("eu-central-003"));
        assert_eq!(job.source.prefix.as_deref(), Some("2024/"));
        assert_eq!(job.max_minutes, 600);
        assert_eq!(job.bucket, "home-a-temp-photos-a-2025-12-13");
        assert!(
            job.run.starts_with("20251213-import-photos-a-"),
            "{}",
            job.run
        );
        assert_eq!(subject.to.to_string(), "home-a:buckets.import.start");
        assert_eq!(subject.change_as::<JobSpec>().unwrap(), job);

        // The form's prefix and minutes win; a taken bucket is not given again.
        let f = CopyForm {
            prefix: Some(String::new()),
            max_minutes: Some(30),
            reason: String::new(),
        };
        let taken = vec!["home-a-temp-photos-a-2025-12-13".to_owned()];
        let job = start_job(&r, &f, &taken, &env()).unwrap();
        assert_eq!((job.source.prefix, job.max_minutes), (None, 30));
        assert_eq!(job.bucket, "home-a-temp-photos-a-2025-12-13-2");
    }

    #[test]
    fn a_start_without_a_selection_or_a_source_is_refused() {
        let none = record("id = \"home-a\"\ntitle = \"home-a\"\naccount = { kind = \"home\" }\n");
        let e = source_of(&none).unwrap_err();
        assert!(e.contains("selects no buckets.import"), "{e}");
        let bare = record(
            "id = \"home-a\"\ntitle = \"home-a\"\naccount = { kind = \"home\" }\n\
             [capabilities.\"buckets.import\"]\npin = \"^0.1\"\n",
        );
        let e = source_of(&bare).unwrap_err();
        assert!(e.contains("no source source"), "{e}");
        let f = CopyForm {
            max_minutes: Some(0),
            ..CopyForm::default()
        };
        assert!(start_job(&record(RECORD), &f, &[], &env()).is_err());
    }
}
