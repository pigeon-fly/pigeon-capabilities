//! A dehydrate's start, made one way for the console's form and `pigeon dehydrate start`, and
//! checked again by the console before it is filed and by the space's `Importer` before it
//! runs (0.21.12): the `buckets.dehydrate` job the space's selection allows, and its subjects,
//! `<space>:buckets.dehydrate.start` and (but for an inventory) `<space>:content.dehydrate.<mode>`
//! beside it, approved together.
//!
//! - **The source map and the policy** are the selection's (`buckets.dehydrate::selected`): a
//!   start never names its own ([`admit`] refuses a job whose map or policy differ).
//! - **The keys** are the Worker secrets the selection's `keys` rows name ([`secret_names`]),
//!   read by the Worker, never here.
//! - **A restore** reads purged blobs back with a `buckets.hydrate` run of exactly their B2 keys
//!   ([`restore_job`]), by the space's hydrate selection when it reads that B2 bucket, else as
//!   the copy the dehydrate selection names, with its read key ([`restore_sources`]).
//!
//! Pure: no I/O.

use pigeon_buckets_dehydrate::{JobSpec, Mode, NAME, Selected, StopSpec, new_run, selected};
use pigeon_content_dehydrate::{HydrateKeys, RunChange};
use pigeon_kit::Env;
use pigeon_kit::address::SpaceRef;
use pigeon_kit::change::Subject;
use pigeon_spaces::Record;
use pigeon_spaces::host::HostSettings;
use pigeon_web_console::host::dehydrate::DehydrateForm;
use pigeon_web_console::host::imports::StartForm;

/// `buckets.dehydrate`'s `start`.
pub const START: &str = "buckets.dehydrate.start";
/// `buckets.dehydrate`'s `stop`.
pub const STOP: &str = "buckets.dehydrate.stop";
/// `content.dehydrate`'s writes, one per mode but the inventory: `content.dehydrate.<mode>`.
pub const MODE_WRITES: &[&str] = &[
    "content.dehydrate.verify",
    "content.dehydrate.lock",
    "content.dehydrate.tombstone",
    "content.dehydrate.purge",
    "content.dehydrate.restore",
    "content.dehydrate.shorten",
];

/// The selection, read: refused with what is wrong (or that there is none).
pub fn selection(record: &Record) -> Result<Selected, String> {
    let s = record.selection(NAME).ok_or_else(|| {
        format!(
            "the record selects no {NAME}: [capabilities.\"{NAME}\"] pin = \"^0.1\" with its \
             sources and keys in [capabilities.\"{NAME}\".options]"
        )
    })?;
    selected(&s.options).map_err(|p| format!("the {NAME} selection: {p}"))
}

/// The Worker secrets every B2 account's keys are read from, by account: `(account, option,
/// name)`. The names are the selection's; their values are the Worker's alone.
pub fn secret_names(record: &Record) -> Result<Vec<(String, &'static str, String)>, String> {
    let s = selection(record)?;
    Ok(s.keys
        .iter()
        .flat_map(|k| {
            k.names()
                .into_iter()
                .map(|(o, n)| (k.account.clone(), o, n.to_owned()))
                .collect::<Vec<_>>()
        })
        .collect())
}

fn mode_of(name: &str) -> Result<Mode, String> {
    serde_json::from_value(serde_json::Value::String(name.to_owned())).map_err(|_| {
        format!("{name} is not a mode: inventory, verify, lock, tombstone, purge or restore")
    })
}

/// The job form `f` asks of the space: its mode and budget, the selection's map and policy.
pub fn start_job(
    record: &Record,
    settings: &HostSettings,
    f: &DehydrateForm,
    env: &Env,
) -> Result<JobSpec, String> {
    let s = selection(record)?;
    let mut only = f.only.clone();
    if let Some(o) = only.as_mut() {
        o.sort();
        o.dedup();
    }
    let job = JobSpec {
        space: record.id.clone(),
        run: new_run(env, &record.id),
        mode: mode_of(f.mode.trim())?,
        sources: s.sources.clone(),
        policy: s.policy.clone(),
        dry_run: f.dry_run,
        max_minutes: f.max_minutes.unwrap_or(s.max_minutes),
        max_reads: f.max_reads,
        max_bytes: f.max_bytes,
        shards: f.shards.filter(|n| *n > 1),
        shard: None,
        resume: None,
        resumes: None,
        only,
    };
    admit(record, settings, &job)?;
    Ok(job)
}

/// Whether the space runs `job`: it checks, is this space's and whole, the space keeps its
/// content in `[buckets]`, and its map and policy are the selection's; every B2 account the map
/// names has its read key named, and a lock its lock key.
pub fn admit(record: &Record, settings: &HostSettings, job: &JobSpec) -> Result<(), String> {
    job.check()
        .into_result(())
        .map_err(|p| format!("the job: {p}"))?;
    if job.space != record.id {
        return Err(format!(
            "the job dehydrates space {}, not {}",
            job.space, record.id
        ));
    }
    if job.shard.is_some() {
        return Err("the job is one shard of a run: a run is started whole".into());
    }
    if settings.content_bucket().is_none() {
        return Err("the settings bind no buckets ([buckets]): nothing to dehydrate".into());
    }
    let s = selection(record)?;
    if job.sources != s.sources {
        return Err(format!(
            "the job's source map is not the {NAME} selection's: a start takes the selection's"
        ));
    }
    if job.policy != s.policy {
        return Err(format!(
            "the job's policy is not the {NAME} selection's: a start takes the selection's"
        ));
    }
    for (account, _, _) in s.copies() {
        let k = s
            .keys_of(&account)
            .ok_or_else(|| format!("{account} has no keys row in the selection"))?;
        if job.mode == Mode::Lock && !job.dry_run && k.lock_key_id.is_none() {
            return Err(format!(
                "a lock sets retention with {account}'s lock key: name lock_key_id and \
                 lock_secret in its keys row"
            ));
        }
    }
    Ok(())
}

/// The subjects of `job`, approved together: its start, and its mode's write.
pub fn start_subjects(job: &JobSpec) -> Result<Vec<Subject>, String> {
    pigeon_buckets_dehydrate::subjects(job).map_err(|p| p.to_string())
}

/// The job of a `<space>:buckets.dehydrate.start` subject for `space`, refused unless it
/// checks and is whole. The selection is [`admit`]'s.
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
            "the job dehydrates space {}, not {space}",
            job.space
        ));
    }
    Ok(job)
}

/// The run change of a `<space>:content.dehydrate.<mode>` subject for `space`.
pub fn change_of(space: &str, subject: &Subject) -> Result<RunChange, String> {
    let c: RunChange = subject.change_as().map_err(|p| p.to_string())?;
    if !subject.to.is_in(&SpaceRef::local(space)) {
        return Err(format!(
            "the write is for {}, not {space}",
            subject.to.space
        ));
    }
    if subject.to.tool_ref().to_string() != format!("content.dehydrate.{}", c.mode) {
        return Err(format!(
            "the write {} is not its change's mode {}",
            subject.to.tool_ref(),
            c.mode
        ));
    }
    if !pigeon_buckets_export::valid_run(&c.run) {
        return Err("a run id is 1 to 96 of a-z, 0-9 and -".into());
    }
    Ok(c)
}

/// `buckets.dehydrate.stop`'s run, refused unless it checks and is this space's.
pub fn stop_of(space: &str, subject: &Subject) -> Result<StopSpec, String> {
    let s: StopSpec = subject.change_as().map_err(|p| p.to_string())?;
    s.check()
        .into_result(())
        .map_err(|p| format!("the stop: {p}"))?;
    if s.space != space || !subject.to.is_in(&SpaceRef::local(space)) {
        return Err(format!("the run is in space {}, not in {space}", s.space));
    }
    Ok(s)
}

/// Whether `subjects`, proposed together, are a dehydrate's start as its job makes them: the
/// start first, then exactly the subjects `buckets.dehydrate::subjects` makes of its job. A
/// proposal without a start is refused if it holds a mode's write: one is approved only with
/// its run.
pub fn together(space: &str, subjects: &[Subject]) -> Result<(), String> {
    let tools: Vec<String> = subjects
        .iter()
        .map(|s| s.to.tool_ref().to_string())
        .collect();
    let Some(first) = subjects.first() else {
        return Ok(());
    };
    if tools[0] != START {
        if tools.iter().any(|t| MODE_WRITES.contains(&t.as_str())) {
            return Err(
                "a content.dehydrate write is approved only beside its buckets.dehydrate.start"
                    .into(),
            );
        }
        if subjects.len() > 1 {
            return Err("only a dehydrate's start is proposed with other subjects".into());
        }
        return Ok(());
    }
    let job = job_of(space, first)?;
    let want = start_subjects(&job)?;
    let same = want.len() == subjects.len()
        && want
            .iter()
            .zip(subjects)
            .all(|(a, b)| a.digest() == b.digest());
    if !same {
        return Err(format!(
            "run {} is proposed with its start and {}: exactly what its job makes",
            job.run,
            if job.mode == Mode::Inventory {
                "nothing else".to_owned()
            } else {
                format!("content.dehydrate.{}", job.mode.name())
            }
        ));
    }
    Ok(())
}

/// The job and its subjects, as the console's form and `pigeon dehydrate start` make them.
pub fn check_start(
    record: &Record,
    settings: &HostSettings,
    f: &DehydrateForm,
    env: &Env,
) -> Result<(JobSpec, Vec<Subject>), String> {
    let job = start_job(record, settings, f, env)?;
    let subjects = start_subjects(&job)?;
    Ok((job, subjects))
}

/// A B2 copy the space's dehydrate selection names, as a restore reads it: its S3 source and
/// the Worker secrets of its read key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreSource {
    pub account: String,
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    /// The copy's prefix: a restore reads no key outside it.
    pub prefix: String,
    pub key_id: String,
    pub secret: String,
}

/// Every B2 copy a restore may read back, by the dehydrate selection's map and read keys.
/// None without the selection, or with one that does not hold.
pub fn restore_sources(record: &Record) -> Vec<RestoreSource> {
    let Ok(s) = selection(record) else {
        return Vec::new();
    };
    s.copies()
        .into_iter()
        .filter_map(|(account, bucket, prefix)| {
            let region = s.region_of(&account)?.to_owned();
            let k = s.keys_of(&account)?;
            Some(RestoreSource {
                endpoint: format!("https://s3.{region}.backblazeb2.com"),
                region,
                bucket,
                prefix,
                key_id: k.read_key_id.clone(),
                secret: k.read_secret.clone(),
                account,
            })
        })
        .collect()
}

/// A restore's `buckets.hydrate` run reading exactly `h.keys` back from its B2 bucket into
/// the space, in Cloudflare account `account`: by the space's `buckets.hydrate` selection when
/// it reads that bucket, else as the copy its dehydrate selection names, with that copy's read
/// key ([`restore_sources`], 0.23.5). It always `revalidate`s: a key the index has seen before
/// is read all the same, since its bytes are gone from the space.
pub fn restore_job(
    record: &Record,
    settings: &HostSettings,
    account: &str,
    h: &HydrateKeys,
    env: &Env,
) -> Result<pigeon_buckets_hydrate::JobSpec, String> {
    selection(record)?;
    let Some(sel) = record.selection(pigeon_buckets_hydrate::NAME) else {
        return Err(format!(
            "a restore reads blobs back with {}: the record selects none",
            pigeon_buckets_hydrate::NAME
        ));
    };
    let under = |prefix: &str| h.keys.iter().all(|k| k.starts_with(prefix));
    let own = StartForm::from_options(&sel.options);
    let mut form = if own.account == h.account
        && own.bucket == h.bucket
        && own.imported.is_empty()
        && under(&own.prefix)
    {
        own
    } else {
        let from = restore_sources(record)
            .into_iter()
            .find(|r| r.account == h.account && r.bucket == h.bucket && under(&r.prefix))
            .ok_or_else(|| {
                format!(
                    "neither the hydrate nor the dehydrate selection names {} {} with a prefix \
                     these {} keys are under: add it to the dehydrate's exported or sources",
                    h.account,
                    h.bucket,
                    h.keys.len()
                )
            })?;
        StartForm {
            account: from.account,
            endpoint: from.endpoint,
            region: from.region,
            bucket: from.bucket,
            prefix: from.prefix,
            imported: String::new(),
            ..own
        }
    };
    form.max_minutes = Some(form.max_minutes.unwrap_or(60).max(60));
    let mut job = crate::imports::start_job(&form, &record.id, account, settings, env)?;
    let mut keys = h.keys.clone();
    keys.sort();
    keys.dedup();
    job.keys = Some(keys);
    job.revalidate = true;
    crate::imports::start_subject(&job)?;
    Ok(job)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    pub(crate) const RECORD: &str = r#"
id = "home-a"
title = "home-a"
account = { kind = "home" }

[capabilities."buckets.hydrate"]
pin = "^0.5"

[capabilities."buckets.hydrate".options]
source = "backblaze:home-a"
endpoint = "https://s3.us-west-004.backblazeb2.com"
region = "us-west-004"
bucket = "photos-copy-a"
key_id = "${SOURCE_KEY_ID}"
secret = "${SOURCE_SECRET}"

[capabilities."buckets.dehydrate"]
pin = "^0.1"

[capabilities."buckets.dehydrate".options]
grace_days = 7

[[capabilities."buckets.dehydrate".options.sources]]
from_account = "r2:home-a"
from_bucket = "home-a-temp-photos-a"
to_account = "backblaze:home-a"
to_bucket = "photos-copy-a"
to_prefix = "from-r2/"
region = "us-west-004"

[[capabilities."buckets.dehydrate".options.keys]]
account = "backblaze:home-a"
read_key_id = "${DEHYDRATE_READ_KEY_ID}"
read_secret = "${DEHYDRATE_READ_SECRET}"
lock_key_id = "${DEHYDRATE_LOCK_KEY_ID}"
lock_secret = "${DEHYDRATE_LOCK_SECRET}"
"#;

    const SETTINGS: &str = r#"
runtime = "0.1.0"
account = "00000000000000000000000000000001"
compatibility_date = "2026-11-01"
console = true

[buckets]
site = "home-a-site"
data = "home-a-data"
audit = "home-a-audit"
"#;

    fn record() -> Record {
        record_of(RECORD)
    }

    fn record_of(text: &str) -> Record {
        pigeon_spaces::parse_file(".pigeon/space.toml", text).unwrap()
    }

    fn settings() -> HostSettings {
        HostSettings::parse(".pigeon/host.toml", SETTINGS).unwrap()
    }

    fn form(mode: &str) -> DehydrateForm {
        DehydrateForm {
            mode: mode.into(),
            ..DehydrateForm::default()
        }
    }

    #[test]
    fn a_start_takes_the_selection_and_proposes_its_mode_beside_it() {
        let env = Env::test();
        let (job, subjects) = check_start(&record(), &settings(), &form("verify"), &env).unwrap();
        assert_eq!(job.sources.rules[0].to.bucket, "photos-copy-a");
        assert_eq!(job.policy.min_lock_days, 90);
        assert_eq!(job.max_minutes, pigeon_buckets_dehydrate::DEFAULT_MINUTES);
        assert_eq!(subjects.len(), 2);
        assert_eq!(
            subjects[1].to.tool_ref().to_string(),
            "content.dehydrate.verify"
        );
        together("home-a", &subjects).unwrap();
        // The mode's write alone, or with another start's, is refused.
        assert!(together("home-a", &subjects[1..]).is_err());
        let (_, other) = check_start(&record(), &settings(), &form("purge"), &env).unwrap();
        assert!(together("home-a", &[subjects[0].clone(), other[1].clone()]).is_err());
        let c = change_of("home-a", &subjects[1]).unwrap();
        assert_eq!(c.run, job.run);
        let (inv, one) = check_start(&record(), &settings(), &form("inventory"), &env).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(job_of("home-a", &one[0]).unwrap(), inv);
        // A job whose map is not the selection's is refused.
        let mut moved = job.clone();
        moved.sources.rules[0].to.bucket = "photos-copy-b".into();
        assert!(admit(&record(), &settings(), &moved).is_err());
        assert!(check_start(&record(), &settings(), &form("dry"), &env).is_err());
        let names = secret_names(&record()).unwrap();
        assert_eq!(names.len(), 4);
        assert_eq!(names[0].2, "DEHYDRATE_READ_KEY_ID");
    }

    #[test]
    fn a_restore_is_a_hydrate_of_its_keys_from_the_selection_that_reads_the_bucket() {
        let env = Env::test();
        let h = HydrateKeys {
            account: "backblaze:home-a".into(),
            bucket: "photos-copy-a".into(),
            keys: vec!["from-r2/b.jpg".into(), "from-r2/a.jpg".into()],
        };
        let job = restore_job(
            &record(),
            &settings(),
            "00000000000000000000000000000001",
            &h,
            &env,
        )
        .unwrap();
        assert_eq!(
            job.keys.as_deref(),
            Some(&["from-r2/a.jpg".to_owned(), "from-r2/b.jpg".to_owned()][..])
        );
        assert_eq!(job.dest.bucket, "home-a-data");
        assert!(job.revalidate, "a key seen before is read again");
        let other = HydrateKeys {
            bucket: "photos-copy-b".into(),
            ..h
        };
        let e = restore_job(&record(), &settings(), "0", &other, &env).unwrap_err();
        assert!(e.contains("photos-copy-b"), "{e}");
    }

    #[test]
    fn a_restore_reads_the_exported_copy_the_hydrate_selection_does_not() {
        let env = Env::test();
        let text = format!(
            "{RECORD}\n[[capabilities.\"buckets.dehydrate\".options.exported]]\n\
             account = \"backblaze:home-a\"\nbucket = \"home-a-copy\"\nprefix = \"r2/\"\n\
             region = \"us-west-004\"\n"
        );
        let r = record_of(&text);
        let mut h = HydrateKeys {
            account: "backblaze:home-a".into(),
            bucket: "home-a-copy".into(),
            keys: vec!["r2/blobs/sha256/aa/bb/x".into()],
        };
        let cf = "00000000000000000000000000000001";
        let job = restore_job(&r, &settings(), cf, &h, &env).unwrap();
        assert_eq!(
            job.source.account_bucket(),
            ("backblaze:home-a", "home-a-copy")
        );
        assert_eq!(job.source.prefix(), "r2/");
        assert!(job.revalidate);
        let from = restore_sources(&r);
        let from = from.iter().find(|x| x.bucket == "home-a-copy").unwrap();
        assert_eq!(from.key_id, "DEHYDRATE_READ_KEY_ID");
        // A key outside the copy's prefix is not read.
        h.keys.push("mail/1.eml".into());
        assert!(restore_job(&r, &settings(), cf, &h, &env).is_err());
    }
}
