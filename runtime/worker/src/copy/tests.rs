//! Bucket imports against a Cloudflare in memory: its tokens, buckets and one Super Slurper
//! job, and both buckets' S3 listings; the executor's alarm stepped by hand.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use pigeon_buckets::Keys;
use pigeon_buckets_import::{JobSpec, Report, SourceSpec};
use pigeon_cloud_cloudflare::{Body, Request, Response};
use pigeon_cloud_tokens::{TokenUse, group};
use pigeon_kit::Env;
use pigeon_spaces_host::Space;
use pigeon_web_console::host::Who;
use pigeon_web_console::host::at;
use pigeon_web_console::host::copies::{
    COPIES_VIEW, COPY_ABANDON, COPY_CHECK, COPY_COMPARE, COPY_RESUME, COPY_RETRY, COPY_STATUS,
    COPY_STOP,
};
use serde_json::{Value, json};

use super::*;
use crate::console::{Config, Console, Reply, Req};
use crate::store::memory::Memory;
use crate::store::{get_json, put_json};

const ACCOUNT: &str = "00000000000000000000000000000001";
const NOW: i64 = 1_796_378_400_000;
const RUN: &str = "20261213-import-photos-a-0a1b2c";
const BUCKET: &str = "rough-pear-temp-photos-a-2026-12-13";
const MIN: i64 = 60_000;

const RECORD: &str = r#"
id = "rough-pear"
title = "rough-pear"
account = { kind = "home" }
worker = "space"

[capabilities.site]
pin = "^0.2"
placement = "inline"

[capabilities."buckets.import"]
pin = "^0.1"

[capabilities."buckets.import".options]
source = "backblaze:home-a"
endpoint = "https://s3.eu-central-003.example.test"
region = "eu-central-003"
bucket = "photos-a"
max_minutes = 60
key_id = "${IMPORT_KEY_ID}"
secret = "${IMPORT_SECRET}"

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
for = ["site"]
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

fn config() -> Config {
    let space = Space::load(RECORD, SETTINGS, &crate::space::offer(), &|_| None).expect("space");
    Config::new(&space, RECORD, SETTINGS, None, "rough-pear.example.test").expect("config")
}

fn block<F: std::future::Future>(f: F) -> F::Output {
    pollster::block_on(f)
}

fn ok(result: Value) -> Response {
    Response::new(
        200,
        json!({"success": true, "errors": [], "messages": [], "result": result}).to_string(),
    )
}

fn refused(status: u16, message: &str) -> Response {
    Response::new(
        status,
        json!({"success": false, "errors": [{"code": 10000, "message": message}], "result": null})
            .to_string(),
    )
}

/// A progress answer: status, objects, transferred, skipped, failed.
type Poll = (&'static str, u64, u64, u64, u64);

/// Cloudflare's API in memory.
#[derive(Default)]
struct Cloud {
    minted: RefCell<Vec<String>>,
    revoked: RefCell<Vec<String>>,
    buckets: RefCell<Vec<String>>,
    /// How many creates answer 409 first.
    busy: Cell<u32>,
    /// The progress each poll answers in turn: status, objects, transferred, skipped, failed.
    polls: RefCell<Vec<Poll>>,
    polled: Cell<usize>,
    logs: RefCell<Vec<Value>>,
    /// The job's create bodies, and its pauses, resumes and aborts.
    created: RefCell<Vec<Value>>,
    puts: RefCell<Vec<String>>,
    /// `METHOD path` and the token, each call.
    calls: RefCell<Vec<(String, String)>>,
    /// A call that loses the isolate once: before it is done, or after.
    die: RefCell<Option<(&'static str, bool)>>,
    /// How many target prechecks answer `error` first; whether the source's does, always.
    target_refusals: Cell<u32>,
    source_refused: Cell<bool>,
    /// Whether the source's precheck takes only the bucket in the endpoint's host, as Super
    /// Slurper does for Backblaze B2.
    source_bucket_in_host: Cell<bool>,
    /// The pauses waited, in ms.
    paused: RefCell<Vec<u64>>,
}

fn groups() -> Value {
    let mut g: Vec<Value> = [group::R2_READ, group::R2_WRITE]
        .iter()
        .enumerate()
        .map(|(i, n)| {
            json!({"id": format!("{:032x}", i + 1), "name": n, "scopes": ["com.cloudflare.api.account"]})
        })
        .collect();
    g.push(json!({
        "id": format!("{:032x}", 9),
        "name": pigeon_cloud_tokens::BUCKET_ITEM_WRITE,
        "scopes": [pigeon_cloud_tokens::BUCKET_SCOPE],
    }));
    Value::Array(g)
}

impl Cloud {
    fn answer(&self, what: &str, r: &Request) -> Response {
        match what {
            "GET /tokens/permission_groups" => ok(groups()),
            "POST /tokens" => {
                let n = self.minted.borrow().len() + 1;
                let id = format!("tok-{n}");
                self.minted.borrow_mut().push(id.clone());
                ok(
                    json!({"id": id, "name": "pigeon:rough-pear:x", "value": format!("value-{n}"),
                    "expires_on": "2026-12-13T12:00:00Z"}),
                )
            }
            w if w.starts_with("DELETE /tokens/") => {
                self.revoked
                    .borrow_mut()
                    .push(w["DELETE /tokens/".len()..].to_owned());
                ok(json!({}))
            }
            "POST /r2/buckets" => {
                let Body::Json(b) = &r.body else {
                    return refused(400, "no body");
                };
                let name = b["name"].as_str().unwrap_or_default().to_owned();
                if self.buckets.borrow().contains(&name) {
                    return refused(409, "The bucket you tried to create already exists");
                }
                self.buckets.borrow_mut().push(name);
                ok(json!({}))
            }
            w if w.starts_with("GET /r2/buckets/") => {
                let name = &w["GET /r2/buckets/".len()..];
                if self.buckets.borrow().iter().any(|b| b == name) {
                    ok(json!({"name": name}))
                } else {
                    refused(404, "The specified bucket does not exist.")
                }
            }
            "PUT /slurper/target/connectivity-precheck" => {
                if self.target_refusals.get() > 0 {
                    self.target_refusals.set(self.target_refusals.get() - 1);
                    return ok(json!({"connectivityStatus": "error"}));
                }
                ok(json!({"connectivityStatus": "success"}))
            }
            "PUT /slurper/source/connectivity-precheck" => {
                if self.source_refused.get() {
                    return Response::new(403, "{\"error\":\"the source refused the key\"}");
                }
                let endpoint = match &r.body {
                    Body::Json(b) => b["endpoint"].as_str().unwrap_or_default().to_owned(),
                    _ => String::new(),
                };
                if self.source_bucket_in_host.get() && !endpoint.starts_with("https://photos-a.") {
                    return Response::new(
                        403,
                        "{\"connectivityStatus\":\"error\",\"reason\":\"Preconnectivity failed\"}",
                    );
                }
                ok(json!({"connectivityStatus": "success"}))
            }
            "POST /slurper/jobs" => {
                if self.busy.get() > 0 {
                    self.busy.set(self.busy.get() - 1);
                    return refused(409, "too many jobs");
                }
                if let Body::Json(b) = &r.body {
                    self.created.borrow_mut().push(b.clone());
                }
                ok(json!({"id": "job-1"}))
            }
            "GET /slurper/jobs/job-1/progress" => {
                let polls = self.polls.borrow();
                let i = self.polled.get().min(polls.len() - 1);
                self.polled.set(self.polled.get() + 1);
                let (status, objects, transferred, skipped, failed) = polls[i];
                ok(
                    json!({"id": "job-1", "createdAt": "", "status": status, "objects": objects,
                    "transferredObjects": transferred, "skippedObjects": skipped,
                    "failedObjects": failed}),
                )
            }
            w if w.starts_with("GET /slurper/jobs/job-1/logs") => {
                let offset: usize = w
                    .rsplit_once("offset=")
                    .and_then(|(_, n)| n.parse().ok())
                    .unwrap_or(0);
                let logs = self.logs.borrow();
                ok(Value::Array(
                    logs.iter().skip(offset).take(50).cloned().collect(),
                ))
            }
            w if w.starts_with("PUT /slurper/jobs/job-1/") => {
                self.puts
                    .borrow_mut()
                    .push(w["PUT /slurper/jobs/job-1/".len()..].to_owned());
                ok(json!({}))
            }
            _ => refused(404, "no route"),
        }
    }
}

impl pigeon_runtime_transport::Http for Cloud {
    async fn send(&self, r: &Request, token: &str) -> Result<Response, String> {
        let path = r.path.replace(&format!("/accounts/{ACCOUNT}"), "");
        let what = format!("{} {path}", r.method.as_str());
        self.calls
            .borrow_mut()
            .push((what.clone(), token.to_owned()));
        let die = *self.die.borrow();
        if let Some((call, after)) = die
            && what.starts_with(call)
        {
            *self.die.borrow_mut() = None;
            if after {
                let _ = self.answer(&what, r);
            }
            panic!("the isolate is lost during {what}");
        }
        Ok(self.answer(&what, r))
    }

    async fn pause(&self, ms: u64) {
        self.paused.borrow_mut().push(ms);
    }
}

/// Both buckets over S3: the source's keys, and what the job copied.
#[derive(Default)]
struct S3 {
    source: RefCell<BTreeMap<String, u64>>,
    target: RefCell<BTreeMap<String, u64>>,
    /// Each request's host.
    hosts: RefCell<Vec<String>>,
    /// How many of the temporary bucket's listings R2 refuses (401) first.
    target_refusals: Cell<u32>,
    /// Keys a listing page answers (none: all of them).
    page: Cell<Option<usize>>,
    /// The request (counted from 1, all alarms) during which the isolate is lost.
    die_at: Cell<Option<usize>>,
}

impl Fetch for S3 {
    async fn send(&self, req: &pigeon_buckets_s3::Request) -> Result<(u16, Vec<u8>), String> {
        let host = req.url.split('/').nth(2).unwrap_or_default().to_owned();
        self.hosts.borrow_mut().push(host.clone());
        if self.die_at.get() == Some(self.hosts.borrow().len()) {
            self.die_at.set(None);
            panic!(
                "the isolate is lost during listing {}",
                self.hosts.borrow().len()
            );
        }
        let r2 = host.ends_with("r2.cloudflarestorage.com");
        if r2 && self.target_refusals.get() > 0 {
            self.target_refusals.set(self.target_refusals.get() - 1);
            return Ok((
                401,
                b"<Error><Code>Unauthorized</Code><Message>Unauthorized</Message></Error>".to_vec(),
            ));
        }
        let objects = if r2 {
            self.target.borrow().clone()
        } else {
            self.source.borrow().clone()
        };
        // Paged: the continuation is `i<index>` of the next key.
        let from: usize = req
            .url
            .split("continuation-token=i")
            .nth(1)
            .and_then(|t| t.split('&').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        let take = self.page.get().unwrap_or(usize::MAX);
        let all: Vec<(String, u64)> = objects.into_iter().collect();
        let end = from.saturating_add(take).min(all.len());
        let mut xml = match end < all.len() {
            true => format!(
                "<ListBucketResult><IsTruncated>true</IsTruncated>\
                 <NextContinuationToken>i{end}</NextContinuationToken>"
            ),
            false => String::from("<ListBucketResult><IsTruncated>false</IsTruncated>"),
        };
        for (k, s) in &all[from.min(end)..end] {
            xml.push_str(&format!(
                "<Contents><Key>{k}</Key><Size>{s}</Size><ETag>\"e\"</ETag></Contents>"
            ));
        }
        xml.push_str("</ListBucketResult>");
        Ok((200, xml.into_bytes()))
    }
}

fn keys() -> Keys {
    Keys {
        access_key_id: "key-a".into(),
        secret_access_key: "secret-a".into(),
    }
}

fn job() -> JobSpec {
    JobSpec {
        space: "rough-pear".into(),
        run: RUN.into(),
        source: SourceSpec {
            account: "backblaze:home-a".into(),
            endpoint: "https://s3.eu-central-003.example.test".into(),
            region: Some("eu-central-003".into()),
            bucket: "photos-a".into(),
            prefix: None,
        },
        bucket: BUCKET.into(),
        max_minutes: 60,
        retry_of: None,
    }
}

/// Keeps the run as an approved start does ([`dispatch`]).
fn queue(state: &Memory) {
    queue_job(state, job());
}

/// Keeps `job`'s run as an approved start does.
fn queue_job(state: &Memory, job: JobSpec) {
    let run = job.run.clone();
    let digest = pigeon_kit::Digest::of("subject", &json!({"run": run})).to_string();
    let k = Kept {
        run: run.clone(),
        proposal: "p1".into(),
        approval: "a1".into(),
        key: "a1/d/0".into(),
        subject: digest,
        job,
        approved_by: "owner".into(),
        approved_ms: NOW,
        queued_ms: NOW,
        status: "queued".into(),
        asked: None,
        wake_ms: Some(NOW),
        figures: Figures::default(),
        job_id: None,
        ends_ms: None,
        updated_ms: None,
        error: None,
        complete: None,
    };
    block(put_json(state, &copy_key(&run), &k)).unwrap();
}

fn at_min(min: i64) -> Env {
    Env {
        now_ms: NOW + min * MIN,
        entropy: [min as u8 + 3; 32],
    }
}

struct World {
    cfg: Config,
    state: Memory,
    mail: Memory,
    cloud: Cloud,
    s3: S3,
}

impl World {
    fn new() -> World {
        let w = World {
            cfg: config(),
            state: Memory::default(),
            mail: Memory::default(),
            cloud: Cloud::default(),
            s3: S3::default(),
        };
        for (k, s) in [("a/1.jpg", 10), ("a/2.jpg", 20), ("b.txt", 3)] {
            w.s3.source.borrow_mut().insert(k.into(), s);
        }
        w
    }

    fn console(&self) -> Console<'_, Memory, Cloud> {
        Console {
            mint_key: Some("parent-key".into()),
            ..Console::new(&self.cfg, &self.state, &self.mail, &self.cloud)
        }
    }

    /// The executor's alarm at `min` minutes.
    fn alarm(&self, min: i64) -> Tick {
        block(
            self.console()
                .copies(&at_min(min), &self.s3, Some(&keys()), ""),
        )
    }

    /// The alarm at `min`, its isolate lost.
    fn alarm_lost(&self, min: i64) {
        let c = self.console();
        let lost = catch_unwind(AssertUnwindSafe(|| {
            block(c.copies(&at_min(min), &self.s3, Some(&keys()), ""))
        }));
        assert!(lost.is_err(), "the isolate was not lost");
    }

    fn kept(&self) -> Kept {
        block(get_json::<_, Kept>(&self.state, &copy_key(RUN)))
            .unwrap()
            .unwrap()
            .0
    }

    fn report(&self) -> Option<Report> {
        block(get_json::<_, Report>(&self.state, &report_key(RUN)))
            .unwrap()
            .map(|(r, _)| r)
    }

    /// The job copies everything.
    fn copied(&self) {
        *self.s3.target.borrow_mut() = self.s3.source.borrow().clone();
    }

    fn token_uses(&self) -> Vec<TokenUse> {
        self.state
            .objects
            .borrow()
            .iter()
            .filter(|(k, _)| k.starts_with(at::TOKENS))
            .map(|(_, (b, ..))| serde_json::from_slice(b).unwrap())
            .collect()
    }

    /// Every token minted was revoked, and its record says so.
    fn all_revoked(&self) {
        let mut minted = self.cloud.minted.borrow().clone();
        let mut revoked = self.cloud.revoked.borrow().clone();
        minted.sort();
        revoked.sort();
        revoked.dedup();
        assert_eq!(minted, revoked);
        let uses = self.token_uses();
        assert_eq!(uses.len(), minted.len());
        assert!(uses.iter().all(|t| t.revoked), "{uses:?}");
    }

    fn ask(&self, path: &str, who: &Who) -> (u16, Value) {
        let body = serde_json::to_vec(&json!({"run": RUN})).unwrap();
        let req = Req {
            method: "POST",
            path,
            cookie: None,
            authorization: None,
            origin: Some(self.cfg.origin()),
            body: &body,
        };
        let c = self.console();
        match block(c.route(who, &req, &at_min(0))) {
            Some(Reply::Json { status, body, .. }) => {
                if status == 200 {
                    assert!(c.take_wake_copies(), "the executor is woken");
                }
                (status, body)
            }
            other => panic!("{other:?}"),
        }
    }
}

fn cli() -> Who {
    Who::Proposer { id: "cli".into() }
}

#[test]
fn a_run_copies_compares_and_revokes_every_token() {
    let w = World::new();
    w.cloud
        .polls
        .replace(vec![("running", 3, 0, 0, 0), ("completed", 3, 3, 0, 0)]);
    queue(&w.state);

    // The first alarm: the bucket made, the job started on a bucket token, polled, waiting.
    let t = w.alarm(0);
    assert_eq!(t.wake_ms, Some(NOW + 5 * MIN), "{:?}", t.said);
    assert!(t.under_way);
    let k = w.kept();
    assert_eq!(k.status, "copying");
    assert_eq!(k.job_id.as_deref(), Some("job-1"));
    assert_eq!(k.figures.objects, 3);
    assert_eq!(k.ends_ms, Some(NOW + 60 * MIN));
    assert_eq!(w.cloud.buckets.borrow().as_slice(), [BUCKET]);
    // The job's body: overwrite off, the source's keys, the bucket token's S3 credentials.
    let body = w.cloud.created.borrow()[0].clone();
    assert_eq!(body["overwrite"], false);
    assert_eq!(body["source"]["vendor"], "s3");
    assert_eq!(body["source"]["secret"]["accessKeyId"], "key-a");
    assert_eq!(body["target"]["bucket"], BUCKET);
    let bucket_token = w.cloud.minted.borrow()[1].clone();
    assert_eq!(
        body["target"]["secret"]["accessKeyId"],
        bucket_token.as_str()
    );
    assert_eq!(
        body["target"]["secret"]["secretAccessKey"],
        pigeon_cloud_tokens::s3_credentials(&bucket_token, "value-2").secret_access_key
    );
    // The API calls on the alarm's account token, minted and revoked by the parent key.
    for (what, token) in w.cloud.calls.borrow().iter() {
        let parent = what.contains("/tokens");
        assert_eq!(token == "parent-key", parent, "{what}");
    }
    assert!(w.cloud.revoked.borrow().contains(&"tok-1".to_owned()));
    // Nothing is due before its time.
    let early = w.alarm(2);
    assert_eq!(early.wake_ms, Some(NOW + 5 * MIN));
    assert_eq!(w.cloud.polled.get(), 1);

    // Five minutes on: completed; the bucket token revoked; both buckets listed and compared.
    w.copied();
    let t = w.alarm(5);
    assert_eq!(t.wake_ms, None, "{:?}", t.said);
    assert!(!t.under_way);
    let k = w.kept();
    assert_eq!(k.status, "done");
    assert_eq!(k.complete, Some(true));
    assert_eq!(k.figures.transferred, 3);
    let r = w.report().unwrap();
    assert!(r.complete(), "{r:?}");
    assert_eq!(r.comparison.as_ref().unwrap().source_objects, 3);
    assert!(r.tokens.iter().all(|t| t.revoked));
    // The source listed on its endpoint, the target on R2's.
    let hosts = w.s3.hosts.borrow();
    assert!(hosts.contains(&"s3.eu-central-003.example.test".to_owned()));
    assert!(hosts.contains(&format!("{ACCOUNT}.r2.cloudflarestorage.com")));
    w.all_revoked();
    // An ended run is not stepped again.
    let calls = w.cloud.calls.borrow().len();
    assert_eq!(w.alarm(30).wake_ms, None);
    assert_eq!(w.cloud.calls.borrow().len(), calls);
}

#[test]
fn a_run_reports_the_keys_that_failed_or_differ() {
    let w = World::new();
    w.cloud.polls.replace(vec![("completed", 3, 2, 0, 1)]);
    w.cloud.logs.replace(vec![json!({
        "logType": "importErrorRetryExhaustion", "objectKey": "a/2.jpg", "message": "retries ran out",
    })]);
    w.s3.target.borrow_mut().insert("a/1.jpg".into(), 10);
    w.s3.target.borrow_mut().insert("b.txt".into(), 4);
    queue(&w.state);
    w.alarm(0);
    let k = w.kept();
    assert_eq!(k.status, "done");
    assert_eq!(k.complete, Some(false));
    assert_eq!(k.figures.failed, 1);
    let r = w.report().unwrap();
    assert_eq!(r.failed_keys[0].key, "a/2.jpg");
    let c = r.comparison.unwrap();
    assert_eq!((c.missing, c.size_differs), (1, 1));
    w.all_revoked();

    // Its view lists them.
    let req = Req {
        method: "GET",
        path: "/_pigeon/console/view/import?run=20261213-import-photos-a-0a1b2c",
        cookie: None,
        authorization: None,
        origin: None,
        body: b"",
    };
    let Ok(Reply::Json { body, .. }) = block(w.console().copy_view(&req, 0)) else {
        panic!("no view");
    };
    let html = body["html"].as_str().unwrap();
    assert!(
        html.contains("<code>a/2.jpg</code> retries ran out"),
        "{html}"
    );
    assert!(
        html.contains("1 missing, 0 extra, 1 of another size"),
        "{html}"
    );
    // What follows: bind the bucket, then hydrate from it, the keys checked first.
    assert!(html.contains("The copy is not whole"), "{html}");
    assert!(html.contains(&format!("imported = \"{BUCKET}\"")), "{html}");
}

#[test]
fn stop_pauses_the_job_and_resume_goes_on() {
    let w = World::new();
    w.cloud.polls.replace(vec![
        ("running", 3, 1, 0, 0),
        ("running", 3, 2, 0, 0),
        ("completed", 3, 3, 0, 0),
    ]);
    queue(&w.state);
    w.alarm(0);

    // Stopped with a proposer key: kept on the run, done by the next alarm at once.
    let (status, body) = w.ask(COPY_STOP, &cli());
    assert_eq!(status, 200, "{body}");
    assert_eq!(w.kept().asked.as_ref().unwrap().want, Want::Stop);
    let (status, _) = w.ask(COPY_STOP, &cli());
    assert_eq!(status, 200, "asked again, the same");
    let (status, body) = w.ask(COPY_RESUME, &cli());
    assert_eq!(status, 409, "{body}");
    let t = w.alarm(1);
    assert_eq!(w.cloud.puts.borrow().as_slice(), ["pause"]);
    assert_eq!(t.wake_ms, None, "a paused run waits for its owner");
    assert!(!t.under_way);
    let k = w.kept();
    assert_eq!((k.status.as_str(), k.asked.is_none()), ("paused", true));
    // Paused, it is not stepped.
    w.alarm(20);
    assert_eq!(w.cloud.polled.get(), 1);

    // Resumed: the job goes on and completes.
    let (status, body) = w.ask(COPY_RESUME, &cli());
    assert_eq!(status, 200, "{body}");
    let t = w.alarm(21);
    assert_eq!(w.cloud.puts.borrow().as_slice(), ["pause", "resume"]);
    assert_eq!(w.kept().status, "copying");
    assert_eq!(t.wake_ms, Some(NOW + 26 * MIN));
    w.copied();
    w.alarm(26);
    w.alarm(31);
    assert_eq!(w.kept().status, "done");
    w.all_revoked();
}

#[test]
fn abandon_aborts_the_job_and_keeps_the_bucket() {
    let w = World::new();
    w.cloud.polls.replace(vec![("running", 3, 1, 0, 0)]);
    queue(&w.state);
    w.alarm(0);
    let (status, body) = w.ask(COPY_ABANDON, &cli());
    assert_eq!(status, 200, "{body}");
    let t = w.alarm(1);
    assert_eq!(t.wake_ms, None);
    assert_eq!(w.cloud.puts.borrow().as_slice(), ["abort"]);
    let k = w.kept();
    assert_eq!(k.status, "aborted");
    let r = w.report().unwrap();
    assert_eq!(r.ending, pigeon_buckets_import::Ending::Aborted);
    assert_eq!(w.cloud.buckets.borrow().as_slice(), [BUCKET]);
    w.all_revoked();
    // Ended: nothing more may be asked.
    let (status, _) = w.ask(COPY_STOP, &cli());
    assert_eq!(status, 409);
}

#[test]
fn a_run_goes_on_after_its_isolate_is_lost() {
    let w = World::new();
    w.cloud
        .polls
        .replace(vec![("running", 3, 1, 0, 0), ("completed", 3, 3, 0, 0)]);
    queue(&w.state);

    // Lost once the bucket is made, before its answer: the bucket it made is taken.
    w.cloud.die.replace(Some(("POST /r2/buckets", true)));
    w.alarm_lost(0);
    assert_eq!(w.cloud.buckets.borrow().len(), 1);
    // Lost while the job is created: the bucket token's value is gone with it, so another is
    // minted (the first is revoked at the end).
    w.cloud.die.replace(Some(("POST /slurper/jobs", false)));
    w.alarm_lost(1);
    let t = w.alarm(2);
    assert_eq!(w.kept().status, "copying", "{:?}", t.said);
    assert_eq!(w.cloud.created.borrow().len(), 1);
    // Lost mid-copy, while polled: polled again by the next alarm.
    w.cloud
        .die
        .replace(Some(("GET /slurper/jobs/job-1/progress", false)));
    w.alarm_lost(7);
    w.copied();
    w.alarm(8);
    w.alarm(13);
    let k = w.kept();
    assert_eq!(k.status, "done", "{k:?}");
    assert_eq!(k.complete, Some(true));
    assert!(k.error.is_none());
    // Every token minted, the lost isolates' included, is revoked: by the run, or (an alarm's
    // own token lost with it) by the sweep after its 15 minutes.
    let r = w.report().unwrap();
    assert!(
        r.tokens.len() >= 2 && r.tokens.iter().all(|t| t.revoked),
        "{r:?}"
    );
    let revoked = w.cloud.revoked.borrow();
    for t in &r.tokens {
        assert!(revoked.contains(&t.id), "{}", t.id);
    }
}

#[test]
fn a_busy_account_is_waited_for() {
    let w = World::new();
    w.cloud.busy.set(2);
    w.cloud.polls.replace(vec![("completed", 3, 3, 0, 0)]);
    w.copied();
    queue(&w.state);
    let t = w.alarm(0);
    assert_eq!(w.kept().status, "starting");
    assert_eq!(t.wake_ms, Some(NOW + 5 * MIN), "{:?}", t.said);
    w.alarm(5);
    assert_eq!(w.kept().status, "starting");
    w.alarm(10);
    assert_eq!(w.kept().status, "done");
    let r = w.report().unwrap();
    assert!(
        r.notes.iter().any(|n| n.contains("as many jobs as it may")),
        "{r:?}"
    );
    assert!(r.complete());
    w.all_revoked();
}

#[test]
fn without_the_source_keys_the_run_fails_and_revokes() {
    let w = World::new();
    queue(&w.state);
    for min in [0, 1, 2] {
        block(
            w.console()
                .copies(&at_min(min), &w.s3, None, "${SOURCE_SECRET}"),
        );
    }
    let k = w.kept();
    assert_eq!(k.status, "failed");
    assert!(
        k.error.as_deref().unwrap().contains("${SOURCE_SECRET}"),
        "{k:?}"
    );
    w.all_revoked();
}

#[test]
fn the_imports_view_status_and_check_read_the_runs() {
    let w = World::new();
    w.cloud.polls.replace(vec![("running", 3, 1, 0, 0)]);
    queue(&w.state);
    w.alarm(0);
    let c = w.console();
    let Ok(Reply::Json { body, .. }) = block(c.copies_view()) else {
        panic!("no view");
    };
    let html = body["html"].as_str().unwrap();
    assert!(html.contains(RUN) && html.contains(BUCKET), "{html}");
    assert!(html.contains("data-copy-stop") && html.contains("Copy a bucket into R2"));
    assert_eq!(COPIES_VIEW, "/_pigeon/console/view/imports");

    // `pigeon import status`, with a proposer key.
    let req = Req {
        method: "POST",
        path: COPY_STATUS,
        cookie: None,
        authorization: None,
        origin: None,
        body: b"{}",
    };
    let Some(Reply::Json { body, .. }) = block(c.route(&cli(), &req, &at_min(1))) else {
        panic!("no status");
    };
    assert_eq!(body["runs"][0]["run"], RUN);
    assert_eq!(body["runs"][0]["status"], "copying");
    assert!(
        !body.to_string().contains("value-"),
        "never a token's value"
    );

    // The card's check: a new run, its bucket not the one taken.
    let form = serde_json::to_vec(&json!({"prefix": "2024/", "max_minutes": 30})).unwrap();
    let req = Req {
        method: "POST",
        path: COPY_CHECK,
        cookie: None,
        authorization: None,
        origin: None,
        body: &form,
    };
    let Ok(Reply::Json { body, .. }) = block(c.copy_check(&req, &at_min(1))) else {
        panic!("no check");
    };
    assert_eq!(body["subject"]["to"]["capability"], "buckets.import");
    assert_eq!(body["subject"]["to"]["tool"], "start");
    let bucket = body["bucket"].as_str().unwrap();
    assert!(
        bucket.starts_with("rough-pear-temp-photos-a-") && bucket != BUCKET,
        "{bucket}"
    );
    assert_eq!(body["subject"]["change"]["max_minutes"], 30);
    assert_eq!(body["subject"]["change"]["source"]["prefix"], "2024/");
}

#[test]
fn a_start_is_checked_against_the_space() {
    // The record names its own source key, as `${NAME}` (loaded by `config()`).
    let names = pigeon_runtime_transport::copies::source_secrets(&config().record).unwrap();
    assert_eq!(names[1], ("secret", "IMPORT_SECRET".to_owned()));
    let mut j = job();
    let subject = |j: &JobSpec| pigeon_runtime_transport::copies::start_subject(j).unwrap();
    assert!(check("rough-pear", &subject(&j)).is_ok());
    j.bucket = "rough-pear-data".into();
    assert!(
        check("rough-pear", &subject(&j))
            .unwrap_err()
            .contains("temporary bucket")
    );
    let mut j = job();
    j.space = "home-b".into();
    j.bucket = "home-b-temp-photos-a".into();
    assert!(check("rough-pear", &subject(&j)).is_err());
}

#[test]
fn new_target_credentials_are_prechecked_again_until_super_slurper_takes_them() {
    let w = World::new();
    w.cloud.target_refusals.set(2);
    w.cloud.polls.replace(vec![("completed", 3, 3, 0, 0)]);
    w.copied();
    queue(&w.state);
    let t = w.alarm(0);
    assert_eq!(w.kept().status, "done", "{:?}", t.said);
    assert_eq!(*w.cloud.paused.borrow(), vec![1_000, 2_000]);
    let calls = w.cloud.calls.borrow();
    let at = |c: &str| calls.iter().position(|(w, _)| w == c);
    let (target, source, create) = (
        at("PUT /slurper/target/connectivity-precheck").expect("target"),
        at("PUT /slurper/source/connectivity-precheck").expect("source"),
        at("POST /slurper/jobs").expect("create"),
    );
    assert!(target < source && source < create);
}

#[test]
fn credentials_super_slurper_cannot_use_fail_the_run_saying_which() {
    // The target's, refused for half a minute, on each of the run's tries.
    let w = World::new();
    w.cloud.target_refusals.set(u32::MAX);
    queue(&w.state);
    for m in 0..3 {
        w.alarm(m);
    }
    let k = w.kept();
    assert_eq!(k.status, "failed", "{k:?}");
    let e = k.error.unwrap_or_default();
    assert!(e.contains("the target's precheck"), "{e}");
    assert!(e.contains("after 30 s, 6 tries"), "{e}");
    assert!(w.cloud.created.borrow().is_empty());
    w.all_revoked();

    // The source's: its own answer, quoted.
    let w = World::new();
    w.cloud.source_refused.set(true);
    queue(&w.state);
    for m in 0..3 {
        w.alarm(m);
    }
    let k = w.kept();
    assert_eq!(k.status, "failed", "{k:?}");
    let e = k.error.unwrap_or_default();
    assert!(
        e.contains("the source's precheck: HTTP 403: {\"error\":\"the source refused the key\"}"),
        "{e}"
    );
    assert!(w.cloud.created.borrow().is_empty());
    w.all_revoked();
}

#[test]
fn a_source_refused_with_its_bucket_apart_is_tried_with_the_bucket_in_its_host() {
    let w = World::new();
    w.cloud.source_bucket_in_host.set(true);
    w.cloud.polls.replace(vec![("completed", 3, 3, 0, 0)]);
    w.copied();
    queue(&w.state);
    let t = w.alarm(0);
    assert_eq!(w.kept().status, "done", "{:?}", t.said);
    let created = w.cloud.created.borrow();
    assert_eq!(
        created[0]["source"]["endpoint"],
        "https://photos-a.s3.eu-central-003.example.test"
    );
    assert_eq!(created[0]["source"]["bucket"], "photos-a");
}

/// Seen live (damp-jazz, December 2026): every object copied, then R2 refused the temporary
/// bucket's listing token, minted a moment before. Listed again after a pause, it is taken.
#[test]
fn a_listing_token_just_minted_is_asked_again_until_r2_takes_it() {
    let w = World::new();
    w.s3.target_refusals.set(2);
    w.cloud.polls.replace(vec![("completed", 3, 3, 0, 0)]);
    w.copied();
    queue(&w.state);
    let t = w.alarm(0);
    assert_eq!(w.kept().status, "done", "{:?}", t.said);
    assert_eq!(w.kept().complete, Some(true));
    assert_eq!(*w.cloud.paused.borrow(), vec![1_000, 2_000]);
    w.all_revoked();
}

/// The same, refused for good: the run fails saying so; compared again once R2 takes a token,
/// it lists both buckets anew and ends done, copying nothing.
#[test]
fn a_comparison_that_failed_is_compared_again_when_asked() {
    let w = World::new();
    w.s3.target_refusals.set(u32::MAX);
    w.cloud.polls.replace(vec![("completed", 3, 3, 0, 0)]);
    w.copied();
    queue(&w.state);
    // Asked of a run under way: refused.
    w.alarm(0);
    let mut min = 1;
    while !w.kept().ended() {
        assert!(min < 30, "the run did not end");
        w.alarm(min);
        min += 1;
    }
    let k = w.kept();
    assert_eq!(k.status, "failed");
    let error = k.error.clone().unwrap_or_default();
    assert!(error.contains("401"), "{error}");
    assert!(error.contains("just minted, refused for 30 s"), "{error}");
    w.all_revoked();
    let created = w.cloud.created.borrow().len();
    let buckets = w.cloud.buckets.borrow().clone();

    w.s3.target_refusals.set(0);
    let (status, body) = w.ask(COPY_COMPARE, &cli());
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["asked"], "compare");
    assert!(
        w.kept().under_way(),
        "an ended run asked to compare is stepped"
    );
    let t = w.alarm(min + 60);
    let k = w.kept();
    assert_eq!(k.status, "done", "{:?}", t.said);
    assert_eq!(k.complete, Some(true));
    assert_eq!(k.error, None);
    assert!(k.asked.is_none());
    assert!(!t.under_way);
    let r = w.report().unwrap();
    assert!(r.complete(), "{r:?}");
    assert!(
        r.notes
            .iter()
            .any(|n| n.starts_with("compared again after:")),
        "{:?}",
        r.notes
    );
    // Nothing copied again: no bucket made, no job created; every token revoked.
    assert_eq!(w.cloud.created.borrow().len(), created);
    assert_eq!(*w.cloud.buckets.borrow(), buckets);
    w.all_revoked();
    // Not stepped again.
    let calls = w.s3.hosts.borrow().len();
    w.alarm(min + 90);
    assert_eq!(w.s3.hosts.borrow().len(), calls);
}

#[test]
fn only_an_ended_run_whose_job_completed_is_compared_again() {
    // Copying: refused.
    let w = World::new();
    w.cloud.polls.replace(vec![("running", 3, 1, 0, 0)]);
    queue(&w.state);
    w.alarm(0);
    let (status, body) = w.ask(COPY_COMPARE, &cli());
    assert_eq!(status, 409, "{body}");
    // Abandoned before its job completed: refused, saying why.
    w.ask(COPY_ABANDON, &cli());
    w.alarm(1);
    assert_eq!(w.kept().status, "aborted");
    let (status, _) = w.ask(COPY_COMPARE, &cli());
    assert_eq!(status, 409);

    let w = World::new();
    w.cloud.source_refused.set(true);
    queue(&w.state);
    for m in 0..5 {
        w.alarm(m);
    }
    assert_eq!(w.kept().status, "failed");
    let (status, body) = w.ask(COPY_COMPARE, &cli());
    assert_eq!(status, 409, "{body}");
    assert!(body.to_string().contains("its job not completed"), "{body}");
}

/// A source of `n` keys, listed one key a page: `n` pages a side.
fn paged(w: &World, n: usize) {
    let mut source = w.s3.source.borrow_mut();
    source.clear();
    for i in 0..n {
        source.insert(format!("k/{i:04}"), i as u64 + 1);
    }
    w.s3.page.set(Some(1));
}

/// A comparison longer than an alarm's pages goes on at the next alarm, at once.
#[test]
fn a_long_comparison_goes_on_over_several_alarms() {
    let w = World::new();
    paged(&w, 40);
    w.cloud.polls.replace(vec![("completed", 40, 40, 0, 0)]);
    w.copied();
    queue(&w.state);
    let t = w.alarm(0);
    assert_eq!(w.kept().status, "comparing", "{:?}", t.said);
    assert_eq!(t.wake_ms, Some(NOW), "the rest at once");
    assert!(t.under_way);
    assert_eq!(w.s3.hosts.borrow().len(), driver::LIST_PAGES_MAX);
    let t = w.alarm(0);
    let k = w.kept();
    assert_eq!(k.status, "done", "{:?}", t.said);
    assert_eq!(k.complete, Some(true));
    assert_eq!(t.wake_ms, None);
    // Every page listed once: 41 a side (the last one empty-handed is not asked).
    assert_eq!(w.s3.hosts.borrow().len(), 80);
    let c = w.report().unwrap().comparison.unwrap();
    assert_eq!((c.source_objects, c.target_objects), (40, 40));
    w.all_revoked();
}

/// An alarm cut short while comparing goes on from the last page saved, not the first.
#[test]
fn a_comparison_cut_short_goes_on_from_its_last_saved_page() {
    let w = World::new();
    paged(&w, 40);
    w.cloud.polls.replace(vec![("completed", 40, 40, 0, 0)]);
    w.copied();
    queue(&w.state);
    // Lost during the 45th page: the last saved before the 41st.
    w.s3.die_at.set(Some(45));
    w.alarm_lost(0);
    assert_eq!(
        w.kept().status,
        "queued",
        "the record is written as the alarm ends"
    );
    let mut min = 1;
    while w.kept().status != "done" {
        assert!(min < 10, "{}", w.kept().status);
        w.alarm(min);
        min += 1;
    }
    assert_eq!(w.kept().complete, Some(true));
    // 45 pages before the loss, then from the 41st again: 40 more.
    assert_eq!(w.s3.hosts.borrow().len(), 45 + 40);
    let c = w.report().unwrap().comparison.unwrap();
    assert_eq!((c.source_objects, c.target_objects, c.missing), (40, 40, 0));
}

const RETRY: &str = "20261221-import-photos-a-d4e5f6";

fn owner() -> Who {
    Who::Owner(
        serde_json::from_value(json!({
            "person": "owner", "credential": "cred-a", "created_ms": NOW,
            "expires_ms": NOW + 3_600_000, "id_hash": "s1",
        }))
        .unwrap(),
    )
}

impl World {
    fn kept_of(&self, run: &str) -> Kept {
        block(get_json::<_, Kept>(&self.state, &copy_key(run)))
            .unwrap()
            .unwrap()
            .0
    }

    fn report_of(&self, run: &str) -> Report {
        block(get_json::<_, Report>(&self.state, &report_key(run)))
            .unwrap()
            .unwrap()
            .0
    }

    /// The first run, ended done with `b.txt` failed (not copied).
    fn first_run_short_of_one(&self) {
        self.cloud.polls.replace(vec![("completed", 3, 2, 0, 1)]);
        self.cloud.logs.replace(vec![json!({
            "createdAt": "", "job": "job-1", "logType": "importErrorRetryExhaustion",
            "message": "throttled", "objectKey": "b.txt"
        })]);
        let mut target = self.s3.source.borrow().clone();
        target.remove("b.txt");
        *self.s3.target.borrow_mut() = target;
        queue(&self.state);
        self.alarm(0);
        let k = self.kept();
        assert_eq!((k.status.as_str(), k.complete), ("done", Some(false)));
    }

    fn retry_asked(&self, body: Value) -> (u16, Value) {
        let body = serde_json::to_vec(&body).unwrap();
        let req = Req {
            method: "POST",
            path: COPY_RETRY,
            cookie: None,
            authorization: None,
            origin: Some(self.cfg.origin()),
            body: &body,
        };
        match block(self.console().route(&owner(), &req, &at_min(10))) {
            Some(Reply::Json { status, body, .. }) => (status, body),
            other => panic!("{other:?}"),
        }
    }
}

/// Seen live: a first run copied about a million objects with 28% failed. A retry into the same
/// bucket checks it (never creates it), copies only what is missing, and compares the whole
/// buckets.
#[test]
fn a_retry_fills_the_ended_run_s_bucket_without_creating_it() {
    let w = World::new();
    w.first_run_short_of_one();
    assert_eq!(w.cloud.buckets.borrow().as_slice(), [BUCKET]);

    // The owner's Retry into this bucket: a proposal of the run's job again, under a new run.
    let (status, body) = w.retry_asked(json!({"run": RUN}));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["retry_of"], RUN);
    let id = body["id"].as_str().unwrap().to_owned();
    let new_run = body["run"].as_str().unwrap().to_owned();
    assert_ne!(new_run, RUN);
    let p: Value = block(get_json::<_, Value>(&w.state, &at::proposal(&id)))
        .unwrap()
        .unwrap()
        .0;
    let change = &p["write"]["bundle"][0]["change"];
    assert_eq!(change["retry_of"], RUN, "{p}");
    assert_eq!(change["bucket"], BUCKET);
    assert_eq!(change["run"], new_run.as_str());

    // Approved and dispatched: the bucket checked, not created; a new job, never overwriting.
    w.copied();
    w.cloud.polls.replace(vec![("completed", 3, 1, 2, 0)]);
    w.cloud.polled.set(0);
    w.cloud.logs.replace(vec![]);
    let job: JobSpec = serde_json::from_value(change.clone()).unwrap();
    queue_job(&w.state, job);
    let creates = w
        .cloud
        .calls
        .borrow()
        .iter()
        .filter(|(c, _)| c == "POST /r2/buckets")
        .count();
    w.alarm(11);
    let calls = w.cloud.calls.borrow().clone();
    let at_call = |what: &str| calls.iter().rposition(|(c, _)| c.starts_with(what));
    assert_eq!(
        calls
            .iter()
            .filter(|(c, _)| c == "POST /r2/buckets")
            .count(),
        creates,
        "no bucket created"
    );
    assert!(at_call(&format!("GET /r2/buckets/{BUCKET}")) < at_call("POST /slurper/jobs"));
    assert_eq!(w.cloud.created.borrow().len(), 2);
    let body = w.cloud.created.borrow()[1].clone();
    assert_eq!(body["overwrite"], false);
    assert_eq!(body["target"]["bucket"], BUCKET);
    let k = w.kept_of(&new_run);
    assert_eq!(k.status, "done", "{k:?}");
    assert_eq!(k.complete, Some(true));
    assert_eq!(k.row().retry_of, Some(RUN));
    let r = w.report_of(&new_run);
    assert_eq!(r.retry_of.as_deref(), Some(RUN));
    assert_eq!(r.bucket, BUCKET);
    assert!(r.comparison.as_ref().unwrap().same(), "{r:?}");
    w.all_revoked();
    // The first run is as it was.
    assert_eq!(w.kept().status, "done");
}

/// A retry only ever fills a bucket an earlier import of this space created: the executor
/// refuses one whose run it does not keep, keeps with another bucket, or that has not ended;
/// and one whose bucket is gone fails as missing. None starts a job.
#[test]
fn a_retry_is_refused_unless_this_space_made_its_bucket_for_that_run() {
    let refused_with = |prepare: &dyn Fn(&World) -> JobSpec, code: &str, said: &str| {
        let w = World::new();
        let job = prepare(&w);
        let run = job.run.clone();
        queue_job(&w.state, job);
        let jobs = w.cloud.created.borrow().len();
        for m in 20..30 {
            w.alarm(m);
        }
        let k = w.kept_of(&run);
        assert_eq!(k.status, "failed", "{k:?}");
        let r = w.report_of(&run);
        assert_eq!(r.problems.codes(), [code], "{r:?}");
        let error = k.error.unwrap_or_default();
        assert!(error.contains(said), "{error}");
        assert_eq!(w.cloud.created.borrow().len(), jobs, "no job started");
        // Every token revoked (but the first run's, when it is still under way).
        if code != "buckets.import.retry" || !said.contains("only an ended") {
            w.all_revoked();
        }
    };
    // No such run kept here.
    refused_with(
        &|w| {
            w.cloud.buckets.borrow_mut().push(BUCKET.into());
            job().retry(RETRY, None)
        },
        "buckets.import.retry",
        "no import 20261213-import-photos-a-0a1b2c is kept in rough-pear",
    );
    // A run kept here, but into another bucket than the retry names.
    refused_with(
        &|w| {
            w.first_run_short_of_one();
            let other = "rough-pear-temp-photos-b-2026-12-13";
            w.cloud.buckets.borrow_mut().push(other.into());
            let mut j = job().retry(RETRY, None);
            j.bucket = other.into();
            j
        },
        "buckets.import.retry",
        "filled rough-pear-temp-photos-a-2026-12-13, not rough-pear-temp-photos-b-2026-12-13",
    );
    // A run not ended.
    refused_with(
        &|w| {
            w.cloud.polls.replace(vec![("running", 3, 1, 0, 0)]);
            queue(&w.state);
            w.alarm(0);
            job().retry(RETRY, None)
        },
        "buckets.import.retry",
        "only an ended run is retried",
    );
    // The bucket deleted since.
    refused_with(
        &|w| {
            w.first_run_short_of_one();
            w.cloud.buckets.borrow_mut().clear();
            job().retry(RETRY, None)
        },
        "buckets.import.missing",
        "is not there",
    );
}

#[test]
fn only_an_ended_run_is_retried_from_the_console() {
    let w = World::new();
    w.cloud.polls.replace(vec![("running", 3, 1, 0, 0)]);
    queue(&w.state);
    w.alarm(0);
    let (status, body) = w.retry_asked(json!({"run": RUN}));
    assert_eq!(status, 409, "{body}");
    assert!(
        body.to_string().contains("only an ended run is retried"),
        "{body}"
    );
    let (status, _) = w.retry_asked(json!({"run": "20261213-import-none-000000"}));
    assert_eq!(status, 404);
    // A proposer key does not reach it: `pigeon import retry` proposes the write itself.
    let body = serde_json::to_vec(&json!({"run": RUN})).unwrap();
    let req = Req {
        method: "POST",
        path: COPY_RETRY,
        cookie: None,
        authorization: None,
        origin: None,
        body: &body,
    };
    let r = block(w.console().route(&cli(), &req, &at_min(1)));
    assert!(!matches!(r, Some(Reply::Json { status: 200, .. })), "{r:?}");
}
