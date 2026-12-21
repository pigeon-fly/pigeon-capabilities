//! A bucket import's start (plan.md S4), made one way for the console's card "Copy a bucket into
//! R2" and for `pigeon import start`: the `buckets.import` job the space's options describe,
//! and the `<space>:buckets.import.start` subject proposed.
//!
//! The source is the `buckets.import` selection's options, each one it leaves unset the
//! `buckets.hydrate` selection's of the same name (the source the space hydrates from), unless
//! that selection reads an imported bucket (`imported`). Its keys are the Worker secrets its own
//! `key_id` and `secret` options name, else the `buckets.hydrate` selection's
//! ([`source_secrets`]), read by the Worker, never here. The temporary bucket is named for the day of the start (`buckets.import::temp_bucket`),
//! never one of `existing` (the temporary buckets of runs kept before).
//!
//! A **retry** ([`check_retry`], `pigeon import retry` and the run view's Retry into this
//! bucket) is made from an ended run's job instead: the same source and temporary bucket,
//! under a new run id, with `retry_of` naming that run.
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

/// The `buckets.import` selection's options, and the `buckets.hydrate` selection's when it
/// names an S3 source (not an imported bucket, whose options are not a source to copy).
fn options(record: &Record) -> (Options<'_>, Options<'_>) {
    (
        record.selection(NAME).map(|s| &s.options),
        record
            .selection(HYDRATE)
            .map(|s| &s.options)
            .filter(|o| !o.contains_key("imported")),
    )
}

/// The names of the Worker secrets holding the source's key, by option (`key_id`, `secret`):
/// the `buckets.import` selection's own when it names either, else the `buckets.hydrate`
/// selection's. Refused when only one is named, or one is the Worker's own
/// (`spaces.host::RESERVED_SECRETS`, such as `MINT_KEY`), which never leaves the Worker.
pub fn source_secrets(record: &Record) -> Result<Vec<(&'static str, String)>, String> {
    const SLOTS: [&str; 2] = ["key_id", "secret"];
    let own = record.selection(NAME).map(|s| &s.options);
    let named = |m: &Map<String, Value>| -> Vec<(&'static str, String)> {
        SLOTS
            .iter()
            .filter_map(|k| {
                pigeon_spaces::record::placeholder(m.get(*k)?).map(|n| (*k, n.to_owned()))
            })
            .collect()
    };
    let (names, whose) = match own.map(named).filter(|n| !n.is_empty()) {
        Some(n) => (n, NAME),
        None => (pigeon_spaces_host::hydrate_secrets(record), HYDRATE),
    };
    if names.len() != SLOTS.len() {
        return Err(format!(
            "the {whose} selection's key_id and secret options, as \"${{NAME}}\""
        ));
    }
    if let Some((_, n)) = names
        .iter()
        .find(|(_, n)| pigeon_spaces_host::RESERVED_SECRETS.contains(&n.as_str()))
    {
        return Err(format!(
            "${{{n}}} is the Worker's own: a source key needs its own secret"
        ));
    }
    Ok(names)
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
        retry_of: None,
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

/// Whether a run kept with `status` has ended, and so may be retried.
pub fn ended(status: &str) -> bool {
    matches!(status, "done" | "failed" | "aborted")
}

/// A retry of run `earlier` (its job, kept with `status`): the same source and temporary
/// bucket under a new run id, for `max_minutes` (the earlier job's when none), and its
/// subject. Refused unless the run has ended.
pub fn check_retry(
    earlier: &JobSpec,
    status: &str,
    max_minutes: Option<u64>,
    env: &Env,
) -> Result<(JobSpec, Subject), String> {
    if !ended(status) {
        return Err(format!(
            "run {} is {status}: only an ended run is retried",
            earlier.run
        ));
    }
    let mut run = new_run(env, &earlier.source.bucket);
    if run == earlier.run {
        run.push_str("-2");
    }
    let job = earlier.retry(&run, max_minutes);
    job.check()
        .into_result(())
        .map_err(|p| format!("the retry: {p}"))?;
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
endpoint = "https://s3.eu-central-003.example.test"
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
    fn a_retry_fills_an_ended_run_s_bucket_under_a_new_run() {
        let r = record(RECORD);
        let (first, _) = check_start(&r, &CopyForm::default(), &[], &env()).unwrap();
        let later = Env::test().with_now(1_765_584_000_000 + 8 * 86_400_000);
        let (job, subject) = check_retry(&first, "failed", None, &later).unwrap();
        assert_eq!(job.retry_of.as_deref(), Some(first.run.as_str()));
        assert_eq!((&job.bucket, &job.source), (&first.bucket, &first.source));
        assert_ne!(job.run, first.run);
        assert!(
            job.run.starts_with("20251221-import-photos-a-"),
            "{}",
            job.run
        );
        assert_eq!(job.max_minutes, 600);
        assert_eq!(subject.to.to_string(), "home-a:buckets.import.start");
        assert_eq!(subject.change["retry_of"], first.run.as_str());
        assert_eq!(
            check_retry(&first, "done", Some(30), &later)
                .unwrap()
                .0
                .max_minutes,
            30
        );
        for status in ["queued", "copying", "paused", "comparing"] {
            let e = check_retry(&first, status, None, &later).unwrap_err();
            assert!(e.contains("only an ended run is retried"), "{e}");
        }
        assert!(check_retry(&first, "aborted", Some(0), &later).is_err());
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

    #[test]
    fn the_source_keys_are_its_own_else_the_hydrate_selection_s() {
        let r = record(RECORD);
        assert_eq!(
            source_secrets(&r).unwrap(),
            vec![
                ("key_id", "SOURCE_KEY_ID".to_owned()),
                ("secret", "SOURCE_SECRET".to_owned())
            ]
        );
        // Hydrating from the imported bucket: the import names its own source and keys.
        let own = record(
            "id = \"home-a\"\ntitle = \"home-a\"\naccount = { kind = \"home\" }\n\
             [capabilities.\"buckets.hydrate\"]\npin = \"^0.5\"\n\
             [capabilities.\"buckets.hydrate\".options]\nimported = \"home-a-temp-photos-a\"\n\
             prefix = \"x/\"\n\
             [capabilities.\"buckets.import\"]\npin = \"^0.1\"\n\
             [capabilities.\"buckets.import\".options]\nsource = \"backblaze:home-a\"\n\
             endpoint = \"https://s3.example.test\"\nbucket = \"photos-a\"\n\
             key_id = \"${IMPORT_KEY_ID}\"\nsecret = \"${IMPORT_SECRET}\"\n",
        );
        assert_eq!(source_secrets(&own).unwrap()[0].1, "IMPORT_KEY_ID");
        // The hydrate selection's prefix is not the import's when it reads an imported bucket.
        assert_eq!(source_of(&own).unwrap().0.prefix, None);
        let half = record(&RECORD.replace("prefix = \"2024/\"", "key_id = \"${IMPORT_KEY_ID}\""));
        assert!(
            source_secrets(&half)
                .unwrap_err()
                .contains("buckets.import selection")
        );
        let mint = record(&RECORD.replace("${SOURCE_KEY_ID}", "${MINT_KEY}"));
        assert!(source_secrets(&mint).unwrap_err().contains("${MINT_KEY}"));
    }
}
