//! The dehydrator against a content bucket, mail and B2 in memory: a whole dehydrate
//! (inventory, verify, lock, tombstone, purge in and past its grace, restore), a blob mail
//! references never deleted, a delete refused outside `blobs/sha256/`, a read of a
//! dehydrated blob answered `410`, a run taken apart by machine with its objects ordered
//! again when an alarm is lost, and a run of before this release read as it was.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::collections::BTreeMap;

use pigeon_buckets_dehydrate::{Ending, JobSpec, Mode};
use pigeon_buckets_s3::{content_md5, parse_lock_date, rfc3339_millis, sha256_hex};
use pigeon_kit::Env;
use pigeon_spaces::Record;
use pigeon_spaces::host::HostSettings;
use pigeon_web_console::host::dehydrate::DehydrateForm;
use serde_json::{Value, json};

use super::host::Dehydrator;
use super::index::Row;
use super::index::memory::MemIndex;
use super::ports::{Local, Objects, Sent, Web};
use super::*;
use crate::import::ports::Clock;
use crate::store::memory::Memory;
use crate::store::{Store, get_json, put_json};

const NOW: i64 = 1_798_243_200_000;
const DAY: i64 = 86_400_000;
const S3: &str = "https://s3.us-west-004.backblazeb2.com/photos-copy-a/";
const API: &str = "https://api004.backblazeb2.com";
const MIB: usize = 1024 * 1024;

const RECORD: &str = r#"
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
    pigeon_spaces::parse_file(".pigeon/space.toml", RECORD).unwrap()
}

fn settings() -> HostSettings {
    HostSettings::parse(".pigeon/host.toml", SETTINGS).unwrap()
}

fn secrets() -> BTreeMap<String, String> {
    [
        ("DEHYDRATE_READ_KEY_ID", "read-id-a"),
        ("DEHYDRATE_READ_SECRET", "read-secret-a"),
        ("DEHYDRATE_LOCK_KEY_ID", "lock-id-a"),
        ("DEHYDRATE_LOCK_SECRET", "lock-secret-a"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect()
}

fn block<F: std::future::Future>(f: F) -> F::Output {
    pollster::block_on(f)
}

fn bytes(seed: u8, size: usize) -> Vec<u8> {
    (0..size)
        .map(|i| seed.wrapping_add((i % 251) as u8).wrapping_mul(7))
        .collect()
}

struct TestClock(RefCell<i64>);

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        *self.0.borrow()
    }

    fn env(&self) -> Env {
        Env::test().with_now(self.now_ms())
    }
}

/// A B2 object: its bytes, its `x-amz-meta-sha256`, and its retention.
#[derive(Clone)]
struct Copy {
    bytes: Vec<u8>,
    sha256: Option<String>,
    retain_until_ms: Option<i64>,
}

/// B2 in memory: the native API's authorization and `b2_list_buckets`, the S3 API's HEAD,
/// ranged GET and `?retention`.
struct B2 {
    objects: RefCell<BTreeMap<String, Copy>>,
    /// Every request, `METHOD url` (the query kept).
    sent: RefCell<Vec<String>>,
    ranges: RefCell<Vec<String>>,
    /// `PUT ?retention` answered `503 SlowDown` so many more times.
    slow: RefCell<u32>,
    /// Every so many ranged GETs one is answered `503 SlowDown` (0: none).
    slow_every: RefCell<u32>,
    gets: RefCell<u32>,
    default_days: u32,
}

fn reply(status: u16, headers: &[(&str, &str)], body: &str) -> Sent {
    Sent {
        status,
        headers: headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        body: body.as_bytes().to_vec(),
    }
}

fn header<'a>(h: &'a [(String, String)], name: &str) -> Option<&'a str> {
    h.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn basic(id: &str, secret: &str) -> String {
    let b = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        format!("{id}:{secret}"),
    );
    format!("Basic {b}")
}

fn authorization(lock: bool) -> Value {
    let caps: &[&str] = if lock {
        &[
            "listFiles",
            "readFiles",
            "readFileRetentions",
            "writeFileRetentions",
        ]
    } else {
        &[
            "listBuckets",
            "listFiles",
            "readFiles",
            "readBucketRetentions",
        ]
    };
    json!({
        "accountId": "0000a",
        "authorizationToken": if lock { "token-lock" } else { "token-read" },
        "apiInfo": { "storageApi": {
            "apiUrl": API,
            "s3ApiUrl": "https://s3.us-west-004.backblazeb2.com",
            "allowed": {
                "buckets": [{ "name": "photos-copy-a" }],
                "namePrefix": "from-r2/",
                "capabilities": caps,
            }
        }}
    })
}

impl B2 {
    fn new(default_days: u32) -> Self {
        B2 {
            objects: RefCell::default(),
            sent: RefCell::default(),
            ranges: RefCell::default(),
            slow: RefCell::new(0),
            slow_every: RefCell::new(0),
            gets: RefCell::new(0),
            default_days,
        }
    }

    fn put(&self, key: &str, bytes: &[u8], meta: bool) {
        self.objects.borrow_mut().insert(
            key.into(),
            Copy {
                bytes: bytes.to_vec(),
                sha256: meta.then(|| sha256_hex(bytes)),
                retain_until_ms: None,
            },
        );
    }

    fn sent(&self, what: &str) -> usize {
        self.sent
            .borrow()
            .iter()
            .filter(|s| s.starts_with(what))
            .count()
    }
}

impl Web for B2 {
    async fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Vec<u8>,
    ) -> Result<Sent, String> {
        self.sent.borrow_mut().push(format!("{method} {url}"));
        if url == pigeon_buckets_backblaze::AUTHORIZE_URL {
            let a = header(headers, "authorization").unwrap_or_default();
            if a == basic("read-id-a", "read-secret-a") {
                return Ok(reply(200, &[], &authorization(false).to_string()));
            }
            if a == basic("lock-id-a", "lock-secret-a") {
                return Ok(reply(200, &[], &authorization(true).to_string()));
            }
            return Ok(reply(401, &[], "{}"));
        }
        if url.starts_with(API) {
            assert!(header(headers, "authorization").is_some_and(|t| t.starts_with("token-")));
            let days = self.default_days;
            let b = json!({ "buckets": [{
                "bucketName": "photos-copy-a",
                "fileLockConfiguration": {
                    "isClientAuthorizedToRead": true,
                    "value": { "isFileLockEnabled": true, "defaultRetention": {
                        "mode": "governance",
                        "period": { "duration": days, "unit": "days" }
                    }}
                }
            }]});
            return Ok(reply(200, &[], &b.to_string()));
        }
        // Signed S3 requests only, never B2's token.
        assert!(header(headers, "authorization").is_some_and(|a| a.starts_with("AWS4-")));
        let (bare, q) = url.split_once('?').unwrap_or((url, ""));
        let key = bare
            .strip_prefix(S3)
            .expect("the copy's bucket")
            .replace("%2F", "/");
        let retention = q.split('&').any(|p| p == "retention" || p == "retention=");
        let mut objects = self.objects.borrow_mut();
        match (method, retention) {
            ("HEAD", false) => Ok(match objects.get(&key) {
                None => reply(404, &[], ""),
                Some(c) => {
                    let len = c.bytes.len().to_string();
                    let until = c.retain_until_ms.map(rfc3339_millis);
                    let mut h = vec![("content-length", len.as_str())];
                    if let Some(s) = &c.sha256 {
                        h.push(("x-amz-meta-sha256", s.as_str()));
                    }
                    if let Some(u) = &until {
                        h.push(("x-amz-object-lock-mode", "GOVERNANCE"));
                        h.push(("x-amz-object-lock-retain-until-date", u.as_str()));
                    }
                    reply(200, &h, "")
                }
            }),
            ("GET", false) => {
                let c = objects.get(&key).expect("a copy read is in B2");
                let range = header(headers, "range").expect("a read by ranges");
                *self.gets.borrow_mut() += 1;
                let every = *self.slow_every.borrow();
                if every > 0 && (*self.gets.borrow()).is_multiple_of(every) {
                    return Ok(reply(
                        503,
                        &[],
                        "<Error><Code>SlowDown</Code><Message>Slow down</Message></Error>",
                    ));
                }
                self.ranges.borrow_mut().push(range.to_owned());
                let (a, b) = range
                    .strip_prefix("bytes=")
                    .and_then(|r| r.split_once('-'))
                    .unwrap();
                let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
                let b = b.min(c.bytes.len() - 1);
                Ok(Sent {
                    status: 206,
                    headers: Vec::new(),
                    body: c.bytes[a..=b].to_vec(),
                })
            }
            ("GET", true) => Ok(match objects.get(&key).and_then(|c| c.retain_until_ms) {
                None => reply(
                    404,
                    &[],
                    "<Error><Code>ObjectLockConfigurationNotFoundError</Code></Error>",
                ),
                Some(u) => reply(
                    200,
                    &[],
                    &format!(
                        "<Retention><Mode>GOVERNANCE</Mode><RetainUntilDate>{}\
                         </RetainUntilDate></Retention>",
                        rfc3339_millis(u)
                    ),
                ),
            }),
            ("PUT", true) => {
                assert_eq!(
                    header(headers, "content-md5"),
                    Some(content_md5(&body).as_str())
                );
                if *self.slow.borrow() > 0 {
                    *self.slow.borrow_mut() -= 1;
                    return Ok(reply(
                        503,
                        &[("retry-after", "5")],
                        "<Error><Code>SlowDown</Code><Message>Slow down</Message></Error>",
                    ));
                }
                let text = String::from_utf8(body).unwrap();
                let date = text
                    .split_once("<RetainUntilDate>")
                    .and_then(|(_, r)| r.split_once("</RetainUntilDate>"))
                    .and_then(|(d, _)| parse_lock_date(d))
                    .expect("a date");
                let c = objects.get_mut(&key).expect("a copy locked is in B2");
                assert!(
                    c.retain_until_ms.is_none_or(|u| u <= date),
                    "never shortened"
                );
                c.retain_until_ms = Some(date);
                Ok(reply(200, &[], ""))
            }
            (m, _) => panic!("B2 is never asked {m} {url}"),
        }
    }
}

/// The space's objects, each order kept.
#[derive(Default)]
struct Ordered {
    shards: RefCell<Vec<(String, bool)>>,
    told: RefCell<u32>,
}

impl Objects for Ordered {
    async fn shard(&self, machine: &str, _: &str, now: bool) -> Result<String, String> {
        self.shards.borrow_mut().push((machine.to_owned(), now));
        Ok("armed".into())
    }

    async fn space(&self) -> Result<String, String> {
        *self.told.borrow_mut() += 1;
        Ok("woken".into())
    }
}

/// The blobs of the world: `a` a file B2 holds (17 MiB, two ranges), `s` a file mail
/// references too.
struct Blobs {
    a: Vec<u8>,
    s: Vec<u8>,
    m: Vec<u8>,
}

struct World {
    clock: TestClock,
    state: Memory,
    content: Memory,
    mail: Memory,
    index: MemIndex,
    b2: B2,
    record: Record,
    settings: HostSettings,
    secrets: BTreeMap<String, String>,
    blobs: Blobs,
    runs: RefCell<u8>,
}

fn key_of(bytes: &[u8]) -> String {
    pigeon_content::blob_key(&sha256_hex(bytes)).unwrap()
}

impl World {
    fn new(default_days: u32) -> Self {
        let blobs = Blobs {
            a: bytes(1, 17 * MIB),
            s: bytes(2, 3000),
            m: bytes(3, 500),
        };
        let w = World {
            clock: TestClock(RefCell::new(NOW)),
            state: Memory::default(),
            content: Memory::default(),
            mail: Memory::default(),
            index: MemIndex::default(),
            b2: B2::new(default_days),
            record: record(),
            settings: settings(),
            secrets: secrets(),
            blobs,
            runs: RefCell::new(0),
        };
        for (name, b) in [("a.jpg", &w.blobs.a), ("s.jpg", &w.blobs.s)] {
            let sha = sha256_hex(b);
            w.index.rows.borrow_mut().push(Row {
                sha256: sha,
                account: "r2:home-a".into(),
                bucket: "home-a-temp-photos-a".into(),
                key: format!("photos/{name}"),
                size: b.len() as u64,
            });
            block(w.content.put(&key_of(b), b.clone(), "", None)).unwrap();
            w.b2.put(&format!("from-r2/photos/{name}"), b, true);
        }
        // Mail: its own blob, and a record naming `s` as an attachment.
        let s = sha256_hex(&w.blobs.s);
        block(w.mail.put(&key_of(&w.blobs.m), w.blobs.m.clone(), "", None)).unwrap();
        let line = json!({ "id": "r-1", "attachments": [{ "sha256": s.to_uppercase() }] });
        block(w.mail.put(
            "index/records/r-1.json",
            line.to_string().into_bytes(),
            "",
            None,
        ))
        .unwrap();
        block(
            w.mail
                .put("derived/r-1/message.json", b"{}".to_vec(), "", None),
        )
        .unwrap();
        w
    }

    fn x(&self) -> Dehydrator<'_, Memory, B2, TestClock, Local<'_, MemIndex>> {
        // A fresh isolate each time: no B2 token held from before.
        let index: &Local<'_, MemIndex> = Box::leak(Box::new(Local(&self.index)));
        Dehydrator::new(
            &self.record,
            &self.settings,
            &self.state,
            &self.content,
            &self.mail,
            &self.b2,
            &self.clock,
            index,
            &self.secrets,
        )
    }

    /// Run `mode` approved and queued, as `dispatch` and `dispatch_mode` keep it.
    fn queue(&self, mode: &str, dry_run: bool, shards: Option<u32>) -> JobSpec {
        let env = self.clock.env();
        let form = DehydrateForm {
            mode: mode.into(),
            dry_run,
            shards,
            ..DehydrateForm::default()
        };
        let job = pigeon_runtime_transport::dehydrates::start_job(
            &self.record,
            &self.settings,
            &form,
            &env,
        )
        .unwrap();
        // A run id of its own (the test's randomness is the same each time).
        let mut job = job;
        *self.runs.borrow_mut() += 1;
        job.run = format!(
            "{}{:02x}",
            &job.run[..job.run.len() - 2],
            *self.runs.borrow()
        );
        let k = Kept {
            run: job.run.clone(),
            proposal: "p-1".into(),
            approval: "a-1".into(),
            key: "a-1/d/0".into(),
            subject: "d".into(),
            job: job.clone(),
            approved_by: "Person B".into(),
            approved_ms: env.now_ms,
            queued_ms: env.now_ms,
            status: "queued".into(),
            asked: None,
            mode_approved: true,
            machines: Vec::new(),
            apart: false,
            figures: Default::default(),
            kept: BTreeMap::new(),
            started_ms: None,
            ends_ms: None,
            updated_ms: None,
            wake_ms: Some(env.now_ms),
            error: None,
            notes: Vec::new(),
        };
        block(put_json(&self.state, &dehydrate_key(&job.run), &k)).unwrap();
        job
    }

    /// Alarms, the clock at each's time, until nothing is under way.
    fn run(&self) {
        for _ in 0..400 {
            let (_, next) = block(self.x().alarm());
            match next {
                None => return,
                Some(at) => {
                    let now = self.clock.now_ms();
                    *self.clock.0.borrow_mut() = at.max(now);
                }
            }
        }
        panic!("the dehydrate did not end");
    }

    fn dehydrate(&self, mode: &str) -> (Kept, Summary) {
        let job = self.queue(mode, false, None);
        self.run();
        (self.kept(&job.run), self.summary(&job.run))
    }

    fn kept(&self, run: &str) -> Kept {
        block(get_json::<_, Kept>(&self.state, &dehydrate_key(run)))
            .unwrap()
            .unwrap()
            .0
    }

    fn summary(&self, run: &str) -> Summary {
        block(get_json::<_, Summary>(&self.state, &summary_key(run)))
            .unwrap()
            .expect("a summary")
            .0
    }

    fn later(&self, ms: i64) {
        *self.clock.0.borrow_mut() += ms;
    }
}

#[test]
fn a_blob_is_dehydrated_purged_and_restored_and_mail_keeps_its_own() {
    let w = World::new(90);
    let a = sha256_hex(&w.blobs.a);
    let a_key = key_of(&w.blobs.a);
    let s_key = key_of(&w.blobs.s);

    // Inventory: both found; `s` kept for mail; nothing written anywhere.
    let (k, s) = w.dehydrate("inventory");
    assert_eq!(k.status, "done", "{:?}", k.error);
    assert!(k.notes.is_empty(), "{:?}", k.notes);
    assert_eq!(s.ending, Ending::Done);
    assert_eq!(s.counts.blobs, 2);
    assert_eq!(s.kept.get("mail"), Some(&1), "{:?}", s.kept);
    assert_eq!(w.b2.sent("PUT"), 0);
    assert!(w.index.marks.borrow().is_empty());
    // The mail references were gathered for the run and not kept past it.
    assert!(w.state.keys(MAIL).is_empty());

    // Verify: `a` read back by 16 MiB ranges, the range left out of the signature.
    let (k, s) = w.dehydrate("verify");
    assert_eq!(k.status, "done", "{:?}", s.problems);
    assert_eq!(s.counts.verified, 1, "{:?} {:?}", s.kept_list, s.failures);
    assert_eq!(s.counts.bytes_read, w.blobs.a.len() as u64);
    assert_eq!(
        *w.b2.ranges.borrow(),
        vec![
            format!("bytes=0-{}", 16 * MIB - 1),
            format!("bytes={}-{}", 16 * MIB, 17 * MIB - 1)
        ]
    );
    assert!(w.state.keys(READS).is_empty());

    // Lock: B2 slows the first PUT; it is waited out, and the lock read back.
    *w.b2.slow.borrow_mut() = 1;
    let (k, s) = w.dehydrate("lock");
    assert_eq!(k.status, "done", "{:?}", s.problems);
    assert_eq!(s.counts.locked, 1, "{:?}", s.counts);
    assert_eq!(s.counts.throttled, 1, "{:?}", s.counts);
    let until = w.b2.objects.borrow()["from-r2/photos/a.jpg"].retain_until_ms;
    assert!(until.is_some_and(|u| u >= NOW + 90 * DAY));
    // The mail's blob's copy is never locked.
    assert!(
        w.b2.objects.borrow()["from-r2/photos/s.jpg"]
            .retain_until_ms
            .is_none()
    );

    // Tombstone: `a` is answered 410 from now on, with where its bytes are; `s` is not.
    let (k, s) = w.dehydrate("tombstone");
    assert_eq!(k.status, "done", "{:?}", s.problems);
    assert_eq!(s.counts.tombstoned, 1, "{:?}", s.counts);
    let d = block(dehydrated(&w.state, &a_key))
        .unwrap()
        .expect("marked");
    assert_eq!(d.state, "open");
    assert_eq!(d.sha256, a);
    assert_eq!(
        d.location.as_ref().map(|l| l.key.as_str()),
        Some("from-r2/photos/a.jpg")
    );
    let r = gone_reply(&d, None);
    let Reply::Json { status, body, .. } = r else {
        panic!("a JSON answer")
    };
    assert_eq!(status, 410);
    assert_eq!(body["dehydrated"], true);
    assert_eq!(body["location"]["bucket"], "photos-copy-a");
    assert!(block(dehydrated(&w.state, &s_key)).unwrap().is_none());
    let under = block(dehydrated_under(&w.state, &a_key[..17])).unwrap();
    assert!(under.contains(&a_key));
    // Still in its grace: a purge deletes nothing.
    let (_, s) = w.dehydrate("purge");
    assert_eq!(s.counts.not_yet, 1, "{:?}", s.counts);
    assert!(block(w.content.has(&a_key)).unwrap());

    // Past the grace: `a` read back again and deleted; `s` and mail's own blob stay.
    w.later(8 * DAY);
    let (k, s) = w.dehydrate("purge");
    assert_eq!(k.status, "done", "{:?}", s.problems);
    assert_eq!(s.counts.purged, 1, "{:?}", s.counts);
    assert!(!block(w.content.has(&a_key)).unwrap());
    assert!(block(w.content.has(&s_key)).unwrap());
    assert!(block(w.mail.has(&key_of(&w.blobs.m))).unwrap());
    assert_eq!(w.mail.asked("delete"), 0);
    let d = block(dehydrated(&w.state, &a_key))
        .unwrap()
        .expect("marked");
    assert_eq!(d.state, "purged");

    // Restore: the copy's key goes to a hydrate, and once the bytes are back the tombstone
    // closes and the blob is served again.
    let (_, s) = w.dehydrate("restore");
    assert_eq!(s.hydrate.len(), 1, "{:?}", s.counts);
    assert_eq!(s.hydrate[0].keys, vec!["from-r2/photos/a.jpg".to_owned()]);
    let hydrate = pigeon_runtime_transport::dehydrates::restore_job(
        &w.record,
        &w.settings,
        "00000000000000000000000000000001",
        &s.hydrate[0],
        &w.clock.env(),
    )
    .unwrap();
    assert_eq!(hydrate.keys.as_deref().map(<[String]>::len), Some(1));
    block(w.content.put(&a_key, w.blobs.a.clone(), "", None)).unwrap();
    let (_, s) = w.dehydrate("restore");
    assert_eq!(s.counts.restored, 1, "{:?}", s.counts);
    assert!(block(dehydrated(&w.state, &a_key)).unwrap().is_none());
    // Nothing was ever written to B2 but retention.
    assert_eq!(w.b2.sent(&format!("DELETE {S3}")), 0);
    assert_eq!(w.b2.sent(&format!("POST {S3}")), 0);
}

/// A data bucket copied into B2 by `buckets.export` (0.23.5): with no source rule at all,
/// every blob is found at its own key, goes through every step, and is read back from there.
#[test]
fn a_read_slowed_part_way_goes_on_from_the_range_it_came_to() {
    let w = World::new(90);
    // Every second range is refused: the second of `a`'s two, after the first is read.
    *w.b2.slow_every.borrow_mut() = 2;
    let (k, s) = w.dehydrate("verify");
    assert_eq!(k.status, "done", "{:?}", s.problems);
    assert_eq!(s.counts.verified, 1, "{:?}", s.failures);
    assert_eq!(s.counts.throttled, 1, "{:?}", s.counts);
    // Each range is read once: the first is not read again after the refusal.
    assert_eq!(
        *w.b2.ranges.borrow(),
        vec![
            format!("bytes=0-{}", 16 * MIB - 1),
            format!("bytes={}-{}", 16 * MIB, 17 * MIB - 1)
        ]
    );
    assert!(w.state.keys(READS).is_empty());
}

#[test]
fn an_exported_bucket_is_dehydrated_and_restored_by_its_own_keys() {
    let mut w = World::new(90);
    let i = RECORD
        .find("[[capabilities.\"buckets.dehydrate\".options.sources]]")
        .unwrap();
    let j = RECORD
        .find("[[capabilities.\"buckets.dehydrate\".options.keys]]")
        .unwrap();
    let text = format!(
        "{}[[capabilities.\"buckets.dehydrate\".options.exported]]\n\
         account = \"backblaze:home-a\"\nbucket = \"photos-copy-a\"\nprefix = \"from-r2/\"\n\
         region = \"us-west-004\"\n\n{}",
        &RECORD[..i],
        &RECORD[j..]
    );
    w.record = pigeon_spaces::parse_file(".pigeon/space.toml", &text).unwrap();
    let a_key = key_of(&w.blobs.a);
    // Not exported yet: missing, whatever the old copies hold.
    let (k, s) = w.dehydrate("inventory");
    assert_eq!(k.status, "done", "{:?}", k.error);
    assert_eq!(s.rules[0].missing, 1, "{:?}", s.rules);
    w.b2.put(&format!("from-r2/{a_key}"), &w.blobs.a, false);
    for mode in ["verify", "lock", "tombstone"] {
        let (k, s) = w.dehydrate(mode);
        assert_eq!(k.status, "done", "{mode}: {:?}", s.problems);
    }
    w.later(8 * DAY);
    let (_, s) = w.dehydrate("purge");
    assert_eq!(s.counts.purged, 1, "{:?}", s.counts);
    assert!(!block(w.content.has(&a_key)).unwrap());
    let (_, s) = w.dehydrate("restore");
    assert_eq!(s.hydrate[0].keys, vec![format!("from-r2/{a_key}")]);
    let job = pigeon_runtime_transport::dehydrates::restore_job(
        &w.record,
        &w.settings,
        "00000000000000000000000000000001",
        &s.hydrate[0],
        &w.clock.env(),
    )
    .unwrap();
    assert!(job.revalidate);
}

/// A shorten (0.22.4): with the selection's grace lowered to a day, the open tombstones
/// become purgeable a day after they were written, and the purge goes on then; B2 is asked
/// nothing.
#[test]
fn a_shorten_lets_a_purge_go_on_after_the_lower_grace() {
    let mut w = World::new(90);
    let a_key = key_of(&w.blobs.a);
    for mode in ["verify", "lock", "tombstone"] {
        let (k, s) = w.dehydrate(mode);
        assert_eq!(k.status, "done", "{mode}: {:?}", s.problems);
    }
    w.later(DAY + 1);
    let (_, s) = w.dehydrate("purge");
    assert_eq!(s.counts.not_yet, 1, "{:?}", s.counts);

    // The owner lowers the grace to a day: the record a run takes its policy from.
    let lower = RECORD.replace(
        "[capabilities.\"buckets.dehydrate\"]\npin = \"^0.1\"\n",
        "[capabilities.\"buckets.dehydrate\"]\npin = \"^0.1\"\n\n\
         [capabilities.\"buckets.dehydrate\".options]\ngrace_days = 1\n",
    );
    assert_ne!(lower, RECORD);
    w.record = pigeon_spaces::parse_file(".pigeon/space.toml", &lower).unwrap();
    let sent = w.b2.sent(&format!("GET {S3}"))
        + w.b2.sent(&format!("HEAD {S3}"))
        + w.b2.sent(&format!("PUT {S3}"));
    let (k, s) = w.dehydrate("shorten");
    assert_eq!(k.status, "done", "{:?}", s.problems);
    assert_eq!(s.counts.shortened, 1, "{:?}", s.counts);
    assert_eq!(
        w.b2.sent(&format!("GET {S3}"))
            + w.b2.sent(&format!("HEAD {S3}"))
            + w.b2.sent(&format!("PUT {S3}")),
        sent,
        "a shorten asks B2 nothing"
    );
    let d = block(dehydrated(&w.state, &a_key))
        .unwrap()
        .expect("still marked");
    assert_eq!(d.state, "open");

    let (k, s) = w.dehydrate("purge");
    assert_eq!(k.status, "done", "{:?}", s.problems);
    assert_eq!(s.counts.purged, 1, "{:?}", s.counts);
    assert!(!block(w.content.has(&a_key)).unwrap());
}

#[test]
fn a_delete_outside_the_content_blobs_is_refused() {
    let w = World::new(90);
    let x = w.x();
    let m = key_of(&w.blobs.m);
    for key in [
        "_pigeon/console/dehydrates/x.json".to_owned(),
        format!("mail/{m}"),
        format!("{m}/x"),
        m.replace("blobs/sha256/", "blobs/sha256//"),
        format!("blobs/sha256/00/00/{}", sha256_hex(&w.blobs.m)),
        "index/records/r-1.json".to_owned(),
    ] {
        assert!(block(x.delete_blob(&key)).is_err(), "{key}");
    }
    assert_eq!(w.content.asked("delete"), 0);
    // An absent blob is done.
    block(x.delete_blob(&key_of(b"gone"))).ok().unwrap();
}

#[test]
fn a_purge_waits_for_a_bucket_that_locks_new_files_by_default_and_an_inventory_notes_it() {
    let w = World::new(30);
    let (k, _) = w.dehydrate("inventory");
    assert_eq!(k.status, "done");
    assert!(
        k.notes.iter().any(|n| n.contains("default retention")),
        "{:?}",
        k.notes
    );
    let job = w.queue("purge", false, None);
    w.run();
    let k = w.kept(&job.run);
    assert_eq!(k.status, "failed");
    assert!(
        k.error
            .as_deref()
            .unwrap_or_default()
            .contains("default retention"),
        "{:?}",
        k.error
    );
    assert!(block(w.content.has(&key_of(&w.blobs.a))).unwrap());
}

#[test]
fn a_lock_without_its_lock_key_is_refused_and_a_queued_mode_waits_for_its_write() {
    let mut w = World::new(90);
    w.secrets.remove("DEHYDRATE_LOCK_SECRET");
    let job = w.queue("lock", false, None);
    w.run();
    let k = w.kept(&job.run);
    assert_eq!(k.status, "failed");
    assert!(k.error.unwrap().contains("DEHYDRATE_LOCK_SECRET"));
    assert_eq!(w.b2.sent("PUT"), 0);

    // A run whose mode's write is not approved stays queued, then fails.
    let job = w.queue("verify", false, None);
    block(crate::store::update(
        &w.state,
        &dehydrate_key(&job.run),
        |k: &mut Kept| {
            k.mode_approved = false;
            Ok(true)
        },
    ))
    .unwrap();
    block(w.x().alarm());
    assert_eq!(w.kept(&job.run).status, "queued");
    w.later(16 * 60_000);
    w.run();
    let k = w.kept(&job.run);
    assert_eq!(k.status, "failed");
    assert!(k.error.unwrap().contains("not approved"));
}

#[test]
fn machines_apart_are_ordered_again_when_an_alarm_is_lost() {
    let w = World::new(90);
    let objects = Ordered::default();
    let job = w.queue("verify", false, Some(2));
    let index = Local(&w.index);
    let x = || {
        Dehydrator::new(
            &w.record,
            &w.settings,
            &w.state,
            &w.content,
            &w.mail,
            &w.b2,
            &w.clock,
            &index,
            &w.secrets,
        )
        .with_objects(&objects)
    };
    block(x().alarm());
    let k = w.kept(&job.run);
    assert!(k.apart);
    assert_eq!(k.machines.len(), 2);
    for m in &k.machines {
        assert!(m.starts_with(&job.run));
        assert_eq!(shard_object("home-a", m), format!("home-a/dehydrate/{m}"));
    }
    assert_eq!(objects.shards.borrow().len(), 2);
    assert!(objects.shards.borrow().iter().all(|(_, now)| *now));
    // A machine's alarm lost: the watch orders it again, not at once.
    block(x().watch());
    assert_eq!(objects.shards.borrow().len(), 4);
    assert!(!objects.shards.borrow()[3].1);
    // Each machine's object steps it to its end, and tells the space's.
    for m in &k.machines {
        for _ in 0..200 {
            let (_, next) = block(x().shard(&job.run, m));
            match next {
                None => break,
                Some(at) => {
                    let now = w.clock.now_ms();
                    *w.clock.0.borrow_mut() = at.max(now);
                }
            }
        }
    }
    assert_eq!(*objects.told.borrow(), 2);
    block(x().watch());
    let k = w.kept(&job.run);
    assert_eq!(k.status, "done");
    let s = w.summary(&job.run);
    assert_eq!(s.shards.len(), 2);
    assert_eq!(s.counts.verified, 1, "{:?}", s.counts);
    // Each machine gathered the mail references for itself (one listing per prefix), and none
    // are kept past the run.
    assert_eq!(w.mail.asked("list"), 2 * super::host::MAIL_PREFIXES.len());
    assert!(w.state.keys(MAIL).is_empty());
}

#[test]
fn a_run_kept_before_this_release_reads_and_a_space_with_none_is_left_alone() {
    let w = World::new(90);
    let job = w.queue("inventory", false, None);
    let mut v: Value = serde_json::to_value(w.kept(&job.run)).unwrap();
    for f in ["mode_approved", "notes", "kept", "machines", "apart"] {
        v.as_object_mut().unwrap().remove(f);
    }
    let k: Kept = serde_json::from_value(v).unwrap();
    assert!(k.approved());
    // No run: the alarm writes nothing and asks B2 nothing.
    let w = World::new(90);
    let before = w.state.keys("").len();
    let (said, next) = block(w.x().alarm());
    assert!(said.is_empty() && next.is_none());
    assert_eq!(w.state.keys("").len(), before);
    assert!(w.b2.sent.borrow().is_empty());
    assert_eq!(job.mode, Mode::Inventory);
}

/// The world with a selection that asks for a lighter copy and a year's lock, and `a`'s copy
/// made: its record and its bytes, their SHA-256 known to the bucket or (`parts`) not.
fn lighter(parts: bool) -> (World, String) {
    use pigeon_content_renditions::{
        Blob, Outcome, RecipeRef, Record as Made, Verified, record_key, rendition_key,
    };
    let mut w = World::new(365);
    let asks = RECORD.replace(
        "[capabilities.\"buckets.dehydrate\"]\npin = \"^0.1\"\n",
        "[capabilities.\"buckets.dehydrate\"]\npin = \"^0.1\"\n\n\
         [capabilities.\"buckets.dehydrate\".options]\nrequire_rendition = true\n\
         min_lock_days = 365\n",
    );
    assert_ne!(asks, RECORD);
    w.record = pigeon_spaces::parse_file(".pigeon/space.toml", &asks).unwrap();
    let source = sha256_hex(&w.blobs.a);
    // Over one range, so a copy read back is read in two.
    let copy = bytes(9, 17 * MIB);
    let recipe = RecipeRef {
        name: "video-h264-1080".into(),
        version: 2,
        digest: pigeon_kit::change::Digest::of("media.recipe", &json!({"crf": 21})).to_string(),
    };
    let blob = |b: &[u8], mime: &str| Blob {
        sha256: sha256_hex(b),
        size: b.len() as u64,
        mime: mime.into(),
    };
    let made = Made::new(
        blob(&w.blobs.a, "video/quicktime"),
        recipe.clone(),
        format!("sha256:{}", "1".repeat(64)),
        Outcome::Rendered {
            output: blob(&copy, "video/mp4"),
            verified: Verified {
                decoded: true,
                duration_delta_ms: Some(0),
                similarity: Some(980),
            },
        },
        "run-1",
    )
    .unwrap();
    let at = rendition_key(&sha256_hex(&copy)).unwrap();
    let text = made.text().unwrap().into_bytes();
    let link = record_key(&source, &recipe).unwrap();
    block(w.content.put(&link, text, "", None)).unwrap();
    block(w.content.put(&at, copy, "", None)).unwrap();
    if !parts {
        w.content.summed.borrow_mut().insert(at.clone());
    }
    let row = made.row();
    w.index
        .renditions
        .borrow_mut()
        .push((source, row.recipe, row.version));
    // Mail names `s` no more: only the rule keeps it now.
    block(w.mail.delete("index/records/r-1.json")).unwrap();
    (w, at)
}

#[test]
fn only_an_original_with_a_lighter_copy_leaves_the_bucket() {
    for parts in [false, true] {
        let (w, at) = lighter(parts);
        for mode in ["inventory", "verify", "lock", "tombstone"] {
            let (k, s) = w.dehydrate(mode);
            assert_eq!(k.status, "done", "{mode}: {:?}", s.problems);
            assert_eq!(s.kept.get("no_rendition"), Some(&1), "{mode}: {:?}", s.kept);
            assert_eq!(s.counts.failed, 0, "{mode}: {:?}", s.failures);
        }
        w.later(8 * DAY);
        let (_, s) = w.dehydrate("purge");
        assert_eq!(s.counts.purged, 1, "{:?} {:?}", s.counts, s.kept_list);
        assert!(!block(w.content.has(&key_of(&w.blobs.a))).unwrap());
        assert!(block(w.content.has(&key_of(&w.blobs.s))).unwrap());
        assert!(block(w.content.has(&at)).unwrap());
        // Its bytes are read back only where the bucket knows no SHA-256 of them.
        assert_eq!(w.content.asked("get") > 5, parts);
        assert!(w.state.keys(READS).is_empty());
    }
}

#[test]
fn a_lighter_copy_gone_or_changed_keeps_the_original() {
    let other = bytes(8, 17 * MIB);
    for (parts, instead) in [
        (false, None),
        (false, Some(&other)),
        (true, Some(&other)),
        (false, Some(&vec![1, 2, 3])),
    ] {
        let (w, at) = lighter(parts);
        for mode in ["verify", "lock", "tombstone"] {
            w.dehydrate(mode);
        }
        assert!(
            block(dehydrated(&w.state, &key_of(&w.blobs.a)))
                .unwrap()
                .is_some()
        );
        match instead {
            Some(b) => block(w.content.put(&at, b.clone(), "", None)).unwrap(),
            None => block(w.content.delete(&at)).unwrap(),
        }
        w.later(8 * DAY);
        let (k, s) = w.dehydrate("purge");
        assert_eq!(k.status, "done", "{:?}", s.problems);
        assert_eq!((s.counts.purged, s.counts.restored), (0, 1));
        assert!(block(w.content.has(&key_of(&w.blobs.a))).unwrap());
        // Served again.
        assert!(
            block(dehydrated(&w.state, &key_of(&w.blobs.a)))
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn shards_of_named_blobs_keep_their_own_mail_references() {
    let w = World::new(90);
    let mut job = w.queue("inventory", false, Some(2));
    let mut only = vec![sha256_hex(&w.blobs.a), sha256_hex(&w.blobs.s)];
    only.sort();
    job.only = Some(only);
    let mut k = w.kept(&job.run);
    k.job = job.clone();
    block(put_json(&w.state, &dehydrate_key(&job.run), &k)).unwrap();
    w.run();
    let (k, s) = (w.kept(&job.run), w.summary(&job.run));
    assert_eq!(k.status, "done", "{:?}", k.error);
    assert_eq!(s.counts.blobs, 2);
    assert_eq!(s.kept.get("mail"), Some(&1), "{:?}", s.kept);
    // The mail references were gathered by each shard, and none are kept past the run.
    assert!(s.shards.iter().all(|e| e.ending == Ending::Done));
    assert_eq!(w.mail.asked("list"), 2 * super::host::MAIL_PREFIXES.len());
    assert!(w.state.keys(MAIL).is_empty());
}
