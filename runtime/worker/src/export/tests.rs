//! The exporter against an R2 source and a B2 destination in memory: a single put, a multipart
//! copy across a lost isolate, writes without the `if-none-match` B2 refuses (`501`), a key
//! already in B2 of another size, a dry run, and a run refused for want of its key.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::collections::BTreeMap;

use pigeon_buckets::Keys;
use pigeon_buckets_export::{Ending, JobSpec, Report};
use pigeon_buckets_s3::sha256_hex;
use pigeon_kit::Env;
use pigeon_kit::machine::Machine as _;
use pigeon_spaces::Record;
use pigeon_spaces::host::HostSettings;
use pigeon_web_console::host::exports::ExportForm;
use serde_json::{Value, json};

use super::host::Exporter;
use super::ports::{Got, Sent, Source, Web};
use super::*;
use crate::import::ports::Clock;
use crate::store::memory::Memory;

const MIB: usize = 1024 * 1024;
const NOW: i64 = 1_798_243_200_000;
const S3: &str = "https://s3.us-west-004.backblazeb2.com/photos-copy-a/";
const API: &str = "https://api004.backblazeb2.com";

pub(crate) const RECORD: &str = r#"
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
"#;

pub(crate) const SETTINGS: &str = r#"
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

fn block<F: std::future::Future>(f: F) -> F::Output {
    pollster::block_on(f)
}

/// The bytes of a source object: the same for the same key and size.
fn bytes(key: &str, size: usize) -> Vec<u8> {
    let seed = key
        .bytes()
        .fold(7u8, |a, b| a.wrapping_mul(31).wrapping_add(b));
    (0..size)
        .map(|i| seed.wrapping_add((i % 251) as u8).wrapping_mul(3))
        .collect()
}

/// A read of the source: its key, and its range (offset, length) when not whole.
type Read = (String, Option<(u64, u64)>);
/// A multipart upload under way: its key, and each part's length by number.
type Upload = (String, BTreeMap<u32, usize>);

struct TestClock(RefCell<i64>);

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        *self.0.borrow()
    }

    fn env(&self) -> Env {
        Env::test().with_now(self.now_ms())
    }
}

/// The space's data bucket in memory: key, bytes and ETag, in key order.
#[derive(Default)]
struct Bucket {
    objects: RefCell<BTreeMap<String, (Vec<u8>, String)>>,
    gets: RefCell<Vec<Read>>,
    /// The Worker no longer binds it.
    unbound: RefCell<bool>,
}

impl Bucket {
    fn with(objects: &[(&str, usize)]) -> Bucket {
        let b = Bucket::default();
        for (k, n) in objects {
            b.objects
                .borrow_mut()
                .insert((*k).into(), (bytes(k, *n), format!("e-{k}")));
        }
        b
    }
}

impl Source for Bucket {
    fn has(&self, bucket: &str) -> bool {
        bucket == "home-a-data" && !*self.unbound.borrow()
    }

    async fn list(
        &self,
        bucket: &str,
        prefix: &str,
        start_after: Option<&str>,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<(Vec<pigeon_buckets_export::Entry>, Option<String>), String> {
        assert!(self.has(bucket));
        let o = self.objects.borrow();
        let all: Vec<_> = o
            .iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .filter(|(k, _)| start_after.is_none_or(|a| k.as_str() > a))
            .collect();
        let from: usize = cursor.map_or(0, |c| c.parse().unwrap());
        let page: Vec<_> = all
            .iter()
            .skip(from)
            .take(limit as usize)
            .map(|(k, (b, e))| pigeon_buckets_export::Entry {
                key: (*k).clone(),
                size: b.len() as u64,
                etag: Some(e.clone()),
            })
            .collect();
        let to = from + page.len();
        Ok((page, (to < all.len()).then(|| to.to_string())))
    }

    async fn get(
        &self,
        _bucket: &str,
        key: &str,
        etag: Option<&str>,
        range: Option<(u64, u64)>,
    ) -> Result<Got, String> {
        self.gets.borrow_mut().push((key.into(), range));
        let o = self.objects.borrow();
        let Some((b, e)) = o.get(key) else {
            return Ok(Got::Gone);
        };
        if etag.is_some_and(|x| x != e) {
            return Ok(Got::Changed {
                size: b.len() as u64,
            });
        }
        Ok(Got::Bytes(match range {
            Some((at, n)) => b[at as usize..(at + n) as usize].to_vec(),
            None => b.clone(),
        }))
    }
}

/// A stored B2 object: its size and the SHA-256 kept as metadata.
#[derive(Clone, Debug)]
struct Stored {
    size: usize,
    sha256: Option<String>,
}

/// B2 in memory: its native API's authorization and `b2_list_buckets`, and its S3 API.
struct B2<'c> {
    clock: &'c TestClock,
    dest: RefCell<BTreeMap<String, Stored>>,
    uploads: RefCell<BTreeMap<String, Upload>>,
    /// Keys another writer puts first, at this size, when the run writes them.
    sneaks: RefCell<BTreeMap<String, usize>>,
    /// Milliseconds the clock moves on each part sent: a slow part ends the alarm's slice.
    part_ms: i64,
    /// Every request, `METHOD url` (the query left out).
    sent: RefCell<Vec<String>>,
    /// Every header sent, for no token or key to be kept anywhere.
    headers: RefCell<Vec<(String, String)>>,
    made: RefCell<u32>,
    /// Keys whose HEAD B2 refuses, `403` with its error headers, so many times.
    head_refusals: RefCell<BTreeMap<String, u32>>,
    /// Single PUTs B2 answers `503 SlowDown` (with `Retry-After: 20`), so many more times.
    slow_puts: RefCell<u32>,
}

impl<'c> B2<'c> {
    fn new(clock: &'c TestClock) -> Self {
        B2 {
            clock,
            dest: RefCell::default(),
            uploads: RefCell::default(),
            sneaks: RefCell::default(),
            part_ms: 0,
            sent: RefCell::default(),
            headers: RefCell::default(),
            made: RefCell::new(0),
            head_refusals: RefCell::default(),
            slow_puts: RefCell::new(0),
        }
    }

    fn sent(&self, what: &str) -> usize {
        self.sent
            .borrow()
            .iter()
            .filter(|s| s.starts_with(what))
            .count()
    }

    /// Whether any request wrote to B2's S3 API.
    fn wrote(&self) -> bool {
        self.sent.borrow().iter().any(|s| {
            (s.starts_with("PUT ") || s.starts_with("POST ") || s.starts_with("DELETE "))
                && s.contains(S3)
        })
    }

    fn put_with(&self, key: &str, size: usize, inm: bool, sha: Option<String>) -> Sent {
        if let Some(size) = self.sneaks.borrow_mut().remove(key) {
            self.dest
                .borrow_mut()
                .insert(key.into(), Stored { size, sha256: None });
        }
        if inm {
            // As B2's S3 API answers it.
            return reply(501, &[], NOT_IMPLEMENTED);
        }
        self.dest
            .borrow_mut()
            .insert(key.into(), Stored { size, sha256: sha });
        reply(200, &[("etag", "\"put\"")], "")
    }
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

fn query(url: &str) -> BTreeMap<String, String> {
    url.split_once('?')
        .map(|(_, q)| q)
        .unwrap_or_default()
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (k.to_owned(), v.replace("%2F", "/"))
        })
        .collect()
}

impl Web for B2<'_> {
    async fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Vec<u8>,
    ) -> Result<Sent, String> {
        let bare = url.split('?').next().unwrap();
        self.sent.borrow_mut().push(format!("{method} {bare}"));
        self.headers.borrow_mut().extend(headers.iter().cloned());
        if url == pigeon_buckets_backblaze::AUTHORIZE_URL {
            let basic = base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                "key-id-a:secret-a",
            );
            if header(headers, "authorization") != Some(&format!("Basic {basic}")) {
                return Ok(reply(401, &[], "{}"));
            }
            return Ok(reply(200, &[], &authorization().to_string()));
        }
        if url.starts_with(API) {
            assert_eq!(header(headers, "authorization"), Some("token-a"));
            return Ok(reply(200, &[], &buckets().to_string()));
        }
        let key = bare
            .strip_prefix(S3)
            .map(|k| k.replace("%2F", "/"))
            .unwrap_or_default();
        let q = query(url);
        match method {
            "GET" if bare == S3.trim_end_matches('/') => {
                let prefix = q.get("prefix").cloned().unwrap_or_default();
                let mut xml = String::from("<ListBucketResult>");
                for (k, s) in self.dest.borrow().iter() {
                    if k.starts_with(&prefix) {
                        xml.push_str(&format!(
                            "<Contents><Key>{k}</Key><Size>{}</Size><ETag>\"x\"</ETag></Contents>",
                            s.size
                        ));
                    }
                }
                xml.push_str("<IsTruncated>false</IsTruncated></ListBucketResult>");
                Ok(reply(200, &[], &xml))
            }
            "HEAD"
                if self
                    .head_refusals
                    .borrow_mut()
                    .get_mut(&key)
                    .is_some_and(|n| {
                        let refused = *n > 0;
                        *n = n.saturating_sub(1);
                        refused
                    }) =>
            {
                Ok(reply(
                    403,
                    &[
                        ("x-amz-error-code", "AccessDenied"),
                        ("x-amz-error-message", "Example refusal\nof a HEAD"),
                    ],
                    "",
                ))
            }
            "HEAD" => Ok(match self.dest.borrow().get(&key) {
                None => reply(404, &[], ""),
                Some(s) => {
                    let len = s.size.to_string();
                    let mut h = vec![("content-length", len.as_str())];
                    if let Some(sha) = &s.sha256 {
                        h.push(("x-amz-meta-sha256", sha.as_str()));
                    }
                    reply(200, &h, "")
                }
            }),
            "PUT" if q.contains_key("uploadId") => {
                *self.clock.0.borrow_mut() += self.part_ms;
                let n: u32 = q["partNumber"].parse().unwrap();
                let mut ups = self.uploads.borrow_mut();
                let up = ups.get_mut(&q["uploadId"]).expect("an upload");
                up.1.insert(n, body.len());
                Ok(reply(200, &[("etag", &format!("\"p{n}\""))], ""))
            }
            "PUT" if *self.slow_puts.borrow() > 0 => {
                *self.slow_puts.borrow_mut() -= 1;
                Ok(reply(
                    503,
                    &[("retry-after", "20")],
                    "<Error><Code>SlowDown</Code><Message>Your account has made too many \
                     requests; try again later.</Message></Error>",
                ))
            }
            "PUT" => {
                let sha = header(headers, "x-amz-meta-sha256").map(str::to_owned);
                assert_eq!(sha.as_deref(), Some(sha256_hex(&body).as_str()));
                let inm = header(headers, "if-none-match") == Some("*");
                Ok(self.put_with(&key, body.len(), inm, sha))
            }
            "POST" if q.contains_key("uploads") => {
                if header(headers, "if-none-match").is_some() {
                    return Ok(reply(501, &[], NOT_IMPLEMENTED));
                }
                *self.made.borrow_mut() += 1;
                let id = format!("up-{}", self.made.borrow());
                self.uploads
                    .borrow_mut()
                    .insert(id.clone(), (key.clone(), BTreeMap::new()));
                Ok(reply(
                    200,
                    &[],
                    &format!(
                        "<InitiateMultipartUploadResult><UploadId>{id}</UploadId>\
                         </InitiateMultipartUploadResult>"
                    ),
                ))
            }
            "POST" => {
                let (k, parts) = self
                    .uploads
                    .borrow_mut()
                    .remove(&q["uploadId"])
                    .expect("an upload");
                assert_eq!(k, key);
                let size = parts.values().sum();
                self.dest
                    .borrow_mut()
                    .insert(key, Stored { size, sha256: None });
                Ok(reply(
                    200,
                    &[],
                    "<CompleteMultipartUploadResult><ETag>\"m-2\"</ETag>\
                     </CompleteMultipartUploadResult>",
                ))
            }
            "DELETE" => {
                self.uploads.borrow_mut().remove(&q["uploadId"]);
                Ok(reply(204, &[], ""))
            }
            m => panic!("no {m} {url}"),
        }
    }
}

fn authorization() -> Value {
    json!({
        "accountId": "0000a",
        "authorizationToken": "token-a",
        "apiInfo": { "storageApi": {
            "apiUrl": API,
            "s3ApiUrl": "https://s3.us-west-004.backblazeb2.com",
            "allowed": {
                "buckets": [{ "name": "photos-copy-a" }],
                "namePrefix": "from-r2/",
                "capabilities": ["listBuckets", "listFiles", "readFiles", "writeFiles"],
            }
        }}
    })
}

fn buckets() -> Value {
    json!({ "buckets": [{
        "bucketName": "photos-copy-a",
        "fileLockConfiguration": {
            "isClientAuthorizedToRead": true,
            "value": { "isFileLockEnabled": false, "defaultRetention": null }
        }
    }]})
}

fn keys() -> Option<Keys> {
    Some(Keys {
        access_key_id: "key-id-a".into(),
        secret_access_key: "secret-a".into(),
    })
}

/// Run `run` of `form`, approved and kept queued, as `dispatch` keeps it.
fn queue(state: &Memory, form: &ExportForm, run: &str) -> JobSpec {
    let env = Env::test().with_now(NOW);
    let mut job =
        pigeon_runtime_transport::exports::start_job(&record(), &settings(), form, &env).unwrap();
    job.run = run.into();
    let k = Kept {
        run: run.into(),
        proposal: "p-1".into(),
        approval: "a-1".into(),
        key: "a-1/d/0".into(),
        subject: "d".into(),
        job: job.clone(),
        approved_by: "Person B".into(),
        approved_ms: NOW,
        queued_ms: NOW,
        status: "queued".into(),
        asked: None,
        machines: Vec::new(),
        apart: false,
        figures: Default::default(),
        started_ms: None,
        ends_ms: None,
        updated_ms: None,
        wake_ms: Some(NOW),
        error: None,
        complete: None,
    };
    block(put_json(state, &export_key(run), &k)).unwrap();
    job
}

struct World<'c> {
    clock: &'c TestClock,
    state: Memory,
    source: Bucket,
    b2: B2<'c>,
    record: Record,
    settings: HostSettings,
}

impl<'c> World<'c> {
    fn new(clock: &'c TestClock, objects: &[(&str, usize)]) -> Self {
        World {
            clock,
            state: Memory::default(),
            source: Bucket::with(objects),
            b2: B2::new(clock),
            record: record(),
            settings: settings(),
        }
    }

    /// One alarm, in an isolate of its own (no token held from before).
    fn alarm_with(&self, keys: Option<Keys>, missing: &str) -> Option<i64> {
        let x = Exporter::new(
            &self.record,
            &self.settings,
            &self.state,
            &self.b2,
            &self.source,
            self.clock,
            keys,
            missing.into(),
        );
        block(x.alarm()).1
    }

    /// Alarms, the clock at each's time, until nothing is under way.
    fn run(&self) {
        self.run_with(keys());
    }

    fn run_with(&self, keys: Option<Keys>) {
        for _ in 0..50 {
            match self.alarm_with(keys.clone(), "") {
                None => return,
                Some(at) => {
                    let now = self.clock.now_ms();
                    *self.clock.0.borrow_mut() = at.max(now);
                }
            }
        }
        panic!("the export did not end");
    }

    fn kept(&self, run: &str) -> Kept {
        block(get_json::<_, Kept>(&self.state, &export_key(run)))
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

    fn report(&self, machine: &str) -> Report {
        block(get_json::<_, Report>(&self.state, &report_key(machine)))
            .unwrap()
            .expect("a report")
            .0
    }

    /// Nothing kept holds the key's secret or B2's token.
    fn keeps_no_secret(&self) {
        for (k, (b, _, _)) in self.state.objects.borrow().iter() {
            let text = String::from_utf8_lossy(b);
            assert!(!text.contains("token-a"), "{k} keeps the token");
            assert!(!text.contains("secret-a"), "{k} keeps the secret");
        }
    }
}

fn clock() -> TestClock {
    TestClock(RefCell::new(NOW))
}

#[test]
fn a_small_object_is_put_once_with_its_sha256_and_verified() {
    let c = clock();
    let w = World::new(&c, &[("a.txt", 10), ("b/c.jpg", 300)]);
    queue(&w.state, &ExportForm::default(), "run-a");
    w.run();
    let k = w.kept("run-a");
    assert_eq!(k.status, "done", "{k:?}");
    assert_eq!(k.complete, Some(true));
    assert_eq!((k.figures.listed, k.figures.copied), (2, 2));
    assert_eq!(k.figures.bytes_copied, 310);
    let dest = w.b2.dest.borrow();
    assert_eq!(dest["from-r2/a.txt"].size, 10);
    assert_eq!(
        dest["from-r2/a.txt"].sha256.as_deref(),
        Some(sha256_hex(&bytes("a.txt", 10)).as_str())
    );
    assert_eq!(w.b2.sent(&format!("PUT {S3}")), 2, "one put each");
    // Each read held to the ETag listed, whole.
    assert!(w.source.gets.borrow().iter().all(|(_, r)| r.is_none()));
    let r = w.report("run-a");
    assert_eq!(r.ending, Ending::Done);
    assert_eq!(w.summary("run-a").counts.copied, 2);
    w.keeps_no_secret();
    // A second run finds them the same and writes nothing.
    queue(&w.state, &ExportForm::default(), "run-b");
    let puts = w.b2.sent("PUT ");
    w.run();
    let k = w.kept("run-b");
    assert_eq!(
        (k.status.as_str(), k.figures.same, k.figures.copied),
        ("done", 2, 0)
    );
    assert_eq!(w.b2.sent("PUT "), puts);
}

#[test]
fn a_multipart_copy_goes_on_from_its_snapshot_in_a_new_isolate() {
    let c = clock();
    let size = 16 * MIB + 1000;
    let mut w = World::new(&c, &[("big.bin", size)]);
    // The first part takes longer than a slice: the alarm saves and ends after it.
    w.b2.part_ms = host::SLICE_MS + 1;
    queue(&w.state, &ExportForm::default(), "run-a");
    let next = w.alarm_with(keys(), "");
    assert!(next.is_some());
    assert_eq!(w.kept("run-a").status, "running");
    assert_eq!(w.b2.sent(&format!("PUT {S3}big")), 0);
    let parts = |w: &World<'_>| {
        w.b2.sent
            .borrow()
            .iter()
            .filter(|s| s.starts_with(&format!("PUT {S3}from-r2/big.bin")))
            .count()
    };
    assert_eq!(parts(&w), 1, "one part sent before the slice ended");
    let held: host::Held = block(get_json(&w.state, &state_key("run-a")))
        .unwrap()
        .unwrap()
        .0;
    assert!(!held.ended);
    w.b2.part_ms = 0;
    // A new isolate: the token is gone, the machine read back from its snapshot.
    w.run();
    let k = w.kept("run-a");
    assert_eq!(k.status, "done", "{k:?}");
    assert_eq!(parts(&w), 2, "the first part is not sent again");
    assert_eq!(w.b2.dest.borrow()["from-r2/big.bin"].size, size);
    let r = w.report("run-a");
    assert_eq!(r.counts.parts, 2);
    assert_eq!(r.multipart.len(), 1);
    assert_eq!(r.multipart[0].sha256, sha256_hex(&bytes("big.bin", size)));
    // Each part read by its range, held to the ETag.
    let ranges: Vec<_> = w
        .source
        .gets
        .borrow()
        .iter()
        .filter_map(|(_, r)| *r)
        .collect();
    assert_eq!(ranges, [(0, 16 * MIB as u64), (16 * MIB as u64, 1000)]);
    w.keeps_no_secret();
}

#[test]
fn writes_go_without_if_none_match_which_b2_refuses() {
    // B2 answers `if-none-match: *` with 501, so the HEAD just before each write is the
    // guard: an object another writer puts between that HEAD and the write is written over
    // (B2 keeps its earlier version), and the copy verifies.
    let c = clock();
    let w = World::new(&c, &[("a.txt", 10), ("big.bin", 16 * MIB + 1000)]);
    w.b2.sneaks.borrow_mut().insert("from-r2/a.txt".into(), 7);
    queue(&w.state, &ExportForm::default(), "run-a");
    w.run();
    let k = w.kept("run-a");
    let r = w.report("run-a");
    assert_eq!((r.counts.copied, r.counts.failed), (2, 0), "{r:?}");
    assert_eq!((r.counts.raced, r.counts.conflict), (0, 0), "{r:?}");
    assert_eq!(w.b2.dest.borrow()["from-r2/a.txt"].size, 10);
    assert_eq!(k.complete, Some(true));
}

#[test]
fn a_key_already_in_b2_of_another_size_is_a_conflict_left_alone() {
    let c = clock();
    let w = World::new(&c, &[("a.txt", 10), ("b.txt", 20)]);
    w.b2.dest.borrow_mut().insert(
        "from-r2/a.txt".into(),
        Stored {
            size: 99,
            sha256: None,
        },
    );
    queue(&w.state, &ExportForm::default(), "run-a");
    w.run();
    let r = w.report("run-a");
    assert_eq!((r.counts.conflict, r.counts.copied), (1, 1), "{r:?}");
    assert_eq!((r.conflicts[0].size, r.conflicts[0].dest_size), (10, 99));
    assert_eq!(w.b2.dest.borrow()["from-r2/a.txt"].size, 99);
    assert_eq!(w.b2.sent(&format!("PUT {S3}from-r2/a.txt")), 0);
    let s = w.summary("run-a");
    let d = detail(&s);
    assert_eq!(d.conflicts[0].0, "a.txt");
}

#[test]
fn a_dry_run_writes_nothing() {
    let c = clock();
    let w = World::new(&c, &[("a.txt", 10), ("big.bin", 16 * MIB + 1000)]);
    let form = ExportForm {
        dry_run: true,
        ..ExportForm::default()
    };
    queue(&w.state, &form, "run-a");
    w.run();
    let k = w.kept("run-a");
    assert_eq!(k.status, "done", "{k:?}");
    assert_eq!(k.figures.would_copy, 2);
    assert_eq!(k.figures.would_copy_bytes, 10 + 16 * MIB as u64 + 1000);
    assert!(!w.b2.wrote(), "{:?}", w.b2.sent.borrow());
    assert!(w.b2.dest.borrow().is_empty());
    assert!(w.source.gets.borrow().is_empty(), "nothing read");
    assert_eq!(
        w.b2.sent("GET https://api.backblazeb2.com"),
        1,
        "the key checked"
    );
}

#[test]
fn a_run_without_its_key_fails_having_asked_nothing() {
    let c = clock();
    let w = World::new(&c, &[("a.txt", 10)]);
    queue(&w.state, &ExportForm::default(), "run-a");
    assert_eq!(
        w.alarm_with(None, "${EXPORT_KEY_ID}, ${EXPORT_SECRET}"),
        None
    );
    let k = w.kept("run-a");
    assert_eq!(k.status, "failed");
    let e = k.error.unwrap();
    assert!(e.contains("${EXPORT_KEY_ID}"), "{e}");
    assert!(w.b2.sent.borrow().is_empty());
    assert!(k.machines.is_empty());
    // A run whose source the Worker no longer binds fails as well.
    *w.source.unbound.borrow_mut() = true;
    queue(&w.state, &ExportForm::default(), "run-b");
    assert_eq!(w.alarm_with(keys(), ""), None);
    let e = w.kept("run-b").error.unwrap();
    assert!(e.contains("does not bind home-a-data"), "{e}");
}

#[test]
fn a_head_batch_b2_keeps_refusing_fails_its_keys_and_the_run_goes_on() {
    let c = clock();
    let w = World::new(&c, &[("a.txt", 10), ("b.txt", 20)]);
    // Every try of the batch (both keys at once) is refused for `a.txt`.
    w.b2.head_refusals
        .borrow_mut()
        .insert("from-r2/a.txt".into(), pigeon_buckets_export::ATTEMPTS);
    queue(&w.state, &ExportForm::default(), "run-a");
    w.run();
    let k = w.kept("run-a");
    assert_eq!(k.status, "done", "{k:?}");
    assert_eq!(k.complete, Some(false));
    let r = w.report("run-a");
    assert_eq!((r.counts.failed, r.counts.copied), (2, 0), "{r:?}");
    let reason = &r.failures[0].reason;
    assert!(
        reason.contains("HEAD from-r2/a.txt: HTTP 403 AccessDenied: Example refusalof a HEAD"),
        "{reason}"
    );
    assert!(!w.b2.wrote());
    // The next run copies them.
    queue(&w.state, &ExportForm::default(), "run-b");
    w.run();
    let k = w.kept("run-b");
    assert_eq!(
        (k.status.as_str(), k.complete),
        ("done", Some(true)),
        "{k:?}"
    );
    assert_eq!(k.figures.copied, 2);
}

/// 0.21.10: B2 answering puts `503 SlowDown` (with `Retry-After`) five times: each is waited
/// out by an alarm, at least its `Retry-After`, never a failed try; every object is copied and
/// the throttles are counted in the report and the run's figures.
#[test]
fn puts_b2_throttles_are_waited_out_by_alarms_not_failed() {
    let c = clock();
    let w = World::new(&c, &[("a.txt", 10), ("b/c.jpg", 300)]);
    *w.b2.slow_puts.borrow_mut() = 5;
    queue(&w.state, &ExportForm::default(), "run-a");
    let mut waits = Vec::new();
    for _ in 0..50 {
        match w.alarm_with(keys(), "") {
            None => break,
            Some(at) => {
                let now = c.now_ms();
                if at > now + 1_000 {
                    waits.push(at - now);
                }
                *c.0.borrow_mut() = at.max(now);
            }
        }
    }
    let k = w.kept("run-a");
    assert_eq!(k.status, "done", "{k:?}");
    assert_eq!(k.complete, Some(true));
    assert_eq!((k.figures.copied, k.figures.failed), (2, 0));
    assert_eq!(k.figures.throttled, 5);
    assert_eq!(waits.len(), 5, "{waits:?}");
    assert!(
        waits.iter().all(|w| (20_000..=120_000).contains(w)),
        "{waits:?}"
    );
    let r = w.report("run-a");
    assert_eq!(r.counts.throttled, 5);
    assert!(r.counts.throttle_ms >= 100_000, "{r:?}");
    assert_eq!(w.summary("run-a").counts.throttled, 5);
}

#[test]
fn a_wrong_key_fails_the_run_with_b2_s_refusal() {
    let c = clock();
    let w = World::new(&c, &[("a.txt", 10)]);
    queue(&w.state, &ExportForm::default(), "run-a");
    let wrong = Keys {
        access_key_id: "key-id-a".into(),
        secret_access_key: "not-it".into(),
    };
    w.run_with(Some(wrong));
    let k = w.kept("run-a");
    assert_eq!(k.status, "failed", "{k:?}");
    assert!(!w.b2.wrote());
}

#[test]
fn a_stop_asked_ends_the_run_stopped_and_its_continuation_goes_on_after() {
    let c = clock();
    let w = World::new(&c, &[("a.txt", 10), ("b.txt", 20)]);
    queue(&w.state, &ExportForm::default(), "run-a");
    block(update(&w.state, &export_key("run-a"), |k: &mut Kept| {
        k.asked = Some(Asked {
            want: "stop".into(),
            by: "Person B".into(),
            at_ms: NOW,
        });
        Ok(true)
    }))
    .unwrap();
    w.run();
    let k = w.kept("run-a");
    assert_eq!(k.status, "stopped", "{k:?}");
    assert!(k.asked.is_none());
    let s = w.summary("run-a");
    let env = Env::test().with_now(NOW);
    let job = continuation(&k, &s, Some(30), &env).unwrap();
    assert_ne!(job.run, "run-a");
    assert_eq!(job.max_minutes, 30);
    assert_eq!(job.resume.as_ref().unwrap().run, "run-a");
}

#[test]
fn a_sharded_run_keeps_each_shard_and_their_summary() {
    let c = clock();
    let names: Vec<String> = (0..12).map(|i| format!("k{i:02}.txt")).collect();
    let objects: Vec<(&str, usize)> = names.iter().map(|n| (n.as_str(), 5)).collect();
    let w = World::new(&c, &objects);
    let form = ExportForm {
        shards: Some(3),
        ..ExportForm::default()
    };
    queue(&w.state, &form, "run-a");
    w.run();
    let k = w.kept("run-a");
    assert_eq!(k.status, "done", "{k:?}");
    assert_eq!(k.machines, ["run-a-s0", "run-a-s1", "run-a-s2"]);
    let s = w.summary("run-a");
    assert_eq!(s.shards.len(), 3);
    assert_eq!(s.counts.copied, 12, "{s:?}");
    assert!(s.complete);
    assert_eq!(w.b2.dest.borrow().len(), 12);
}

const NOT_IMPLEMENTED: &str = "<Error><Code>NotImplemented</Code><Message>A header you provided \
                               implies functionality that is not implemented</Message></Error>";

/// One `Importer` object in memory: the machines it was ordered to step (machine, run,
/// ended) and its alarm.
#[derive(Default, Debug)]
struct Object {
    rows: Vec<(String, String, bool)>,
    alarm: Option<i64>,
}

/// The space's `Importer` objects in memory (0.21.7): each machine's by its name, and the
/// space's own alarm; every order given, `(object, machine, now)`.
struct Objects<'c> {
    clock: &'c TestClock,
    objects: RefCell<BTreeMap<String, Object>>,
    space_alarm: RefCell<Option<i64>>,
    orders: RefCell<Vec<(String, String, bool)>>,
    told_space: RefCell<u32>,
}

impl<'c> Objects<'c> {
    fn new(clock: &'c TestClock) -> Self {
        Objects {
            clock,
            objects: RefCell::default(),
            space_alarm: RefCell::new(Some(NOW)),
            orders: RefCell::default(),
            told_space: RefCell::new(0),
        }
    }
}

impl super::ports::Objects for Objects<'_> {
    async fn shard(&self, machine: &str, parent: &str, now: bool) -> Result<String, String> {
        let name = shard_object("home-a", machine);
        self.orders
            .borrow_mut()
            .push((name.clone(), machine.into(), now));
        let mut objects = self.objects.borrow_mut();
        let o = objects.entry(name).or_default();
        match o.rows.iter_mut().find(|r| r.0 == machine) {
            Some(r) => r.2 = false,
            None => o.rows.push((machine.into(), parent.into(), false)),
        }
        let at = self.clock.now_ms();
        // As the runtime's `/export-shard`: at once, else only when none is set.
        if now {
            o.alarm = Some(o.alarm.map_or(at, |t| t.min(at)));
        } else if o.alarm.is_none() {
            o.alarm = Some(at);
        }
        Ok("ordered".into())
    }

    async fn space(&self) -> Result<String, String> {
        *self.told_space.borrow_mut() += 1;
        let at = self.clock.now_ms();
        let mut a = self.space_alarm.borrow_mut();
        *a = Some(a.map_or(at, |t| t.min(at)));
        Ok("woken".into())
    }
}

impl<'c> World<'c> {
    /// The space's object's alarm, with its other objects.
    fn space_alarm(&self, objects: &Objects<'_>) -> Option<i64> {
        let x = Exporter::new(
            &self.record,
            &self.settings,
            &self.state,
            &self.b2,
            &self.source,
            self.clock,
            keys(),
            String::new(),
        )
        .with_objects(objects);
        block(x.alarm()).1
    }

    /// The executor's watch on the space's object (its `/export` order).
    fn watch(&self, objects: &Objects<'_>) -> Vec<String> {
        let x = Exporter::new(
            &self.record,
            &self.settings,
            &self.state,
            &self.b2,
            &self.source,
            self.clock,
            keys(),
            String::new(),
        )
        .with_objects(objects);
        block(x.watch())
    }

    /// Object `name`'s alarm, in an isolate of its own: each machine it steps, for a slice.
    fn object_alarm(&self, objects: &Objects<'_>, name: &str) {
        let rows: Vec<(String, String, bool)> = objects.objects.borrow()[name].rows.clone();
        let mut next: Option<i64> = None;
        for (machine, parent, ended) in rows {
            if ended {
                continue;
            }
            let x = Exporter::new(
                &self.record,
                &self.settings,
                &self.state,
                &self.b2,
                &self.source,
                self.clock,
                keys(),
                String::new(),
            )
            .with_objects(objects);
            let (_, at) = block(x.shard(&parent, &machine));
            match at {
                Some(at) => next = Some(next.map_or(at, |n| n.min(at))),
                None => {
                    let mut o = objects.objects.borrow_mut();
                    let r = o.get_mut(name).unwrap();
                    r.rows.iter_mut().find(|r| r.0 == machine).unwrap().2 = true;
                }
            }
        }
        objects.objects.borrow_mut().get_mut(name).unwrap().alarm = next;
    }

    /// Every object's alarm in time order, the clock at each's time, until none is set: how
    /// many alarms each object had.
    fn run_apart(&self, objects: &Objects<'_>) -> BTreeMap<String, u32> {
        let mut alarms = BTreeMap::new();
        for _ in 0..500 {
            let space = *objects.space_alarm.borrow();
            let soonest = objects
                .objects
                .borrow()
                .iter()
                .filter_map(|(n, o)| o.alarm.map(|t| (t, n.clone())))
                .min();
            let (at, name) = match (space, soonest) {
                (None, None) => return alarms,
                (Some(s), Some((t, n))) if t < s => (t, n),
                (Some(s), _) => (s, "space".to_owned()),
                (None, Some((t, n))) => (t, n),
            };
            let now = self.clock.now_ms();
            *self.clock.0.borrow_mut() = at.max(now);
            *alarms.entry(name.clone()).or_insert(0) += 1;
            if name == "space" {
                *objects.space_alarm.borrow_mut() = None;
                let next = self.space_alarm(objects);
                let mut a = objects.space_alarm.borrow_mut();
                *a = match (*a, next) {
                    (Some(x), Some(y)) => Some(x.min(y)),
                    (x, y) => x.or(y),
                };
            } else {
                self.object_alarm(objects, &name);
            }
        }
        panic!("the export did not end");
    }

    fn held(&self, machine: &str) -> host::Held {
        block(get_json(&self.state, &state_key(machine)))
            .unwrap()
            .unwrap()
            .0
    }
}

fn many(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("k{i:03}.txt")).collect()
}

#[test]
fn each_shard_steps_in_an_object_of_its_own() {
    let c = clock();
    let names = many(12);
    let objects: Vec<(&str, usize)> = names.iter().map(|n| (n.as_str(), 5)).collect();
    let w = World::new(&c, &objects);
    let o = Objects::new(&c);
    let form = ExportForm {
        shards: Some(3),
        ..ExportForm::default()
    };
    queue(&w.state, &form, "run-a");
    // The space's object takes the run apart and orders each machine's object at once.
    let next = w.space_alarm(&o);
    assert_eq!(
        next,
        Some(NOW + host::WATCH_MS),
        "it looks again at the watch's pace"
    );
    let k = w.kept("run-a");
    assert!(k.apart, "{k:?}");
    assert_eq!(k.status, "running");
    assert_eq!(k.machines, ["run-a-s0", "run-a-s1", "run-a-s2"]);
    let orders = o.orders.borrow().clone();
    assert_eq!(
        orders,
        [
            (
                "home-a/export/run-a-s0".to_owned(),
                "run-a-s0".to_owned(),
                true
            ),
            (
                "home-a/export/run-a-s1".to_owned(),
                "run-a-s1".to_owned(),
                true
            ),
            (
                "home-a/export/run-a-s2".to_owned(),
                "run-a-s2".to_owned(),
                true
            ),
        ]
    );
    // Never the hydrate's shard object (`<space>/<shard run>`).
    assert!(orders.iter().all(|(n, m, _)| n != &format!("home-a/{m}")));
    assert_eq!(o.objects.borrow().len(), 3, "three objects");
    assert!(
        w.b2.sent.borrow().is_empty(),
        "the space's object stepped nothing"
    );
    // One object's alarm steps its machine alone.
    w.object_alarm(&o, "home-a/export/run-a-s1");
    assert!(w.held("run-a-s1").ended, "s1 copied its keys in one slice");
    assert!(!w.held("run-a-s0").ended && !w.held("run-a-s2").ended);
    let copied = |m: &str| {
        pigeon_buckets_export::Export::load(w.held(m).machine)
            .unwrap()
            .counts
            .copied
    };
    assert_eq!((copied("run-a-s0"), copied("run-a-s2")), (0, 0));
    assert_eq!(
        *o.told_space.borrow(),
        1,
        "the space's object told s1 ended"
    );
    let r1 = w.report("run-a-s1");
    assert!(r1.counts.copied > 0, "{r1:?}");
    // The rest, each object by its own alarm; the space's sums them.
    let alarms = w.run_apart(&o);
    for m in ["run-a-s0", "run-a-s2"] {
        assert!(alarms[&format!("home-a/export/{m}")] >= 1, "{alarms:?}");
    }
    let k = w.kept("run-a");
    assert_eq!(k.status, "done", "{k:?}");
    assert_eq!(k.figures.copied, 12);
    assert_eq!(k.complete, Some(true));
    let s = w.summary("run-a");
    assert_eq!(s.shards.len(), 3);
    assert_eq!(s.counts.copied, 12, "{s:?}");
    assert_eq!(w.b2.dest.borrow().len(), 12);
    // Each object authorized the key in its own memory.
    assert!(w.b2.sent("GET https://api.backblazeb2.com") >= 3);
    w.keeps_no_secret();
    // Nothing is set any more.
    assert!(o.objects.borrow().values().all(|x| x.alarm.is_none()));
}

#[test]
fn a_stop_reaches_every_shard_s_object() {
    let c = clock();
    let names = many(8);
    let objects: Vec<(&str, usize)> = names.iter().map(|n| (n.as_str(), 5)).collect();
    let w = World::new(&c, &objects);
    let o = Objects::new(&c);
    let form = ExportForm {
        shards: Some(2),
        ..ExportForm::default()
    };
    queue(&w.state, &form, "run-a");
    w.space_alarm(&o);
    // Both objects' alarms are pushed out (a machine asleep), then a stop is asked.
    for x in o.objects.borrow_mut().values_mut() {
        x.alarm = Some(NOW + 3_600_000);
    }
    block(update(&w.state, &export_key("run-a"), |k: &mut Kept| {
        k.asked = Some(Asked {
            want: "stop".into(),
            by: "Person B".into(),
            at_ms: NOW,
        });
        Ok(true)
    }))
    .unwrap();
    o.orders.borrow_mut().clear();
    // The console's stop orders `/export`: the watch orders every machine's object at once.
    let said = w.watch(&o);
    assert_eq!(said.len(), 1, "{said:?}");
    let orders = o.orders.borrow().clone();
    assert_eq!(orders.len(), 2, "{orders:?}");
    assert!(orders.iter().all(|(_, _, now)| *now), "{orders:?}");
    assert!(
        o.objects.borrow().values().all(|x| x.alarm == Some(NOW)),
        "each object's alarm set for now"
    );
    w.run_apart(&o);
    let k = w.kept("run-a");
    assert_eq!(k.status, "stopped", "{k:?}");
    assert!(k.asked.is_none());
    for m in ["run-a-s0", "run-a-s1"] {
        assert_eq!(w.report(m).ending, Ending::Stopped, "{m}");
    }
    let s = w.summary("run-a");
    let env = Env::test().with_now(NOW);
    let job = continuation(&k, &s, None, &env).unwrap();
    assert_eq!(job.resumes.as_ref().unwrap().len(), 2);
}

#[test]
fn a_shard_object_s_lost_alarm_is_set_again_by_the_watch() {
    let c = clock();
    let names = many(8);
    let objects: Vec<(&str, usize)> = names.iter().map(|n| (n.as_str(), 5)).collect();
    let w = World::new(&c, &objects);
    let o = Objects::new(&c);
    let form = ExportForm {
        shards: Some(2),
        ..ExportForm::default()
    };
    queue(&w.state, &form, "run-a");
    w.space_alarm(&o);
    *o.space_alarm.borrow_mut() = None;
    // s1's object loses its alarm (an isolate lost on each try); s0's ends.
    o.objects
        .borrow_mut()
        .get_mut("home-a/export/run-a-s1")
        .unwrap()
        .alarm = None;
    w.object_alarm(&o, "home-a/export/run-a-s0");
    assert!(w.held("run-a-s0").ended);
    assert!(!w.held("run-a-s1").ended);
    assert_eq!(w.kept("run-a").status, "running");
    // The executor's watch, minutes later: s1's object is woken (no alarm was set), and
    // only it: s0's machine ended.
    *c.0.borrow_mut() += 5 * 60_000;
    o.orders.borrow_mut().clear();
    w.watch(&o);
    let orders = o.orders.borrow().clone();
    assert_eq!(
        orders,
        [(
            "home-a/export/run-a-s1".to_owned(),
            "run-a-s1".to_owned(),
            false
        )]
    );
    assert_eq!(
        o.objects.borrow()["home-a/export/run-a-s1"].alarm,
        Some(c.now_ms())
    );
    w.run_apart(&o);
    let k = w.kept("run-a");
    assert_eq!(k.status, "done", "{k:?}");
    assert_eq!(k.figures.copied, 8);
}

#[test]
fn a_run_taken_before_0_21_7_finishes_in_the_space_s_object() {
    let c = clock();
    let size = 16 * MIB + 1000;
    let mut w = World::new(&c, &[("a.txt", 10), ("big.bin", size)]);
    let form = ExportForm {
        shards: Some(2),
        ..ExportForm::default()
    };
    queue(&w.state, &form, "run-a");
    // Taken and stepped by 0.21.6 (no other objects), its slice spent on a slow part.
    w.b2.part_ms = host::SLICE_MS + 1;
    assert!(w.alarm_with(keys(), "").is_some());
    let k = w.kept("run-a");
    assert_eq!(k.status, "running");
    assert!(!k.apart, "taken the old way");
    w.b2.part_ms = 0;
    // 0.21.7 deploys: the space's object goes on stepping it, ordering no other object.
    let o = Objects::new(&c);
    w.run_apart(&o);
    assert!(o.orders.borrow().is_empty(), "{:?}", o.orders.borrow());
    assert!(o.objects.borrow().is_empty());
    assert!(w.watch(&o).is_empty(), "the watch leaves it alone");
    let k = w.kept("run-a");
    assert_eq!(k.status, "done", "{k:?}");
    assert_eq!(k.figures.copied, 2);
    assert_eq!(w.b2.dest.borrow()["from-r2/big.bin"].size, size);
    // A machine's object never steps it either.
    let x = Exporter::new(
        &w.record,
        &w.settings,
        &w.state,
        &w.b2,
        &w.source,
        w.clock,
        keys(),
        String::new(),
    )
    .with_objects(&o);
    let (line, next) = block(x.shard("run-a", "run-a-s0"));
    assert_eq!(next, None, "{line}");
}

#[test]
fn a_slice_stays_under_the_subrequests() {
    let c = clock();
    let names = many(600);
    let objects: Vec<(&str, usize)> = names.iter().map(|n| (n.as_str(), 3)).collect();
    let w = World::new(&c, &objects);
    let o = Objects::new(&c);
    queue(&w.state, &ExportForm::default(), "run-a");
    w.space_alarm(&o);
    let x = Exporter::new(
        &w.record,
        &w.settings,
        &w.state,
        &w.b2,
        &w.source,
        w.clock,
        keys(),
        String::new(),
    )
    .with_objects(&o);
    let (line, next) = block(x.shard("run-a", "run-a"));
    assert!(next.is_some(), "{line}");
    assert!(x.subrequests() <= host::SUBREQUESTS_MAX, "{line}");
    assert!(x.subrequests() > host::SUBREQUESTS_MAX / 2, "{line}");
    let m = pigeon_buckets_export::Export::load(w.held("run-a").machine).unwrap();
    assert!(
        m.counts.copied > 0 && m.counts.copied < 600,
        "{:?}",
        m.counts
    );
    w.run_apart(&o);
    let k = w.kept("run-a");
    assert_eq!(k.status, "done", "{k:?}");
    assert_eq!(k.figures.copied, 600);
}
