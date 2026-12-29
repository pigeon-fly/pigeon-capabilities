//! The console's executor against an account in memory: the cron reads the account (a read
//! token, revoked) and keeps the snapshot; an approved proposal is planned again, applied on a
//! write token (the site from the stage, the Worker uploaded with its space) and its tokens
//! recorded.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;

use pigeon_cloud_cloudflare::{Body, Request, Response};
use pigeon_cloud_tokens::group;
use pigeon_cloud_tokens::proposal::{Approval, Proposal, Status};
use pigeon_kit::Env;
use pigeon_runtime_transport::console::{Snapshot, bundle_digest, space_texts};
use pigeon_spaces_host::Space;
use pigeon_spaces_plan::host::proposal::Inputs;
use pigeon_spaces_plan::host::run::{BundleRef, ModuleRef, RELEASE_FILE, content_type};
use pigeon_web::publish::{Entry, Manifest, sha256_hex};
use serde_json::{Value, json};

use super::run::Lock;
use super::*;
use crate::store::memory::Memory;
use crate::store::{get_json, put_json};

const ACCOUNT: &str = "00000000000000000000000000000001";
const NOW: i64 = 1_796_378_400_000;

const RECORD: &str = r#"
id = "rough-pear"
title = "rough-pear"
account = { kind = "home" }
worker = "space"

[capabilities.site]
pin = "^0.2"
placement = "inline"

[capabilities."email.receive"]
pin = "^0.1"
placement = "inline"

[capabilities."email.receive".options]
addresses = ["mail"]

[[borrow]]
name = "rough-pear.example.test"
from = "tenant-a"

[[site]]
name = "main"
bucket = "space-site"
build = ".pigeon/site.toml"
template = "site@1"

[[route]]
hosts = ["rough-pear.example.test"]
path = "/"
site = "main"
"#;

const SETTINGS: &str = r#"
runtime = "0.1.0"
account = "00000000000000000000000000000001"
mail_bucket = "space-mail"
compatibility_date = "2026-11-01"
console = true

[lender]
space = "tenant-a"
name = "rough-pear.example.test"
for = ["site", "mail"]
key = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"

[ledger]
bucket = "space-site"
key = "_pigeon/ledger.json"

[manifest]
bucket = "space-site"
key = "_pigeon/site-manifest.json"

[uploads]
bucket = "space-site"
key = "_pigeon/uploads.json"
"#;

fn ok(result: Value) -> Response {
    Response::new(
        200,
        json!({"success": true, "errors": [], "messages": [], "result": result}).to_string(),
    )
}

/// The account's API in memory: answers by `METHOD path`, tokens minted in turn.
#[derive(Default)]
struct Api {
    minted: RefCell<u32>,
    /// `METHOD path` and the token each call was sent with.
    calls: RefCell<Vec<(String, String)>>,
    /// The upload's parts, by name.
    uploaded: RefCell<Vec<String>>,
    /// The upload's metadata.
    metadata: RefCell<Value>,
    /// The buckets made, which a later read lists.
    buckets: RefCell<Vec<String>>,
    /// The Worker secrets put: the request's body, whole.
    secrets: RefCell<Vec<Value>>,
}

impl pigeon_runtime_transport::Http for Api {
    async fn send(&self, r: &Request, token: &str) -> Result<Response, String> {
        let acct = format!("/accounts/{ACCOUNT}");
        let path = r.path.replace(&acct, "");
        let what = format!("{} {path}", r.method.as_str());
        self.calls
            .borrow_mut()
            .push((what.clone(), token.to_owned()));
        Ok(match what.as_str() {
            "GET /workers/subdomain" => ok(json!({"subdomain": "example"})),
            "GET /workers/scripts" => ok(json!([])),
            "GET /r2/buckets?per_page=1000" => ok(json!({"buckets": self
                .buckets
                .borrow()
                .iter()
                .map(|n| json!({"name": n}))
                .collect::<Vec<_>>()})),
            "GET /tokens/permission_groups" => ok(groups()),
            "GET /tokens?page=1&per_page=50" => ok(json!([])),
            "POST /tokens" => {
                let mut n = self.minted.borrow_mut();
                *n += 1;
                ok(json!({"id": format!("tok-{n}"), "name": "pigeon:rough-pear:x", "value": format!("value-{n}")}))
            }
            "POST /r2/buckets" => {
                if let Body::Json(b) = &r.body
                    && let Some(n) = b["name"].as_str()
                {
                    self.buckets.borrow_mut().push(n.to_owned());
                }
                ok(json!({}))
            }
            w if w.starts_with("POST /workers/scripts/") && w.ends_with("/subdomain") => {
                ok(json!({}))
            }
            w if w.starts_with("PUT /r2/buckets/") && w.ends_with("/lock") => ok(json!({})),
            w if w.starts_with("PUT /workers/scripts/") && w.ends_with("/secrets") => {
                if let Body::Json(b) = &r.body {
                    self.secrets.borrow_mut().push(b.clone());
                }
                ok(json!({"name": "x", "type": "secret_text"}))
            }
            w if w.starts_with("PUT /workers/scripts/") => {
                if let Body::Multipart(parts) = &r.body {
                    *self.uploaded.borrow_mut() = parts.iter().map(|p| p.name.clone()).collect();
                    *self.metadata.borrow_mut() =
                        serde_json::from_slice(&parts[0].bytes).unwrap_or_default();
                }
                ok(json!({"id": "space"}))
            }
            w if w.starts_with("DELETE /tokens/") => ok(json!({})),
            _ => Response::new(
                404,
                json!({"success": false, "errors": [{"code": 7003, "message": "no route"}], "result": null})
                    .to_string(),
            ),
        })
    }
}

fn groups() -> Value {
    let names = [
        group::ACCOUNT_SETTINGS_READ,
        group::WORKERS_SCRIPTS_READ,
        group::WORKERS_SCRIPTS_WRITE,
        group::R2_READ,
        group::R2_WRITE,
        group::MAIL_ADDRESSES_READ,
        group::MAIL_ADDRESSES_WRITE,
    ];
    Value::Array(
        names
            .iter()
            .enumerate()
            .map(|(i, n)| json!({"id": format!("{:032x}", i + 1), "name": n, "scopes": ["com.cloudflare.api.account"]}))
            .collect(),
    )
}

fn env() -> Env {
    Env {
        now_ms: NOW,
        entropy: [7; 32],
    }
}

fn config() -> Config {
    config_of(RECORD, SETTINGS)
}

fn config_of(record: &str, settings: &str) -> Config {
    let space = Space::load(record, settings, &crate::space::offer(), &|_| None).expect("space");
    Config::new(&space, record, settings, None, "rough-pear.example.test").expect("config")
}

fn block<F: std::future::Future>(f: F) -> F::Output {
    pollster::block_on(f)
}

/// Stages `bytes` in the site bucket, as `propose` does.
fn stage(site: &Memory, bytes: &[u8]) -> String {
    let h = sha256_hex(bytes);
    block(site.put(
        &at::stage(&h),
        bytes.to_vec(),
        "application/octet-stream",
        None,
    ))
    .unwrap();
    h
}

fn inputs(site: &Memory) -> Inputs {
    inputs_of(site, RECORD, SETTINGS)
}

fn inputs_of(site: &Memory, record: &str, settings: &str) -> Inputs {
    inputs_with(
        site,
        record,
        settings,
        vec![
            ("index.js", b"export default {}"),
            ("index_bg.wasm", b"\0asm"),
        ],
    )
}

fn inputs_with(site: &Memory, record: &str, settings: &str, files: Vec<(&str, &[u8])>) -> Inputs {
    let page = b"<h1>hi</h1>".to_vec();
    let mut m = Manifest::default();
    m.objects.insert(
        "index.html".into(),
        Entry {
            sha256: stage(site, &page),
            size: page.len() as u64,
            content_type: "text/html; charset=utf-8".into(),
            cache_control: "public, max-age=60".into(),
        },
    );
    let texts = space_texts(None, record, settings);
    let modules = files
        .iter()
        .map(|(n, b)| ModuleRef {
            name: (*n).to_owned(),
            content_type: content_type(n).unwrap().to_owned(),
            sha256: stage(site, b),
        })
        .collect();
    Inputs {
        record: record.into(),
        host: settings.into(),
        site: Some(m),
        bundle: Some(BundleRef {
            digest: Some(bundle_digest(files, &texts)),
            modules,
        }),
    }
}

#[test]
fn the_cron_reads_the_account_and_an_approved_proposal_is_applied() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    block(put_json(&site, keys::LOCK, &Lock::default())).unwrap();
    let console = Console {
        mint_key: Some("parent".into()),
        ..Console::new(&cfg, &site, &mail, &api)
    };

    // The cron: the sweep and the snapshot, on the parent key and a read token, revoked.
    let said = block(console.scheduled(&env()));
    assert!(said.iter().any(|l| l == "swept 0 token(s)"), "{said:?}");
    let (snap, _) = block(get_json::<_, Snapshot>(&site, keys::SNAPSHOT))
        .unwrap()
        .expect("the snapshot is kept");
    assert_eq!(snap.read_at_ms, NOW);
    let tokens = block(console.tokens()).unwrap();
    assert_eq!(tokens.len(), 1);
    assert!(tokens[0].revoked, "the read token is revoked");

    // A proposal, planned here against the snapshot, approved, then run.
    let inputs = inputs(&site);
    let space = cfg.load(&inputs).expect("the proposal is this space's");
    let plan = space
        .plan(
            &snap.read,
            inputs.site.as_ref(),
            inputs.bundle.as_ref().and_then(|b| b.digest.clone()),
            env().day_utc(),
            vec![],
        )
        .expect("plan");
    assert!(!plan.stopped, "{:#?}", plan.lines);
    let mut p = Proposal {
        id: "00aa".into(),
        created_ms: NOW,
        expires_ms: NOW + 60_000,
        status: Status::Approved,
        by: "owner".into(),
        inputs,
        digest: plan.digest.clone(),
        lines: plan.lines.clone(),
        kinds: vec![],
        approval_bundle: plan.approval.bundle.clone(),
        notes: vec![],
        approval: None,
        outcome: None,
        write: None,
        git_token: None,
    };
    p.approval = Some(Approval {
        person: "owner".into(),
        credential: "cred".into(),
        at_ms: NOW,
        binding: console.binding("owner", &p).0,
    });
    block(put_json(&site, &at::proposal("00aa"), &p)).unwrap();
    let o = block(console.run_approved(&env(), "00aa"))
        .unwrap()
        .expect("it ran");
    assert_eq!(
        o.status,
        pigeon_cloud_tokens::Status::Applied,
        "{:?}\n{:#?}",
        o.reason,
        o.log
    );
    let (kept, _) = block(get_json::<_, Proposal>(&site, &at::proposal("00aa")))
        .unwrap()
        .unwrap();
    assert_eq!(kept.status, Status::Applied);
    // The site from the stage, the ledger after it; the Worker with its modules.
    assert_eq!(
        site.objects.borrow()["index.html"].0,
        b"<h1>hi</h1>".to_vec()
    );
    assert!(site.objects.borrow().contains_key("_pigeon/ledger.json"));
    assert_eq!(
        *api.uploaded.borrow(),
        ["metadata", "index.js", "index_bg.wasm"]
    );
    // Every token recorded and revoked; the write token used for the writes only.
    let tokens = block(console.tokens()).unwrap();
    assert!(tokens.iter().all(|t| t.revoked), "{tokens:?}");
    let calls = api.calls.borrow();
    let upload = calls
        .iter()
        .find(|(w, _)| w == "PUT /workers/scripts/space")
        .expect("uploaded");
    assert!(upload.1.starts_with("value-"), "on a minted token");
    assert!(
        calls
            .iter()
            .filter(|(w, _)| w.starts_with("POST /tokens") || w.starts_with("DELETE /tokens"))
            .all(|(_, t)| t == "parent")
    );
}

#[test]
fn without_the_parent_key_nothing_runs() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    block(put_json(&site, keys::LOCK, &Lock::default())).unwrap();
    let console = Console {
        mint_key: None,
        ..Console::new(&cfg, &site, &mail, &api)
    };
    let said = block(console.scheduled(&env()));
    assert!(said.iter().any(|l| l.contains("MINT_KEY")), "{said:?}");
    assert!(api.calls.borrow().is_empty());
}

#[test]
fn a_run_that_stopped_is_marked_failed_by_the_cron() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    block(put_json(&site, keys::LOCK, &Lock::default())).unwrap();
    let console = Console {
        mint_key: None,
        ..Console::new(&cfg, &site, &mail, &api)
    };
    let p = Proposal {
        id: "00bb".into(),
        created_ms: NOW,
        expires_ms: NOW + 60_000,
        status: Status::Running,
        by: "owner".into(),
        inputs: Inputs {
            record: RECORD.into(),
            host: SETTINGS.into(),
            site: None,
            bundle: None,
        },
        digest: "v1:00".into(),
        lines: vec![],
        kinds: vec![],
        approval_bundle: "v1:00".into(),
        notes: vec![],
        approval: None,
        outcome: None,
        write: None,
        git_token: None,
    };
    block(put_json(&site, &at::proposal("00bb"), &p)).unwrap();
    let said = block(console.scheduled(&env()));
    assert!(
        said.iter().any(|l| l == "proposal 00bb: the run stopped"),
        "{said:?}"
    );
    let (kept, _) = block(get_json::<_, Proposal>(&site, &at::proposal("00bb")))
        .unwrap()
        .unwrap();
    assert_eq!(kept.status, Status::Failed);
    assert!(kept.outcome.unwrap().reason.unwrap().contains("stopped"));
}

/// The space with its buckets by role, on runtime 0.2: its site behind the gate, in the one site
/// bucket.
fn by_role() -> (String, String) {
    let record = RECORD
        .replace("worker = \"space\"", "worker = \"rough-pear\"")
        .replace(
            "bucket = \"space-site\"",
            "bucket = \"rough-pear-site\"\nbucket_override = true",
        );
    let settings = r#"
runtime = "0.2.0"
account = "00000000000000000000000000000001"
compatibility_date = "2026-11-01"
console = true

[buckets]
site = "rough-pear-site"
data = "rough-pear-data"
audit = "rough-pear-data-audit"

[audit]

[lender]
space = "tenant-a"
name = "rough-pear.example.test"
for = ["site", "mail"]
key = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
"#;
    (record, settings.to_owned())
}

#[test]
fn the_alarm_runs_an_approved_proposal_on_buckets_by_role_and_audits_it() {
    let (record, settings) = by_role();
    let space = Space::load(&record, &settings, &crate::space::offer(), &|_| None).expect("space");
    let cfg =
        Config::new(&space, &record, &settings, None, "rough-pear.example.test").expect("config");
    let (data, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let (site, audit) = (Memory::default(), Memory::default());
    let console = Console {
        mint_key: Some("parent".into()),
        buckets: vec![
            ("rough-pear-site".into(), &site),
            ("rough-pear-data-audit".into(), &audit),
        ],
        audit: Some(&audit),
        ..Console::new(&cfg, &data, &mail, &api)
    };

    // The hourly tend: no lock object is needed.
    let said = block(console.tend(&env()));
    assert!(said.iter().any(|l| l == "swept 0 token(s)"), "{said:?}");
    let (snap, _) = block(get_json::<_, Snapshot>(&data, keys::SNAPSHOT))
        .unwrap()
        .expect("the snapshot is kept in the data bucket");

    let inputs = inputs_of(&data, &record, &settings);
    let space = cfg.load(&inputs).expect("the proposal is this space's");
    let plan = space
        .plan(
            &snap.read,
            inputs.site.as_ref(),
            inputs.bundle.as_ref().and_then(|b| b.digest.clone()),
            env().day_utc(),
            vec![],
        )
        .expect("plan");
    assert!(!plan.stopped, "{:#?}", plan.lines);
    let mut p = Proposal {
        id: "00cc".into(),
        created_ms: NOW,
        expires_ms: NOW + 60_000,
        status: Status::Approved,
        by: "owner".into(),
        inputs,
        digest: plan.digest.clone(),
        lines: plan.lines.clone(),
        kinds: vec![],
        approval_bundle: plan.approval.bundle.clone(),
        notes: vec![],
        approval: None,
        outcome: None,
        write: None,
        git_token: None,
    };
    p.approval = Some(Approval {
        person: "owner".into(),
        credential: "cred".into(),
        at_ms: NOW,
        binding: console.binding("owner", &p).0,
    });
    block(put_json(&data, &at::proposal("00cc"), &p)).unwrap();

    let said = block(console.alarm(&env(), &["00cc".to_owned()]));
    assert_eq!(said, ["proposal 00cc: Applied"], "{said:?}");
    // The site in the site bucket; the host's objects in the data bucket.
    assert_eq!(
        site.objects.borrow()["index.html"].0,
        b"<h1>hi</h1>".to_vec()
    );
    assert!(data.objects.borrow().contains_key("_pigeon/ledger.json"));
    assert!(
        !site
            .objects
            .borrow()
            .keys()
            .any(|k| k.starts_with("_pigeon/"))
    );
    // The audit lock set; the Worker bound by role, with its executor's object, made once.
    let calls = api.calls.borrow();
    assert!(
        calls
            .iter()
            .any(|(w, _)| w == "PUT /r2/buckets/rough-pear-data-audit/lock")
    );
    let meta = api.metadata.borrow();
    let names: Vec<&str> = meta["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["name"].as_str().unwrap())
        .collect();
    for n in ["SITE", "DATA", "AUDIT", "EXECUTOR", "PIGEON_SPACE"] {
        assert!(names.contains(&n), "{names:?}");
    }
    assert!(!names.contains(&"MAIL") && !names.contains(&"GATED"));
    assert_eq!(
        meta["migrations"],
        json!({"new_tag": "v1", "new_sqlite_classes": ["Executor"]})
    );
    drop(calls);
    // One audit record of the run, kept by day; a second alarm runs nothing again.
    let records: Vec<String> = audit.objects.borrow().keys().cloned().collect();
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(records[0].starts_with("2026/12/04/") && records[0].ends_with("-00cc.json"));
    let r: Value = serde_json::from_slice(&audit.objects.borrow()[&records[0]].0).unwrap();
    assert_eq!(r["kind"], "run");
    assert_eq!(r["by"], "owner");
    assert_eq!(r["run"], "done");
    assert!(!r.to_string().contains("value-"), "never a token's value");
    let again = block(console.alarm(&env(), &["00cc".to_owned()]));
    assert_eq!(again, ["proposal 00cc: not approved; left"]);
}

/// A run that fails after changing the account (here: its buckets made, then the site's bytes
/// missing from the stage) reads the account again. Before, the snapshot kept the read from
/// before the run until the next hourly read, and a proposal made in between was planned
/// against it and refused at its run (found at windy-glue's step 2, runtime 0.17.2).
#[test]
fn a_failed_run_reads_the_account_again() {
    let (record, settings) = by_role();
    let space = Space::load(&record, &settings, &crate::space::offer(), &|_| None).expect("space");
    let cfg =
        Config::new(&space, &record, &settings, None, "rough-pear.example.test").expect("config");
    let (data, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let (site, audit) = (Memory::default(), Memory::default());
    let console = Console {
        mint_key: Some("parent".into()),
        buckets: vec![
            ("rough-pear-site".into(), &site),
            ("rough-pear-data-audit".into(), &audit),
        ],
        audit: Some(&audit),
        ..Console::new(&cfg, &data, &mail, &api)
    };
    block(console.tend(&env()));
    let (snap, _) = block(get_json::<_, Snapshot>(&data, keys::SNAPSHOT))
        .unwrap()
        .expect("a snapshot");
    assert!(snap.read.account.buckets.is_empty());

    let inputs = inputs_of(&data, &record, &settings);
    let space = cfg.load(&inputs).expect("the proposal is this space's");
    let plan = space
        .plan(
            &snap.read,
            inputs.site.as_ref(),
            inputs.bundle.as_ref().and_then(|b| b.digest.clone()),
            env().day_utc(),
            vec![],
        )
        .expect("plan");
    let mut p = Proposal {
        id: "00ee".into(),
        created_ms: NOW,
        expires_ms: NOW + 60_000,
        status: Status::Approved,
        by: "owner".into(),
        inputs,
        digest: plan.digest.clone(),
        lines: plan.lines.clone(),
        kinds: vec![],
        approval_bundle: plan.approval.bundle.clone(),
        notes: vec![],
        approval: None,
        outcome: None,
        write: None,
        git_token: None,
    };
    p.approval = Some(Approval {
        person: "owner".into(),
        credential: "cred".into(),
        at_ms: NOW,
        binding: console.binding("owner", &p).0,
    });
    block(put_json(&data, &at::proposal("00ee"), &p)).unwrap();
    // The page's bytes are gone from the stage: the publish fails after the buckets are made.
    let page = sha256_hex(b"<h1>hi</h1>");
    data.objects.borrow_mut().remove(&at::stage(&page));

    let said = block(console.alarm(&env(), &["00ee".to_owned()]));
    assert_eq!(said, ["proposal 00ee: Failed"], "{said:?}");
    let (snap, _) = block(get_json::<_, Snapshot>(&data, keys::SNAPSHOT))
        .unwrap()
        .expect("a snapshot");
    assert!(
        snap.read
            .account
            .buckets
            .contains(&"rough-pear-site".to_owned()),
        "{:?}",
        snap.read.account.buckets
    );
}

/// A proposal that turns federation on: the snapshot after its apply holds the trust key it
/// made, read with the texts applied, not the settings of the Worker that ran it (which did not
/// federate). Before, the key was missing until the next hourly read, and any proposal made in
/// between was refused at approval.
#[test]
fn the_read_after_an_apply_uses_the_texts_it_applied() {
    let (record, settings) = by_role();
    let space = Space::load(&record, &settings, &crate::space::offer(), &|_| None).expect("space");
    let cfg =
        Config::new(&space, &record, &settings, None, "rough-pear.example.test").expect("config");
    let (data, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let (site, audit) = (Memory::default(), Memory::default());
    let console = Console {
        mint_key: Some("parent".into()),
        buckets: vec![
            ("rough-pear-site".into(), &site),
            ("rough-pear-data-audit".into(), &audit),
        ],
        audit: Some(&audit),
        ..Console::new(&cfg, &data, &mail, &api)
    };
    block(console.tend(&env()));
    let (snap, _) = block(get_json::<_, Snapshot>(&data, keys::SNAPSHOT))
        .unwrap()
        .expect("a snapshot");
    assert_eq!(snap.read.trust_key, None);

    let federating = settings.replace("console = true", "console = true\nfederation = true");
    let inputs = inputs_of(&data, &record, &federating);
    let space = cfg.load(&inputs).expect("the proposal is this space's");
    let plan = space
        .plan(
            &snap.read,
            inputs.site.as_ref(),
            inputs.bundle.as_ref().and_then(|b| b.digest.clone()),
            env().day_utc(),
            vec![],
        )
        .expect("plan");
    assert!(!plan.stopped, "{:#?}", plan.lines);
    let mut p = Proposal {
        id: "00dd".into(),
        created_ms: NOW,
        expires_ms: NOW + 60_000,
        status: Status::Approved,
        by: "owner".into(),
        inputs,
        digest: plan.digest.clone(),
        lines: plan.lines.clone(),
        kinds: vec![],
        approval_bundle: plan.approval.bundle.clone(),
        notes: vec![],
        approval: None,
        outcome: None,
        write: None,
        git_token: None,
    };
    p.approval = Some(Approval {
        person: "owner".into(),
        credential: "cred".into(),
        at_ms: NOW,
        binding: console.binding("owner", &p).0,
    });
    block(put_json(&data, &at::proposal("00dd"), &p)).unwrap();

    let said = block(console.alarm(&env(), &["00dd".to_owned()]));
    assert_eq!(said, ["proposal 00dd: Applied"], "{said:?}");
    let made = data
        .objects
        .borrow()
        .get(pigeon_spaces::host::TRUST_KEY_PUB)
        .map(|o| String::from_utf8_lossy(&o.0).trim().to_owned())
        .expect("the trust key's public half is kept");
    let (snap, _) = block(get_json::<_, Snapshot>(&data, keys::SNAPSHOT))
        .unwrap()
        .expect("a snapshot");
    assert_eq!(snap.read.trust_key.as_deref(), Some(made.as_str()));
}

#[test]
fn a_decision_is_audited_without_values() {
    let p = Proposal {
        id: "00dd".into(),
        created_ms: NOW,
        expires_ms: NOW + 60_000,
        status: Status::Pending,
        by: "wbp-1".into(),
        inputs: Inputs {
            record: RECORD.into(),
            host: SETTINGS.into(),
            site: None,
            bundle: None,
        },
        digest: "v1:ab".into(),
        lines: vec!["create bucket x".into()],
        kinds: vec![],
        approval_bundle: "v1:00".into(),
        notes: vec![],
        approval: None,
        outcome: None,
        write: None,
        git_token: None,
    };
    let r = super::proposals::decision_record(&p, "wbp-1", "owner", false, NOW);
    let v = serde_json::to_value(&r).unwrap();
    assert_eq!(v["kind"], "decision");
    assert_eq!(v["approve"], false);
    assert_eq!(v["actor"], "wbp-1");
    assert_eq!(v["line"], format!("proposal {} rejected by owner", p.id));
    // A proposer key's label is in the line; the actor stays the id filed (plan.md I3).
    let labelled = super::proposals::decision_record(&p, "claude (wbp-1)", "owner", true, NOW);
    let v = serde_json::to_value(&labelled).unwrap();
    assert_eq!(v["actor"], "wbp-1");
    assert_eq!(
        v["line"],
        format!(
            "proposal {} approved by owner, proposed by claude (wbp-1)",
            p.id
        )
    );
    assert_eq!(v["subjects"], json!(["create bucket x"]));
    assert!(!v.to_string().contains("rough-pear"), "no record text: {v}");
}

#[test]
fn a_stopped_run_is_applied_after_the_worker_s_own_upload_and_says_how_far_a_publish_got() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let inputs = inputs(&site);
    let digest = inputs.bundle.as_ref().unwrap().digest.clone().unwrap();
    let running = |id: &str, lines: Vec<String>| Proposal {
        id: id.into(),
        created_ms: NOW,
        expires_ms: NOW + 60_000,
        status: Status::Running,
        by: "owner".into(),
        inputs: inputs.clone(),
        digest: "v1:00".into(),
        lines,
        kinds: vec![],
        approval_bundle: "v1:00".into(),
        notes: vec![],
        approval: None,
        outcome: None,
        write: None,
        git_token: None,
    };
    // One whose plan uploads the Worker, which carries its bundle; one whose plan does not.
    let up = running("00ee", vec!["upload a new version of Worker space".into()]);
    let not = running("00ff", vec!["create bucket x".into()]);
    block(put_json(&site, &at::proposal("00ee"), &up)).unwrap();
    block(put_json(&site, &at::proposal("00ff"), &not)).unwrap();
    block(put_json(
        &site,
        "_pigeon/uploads.json",
        &json!({"bundles": {"space": digest}}),
    ))
    .unwrap();
    // One whose publish stopped partway, having kept how far it got.
    let publishing = running(
        "00dd",
        vec!["publish site main to bucket space-site: 3 to upload, 0 to delete".into()],
    );
    block(put_json(&site, &at::proposal("00dd"), &publishing)).unwrap();
    block(put_json(
        &site,
        &pigeon_web::publish::landed_key("_pigeon/site-manifest.json"),
        &pigeon_web::publish::Landed {
            run: "00dd".into(),
            output: inputs.site.as_ref().unwrap().output.clone(),
            put: 1,
            of: 3,
        },
    ))
    .unwrap();
    let ids = block(console.stopped_runs(NOW)).unwrap();
    assert_eq!(ids.len(), 3);
    let read = |id: &str| {
        block(get_json::<_, Proposal>(&site, &at::proposal(id)))
            .unwrap()
            .unwrap()
            .0
    };
    let reason = |id: &str| read(id).outcome.unwrap().reason.unwrap_or_default();
    assert_eq!(read("00ee").status, Status::Applied);
    assert_eq!(read("00ff").status, Status::Failed);
    assert!(reason("00ff").starts_with("the run stopped before it ended"));
    assert_eq!(read("00dd").status, Status::Failed);
    assert!(
        reason("00dd").starts_with("stopped after 1 of 3 uploads of the site's publish"),
        "{}",
        reason("00dd")
    );
}

/// plan.md D1: a bundle that carries release.json is planned with the inline versions it
/// names, so a release that moves `site` plans the same here as in the new command line.
#[test]
fn a_release_names_what_its_worker_runs_inline_and_the_pin_holds() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let js: &[u8] = b"export default {}";
    let wasm: &[u8] = b"\0asm";
    let release = br#"{"version": "0.1.0", "inline": {"site": "0.2.9"}}"#;
    let files = |r: &'static [u8]| -> Vec<(&'static str, &'static [u8])> {
        vec![
            ("index.js", js),
            ("index_bg.wasm", wasm),
            (RELEASE_FILE.0, r),
        ]
    };

    // Without release.json: this build's versions.
    let plain = inputs(&site);
    let offer = block(console.offer_for(&plain)).expect("the build's offer");
    assert_eq!(offer, cfg.offer);

    // With it: the release's, in the plan's upload.
    let with = inputs_with(&site, RECORD, SETTINGS, files(release));
    let offer = block(console.offer_for(&with)).expect("the release's offer");
    let space = cfg.load_with(&with, &offer).expect("loads");
    let read = pigeon_spaces_host::Read::default();
    let plan = space
        .plan(&read, with.site.as_ref(), None, env().day_utc(), vec![])
        .expect("plan");
    let text = serde_json::to_string(&plan).unwrap();
    assert!(text.contains("site@0.2.9"), "{text}");

    // A release for another runtime than the settings name is refused; one naming what this
    // build does not carry inline is planned without it (a release that adds a capability).
    let other = inputs_with(
        &site,
        RECORD,
        SETTINGS,
        files(br#"{"version": "0.2.0", "inline": {"site": "0.9.0"}}"#),
    );
    let e = block(console.offer_for(&other)).unwrap_err();
    assert!(e.contains("not the 0.1.0"), "{e}");
    let unknown = inputs_with(
        &site,
        RECORD,
        SETTINGS,
        files(br#"{"version": "0.1.0", "inline": {"email.import": "1.0.0"}}"#),
    );
    let offer = block(console.offer_for(&unknown)).expect("passed over");
    assert_eq!(offer, cfg.offer);

    // The settings' pin: a bundle that does not make it is refused, one that does is taken.
    let pinned = |pin: &str| {
        SETTINGS.replace(
            "runtime = \"0.1.0\"",
            &format!("runtime = \"0.1.0\"\nbundle = \"{pin}\""),
        )
    };
    let wrong = pinned("sha256:0000000000000000000000000000000000000000000000000000000000000000");
    let cfg_wrong = config_of(RECORD, &wrong);
    let c = Console::new(&cfg_wrong, &site, &mail, &api);
    let e = block(c.offer_for(&inputs_with(&site, RECORD, &wrong, files(release)))).unwrap_err();
    assert!(e.contains("the host's settings pin"), "{e}");
    let made = pigeon_spaces_plan::host::run::bundle_digest(files(release), None);
    let right = pinned(&made);
    let cfg_right = config_of(RECORD, &right);
    let c = Console::new(&cfg_right, &site, &mail, &api);
    block(c.offer_for(&inputs_with(&site, RECORD, &right, files(release)))).expect("pinned");
}

#[test]
fn the_owner_s_page_is_where_the_config_says_and_the_old_path_redirects() {
    // Today's: `/console/`, `/console` redirecting to it.
    assert_eq!(page_answer(PAGE, "/console/", true), Some(PageAnswer::Page));
    assert_eq!(
        page_answer(PAGE, "/console", true),
        Some(PageAnswer::Redirect)
    );
    assert_eq!(page_answer(PAGE, "/", true), None);
    // At the root (plan.md E3): `/`, and both old paths redirecting to it.
    assert_eq!(page_answer("/", "/", true), Some(PageAnswer::Page));
    assert_eq!(
        page_answer("/", "/console/", true),
        Some(PageAnswer::Redirect)
    );
    assert_eq!(
        page_answer("/", "/console", true),
        Some(PageAnswer::Redirect)
    );
    assert_eq!(page_answer("/", "/about/", true), None);
    // Only a GET.
    assert_eq!(page_answer("/", "/", false), None);
    // The config takes the space's: the record above routes its site on the lent name.
    assert_eq!(config().page.as_deref(), Some(PAGE));
}

/// The command line sees a proposal through on its proposer key: the Worker that answers (its
/// version and routes) and each proposal's status and outcome, newest first; nobody else.
#[test]
fn a_proposer_reads_the_status_of_its_proposals_and_the_worker() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let inputs = inputs(&site);
    for (id, at, status) in [
        ("00aa", NOW - 10, Status::Applied),
        ("00bb", NOW, Status::Pending),
    ] {
        let p = Proposal {
            id: id.into(),
            created_ms: at,
            expires_ms: at + 60_000,
            status,
            by: "cli".into(),
            inputs: inputs.clone(),
            digest: format!("v1:{id}"),
            lines: vec!["upload a new version of Worker space".into()],
            kinds: vec!["change".into()],
            approval_bundle: String::new(),
            notes: vec![],
            approval: None,
            outcome: None,
            write: None,
            git_token: None,
        };
        block(put_json(&site, &at::proposal(id), &p)).unwrap();
    }
    let req = Req {
        method: "GET",
        path: super::STATUS,
        cookie: None,
        authorization: None,
        origin: None,
        body: &[],
    };
    let r = block(console.route(&Who::Proposer { id: "cli".into() }, &req, &env()));
    let Some(Reply::Json { status, body, .. }) = r else {
        panic!("{r:?}");
    };
    assert_eq!(status, 200);
    assert_eq!(body["worker"], env!("CARGO_PKG_VERSION"));
    assert_eq!(body["routes"], cfg.routes.as_str());
    assert!(cfg.routes.starts_with("v1:"), "{}", cfg.routes);
    let ids: Vec<_> = body["proposals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["id"].as_str().unwrap(), p["word"].as_str().unwrap()))
        .collect();
    assert_eq!(ids, [("00bb", "waiting"), ("00aa", "applied")]);
    assert_eq!(body["proposals"][0]["kinds"], json!(["change"]));
    assert!(
        !body.to_string().contains("\"inputs\""),
        "no inputs in the status"
    );
    // Without a key: not the console's (refused).
    assert!(block(console.route(&Who::Nobody, &req, &env())).is_none());
}

/// An agent's proposals are told apart by its key's label (plan.md I3): the status lists it
/// beside the id filed, and so does the shared read of the proposals; a proposal filed by the
/// owner, or by a key with no label, is as before.
#[test]
fn a_proposer_key_s_label_is_shown_beside_its_proposals() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let inputs = inputs(&site);
    let id = "dea7f4ebe1e6";
    for (h, label) in [
        (format!("{id}{}", "0".repeat(52)), "claude"),
        (format!("0123456789ab{}", "0".repeat(52)), ""),
    ] {
        let p = pigeon_web_console::host::Proposer {
            label: label.into(),
            created_ms: NOW - 1_000,
            expires_ms: NOW + 1_000,
            revoked: false,
        };
        block(put_json(&site, &at::proposer(&h), &p)).unwrap();
    }
    for (pid, by) in [("00aa", OWNER), ("00bb", id), ("00cc", "0123456789ab")] {
        let p = Proposal {
            id: pid.into(),
            created_ms: NOW,
            expires_ms: NOW + 60_000,
            status: Status::Pending,
            by: by.into(),
            inputs: inputs.clone(),
            digest: format!("v1:{pid}"),
            lines: vec!["upload a new version of Worker space".into()],
            kinds: vec!["change".into()],
            approval_bundle: String::new(),
            notes: vec![],
            approval: None,
            outcome: None,
            write: None,
            git_token: None,
        };
        block(put_json(&site, &at::proposal(pid), &p)).unwrap();
    }
    let req = Req {
        method: "GET",
        path: super::STATUS,
        cookie: None,
        authorization: None,
        origin: None,
        body: &[],
    };
    let r = block(console.route(&Who::Proposer { id: id.into() }, &req, &env()));
    let Some(Reply::Json {
        status: 200, body, ..
    }) = r
    else {
        panic!("{r:?}");
    };
    let by: std::collections::BTreeMap<&str, (&str, Value)> = body["proposals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["id"].as_str().unwrap(),
                (p["by"].as_str().unwrap(), p["by_label"].clone()),
            )
        })
        .collect();
    assert_eq!(by["00bb"], (id, json!("claude")));
    assert_eq!(by["00aa"], (OWNER, Value::Null));
    assert_eq!(by["00cc"], ("0123456789ab", Value::Null));
    // Shared with an approver's console: who proposed each, in words.
    let proposals = block(console.proposals()).unwrap();
    let labels = block(console.proposer_labels(proposals.iter().map(|p| p.by.as_str())));
    let shared = crate::federation::proposals_view(&proposals, &[], &labels, true, NOW);
    let words: std::collections::BTreeMap<&str, Value> = shared["proposals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["id"].as_str().unwrap(), p["by"].clone()))
        .collect();
    assert_eq!(words["00bb"], json!("claude (dea7f4ebe1e6)"));
    assert_eq!(words["00cc"], json!("0123456789ab"));
    // Only a proposer key is named across: not the owner (nor a delegate's name).
    assert_eq!(words["00aa"], Value::Null);
    // The page's card says it too.
    let words = block(console.by_words(&proposals));
    assert!(
        words.contains(&"claude (dea7f4ebe1e6)".to_owned()),
        "{words:?}"
    );
}

/// The command line asks for a read of the space's Artifacts before the record names them
/// (plan.md A3): kept a day, and the executor told to read now; the snapshot job then reads
/// them as the record's own (cloud.cloudflare's `also_artifacts`).
#[test]
fn a_proposer_asks_the_executor_to_read_the_spaces_artifacts() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    assert!(!block(console.artifacts_asked(NOW)).unwrap());
    let req = Req {
        method: "POST",
        path: pigeon_runtime_transport::console::READ_PATH,
        cookie: None,
        authorization: None,
        origin: None,
        body: br#"{"artifacts": true}"#,
    };
    let who = Who::Proposer { id: "cli".into() };
    let r = block(console.route(&who, &req, &env()));
    let Some(Reply::Json {
        status: 202, body, ..
    }) = r
    else {
        panic!("{r:?}");
    };
    assert_eq!(body["artifacts"], json!(true));
    assert!(console.take_read_now());
    assert!(block(console.artifacts_asked(NOW)).unwrap());
    // A day later it is no longer read for.
    assert!(!block(console.artifacts_asked(NOW + PROPOSAL_TTL_MS)).unwrap());
    // Neither zones nor Artifacts: refused.
    let empty = Req {
        body: br#"{}"#,
        ..req
    };
    let r = block(console.route(&who, &empty, &env()));
    assert!(matches!(r, Some(Reply::Json { status: 422, .. })), "{r:?}");
}

/// A read that fails says why in the status (`read_failed`) until one succeeds: here, Artifacts
/// asked for on an account whose permission groups hold none (found at damp-jazz's cutover,
/// where the reason was only in the Worker's log).
#[test]
fn a_failed_read_says_why_in_the_status_until_one_succeeds() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console {
        mint_key: Some("parent".into()),
        ..Console::new(&cfg, &site, &mail, &api)
    };
    let status = |console: &Console<'_, Memory, Api>| {
        let mut req = post(&cfg, STATUS, b"");
        req.method = "GET";
        match block(console.route(&Who::Proposer { id: "cli".into() }, &req, &env())) {
            Some(Reply::Json { body, .. }) => body,
            r => panic!("{r:?}"),
        }
    };
    block(put_json(&site, keys::ARTIFACTS_ASKED, &NOW)).unwrap();
    block(console.refresh(&env()));
    let st = status(&console);
    let reason = st["read_failed"]["reason"].as_str().unwrap_or_default();
    assert!(reason.contains("Artifacts Read"), "{st:#}");
    assert_eq!(st["read_failed"]["at_ms"], json!(NOW));

    // Not asked any more: the read succeeds and the failure is gone.
    block(site.delete(keys::ARTIFACTS_ASKED)).unwrap();
    block(console.refresh(&env()));
    let st = status(&console);
    assert!(st["read_failed"].is_null(), "{st:#}");
    assert_eq!(st["read_at_ms"], json!(NOW));
}

/// The command line asks for a zone the record does not name yet: kept a day, newest first,
/// and the executor told to read now; a name that is no zone's is refused.
#[test]
fn a_proposer_asks_the_executor_to_look_for_a_zone() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let ask = |body: &'static str| Req {
        method: "POST",
        path: pigeon_runtime_transport::console::READ_PATH,
        cookie: None,
        authorization: None,
        origin: None,
        body: body.as_bytes(),
    };
    let who = Who::Proposer { id: "cli".into() };
    let r = block(console.route(&who, &ask(r#"{"zones": ["Example-B.test."]}"#), &env()));
    assert!(matches!(r, Some(Reply::Json { status: 202, .. })), "{r:?}");
    assert!(console.take_read_now());
    let asked = block(console.zones_asked(NOW)).unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].name, "example-b.test");
    // A day later it is no longer looked for.
    assert!(
        block(console.zones_asked(NOW + PROPOSAL_TTL_MS))
            .unwrap()
            .is_empty()
    );
    // Not a zone's name.
    for bad in [
        r#"{"zones": ["localhost"]}"#,
        r#"{"zones": ["a b.test"]}"#,
        r#"{"zones": []}"#,
    ] {
        let r = block(console.route(&who, &ask(bad), &env()));
        assert!(
            matches!(r, Some(Reply::Json { status: 422, .. })),
            "{bad}: {r:?}"
        );
    }
    assert!(!console.take_read_now());
    // Nobody: not the console's (refused).
    assert!(
        block(console.route(
            &Who::Nobody,
            &ask(r#"{"zones": ["example-b.test"]}"#),
            &env()
        ))
        .is_none()
    );
}

/// The settings, headless: approved from platform-b by its home space's owner.
fn headless_settings() -> String {
    SETTINGS.replace(
        "console = true",
        "console = \"headless\"\nfederation = true\napprovers = [\"owner:home-b@platform-b.example.test\"]",
    )
}

/// The space's console as a headless Worker runs it: no page.
fn headless_config() -> Config {
    let mut cfg = config();
    cfg.settings = pigeon_spaces::host::HostSettings::parse("host.toml", &headless_settings())
        .expect("settings");
    cfg.page = None;
    cfg
}

fn owner_session() -> auth::SessionRecord {
    serde_json::from_value(json!({
        "person": "owner", "credential": "cred-a", "created_ms": NOW,
        "expires_ms": NOW + 3_600_000, "id_hash": "s1",
    }))
    .unwrap()
}

fn post<'a>(cfg: &'a Config, path: &'a str, body: &'a [u8]) -> Req<'a> {
    Req {
        method: "POST",
        path,
        cookie: None,
        authorization: None,
        origin: Some(cfg.origin()),
        body,
    }
}

/// A headless console signs nobody in: a session made before it was headless is not one, and
/// no owner's route answers, even for an owner.
#[test]
fn a_headless_console_answers_no_owner_s_route() {
    let on = config();
    let cfg = headless_config();
    assert!(cfg.headless() && !on.headless());
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let cookie = block(Console::new(&on, &site, &mail, &api).new_session(&env(), "owner", "c"))
        .expect("a session");
    let cookie = cookie.split(';').next().unwrap().to_owned();
    let console = Console::new(&cfg, &site, &mail, &api);
    let mut req = post(&cfg, "/console/", b"");
    req.method = "GET";
    req.cookie = Some(&cookie);
    assert!(matches!(
        block(Console::new(&on, &site, &mail, &api).who(&req, NOW)),
        Who::Owner(_)
    ));
    assert!(matches!(block(console.who(&req, NOW)), Who::Nobody));

    let owner = Who::Owner(owner_session());
    for (method, path) in [
        ("GET", "/console/"),
        ("GET", "/console"),
        ("GET", "/"),
        ("GET", JS),
        ("GET", CSS),
        ("POST", "/_pigeon/console/approve/begin"),
        ("POST", "/_pigeon/console/approve/finish"),
        ("POST", "/_pigeon/console/reject"),
        ("POST", "/_pigeon/console/passkeys/begin"),
        ("POST", "/_pigeon/console/passkeys/finish"),
        ("POST", "/_pigeon/console/proposers"),
        ("POST", "/_pigeon/console/proposers/revoke"),
        ("POST", "/_pigeon/console/signout"),
        ("GET", STATUS),
    ] {
        let mut r = post(&cfg, path, br#"{"id":"00aa"}"#);
        r.method = method;
        assert!(
            block(console.route(&owner, &r, &env())).is_none(),
            "{method} {path}"
        );
    }
}

/// A headless console's gate endpoints answer as the lender's decoy for a name never given:
/// a fresh challenge with nothing kept, every verify and enrolment refused.
#[test]
fn a_headless_console_s_gate_is_the_decoy_s() {
    use crate::gate::{NoPasskeys, Passkeys, Verdict};
    let cfg = headless_config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console {
        enrol: Some("anything".into()),
        ..Console::new(&cfg, &site, &mail, &api)
    };
    let host = "rough-pear.example.test";
    assert_eq!(
        block(console.challenge(&env(), host)),
        block(NoPasskeys.challenge(&env(), host))
    );
    assert!(site.objects.borrow().is_empty(), "no challenge kept");
    assert_eq!(block(console.verify(&env(), host, b"{}")), Verdict::Refused);
    assert_eq!(
        block(console.enrol_options(&env(), br#"{"code":"x"}"#)),
        None
    );
    assert_eq!(block(console.enrol(&env(), b"{}")), Verdict::Refused);
    assert!(block(console.session(Some("__Host-pigeon-gate=x"))).is_none());
}

/// A proposer's routes are a headless console's as they were: the status read here.
#[test]
fn a_headless_console_answers_a_proposer() {
    let cfg = headless_config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let mut req = post(&cfg, STATUS, b"");
    req.method = "GET";
    let r = block(console.route(&Who::Proposer { id: "cli".into() }, &req, &env()));
    assert!(matches!(r, Some(Reply::Json { status: 200, .. })), "{r:?}");
    for p in [
        STATUS,
        "/_pigeon/console/account",
        "/_pigeon/console/proposals",
        "/_pigeon/stage/missing",
        "/_pigeon/stage/ab",
        pigeon_runtime_transport::console::READ_PATH,
    ] {
        assert!(proposer_path(p), "{p}");
    }
    for p in ["/console/", "/_pigeon/console/approve/begin", JS] {
        assert!(!proposer_path(p), "{p}");
    }
}

/// The lock-out guard: a proposal that makes the console headless is not approved with a
/// passkey here (its approvers approve it from their own consoles); any other is.
#[test]
fn a_proposal_that_makes_the_console_headless_is_not_approved_here() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let open = |id: &str, host: String| Proposal {
        id: id.into(),
        created_ms: NOW,
        expires_ms: NOW + 60_000,
        status: Status::Pending,
        by: "cli".into(),
        inputs: Inputs {
            record: RECORD.into(),
            host,
            site: None,
            bundle: None,
        },
        digest: "v1:00".into(),
        lines: vec![],
        kinds: vec![],
        approval_bundle: "v1:00".into(),
        notes: vec![],
        approval: None,
        outcome: None,
        write: None,
        git_token: None,
    };
    block(put_json(
        &site,
        &at::proposal("00aa"),
        &open("00aa", headless_settings()),
    ))
    .unwrap();
    block(put_json(
        &site,
        &at::proposal("00bb"),
        &open("00bb", SETTINGS.into()),
    ))
    .unwrap();
    let owner = Who::Owner(owner_session());
    for path in [
        "/_pigeon/console/approve/begin",
        "/_pigeon/console/approve/finish",
    ] {
        let body = if path.ends_with("begin") {
            br#"{"id":"00aa"}"#.to_vec()
        } else {
            br#"{"id":"00aa","assertion":{"id":"c","clientDataJSON":"","authenticatorData":"","signature":""}}"#.to_vec()
        };
        let r = block(console.route(&owner, &post(&cfg, path, &body), &env()));
        let Some(Reply::Json { status, body, .. }) = r else {
            panic!("{path}: {r:?}");
        };
        assert_eq!(status, 409, "{path}: {body}");
        assert!(body.to_string().contains("headless"), "{body}");
    }
    let r = block(console.route(
        &owner,
        &post(&cfg, "/_pigeon/console/approve/begin", br#"{"id":"00bb"}"#),
        &env(),
    ));
    assert!(matches!(r, Some(Reply::Json { status: 200, .. })), "{r:?}");
}

/// A proposer's request to the dry plan or to propose, with `body`.
fn proposer_post<'a>(path: &'a str, body: &'a [u8]) -> Req<'a> {
    Req {
        method: "POST",
        path,
        cookie: None,
        authorization: None,
        origin: None,
        body,
    }
}

/// The executor's snapshot of an empty account, read 5 ms before [`NOW`].
fn keep_empty_snapshot(site: &Memory) {
    let snapshot = Snapshot {
        read: pigeon_spaces_host::Read::default(),
        read_at_ms: NOW - 5,
    };
    block(put_json(site, keys::SNAPSHOT, &snapshot)).unwrap();
}

/// The dry plan answers what a proposal of the same inputs plans here, and keeps nothing; a
/// proposal of that digest is taken. Only for a proposer's (or the owner's) key.
#[test]
fn the_dry_plan_is_what_a_proposal_plans_and_keeps_nothing() {
    use pigeon_runtime_transport::console::{PLAN_PATH, PlanView};
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    block(put_json(&site, keys::LOCK, &Lock::default())).unwrap();
    let console = Console {
        mint_key: Some("parent".into()),
        ..Console::new(&cfg, &site, &mail, &api)
    };
    block(console.scheduled(&env()));
    let inputs = inputs(&site);
    let before = site.objects.borrow().len();
    let body = serde_json::to_vec(&json!({ "inputs": inputs })).unwrap();
    let who = Who::Proposer { id: "cli".into() };

    let r = block(console.route(&who, &proposer_post(PLAN_PATH, &body), &env()));
    let Some(Reply::Json { status, body, .. }) = r else {
        panic!("{r:?}");
    };
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["ok"], true);
    let view: PlanView = serde_json::from_value(body).unwrap();
    assert_eq!(view.worker, env!("CARGO_PKG_VERSION"));
    assert_eq!(view.read_at_ms, Some(NOW));
    assert!(view.inline.contains_key("site"), "{view:?}");
    assert!(!view.steps.is_empty() && view.changes > 0, "{view:?}");
    assert!(view.steps.iter().all(|s| s.digest.starts_with("v1:")));
    assert_eq!(view.publish.len(), 1, "{view:?}");
    assert_eq!(view.publish[0].put, 1);
    assert_eq!(site.objects.borrow().len(), before, "nothing kept");
    assert!(block(console.proposals()).unwrap().is_empty());

    // The same inputs proposed at that digest are taken.
    let sub = json!({ "inputs": inputs, "digest": view.digest, "read_at_ms": NOW });
    let sub = serde_json::to_vec(&sub).unwrap();
    let r = block(console.route(
        &who,
        &proposer_post("/_pigeon/console/proposals", &sub),
        &env(),
    ));
    let Some(Reply::Json { status, body, .. }) = r else {
        panic!("{r:?}");
    };
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["digest"], view.digest.as_str());

    // A body that is not a proposal's inputs; nobody's request.
    let r = block(console.route(&who, &proposer_post(PLAN_PATH, b"{\"x\":1}"), &env()));
    assert!(
        matches!(r, Some(Reply::Json { status, .. }) if (400..500).contains(&status)),
        "{r:?}"
    );
    let body = serde_json::to_vec(&json!({ "inputs": inputs })).unwrap();
    assert!(block(console.route(&Who::Nobody, &proposer_post(PLAN_PATH, &body), &env())).is_none());
    assert!(proposer_path(PLAN_PATH));
}

/// A proposal planned otherwise is refused with the plan here, and says why only as far as it
/// can tell: the snapshot moved when the proposal names another read than the one kept;
/// another runtime's planning otherwise.
#[test]
fn a_proposal_planned_otherwise_is_refused_with_the_plan_here() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    keep_empty_snapshot(&site);
    let inputs = inputs(&site);
    let who = Who::Proposer { id: "cli".into() };
    let refusal = |read_at_ms: Option<i64>| {
        let mut sub = json!({ "inputs": inputs, "digest": "v1:00" });
        if let Some(at) = read_at_ms {
            sub["read_at_ms"] = json!(at);
        }
        let sub = serde_json::to_vec(&sub).unwrap();
        let r = block(console.route(
            &who,
            &proposer_post("/_pigeon/console/proposals", &sub),
            &env(),
        ));
        let Some(Reply::Json { status, body, .. }) = r else {
            panic!("{r:?}");
        };
        assert_eq!(status, 409, "{body}");
        body
    };

    let moved = refusal(Some(NOW - 60_000));
    assert_eq!(moved["why"], "snapshot_moved");
    assert!(
        moved["error"].as_str().unwrap().contains("snapshot moved"),
        "{moved}"
    );
    let logic = format!("different logic (worker {})", env!("CARGO_PKG_VERSION"));
    for body in [refusal(Some(NOW - 5)), refusal(None)] {
        assert_eq!(body["why"], "planned_differently", "{body}");
        let error = body["error"].as_str().unwrap();
        assert!(!error.contains("snapshot moved"), "{error}");
        assert!(error.contains(&logic), "{error}");
    }
    let body = refusal(None);
    assert_eq!(body["ok"], false);
    assert_eq!(body["proposed"], "v1:00");
    assert_eq!(body["worker"], env!("CARGO_PKG_VERSION"));
    assert_eq!(body["read_at_ms"], NOW - 5);
    assert_eq!(body["routes"], cfg.routes.as_str());
    assert!(body["digest"].as_str().unwrap().starts_with("v1:"));
    assert!(body["approval_bundle"].as_str().unwrap().starts_with("v1:"));
    assert!(body["inline"]["site"].is_string(), "{body}");
    assert_eq!(body["publish"][0]["put"], 1, "{body}");
    let step = &body["steps"][0];
    assert!(step["kind"].is_string() && step["digest"].is_string() && step["line"].is_string());
    assert!(
        !body.to_string().contains("<h1>"),
        "no value in the refusal"
    );
    assert!(
        block(console.proposals()).unwrap().is_empty(),
        "nothing kept"
    );
}

/// The status says what the console takes beyond 0.4.0's, so the command line sends a
/// proposal's read, asks for a dry plan and sets a secret only where they are read.
#[test]
fn the_status_lists_the_features_the_command_line_may_use() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let mut req = post(&cfg, STATUS, b"");
    req.method = "GET";
    let r = block(console.route(&Who::Proposer { id: "cli".into() }, &req, &env()));
    let Some(Reply::Json { body, .. }) = r else {
        panic!("{r:?}");
    };
    assert_eq!(
        body["features"],
        json!([
            "read_at_ms",
            "plan",
            "writes",
            "secret",
            "delegated",
            "secret_remote",
            "restart",
            "import",
            "import_compare",
            "import_retry",
            "git",
            "read_artifacts",
            "bucket_read",
            "export",
            "dehydrate",
            "transcode",
            "apps",
            "hydrate_retry",
            "lighter_copy"
        ])
    );
}

use pigeon_web_console::host;

/// A proposal of the synthetic history: made `n` minutes ago, waiting or applied.
fn past(n: i64, status: Status) -> Proposal {
    Proposal {
        id: format!("{n:04x}"),
        created_ms: NOW - n * 60_000,
        expires_ms: NOW - n * 60_000 + PROPOSAL_TTL_MS,
        status,
        by: "cli".into(),
        inputs: Inputs {
            record: "the record".into(),
            host: "the settings".into(),
            site: None,
            bundle: None,
        },
        digest: format!("v1:{n:04x}"),
        lines: vec![format!("change {n}")],
        kinds: vec!["change".into()],
        approval_bundle: String::new(),
        notes: vec![],
        approval: None,
        outcome: None,
        write: None,
        git_token: None,
    }
}

/// A history to read: `proposals` proposals (the newest three waiting), `tokens` minted
/// tokens, `mail` stored messages, two passkeys, three proposer keys and the account's
/// snapshot.
fn history(site: &Memory, mail: &Memory, proposals: i64, tokens: i64, records: i64) {
    block(async {
        for n in 1..=proposals {
            let status = if n <= 3 {
                Status::Pending
            } else {
                Status::Applied
            };
            put_json(site, &at::proposal(&format!("{n:04x}")), &past(n, status))
                .await
                .unwrap();
        }
        for n in 0..tokens {
            let t = json!({"id": format!("tok-{n}"), "name": "pigeon:rough-pear:x", "purpose": "write",
                "minted_ms": NOW - n * 1000, "revoked": true, "proposal": format!("{n:04x}")});
            put_json(site, &at::token(&format!("tok-{n}")), &t)
                .await
                .unwrap();
        }
        for n in 0..records {
            put_json(
                mail,
                &format!("{}{n:06}.json", page::MAIL_RECORDS),
                &json!({}),
            )
            .await
            .unwrap();
        }
        for id in ["cred-a", "cred-b"] {
            let k = json!({"credential": {"id": id, "person": "owner", "rp_id": "rough-pear.example.test",
                "point": "AA"}, "added_ms": NOW, "how": "enrolment"});
            put_json(site, &at::passkey(&hash(id)), &k).await.unwrap();
        }
        for n in 0..3 {
            let p =
                json!({"label": format!("key {n}"), "created_ms": NOW - n, "expires_ms": NOW + 1});
            put_json(site, &at::proposer(&format!("{n:064x}")), &p)
                .await
                .unwrap();
        }
        let snapshot = format!(
            "{{\"read\": {{\"zones\": [{}]}}, \"read_at_ms\": {NOW}}}",
            vec!["{\"name\": \"example.test\"}"; 500].join(",")
        );
        site.put(
            keys::SNAPSHOT,
            snapshot.into_bytes(),
            "application/json",
            None,
        )
        .await
        .unwrap();
    });
}

/// What the console's page read before it was split: the session, every proposal, passkey,
/// token and proposer key one by one, every mail record listed, the whole snapshot.
fn read_as_before(console: &Console<'_, Memory, Api>, cookie: &str) {
    block(async {
        let mut req = post(console.cfg, PAGE, b"");
        req.method = "GET";
        req.cookie = Some(cookie);
        console.who(&req, NOW).await;
        console.proposals().await.unwrap();
        console.passkeys().await.unwrap();
        console.tokens().await.unwrap();
        console.proposers().await.unwrap();
        console.mail.list(page::MAIL_RECORDS).await.unwrap();
        get_json::<_, Value>(console.state, keys::SNAPSHOT)
            .await
            .unwrap();
    });
}

fn ops(site: &Memory, mail: &Memory) -> usize {
    let n = site.asked.borrow().len() + mail.asked.borrow().len();
    site.asked.borrow_mut().clear();
    mail.asked.borrow_mut().clear();
    n
}

/// The owner's first load, as the Worker answers it: who it is, then the page.
fn first_load(console: &Console<'_, Memory, Api>, cookie: &str) -> String {
    block(async {
        let mut req = post(console.cfg, PAGE, b"");
        req.method = "GET";
        req.cookie = Some(cookie);
        let who = console.who(&req, NOW).await;
        console.mark("session");
        let r = console.route(&who, &req, &env()).await;
        match r {
            Some(Reply::Html { body, .. }) => body,
            other => panic!("{other:?}"),
        }
    })
}

/// The first load reads a fixed number of objects, whatever the history: measured on 40
/// proposals, 60 minted tokens and 2 000 stored messages, then on twice the proposals.
#[test]
fn the_first_load_reads_a_fixed_number_of_objects_whatever_the_history() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    history(&site, &mail, 40, 60, 2000);
    let console = Console::new(&cfg, &site, &mail, &api);
    let cookie = block(console.new_session(&env(), "owner", "cred-a")).unwrap();
    let cookie = cookie.split(';').next().unwrap().to_owned();
    ops(&site, &mail);

    // Before: 1 session + 41 proposals + 3 passkeys + 61 tokens + 4 proposer keys + 1 mail
    // listing (two pages of R2's thousand) + the snapshot.
    read_as_before(&console, &cookie);
    let before = ops(&site, &mail);
    assert_eq!(before, 1 + 41 + 3 + 61 + 4 + 1 + 1);

    // After, the first time (no index yet: the backfill): every proposal once, and the index
    // written.
    let body = first_load(&console, &cookie);
    let backfill = ops(&site, &mail);
    assert_eq!(backfill, 1 + 2 + 40 + 1 + 3 + 10);
    assert_eq!(body.matches("data-state=\"waiting\"").count(), 3);
    assert_eq!(body.matches("class=\"item past-item\"").count(), 10);
    assert_eq!(body.matches("data-state=\"closed\"").count(), 10);
    assert!(body.contains("data-past-older=\"1\">Show older"));

    // After: the session, one listing and the index, the three waiting and the first page of
    // Past activity (ten decided).
    let console = Console::new(&cfg, &site, &mail, &api);
    first_load(&console, &cookie);
    let timing = console.server_timing();
    let after = ops(&site, &mail);
    assert_eq!(after, 1 + 2 + 3 + 10);
    for phase in [
        "session;dur=",
        "index;dur=",
        "proposals;dur=",
        "render;dur=",
    ] {
        assert!(timing.contains(phase), "{timing}");
    }
    assert!(timing.contains("r2;desc=\"16 ops\""), "{timing}");
    assert!(timing.contains("mended;desc=\"0\""), "{timing}");

    // Twice the history: the same.
    block(async {
        for n in 41..=80 {
            put_json(
                &site,
                &at::proposal(&format!("{n:04x}")),
                &past(n, Status::Rejected),
            )
            .await
            .unwrap();
        }
    });
    let console = Console::new(&cfg, &site, &mail, &api);
    first_load(&console, &cookie);
    ops(&site, &mail);
    first_load(&console, &cookie);
    assert_eq!(ops(&site, &mail), after);

    // One proposal changed since (approved elsewhere): that one is read again, and the index
    // written once.
    block(crate::store::update(
        &site,
        &at::proposal("0002"),
        |p: &mut Proposal| {
            p.status = Status::Approved;
            Ok(true)
        },
    ))
    .unwrap();
    ops(&site, &mail);
    let body = first_load(&console, &cookie);
    // Read again for the index, and once more as being applied (under Running now).
    assert_eq!(ops(&site, &mail), after + 1 + 1 - 1 + 1);
    assert_eq!(body.matches("data-state=\"waiting\"").count(), 2);
    let running = &body
        [body.find("<section id=\"running\"").unwrap()..body.find("<section id=\"past\"").unwrap()];
    assert!(running.contains("Proposal <code>0002</code>"), "{running}");
    eprintln!(
        "first load, 40 proposals, 60 tokens, 2000 messages: {before} reads before, {backfill} \
         once (the index's backfill), {after} after; {timing}"
    );
}

fn owner_get<'a>(cfg: &'a Config, path: &'a str, cookie: &'a str) -> Req<'a> {
    let mut r = post(cfg, path, b"");
    r.method = "GET";
    r.cookie = Some(cookie);
    r
}

/// Past activity's older pages, the trusted spaces and Settings are read when opened, each its own
/// `GET` for the owner alone, with what the page showed before.
#[test]
fn older_pages_and_settings_are_read_when_opened() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    history(&site, &mail, 40, 60, 2000);
    let console = Console {
        mint_key: Some("k".into()),
        ..Console::new(&cfg, &site, &mail, &api)
    };
    let owner = Who::Owner(owner_session());
    let view = |path: &str| -> (u16, Value) {
        match block(console.route(&owner, &owner_get(&cfg, path, ""), &env())) {
            Some(Reply::Json { status, body, .. }) => (status, body),
            other => panic!("{path}: {other:?}"),
        }
    };
    let html = |path: &str| view(path).1["html"].as_str().unwrap_or("").to_owned();

    // Past activity, page 2 of 4: ten items, read ten objects (and the listing and index).
    ops(&site, &mail);
    let (status, page2) = view("/_pigeon/console/view/past?page=2");
    assert_eq!(status, 200);
    assert_eq!(
        (page2["page"].as_u64(), page2["more"].as_bool()),
        (Some(1), Some(true))
    );
    let h = page2["html"].as_str().unwrap();
    assert_eq!(h.matches("class=\"item past-item\"").count(), 10);
    assert!(h.contains("Proposal <code>0010</code>"), "{h}");
    ops(&site, &mail);
    let (_, last) = view("/_pigeon/console/view/past?page=4");
    assert_eq!(last["more"], false);
    assert_eq!(ops(&site, &mail), 2 + 7, "the last page holds seven");

    // This space: when the account was read, from the snapshot once, then on its own.
    let space = html(host::SETTINGS_SPACE);
    assert!(space.contains("MINT_KEY is set"), "{space}");
    assert!(space.contains("1000+ messages"), "{space}");
    assert!(space.contains(&format!(
        "runtime <code>{}</code>",
        env!("CARGO_PKG_VERSION")
    )));
    assert!(space.contains("console <code>on</code>"));
    ops(&site, &mail);
    html(host::SETTINGS_SPACE);
    assert_eq!(
        ops(&site, &mail),
        2,
        "read-at and one page of the mail's listing"
    );

    // Passkeys, proposer keys, tokens (ten to a page of the newest fifty).
    let (_, keys) = view(host::SETTINGS_PASSKEYS);
    assert_eq!(keys["count"], 2);
    assert!(
        keys["html"]
            .as_str()
            .unwrap()
            .contains("data-passkey-remove=")
    );
    let (_, ps) = view(host::SETTINGS_PROPOSERS);
    assert_eq!(ps["count"], 3);
    let (_, tokens) = view(host::SETTINGS_TOKENS);
    assert_eq!(tokens["count"], 60);
    let t = tokens["html"].as_str().unwrap();
    assert_eq!(t.matches("<tr><td><code>tok-").count(), 10);
    assert!(t.contains("<code>tok-0</code>") && t.contains("Page 1 of 5"));
    ops(&site, &mail);
    let t = html("/_pigeon/console/view/tokens?page=5");
    assert!(t.contains("<code>tok-49</code>") && !t.contains("<code>tok-50</code>"));
    assert_eq!(ops(&site, &mail), 2 + 10);
    // Past the last page: the last page.
    assert!(html("/_pigeon/console/view/tokens?page=9").contains("Page 5 of 5"));

    // The trusted spaces: none here.
    let (_, peers) = view(host::PEERS);
    assert_eq!(peers["count"], 0);
    // No such view.
    assert_eq!(view("/_pigeon/console/view/nothing").0, 404);

    // Nobody, and a proposer, are not answered.
    let req = owner_get(&cfg, host::SETTINGS_PASSKEYS, "");
    assert!(block(console.route(&Who::Nobody, &req, &env())).is_none());
    assert!(block(console.route(&Who::Proposer { id: "cli".into() }, &req, &env())).is_none());
}

mod apps;
mod clear_slot;
mod exports;
mod git;
mod names;
mod push;
mod reads;
mod releases;
mod runs;
mod transcodes;
mod writes;

// Secrets entered with the passkey (plan.md B2).

/// A record whose `email.receive` selection names two secrets: one a capability may have, one
/// the runtime's own.
const SECRET_RECORD: &str = r#"
id = "rough-pear"
title = "rough-pear"
account = { kind = "home" }
worker = "space"

[capabilities.site]
pin = "^0.2"
placement = "inline"

[capabilities."email.receive"]
pin = "^0.1"
placement = "inline"

[capabilities."email.receive".options]
addresses = ["mail"]
source_key = "${SOURCE_SECRET}"
lend = "${LEND_KEY}"

[[borrow]]
name = "rough-pear.example.test"
from = "tenant-a"

[[site]]
name = "main"
bucket = "space-site"
build = ".pigeon/site.toml"
template = "site@1"

[[route]]
hosts = ["rough-pear.example.test"]
path = "/"
site = "main"
"#;

/// The value entered in these tests: it must turn up in the API's request alone.
const VALUE: &str = "value-of-the-example-key";

/// rough-pear's owner, signed in, with a passkey: what the browser would answer.
struct Signer {
    key: p256::ecdsa::SigningKey,
    session: auth::SessionRecord,
    count: std::cell::Cell<u32>,
}

impl Signer {
    fn enrol(state: &Memory) -> Signer {
        use base64::Engine as _;
        let key = p256::ecdsa::SigningKey::from_slice(&[5; 32]).unwrap();
        let point = key.verifying_key().to_encoded_point(false);
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let credential = pigeon_identity_passkeys::Credential {
            id: "cred-a".into(),
            person: "owner".into(),
            rp_id: "rough-pear.example.test".into(),
            point: b64.encode(point.as_bytes()),
            sign_count: 0,
            origin: "https://rough-pear.example.test".into(),
        };
        block(put_json(
            state,
            &at::passkey(&hash("cred-a")),
            &pigeon_web_console::host::Stored {
                credential,
                added_ms: NOW,
                how: "enrolment".into(),
            },
        ))
        .unwrap();
        Signer {
            key,
            session: owner_session(),
            count: std::cell::Cell::new(0),
        }
    }

    /// The browser's answer to `options`' challenge.
    fn answer(&self, options: &Value) -> Value {
        use base64::Engine as _;
        use p256::ecdsa::signature::Signer as _;
        use sha2::Digest as _;
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        self.count.set(self.count.get() + 1);
        let challenge = options["challenge"].as_str().expect("a challenge");
        let client = serde_json::to_vec(&json!({
            "type": "webauthn.get", "challenge": challenge,
            "origin": "https://rough-pear.example.test",
        }))
        .unwrap();
        let mut data = sha2::Sha256::digest(b"rough-pear.example.test").to_vec();
        data.push(0x05);
        data.extend_from_slice(&self.count.get().to_be_bytes());
        let mut signed = data.clone();
        signed.extend_from_slice(&sha2::Sha256::digest(&client));
        let sig: p256::ecdsa::Signature = self.key.sign(&signed);
        json!({
            "id": "cred-a",
            "clientDataJSON": b64.encode(&client),
            "authenticatorData": b64.encode(&data),
            "signature": b64.encode(sig.to_der().as_bytes()),
        })
    }
}

fn json_of(r: Option<Reply>) -> (u16, Value) {
    match r {
        Some(Reply::Json { status, body, .. }) => (status, body),
        other => panic!("not JSON: {other:?}"),
    }
}

/// Every object in `m`, as text.
fn all_text(m: &Memory) -> String {
    m.objects
        .borrow()
        .iter()
        .map(|(k, (b, _, _))| format!("{k}: {}\n", String::from_utf8_lossy(b)))
        .collect()
}

/// The owner pastes a value and confirms it with the passkey in one ceremony: it is set as the
/// Worker's secret on a token minted for that alone, revoked after. The value is in the API's
/// request and nowhere else: no object, audit record, token record, answer or status; the
/// status and Settings say only `set`.
#[test]
fn a_secret_is_set_with_the_passkey_and_kept_nowhere() {
    let cfg = config_of(SECRET_RECORD, SETTINGS);
    let (site, mail, audit, api) = (
        Memory::default(),
        Memory::default(),
        Memory::default(),
        Api::default(),
    );
    *site.now_ms.borrow_mut() = NOW;
    let owner = Signer::enrol(&site);
    let mut console = Console::new(&cfg, &site, &mail, &api);
    console.mint_key = Some("parent".into());
    console.audit = Some(&audit);
    let who = Who::Owner(owner.session.clone());
    let mut answers = String::new();
    let mut ask = |path: &'static str, body: Value| {
        let bytes = body.to_string().into_bytes();
        let r = json_of(block(console.route(
            &who,
            &post(&cfg, path, &bytes),
            &env(),
        )));
        answers.push_str(&r.1.to_string());
        r
    };

    // Not before the status says it is not set.
    let slots = json!({"capability": "email.receive", "slot": "SOURCE_SECRET"});
    let with = |extra: Value| {
        let mut b = slots.clone();
        b.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        b
    };
    let (status, options) = ask(
        secrets::SECRET_BEGIN,
        with(json!({"hash": pigeon_identity_passkeys::value_hash(VALUE)})),
    );
    assert_eq!(status, 200, "{options}");
    // A value other than the one whose hash began finds no challenge.
    let other = ask(
        secrets::SECRET_FINISH,
        with(json!({"value": "another-value", "assertion": owner.answer(&options)})),
    );
    assert_eq!(other.0, 403, "{}", other.1);
    let (status, options) = ask(
        secrets::SECRET_BEGIN,
        with(json!({"hash": pigeon_identity_passkeys::value_hash(VALUE)})),
    );
    assert_eq!(status, 200);
    let (status, set) = ask(
        secrets::SECRET_FINISH,
        with(json!({"value": VALUE, "assertion": owner.answer(&options)})),
    );
    assert_eq!(status, 200, "{set}");
    assert_eq!(set["status"], "set");

    // The API got it, on a token minted for it and revoked after.
    let put = api.secrets.borrow();
    assert_eq!(put.len(), 1);
    assert_eq!(put[0]["name"], "SOURCE_SECRET");
    assert_eq!(put[0]["text"], VALUE);
    let calls = api.calls.borrow();
    let secret_call = calls
        .iter()
        .find(|(w, _)| w.ends_with("/secrets"))
        .expect("the secret was put");
    assert_eq!(
        secret_call,
        &(
            "PUT /workers/scripts/space/secrets".to_owned(),
            "value-1".to_owned()
        )
    );
    assert!(
        calls
            .iter()
            .any(|(w, t)| w == "DELETE /tokens/tok-1" && t == "parent")
    );
    drop((put, calls));

    // What is kept, audited and answered says `set`, never the value or its hash.
    let status = json_of(block(console.route(
        &Who::Proposer { id: "cli".into() },
        &Req {
            method: "GET",
            path: STATUS,
            cookie: None,
            authorization: None,
            origin: None,
            body: b"",
        },
        &env(),
    )))
    .1;
    assert_eq!(
        status["secrets"]["slots"].as_array().unwrap().len(),
        1,
        "{status}"
    );
    assert_eq!(status["secrets"]["slots"][0]["slot"], "SOURCE_SECRET");
    assert_eq!(status["secrets"]["slots"][0]["set"], true);
    let mut req = post(&cfg, secrets::SETTINGS_SECRETS, b"");
    req.method = "GET";
    let view = json_of(block(console.route(&who, &req, &env()))).1;
    assert!(view["html"].as_str().unwrap().contains("<td>set <span"));
    let hash = pigeon_identity_passkeys::value_hash(VALUE);
    for text in [
        all_text(&site),
        all_text(&mail),
        all_text(&audit),
        answers.clone(),
        status.to_string(),
        view.to_string(),
    ] {
        assert!(!text.contains(VALUE), "the value is kept or shown: {text}");
        assert!(
            !text.contains(&hash),
            "the value's hash is kept or shown: {text}"
        );
    }
    assert!(all_text(&audit).contains("secret SOURCE_SECRET of email.receive set by owner"));
    assert!(
        !site
            .keys(pigeon_web_console::host::secrets::at::SECRETS)
            .is_empty()
    );
}

/// Only a slot the record's selections name is taken, and never one of the runtime's own;
/// nothing is asked of the API without the parent key or before a passkey.
#[test]
fn a_secret_goes_only_into_a_slot_a_selection_names() {
    let cfg = config_of(SECRET_RECORD, SETTINGS);
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let owner = Signer::enrol(&site);
    let mut console = Console::new(&cfg, &site, &mail, &api);
    let who = Who::Owner(owner.session.clone());
    let begin = |console: &Console<'_, Memory, Api>, slot: &str| {
        let body = json!({"capability": "email.receive", "slot": slot,
            "hash": pigeon_identity_passkeys::value_hash(VALUE)})
        .to_string();
        json_of(block(console.route(
            &who,
            &post(&cfg, secrets::SECRET_BEGIN, body.as_bytes()),
            &env(),
        )))
    };
    assert_eq!(begin(&console, "SOURCE_SECRET").0, 409, "no parent key yet");
    console.mint_key = Some("parent".into());
    assert_eq!(begin(&console, "SOURCE_SECRET").0, 200);
    for slot in ["LEND_KEY", "OTHER_SECRET", "MINT_KEY"] {
        let (status, body) = begin(&console, slot);
        assert_eq!(status, 422, "{slot}: {body}");
    }
    assert_eq!(
        console
            .slots()
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["SOURCE_SECRET"],
        "the runtime's own are not offered"
    );
    // A finish with no passkey's answer, or one for no challenge, sets nothing.
    let body = json!({"capability": "email.receive", "slot": "SOURCE_SECRET", "value": VALUE,
        "assertion": {"id": "cred-a", "clientDataJSON": "", "authenticatorData": "", "signature": ""}})
    .to_string();
    let (status, answer) = json_of(block(console.route(
        &who,
        &post(&cfg, secrets::SECRET_FINISH, body.as_bytes()),
        &env(),
    )));
    assert_eq!(status, 403);
    assert!(!answer.to_string().contains(VALUE));
    // A body that does not read is refused without repeating it.
    let (status, answer) = json_of(block(console.route(
        &who,
        &post(
            &cfg,
            secrets::SECRET_FINISH,
            format!("{{\"value\": \"{VALUE}\"").as_bytes(),
        ),
        &env(),
    )));
    assert_eq!(status, 400);
    assert!(!answer.to_string().contains(VALUE));
    assert!(
        api.calls.borrow().is_empty(),
        "nothing was asked of the API"
    );
    assert!(!all_text(&site).contains(VALUE));
}

/// `pigeon secret set`: the command line proposes the slot and the value's hash; the owner
/// approves it with the passkey; then the value, sent once, is set. It waits in the command
/// line's memory alone: no object holds it.
#[test]
fn the_command_line_s_secret_is_approved_then_sent_once() {
    let cfg = config_of(SECRET_RECORD, SETTINGS);
    let (site, mail, audit, api) = (
        Memory::default(),
        Memory::default(),
        Memory::default(),
        Api::default(),
    );
    *site.now_ms.borrow_mut() = NOW;
    let owner = Signer::enrol(&site);
    let mut console = Console::new(&cfg, &site, &mail, &api);
    console.mint_key = Some("parent".into());
    console.audit = Some(&audit);
    let cli = Who::Proposer {
        id: "cli-key".into(),
    };
    let who = Who::Owner(owner.session.clone());
    let mut answers = String::new();
    let mut ask = |w: &Who, path: &'static str, body: Value| {
        let bytes = body.to_string().into_bytes();
        let req = match w {
            Who::Owner(_) => post(&cfg, path, &bytes),
            _ => proposer_post(path, &bytes),
        };
        let r = json_of(block(console.route(w, &req, &env())));
        answers.push_str(&r.1.to_string());
        r
    };
    let hash = pigeon_identity_passkeys::value_hash(VALUE);
    let (status, proposed) = ask(
        &cli,
        secrets::SECRET_PROPOSE,
        json!({"capability": "email.receive", "slot": "SOURCE_SECRET", "hash": hash}),
    );
    assert_eq!(status, 200, "{proposed}");
    let id = proposed["id"].as_str().unwrap().to_owned();
    // A runtime's name, or one no selection names, is refused at once.
    for slot in ["LEND_KEY", "OTHER"] {
        let r = ask(
            &cli,
            secrets::SECRET_PROPOSE,
            json!({"capability": "email.receive", "slot": slot, "hash": hash}),
        );
        assert_eq!(r.0, 422, "{slot}");
    }
    // Not before the owner approves; a proposer cannot approve.
    let early = ask(&cli, secrets::SECRET_PUT, json!({"id": id, "value": VALUE}));
    assert_eq!(early.0, 409, "{}", early.1);
    let body = json!({"id": id}).to_string();
    let cannot = block(console.route(
        &cli,
        &proposer_post(secrets::SECRET_APPROVE_BEGIN, body.as_bytes()),
        &env(),
    ));
    assert!(
        cannot.is_none(),
        "a proposer's request there is refused: {cannot:?}"
    );
    let mut req = post(&cfg, secrets::SETTINGS_SECRETS, b"");
    req.method = "GET";
    let view = json_of(block(console.route(&who, &req, &env()))).1;
    assert!(
        view["html"]
            .as_str()
            .unwrap()
            .contains(&format!("data-secret-approve=\"{id}\""))
    );
    let (status, options) = ask(&who, secrets::SECRET_APPROVE_BEGIN, json!({"id": id}));
    assert_eq!(status, 200, "{options}");
    let (status, approved) = ask(
        &who,
        secrets::SECRET_APPROVE_FINISH,
        json!({"id": id, "assertion": owner.answer(&options)}),
    );
    assert_eq!(status, 200, "{approved}");
    assert!(api.secrets.borrow().is_empty(), "approving sends nothing");
    // Another value than the one approved is refused; the approved one is set, once.
    let wrong = ask(
        &cli,
        secrets::SECRET_PUT,
        json!({"id": id, "value": "another"}),
    );
    assert_eq!(wrong.0, 422);
    let (status, set) = ask(&cli, secrets::SECRET_PUT, json!({"id": id, "value": VALUE}));
    assert_eq!(status, 200, "{set}");
    assert_eq!(api.secrets.borrow()[0]["text"], VALUE);
    let again = ask(&cli, secrets::SECRET_PUT, json!({"id": id, "value": VALUE}));
    assert_eq!(again.0, 409);
    assert_eq!(api.secrets.borrow().len(), 1);
    for text in [all_text(&site), all_text(&audit), answers.clone()] {
        assert!(!text.contains(VALUE), "the value is kept or shown: {text}");
    }
    // Only the waiting record holds the hash, which the owner's passkey signed.
    let waiting = all_text(&site);
    assert_eq!(waiting.matches(&hash).count(), 1, "{waiting}");
    assert!(all_text(&audit).contains("approved by owner"));
}

/// A reason an API answered with that repeats the value says `[secret]`.
#[test]
fn a_reason_never_repeats_the_value() {
    let mut o = pigeon_cloud_tokens::Outcome::started(NOW);
    o.reason = Some(format!("the API said: bad value {VALUE}"));
    o.log = vec![format!("{VALUE}!")];
    secrets::scrub(&mut o, VALUE);
    let text = serde_json::to_string(&o).unwrap();
    assert!(!text.contains(VALUE) && text.contains("[secret]"));
}
