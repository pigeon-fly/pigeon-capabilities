//! A bucket export's start, made one way for `pigeon export start` and checked again by the
//! console before it is filed and by the space's `Importer` before it runs: the
//! `buckets.export` job the space's selection and settings allow, and the
//! `<space>:buckets.export.start` subject proposed.
//!
//! - **The source** is one of the space's own bound buckets ([`bound_buckets`]: the data
//!   bucket, `[buckets] content` when named, and `[buckets] imported`), the content bucket
//!   when the form names none.
//! - **The destination** is the selection's options (`account`, `region`, `bucket`,
//!   `prefix`), the B2 account's name the account's label (`backblaze:home-a` is `home-a`).
//!   A start may narrow the prefix (a destination prefix under the selection's) but never
//!   move the bucket ([`admit`]).
//! - **The key** is the Worker secrets the selection's `key_id` and `secret` name
//!   ([`export_secrets`]), read by the Worker, never here.
//!
//! Pure: no I/O.

use pigeon_buckets_export::{DEFAULT_MINUTES, DestSpec, JobSpec, NAME, SourceSpec, new_run};
use pigeon_kit::Env;
use pigeon_kit::address::{Address, SpaceRef};
use pigeon_kit::change::Subject;
use pigeon_spaces::Record;
use pigeon_spaces::host::HostSettings;
use pigeon_web_console::host::exports::ExportForm;
use serde_json::{Map, Value};

/// `buckets.export`'s `start`.
pub const START: &str = "buckets.export.start";
/// `buckets.export`'s `stop`.
pub const STOP: &str = "buckets.export.stop";

fn options(record: &Record) -> Result<&Map<String, Value>, String> {
    record.selection(NAME).map(|s| &s.options).ok_or_else(|| {
        format!(
            "the record selects no {NAME}: [capabilities.\"{NAME}\"] pin = \"^0.1\" with its \
             destination in [capabilities.\"{NAME}\".options]"
        )
    })
}

fn option<'a>(o: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    o.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// The space's own bound buckets a run may read: the data bucket, the content bucket when
/// `[buckets] content` names one, and each of `[buckets] imported`. None before `[buckets]`.
pub fn bound_buckets(settings: &HostSettings) -> Vec<String> {
    let Some(b) = &settings.buckets else {
        return Vec::new();
    };
    let mut out = vec![b.data.clone()];
    out.extend(b.content.iter().cloned());
    out.extend(b.imported.iter().cloned());
    out
}

/// The names of the Worker secrets holding the destination's key, by option (`key_id`,
/// `secret`), as the selection names them (`${NAME}`). Refused unless both are named, apart,
/// and neither is one of the Worker's own (`spaces.host::RESERVED_SECRETS`).
pub fn export_secrets(record: &Record) -> Result<Vec<(&'static str, String)>, String> {
    let o = options(record)?;
    let names: Vec<(&'static str, String)> = ["key_id", "secret"]
        .into_iter()
        .filter_map(|k| pigeon_spaces::record::placeholder(o.get(k)?).map(|n| (k, n.to_owned())))
        .collect();
    if names.len() != 2 {
        return Err(format!(
            "the {NAME} selection's key_id and secret options, as \"${{NAME}}\" (such as \
             ${{EXPORT_KEY_ID}} and ${{EXPORT_SECRET}})"
        ));
    }
    if names[0].1 == names[1].1 {
        return Err(format!(
            "{NAME}'s key_id and secret both name ${{{}}}: each is a secret of its own",
            names[0].1
        ));
    }
    if let Some((_, n)) = names.iter().find(|(_, n)| {
        pigeon_spaces_host::RESERVED_SECRETS.contains(&n.as_str())
            || n.starts_with("PIGEON_")
            || n.starts_with("IMPORTED_")
    }) {
        return Err(format!(
            "${{{n}}} is the Worker's own: the destination's key needs secrets of its own"
        ));
    }
    Ok(names)
}

/// The destination the selection names, and the approved minutes it gives a start.
pub fn dest_of(record: &Record) -> Result<(DestSpec, u64), String> {
    let o = options(record)?;
    let need = |name: &str| {
        option(o, name).map(str::to_owned).ok_or_else(|| {
            format!("no destination {name}: set it in [capabilities.\"{NAME}\".options]")
        })
    };
    let account = need("account")?;
    let name = account
        .strip_prefix(pigeon_buckets_export::ACCOUNT_PREFIX)
        .unwrap_or_default()
        .to_owned();
    let dest = DestSpec {
        account,
        name,
        region: need("region")?,
        bucket: need("bucket")?,
        prefix: option(o, "prefix").unwrap_or_default().to_owned(),
    };
    let minutes = o
        .get("max_minutes")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_MINUTES);
    Ok((dest, minutes))
}

/// The prefixes the selection keeps every start to (`include`); empty: every key.
pub fn include_of(record: &Record) -> Result<Vec<String>, String> {
    match options(record)?.get("include") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| v.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| format!("the {NAME} selection's include is a list of prefixes")),
        Some(_) => Err(format!(
            "the {NAME} selection's include is a list of prefixes"
        )),
    }
}

/// The job form `f` asks of the space: its source among the bound buckets, the selection's
/// destination (its prefix narrowed by `f.dest_prefix`), and `f`'s budget.
pub fn start_job(
    record: &Record,
    settings: &HostSettings,
    f: &ExportForm,
    env: &Env,
) -> Result<JobSpec, String> {
    let (mut dest, minutes) = dest_of(record)?;
    let bucket = match &f.source {
        Some(b) if !b.trim().is_empty() => b.trim().to_owned(),
        _ => settings
            .content_bucket()
            .map(str::to_owned)
            .ok_or("the settings bind no buckets ([buckets]): nothing to export from")?,
    };
    if let Some(p) = f.dest_prefix.as_ref().filter(|p| !p.is_empty()) {
        dest.prefix = p.clone();
    }
    let job = JobSpec {
        space: record.id.clone(),
        run: new_run(env, &bucket),
        source: SourceSpec {
            bucket,
            prefix: f.prefix.clone().unwrap_or_default(),
        },
        dest,
        dry_run: f.dry_run,
        max_minutes: f.max_minutes.unwrap_or(minutes),
        max_bytes: f.max_bytes,
        max_writes: f.max_writes,
        shards: f.shards.filter(|n| *n > 1),
        shard: None,
        resume: None,
        resumes: None,
        accept_retention: f.accept_retention,
        include: include_of(record)?,
    };
    admit(record, settings, &job)?;
    Ok(job)
}

/// Whether the space runs `job`: it checks, it is this space's and whole (not a shard), it
/// reads one of the space's bound buckets, and it writes to the selection's B2 account, region
/// and bucket, under the selection's prefix.
pub fn admit(record: &Record, settings: &HostSettings, job: &JobSpec) -> Result<(), String> {
    job.check()
        .into_result(())
        .map_err(|p| format!("the job: {p}"))?;
    if job.space != record.id {
        return Err(format!(
            "the job exports from space {}, not {}",
            job.space, record.id
        ));
    }
    if job.shard.is_some() {
        return Err("the job is one shard of a run: a run is started whole".into());
    }
    let bound = bound_buckets(settings);
    if !bound.contains(&job.source.bucket) {
        return Err(format!(
            "{} is not one of the space's bound buckets ({})",
            job.source.bucket,
            if bound.is_empty() {
                "none".to_owned()
            } else {
                bound.join(", ")
            }
        ));
    }
    let include = include_of(record)?;
    if job.include != include {
        return Err(format!(
            "the job copies keys under [{}], and the selection's include is [{}]: a start takes \
             the selection's",
            job.include.join(", "),
            include.join(", ")
        ));
    }
    let (dest, _) = dest_of(record)?;
    let d = &job.dest;
    for (what, asked, selected) in [
        ("account", &d.account, &dest.account),
        ("name", &d.name, &dest.name),
        ("region", &d.region, &dest.region),
        ("bucket", &d.bucket, &dest.bucket),
    ] {
        if asked != selected {
            return Err(format!(
                "the destination's {what} is the selection's {selected}, not {asked}"
            ));
        }
    }
    if !d.prefix.starts_with(&dest.prefix) {
        return Err(format!(
            "the destination's prefix {:?} is not under the selection's {:?}: a start may \
             narrow it, not move it",
            d.prefix, dest.prefix
        ));
    }
    Ok(())
}

/// `<space>:buckets.export.start` with `job` as its change.
pub fn start_subject(job: &JobSpec) -> Result<Subject, String> {
    Subject::typed(Address::new(&job.space, NAME, "start"), job).map_err(|p| p.to_string())
}

/// The job of a `<space>:buckets.export.start` subject for `space`, refused unless it checks.
/// The settings and the selection are [`admit`]'s.
pub fn job_of(space: &str, subject: &Subject) -> Result<JobSpec, String> {
    let job: JobSpec = subject.change_as().map_err(|p| p.to_string())?;
    job.check()
        .into_result(())
        .map_err(|p| format!("the job: {p}"))?;
    if job.shard.is_some() {
        return Err("the job is one shard of a run: a run is started whole".into());
    }
    if job.space != space || !subject.to.is_in(&SpaceRef::local(space)) {
        return Err(format!(
            "the job exports from space {}, not {space}",
            job.space
        ));
    }
    Ok(job)
}

/// The job and its subject, as `pigeon export start` makes them.
pub fn check_start(
    record: &Record,
    settings: &HostSettings,
    f: &ExportForm,
    env: &Env,
) -> Result<(JobSpec, Subject), String> {
    let job = start_job(record, settings, f, env)?;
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

[capabilities."buckets.export"]
pin = "^0.1"

[capabilities."buckets.export".options]
account = "backblaze:home-a"
region = "us-west-004"
bucket = "photos-copy-a"
prefix = "from-r2/"
key_id = "${EXPORT_KEY_ID}"
secret = "${EXPORT_SECRET}"
max_minutes = 600
"#;

    const SETTINGS: &str = r#"
runtime = "0.1.0"
account = "00000000000000000000000000000001"
compatibility_date = "2026-11-01"

[buckets]
site = "home-a-site"
data = "home-a-data"
audit = "home-a-audit"
imported = ["home-a-temp-photos-a-2026-12-13"]
"#;

    fn record(text: &str) -> Record {
        pigeon_spaces::parse_file(".pigeon/space.toml", text).unwrap()
    }

    fn settings() -> HostSettings {
        HostSettings::parse(".pigeon/host.toml", SETTINGS).unwrap()
    }

    fn env() -> Env {
        Env::test().with_now(1_798_243_200_000)
    }

    #[test]
    fn a_start_keeps_to_what_the_selection_includes() {
        let text = RECORD.replace(
            "max_minutes = 600",
            "max_minutes = 600\ninclude = [\"blobs/\", \"renditions/sha256/\"]",
        );
        let r = record(&text);
        let (job, _) = check_start(&r, &settings(), &ExportForm::default(), &env()).unwrap();
        assert_eq!(job.include, ["blobs/", "renditions/sha256/"]);
        let mut wider = job.clone();
        wider.include.clear();
        assert!(
            admit(&r, &settings(), &wider)
                .unwrap_err()
                .contains("include")
        );
        assert!(admit(&record(RECORD), &settings(), &job).is_err());
    }

    #[test]
    fn a_start_reads_a_bound_bucket_into_the_selection_s_destination() {
        let r = record(RECORD);
        let (job, subject) = check_start(&r, &settings(), &ExportForm::default(), &env()).unwrap();
        assert_eq!(job.source.bucket, "home-a-data");
        assert_eq!(job.dest.name, "home-a");
        assert_eq!(job.dest.bucket, "photos-copy-a");
        assert_eq!(job.dest.prefix, "from-r2/");
        assert_eq!(job.max_minutes, 600);
        assert!(job.run.contains("-export-home-a-data-"), "{}", job.run);
        assert_eq!(subject.to.to_string(), "home-a:buckets.export.start");
        assert_eq!(subject.change_as::<JobSpec>().unwrap(), job);
        assert_eq!(job_of("home-a", &subject).unwrap(), job);
        assert!(job_of("home-b", &subject).is_err());

        let f = ExportForm {
            source: Some("home-a-temp-photos-a-2026-12-13".into()),
            prefix: Some("2024/".into()),
            dest_prefix: Some("from-r2/2024/".into()),
            shards: Some(4),
            max_minutes: Some(30),
            max_bytes: Some(1000),
            dry_run: true,
            ..ExportForm::default()
        };
        let job = start_job(&r, &settings(), &f, &env()).unwrap();
        assert_eq!(job.source.prefix, "2024/");
        assert_eq!(job.dest.prefix, "from-r2/2024/");
        assert_eq!(
            (job.shards, job.max_minutes, job.max_bytes, job.dry_run),
            (Some(4), 30, Some(1000), true)
        );
    }

    #[test]
    fn a_start_may_not_read_another_bucket_or_move_the_destination() {
        let r = record(RECORD);
        let f = ExportForm {
            source: Some("someone-else".into()),
            ..ExportForm::default()
        };
        let e = start_job(&r, &settings(), &f, &env()).unwrap_err();
        assert!(e.contains("not one of the space's bound buckets"), "{e}");
        let f = ExportForm {
            dest_prefix: Some("elsewhere/".into()),
            ..ExportForm::default()
        };
        let e = start_job(&r, &settings(), &f, &env()).unwrap_err();
        assert!(e.contains("narrow it, not move it"), "{e}");
        let mut job = start_job(&r, &settings(), &ExportForm::default(), &env()).unwrap();
        job.dest.bucket = "other-bucket-a".into();
        let e = admit(&r, &settings(), &job).unwrap_err();
        assert!(e.contains("bucket is the selection's photos-copy-a"), "{e}");
    }

    #[test]
    fn the_key_is_two_secrets_of_its_own() {
        let r = record(RECORD);
        assert_eq!(
            export_secrets(&r).unwrap(),
            vec![
                ("key_id", "EXPORT_KEY_ID".to_owned()),
                ("secret", "EXPORT_SECRET".to_owned())
            ]
        );
        let own = record(&RECORD.replace("${EXPORT_SECRET}", "${MINT_KEY}"));
        assert!(export_secrets(&own).unwrap_err().contains("Worker's own"));
        let one = record(&RECORD.replace("secret = \"${EXPORT_SECRET}\"\n", ""));
        assert!(export_secrets(&one).is_err());
        let none = record("id = \"home-a\"\ntitle = \"home-a\"\naccount = { kind = \"home\" }\n");
        assert!(
            dest_of(&none)
                .unwrap_err()
                .contains("selects no buckets.export")
        );
    }
}
