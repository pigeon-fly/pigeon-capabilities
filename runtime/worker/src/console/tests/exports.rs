//! `buckets.export` runs as capability writes (`crate::export`): a start proposed, refused
//! unless it reads a bound bucket into the selection's destination, approved with the passkey
//! (a dry run too), kept for the `Importer` and ordered; stopped from the command line; shown
//! in the Exports view and read at `exports/status`.

use pigeon_kit::change::Subject;
use pigeon_runtime_transport::exports::check_start;
use pigeon_web_console::host::exports::{
    EXPORT_STATUS, EXPORT_STOP, EXPORT_VIEW, EXPORTS_VIEW, ExportForm,
};

use super::super::imports::Order;
use super::writes::{Owner, at_min, json_of, kept, propose};
use super::*;
use crate::export::{Kept, export_key};

/// The space with its buckets by role, selecting `buckets.export`.
fn export_config() -> Config {
    let (record, settings) = by_role();
    let record = format!(
        "{record}
[capabilities.\"buckets.export\"]
pin = \"^0.1\"

[capabilities.\"buckets.export\".options]
account = \"backblaze:home-a\"
region = \"us-west-004\"
bucket = \"photos-copy-a\"
prefix = \"from-r2/\"
key_id = \"${{EXPORT_KEY_ID}}\"
secret = \"${{EXPORT_SECRET}}\"
"
    );
    config_of(&record, &settings)
}

fn start(cfg: &Config, form: &ExportForm, env: &Env) -> (pigeon_buckets_export::JobSpec, Subject) {
    check_start(&cfg.record, &cfg.settings, form, env).unwrap()
}

fn kept_run(site: &Memory, run: &str) -> Option<Kept> {
    block(get_json::<_, Kept>(site, &export_key(run)))
        .unwrap()
        .map(|(k, _)| k)
}

#[test]
fn an_approved_export_start_is_kept_for_the_importer_and_ordered() {
    let cfg = export_config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let owner = Owner::enrol(&site);

    let (job, subject) = start(&cfg, &ExportForm::default(), &env());
    assert_eq!(job.source.bucket, "rough-pear-data");
    let (status, answer) = propose(&console, subject.clone());
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["write"], "buckets.export.start");
    let id = answer["id"].as_str().unwrap().to_owned();

    // Not approved: nothing is kept, nothing ordered.
    let said = block(console.alarm(&at_min(1), &[]));
    assert!(!said.iter().any(|l| l.ends_with("Applied")), "{said:?}");
    assert!(kept_run(&site, &job.run).is_none());

    let (status, answer) = owner.approve(&console, &id, 1, &env());
    assert_eq!(status, 200, "{answer}");
    assert_eq!(console.take_queued(), vec![id.clone()]);
    let said = block(console.alarm(&at_min(2), std::slice::from_ref(&id)));
    assert!(
        said.iter().any(|l| l == &format!("proposal {id}: Applied")),
        "{said:?}"
    );
    assert_eq!(
        console.take_orders(),
        vec![Order::Export {
            run: job.run.clone()
        }]
    );
    assert!(!console.take_wake_copies(), "not the executor's copies");
    let k = kept_run(&site, &job.run).expect("kept");
    assert_eq!(
        (k.status.as_str(), k.proposal.as_str()),
        ("queued", id.as_str())
    );
    assert_eq!(k.job, job);
    assert_eq!(k.approved_by, "owner");
    assert_eq!(
        kept(&site, &id).outcome.unwrap().reason.as_deref(),
        Some(format!("queued for Exporter: run {}", job.run).as_str())
    );
    // Handed on once.
    let said = block(console.alarm(&at_min(3), std::slice::from_ref(&id)));
    assert!(!said.iter().any(|l| l.ends_with("Applied")), "{said:?}");
    assert!(console.take_orders().is_empty());

    // Under way, the executor keeps the importer awake.
    assert!(block(console.exports_under_way()));

    // The status lists it; one run reads with its (absent) summary.
    let cli = Who::Proposer { id: "cli".into() };
    let (status, j) = json_of(block(console.route(
        &cli,
        &proposer_post(EXPORT_STATUS, b""),
        &env(),
    )));
    assert_eq!(status, 200, "{j}");
    assert_eq!(j["runs"][0]["run"], job.run.as_str());
    let body = serde_json::to_vec(&json!({"run": job.run})).unwrap();
    let (status, j) = json_of(block(console.route(
        &cli,
        &proposer_post(EXPORT_STATUS, &body),
        &env(),
    )));
    assert_eq!(status, 200, "{j}");
    assert_eq!(j["run"]["status"], "queued");
    assert!(j["summary"].is_null());
    assert_eq!(j["shards"], json!([]));

    // Once taken apart (0.21.7), the status shows each machine and the object stepping it.
    use pigeon_kit::machine::Machine as _;
    let held = crate::export::host::Held {
        machine: pigeon_buckets_export::Export::new(job.clone()).save(),
        wake_ms: Some(7),
        ended: false,
    };
    block(put_json(&site, &crate::export::state_key(&job.run), &held)).unwrap();
    block(crate::store::update(
        &site,
        &export_key(&job.run),
        |k: &mut Kept| {
            k.machines = vec![job.run.clone()];
            k.apart = true;
            Ok(true)
        },
    ))
    .unwrap();
    let (status, j) = json_of(block(console.route(
        &cli,
        &proposer_post(EXPORT_STATUS, &body),
        &env(),
    )));
    assert_eq!(status, 200, "{j}");
    let shard = &j["shards"][0];
    assert_eq!(shard["machine"], job.run.as_str(), "{j}");
    assert_eq!(
        shard["object"],
        crate::export::shard_object(&cfg.space, &job.run).as_str()
    );
    assert!(shard["ending"].is_null());
    assert_eq!(
        (shard["wake_ms"].clone(), shard["counts"]["copied"].clone()),
        (json!(7), json!(0))
    );
    block(crate::store::update(
        &site,
        &export_key(&job.run),
        |k: &mut Kept| {
            k.machines.clear();
            k.apart = false;
            Ok(true)
        },
    ))
    .unwrap();

    // The Exports view shows it, with Stop.
    let owner_who = Who::Owner(owner_session());
    let view = |path: &str| -> String {
        match block(console.route(&owner_who, &owner_get(&cfg, path, ""), &env())) {
            Some(Reply::Json { body, .. }) => body["html"].as_str().unwrap_or("").to_owned(),
            other => panic!("{path}: {other:?}"),
        }
    };
    let html = view(EXPORTS_VIEW);
    assert!(html.contains(&job.run), "{html}");
    assert!(html.contains("data-export-stop"), "{html}");
    let html = view(&format!("{EXPORT_VIEW}?run={}", job.run));
    assert!(html.contains("photos-copy-a/from-r2/"), "{html}");

    // Stopped from the command line: kept for the importer, which is told; asked again, as
    // before.
    let (status, j) = json_of(block(console.route(
        &cli,
        &proposer_post(EXPORT_STOP, &body),
        &env(),
    )));
    assert_eq!(status, 200, "{j}");
    assert_eq!(j["asked"], "stop");
    assert_eq!(
        console.take_orders(),
        vec![Order::Export {
            run: job.run.clone()
        }]
    );
    let k = kept_run(&site, &job.run).unwrap();
    assert_eq!(k.asked.unwrap().by, "cli");
    let (status, _) = json_of(block(console.route(
        &cli,
        &proposer_post(EXPORT_STOP, &body),
        &env(),
    )));
    assert_eq!(status, 200);
}

#[test]
fn a_start_that_moves_the_destination_or_reads_another_bucket_is_refused_when_proposed() {
    let cfg = export_config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let (mut job, _) = start(&cfg, &ExportForm::default(), &env());
    job.dest.bucket = "photos-copy-b".into();
    let subject = pigeon_runtime_transport::exports::start_subject(&job).unwrap();
    let (status, answer) = propose(&console, subject);
    assert_ne!(status, 200, "{answer}");
    assert!(
        answer.to_string().contains("photos-copy-a"),
        "says the selection's bucket: {answer}"
    );
    let (mut job, _) = start(&cfg, &ExportForm::default(), &env());
    job.source.bucket = "someone-elses-bucket".into();
    let subject = pigeon_runtime_transport::exports::start_subject(&job).unwrap();
    let (status, answer) = propose(&console, subject);
    assert_ne!(status, 200, "{answer}");
}

#[test]
fn a_dry_run_is_approved_as_any_start_is() {
    let cfg = export_config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let owner = Owner::enrol(&site);
    let form = ExportForm {
        dry_run: true,
        ..ExportForm::default()
    };
    let (job, subject) = start(&cfg, &form, &env());
    assert!(job.dry_run);
    let (status, answer) = propose(&console, subject);
    assert_eq!(status, 200, "{answer}");
    let id = answer["id"].as_str().unwrap().to_owned();
    assert_eq!(kept(&site, &id).status, Status::Pending);
    block(console.alarm(&at_min(1), &[]));
    assert!(
        kept_run(&site, &job.run).is_none(),
        "not without the passkey"
    );
    owner.approve(&console, &id, 1, &env());
    block(console.alarm(&at_min(2), std::slice::from_ref(&id)));
    assert!(kept_run(&site, &job.run).unwrap().job.dry_run);
}

#[test]
fn a_stopped_run_s_continuation_is_proposed_for_the_passkey() {
    use crate::export::{ShardEnd, Summary, summary_key};
    use pigeon_buckets_export::{Counts, Ending};
    let cfg = export_config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let owner = Owner::enrol(&site);
    let (job, subject) = start(&cfg, &ExportForm::default(), &env());
    let (_, answer) = propose(&console, subject);
    let id = answer["id"].as_str().unwrap().to_owned();
    owner.approve(&console, &id, 1, &env());
    block(console.alarm(&at_min(1), std::slice::from_ref(&id)));
    let cli = Who::Proposer { id: "cli".into() };
    let body = serde_json::to_vec(&json!({"run": job.run})).unwrap();
    // Not stopped: refused.
    let (status, _) = json_of(block(console.route(
        &cli,
        &proposer_post(pigeon_web_console::host::exports::EXPORT_RESUME, &body),
        &env(),
    )));
    assert_eq!(status, 409);
    // Stopped after b.txt, as the `Importer` keeps it.
    block(crate::store::update(
        &site,
        &export_key(&job.run),
        |k: &mut Kept| {
            k.status = "stopped".into();
            k.machines = vec![k.run.clone()];
            Ok(true)
        },
    ))
    .unwrap();
    let summary = Summary {
        run: job.run.clone(),
        ending: Ending::Stopped,
        dry_run: false,
        counts: Counts::default(),
        conflicts: vec![],
        failures: vec![],
        multipart: vec![],
        shards: vec![ShardEnd {
            run: job.run.clone(),
            ending: Ending::Stopped,
            after: Some("b.txt".into()),
        }],
        lock: None,
        comparison: None,
        notes: vec![],
        problems: Default::default(),
        complete: false,
    };
    block(put_json(&site, &summary_key(&job.run), &summary)).unwrap();
    let html = match block(console.route(
        &Who::Owner(owner_session()),
        &owner_get(&cfg, EXPORTS_VIEW, ""),
        &env(),
    )) {
        Some(Reply::Json { body, .. }) => body["html"].as_str().unwrap().to_owned(),
        other => panic!("{other:?}"),
    };
    assert!(html.contains("data-export-resume"), "{html}");
    let (status, j) = json_of(block(console.route(
        &cli,
        &proposer_post(pigeon_web_console::host::exports::EXPORT_RESUME, &body),
        &at_min(2),
    )));
    assert_eq!(status, 200, "{j}");
    let next = j["run"].as_str().unwrap().to_owned();
    assert_ne!(next, job.run);
    let p = kept(&site, j["id"].as_str().unwrap());
    assert_eq!(p.status, Status::Pending);
    assert_eq!(p.kinds[0], "buckets.export.start");
}
