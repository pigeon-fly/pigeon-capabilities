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
use pigeon_spaces_plan::host::run::{BUNDLE_FILES, BundleRef, ModuleRef};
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
            "GET /r2/buckets?per_page=1000" => ok(json!({"buckets": []})),
            "GET /tokens/permission_groups" => ok(groups()),
            "GET /tokens?page=1&per_page=50" => ok(json!([])),
            "POST /tokens" => {
                let mut n = self.minted.borrow_mut();
                *n += 1;
                ok(json!({"id": format!("tok-{n}"), "name": "pigeon:rough-pear:x", "value": format!("value-{n}")}))
            }
            "POST /r2/buckets" | "POST /workers/scripts/space/subdomain" => ok(json!({})),
            "PUT /workers/scripts/space" => {
                if let Body::Multipart(parts) = &r.body {
                    *self.uploaded.borrow_mut() = parts.iter().map(|p| p.name.clone()).collect();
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
    let space = Space::load(RECORD, SETTINGS, &crate::space::offer(), &|_| None).expect("space");
    Config::new(&space, RECORD, SETTINGS, None, "rough-pear.example.test").expect("config")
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
    let files: Vec<(&str, &[u8])> = vec![
        ("index.js", b"export default {}"),
        ("index_bg.wasm", b"\0asm"),
    ];
    let texts = space_texts(None, RECORD, SETTINGS);
    let modules = files
        .iter()
        .zip(BUNDLE_FILES)
        .map(|((n, b), (_, kind))| ModuleRef {
            name: (*n).to_owned(),
            content_type: (*kind).to_owned(),
            sha256: stage(site, b),
        })
        .collect();
    Inputs {
        record: RECORD.into(),
        host: SETTINGS.into(),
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
        cfg: &cfg,
        site: &site,
        mail: &mail,
        http: &api,
        mint_key: Some("parent".into()),
        enrol: None,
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
        cfg: &cfg,
        site: &site,
        mail: &mail,
        http: &api,
        mint_key: None,
        enrol: None,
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
        cfg: &cfg,
        site: &site,
        mail: &mail,
        http: &api,
        mint_key: None,
        enrol: None,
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
