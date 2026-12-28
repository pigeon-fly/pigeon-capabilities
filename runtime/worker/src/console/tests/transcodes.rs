//! `media.transcode` runs as capability writes (`crate::transcode`): a start proposed, refused
//! unless it names the settings' image, approved with the passkey, kept and ordered once;
//! stopped and continued; shown in the Transcodes view and read at `transcodes/status`.

use pigeon_media_transcode::{Counts, Ending, JobSpec};
use pigeon_runtime_transport::transcodes::{check_start, start_subject};
use pigeon_web_console::host::transcodes::{
    TRANSCODE_RESUME, TRANSCODE_STATUS, TRANSCODE_STOP, TRANSCODE_VIEW, TRANSCODES_VIEW,
    TranscodeForm,
};

use super::super::imports::Order;
use super::writes::{Owner, at_min, json_of, kept, propose};
use super::*;
use crate::transcode::{Kept, MachineEnd, Summary, run_key, summary_key};

fn texts(media: bool) -> (String, String) {
    let (record, mut settings) = by_role();
    let record = format!("{record}\n[capabilities.\"media.transcode\"]\npin = \"^0.1\"\n");
    if media {
        settings.push_str(&format!(
            "\n[media]\nimage = \"sha256:{}\"\n",
            "ab".repeat(32)
        ));
    }
    (record, settings)
}

fn config() -> Config {
    let (record, settings) = texts(true);
    config_of(&record, &settings)
}

fn job(cfg: &Config) -> JobSpec {
    let form = TranscodeForm::default();
    check_start(&cfg.record, &cfg.settings, &form, &env())
        .unwrap()
        .0
}

fn kept_run(site: &Memory, run: &str) -> Option<Kept> {
    block(get_json::<_, Kept>(site, &run_key(run)))
        .unwrap()
        .map(|(k, _)| k)
}

fn html(console: &Console<'_, Memory, Api>, cfg: &Config, path: &str) -> String {
    let who = Who::Owner(owner_session());
    match block(console.route(&who, &owner_get(cfg, path, ""), &env())) {
        Some(Reply::Json { body, .. }) => body["html"].as_str().unwrap_or("").to_owned(),
        other => panic!("{path}: {other:?}"),
    }
}

#[test]
fn an_approved_start_is_kept_and_ordered_once_then_stopped_and_continued() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let owner = Owner::enrol(&site);
    let cli = Who::Proposer { id: "cli".into() };
    let post = |path: &str, body: &[u8], at: &Env| {
        json_of(block(console.route(&cli, &proposer_post(path, body), at)))
    };

    let job = job(&cfg);
    let (status, answer) = propose(&console, start_subject(&job).unwrap());
    assert_eq!(status, 200, "{answer}");
    let id = answer["id"].as_str().unwrap().to_owned();
    // Not approved: nothing is kept, nothing ordered.
    block(console.alarm(&at_min(1), &[]));
    assert!(kept_run(&site, &job.run).is_none());
    assert!(!block(console.transcodes_under_way()));

    let (status, answer) = owner.approve(&console, &id, 1, &env());
    assert_eq!(status, 200, "{answer}");
    let said = block(console.alarm(&at_min(2), std::slice::from_ref(&id)));
    assert!(
        said.contains(&format!("proposal {id}: Applied")),
        "{said:?}"
    );
    let order = Order::Transcode {
        run: job.run.clone(),
    };
    assert_eq!(console.take_orders(), vec![order.clone()]);
    let k = kept_run(&site, &job.run).expect("kept");
    assert_eq!((k.status.as_str(), &k.job), ("queued", &job));
    assert_eq!((k.approved_by.as_str(), &k.proposal), ("owner", &id));
    assert_eq!(
        kept(&site, &id).outcome.unwrap().reason.as_deref(),
        Some(format!("queued for Transcoder: run {}", job.run).as_str())
    );
    // Handed on once.
    block(console.alarm(&at_min(3), std::slice::from_ref(&id)));
    assert!(console.take_orders().is_empty());
    assert!(block(console.transcodes_under_way()));

    let body = serde_json::to_vec(&json!({"run": job.run})).unwrap();
    let (status, j) = post(TRANSCODE_STATUS, b"", &env());
    assert_eq!((status, &j["runs"][0]["run"]), (200, &json!(job.run)));
    let (status, j) = post(TRANSCODE_STATUS, &body, &env());
    assert_eq!((status, &j["run"]["status"]), (200, &json!("queued")));
    assert_eq!((&j["summary"], &j["machines"]), (&json!(null), &json!([])));

    let page = html(&console, &cfg, TRANSCODES_VIEW);
    assert!(
        page.contains(&job.run) && page.contains("data-transcode-stop"),
        "{page}"
    );
    let page = html(&console, &cfg, &format!("{TRANSCODE_VIEW}?run={}", job.run));
    assert!(page.contains(&job.run), "{page}");

    // Not stopped yet: not continued. Stopped twice: told twice, kept once.
    assert_eq!(post(TRANSCODE_RESUME, &body, &env()).0, 409);
    for _ in 0..2 {
        let (status, j) = post(TRANSCODE_STOP, &body, &env());
        assert_eq!((status, &j["asked"]), (200, &json!("stop")));
        assert_eq!(console.take_orders(), vec![order.clone()]);
    }
    assert_eq!(kept_run(&site, &job.run).unwrap().asked.unwrap().by, "cli");

    // Stopped, as the `Importer` keeps it.
    block(crate::store::update(
        &site,
        &run_key(&job.run),
        |k: &mut Kept| {
            k.status = "stopped".into();
            k.asked = None;
            Ok(true)
        },
    ))
    .unwrap();
    let after = "cd".repeat(32);
    let summary = Summary {
        run: job.run.clone(),
        ending: Ending::Stopped,
        dry_run: false,
        counts: Counts::default(),
        failures: vec![],
        made: vec![],
        machines: vec![MachineEnd {
            run: job.run.clone(),
            ending: Ending::Stopped,
            after: Some(after.clone()),
        }],
        problems: Default::default(),
        complete: false,
    };
    block(put_json(&site, &summary_key(&job.run), &summary)).unwrap();
    assert!(html(&console, &cfg, TRANSCODES_VIEW).contains("data-transcode-resume"));
    let (status, j) = post(TRANSCODE_RESUME, &body, &at_min(4));
    assert_eq!(status, 200, "{j}");
    assert_ne!(j["run"], json!(job.run));
    let p = kept(&site, j["id"].as_str().unwrap());
    assert_eq!(
        (p.status, p.kinds[0].as_str()),
        (Status::Pending, "media.transcode.start")
    );
    // Nothing runs until that is approved.
    assert!(kept_run(&site, j["run"].as_str().unwrap()).is_none());
}

#[test]
fn a_start_in_another_image_or_with_none_in_the_settings_is_refused_when_proposed() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let good = job(&cfg);
    let mut other = good.clone();
    other.image = format!("sha256:{}", "cd".repeat(32));
    let (status, answer) = propose(&console, start_subject(&other).unwrap());
    assert_ne!(status, 200);
    assert!(answer.to_string().contains("the settings name"), "{answer}");

    // Settings with no image are refused when the space is loaded; the console, given some all
    // the same, refuses the start and says why.
    let (record, settings) = texts(false);
    let refused = Space::load(&record, &settings, &crate::space::offer(), &|_| None).unwrap_err();
    assert!(refused.to_string().contains("[media]"), "{refused}");
    let mut without = config();
    without.settings.media = None;
    let console = Console::new(&without, &site, &mail, &api);
    let (status, answer) = propose(&console, start_subject(&good).unwrap());
    assert_ne!(status, 200);
    assert!(answer.to_string().contains("[media] image"), "{answer}");
    assert!(html(&console, &without, TRANSCODES_VIEW).contains("[media] image"));
}
