//! The jobs against a world in memory: recorded answers by `METHOD path`, buckets, staged
//! bytes and mints in turn. Each test's effects and outcomes are its transcript, kept under
//! `fixtures/transcripts/`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, VecDeque};

use pigeon_cloud_tokens::{Status, group, left_behind};
use pigeon_kit::Day;
use pigeon_spaces_plan::Step as PlanStep;
use pigeon_spaces_plan::host::HostStep;
use pigeon_spaces_plan::host::proposal::Inputs;
use pigeon_spaces_plan::host::run::{BUNDLE_FILES, BundleRef, ModuleRef};
use pigeon_spaces_plan::step::{ContainerObject, ExecutorObject};
use pigeon_web::publish::{Entry, Manifest, sha256_hex};
use serde_json::{Value, json};

use super::executor::{
    DeleteSecret, Execute, Executor, PutSecret, RUNTIME_NAMES, Snapshot, Sweep, check_secret_name,
    space_binding,
};
use super::read::ReadAccount;
use super::run::{Ran, RunPlan, check_digest, texts};
use super::*;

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
    let zone = [
        group::ZONE_READ,
        group::DNS_READ,
        group::ROUTES_READ,
        group::ZONE_SETTINGS_READ,
        group::MAIL_RULES_READ,
    ];
    let account = names.iter().map(|n| (*n, "com.cloudflare.api.account"));
    let zoned = zone.iter().map(|n| (*n, "com.cloudflare.api.account.zone"));
    Value::Array(
        account
            .chain(zoned)
            .enumerate()
            .map(|(i, (n, scope))| json!({"id": format!("{:032x}", i + 1), "name": n, "scopes": [scope]}))
            .collect(),
    )
}

fn ok(result: Value) -> Outcome {
    Outcome::Answer {
        status: 200,
        body: json!({"success": true, "errors": [], "messages": [], "result": result}),
    }
}

/// An account and its buckets in memory.
struct World {
    answers: BTreeMap<String, Outcome>,
    objects: BTreeMap<(String, String), Vec<u8>>,
    staged: BTreeMap<String, Vec<u8>>,
    mints: VecDeque<(String, String)>,
    /// Every effect and its outcome, in order.
    transcript: Vec<Value>,
}

impl World {
    fn before() -> World {
        let acct = format!("/accounts/{ACCOUNT}");
        let mut answers = BTreeMap::new();
        let mut put = |m: &str, p: String, r: Value| {
            answers.insert(format!("{m} {p}"), ok(r));
        };
        put(
            "GET",
            format!("{acct}/workers/subdomain"),
            json!({"subdomain": "example"}),
        );
        put(
            "GET",
            format!("{acct}/workers/scripts"),
            json!([{"id": "tenant-b"}]),
        );
        put(
            "GET",
            format!("{acct}/r2/buckets?per_page=1000"),
            json!({"buckets": [{"name": "example-backup-bucket"}]}),
        );
        put("GET", format!("{acct}/tokens/permission_groups"), groups());
        put(
            "GET",
            format!("{acct}/tokens?page=1&per_page=50"),
            json!([]),
        );
        put(
            "DELETE",
            format!("{acct}/tokens/tok-read"),
            json!({"id": "tok-read"}),
        );
        put(
            "DELETE",
            format!("{acct}/tokens/tok-write"),
            json!({"id": "tok-write"}),
        );
        put("POST", format!("{acct}/r2/buckets"), json!({}));
        put(
            "PUT",
            format!("{acct}/workers/scripts/space"),
            json!({"id": "space"}),
        );
        put(
            "POST",
            format!("{acct}/workers/scripts/space/subdomain"),
            json!({"enabled": true}),
        );
        World {
            answers,
            objects: BTreeMap::new(),
            staged: BTreeMap::new(),
            mints: [("tok-read", "read"), ("tok-write", "write")]
                .iter()
                .map(|(i, p)| ((*i).to_owned(), (*p).to_owned()))
                .collect(),
            transcript: Vec::new(),
        }
    }

    fn stage(&mut self, bytes: Vec<u8>) -> String {
        let h = sha256_hex(&bytes);
        self.staged.insert(h.clone(), bytes);
        h
    }

    fn answer(&mut self, e: &Effect) -> Outcome {
        let o = match e {
            Effect::Send { request, .. } => {
                let k = format!("{} {}", request.method.as_str(), request.path);
                self.answers.get(&k).cloned().unwrap_or(Outcome::Answer {
                    status: 404,
                    body: json!({"success": false, "errors": [{"code": 7003, "message": "no route"}], "result": null}),
                })
            }
            Effect::Get { bucket, key } => {
                Outcome::object(self.objects.get(&(bucket.clone(), key.clone())).cloned())
            }
            Effect::Put {
                bucket, key, bytes, ..
            } => {
                self.objects
                    .insert((bucket.clone(), key.clone()), bytes.clone());
                Outcome::Done
            }
            Effect::PutStaged {
                bucket,
                key,
                sha256,
                ..
            } => match self.staged.get(sha256).cloned() {
                Some(b) => {
                    self.objects.insert((bucket.clone(), key.clone()), b);
                    Outcome::Done
                }
                None => Outcome::Failed {
                    message: format!("nothing is staged as {sha256}"),
                },
            },
            Effect::PutStagedApi {
                bucket,
                key,
                sha256,
                with,
                ..
            } => match (self.staged.get(sha256).cloned(), with) {
                (Some(b), Key::Minted(_)) => {
                    self.objects.insert((bucket.clone(), key.clone()), b);
                    Outcome::Done
                }
                (None, _) => Outcome::Failed {
                    message: format!("nothing is staged as {sha256}"),
                },
                (Some(_), k) => Outcome::Failed {
                    message: format!("an object put through the API on {k:?}"),
                },
            },
            Effect::Delete { bucket, key } => {
                self.objects.remove(&(bucket.clone(), key.clone()));
                Outcome::Done
            }
            Effect::Pause { .. } => Outcome::Done,
            Effect::Upload {
                request,
                bundle,
                digest,
                texts,
                ..
            } => {
                let modules: Vec<(String, Vec<u8>)> = bundle
                    .modules
                    .iter()
                    .map(|m| (m.name.clone(), self.staged[&m.sha256].clone()))
                    .collect();
                match check_digest(
                    bundle,
                    modules.iter().map(|(n, b)| (n.as_str(), b.as_slice())),
                    texts,
                    digest,
                ) {
                    Err(p) => Outcome::Failed {
                        message: p.to_string(),
                    },
                    Ok(()) => {
                        let k = format!("{} {}", request.method.as_str(), request.path);
                        self.answers.get(&k).cloned().unwrap_or(Outcome::Answer {
                            status: 500,
                            body: json!({"success": false, "errors": [{"code": 10000, "message": "internal"}], "result": null}),
                        })
                    }
                }
            }
            Effect::Mint { .. } => match self.mints.pop_front() {
                Some((id, purpose)) => Outcome::Minted {
                    name: format!("pigeon:rough-pear:{purpose}"),
                    id,
                    expires_on: Some("2026-12-05T10:15:00Z".into()),
                },
                None => Outcome::Failed {
                    message: "no mint left".into(),
                },
            },
            Effect::LendKey { .. } => Outcome::Public {
                public: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
            },
            Effect::PutSecret { sha256, .. } => {
                if self.staged.contains_key(sha256) {
                    Outcome::Done
                } else {
                    Outcome::Failed {
                        message: format!("no value is held as {sha256}"),
                    }
                }
            }
            Effect::RepoToken { .. } => Outcome::Failed {
                message: "no git token here".into(),
            },
            Effect::TrustKey { bucket, object, .. } => {
                let public = format!("BA{}", "A".repeat(85));
                self.objects.insert(
                    (bucket.clone(), object.clone()),
                    format!("{public}\n").into_bytes(),
                );
                Outcome::Public { public }
            }
        };
        self.transcript
            .push(json!({"effect": e.describe(), "outcome": o}));
        o
    }

    /// The `METHOD path` of each call, with its key, the account's prefix dropped.
    fn calls(&self) -> Vec<(String, String)> {
        let acct = format!("/accounts/{ACCOUNT}");
        self.transcript
            .iter()
            .filter(|t| {
                matches!(
                    t["effect"]["effect"].as_str(),
                    Some("send" | "upload" | "mint" | "put_staged_api")
                )
            })
            .map(|t| {
                let e = &t["effect"];
                let key = match (e["effect"].as_str(), e["key"]["key"].as_str()) {
                    (Some("mint"), _) => "parent".to_owned(),
                    (_, Some("minted")) => e["key"]["id"].as_str().unwrap_or("").to_owned(),
                    (_, k) => k.unwrap_or("").to_owned(),
                };
                let what = match e["effect"].as_str() {
                    Some("mint") => "POST /tokens".to_owned(),
                    Some("put_staged_api") => format!(
                        "PUT /r2/buckets/{}/objects/{}",
                        e["bucket"].as_str().unwrap_or(""),
                        e["object"].as_str().unwrap_or("")
                    ),
                    _ => e["what"].as_str().unwrap_or("").replace(&acct, ""),
                };
                (key, what.replace("/accounts/<account>", ""))
            })
            .collect()
    }

    /// Checks the transcript against its fixture (`fixtures/transcripts/<name>.json`); a
    /// difference prints the transcript made now, to keep in its place once it is right.
    fn check(&self, name: &str, want: &str) {
        let text = serde_json::to_string_pretty(&self.transcript).unwrap() + "\n";
        assert!(
            text == want,
            "{name}: the transcript differs from fixtures/transcripts/{name}.json; now:\n{text}"
        );
    }
}

fn site(w: &mut World) -> Manifest {
    let mut objects = BTreeMap::new();
    for k in ["index.html", "404.html"] {
        let sha256 = w.stage(format!("<p>{k}</p>").into_bytes());
        objects.insert(
            k.to_owned(),
            Entry {
                sha256,
                size: 10,
                content_type: "text/html; charset=utf-8".into(),
                cache_control: "public, max-age=300".into(),
            },
        );
    }
    Manifest {
        template: "site".into(),
        version: "1".into(),
        output: "v1:00".into(),
        objects,
        bucket: None,
    }
}

fn bundle(w: &mut World, texts: &[(String, String)]) -> BundleRef {
    let mut modules = Vec::new();
    let mut parts = Vec::new();
    for ((name, kind), bytes) in BUNDLE_FILES
        .iter()
        .zip([b"export default {}".to_vec(), vec![0, 97, 115, 109]])
    {
        modules.push(ModuleRef {
            name: (*name).to_owned(),
            content_type: (*kind).to_owned(),
            sha256: w.stage(bytes.clone()),
        });
        parts.push(((*name).to_owned(), bytes));
    }
    BundleRef {
        digest: Some(super::run::digest_with(
            parts.iter().map(|(n, b)| (n.as_str(), b.as_slice())),
            texts,
        )),
        modules,
    }
}

fn executor() -> Executor {
    Executor {
        account: ACCOUNT.into(),
        space: "rough-pear".into(),
        worker: Some("space".into()),
        forward_to: None,
        now_ms: NOW,
        offer: offer(),
        bound: None,
    }
}

/// The runtime's offer: `site` as a stand-in declaration (a template is its domain's alone).
fn offer() -> pigeon_kit::declare::Offer {
    pigeon_spaces_host::offer(vec![
        pigeon_kit::Declaration::new(
            "site",
            "The site template.",
            pigeon_kit::Version::new(0, 2, 0),
        ),
        pigeon_email_receive::declaration(),
    ])
}

fn inputs(w: &mut World) -> Inputs {
    let t = texts(None, Some(&space_binding(RECORD, SETTINGS)));
    Inputs {
        record: RECORD.into(),
        host: SETTINGS.into(),
        site: Some(site(w)),
        bundle: Some(bundle(w, &t)),
    }
}

/// The digest the command line computes against the same account, on the owner's key.
fn digest(inputs: &Inputs) -> String {
    let mut w = World::before();
    let space = pigeon_spaces_host::Space::load(RECORD, SETTINGS, &offer(), &|_| None).unwrap();
    let got = drive(
        ReadAccount {
            account: ACCOUNT.into(),
            record: space.record.clone(),
            settings: space.settings.clone(),
            worker: Some("space".into()),
            key: Key::Run,
        },
        &mut |e| w.answer(e),
    )
    .result
    .unwrap();
    space
        .plan(
            &got.read,
            inputs.site.as_ref(),
            inputs.bundle.as_ref().and_then(|b| b.digest.clone()),
            Day(20_791),
            vec![],
        )
        .unwrap()
        .digest
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect()
}

fn execute(w: &mut World, inputs: Inputs, approved: &str) -> pigeon_cloud_tokens::Outcome {
    let job = Execute {
        executor: executor(),
        id: "p1".into(),
        inputs,
        approved: approved.into(),
        person: "owner".into(),
        today: Day(20_791),
    };
    drive(job, &mut |e| w.answer(e)).result.unwrap()
}

#[test]
fn an_approved_plan_mints_reads_applies_and_revokes_in_order() {
    let mut w = World::before();
    let inputs = inputs(&mut w);
    let digest = digest(&inputs);
    let out = execute(&mut w, inputs, &digest);
    assert_eq!(out.status, Status::Applied, "{out:#?}");
    assert_eq!(
        w.calls(),
        pairs(&[
            ("parent", "GET /tokens/permission_groups"),
            ("parent", "GET /tokens?page=1&per_page=50"),
            ("parent", "POST /tokens"),
            ("tok-read", "GET /workers/subdomain"),
            ("tok-read", "GET /workers/scripts"),
            ("tok-read", "GET /r2/buckets?per_page=1000"),
            ("parent", "DELETE /tokens/tok-read"),
            ("parent", "POST /tokens"),
            ("tok-write", "POST /r2/buckets"),
            ("tok-write", "POST /r2/buckets"),
            ("tok-write", "POST /workers/scripts/space/subdomain"),
            // The Worker replaces itself last.
            ("tok-write", "PUT /workers/scripts/space"),
            ("parent", "DELETE /tokens/tok-write"),
        ])
    );
    let ids: Vec<(&str, &str, bool)> = out
        .tokens
        .iter()
        .map(|t| (t.id.as_str(), t.purpose.as_str(), t.revoked))
        .collect();
    assert_eq!(
        ids,
        [("tok-read", "read", true), ("tok-write", "write", true)]
    );
    assert!(!left_behind(&out.tokens));
    // The site was published from what was staged, and the ledger kept.
    assert!(
        w.objects
            .contains_key(&("space-site".to_owned(), "index.html".to_owned()))
    );
    assert!(
        w.objects
            .contains_key(&("space-site".to_owned(), "_pigeon/ledger.json".to_owned()))
    );
    // The manifest is kept with the bucket it went to.
    let kept: Manifest = serde_json::from_slice(
        &w.objects[&(
            "space-site".to_owned(),
            "_pigeon/site-manifest.json".to_owned(),
        )],
    )
    .expect("the manifest");
    assert_eq!(kept.bucket.as_deref(), Some("space-site"));
    w.check(
        "execute-applied",
        include_str!("../../fixtures/transcripts/execute-applied.json"),
    );
}

#[test]
fn a_publish_to_a_bucket_the_worker_does_not_bind_goes_through_the_api() {
    let mut w = World::before();
    let inputs = inputs(&mut w);
    let digest = digest(&inputs);
    let job = Execute {
        // The Worker running this binds none of the space's buckets yet: the site's bucket is
        // bound by the Worker the plan uploads last.
        executor: Executor {
            bound: Some(vec!["another-bucket".into()]),
            ..executor()
        },
        id: "p1".into(),
        inputs,
        approved: digest,
        person: "owner".into(),
        today: Day(20_791),
    };
    let out = drive(job, &mut |e| w.answer(e)).result.unwrap();
    assert_eq!(out.status, Status::Applied, "{out:#?}");
    let calls = w.calls();
    let put = |k: &str| {
        (
            "tok-write".to_owned(),
            format!("PUT /r2/buckets/space-site/objects/{k}"),
        )
    };
    assert!(calls.contains(&put("index.html")), "{calls:#?}");
    assert!(calls.contains(&put("404.html")), "{calls:#?}");
    // The objects land before the Worker that binds the bucket is uploaded.
    let at = |c: &(String, String)| calls.iter().position(|x| x == c).unwrap();
    assert!(
        at(&put("index.html"))
            < at(&(
                "tok-write".to_owned(),
                "PUT /workers/scripts/space".to_owned()
            ))
    );
    // The write token carries R2 write, and is revoked.
    let minted = w
        .transcript
        .iter()
        .filter(|t| t["effect"]["effect"] == "mint")
        .count();
    assert_eq!(minted, 2);
    assert!(!left_behind(&out.tokens));
    assert!(
        w.objects
            .contains_key(&("space-site".to_owned(), "index.html".to_owned()))
    );
}

#[test]
fn only_the_buckets_a_worker_does_not_bind_are_written_through_the_api() {
    let mut w = World::before();
    let inputs = inputs(&mut w);
    let space = pigeon_spaces_host::Space::load(RECORD, SETTINGS, &offer(), &|_| None).unwrap();
    let got = drive(
        ReadAccount {
            account: ACCOUNT.into(),
            record: space.record.clone(),
            settings: space.settings.clone(),
            worker: Some("space".into()),
            key: Key::Run,
        },
        &mut |e| w.answer(e),
    )
    .result
    .unwrap();
    let plan = space
        .plan(&got.read, inputs.site.as_ref(), None, Day(20_791), vec![])
        .unwrap();
    assert_eq!(super::executor::unbound(&plan, None), Vec::<String>::new());
    assert_eq!(
        super::executor::unbound(&plan, Some(&["space-site".into()])),
        Vec::<String>::new()
    );
    assert_eq!(
        super::executor::unbound(&plan, Some(&[])),
        vec!["space-site".to_owned()]
    );
}

#[test]
fn a_changed_digest_refuses_and_revokes_the_read_token() {
    let mut w = World::before();
    let inputs = inputs(&mut w);
    let other = pigeon_kit::Digest::of("x", &json!(1)).to_string();
    let out = execute(&mut w, inputs, &other);
    assert_eq!(out.status, Status::Refused);
    assert!(
        out.reason.as_deref().unwrap_or("").contains("plan again"),
        "{out:#?}"
    );
    let calls = w.calls();
    assert_eq!(calls.iter().filter(|(_, k)| k == "POST /tokens").count(), 1);
    assert!(calls.contains(&("parent".into(), "DELETE /tokens/tok-read".into())));
    assert!(!left_behind(&out.tokens));
    assert!(w.objects.is_empty(), "nothing written");
    w.check(
        "execute-refused",
        include_str!("../../fixtures/transcripts/execute-refused.json"),
    );
}

/// A site of eleven stylesheets and two pages, each staged but `unstaged`.
fn big_site(w: &mut World, unstaged: &str) -> Manifest {
    let mut objects = BTreeMap::new();
    let mut add = |w: &mut World, k: String, content_type: &str| {
        let bytes = format!("/* {k} */").into_bytes();
        let sha256 = if k == unstaged {
            sha256_hex(&bytes)
        } else {
            w.stage(bytes)
        };
        objects.insert(
            k,
            Entry {
                sha256,
                size: 10,
                content_type: content_type.into(),
                cache_control: "public, max-age=300".into(),
            },
        );
    };
    for i in 0..11 {
        add(w, format!("a{i:02}.css"), "text/css; charset=utf-8");
    }
    for k in ["index.html", "404.html"] {
        add(w, k.to_owned(), "text/html; charset=utf-8");
    }
    Manifest {
        template: "site".into(),
        version: "1".into(),
        output: "v1:big".into(),
        objects,
        bucket: None,
    }
}

/// The digest planned against `w` as it is now.
fn digest_in(w: &mut World, inputs: &Inputs) -> String {
    let space = pigeon_spaces_host::Space::load(RECORD, SETTINGS, &offer(), &|_| None).unwrap();
    let got = drive(
        ReadAccount {
            account: ACCOUNT.into(),
            record: space.record.clone(),
            settings: space.settings.clone(),
            worker: Some("space".into()),
            key: Key::Run,
        },
        &mut |e| w.answer(e),
    )
    .result
    .unwrap();
    space
        .plan(
            &got.read,
            inputs.site.as_ref(),
            inputs.bundle.as_ref().and_then(|b| b.digest.clone()),
            Day(20_791),
            vec![],
        )
        .unwrap()
        .digest
}

fn puts(w: &World, from: usize) -> Vec<String> {
    w.transcript[from..]
        .iter()
        .filter(|t| t["effect"]["effect"] == "put_staged")
        .map(|t| t["effect"]["object"].as_str().unwrap_or("").to_owned())
        .collect()
}

#[test]
fn a_publish_stopped_partway_keeps_what_landed_and_resumes_by_diff() {
    let site = (
        "space-site".to_owned(),
        "_pigeon/site-manifest.json".to_owned(),
    );
    let landed = (
        "space-site".to_owned(),
        "_pigeon/site-manifest-landed.json".to_owned(),
    );
    let mut w = World::before();
    let t = texts(None, Some(&space_binding(RECORD, SETTINGS)));
    let inputs = Inputs {
        record: RECORD.into(),
        host: SETTINGS.into(),
        site: Some(big_site(&mut w, "a10.css")),
        bundle: Some(bundle(&mut w, &t)),
    };
    let digest = digest(&inputs);
    let out = execute(&mut w, inputs.clone(), &digest);
    assert_eq!(out.status, Status::Failed, "{out:#?}");
    let reason = out.reason.clone().unwrap_or_default();
    assert!(
        reason.contains("stopped after 10 of 13 uploads"),
        "{reason}"
    );
    // The objects first, the pages last: no page went out naming what is not there.
    let first = puts(&w, 0);
    assert_eq!(first.len(), 11);
    assert!(first.iter().all(|k| k.ends_with(".css")), "{first:?}");
    for k in ["index.html", "404.html", "a10.css"] {
        assert!(!w.objects.contains_key(&("space-site".into(), k.into())));
    }
    // What landed is kept, with how far it got.
    let kept: Manifest = serde_json::from_slice(&w.objects[&site]).unwrap();
    assert_eq!(kept.bucket.as_deref(), Some("space-site"));
    assert_eq!(kept.objects.len(), 10);
    let l: pigeon_web::publish::Landed = serde_json::from_slice(&w.objects[&landed]).unwrap();
    assert_eq!((l.run.as_str(), l.put, l.of), ("p1", 10, 13));
    // The Worker was not replaced, and the write token was revoked.
    assert!(
        !w.calls()
            .iter()
            .any(|(_, c)| c == "PUT /workers/scripts/space")
    );
    assert!(!left_behind(&out.tokens));

    // The next proposal, with everything staged, puts only what did not land.
    w.stage(b"/* a10.css */".to_vec());
    w.answers.insert(
        format!("GET /accounts/{ACCOUNT}/r2/buckets?per_page=1000"),
        ok(json!({"buckets": [
            {"name": "example-backup-bucket"}, {"name": "space-site"}, {"name": "space-mail"}
        ]})),
    );
    w.mints
        .extend([("tok-read", "read"), ("tok-write", "write")].map(|(i, p)| (i.into(), p.into())));
    let digest = digest_in(&mut w, &inputs);
    let from = w.transcript.len();
    let out = execute(&mut w, inputs, &digest);
    assert_eq!(out.status, Status::Applied, "{out:#?}");
    assert_eq!(puts(&w, from), ["a10.css", "404.html", "index.html"]);
    let kept: Manifest = serde_json::from_slice(&w.objects[&site]).unwrap();
    assert_eq!(kept.objects.len(), 13);
    assert_eq!(kept.output, "v1:big");
    assert!(!w.objects.contains_key(&landed), "its progress is cleared");
}

#[test]
fn a_failed_step_still_revokes_the_write_token() {
    let mut w = World::before();
    w.answers
        .remove(&format!("PUT /accounts/{ACCOUNT}/workers/scripts/space"));
    let inputs = inputs(&mut w);
    let digest = digest(&inputs);
    let out = execute(&mut w, inputs, &digest);
    assert_eq!(out.status, Status::Failed, "{out:#?}");
    assert_eq!(
        w.calls().last(),
        Some(&("parent".to_owned(), "DELETE /tokens/tok-write".to_owned()))
    );
    assert!(!left_behind(&out.tokens));
    w.check(
        "execute-failed",
        include_str!("../../fixtures/transcripts/execute-failed.json"),
    );
}

#[test]
fn a_bundle_whose_modules_differ_is_refused_at_upload() {
    let mut w = World::before();
    let mut inputs = inputs(&mut w);
    // The digest names other texts than the Worker is uploaded with.
    let b = inputs.bundle.as_mut().unwrap();
    b.digest = Some(format!("sha256:{}", "0".repeat(64)));
    let digest = digest(&inputs);
    let out = execute(&mut w, inputs, &digest);
    assert_eq!(out.status, Status::Failed, "{out:#?}");
    assert!(out.reason.as_deref().unwrap_or("").contains("modules make"));
    assert!(!left_behind(&out.tokens));
}

const NAMESPACE: &str = "0000000000000000000000000000000a";

/// What a run whose upload names a container ends with, in an account where the image is ready
/// after `pending` tries, and the class is listed from the start (`made`) or once uploaded. The
/// step's own calls and pauses, in order, and the upload's metadata.
fn run_with_a_container(
    pending: usize,
    made: bool,
    change: impl Fn(&mut World),
) -> (Result<Ran, String>, Vec<String>, Value) {
    let mut w = World::before();
    let inputs = inputs(&mut w);
    let space = pigeon_spaces_host::Space::load(RECORD, SETTINGS, &offer(), &|_| None).unwrap();
    let mut plan = space
        .plan(
            &Default::default(),
            inputs.site.as_ref(),
            inputs.bundle.as_ref().and_then(|b| b.digest.clone()),
            Day(20_791),
            vec![],
        )
        .unwrap();
    plan.steps
        .retain(|s| matches!(s, HostStep::Space(PlanStep::UploadWorker { .. })));
    let Some(HostStep::Space(PlanStep::UploadWorker { transcoder, .. })) = plan.steps.first_mut()
    else {
        panic!("an upload")
    };
    *transcoder = Some(Box::new(ContainerObject {
        object: ExecutorObject {
            class: "Transcoder".into(),
            tag: "v3".into(),
            migrate: !made,
        },
        image: format!("pigeon-media@sha256:{}", "a".repeat(64)),
    }));
    let acct = format!("/accounts/{ACCOUNT}");
    let listed = format!("GET {acct}/workers/durable_objects/namespaces?page=1&per_page=1000");
    // Another Worker's class, and a preview's, of the same name: never taken for this one's.
    let others = vec![
        json!({"id": "b", "script": "other", "class": "Transcoder"}),
        json!({"id": "c", "script": "space", "class": "Transcoder", "preview": {"id": "p"}}),
    ];
    let with = |own: bool| {
        let mut v = others.clone();
        if own {
            v.push(json!({"id": NAMESPACE, "script": "space", "class": "Transcoder"}));
        }
        ok(Value::Array(v))
    };
    w.answers.insert(listed.clone(), with(made));
    w.answers.insert(
        format!("POST {acct}/containers/applications"),
        ok(json!({})),
    );
    change(&mut w);
    let prepare = format!("POST {acct}/containers/image-preparations");
    let mut left = pending;
    let mut metadata = Value::Null;
    let job = RunPlan {
        plan,
        auth: pigeon_spaces_plan::host::run::Authorization::Bootstrap,
        bootstrap: "the owner's key".into(),
        account: ACCOUNT.into(),
        settings: space.settings.clone(),
        carries: space.carries(),
        read: Default::default(),
        ids: Default::default(),
        site: None,
        bundle: inputs.bundle.clone(),
        texts: texts(None, Some(&space_binding(RECORD, SETTINGS))),
        leases: None,
        upload_last: Some("space".into()),
        unbound: vec![],
        key: Key::Run,
    };
    let ended = drive(job, &mut |e| {
        match e {
            Effect::Send { request, .. }
                if format!("{} {}", request.method.as_str(), request.path) == prepare
                    && !w.answers.contains_key(&prepare) =>
            {
                let status = if left == 0 { "ready" } else { "pending" };
                left = left.saturating_sub(1);
                w.transcript.push(json!({"effect": e.describe()}));
                return ok(json!({"image": "x", "status": status}));
            }
            Effect::Upload { request, .. } => {
                let crate::Body::Multipart(parts) = &request.body else {
                    panic!("multipart")
                };
                metadata = serde_json::from_slice(&parts[0].bytes).unwrap();
                w.answers.insert(listed.clone(), with(true));
            }
            _ => {}
        }
        w.answer(e)
    });
    let calls = w
        .transcript
        .iter()
        .filter_map(|t| {
            let e = &t["effect"];
            match e["effect"].as_str() {
                Some("pause") => Some("pause".to_owned()),
                Some("send" | "upload") => Some(
                    e["what"]
                        .as_str()
                        .unwrap()
                        .replace("/accounts/<account>", "")
                        .replace(&acct, ""),
                ),
                _ => None,
            }
        })
        .collect();
    (ended.result.map_err(|p| p.to_string()), calls, metadata)
}

const PREPARE: &str = "POST /containers/image-preparations";
const LISTED: &str = "GET /workers/durable_objects/namespaces?page=1&per_page=1000";
const UPLOAD: &str = "PUT /workers/scripts/space";
const MAKE: &str = "POST /containers/applications";

#[test]
fn a_new_container_class_has_its_application_made_after_the_upload() {
    let (ran, calls, meta) = run_with_a_container(2, false, |_| {});
    let look = format!("GET /containers/applications/{NAMESPACE}");
    assert_eq!(
        calls,
        [
            PREPARE, "pause", PREPARE, "pause", PREPARE, LISTED, UPLOAD, LISTED, &look, MAKE
        ]
    );
    assert!(ran.unwrap().read.uploads.bundles.contains_key("space"));
    let image = format!(
        "registry.cloudflare.com/{ACCOUNT}/pigeon-media@sha256:{}",
        "a".repeat(64)
    );
    assert_eq!(
        meta["containers"],
        json!([{"name": "space-transcoder", "class_name": "Transcoder", "images": {"tools": image}}])
    );
    assert_eq!(
        meta["migrations"],
        json!({"new_tag": "v3", "new_sqlite_classes": ["Transcoder"]})
    );
    assert!(meta["bindings"].as_array().unwrap().contains(
        &json!({"type": "durable_object_namespace", "name": "TRANSCODER", "class_name": "Transcoder"})
    ));
}

/// The upload restarts the executor: a run cut short before the application was made is
/// mended by the next one, which makes it before it uploads.
#[test]
fn a_container_class_already_there_has_its_application_made_before_the_upload() {
    let (ran, calls, _) = run_with_a_container(0, true, |_| {});
    let look = format!("GET /containers/applications/{NAMESPACE}");
    assert_eq!(calls, [PREPARE, LISTED, &look, MAKE, UPLOAD]);
    ran.unwrap();
    // One there already is left as it is.
    let there = |policy: &'static str| {
        move |w: &mut World| {
            w.answers.insert(
                format!("GET /accounts/{ACCOUNT}/containers/applications/{NAMESPACE}"),
                ok(json!({"id": NAMESPACE, "name": "n", "scheduling_policy": policy})),
            );
        }
    };
    let (ran, calls, _) = run_with_a_container(0, true, there("durable_object"));
    assert_eq!(calls, [PREPARE, LISTED, &look, UPLOAD]);
    ran.unwrap();
    // One scheduled otherwise is refused, with nothing uploaded.
    let (ran, calls, _) = run_with_a_container(0, true, there("default"));
    assert!(!calls.contains(&UPLOAD.to_owned()));
    assert!(ran.unwrap_err().contains("not one it schedules"));
}

#[test]
fn an_image_that_cannot_start_stops_the_run_before_the_upload() {
    let prepare = format!("POST /accounts/{ACCOUNT}/containers/image-preparations");
    let (ran, calls, _) = run_with_a_container(0, false, |w| {
        w.answers.insert(
            prepare.clone(),
            Outcome::Answer {
                status: 400,
                body: json!({"success": false, "errors": [{"code": 1000, "message": "no"}]}),
            },
        );
    });
    assert_eq!(calls, [PREPARE]);
    let why = ran.unwrap_err();
    assert!(why.contains("containers/media/push.sh"), "{why}");
    assert!(!why.contains(ACCOUNT), "{why}");
    let (ran, calls, _) = run_with_a_container(0, false, |w| {
        w.answers.insert(
            prepare.clone(),
            ok(json!({"status": "error", "reason": "too large"})),
        );
    });
    assert_eq!(calls, [PREPARE]);
    assert!(ran.unwrap_err().contains("too large"));
    // Never ready: given up after five minutes, nothing uploaded.
    let (ran, calls, _) = run_with_a_container(usize::MAX, false, |_| {});
    assert!(!calls.contains(&UPLOAD.to_owned()));
    assert!(ran.unwrap_err().contains("after 5 minutes"));
}

#[test]
fn another_accounts_proposal_is_refused_before_any_token() {
    let mut w = World::before();
    let inputs = inputs(&mut w);
    let digest = digest(&inputs);
    let job = Execute {
        executor: Executor {
            account: "00000000000000000000000000000002".into(),
            ..executor()
        },
        id: "p1".into(),
        inputs,
        approved: digest,
        person: "owner".into(),
        today: Day(20_791),
    };
    let out = drive(job, &mut |e| w.answer(e)).result.unwrap();
    assert_eq!(out.status, Status::Refused);
    assert!(w.transcript.is_empty());
}

#[test]
fn the_sweep_revokes_only_this_spaces_old_tokens() {
    let acct = format!("/accounts/{ACCOUNT}");
    let mut w = World::before();
    w.answers.insert(
        format!("GET {acct}/tokens?page=1&per_page=50"),
        ok(json!([
            {"id": "old", "name": "pigeon:rough-pear:0123456789ab:2026-12-04T09:00:00Z", "expires_on": "2026-12-04T09:15:00Z", "status": "active"},
            {"id": "fresh", "name": "pigeon:rough-pear:0123456789ab:2026-12-04T09:59:00Z", "expires_on": "2026-12-04T10:14:00Z", "status": "active"},
            {"id": "other-space", "name": "pigeon:tenant-a:0123456789ab:2026-12-04T09:00:00Z", "expires_on": "2026-12-04T09:15:00Z", "status": "active"},
            {"id": "parent", "name": "rough-pear mint", "status": "active"}
        ])),
    );
    w.answers.insert(
        format!("DELETE {acct}/tokens/old"),
        ok(json!({"id": "old"})),
    );
    let revoked = drive(
        Sweep {
            executor: executor(),
        },
        &mut |e| w.answer(e),
    )
    .result
    .unwrap();
    assert_eq!(revoked, ["old"]);
    w.check(
        "sweep",
        include_str!("../../fixtures/transcripts/sweep.json"),
    );
}

#[test]
fn a_snapshot_reads_on_a_read_token_and_revokes_it() {
    let mut w = World::before();
    let snap = drive(
        Snapshot {
            executor: executor(),
            record: RECORD.into(),
            settings: SETTINGS.into(),
            also_zones: vec![],
            also_artifacts: false,
        },
        &mut |e| w.answer(e),
    )
    .result
    .unwrap();
    let read = snap.read.expect("read");
    assert_eq!(read.account.workers_dev.as_deref(), Some("example"));
    assert_eq!(snap.tokens.len(), 1);
    assert!(snap.tokens[0].revoked && snap.tokens[0].proposal.is_none());
    w.check(
        "snapshot",
        include_str!("../../fixtures/transcripts/snapshot.json"),
    );
}

#[test]
fn a_run_resumes_from_its_snapshot_and_asks_again() {
    let mut w = World::before();
    let inputs = inputs(&mut w);
    let digest = digest(&inputs);
    let job = Execute {
        executor: executor(),
        id: "p1".into(),
        inputs,
        approved: digest,
        person: "owner".into(),
        today: Day(20_791),
    };
    let env = pigeon_kit::Env::test();
    let mut run = pigeon_kit::Run::start(Scripted::new(job), "p1", &env);
    let Step::Do(first) = run.step(&env, None) else {
        panic!("asks")
    };
    let o = w.answer(&first[0].effect);
    let Step::Do(second) = run.step(&env, Some(o)) else {
        panic!("asks again")
    };
    let saved = run.snapshot();
    let mut again = pigeon_kit::Run::<Scripted<Execute>>::resume(saved).expect("resumes");
    let Step::Do(asked) = again.step(&env, None) else {
        panic!("asks after resuming")
    };
    assert_eq!(asked[0].key, second[0].key);
    assert_eq!(asked[0].effect, second[0].effect);
}

#[test]
fn the_digest_with_a_forward_destination_is_the_hosts_bundle_digest() {
    let modules = [("index.js", &b"js"[..]), ("index_bg.wasm", &b"wasm"[..])];
    let texts = super::run::texts(Some("owner@example.org"), None);
    assert_eq!(
        super::run::digest_with(modules, &texts),
        pigeon_spaces_plan::host::run::bundle_digest(modules, Some("owner@example.org"))
    );
    assert_eq!(
        super::run::digest_with(modules, &[]),
        pigeon_spaces_plan::host::run::bundle_digest(modules, None)
    );
}

#[test]
fn the_space_binding_drops_comments_and_keeps_the_values() {
    let record = format!("# a long comment\n{}\n# another, about nothing\n", RECORD);
    let b = space_binding(&record, SETTINGS);
    let (r, s) = super::executor::read_space_binding(&b).expect("reads");
    assert!(!r.contains('#') && !s.lines().any(|l| l.trim_start().starts_with('#')));
    let parsed = |t: &str| t.parse::<toml::Table>().expect("toml");
    assert_eq!(parsed(&r), parsed(RECORD));
    assert_eq!(parsed(&s), parsed(SETTINGS));
    // The same space with or without its comments uploads the same binding.
    assert_eq!(b, space_binding(RECORD, SETTINGS));
    // A text that does not read is kept, for reading the space to refuse.
    assert!(space_binding("not = [toml", "").contains("not = [toml"));
}

#[test]
fn a_long_space_is_uploaded_in_parts_and_reads_back() {
    use super::run::{TEXT_MAX, check_split, joined_space, space_parts};
    let back = |parts: &[(String, String)]| {
        joined_space(|n| parts.iter().find(|(m, _)| m == n).map(|(_, t)| t.clone()))
    };
    // One that fits is one binding, as before.
    let fits = space_binding(RECORD, SETTINGS);
    assert_eq!(
        space_parts(&fits),
        [("PIGEON_SPACE".to_owned(), fits.clone())]
    );
    let exact = "x".repeat(TEXT_MAX);
    assert_eq!(space_parts(&exact).len(), 1);
    check_split("0.23.2", &texts(None, Some(&fits))).expect("any runtime reads one");

    // Spaces and letters of several bytes at the cuts are kept.
    for fill in [" ", "é", "名", "a "] {
        let long = fill.repeat(2 * TEXT_MAX);
        let parts = texts(Some("me@example.test"), Some(&long));
        assert_eq!(parts[1].0, "PIGEON_SPACE");
        assert_eq!(parts[2].0, "PIGEON_SPACE_2");
        assert!(
            parts
                .iter()
                .all(|(_, t)| t.len() <= TEXT_MAX && !t.is_empty())
        );
        assert_eq!(back(&parts).as_deref(), Some(long.as_str()));
    }
    assert_eq!(back(&[]), None);

    // A runtime that reads one binding only is never given two.
    let long = texts(None, Some(&"x".repeat(TEXT_MAX + 1)));
    for old in ["0.4.0", "0.23.2"] {
        let e = check_split(old, &long).expect_err("refused").to_string();
        assert!(e.contains("5001 bytes") && e.contains("0.23.3"), "{e}");
    }
    for new in ["0.23.3", "0.24.0", "1.0.0", ""] {
        check_split(new, &long).expect(new);
    }
}

/// A space that owns a zone: a lender of names under it.
const ZONED: &str = r#"
id = "tenant-a"
title = "tenant-a"
account = { kind = "home" }
worker = "space"
worker_override = true

[capabilities.site]
pin = "^0.2"
placement = "inline"

[[zone]]
name = "example.test"
primary = true
face = "site"

[[site]]
name = "main"
bucket = "space-site"
build = ".pigeon/site.toml"
template = "site@1"

[[route]]
hosts = ["example.test"]
path = "/"
site = "main"
"#;

const ZONED_SETTINGS: &str = r#"
account = "00000000000000000000000000000001"
mail_bucket = "space-mail"
compatibility_date = "2026-11-01"
console = true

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

#[test]
fn a_space_that_owns_a_zone_reads_it_on_a_token_for_that_zone() {
    zone_read(ZONED, vec![]);
}

/// A proposal that adds the space's first zone is planned against a read that looked for it:
/// the zone asked for is read as the record's own, on a token for that zone.
#[test]
fn a_zone_asked_for_is_read_as_the_records_own() {
    let unzoned = ZONED
        .replace(
            "[[zone]]\nname = \"example.test\"\nprimary = true\nface = \"site\"\n",
            "",
        )
        .replace(
            "[[route]]\nhosts = [\"example.test\"]\npath = \"/\"\nsite = \"main\"\n",
            "",
        );
    assert!(!unzoned.contains("[[zone]]"));
    zone_read(&unzoned, vec!["Example.Test.".into()]);
}

/// Drives a snapshot of `record` with `also_zones`, and checks the zone `example.test` was
/// looked up on an account-only token, then read (its DNS) on a token that names it.
fn zone_read(record: &str, also_zones: Vec<String>) {
    const ZONE: &str = "0000000000000000000000000000000a";
    let mut w = World::before();
    let acct = format!("/accounts/{ACCOUNT}");
    let mut put = |m: &str, p: String, r: Value| {
        w.answers.insert(format!("{m} {p}"), ok(r));
    };
    put(
        "GET",
        format!("/zones?name=example.test&account.id={ACCOUNT}&page=1&per_page=50"),
        json!([{"id": ZONE, "name": "example.test", "status": "active"}]),
    );
    put("GET", format!("{acct}/workers/domains"), json!([]));
    put(
        "DELETE",
        format!("{acct}/tokens/tok-zones"),
        json!({"id": "tok-zones"}),
    );
    w.mints.push_front(("tok-zones".into(), "read".into()));
    let mut minted: Vec<Value> = Vec::new();
    let snap = drive(
        Snapshot {
            executor: executor(),
            record: record.into(),
            settings: ZONED_SETTINGS.into(),
            also_zones,
            also_artifacts: false,
        },
        &mut |e| {
            if let Effect::Mint { body } = e {
                minted.push(body.clone());
            }
            w.answer(e)
        },
    )
    .result
    .unwrap();
    // Two read tokens, both revoked: the first finds the zone, the second reads it.
    assert_eq!(snap.tokens.len(), 2, "{:?} {:?}", snap.reason, snap.log);
    assert!(snap.tokens.iter().all(|t| t.revoked));
    let zone_key = format!("com.cloudflare.api.account.zone.{ZONE}");
    let names_zone = |b: &Value| b.to_string().contains(&zone_key);
    assert!(!names_zone(&minted[0]), "the lookup's token holds no zone");
    assert!(
        names_zone(&minted[1]),
        "the read's token holds the zone: {}",
        minted[1]
    );
    let calls = w.calls();
    let by = |path: &str| {
        calls
            .iter()
            .find(|(_, w)| w.contains(path))
            .map(|(k, _)| k.clone())
    };
    assert_eq!(by("/zones?name=").as_deref(), Some("tok-zones"));
    assert_eq!(
        by(&format!("/zones/{ZONE}/dns_records")).as_deref(),
        Some("tok-read"),
        "{calls:#?} {:?}",
        snap.reason
    );
}

/// A Worker secret a selection names is set on a token minted for it alone, revoked after;
/// the transcript holds where it went, never the value or its hash.
#[test]
fn a_secret_is_put_on_its_own_token_and_never_in_the_transcript() {
    let acct = format!("/accounts/{ACCOUNT}");
    let mut w = World::before();
    w.mints = [("tok-secret".to_owned(), "secret".to_owned())].into();
    w.answers.insert(
        format!("DELETE {acct}/tokens/tok-secret"),
        ok(json!({"id": "tok-secret"})),
    );
    let sha256 = w.stage(b"value-of-the-example-key".to_vec());
    let out = drive(
        PutSecret {
            executor: executor(),
            name: "SOURCE_SECRET".into(),
            sha256: sha256.clone(),
        },
        &mut |e| w.answer(e),
    )
    .result
    .unwrap();
    assert_eq!(out.status, Status::Applied, "{:?}", out.reason);
    assert_eq!(out.lines, ["set Worker space's secret SOURCE_SECRET"]);
    assert_eq!(out.tokens.len(), 1);
    assert!(out.tokens[0].revoked && out.tokens[0].purpose == "secret");
    let text = serde_json::to_string(&w.transcript).unwrap();
    assert!(!text.contains("value-of-the-example-key") && !text.contains(&sha256));
    assert!(!serde_json::to_string(&out).unwrap().contains(&sha256));
    w.check(
        "put-secret",
        include_str!("../../fixtures/transcripts/put-secret.json"),
    );

    // A value not held fails the run, and the token is revoked all the same.
    let mut w = World::before();
    w.mints = [("tok-secret".to_owned(), "secret".to_owned())].into();
    w.answers.insert(
        format!("DELETE {acct}/tokens/tok-secret"),
        ok(json!({"id": "tok-secret"})),
    );
    let out = drive(
        PutSecret {
            executor: executor(),
            name: "SOURCE_SECRET".into(),
            sha256: "0".repeat(64),
        },
        &mut |e| w.answer(e),
    )
    .result
    .unwrap();
    assert_eq!(out.status, Status::Failed);
    assert!(out.tokens[0].revoked);
}

/// A Worker secret is cleared on a token minted for it alone, revoked after; one already gone
/// is cleared; the runtime's own are never deleted.
#[test]
fn a_secret_is_cleared_on_its_own_token() {
    let acct = format!("/accounts/{ACCOUNT}");
    for gone in [false, true] {
        let mut w = World::before();
        w.mints = [("tok-secret".to_owned(), "secret".to_owned())].into();
        w.answers.insert(
            format!("DELETE {acct}/tokens/tok-secret"),
            ok(json!({"id": "tok-secret"})),
        );
        w.answers.insert(
            format!("DELETE {acct}/workers/scripts/space/secrets/SOURCE_SECRET"),
            if gone {
                Outcome::Answer {
                    status: 404,
                    body: json!({"success": false, "errors": [{"code": 10056, "message": "not found"}], "result": null}),
                }
            } else {
                ok(json!(null))
            },
        );
        let out = drive(
            DeleteSecret {
                executor: executor(),
                name: "SOURCE_SECRET".into(),
            },
            &mut |e| w.answer(e),
        )
        .result
        .unwrap();
        assert_eq!(out.status, Status::Applied, "{:?}", out.reason);
        assert_eq!(out.lines, ["clear Worker space's secret SOURCE_SECRET"]);
        assert!(out.tokens[0].revoked && out.tokens[0].purpose == "secret");
        let calls = w.calls();
        assert!(
            calls.contains(&(
                "tok-secret".to_owned(),
                "DELETE /workers/scripts/space/secrets/SOURCE_SECRET".to_owned()
            )),
            "{calls:?}"
        );
    }
    // The API refusing fails the run, and the token is revoked all the same.
    let mut w = World::before();
    w.mints = [("tok-secret".to_owned(), "secret".to_owned())].into();
    w.answers.insert(
        format!("DELETE {acct}/tokens/tok-secret"),
        ok(json!({"id": "tok-secret"})),
    );
    w.answers.insert(
        format!("DELETE {acct}/workers/scripts/space/secrets/SOURCE_SECRET"),
        Outcome::Answer {
            status: 403,
            body: json!({"success": false, "errors": [{"code": 10000, "message": "denied"}], "result": null}),
        },
    );
    let out = drive(
        DeleteSecret {
            executor: executor(),
            name: "SOURCE_SECRET".into(),
        },
        &mut |e| w.answer(e),
    )
    .result
    .unwrap();
    assert_eq!(out.status, Status::Failed);
    assert!(out.tokens[0].revoked);
    let mut w = World::before();
    let out = drive(
        DeleteSecret {
            executor: executor(),
            name: "MINT_KEY".into(),
        },
        &mut |e| w.answer(e),
    )
    .result
    .unwrap();
    assert_eq!(out.status, Status::Refused);
    assert!(w.transcript.is_empty());
}

/// The runtime's own names, and names a selection cannot give, are refused before anything is
/// asked.
#[test]
fn the_runtime_s_own_secrets_are_never_put() {
    for name in RUNTIME_NAMES
        .iter()
        .copied()
        .chain(["PIGEON_ANY", "lower", "1ST", "", "A-B"])
    {
        assert!(check_secret_name(name).is_err(), "{name}");
        let mut w = World::before();
        let out = drive(
            PutSecret {
                executor: executor(),
                name: name.into(),
                sha256: w.stage(b"v".to_vec()),
            },
            &mut |e| w.answer(e),
        )
        .result
        .unwrap();
        assert_eq!(out.status, Status::Refused, "{name}");
        assert!(w.transcript.is_empty(), "{name}");
    }
    assert!(check_secret_name("SOURCE_SECRET").is_ok());
    let mut e = executor();
    e.worker = None;
    let mut w = World::before();
    let out = drive(
        PutSecret {
            executor: e,
            name: "SOURCE_SECRET".into(),
            sha256: w.stage(b"v".to_vec()),
        },
        &mut |e| w.answer(e),
    )
    .result
    .unwrap();
    assert_eq!(out.status, Status::Refused);
    assert!(w.transcript.is_empty());
}

/// A snapshot asked to read Artifacts (plan.md A3) reads the space's namespace and Queue as
/// the record's own though the record keeps its repository on GitHub, on a read token that
/// carries the Artifacts groups; the read holds them, so a proposal that moves the repository
/// to Artifacts can be planned against it.
#[test]
fn a_snapshot_asked_for_artifacts_reads_them_for_a_record_not_yet_there() {
    assert!(!RECORD.contains("kind = \"artifacts\""));
    let mut w = World::before();
    // An account whose groups include Artifacts' and Queues'.
    let mut all = groups();
    for (i, n) in [
        group::ARTIFACTS_READ,
        group::ARTIFACTS_EDIT,
        group::QUEUES_READ,
        group::QUEUES_WRITE,
    ]
    .iter()
    .enumerate()
    {
        all.as_array_mut().unwrap().push(json!({
            "id": format!("{:032x}", 100 + i), "name": n, "scopes": ["com.cloudflare.api.account"]
        }));
    }
    w.answers.insert(
        format!("GET /accounts/{ACCOUNT}/tokens/permission_groups"),
        ok(all),
    );
    let mut minted: Vec<Value> = Vec::new();
    let mut paths: Vec<String> = Vec::new();
    let snap = drive(
        Snapshot {
            executor: executor(),
            record: RECORD.into(),
            settings: SETTINGS.into(),
            also_zones: vec![],
            also_artifacts: true,
        },
        &mut |e| {
            match e {
                Effect::Mint { body } => minted.push(body.clone()),
                Effect::Send { request, .. } => {
                    paths.push(request.path.clone());
                    if request.path.contains("/queues?") {
                        return ok(json!([]));
                    }
                }
                _ => {}
            }
            w.answer(e)
        },
    )
    .result
    .unwrap();
    let read = snap
        .read
        .unwrap_or_else(|| panic!("the read: {:?} {:#?}", snap.reason, paths));
    let seen = read.account.artifacts.expect("Artifacts were read");
    assert!(!seen.namespace && seen.repos.is_empty(), "{seen:?}");
    assert!(
        paths
            .iter()
            .any(|p| p.ends_with("/artifacts/namespaces/rough-pear")),
        "{paths:#?}"
    );
    assert!(
        minted.iter().any(|b| {
            let t = b.to_string();
            // Artifacts Read and Queues Read, by the ids given above.
            t.contains(&format!("{:032x}", 100)) && t.contains(&format!("{:032x}", 102))
        }),
        "{minted:#?}"
    );

    // Not asked: nothing of Artifacts is read.
    let mut w = World::before();
    let snap = drive(
        Snapshot {
            executor: executor(),
            record: RECORD.into(),
            settings: SETTINGS.into(),
            also_zones: vec![],
            also_artifacts: false,
        },
        &mut |e| w.answer(e),
    )
    .result
    .unwrap();
    assert_eq!(snap.read.expect("the read").account.artifacts, None);
}

/// 0.10.1: the content bucket's lifecycle is read whether or not the record selects
/// `buckets.hydrate`, so a proposal planned on the running record (none) sees the tidy rules
/// the bucket still holds, as the apply's read on the proposed record (hydrate) does.
#[test]
fn the_content_bucket_s_tidy_rules_are_read_without_hydrate() {
    let mut w = World::before();
    let acct = format!("/accounts/{ACCOUNT}");
    w.answers.insert(
        format!("GET {acct}/r2/buckets?per_page=1000"),
        ok(json!({"buckets": [{"name": "space-site"}, {"name": "space-data"}]})),
    );
    let rules = crate::account::tidy_rules()
        .iter()
        .map(|r| serde_json::to_value(r).unwrap())
        .collect::<Vec<_>>();
    w.answers.insert(
        format!("GET {acct}/r2/buckets/space-data/lifecycle"),
        ok(json!({ "rules": rules })),
    );
    let mut space = pigeon_spaces_host::Space::load(RECORD, SETTINGS, &offer(), &|_| None).unwrap();
    assert!(
        space
            .record
            .selection(pigeon_spaces_host::HYDRATE)
            .is_none()
    );
    space.settings.buckets = Some(
        toml::from_str(
            r#"site = "space-site"
data = "space-data"
audit = "space-audit""#,
        )
        .unwrap(),
    );
    let got = drive(
        ReadAccount {
            account: ACCOUNT.into(),
            record: space.record.clone(),
            settings: space.settings.clone(),
            worker: Some("space".into()),
            key: Key::Run,
        },
        &mut |e| w.answer(e),
    )
    .result
    .unwrap();
    assert!(
        w.calls()
            .iter()
            .any(|(_, c)| c == "GET /r2/buckets/space-data/lifecycle"),
        "{:?}",
        w.calls()
    );
    assert_eq!(got.read.account.state("tidy:space-data"), "tidy");
}

/// A secret the runtime makes for itself is put by its run, and no person enters or clears it.
#[test]
fn a_made_secret_is_put_and_never_entered_or_cleared() {
    use super::executor::MADE_SECRETS;
    let acct = format!("/accounts/{ACCOUNT}");
    for name in MADE_SECRETS {
        assert!(check_secret_name(name).is_err(), "{name}");
        let mut w = World::before();
        w.mints = [("tok-secret".to_owned(), "secret".to_owned())].into();
        w.answers.insert(
            format!("DELETE {acct}/tokens/tok-secret"),
            ok(json!({"id": "tok-secret"})),
        );
        let out = drive(
            PutSecret {
                executor: executor(),
                name: (*name).into(),
                sha256: w.stage(b"v".to_vec()),
            },
            &mut |e| w.answer(e),
        )
        .result
        .unwrap();
        assert_eq!(out.status, Status::Applied, "{:?}", out.reason);
        let mut w = World::before();
        let out = drive(
            DeleteSecret {
                executor: executor(),
                name: (*name).into(),
            },
            &mut |e| w.answer(e),
        )
        .result
        .unwrap();
        assert_eq!(out.status, Status::Refused);
        assert!(w.transcript.is_empty());
    }
}
