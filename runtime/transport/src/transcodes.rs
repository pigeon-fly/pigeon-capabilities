//! A transcode's start, made one way for `pigeon transcode start` and checked again by the
//! console before it is filed and by the space's `Importer` before it runs: the
//! `media.transcode` job the space's selection and settings allow, and the
//! `<space>:media.transcode.start` subject proposed.
//!
//! The container image is the settings' (`[media] image`), and no other: what a run may execute
//! is approved with the space's settings, not chosen by a start.
//!
//! Pure: no I/O.

use pigeon_content::Kind;
use pigeon_kit::Env;
use pigeon_kit::address::{Address, SpaceRef};
use pigeon_kit::change::Subject;
use pigeon_media_transcode::{JobSpec, NAME, new_run};
use pigeon_spaces::Record;
use pigeon_spaces::host::HostSettings;
use pigeon_web_console::host::transcodes::TranscodeForm;

/// `media.transcode`'s `start`.
pub const START: &str = "media.transcode.start";
/// `media.transcode`'s `stop`.
pub const STOP: &str = "media.transcode.stop";
/// The approved minutes when neither the start nor the selection says: a day.
pub const DEFAULT_MINUTES: u64 = 24 * 60;

/// The image the settings name.
pub fn image_of(settings: &HostSettings) -> Result<&str, String> {
    settings
        .media
        .as_ref()
        .map(|m| m.image.as_str())
        .ok_or_else(|| {
            "the settings name no container image for media: [media] image = \"sha256:…\" in \
         .pigeon/host.toml"
                .into()
        })
}

fn kind_of(word: &str) -> Result<Kind, String> {
    match word.trim() {
        "video" => Ok(Kind::Video),
        "audio" => Ok(Kind::Audio),
        "image" => Ok(Kind::Image),
        other => Err(format!("{other} is not one of video, audio and image")),
    }
}

/// The job form `f` asks of the space.
pub fn start_job(
    record: &Record,
    settings: &HostSettings,
    f: &TranscodeForm,
    env: &Env,
) -> Result<JobSpec, String> {
    let options = record.selection(NAME).map(|s| &s.options);
    let option = |name: &str| options.and_then(|o| o.get(name)?.as_u64());
    let kinds = if f.kinds.is_empty() {
        vec![Kind::Video, Kind::Audio, Kind::Image]
    } else {
        f.kinds
            .iter()
            .map(|k| kind_of(k))
            .collect::<Result<_, _>>()?
    };
    let shards = f
        .shards
        .or_else(|| option("shards").and_then(|n| u32::try_from(n).ok()));
    let job = JobSpec {
        space: record.id.clone(),
        run: new_run(env),
        image: image_of(settings)?.to_owned(),
        kinds,
        dry_run: f.dry_run,
        max_minutes: f
            .max_minutes
            .or_else(|| option("max_minutes"))
            .unwrap_or(DEFAULT_MINUTES),
        max_files: f.max_files,
        max_bytes: f.max_bytes,
        max_size: f.max_size,
        shards: shards.filter(|n| *n != 1),
        shard: None,
        resume: None,
        resumes: None,
    };
    admit(record, settings, &job)?;
    Ok(job)
}

/// Whether the space runs `job`: it selects `media.transcode`, the job checks, is this space's
/// and whole, and runs in the image the settings name.
pub fn admit(record: &Record, settings: &HostSettings, job: &JobSpec) -> Result<(), String> {
    if record.selection(NAME).is_none() {
        return Err(format!(
            "the record selects no {NAME}: [capabilities.\"{NAME}\"] pin = \"^0.1\""
        ));
    }
    whole(&record.id, job)?;
    let image = image_of(settings)?;
    if job.image != image {
        return Err(format!(
            "the job runs in image {}, and the settings name {image}",
            job.image
        ));
    }
    Ok(())
}

fn whole(space: &str, job: &JobSpec) -> Result<(), String> {
    job.check()
        .into_result(())
        .map_err(|p| format!("the job: {p}"))?;
    if job.shard.is_some() {
        return Err("the job is one shard of a run: a run is started whole".into());
    }
    if job.space != space {
        return Err(format!("the job is space {}'s, not {space}'s", job.space));
    }
    Ok(())
}

/// `<space>:media.transcode.start` with `job` as its change.
pub fn start_subject(job: &JobSpec) -> Result<Subject, String> {
    Subject::typed(Address::new(&job.space, NAME, "start"), job).map_err(|p| p.to_string())
}

/// The job of a `<space>:media.transcode.start` subject for `space`, refused unless it checks.
/// The settings and the selection are [`admit`]'s.
pub fn job_of(space: &str, subject: &Subject) -> Result<JobSpec, String> {
    let job: JobSpec = subject.change_as().map_err(|p| p.to_string())?;
    whole(space, &job)?;
    if !subject.to.is_in(&SpaceRef::local(space)) {
        return Err(format!("{} is not in space {space}", subject.to));
    }
    Ok(job)
}

/// The job and its subject, as `pigeon transcode start` makes them.
pub fn check_start(
    record: &Record,
    settings: &HostSettings,
    f: &TranscodeForm,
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

[capabilities."media.transcode"]
pin = "^0.1"

[capabilities."media.transcode".options]
shards = 2
"#;

    fn settings(more: &str) -> HostSettings {
        let text = format!(
            "runtime = \"0.1.0\"\naccount = \"00000000000000000000000000000001\"\n\
             compatibility_date = \"2026-11-01\"\n[buckets]\nsite = \"home-a-site\"\n\
             data = \"home-a-data\"\naudit = \"home-a-audit\"\n{more}"
        );
        HostSettings::parse(".pigeon/host.toml", &text).unwrap()
    }

    fn image(hex: &str) -> String {
        format!("sha256:{}", hex.repeat(32))
    }

    fn with_media() -> HostSettings {
        settings(&format!("[media]\nimage = \"{}\"\n", image("ab")))
    }

    fn record(text: &str) -> Record {
        pigeon_spaces::parse_file(".pigeon/space.toml", text).unwrap()
    }

    #[test]
    fn a_start_takes_its_image_from_the_settings_and_the_rest_from_the_selection() {
        let (r, s) = (record(RECORD), with_media());
        let (job, subject) = check_start(&r, &s, &TranscodeForm::default(), &Env::test()).unwrap();
        assert_eq!(job.image, image("ab"));
        assert_eq!((job.shards, job.max_minutes), (Some(2), DEFAULT_MINUTES));
        assert_eq!(job.kinds.len(), 3);
        assert_eq!(subject.to.to_string(), "home-a:media.transcode.start");
        assert_eq!(job_of("home-a", &subject).unwrap(), job);
        assert!(job_of("home-b", &subject).is_err());
        let f = TranscodeForm {
            kinds: vec!["video".into()],
            shards: Some(1),
            max_files: Some(500),
            ..TranscodeForm::default()
        };
        let job = start_job(&r, &s, &f, &Env::test()).unwrap();
        assert_eq!(
            (job.kinds, job.shards, job.max_files),
            (vec![Kind::Video], None, Some(500))
        );
    }

    #[test]
    fn a_job_of_another_image_shard_or_space_is_refused() {
        let (r, s) = (record(RECORD), with_media());
        let form = TranscodeForm::default();
        let good = start_job(&r, &s, &form, &Env::test()).unwrap();
        let refused = |job: JobSpec, why: &str| {
            let e = admit(&r, &s, &job).unwrap_err();
            assert!(e.contains(why), "{e}");
        };
        refused(
            JobSpec {
                image: image("cd"),
                ..good.clone()
            },
            "the settings name",
        );
        refused(
            JobSpec {
                space: "home-b".into(),
                ..good.clone()
            },
            "home-b's",
        );
        refused(good.split_up().unwrap().remove(1), "started whole");
        let e = start_job(&r, &settings(""), &form, &Env::test()).unwrap_err();
        assert!(e.contains("[media]"), "{e}");
        let bare = record("id = \"home-a\"\ntitle = \"home-a\"\naccount = { kind = \"home\" }\n");
        let e = admit(&bare, &s, &good).unwrap_err();
        assert!(e.contains("selects no media.transcode"), "{e}");
        let f = TranscodeForm {
            kinds: vec!["pdf".into()],
            ..form
        };
        assert!(start_job(&r, &s, &f, &Env::test()).is_err());
    }
}
