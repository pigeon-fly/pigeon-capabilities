//! The `Importer` on fakes: SQLite, the content bucket (the data bucket since B10) and the
//! source's S3 API in memory. Every `buckets.hydrate` transcript replays through the host; a run cut into slices of one
//! batch (its staged object lost between them) ends as one run in one slice does; a stopped run
//! is continued after its last key; a second run over the same source leaves every object
//! unchanged; and the source's secret is never stored.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use pigeon_buckets::{Keys, Object};
use pigeon_buckets_hydrate::{Budget, JobSpec};
use pigeon_content::{Head, Known, blob_key};
use pigeon_content_manifest::{Checkpoint, ManifestLine, Resume as Continue, Timings};
use pigeon_kit::fixtures::{Transcript, contains};
use pigeon_kit::{Env, Problems};
use serde_json::{Value, json};

use super::ports::{Clock, Content, Db, Fetch, Imported, NoImported, Objects, RunRow};
use super::*;
use crate::console::writes::RunBudget;
use crate::store::memory::Memory;
use crate::store::{Store, put_json};

const SPACE: &str = "home-a";
const CONTENT_BUCKET: &str = "example-backup-bucket";
const NOW: i64 = 1_796_378_400_000;
const KEY_ID: &str = "AKEXAMPLEKEYID000001";
const SECRET: &str = "example-secret-access-key-never-stored";
const A: &str = "a948904f2f0f479b8f8197694b30184b0d2ed1c1cd2a1ec0fb85d299a192a447";
const B: &str = "2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae";

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    pollster::block_on(f)
}

// The fakes.

/// Reads and part uploads of large objects under way at once, across the content bucket and
/// the source: each yields once while it is under way, so two awaited together overlap.
#[derive(Default)]
struct Flight {
    now: Cell<usize>,
    peak: Cell<usize>,
}

impl Flight {
    async fn through(&self) {
        self.now.set(self.now.get() + 1);
        self.peak.set(self.peak.get().max(self.now.get()));
        YieldOnce(false).await;
        self.now.set(self.now.get() - 1);
    }
}

/// Pending once, then ready: lets a `join` poll its other future in between.
struct YieldOnce(bool);

impl std::future::Future for YieldOnce {
    type Output = ();

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        if self.0 {
            return std::task::Poll::Ready(());
        }
        self.0 = true;
        cx.waker().wake_by_ref();
        std::task::Poll::Pending
    }
}

#[derive(Default)]
struct MemDb {
    rows: RefCell<BTreeMap<String, RunRow>>,
    stops: RefCell<BTreeSet<String>>,
    snaps: RefCell<BTreeMap<String, String>>,
    index: RefCell<BTreeMap<(String, String, String), Known>>,
    /// When the last alarm began and ended.
    alarms: Cell<(Option<i64>, Option<i64>)>,
    /// What large objects' stages and puts have done so far, and their parts (plan.md V6).
    partials: RefCell<BTreeMap<(String, String), String>>,
    parts: RefCell<BTreeMap<(String, String), BTreeMap<u16, String>>>,
    shard_object: Cell<bool>,
}

impl Db for MemDb {
    fn row(&self, run: &str) -> Result<Option<RunRow>, String> {
        Ok(self.rows.borrow().get(run).cloned())
    }

    fn rows(&self) -> Result<Vec<RunRow>, String> {
        Ok(self.rows.borrow().values().cloned().collect())
    }

    fn put_row(&self, row: &RunRow) -> Result<(), String> {
        self.rows.borrow_mut().insert(row.run.clone(), row.clone());
        Ok(())
    }

    fn snapshot(&self, run: &str) -> Result<Option<String>, String> {
        Ok(self.snaps.borrow().get(run).cloned())
    }

    fn put_snapshot(&self, run: &str, snapshot: &str) -> Result<(), String> {
        self.snaps
            .borrow_mut()
            .insert(run.to_owned(), snapshot.to_owned());
        Ok(())
    }

    fn ask_stop(&self, run: &str) -> Result<(), String> {
        self.stops.borrow_mut().insert(run.to_owned());
        Ok(())
    }

    fn stop_asked(&self, run: &str) -> Result<bool, String> {
        Ok(self.stops.borrow().contains(run))
    }

    fn lookup(
        &self,
        account: &str,
        bucket: &str,
        keys: &[String],
    ) -> Result<BTreeMap<String, Known>, String> {
        assert!(keys.len() <= LOOKUP_BATCH);
        let index = self.index.borrow();
        Ok(keys
            .iter()
            .filter_map(|k| {
                index
                    .get(&(account.into(), bucket.into(), k.clone()))
                    .map(|v| (k.clone(), v.clone()))
            })
            .collect())
    }

    fn index(&self, account: &str, bucket: &str, key: &str, known: &Known) -> Result<(), String> {
        self.index
            .borrow_mut()
            .insert((account.into(), bucket.into(), key.into()), known.clone());
        Ok(())
    }

    fn alarm_began(&self, now_ms: i64) -> Result<Option<i64>, String> {
        let (began, ended) = self.alarms.get();
        self.alarms.set((Some(now_ms), None));
        Ok(began.filter(|b| ended.is_none_or(|e| e < *b)))
    }

    fn alarm_ended(&self, now_ms: i64) -> Result<(), String> {
        let (began, _) = self.alarms.get();
        self.alarms.set((began, Some(now_ms)));
        Ok(())
    }

    fn partial(&self, run: &str, slot: &str) -> Result<Option<String>, String> {
        Ok(self
            .partials
            .borrow()
            .get(&(run.into(), slot.into()))
            .cloned())
    }

    fn put_partial(&self, run: &str, slot: &str, state: Option<&str>) -> Result<(), String> {
        let at = (run.to_owned(), slot.to_owned());
        match state {
            Some(s) => {
                self.partials.borrow_mut().insert(at, s.to_owned());
            }
            None => {
                self.partials.borrow_mut().remove(&at);
                self.parts.borrow_mut().remove(&at);
            }
        }
        Ok(())
    }

    fn partials(&self, run: &str) -> Result<Vec<String>, String> {
        Ok(self
            .partials
            .borrow()
            .keys()
            .filter(|(r, _)| r == run)
            .map(|(_, s)| s.clone())
            .collect())
    }

    fn put_part(&self, run: &str, slot: &str, number: u16, etag: &str) -> Result<(), String> {
        self.parts
            .borrow_mut()
            .entry((run.into(), slot.into()))
            .or_default()
            .insert(number, etag.into());
        Ok(())
    }

    fn parts(&self, run: &str, slot: &str) -> Result<Vec<(u16, String)>, String> {
        Ok(self
            .parts
            .borrow()
            .get(&(run.into(), slot.into()))
            .map(|p| p.iter().map(|(n, e)| (*n, e.clone())).collect())
            .unwrap_or_default())
    }

    fn is_shard_object(&self) -> Result<bool, String> {
        Ok(self.shard_object.get())
    }

    fn mark_shard_object(&self) -> Result<(), String> {
        self.shard_object.set(true);
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Obj {
    bytes: Vec<u8>,
    sha256: Option<String>,
    blake3: Option<String>,
    content_type: String,
}

type Upload = (
    String,
    (Option<String>, Option<String>),
    String,
    BTreeMap<u16, Vec<u8>>,
);

#[derive(Default)]
struct MemContent {
    objects: RefCell<BTreeMap<String, Obj>>,
    uploads: RefCell<BTreeMap<String, Upload>>,
    serial: Cell<u32>,
    /// Each multipart upload completed: its key and its parts' sizes, in order.
    completed: RefCell<Vec<(String, Vec<usize>)>>,
    /// A part number whose upload under [`STAGE`] fails.
    fail_stage_part: Cell<Option<u16>>,
    /// Keys under this prefix are not put: the bucket refuses them.
    fail_put: RefCell<Option<String>>,
    flight: std::rc::Rc<Flight>,
    /// When set, each `head` takes this long to answer: the bucket's round trip.
    latency: RefCell<Option<Latency>>,
}

impl MemContent {
    fn keys(&self, prefix: &str) -> Vec<String> {
        self.objects
            .borrow()
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect()
    }

    fn json(&self, key: &str) -> Value {
        let o = self.objects.borrow();
        let obj = o.get(key).unwrap_or_else(|| panic!("{key} is not there"));
        serde_json::from_slice(&obj.bytes).unwrap()
    }
}

impl Content for MemContent {
    async fn head(&self, key: &str) -> Result<Option<Head>, String> {
        // Answered as the bucket stood when asked, however long the answer takes to come.
        let head = self.objects.borrow().get(key).map(|o| Head {
            size: o.bytes.len() as u64,
            sha256: o.sha256.clone(),
            blake3: o.blake3.clone(),
        });
        let latency = self.latency.borrow().clone();
        if let Some(l) = latency {
            l.wait().await;
        }
        Ok(head)
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.objects.borrow().get(key).map(|o| o.bytes.clone()))
    }

    async fn read(&self, key: &str, offset: u64, length: u64) -> Result<Vec<u8>, String> {
        self.flight.through().await;
        let o = self.objects.borrow();
        let b = &o.get(key).ok_or("missing object")?.bytes;
        let from = (offset as usize).min(b.len());
        let to = (offset + length).min(b.len() as u64) as usize;
        Ok(b[from..to].to_vec())
    }

    async fn create(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        sha256: Option<&str>,
        blake3: Option<&str>,
    ) -> Result<bool, String> {
        if self.objects.borrow().contains_key(key) {
            return Ok(false);
        }
        if let Some(sha) = sha256
            && sha256_hex(&bytes) != sha
        {
            return Err("the bytes are not the SHA-256 given".into());
        }
        self.objects.borrow_mut().insert(
            key.into(),
            Obj {
                bytes,
                sha256: sha256.map(str::to_owned),
                blake3: blake3.map(str::to_owned),
                content_type: content_type.into(),
            },
        );
        Ok(true)
    }

    async fn put(&self, key: &str, bytes: Vec<u8>, content_type: &str) -> Result<(), String> {
        if self
            .fail_put
            .borrow()
            .as_deref()
            .is_some_and(|p| key.starts_with(p))
        {
            return Err("the bucket refused the put".into());
        }
        self.objects.borrow_mut().insert(
            key.into(),
            Obj {
                bytes,
                sha256: None,
                blake3: None,
                content_type: content_type.into(),
            },
        );
        Ok(())
    }

    async fn delete(&self, key: &str) -> Result<(), String> {
        self.objects.borrow_mut().remove(key);
        Ok(())
    }

    async fn start_multipart(
        &self,
        key: &str,
        content_type: &str,
        sha256: Option<&str>,
        blake3: Option<&str>,
    ) -> Result<String, String> {
        self.serial.set(self.serial.get() + 1);
        let id = format!("upload-{}", self.serial.get());
        self.uploads.borrow_mut().insert(
            id.clone(),
            (
                key.into(),
                (sha256.map(str::to_owned), blake3.map(str::to_owned)),
                content_type.into(),
                BTreeMap::new(),
            ),
        );
        Ok(id)
    }

    async fn upload_part(
        &self,
        key: &str,
        upload: &str,
        number: u16,
        bytes: Vec<u8>,
    ) -> Result<String, String> {
        self.flight.through().await;
        if key.starts_with(STAGE) && self.fail_stage_part.get() == Some(number) {
            return Err("the part did not go up".into());
        }
        let mut ups = self.uploads.borrow_mut();
        let u = ups.get_mut(upload).ok_or("no such upload")?;
        assert_eq!(u.0, key);
        u.3.insert(number, bytes);
        Ok(format!("etag-{number}"))
    }

    async fn complete_multipart(
        &self,
        key: &str,
        upload: &str,
        parts: Vec<(u16, String)>,
    ) -> Result<(), String> {
        let (k, (sha, b3), ct, got) = self
            .uploads
            .borrow_mut()
            .remove(upload)
            .ok_or("no such upload")?;
        assert_eq!(k, key);
        assert_eq!(parts.len(), got.len());
        let numbers: Vec<u16> = parts.iter().map(|p| p.0).collect();
        assert_eq!(numbers, (1..=got.len() as u16).collect::<Vec<_>>());
        self.completed
            .borrow_mut()
            .push((key.into(), got.values().map(Vec::len).collect()));
        let bytes: Vec<u8> = got.into_values().flatten().collect();
        self.objects.borrow_mut().insert(
            key.into(),
            Obj {
                bytes,
                sha256: sha,
                blake3: b3,
                content_type: ct,
            },
        );
        Ok(())
    }

    async fn abort_multipart(&self, _key: &str, upload: &str) -> Result<(), String> {
        self.uploads.borrow_mut().remove(upload);
        Ok(())
    }
}

/// A listing page, scripted: the token it answers, its objects, and the next token.
type Page = (Option<String>, Vec<Object>, Option<String>);

/// An S3-compatible source over HTTP, in memory: path-style `ListObjectsV2` and ranged `GET`.
#[derive(Default)]
struct FakeS3 {
    /// Key to bytes and ETag.
    objects: RefCell<BTreeMap<String, (Vec<u8>, String)>>,
    /// Pages a transcript lists, in place of the objects' own listing.
    pages: RefCell<Vec<Page>>,
    /// Keys a page of the objects' own listing holds at most.
    page_keys: Cell<usize>,
    sent: RefCell<Vec<pigeon_buckets_s3::Request>>,
    /// The key id every request is signed with; [`KEY_ID`] when empty.
    signer: RefCell<String>,
    gets: Cell<usize>,
    /// A range from this offset answers `500`.
    fail_from: Cell<Option<usize>>,
    flight: std::rc::Rc<Flight>,
    /// Each request takes this long on the test clock, overlapping those in flight with it.
    latency: RefCell<Option<Latency>>,
    /// A range from this offset answers `503 SlowDown` this many more times.
    slow_down: RefCell<BTreeMap<usize, u32>>,
    /// And with this `Retry-After`.
    retry_after: RefCell<Option<String>>,
    /// A range from this offset answers `500 InternalError` this many more times.
    flaky: RefCell<BTreeMap<usize, u32>>,
    /// The test clock, which a pause moves on, and each pause taken.
    clock: Rc<Cell<i64>>,
    pauses: RefCell<Vec<u64>>,
}

/// Simulated time for requests in flight together: a request is due its latency after it
/// starts, and the clock moves to the earliest one due only once every request in flight has
/// started; so requests sent together overlap, and requests sent in turn add up.
#[derive(Clone)]
struct Latency {
    clock: Rc<Cell<i64>>,
    ms: i64,
    due: Rc<RefCell<Vec<i64>>>,
}

impl Latency {
    async fn wait(&self) {
        let mut due: Option<i64> = None;
        std::future::poll_fn(|cx| {
            let Some(at) = due else {
                let at = self.clock.get() + self.ms;
                self.due.borrow_mut().push(at);
                due = Some(at);
                cx.waker().wake_by_ref();
                return std::task::Poll::Pending;
            };
            let earliest = self.due.borrow().iter().copied().min();
            if self.clock.get() >= at || earliest == Some(at) {
                self.clock.set(self.clock.get().max(at));
                let mut d = self.due.borrow_mut();
                if let Some(i) = d.iter().position(|x| *x == at) {
                    d.swap_remove(i);
                }
                return std::task::Poll::Ready(());
            }
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        })
        .await;
    }
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let h = u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap();
            out.push(h);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

fn list_xml(objects: &[Object], next: Option<&str>) -> String {
    let contents: String = objects
        .iter()
        .map(|o| {
            format!(
                "<Contents><Key>{}</Key><LastModified>{}</LastModified><ETag>\"{}\"</ETag><Size>{}</Size></Contents>",
                o.key, o.last_modified, o.etag, o.size
            )
        })
        .collect();
    let token = next
        .map(|t| format!("<NextContinuationToken>{t}</NextContinuationToken>"))
        .unwrap_or_default();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult><Name>b</Name><IsTruncated>{}</IsTruncated>{contents}{token}</ListBucketResult>",
        next.is_some()
    )
}

impl FakeS3 {
    fn put(&self, key: &str, bytes: &[u8]) {
        let etag = format!("etag-{}", &sha256_hex(bytes)[..8]);
        self.objects
            .borrow_mut()
            .insert(key.into(), (bytes.to_vec(), etag));
    }

    fn list(&self, query: &BTreeMap<String, String>) -> (u16, Vec<u8>) {
        let token = query.get("continuation-token").cloned();
        let pages = self.pages.borrow();
        if !pages.is_empty() {
            let Some((_, objects, next)) = pages.iter().find(|p| p.0 == token) else {
                return (400, b"<Error><Code>InvalidToken</Code></Error>".to_vec());
            };
            return (200, list_xml(objects, next.as_deref()).into_bytes());
        }
        let prefix = query.get("prefix").cloned().unwrap_or_default();
        let after = token
            .as_deref()
            .map(|t| t.trim_start_matches("after:").to_owned())
            .or_else(|| query.get("start-after").cloned());
        let max: usize = query["max-keys"].parse().unwrap();
        let max = max.min(self.page_keys.get().max(1));
        let all: Vec<Object> = self
            .objects
            .borrow()
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .filter(|(k, _)| after.as_deref().is_none_or(|a| k.as_str() > a))
            .map(|(k, (b, e))| Object {
                key: k.clone(),
                size: b.len() as u64,
                etag: e.clone(),
                last_modified: "2025-12-29T10:00:00Z".into(),
            })
            .collect();
        let page: Vec<Object> = all.iter().take(max).cloned().collect();
        let next = (all.len() > max).then(|| format!("after:{}", page.last().unwrap().key));
        (200, list_xml(&page, next.as_deref()).into_bytes())
    }

    fn get(&self, key: &str, range: Option<&str>) -> (u16, Vec<u8>) {
        self.gets.set(self.gets.get() + 1);
        let objects = self.objects.borrow();
        let Some((bytes, _)) = objects.get(key) else {
            return (404, b"<Error><Code>NoSuchKey</Code></Error>".to_vec());
        };
        let Some(r) = range else {
            return (200, bytes.clone());
        };
        let (a, b) = r.trim_start_matches("bytes=").split_once('-').unwrap();
        let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
        if self.fail_from.get().is_some_and(|f| a >= f) {
            return (500, b"<Error><Code>InternalError</Code></Error>".to_vec());
        }
        if let Some(n) = self.slow_down.borrow_mut().get_mut(&a).filter(|n| **n > 0) {
            *n -= 1;
            return (
                503,
                b"<Error><Code>SlowDown</Code><Message>Your account has made too many requests; try again later.</Message></Error>".to_vec(),
            );
        }
        if let Some(n) = self.flaky.borrow_mut().get_mut(&a).filter(|n| **n > 0) {
            *n -= 1;
            return (500, b"<Error><Code>InternalError</Code></Error>".to_vec());
        }
        if a >= bytes.len() {
            return (416, Vec::new());
        }
        (206, bytes[a..=b.min(bytes.len() - 1)].to_vec())
    }
}

impl Fetch for FakeS3 {
    async fn send(&self, req: &pigeon_buckets_s3::Request) -> Result<(u16, Vec<u8>), String> {
        let latency = self.latency.borrow().clone();
        if let Some(l) = latency {
            l.wait().await;
        }
        self.sent.borrow_mut().push(req.clone());
        let auth = req
            .headers
            .iter()
            .find(|(k, _)| k == "authorization")
            .map(|(_, v)| v.clone())
            .ok_or("unsigned")?;
        let signer = self.signer.borrow().clone();
        let id = if signer.is_empty() { KEY_ID } else { &signer };
        assert!(auth.contains(&format!("Credential={id}/")), "{auth}");
        let rest = req.url.split_once("://").unwrap().1;
        let path_q = &rest[rest.find('/').unwrap()..];
        let (path, query) = path_q.split_once('?').unwrap_or((path_q, ""));
        let query: BTreeMap<String, String> = query
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                (decode(k), decode(v))
            })
            .collect();
        let path = path.trim_start_matches('/');
        let (_bucket, key) = path.split_once('/').unwrap_or((path, ""));
        if key.is_empty() {
            return Ok(self.list(&query));
        }
        let range = req
            .headers
            .iter()
            .find(|(k, _)| k == "range")
            .map(|(_, v)| v.as_str());
        self.flight.through().await;
        Ok(self.get(&decode(key), range))
    }

    async fn send_with_retry(
        &self,
        req: &pigeon_buckets_s3::Request,
    ) -> Result<(u16, Vec<u8>, Option<String>), String> {
        let (status, body) = self.send(req).await?;
        let retry = (status == 503)
            .then(|| self.retry_after.borrow().clone())
            .flatten();
        Ok((status, body, retry))
    }

    async fn pause(&self, ms: u64) {
        self.pauses.borrow_mut().push(ms);
        self.clock.set(self.clock.get() + ms as i64);
    }
}

/// Now, and how far each reading of it moves it (none by default): a ticking clock gives each
/// effect a time of its own.
struct TestClock(Rc<Cell<i64>>, Cell<i64>);

impl TestClock {
    fn advance(&self, ms: i64) {
        self.0.set(self.0.get() + ms);
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        let now = self.0.get();
        self.0.set(now + self.1.get());
        now
    }

    fn env(&self) -> Env {
        Env::new(self.0.get(), [7; 32])
    }
}

/// Everything a space's `Importer` touches.
struct World {
    db: MemDb,
    state: Memory,
    content: MemContent,
    s3: FakeS3,
    clock: TestClock,
    scratch: Scratch,
    keys: Keys,
    selected: Selected,
    trace: Trace,
}

impl World {
    fn new(source: &pigeon_buckets_s3::Source) -> World {
        let mut options = Map::new();
        for (k, v) in [
            ("source", &source.account),
            ("endpoint", &source.endpoint),
            ("region", &source.region),
            ("bucket", &source.bucket),
        ] {
            options.insert(k.into(), json!(v));
        }
        options.insert("key_id".into(), json!("${SOURCE_KEY_ID}"));
        options.insert("secret".into(), json!("${SOURCE_SECRET}"));
        let content = MemContent::default();
        let clock = TestClock(Rc::new(Cell::new(NOW)), Cell::new(0));
        let s3 = FakeS3 {
            flight: content.flight.clone(),
            clock: clock.0.clone(),
            ..FakeS3::default()
        };
        s3.page_keys.set(1000);
        World {
            db: MemDb::default(),
            state: Memory::default(),
            content,
            s3,
            clock,
            scratch: Scratch::default(),
            keys: Keys {
                access_key_id: KEY_ID.into(),
                secret_access_key: SECRET.into(),
            },
            selected: Selected {
                pin: Some(Requirement::parse("^0.5").unwrap()),
                options,
            },
            trace: Trace::default(),
        }
    }

    fn host_with<'a>(
        &'a self,
        scratch: &'a Scratch,
    ) -> Host<'a, MemDb, Memory, MemContent, FakeS3, TestClock> {
        self.host_on(&self.db, scratch)
    }

    /// A host over `db` and `scratch`: the space's object's, or another's (plan.md V3).
    fn host_on<'a>(
        &'a self,
        db: &'a MemDb,
        scratch: &'a Scratch,
    ) -> Host<'a, MemDb, Memory, MemContent, FakeS3, TestClock> {
        let mut h = Host::new(
            SPACE,
            db,
            &self.state,
            &self.content,
            &self.s3,
            &self.clock,
            scratch,
        );
        h.selected = Some(&self.selected);
        h.content_bucket = Some(CONTENT_BUCKET);
        h.keys = Some(&self.keys);
        h.trace = Some(&self.trace);
        h
    }

    fn host(&self) -> Host<'_, MemDb, Memory, MemContent, FakeS3, TestClock> {
        self.host_with(&self.scratch)
    }

    /// Keeps `job` approved, as B3's dispatch does.
    fn queue(&self, job: &JobSpec, budget: &Budget) {
        let q = Queued {
            run: job.run.clone(),
            proposal: "p-1".into(),
            approval: "a-1".into(),
            key: "a-1/v1:d/0".into(),
            subject: "v1:d".into(),
            job: job.clone(),
            budget: RunBudget {
                writes: budget.writes,
                bytes: budget.bytes,
                minutes: job.max_minutes,
            },
            approved_by: "owner".into(),
            approved_ms: NOW,
            queued_ms: NOW,
            status: "queued".into(),
            progress: None,
            timings: None,
            updated_ms: None,
            stop_asked_ms: None,
            error: None,
            parent: None,
            scan: None,
        };
        block(put_json(&self.state, &run_key(&job.run), &q)).unwrap();
    }

    fn queued(&self, run: &str) -> Queued {
        block(get_json::<_, Queued>(&self.state, &run_key(run)))
            .unwrap()
            .unwrap()
            .0
    }

    fn status(&self, run: &str) -> Status {
        self.db.row(run).unwrap().unwrap().status
    }

    /// Runs the alarm until `run` ends, at each time it asks for.
    fn drive<O: Objects, I: Imported>(
        &self,
        host: &Host<'_, MemDb, Memory, MemContent, FakeS3, TestClock, O, I>,
        run: &str,
    ) {
        for _ in 0..1000 {
            let next = block(host.alarm()).unwrap();
            if !matches!(self.status(run), Status::Running) {
                return;
            }
            self.clock.0.set(self.clock.0.get().max(next));
        }
        panic!("run {run} did not end");
    }

    /// Every byte the space stores: no secret may be among them.
    fn assert_no_secret(&self) {
        let mut stored: Vec<String> = Vec::new();
        for (k, o) in self.content.objects.borrow().iter() {
            stored.push(format!("{k} {}", String::from_utf8_lossy(&o.bytes)));
        }
        for (k, (b, ..)) in self.state.objects.borrow().iter() {
            stored.push(format!("{k} {}", String::from_utf8_lossy(b)));
        }
        stored.extend(self.db.snaps.borrow().values().cloned());
        stored.extend(
            self.db
                .rows
                .borrow()
                .values()
                .map(|r| serde_json::to_string(r).unwrap()),
        );
        stored.extend(
            self.db
                .index
                .borrow()
                .values()
                .map(|k| serde_json::to_string(k).unwrap()),
        );
        for s in &stored {
            assert!(!s.contains(SECRET), "a secret is stored: {s}");
            assert!(!s.contains(KEY_ID), "a key id is stored: {s}");
        }
        for r in self.s3.sent.borrow().iter() {
            assert!(!format!("{r:?}").contains(SECRET), "a secret was sent");
        }
    }

    fn lines(&self, run: &str) -> Vec<ManifestLine> {
        let prefix = format!("{}manifest/", pigeon_content_manifest::run_prefix(run));
        self.content
            .keys(&prefix)
            .iter()
            .flat_map(|k| {
                let o = self.content.objects.borrow();
                pigeon_content_manifest::parse(std::str::from_utf8(&o[k].bytes).unwrap()).unwrap()
            })
            .collect()
    }
}

// The transcripts.

/// The bytes the transcripts' digests are of.
fn preimage(sha: &str) -> Vec<u8> {
    match sha {
        A => b"hello world\n".to_vec(),
        B => b"foo".to_vec(),
        Z1 => zip1(),
        Z2 => zip2(),
        other => panic!("no bytes for {other}"),
    }
}

/// The zip of `zip-members.toml`: three files, one twice over, a folder, and one past the
/// job's member limit.
fn zip1() -> Vec<u8> {
    pigeon_content_archive::zip::stored(&[
        ("a.txt", b"hello world\n"),
        ("b.txt", b"foo"),
        ("c/b.txt", b"foo"),
        ("d/", b""),
        ("big.bin", &[b'x'; 20]),
    ])
}

/// The zip of `zip-reopened.toml` and `zip-not-kept.toml`.
fn zip2() -> Vec<u8> {
    pigeon_content_archive::zip::stored(&[("a.txt", b"hello world\n"), ("b.txt", b"foo")])
}

const Z1: &str = "32c9d8e5a8ca6e7841c8677ec6e7a5ddde89c7aeee5ad6111bf0acc1df5ab588";
const Z2: &str = "aa39eb6a268089330386c61ff6d3996f9f61946e972555add895282c1268c740";

/// The import's own effects that are alone in their batch, so each call is one batch.
const SINGLE: &[&str] = &["list", "lookup", "stage", "open", "head", "put"];
const ASKS: &[&str] = &[
    "list", "lookup", "stage", "open", "head", "put", "write", "record",
];

/// Sets up `world` so the host's effects answer as `t` does, and answers the faults each call
/// of an effect meets: time moved, and a failure.
fn script(
    name: &str,
    t: &Transcript,
    job: &JobSpec,
    world: &World,
) -> BTreeMap<String, VecDeque<(i64, Option<Problems>)>> {
    let SourceSpec::S3(src) = &job.source else {
        panic!("{name}: an S3 job")
    };
    let mut faults: BTreeMap<String, VecDeque<(i64, Option<Problems>)>> = BTreeMap::new();
    let mut token: Option<String> = None;
    let mut last_sha = String::new();
    for (i, s) in t.steps.iter().enumerate() {
        let (Some(batch), Some(next)) = (&s.expect.effects, t.steps.get(i + 1)) else {
            continue;
        };
        let kinds: Vec<&str> = batch.iter().filter_map(|e| e["effect"].as_str()).collect();
        let ask = kinds.iter().copied().find(|k| ASKS.contains(k));
        let sleeping = kinds.contains(&"sleep");
        let outcome = next.outcome.clone().unwrap_or(Value::Null);
        let failed = (outcome["reply"] == "failed")
            .then(|| serde_json::from_value::<Problems>(outcome["problems"].clone()).unwrap());
        let advance = match &next.at {
            Some(at) if !sleeping => pigeon_kit::env::parse_at(at, 0).unwrap(),
            _ => 0,
        };
        match ask {
            Some(k) if SINGLE.contains(&k) => {
                faults
                    .entry(k.to_owned())
                    .or_default()
                    .push_back((advance, failed));
            }
            _ => assert!(
                advance == 0 && failed.is_none(),
                "{name} step {i}: only a single effect's batch fails or moves time here"
            ),
        }
        let effect = |kind: &str| batch.iter().find(|e| e["effect"] == kind);
        match outcome["answer"].as_str() {
            Some("listed") => {
                let objects: Vec<Object> =
                    serde_json::from_value(outcome["objects"].clone()).unwrap();
                let next = outcome["next"].as_str().map(str::to_owned);
                world
                    .s3
                    .pages
                    .borrow_mut()
                    .push((token.clone(), objects, next.clone()));
                token = next;
            }
            Some("known") => {
                if let Some(known) = outcome["known"].as_object() {
                    for (k, v) in known {
                        let v: Known = serde_json::from_value(v.clone()).unwrap();
                        world.db.index(&src.account, &src.bucket, k, &v).unwrap();
                    }
                }
            }
            // A named key found (0.22.1): at the source with the ETag and size answered,
            // its bytes those a later stage reads.
            Some("probed") => {
                let objects: Vec<Object> =
                    serde_json::from_value(outcome["objects"].clone()).unwrap();
                for o in objects {
                    let size = usize::try_from(o.size).unwrap();
                    world
                        .s3
                        .objects
                        .borrow_mut()
                        .entry(o.key)
                        .or_insert((vec![0; size], o.etag));
                }
            }
            Some("staged") => {
                let sha = outcome["metrics"]["sha256"].as_str().unwrap().to_owned();
                let stage = effect("stage").unwrap();
                // A member is read from its zip, staged before it.
                if stage.get("member").is_none() {
                    world
                        .s3
                        .put(stage["key"].as_str().unwrap(), &preimage(&sha));
                }
                last_sha = sha;
            }
            Some("head") => {
                let h = &outcome["head"];
                if h.is_object() {
                    let key = effect("head")
                        .and_then(|e| e["key"].as_str())
                        .map_or_else(|| blob_key(&last_sha).unwrap(), str::to_owned);
                    let size = h["size"].as_u64().unwrap() as usize;
                    let sha = h["sha256"].as_str().map(str::to_owned);
                    let bytes = if sha.as_deref() == Some(last_sha.as_str())
                        && preimage(&last_sha).len() == size
                    {
                        preimage(&last_sha)
                    } else {
                        vec![0; size]
                    };
                    world.content.objects.borrow_mut().insert(
                        key,
                        Obj {
                            bytes,
                            sha256: sha,
                            blake3: h["blake3"].as_str().map(str::to_owned),
                            content_type: "application/octet-stream".into(),
                        },
                    );
                }
            }
            _ => {}
        }
    }
    faults
}

/// What a finished run leaves: its record, its files, its blobs, its lines in the index.
fn check_results(name: &str, world: &World, job: &JobSpec, receipt: &Value) {
    let run = &job.run;
    let q = world.queued(run);
    assert_eq!(
        json!(q.status),
        receipt["state"],
        "{name}: the record's status"
    );
    assert_eq!(
        json!(q.error),
        receipt.get("error").cloned().unwrap_or(Value::Null),
        "{name}: the record's error"
    );
    assert!(q.updated_ms.is_some(), "{name}");
    let prefix = pigeon_content_manifest::run_prefix(run);
    assert_eq!(
        world.content.json(&format!("{prefix}report.json")),
        *receipt,
        "{name}: report.json is the receipt"
    );
    assert_eq!(
        world.content.json(&format!("{prefix}status.json"))["state"],
        receipt["state"],
        "{name}: status.json"
    );
    assert_eq!(world.content.json(&format!("{prefix}job.json")), json!(job));
    for (step, outcome) in world.trace.borrow().iter() {
        let Some(effects) = step["do"].as_array() else {
            continue;
        };
        let done = outcome
            .as_ref()
            .is_some_and(|o| o["reply"] == "done" || o.get("answer").is_some());
        for e in effects.iter().filter(|_| done) {
            let key = e["key"].as_str().unwrap_or_default();
            match e["effect"].as_str() {
                Some("put") => {
                    let o = world.content.objects.borrow()[key].clone();
                    let sha = e["sha256"].as_str().unwrap();
                    assert_eq!(o.sha256.as_deref(), Some(sha), "{name}: {key}'s metadata");
                    assert_eq!(sha256_hex(&o.bytes), sha, "{name}: {key}'s bytes");
                }
                Some("write") => {
                    let o = world.content.objects.borrow()[key].clone();
                    assert_eq!(o.bytes, e["body"].as_str().unwrap().as_bytes(), "{name}");
                }
                _ => {}
            }
        }
    }
    let SourceSpec::S3(src) = &job.source else {
        panic!()
    };
    // A member's line is not indexed: its zip's key is.
    for l in world.lines(run).into_iter().filter(|l| l.member.is_none()) {
        let holds = matches!(
            l.verdict,
            Verdict::Upload | Verdict::Duplicate | Verdict::Unchanged
        );
        let indexed = world
            .db
            .lookup(
                &src.account,
                &src.bucket,
                std::slice::from_ref(&l.origin.key),
            )
            .unwrap();
        if holds && !job.dry_run {
            assert_eq!(
                indexed.get(&l.origin.key).map(|k| k.sha256.as_str()),
                Some(l.sha256.as_str()),
                "{name}: {} indexed",
                l.origin.key
            );
            if l.verdict == Verdict::Upload {
                assert!(
                    world
                        .content
                        .objects
                        .borrow()
                        .contains_key(&blob_key(&l.sha256).unwrap()),
                    "{name}: the blob of {}",
                    l.origin.key
                );
            }
        }
    }
    if job.dry_run {
        let puts = world.trace.borrow().iter().any(|(s, _)| {
            s["do"]
                .as_array()
                .is_some_and(|es| es.iter().any(|e| e["effect"] == "put"))
        });
        assert!(!puts, "{name}: a dry run puts nothing");
        assert!(
            world.content.keys(pigeon_content::QUARANTINE).is_empty(),
            "{name}"
        );
    }
    assert!(
        world.content.keys(STAGE).is_empty(),
        "{name}: a stage is left"
    );
    assert!(
        world.scratch.borrow().is_empty(),
        "{name}: an object is held"
    );
    world.assert_no_secret();
}

fn replay(name: &str, text: &str) {
    let t: Transcript = pigeon_kit::fixtures::parse(name, text).unwrap();
    let job: JobSpec = serde_json::from_value(t.start["job"].clone()).unwrap();
    let budget: Budget = t
        .start
        .get("budget")
        .map(|b| serde_json::from_value(b.clone()).unwrap())
        .unwrap_or_default();
    let SourceSpec::S3(src) = &job.source else {
        panic!("{name}: an S3 job")
    };
    let world = World::new(src);
    let faults = RefCell::new(script(name, &t, &job, &world));
    let clock = &world.clock;
    let fault = |ask: &Ask| -> Option<Problems> {
        let kind = json!(ask)["effect"].as_str().unwrap().to_owned();
        let mut f = faults.borrow_mut();
        let (advance, failed) = f.get_mut(&kind)?.pop_front()?;
        clock.advance(advance);
        failed
    };
    let mut host = world.host();
    host.fault = Some(&fault);
    // A transcript is of one object at a time (plan.md V1: a window of one, effect for
    // effect as before).
    host.window = 1;
    world.queue(&job, &budget);
    block(host.start(&job.run)).unwrap();
    assert_eq!(world.queued(&job.run).status, "running", "{name}");
    world.drive(&host, &job.run);

    let trace = world.trace.borrow();
    assert_eq!(trace.len(), t.steps.len(), "{name}: steps\n{trace:#?}");
    for (i, s) in t.steps.iter().enumerate() {
        let expected = match (&s.expect.effects, &s.expect.done) {
            (Some(es), None) => json!({ "do": es }),
            (None, Some(d)) => json!({ "done": d }),
            _ => panic!("{name}: step {i} expects effects or a receipt"),
        };
        let at = format!("{name} step.{i}");
        let p = contains(&expected, &trace[i].0, &at);
        assert!(p.is_empty(), "{p}\nthe host's: {}", trace[i].0);
        if let Some(o) = t.steps.get(i + 1).and_then(|n| n.outcome.as_ref()) {
            let given = trace[i].1.clone().unwrap_or(Value::Null);
            let p = contains(o, &given, &format!("{at}.outcome"));
            assert!(p.is_empty(), "{p}\nthe host answered: {given}");
        }
    }
    let receipt = trace.last().unwrap().0["done"].clone();
    drop(trace);
    check_results(name, &world, &job, &receipt);
}

#[test]
fn every_transcript_replays_through_the_host() {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../capabilities/buckets/hydrate/fixtures/runs"
    );
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .collect();
    files.sort();
    assert!(files.len() >= 9, "{files:?}");
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        replay(&name, &std::fs::read_to_string(&f).unwrap());
    }
}

// Runs over a source of the fakes' own.

const PREFIX: &str = "example/takeout-2025-12-29/";

fn source() -> pigeon_buckets_s3::Source {
    pigeon_buckets_s3::Source {
        account: "backblaze:home-a".into(),
        endpoint: "https://s3.us-west-004.example.test".into(),
        region: "us-west-004".into(),
        bucket: "example-source-bucket".into(),
        prefix: PREFIX.into(),
    }
}

fn job(run: &str) -> JobSpec {
    JobSpec {
        run: run.into(),
        space: SPACE.into(),
        source: SourceSpec::S3(source()),
        dest: pigeon_buckets_hydrate::DestSpec {
            endpoint: "https://00000000000000000000000000000001.r2.cloudflarestorage.com".into(),
            bucket: CONTENT_BUCKET.into(),
        },
        ..JobSpec::default()
    }
}

/// A source of eight objects: two the same, one empty, two larger than a part (one exactly
/// three parts), and one outside the prefix.
fn filled(world: &World) {
    let s3 = &world.s3;
    s3.put(&format!("{PREFIX}a.txt"), b"hello world\n");
    s3.put(&format!("{PREFIX}b.txt"), b"hello world\n");
    s3.put(&format!("{PREFIX}c.txt"), b"foo");
    s3.put(&format!("{PREFIX}d/empty"), b"");
    s3.put(&format!("{PREFIX}e.bin"), &large(2500, 1));
    s3.put(&format!("{PREFIX}f.bin"), &large(3 * 1024, 2));
    s3.put(&format!("{PREFIX}g.txt"), b"bar\n");
    s3.put("other/h.txt", b"not taken");
    s3.page_keys.set(3);
}

fn large(n: usize, seed: u8) -> Vec<u8> {
    (0..n)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// The host holding objects under 1 KiB whole, and staging and putting larger ones in parts
/// of 512 bytes (half the first read, as 8 MiB parts are of 16 MiB: plan.md V2).
fn small_parts<'a>(
    world: &'a World,
    scratch: &'a Scratch,
) -> Host<'a, MemDb, Memory, MemContent, FakeS3, TestClock> {
    let mut h = world.host_with(scratch);
    h.chunk = 1024;
    h.part_of = |_| 512;
    h
}

/// The content bucket's objects, with what an alarm held and asked (plan.md V0) left out of
/// the run files' timings, and so the bytes of the run files recorded (which hold them):
/// those depend on how the run was sliced, the rest does not.
fn objects_but_alarms(world: &World) -> BTreeMap<String, Obj> {
    let mut objects = world.content.objects.borrow().clone();
    for (k, o) in objects.iter_mut() {
        if !(k.ends_with("/status.json") || k.ends_with("/report.json")) {
            continue;
        }
        let Ok(mut v) = serde_json::from_slice::<Value>(&o.bytes) else {
            continue;
        };
        if let Some(t) = v.get_mut("timings").and_then(Value::as_object_mut) {
            t.remove("peak_bytes");
            t.remove("subrequests");
            if let Some(r) = t.get_mut("effects").and_then(|e| e.get_mut("record")) {
                r["bytes"] = json!(0);
            }
        }
        o.bytes = serde_json::to_vec(&v).unwrap();
    }
    objects
}

fn report(world: &World, run: &str) -> Value {
    world.content.json(&format!(
        "{}report.json",
        pigeon_content_manifest::run_prefix(run)
    ))
}

#[test]
fn a_run_in_slices_of_one_batch_ends_as_a_run_in_one_slice() {
    let whole = World::new(&source());
    filled(&whole);
    whole.queue(&job("run-1"), &Budget::default());
    let host = small_parts(&whole, &whole.scratch);
    block(host.start("run-1")).unwrap();
    whole.drive(&host, "run-1");
    assert_eq!(whole.status("run-1"), Status::Done);

    let cut = World::new(&source());
    filled(&cut);
    cut.queue(&job("run-1"), &Budget::default());
    block(small_parts(&cut, &cut.scratch).start("run-1")).unwrap();
    let mut alarms = 0;
    while cut.status("run-1") == Status::Running {
        // A new isolate for every alarm: the object staged is lost between slices.
        let scratch = Scratch::default();
        let mut host = small_parts(&cut, &scratch);
        host.slice_effects = 1;
        let next = block(host.alarm()).unwrap();
        cut.clock.0.set(cut.clock.0.get().max(next));
        alarms += 1;
        assert!(alarms < 500);
    }
    assert!(alarms > 20, "{alarms} alarms");
    assert_eq!(cut.status("run-1"), Status::Done);
    assert_eq!(
        objects_but_alarms(&cut),
        objects_but_alarms(&whole),
        "the same objects, byte for byte"
    );
    assert_eq!(*cut.db.index.borrow(), *whole.db.index.borrow());
    assert!(
        cut.s3.gets.get() > whole.s3.gets.get(),
        "objects lost between slices are read again"
    );

    let r = report(&whole, "run-1");
    assert_eq!(r["state"], "done");
    let c = &r["counters"];
    assert_eq!(c["listed"], 7, "{r}");
    assert_eq!(c["uploaded"], 6, "{r}");
    assert_eq!(c["duplicates"], 1, "{r}");
    // Each blob is whole, attested, and nothing is staged.
    for bytes in [large(2500, 1), large(3 * 1024, 2)] {
        let sha = sha256_hex(&bytes);
        let o = whole.content.objects.borrow()[&blob_key(&sha).unwrap()].clone();
        assert_eq!(o.bytes, bytes);
        assert_eq!(o.sha256.as_deref(), Some(sha.as_str()));
    }
    assert!(whole.content.keys(STAGE).is_empty());
    let q = whole.queued("run-1");
    assert_eq!(q.status, "done");
    assert!(q.progress.is_some());
    whole.assert_no_secret();
    cut.assert_no_secret();
}

#[test]
fn a_stopped_run_is_continued_after_its_last_key() {
    let world = World::new(&source());
    filled(&world);
    world.queue(&job("run-1"), &Budget::default());
    let scratch = Scratch::default();
    let mut host = small_parts(&world, &scratch);
    host.slice_effects = 1;
    block(host.start("run-1")).unwrap();
    for _ in 0..8 {
        block(host.alarm()).unwrap();
    }
    // The console keeps it stopping, then orders the stop.
    block(crate::store::update::<_, Queued, _>(
        &world.state,
        &run_key("run-1"),
        |q| {
            q.status = "stopping".into();
            q.stop_asked_ms = Some(NOW);
            Ok(true)
        },
    ))
    .unwrap();
    block(host.alarm()).unwrap();
    assert_eq!(world.queued("run-1").status, "stopping", "while it runs");
    block(host.stop("run-1")).unwrap();
    world.drive(&host, "run-1");
    assert_eq!(world.status("run-1"), Status::Stopped);
    let q = world.queued("run-1");
    assert_eq!(q.status, "stopped");
    let first = world.lines("run-1");
    assert!(!first.is_empty() && first.len() < 7, "{}", first.len());
    let checkpoint: Checkpoint = serde_json::from_value(world.content.json(&format!(
        "{}checkpoint.json",
        pigeon_content_manifest::run_prefix("run-1")
    )))
    .unwrap();
    let after = checkpoint.after_key.clone().unwrap();
    assert_eq!(after, first.last().unwrap().origin.key);

    // A new start continues it.
    let mut next = job("run-2");
    next.resume = Some(Continue {
        run: "run-1".into(),
        checkpoint,
    });
    world.queue(&next, &Budget::default());
    let host = small_parts(&world, &scratch);
    block(host.start("run-2")).unwrap();
    world.drive(&host, "run-2");
    assert_eq!(world.status("run-2"), Status::Done);
    let second = world.lines("run-2");
    assert!(second.iter().all(|l| l.origin.key > after));
    let mut keys: Vec<String> = first
        .iter()
        .chain(&second)
        .map(|l| l.origin.key.clone())
        .collect();
    let n = keys.len();
    keys.dedup();
    assert_eq!(keys.len(), n, "no object twice");
    assert_eq!(n, 7, "{keys:?}");
    let r = report(&world, "run-2");
    assert_eq!(r["continues"], "run-1");
    assert_eq!(r["counters"]["listed"], 7, "the counts go on: {r}");
    // So do its timings (plan.md T0): each object staged once, by one run or the other.
    let first = q.timings.expect("run-1's timings");
    let t = world.queued("run-2").timings.expect("run-2's timings");
    // Objects of a part or more are timed apart (plan.md T4): `stage_large`.
    let staged = |t: &Timings, f: fn(&pigeon_content_manifest::Timing) -> u64| {
        ["stage", "stage_large"]
            .iter()
            .filter_map(|e| t.effects.get(*e))
            .map(f)
            .sum::<u64>()
    };
    assert!(staged(&first, |e| e.count) < 7);
    assert_eq!(staged(&t, |e| e.count), 7, "{t:?}");
    assert_eq!(staged(&t, |e| e.bytes), SOURCE_BYTES);
    assert_eq!(t.objects, 7);
    world.assert_no_secret();
}

/// The bytes under [`PREFIX`] in [`filled`]'s source.
const SOURCE_BYTES: u64 = 12 + 12 + 3 + 2500 + 3 * 1024 + 4;

/// Where the time goes (plan.md T0): each effect counted, timed by the host's clock and its
/// bytes kept, the same whether the run is stepped in one slice or many; progress at every
/// flush and the record's figures at every keep; the report carries them; the shared read
/// carries them as counts, never a path or an error's text; the run's view shows them.
#[test]
fn each_effect_is_timed_and_its_figures_reach_the_record_the_report_and_the_shared_read() {
    let run = |slice_effects: usize| {
        let world = World::new(&source());
        filled(&world);
        world.clock.1.set(3);
        world.queue(&job("run-1"), &Budget::default());
        let scratch = Scratch::default();
        let mut host = small_parts(&world, &scratch);
        host.slice_effects = slice_effects;
        // The record kept at every slice, to see it move within a page (plan.md V5 keeps it
        // every few).
        host.keep_slices = 1;
        block(host.start("run-1")).unwrap();
        let mut seen = BTreeSet::new();
        for _ in 0..500 {
            let next = block(host.alarm()).unwrap();
            if let Some(p) = world.queued("run-1").progress {
                seen.insert(p.done);
            }
            if world.status("run-1") != Status::Running {
                break;
            }
            world.clock.0.set(world.clock.0.get().max(next));
        }
        assert_eq!(
            world.status("run-1"),
            Status::Done,
            "{:?}",
            world.queued("run-1").error
        );
        (world, seen)
    };
    let (whole, _) = run(SLICE_EFFECTS);
    let (cut, seen) = run(1);
    let t = whole.queued("run-1").timings.expect("timings kept");
    let r = report(&whole, "run-1");
    let c = &r["counters"];
    // Three pages of three keys at most; seven objects read, six written, one a duplicate
    // seen in the run (no `HEAD`).
    let count = |e: &str| t.effects.get(e).map_or(0, |x| x.count);
    assert_eq!(
        (
            count("list"),
            count("lookup"),
            count("stage") + count("stage_large"),
            count("head"),
            count("put") + count("put_large")
        ),
        (3, 3, 7, 6, 6),
        "{t:?}"
    );
    assert!(count("write") >= 1 && count("record") >= 2);
    assert!(t.effects.values().all(|e| e.ms > 0), "each timed: {t:?}");
    // An object of a part or more is `stage_large` (plan.md T4), the rest `stage`.
    assert_eq!(count("stage_large"), 2, "{t:?}");
    assert!(t.effects["stage_large"].bytes >= 2 * 1024);
    assert_eq!(
        t.effects["stage"].bytes + t.effects["stage_large"].bytes,
        SOURCE_BYTES
    );
    assert_eq!(c["bytes_read"].as_u64(), Some(SOURCE_BYTES));
    // And its put is `put_large` (plan.md V0).
    assert_eq!(count("put_large"), 2, "{t:?}");
    assert_eq!(
        Some(t.effects["put"].bytes + t.effects["put_large"].bytes),
        c["uploaded_bytes"].as_u64()
    );
    // Its wall time, of which what no effect was under way for is idle (a window's effects
    // overlap, so the time any was under way is at most their sum); the most an alarm held
    // and asked.
    assert!(t.wall_ms > 0 && t.idle_ms < t.wall_ms, "{t:?}");
    assert!(t.wall_ms - t.idle_ms <= t.total_ms(), "{t:?}");
    assert!(t.subrequests > 0 && t.peak_bytes > 0, "{t:?}");
    assert!(t.effects["list"].bytes > 0 && t.effects["write"].bytes > 0);
    assert!(t.effects["head"].bytes == 0 && t.effects["lookup"].bytes == 0);
    assert_eq!((t.objects, t.bytes_read), (7, SOURCE_BYTES));
    assert!(t.bytes_per_s > 0.0 && t.objects_per_s > 0.0);
    // One slice or a slice per batch: the same counts and bytes (a run file's bytes aside:
    // its figures differ).
    let u = cut.queued("run-1").timings.expect("timings kept");
    let shape = |t: &Timings| -> Vec<(String, u64, u64)> {
        t.effects
            .iter()
            .map(|(k, e)| (k.clone(), e.count, if k == "record" { 0 } else { e.bytes }))
            .collect()
    };
    assert_eq!(shape(&u), shape(&t));
    // The report and the status file carry them too.
    // The report's are as they were when it was made: before the status and report were
    // written.
    let mut in_report = Timings::of(r.get("timings")).expect("the report's timings");
    assert_eq!(in_report.effects["record"].count + 2, count("record"));
    let mut all = t.clone();
    in_report.effects.remove("record");
    all.effects.remove("record");
    assert_eq!(shape(&in_report), shape(&all));
    // Progress at every flush, with the objects decided so far; and the record's at each
    // keep (every slice here), so it moves within a page of three.
    let trace = cut.trace.borrow();
    let flushes: Vec<&Value> = trace
        .iter()
        .map(|(step, _)| step)
        .filter(|s| {
            s["do"]
                .as_array()
                .is_some_and(|d| d.iter().any(|e| e["effect"] == "write"))
        })
        .collect();
    assert!(!flushes.is_empty());
    for f in &flushes {
        let p = f["do"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["effect"] == "progress")
            .unwrap_or_else(|| panic!("no progress at a flush: {f}"));
        assert!(p["done"].as_u64().unwrap() > 0, "{p}");
    }
    assert!(seen.contains(&1) && seen.contains(&2), "{seen:?}");
    assert_eq!(cut.queued("run-1").progress.unwrap().done, 7);

    // The shared read: counts and effect names, no path, no error text.
    let mut q = whole.queued("run-1");
    q.error = Some(format!("{PREFIX}a.txt did not read"));
    let status: pigeon_content_manifest::Status = serde_json::from_value(
        whole
            .content
            .json(&pigeon_content_manifest::status_key("run-1")),
    )
    .unwrap();
    assert!(
        Timings::of(status.timings.as_ref()).is_some(),
        "status.json's"
    );
    let row =
        pigeon_web_console::host::imports::row(crate::console::runs::head(&q), Some(&status), None);
    let shared = pigeon_web_console::host::imports::shared::shared_run(&row);
    let shared_t = shared.timings.as_ref().expect("shared");
    assert_eq!(shape(shared_t), shape(&t));
    let text = serde_json::to_string(&shared).unwrap();
    for never in [
        PREFIX,
        "a.txt",
        "did not read",
        "example-source-bucket",
        "backblaze",
    ] {
        assert!(!text.contains(never), "{never} in {text}");
    }
    // The run's view: its time by effect, bytes read and the pace.
    let html = pigeon_web_console::host::imports::run_section(&row, None, 0);
    assert!(html.contains("Where the time goes"), "{html}");
    assert!(html.contains("<code>stage</code></td><td>5</td>"), "{html}");
    assert!(
        html.contains("<code>stage_large</code></td><td>2</td>"),
        "{html}"
    );
    assert!(html.contains("5.6 KB read"), "{html}");
}

#[test]
fn a_second_run_over_the_same_source_leaves_every_object_unchanged() {
    let world = World::new(&source());
    filled(&world);
    let scratch = Scratch::default();
    let host = small_parts(&world, &scratch);
    world.queue(&job("run-1"), &Budget::default());
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    let gets = world.s3.gets.get();

    world.queue(&job("run-2"), &Budget::default());
    block(host.start("run-2")).unwrap();
    world.drive(&host, "run-2");
    assert_eq!(world.status("run-2"), Status::Done);
    assert_eq!(world.s3.gets.get(), gets, "nothing is read again");
    let r = report(&world, "run-2");
    assert_eq!(r["counters"]["listed"], 7, "{r}");
    assert_eq!(r["counters"]["unchanged"], 7, "{r}");
    assert!(
        world
            .lines("run-2")
            .iter()
            .all(|l| l.verdict == Verdict::Unchanged)
    );
    world.assert_no_secret();
}

/// A restore (0.23.5) of blobs purged from the space, from the copy its dehydrate selection
/// names: read with that copy's key, only by name, and put back each time, though the index
/// has seen the key before.
#[test]
fn a_restore_reads_the_dehydrated_copy_with_its_own_key_and_puts_the_bytes_back() {
    let world = World::new(&source());
    let bytes = b"an original, purged from the space\n";
    let sha = sha256_hex(bytes);
    let blob = pigeon_content::blob_key(&sha).unwrap();
    let key = format!("r2/{blob}");
    world.s3.put(&key, bytes);
    world.s3.page_keys.set(1000);
    *world.s3.signer.borrow_mut() = "read-id-a".into();
    let copy = pigeon_buckets_s3::Source {
        bucket: "home-a-copy".into(),
        prefix: "r2/".into(),
        ..source()
    };
    let mut restores = vec![Restore {
        from: pigeon_runtime_transport::dehydrates::RestoreSource {
            account: copy.account.clone(),
            endpoint: copy.endpoint.clone(),
            region: copy.region.clone(),
            bucket: copy.bucket.clone(),
            prefix: "r2/".into(),
            key_id: "DEHYDRATE_READ_KEY_ID".into(),
            secret: "DEHYDRATE_READ_SECRET".into(),
        },
        keys: Some(Keys {
            access_key_id: "read-id-a".into(),
            secret_access_key: SECRET.into(),
        }),
        missing: String::new(),
    }];
    let restore = |run: &str| JobSpec {
        source: SourceSpec::S3(copy.clone()),
        keys: Some(vec![key.clone()]),
        revalidate: true,
        ..job(run)
    };
    {
        let mut host = world.host();
        host.restores = &restores;
        for run in ["run-1", "run-2"] {
            world.queue(&restore(run), &Budget::default());
            world.drive(&host, run);
            assert_eq!(world.queued(run).status, "done", "{run}");
            assert_eq!(
                world.content.objects.borrow().get(&blob).unwrap().bytes,
                bytes,
                "{run}"
            );
            // Purged again: the second run finds the key known, and its bytes gone.
            world.content.objects.borrow_mut().remove(&blob);
        }
        // Not the whole copy, nor a key outside it, nor a copy the selection does not name.
        let mut whole = restore("run-3");
        whole.keys = None;
        assert!(host.admit(&whole).unwrap_err().contains("named keys"));
        let mut outside = restore("run-3");
        outside.keys = Some(vec!["mail/1.eml".into()]);
        assert!(host.admit(&outside).unwrap_err().contains("prefix"));
    }
    assert!(world.host().admit(&restore("run-3")).is_err());
    // Its key not set: the file is counted failed, never read with the selection's own.
    restores[0].keys = None;
    restores[0].missing = "${DEHYDRATE_READ_KEY_ID}".into();
    let mut host = world.host();
    host.restores = &restores;
    world.queue(&restore("run-4"), &Budget::default());
    world.drive(&host, "run-4");
    let r = report(&world, "run-4");
    assert_eq!(r["counters"]["failed"], 1, "{r}");
    assert_eq!(r["counters"]["uploaded"], 0, "{r}");
    assert!(!world.content.objects.borrow().contains_key(&blob));
}

#[test]
fn a_job_the_selection_does_not_allow_is_refused_and_writes_nothing() {
    let world = World::new(&source());
    filled(&world);
    let host = world.host();
    let mut other = job("run-1");
    if let SourceSpec::S3(s) = &mut other.source {
        s.bucket = "another-bucket".into();
    }
    world.queue(&other, &Budget::default());
    let said = block(host.start("run-1")).unwrap();
    assert!(said.contains("refused"), "{said}");
    let q = world.queued("run-1");
    assert_eq!(q.status, "failed");
    assert!(q.error.unwrap().contains("selection names"));
    block(host.alarm()).unwrap();
    assert!(world.content.objects.borrow().is_empty());
    assert!(world.s3.sent.borrow().is_empty());

    let mut elsewhere = job("run-2");
    elsewhere.dest.bucket = "space-site".into();
    world.queue(&elsewhere, &Budget::default());
    block(host.alarm()).unwrap();
    let q = world.queued("run-2");
    assert_eq!(q.status, "failed", "taken by the alarm, refused");
    assert!(q.error.unwrap().contains("content bucket"));
}

#[test]
fn a_lost_order_loses_nothing_and_a_missing_key_fails_the_listing() {
    let world = World::new(&source());
    filled(&world);
    world.queue(&job("run-1"), &Budget::default());
    let mut host = world.host();
    host.keys = None;
    host.missing = "${SOURCE_KEY_ID}, ${SOURCE_SECRET}";
    // No order: the alarm takes it.
    world.drive(&host, "run-1");
    let q = world.queued("run-1");
    assert_eq!(q.status, "failed");
    let error = q.error.unwrap();
    assert!(error.contains("the source's key is not set"), "{error}");
    assert!(world.s3.sent.borrow().is_empty());
}

#[test]
fn an_idle_run_waits_until_it_is_started_again() {
    let world = World::new(&source());
    filled(&world);
    world.queue(&job("run-1"), &Budget::default());
    let mut host = world.host();
    host.slice_effects = 1;
    block(host.start("run-1")).unwrap();
    for _ in 0..3 {
        block(host.alarm()).unwrap();
    }
    world
        .clock
        .advance(i64::try_from(pigeon_buckets_hydrate::MAX_IDLE_MS).unwrap() + 1);
    block(host.alarm()).unwrap();
    assert_eq!(world.status("run-1"), Status::Idle);
    assert_eq!(world.queued("run-1").status, "idle");
    // The alarm leaves it; a start resumes it.
    block(host.alarm()).unwrap();
    assert_eq!(world.status("run-1"), Status::Idle);
    block(host.start("run-1")).unwrap();
    host.slice_effects = SLICE_EFFECTS;
    world.drive(&host, "run-1");
    assert_eq!(world.status("run-1"), Status::Done);
    assert_eq!(world.queued("run-1").status, "done");
    assert_eq!(report(&world, "run-1")["counters"]["listed"], 7);
}

#[test]
fn a_snapshot_is_kept_in_rows_a_sqlite_value_takes() {
    assert_eq!(
        stage_key("run-1", "a/b.txt").len(),
        "ingest/stage/run-1/".len() + 32
    );
    assert!(!stage_key("run-1", "secret-name.txt").contains("secret-name"));
    const { assert!(SNAPSHOT_CHUNK < 2_000_000) };
    const { assert!(LOOKUP_BATCH + 2 <= 100) };
}

#[test]
fn blobs_carry_their_blake3_and_texts_their_simhash() {
    let world = World::new(&source());
    filled(&world);
    let scratch = Scratch::default();
    let host = small_parts(&world, &scratch);
    let mut j = job("run-1");
    j.fingerprints = true;
    world.queue(&j, &Budget::default());
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    assert_eq!(world.status("run-1"), Status::Done);
    // In memory and in parts alike, the blob carries the BLAKE3 the line records.
    for bytes in [b"hello world\n".to_vec(), large(3 * 1024, 2)] {
        let sha = sha256_hex(&bytes);
        let b3 = pigeon_content::blake3_hex(&bytes);
        let o = world.content.objects.borrow()[&blob_key(&sha).unwrap()].clone();
        assert_eq!(o.blake3.as_deref(), Some(b3.as_str()));
        let line = world
            .lines("run-1")
            .into_iter()
            .find(|l| l.sha256 == sha && l.verdict == Verdict::Upload)
            .unwrap();
        assert_eq!(line.blake3, b3);
        let indexed = world
            .db
            .lookup(
                "backblaze:home-a",
                "example-source-bucket",
                std::slice::from_ref(&line.origin.key),
            )
            .unwrap();
        assert_eq!(
            indexed[&line.origin.key].blake3.as_deref(),
            Some(b3.as_str())
        );
    }
    let lines = world.lines("run-1");
    let text = lines
        .iter()
        .find(|l| l.origin.key.ends_with("a.txt"))
        .unwrap();
    assert_eq!(text.simhash, pigeon_content::simhash("hello world\n"));
    assert!(text.simhash.is_some());
    // Bytes that are not text, and a text staged in parts, have none.
    assert!(
        lines
            .iter()
            .filter(|l| l.origin.key.ends_with(".bin"))
            .all(|l| l.simhash.is_none())
    );
}

#[test]
fn a_blob_with_another_blake3_at_its_key_is_a_conflict() {
    let world = World::new(&source());
    world.s3.put(&format!("{PREFIX}a.txt"), b"hello world\n");
    let sha = sha256_hex(b"hello world\n");
    world.content.objects.borrow_mut().insert(
        blob_key(&sha).unwrap(),
        Obj {
            bytes: b"hello world\n".to_vec(),
            sha256: Some(sha.clone()),
            blake3: Some("00".repeat(32)),
            content_type: "text/plain".into(),
        },
    );
    world.queue(&job("run-1"), &Budget::default());
    let host = world.host();
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    let lines = world.lines("run-1");
    assert_eq!(lines[0].verdict, Verdict::Conflict);
    let q = pigeon_content::quarantine_key("run-1", &sha).unwrap();
    let o = world.content.objects.borrow()[&q].clone();
    assert_eq!(o.blake3, Some(pigeon_content::blake3_hex(b"hello world\n")));
}

/// A blob as mail keeps one (`mail.rs`, `pigeon_email::ContentRef::key`): `sha256` in its
/// metadata (`x-amz-meta-sha256`), no `blake3`, at `prefix` + `blobs/sha256/…`.
fn mail_blob(world: &World, prefix: &str, bytes: &[u8]) -> String {
    let at = pigeon_email::ContentRef::of(bytes);
    let key = format!("{prefix}{}", at.key());
    world.content.objects.borrow_mut().insert(
        key.clone(),
        Obj {
            bytes: bytes.to_vec(),
            sha256: Some(at.sha256),
            blake3: None,
            content_type: "image/jpeg".into(),
        },
    );
    key
}

/// plan.md B10: the imports go into the data bucket, where mail keeps its blobs. A blob at the
/// import's own key with mail's metadata (a SHA-256, no BLAKE3) and the same bytes is the same
/// blob: `content::decide`'s rule 2 compares SHA-256 and size when the stored side has no
/// BLAKE3, so the copy is recorded a `duplicate` (`in_r2`), never a conflict, and the blob is
/// left as it is; a later run finds the sighting in the index and records it `unchanged`.
#[test]
fn a_blob_kept_as_mail_keeps_one_is_a_duplicate_not_a_conflict() {
    let world = World::new(&source());
    let bytes = b"\xff\xd8 a photo, already a mail part\n";
    world.s3.put(&format!("{PREFIX}a.jpg"), bytes);
    let sha = sha256_hex(bytes);
    let key = mail_blob(&world, "", bytes);
    assert_eq!(key, blob_key(&sha).unwrap(), "the same address");
    let before = world.content.objects.borrow()[&key].clone();
    world.queue(&job("run-1"), &Budget::default());
    let host = world.host();
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    assert_eq!(world.status("run-1"), Status::Done);
    let lines = world.lines("run-1");
    assert_eq!(lines.len(), 1);
    assert_eq!(
        (lines[0].verdict, lines[0].reason),
        (Verdict::Duplicate, pigeon_content::Reason::InR2),
        "{:?}",
        lines[0]
    );
    let r = report(&world, "run-1");
    assert_eq!(r["counters"]["duplicates"], 1, "{r}");
    assert_eq!(r["counters"]["uploaded"], 0, "{r}");
    assert_eq!(r["counters"]["conflicts"], 0, "{r}");
    assert_eq!(
        world.content.objects.borrow()[&key],
        before,
        "left as it is"
    );
    assert!(world.content.keys("quarantine/").is_empty());

    world.queue(&job("run-2"), &Budget::default());
    block(host.start("run-2")).unwrap();
    world.drive(&host, "run-2");
    assert_eq!(world.lines("run-2")[0].verdict, Verdict::Unchanged);
    assert_eq!(world.content.objects.borrow()[&key], before);
}

/// In a space with `[buckets]` the Worker's mail bucket is the data bucket under `mail/`, so
/// a mail part's blob is at `mail/blobs/sha256/…`, apart from the import's `blobs/`: an import
/// of the same bytes writes a blob of its own and leaves mail's untouched.
#[test]
fn a_mail_part_under_mail_is_apart_from_the_import_s_blobs() {
    let world = World::new(&source());
    let bytes = b"an attachment\n";
    world.s3.put(&format!("{PREFIX}a.txt"), bytes);
    let mail = mail_blob(&world, pigeon_spaces::host::MAIL_PREFIX, bytes);
    let before = world.content.objects.borrow()[&mail].clone();
    world.queue(&job("run-1"), &Budget::default());
    let host = world.host();
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    let lines = world.lines("run-1");
    assert_eq!(lines[0].verdict, Verdict::Upload, "{:?}", lines[0]);
    let sha = sha256_hex(bytes);
    assert!(
        world
            .content
            .objects
            .borrow()
            .contains_key(&blob_key(&sha).unwrap())
    );
    assert_eq!(world.content.objects.borrow()[&mail], before);
    // Nothing the run wrote is under mail's or the host's prefixes.
    for k in world.content.keys("") {
        assert!(
            k == mail
                || ["blobs/", "quarantine/", "ingest/", "trees/"]
                    .iter()
                    .any(|p| k.starts_with(p)),
            "{k}"
        );
    }
}

/// A source holding a zip of three files (one twice) beside a file.
fn zipped(world: &World) {
    world.s3.put(&format!("{PREFIX}a.txt"), b"hello world\n");
    world.s3.put(&format!("{PREFIX}photos.zip"), &zip1());
}

#[test]
fn a_zips_members_are_lines_and_blobs_of_their_own() {
    let world = World::new(&source());
    zipped(&world);
    let mut j = job("run-1");
    j.limits.max_member_bytes = 16;
    world.queue(&j, &Budget::default());
    let host = world.host();
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    assert_eq!(world.status("run-1"), Status::Done);
    let lines = world.lines("run-1");
    let members: Vec<_> = lines.iter().filter(|l| l.member.is_some()).collect();
    let paths: Vec<&str> = members
        .iter()
        .map(|l| l.member.as_ref().unwrap().path.as_str())
        .collect();
    assert_eq!(paths, ["a.txt", "b.txt", "c/b.txt", "big.bin"]);
    let verdicts: Vec<Verdict> = members.iter().map(|l| l.verdict).collect();
    // a.txt is the file beside the zip, stored first; b.txt is new; c/b.txt is b.txt again.
    assert_eq!(
        verdicts,
        [
            Verdict::Duplicate,
            Verdict::Upload,
            Verdict::Duplicate,
            Verdict::Skipped
        ]
    );
    for m in &members {
        let mm = m.member.as_ref().unwrap();
        assert_eq!(mm.parent_sha256, Z1);
        assert_eq!(m.origin.key, format!("{PREFIX}photos.zip"));
    }
    let objects = world.content.objects.borrow();
    for (sha, bytes) in [(B, b"foo".to_vec()), (Z1, zip1())] {
        let o = &objects[&blob_key(sha).unwrap()];
        assert_eq!(o.bytes, bytes);
        assert_eq!(o.blake3, Some(pigeon_content::blake3_hex(&bytes)));
    }
    drop(objects);
    let zip = lines
        .iter()
        .find(|l| l.member.is_none() && l.origin.key.ends_with(".zip"))
        .unwrap();
    assert_eq!(zip.verdict, Verdict::Upload);
    assert!(zip.flags.is_empty(), "opened completely: {:?}", zip.flags);
    assert!(world.scratch.borrow().is_empty(), "nothing is held");
    assert_eq!(report(&world, "run-1")["counters"]["members"], 4);
}

#[test]
fn a_zip_held_whole_is_reopened_and_then_left_unchanged() {
    let world = World::new(&source());
    zipped(&world);
    // As a run before members were walked left it: the zip's blob, flagged not opened.
    let zip = zip1();
    let sha = sha256_hex(&zip);
    world.content.objects.borrow_mut().insert(
        blob_key(&sha).unwrap(),
        Obj {
            bytes: zip.clone(),
            sha256: Some(sha.clone()),
            blake3: None,
            content_type: "application/zip".into(),
        },
    );
    let etag = world.s3.objects.borrow()[&format!("{PREFIX}photos.zip")]
        .1
        .clone();
    world
        .db
        .index(
            "backblaze:home-a",
            "example-source-bucket",
            &format!("{PREFIX}photos.zip"),
            &Known {
                etag: Some(etag),
                size: zip.len() as u64,
                sha256: sha.clone(),
                blake3: None,
                mime: "application/zip".into(),
                kind: pigeon_content::Kind::Archive,
                flags: vec!["not_opened".into()],
            },
        )
        .unwrap();
    let host = world.host();
    // Without reopening, it is unchanged.
    world.queue(&job("run-1"), &Budget::default());
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    assert!(world.lines("run-1").iter().all(|l| l.member.is_none()));
    // Reopened, its members are walked; the zip is a duplicate, not written again.
    let mut j = job("run-2");
    j.reopen_kept_archives = pigeon_buckets_hydrate::ReopenKeptArchives::Incomplete;
    world.queue(&j, &Budget::default());
    block(host.start("run-2")).unwrap();
    world.drive(&host, "run-2");
    let lines = world.lines("run-2");
    let own = lines
        .iter()
        .find(|l| l.member.is_none() && l.origin.key.ends_with(".zip"))
        .unwrap();
    assert_eq!(own.verdict, Verdict::Duplicate);
    assert!(own.flags.is_empty());
    assert_eq!(lines.iter().filter(|l| l.member.is_some()).count(), 4);
    assert!(
        world
            .content
            .objects
            .borrow()
            .contains_key(&blob_key(B).unwrap())
    );
    // Opened completely now: a later reopening run leaves it unchanged.
    world.queue(
        &JobSpec {
            run: "run-3".into(),
            ..j.clone()
        },
        &Budget::default(),
    );
    block(host.start("run-3")).unwrap();
    world.drive(&host, "run-3");
    let third = world.lines("run-3");
    assert!(
        third.iter().all(|l| l.verdict == Verdict::Unchanged),
        "{third:?}"
    );
}

#[test]
fn a_zip_walked_across_lost_isolates_ends_as_one_walked_at_once() {
    let whole = World::new(&source());
    zipped(&whole);
    let mut j = job("run-1");
    j.keep_archives = false;
    whole.queue(&j, &Budget::default());
    let host = whole.host();
    block(host.start("run-1")).unwrap();
    whole.drive(&host, "run-1");
    assert_eq!(whole.status("run-1"), Status::Done);

    let cut = World::new(&source());
    zipped(&cut);
    cut.queue(&j, &Budget::default());
    block(cut.host().start("run-1")).unwrap();
    let mut alarms = 0;
    while cut.status("run-1") == Status::Running {
        let scratch = Scratch::default();
        let mut host = cut.host_with(&scratch);
        host.slice_effects = 1;
        let next = block(host.alarm()).unwrap();
        cut.clock.0.set(cut.clock.0.get().max(next));
        alarms += 1;
        assert!(alarms < 200);
    }
    assert_eq!(cut.status("run-1"), Status::Done);
    assert_eq!(objects_but_alarms(&cut), objects_but_alarms(&whole));
    // Not kept: every member is held, so the zip's own bytes are not written.
    let lines = whole.lines("run-1");
    let own = lines
        .iter()
        .find(|l| l.member.is_none() && l.origin.key.ends_with(".zip"))
        .unwrap();
    assert_eq!(own.verdict, Verdict::NotKept);
    assert_eq!(own.extracted.as_ref().unwrap().members, 4);
    assert!(
        !whole
            .content
            .objects
            .borrow()
            .contains_key(&blob_key(Z1).unwrap())
    );
}

/// A zip of plan.md X's fixtures: deflated and stored members, some larger than
/// [`small_parts`]'s chunk, one encrypted, and a zip nested in it with a member of its own.
fn zip_x() -> Vec<u8> {
    use pigeon_content_archive::zip::{Made, build};
    let inner = build(
        &[
            Made::deflated("deep/one.txt", &large(1500, 9)),
            Made::stored("deep/two.txt", b"two, nested"),
        ],
        false,
    );
    build(
        &[
            Made::stored("a.txt", b"hello world\n"),
            Made::deflated("big.txt", &large(3000, 5)),
            Made::stored("big.bin", &large(2100, 6)),
            Made::stored("inner.zip", &inner),
            Made {
                encrypted: true,
                ..Made::stored("secret.txt", b"hidden")
            },
            Made::stored("empty", b""),
        ],
        true,
    )
}

/// A run over a source holding [`zip_x`], held whole (`whole`), or by [`small_parts`] so
/// the zip and its larger members are read by ranges and staged in parts.
fn zip_x_run(whole: bool, dry: bool, cut: bool) -> World {
    let world = World::new(&source());
    world.s3.put(&format!("{PREFIX}a.txt"), b"hello world\n");
    world.s3.put(&format!("{PREFIX}x.zip"), &zip_x());
    let mut j = job("run-1");
    j.dry_run = dry;
    world.queue(&j, &Budget::default());
    block(world.host().start("run-1")).unwrap();
    let mut alarms = 0;
    while world.status("run-1") == Status::Running {
        // Cut: every alarm a new isolate, one effect a slice.
        let fresh = Scratch::default();
        let scratch = if cut { &fresh } else { &world.scratch };
        let mut host = if whole {
            world.host_with(scratch)
        } else {
            small_parts(&world, scratch)
        };
        if cut {
            host.slice_effects = 1;
        }
        let next = block(host.alarm()).unwrap();
        world.clock.0.set(world.clock.0.get().max(next));
        alarms += 1;
        assert!(alarms < 2000);
    }
    assert_eq!(
        world.status("run-1"),
        Status::Done,
        "{:?}",
        world.queued("run-1").error
    );
    world
}

/// The blobs a world stores, by key.
fn blobs(world: &World) -> BTreeMap<String, Vec<u8>> {
    world
        .content
        .objects
        .borrow()
        .iter()
        .filter(|(k, _)| k.starts_with(pigeon_content::BLOBS))
        .map(|(k, o)| (k.clone(), o.bytes.clone()))
        .collect()
}

/// plan.md X: a zip larger than the host holds whole is read by ranges, its members
/// inflated as a stream (the larger staged in parts), its nested zip walked from its blob:
/// the lines and blobs are those of a host that held it whole, nothing is left staged, and
/// a run cut at every effect by a lost isolate ends the same.
#[test]
fn a_zip_read_by_ranges_records_what_one_held_whole_does() {
    let whole = zip_x_run(true, false, false);
    let ranged = zip_x_run(false, false, false);
    assert_eq!(read_lines(&ranged, "run-1"), read_lines(&whole, "run-1"));
    assert_eq!(blobs(&ranged), blobs(&whole));
    let lines = read_lines(&whole, "run-1");
    let path = |p: &str| {
        lines
            .iter()
            .find(|l| l.member.as_ref().is_some_and(|m| m.path == p))
            .unwrap_or_else(|| panic!("no line for {p}"))
    };
    assert!(path("inner.zip").flags.is_empty(), "walked");
    assert_eq!(path("deep/one.txt").member.as_ref().unwrap().chain, [3, 0]);
    assert_eq!(path("big.txt").verdict, Verdict::Upload);
    assert_eq!(
        path("secret.txt").flags,
        [pigeon_content_archive::Flag::Encrypted]
    );
    assert_eq!(path("empty").size, 0);
    // The larger members went up in parts, and nothing is left staged or held.
    for w in [&ranged, &whole] {
        assert!(w.content.keys(STAGE).is_empty(), "nothing staged is left");
        assert!(w.scratch.borrow().is_empty(), "nothing is held");
    }
    let asked = |w: &World, effect: &str| {
        let needle = format!("\"effect\":\"{effect}\"");
        w.trace
            .borrow()
            .iter()
            .map(|(step, _)| step.to_string().matches(&needle).count())
            .sum::<usize>()
    };
    assert_eq!(asked(&ranged, "open"), 0);
    assert_eq!(asked(&whole, "open"), 1);
    // The zip's members read (five, the encrypted one not) and its nested zip's (two); each
    // zip's directory summed, then read in a page.
    assert_eq!(asked(&ranged, "stage_member"), 7);
    assert_eq!(asked(&ranged, "directory"), 4);
    // Every alarm a new isolate: the zip and its members read again where they were.
    let cut = zip_x_run(false, false, true);
    assert_eq!(read_lines(&cut, "run-1"), read_lines(&whole, "run-1"));
    assert_eq!(blobs(&cut), blobs(&whole));
    assert!(cut.content.keys(STAGE).is_empty());
}

/// plan.md X: a dry run reads by ranges as it reads whole, and stores nothing, so it keeps
/// the nested zip whole, flagged.
#[test]
fn a_dry_run_reads_a_zip_by_ranges_and_stores_nothing() {
    let whole = zip_x_run(true, true, false);
    let ranged = zip_x_run(false, true, false);
    assert_eq!(read_lines(&ranged, "run-1"), read_lines(&whole, "run-1"));
    assert!(blobs(&ranged).is_empty());
    assert!(ranged.content.keys(STAGE).is_empty());
    let lines = read_lines(&ranged, "run-1");
    let inner = lines
        .iter()
        .find(|l| l.member.as_ref().is_some_and(|m| m.path == "inner.zip"))
        .unwrap();
    assert!(
        inner
            .flags
            .contains(&pigeon_content_archive::Flag::NotOpened)
    );
}

/// The lines of `run`, by key, without when they were made.
fn read_lines(world: &World, run: &str) -> Vec<ManifestLine> {
    let mut lines = world.lines(run);
    for l in &mut lines {
        l.at_ms = 0;
    }
    lines.sort_by(|a, b| a.origin.key.cmp(&b.origin.key));
    lines
}

/// T2: a dry run reads an object larger than a part in ranges and hashes it, and stages
/// nothing: no multipart upload, nothing under `ingest/stage/`. Its lines are those of a
/// dry run that held every object in memory, and their bytes' metrics those a real run
/// staged and put.
#[test]
fn a_dry_run_reads_a_large_object_in_ranges_and_stages_nothing() {
    let mut dry = job("run-1");
    dry.dry_run = true;

    let ranged = World::new(&source());
    filled(&ranged);
    ranged.queue(&dry, &Budget::default());
    let host = small_parts(&ranged, &ranged.scratch);
    block(host.start("run-1")).unwrap();
    ranged.drive(&host, "run-1");
    assert_eq!(ranged.status("run-1"), Status::Done);
    assert_eq!(
        ranged.content.serial.get(),
        0,
        "no multipart upload started"
    );
    assert!(ranged.content.uploads.borrow().is_empty());
    assert!(ranged.content.keys(STAGE).is_empty());
    assert!(ranged.content.keys(pigeon_content::BLOBS).is_empty());
    assert!(
        ranged.s3.gets.get() > 7,
        "the large objects are read in ranges"
    );

    // The same dry run with every object held whole in memory.
    let whole = World::new(&source());
    filled(&whole);
    whole.queue(&dry, &Budget::default());
    let host = whole.host();
    block(host.start("run-1")).unwrap();
    whole.drive(&host, "run-1");
    let lines = read_lines(&ranged, "run-1");
    assert_eq!(lines.len(), 7);
    assert_eq!(lines, read_lines(&whole, "run-1"));
    assert_eq!(
        report(&ranged, "run-1")["counters"],
        report(&whole, "run-1")["counters"]
    );

    // A real run still stages the large objects and puts them from their stage.
    let real = World::new(&source());
    filled(&real);
    real.queue(&job("run-1"), &Budget::default());
    let host = small_parts(&real, &real.scratch);
    block(host.start("run-1")).unwrap();
    real.drive(&host, "run-1");
    assert_eq!(real.status("run-1"), Status::Done);
    assert_eq!(
        real.content.serial.get(),
        4,
        "two stages and two blobs in parts"
    );
    assert!(real.content.keys(STAGE).is_empty(), "the stages deleted");
    let staged = read_lines(&real, "run-1");
    // A dry run would upload what a real run uploads.
    for (d, r) in lines.iter().zip(&staged) {
        let would = match r.verdict {
            Verdict::Upload => Verdict::WouldUpload,
            v => v,
        };
        assert_eq!(d.verdict, would, "{}", d.origin.key);
    }
    let metrics = |l: &ManifestLine| {
        (
            l.origin.key.clone(),
            l.size,
            l.sha256.clone(),
            l.blake3.clone(),
            l.mime.clone(),
            l.kind,
            l.simhash.clone(),
        )
    };
    assert_eq!(
        lines.iter().map(metrics).collect::<Vec<_>>(),
        staged.iter().map(metrics).collect::<Vec<_>>()
    );
    for bytes in [large(2500, 1), large(3 * 1024, 2)] {
        let sha = sha256_hex(&bytes);
        let o = real.content.objects.borrow()[&blob_key(&sha).unwrap()].clone();
        assert_eq!(o.bytes, bytes);
    }
    ranged.assert_no_secret();
}

/// T2: what a dry run read without staging is never put nor opened: either is refused,
/// clearly, and reads no stage.
#[test]
fn a_dry_run_refuses_to_put_or_open_an_object_it_did_not_stage() {
    let world = World::new(&source());
    filled(&world);
    world.s3.put(&format!("{PREFIX}big.zip"), &{
        let filler = large(3000, 3);
        pigeon_content_archive::zip::stored(&[("a.bin", filler.as_slice())])
    });
    let mut dry = job("run-1");
    dry.dry_run = true;
    let host = small_parts(&world, &world.scratch);

    let key = format!("{PREFIX}e.bin");
    let m = block(host.stage(&dry, &key, 2500, false, NOW)).unwrap();
    assert_eq!(m.size, 2500);
    assert_eq!(m.sha256, sha256_hex(&large(2500, 1)));
    assert_eq!(m.blake3, Some(pigeon_content::blake3_hex(&large(2500, 1))));
    let blob = blob_key(&m.sha256).unwrap();
    let e = block(host.put(&dry, Held::Object(&key), &blob, m.size, &m.sha256, None)).unwrap_err();
    assert!(format!("{e:?}").contains("a dry run puts nothing"), "{e:?}");

    let zip = format!("{PREFIX}big.zip");
    let z = block(host.stage(&dry, &zip, 0, false, NOW)).unwrap();
    assert_eq!(z.mime, "application/zip");
    let e = block(host.open(&dry, &zip, &z.sha256)).unwrap_err();
    assert!(
        format!("{e:?}").contains("a dry run does not stage it"),
        "{e:?}"
    );

    assert_eq!(world.content.serial.get(), 0);
    assert!(world.content.objects.borrow().is_empty(), "nothing written");
}

/// A real run over [`filled`]'s source, staged in parts of 1 KiB or held whole.
fn real_run(parts: bool) -> World {
    let world = World::new(&source());
    filled(&world);
    world.queue(&job("run-1"), &Budget::default());
    let mut host = if parts {
        small_parts(&world, &world.scratch)
    } else {
        world.host()
    };
    // One object at a time: T3's overlap is within an object.
    host.window = 1;
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    assert_eq!(
        world.status("run-1"),
        Status::Done,
        "{:?}",
        world.queued("run-1").error
    );
    world
}

/// T3: a large object's next range is read from the source while its part goes up to the
/// stage, and the stage's next part is read while the blob's goes up; two at most at once.
/// The parts, the blobs with their metadata, the lines and the timings' bytes are those of a
/// run that held every object whole.
#[test]
fn a_large_object_is_staged_and_put_with_its_reads_and_writes_overlapped() {
    let parts = real_run(true);
    let whole = real_run(false);

    assert_eq!(
        parts.content.flight.peak.get(),
        2,
        "a read and a part upload under way together, and never more"
    );
    assert_eq!(parts.content.flight.now.get(), 0);
    // Each large object: one stage and one blob, in the same parts of the host's part size
    // (512, half the first read: plan.md V2), all the same but the last, numbered from 1.
    let e = large(2500, 1);
    let f = large(3 * 1024, 2);
    let mut completed = parts.content.completed.borrow().clone();
    completed.sort();
    let blob = |b: &[u8]| blob_key(&sha256_hex(b)).unwrap();
    let e_parts = vec![512, 512, 512, 512, 452];
    let f_parts = vec![512; 6];
    let mut want = vec![
        (blob(&e), e_parts.clone()),
        (blob(&f), f_parts.clone()),
        (stage_key("run-1", &format!("{PREFIX}e.bin")), e_parts),
        (stage_key("run-1", &format!("{PREFIX}f.bin")), f_parts),
    ];
    want.sort();
    assert_eq!(completed, want);
    assert!(parts.content.uploads.borrow().is_empty());
    assert!(parts.content.keys(STAGE).is_empty(), "the stages deleted");

    // The same blobs, byte for byte and metadata for metadata, as objects held whole.
    let blobs = |w: &World| -> BTreeMap<String, Obj> {
        w.content
            .objects
            .borrow()
            .iter()
            .filter(|(k, _)| k.starts_with(pigeon_content::BLOBS))
            .map(|(k, o)| (k.clone(), o.clone()))
            .collect()
    };
    let got = blobs(&parts);
    assert_eq!(got, blobs(&whole));
    for b in [&e, &f] {
        let o = &got[&blob(b)];
        assert_eq!(o.bytes, *b);
        assert_eq!(o.sha256.as_deref(), Some(sha256_hex(b).as_str()));
        assert_eq!(o.blake3, Some(pigeon_content::blake3_hex(b)));
    }
    assert_eq!(read_lines(&parts, "run-1"), read_lines(&whole, "run-1"));
    assert_eq!(*parts.db.index.borrow(), *whole.db.index.borrow());
    assert_eq!(
        report(&parts, "run-1")["counters"],
        report(&whole, "run-1")["counters"]
    );
    // `stage` and `stage_large` (T4: objects of a chunk or more) count the bytes read from
    // the source between them.
    let t = parts.queued("run-1").timings.unwrap();
    let u = whole.queued("run-1").timings.unwrap();
    let staged = |t: &pigeon_content_manifest::Timings| {
        ["stage", "stage_large"]
            .iter()
            .filter_map(|e| t.effects.get(*e))
            .fold((0, 0), |(c, b), x| (c + x.count, b + x.bytes))
    };
    assert_eq!(staged(&t).1, SOURCE_BYTES);
    assert_eq!(staged(&t), staged(&u));
    // `put` and `put_large` (plan.md V0) the bytes written between them, the same whether the
    // host's part is small (here, so both large objects are `put_large`) or not.
    let put = |t: &pigeon_content_manifest::Timings| {
        ["put", "put_large"]
            .iter()
            .filter_map(|e| t.effects.get(*e))
            .fold((0, 0), |(c, b), x| (c + x.count, b + x.bytes))
    };
    assert_eq!(put(&t), put(&u));
    assert_eq!(t.effects["put_large"].count, 2);
    parts.assert_no_secret();
}

/// V2: a large object's part size is 8 MiB up to 10,000 of them, then just enough for
/// 10,000, in whole MiB; never under R2's 5 MiB, never more than 10,000 parts.
#[test]
fn a_part_is_8_mib_until_10000_parts_need_more() {
    const MIB: u64 = 1 << 20;
    for (size, want) in [
        (SINGLE_MAX + 1, 8 * MIB),
        (80_000_000_000, 8 * MIB),
        (80_000_000_001, 8 * MIB),
        // The last size in 10,000 parts of 8 MiB (about 84 GB), and one byte more.
        (PARTS_MAX * 8 * MIB, 8 * MIB),
        (PARTS_MAX * 8 * MIB + 1, 9 * MIB),
        // R2's largest object: 5 TiB in 10,000 parts of 525 MiB.
        (5 << 40, 525 * MIB),
    ] {
        let part = part_size(size);
        assert_eq!(part, want, "{size}");
        assert_eq!(part % MIB, 0);
        assert!(part >= 5 * MIB);
        assert!(size.div_ceil(part) <= PARTS_MAX, "{size}");
    }
    assert_eq!(part_size(0), PART_MIN);
    assert_eq!(part_size(u64::MAX) % MIB, 0);
    // The host's own: by the object's size.
    let world = World::new(&source());
    let scratch = Scratch::default();
    let host = world.host_with(&scratch);
    for size in [SINGLE_MAX, PARTS_MAX * 8 * MIB + 1, 5 << 40] {
        assert_eq!((host.part_of)(size), part_size(size));
    }
}

/// V2: parts sized per object, larger or smaller than the first read, are cut alike in the
/// stage and the put, all the same size but the last, and the blobs are those of a run that
/// held every object whole.
#[test]
fn parts_sized_per_object_make_the_blobs_of_objects_held_whole() {
    let whole = real_run(false);
    let blobs = |w: &World| -> BTreeMap<String, Obj> {
        w.content
            .objects
            .borrow()
            .iter()
            .filter(|(k, _)| k.starts_with(pigeon_content::BLOBS))
            .map(|(k, o)| (k.clone(), o.clone()))
            .collect()
    };
    // A part size by object size, and the parts it cuts `e.bin` and `f.bin` in.
    type Cut = (fn(u64) -> u64, [usize; 2]);
    let cuts: [Cut; 3] = [
        (|_| 400, [400, 400]),
        // Larger than the first read (1 KiB): filled before it goes up.
        (|size| size.div_ceil(2), [1250, 1536]),
        (|_| 1536, [1536, 1536]),
    ];
    for (part_of, [e, f]) in cuts {
        let world = World::new(&source());
        filled(&world);
        world.queue(&job("run-1"), &Budget::default());
        let mut host = small_parts(&world, &world.scratch);
        host.part_of = part_of;
        // One object at a time, so the parts in flight are one object's (a window of V1 puts
        // its large objects at once: two parts each).
        host.window = 1;
        block(host.start("run-1")).unwrap();
        world.drive(&host, "run-1");
        assert_eq!(world.status("run-1"), Status::Done);
        assert!(world.content.flight.peak.get() <= 2);
        let cut = |size: usize, part: usize| {
            let mut v = vec![part; size / part];
            if !size.is_multiple_of(part) {
                v.push(size % part);
            }
            v
        };
        let mut completed = world.content.completed.borrow().clone();
        completed.sort();
        let blob = |b: &[u8]| blob_key(&sha256_hex(b)).unwrap();
        let mut want = vec![
            (blob(&large(2500, 1)), cut(2500, e)),
            (blob(&large(3 * 1024, 2)), cut(3 * 1024, f)),
            (stage_key("run-1", &format!("{PREFIX}e.bin")), cut(2500, e)),
            (
                stage_key("run-1", &format!("{PREFIX}f.bin")),
                cut(3 * 1024, f),
            ),
        ];
        want.sort();
        assert_eq!(completed, want);
        assert_eq!(blobs(&world), blobs(&whole));
        assert_eq!(read_lines(&world, "run-1"), read_lines(&whole, "run-1"));
    }
}

/// V2: an object staged in 0.10.0's parts (a whole first read each) before an upgrade is put
/// in the new parts: the put reads the stage by offset, so the parts of the two need not
/// agree, and the blob is the object's.
#[test]
fn a_stage_in_the_old_parts_is_put_in_the_new() {
    let world = World::new(&source());
    filled(&world);
    let run = job("run-1");
    let key = format!("{PREFIX}f.bin");
    let mut old = small_parts(&world, &world.scratch);
    old.part_of = |_| 1024;
    let m = block(old.stage(&run, &key, 3 * 1024, false, NOW)).unwrap();
    let host = small_parts(&world, &world.scratch);
    let blob = blob_key(&m.sha256).unwrap();
    block(host.put(&run, Held::Object(&key), &blob, m.size, &m.sha256, None)).unwrap();
    let completed = world.content.completed.borrow().clone();
    assert_eq!(
        completed,
        vec![
            (stage_key("run-1", &key), vec![1024; 3]),
            (blob.clone(), vec![512; 6])
        ]
    );
    assert_eq!(
        world.content.objects.borrow()[&blob].bytes,
        large(3 * 1024, 2)
    );
    assert!(world.content.keys(STAGE).is_empty());
}

/// T3, V6: a part that fails to go up, or a range that fails to read while a part goes up,
/// fails the stage but keeps what it had done (the parts before it, the hashes' midstates), so
/// the machine's try again goes on from there; the object let go of, its upload is aborted and
/// nothing is left staged or held.
#[test]
fn a_failure_while_staging_in_overlap_is_tried_again_from_where_it_was() {
    let key = format!("{PREFIX}f.bin");
    for fault in ["upload", "read"] {
        let world = World::new(&source());
        filled(&world);
        match fault {
            "upload" => world.content.fail_stage_part.set(Some(2)),
            _ => world.s3.fail_from.set(Some(2048)),
        }
        let host = small_parts(&world, &world.scratch);
        let e = block(host.stage(&job("run-1"), &key, 3 * 1024, false, NOW)).unwrap_err();
        let text = format!("{e:?}");
        match fault {
            "upload" => assert!(text.contains("the part did not go up"), "{text}"),
            _ => assert!(text.contains("InternalError"), "{text}"),
        }
        assert_eq!(world.content.serial.get(), 1, "{fault}: one stage started");
        assert_eq!(world.content.uploads.borrow().len(), 1, "{fault}: kept");
        assert_eq!(world.db.partials.borrow().len(), 1, "{fault}");
        // Tried again, it goes on: one stage, the same bytes.
        world.content.fail_stage_part.set(None);
        world.s3.fail_from.set(None);
        let m = block(host.stage(&job("run-1"), &key, 3 * 1024, false, NOW)).unwrap();
        assert_eq!(m.sha256, sha256_hex(&large(3 * 1024, 2)), "{fault}");
        assert_eq!(world.content.serial.get(), 1, "{fault}: the same stage");
        // Let go of, nothing is left.
        block(host.drop_stage("run-1"));
        assert!(world.content.uploads.borrow().is_empty(), "{fault}");
        assert!(world.content.keys(STAGE).is_empty(), "{fault}: no stage");
        assert!(world.db.partials.borrow().is_empty(), "{fault}");
        assert!(
            world.scratch.borrow().get("run-1").is_none(),
            "nothing held"
        );
    }
}

#[test]
fn a_stage_that_does_not_hash_to_its_sha256_is_not_put() {
    let world = World::new(&source());
    filled(&world);
    let run = job("run-1");
    let host = small_parts(&world, &world.scratch);
    let key = format!("{PREFIX}e.bin");
    let m = block(host.stage(&run, &key, 2500, false, NOW)).unwrap();
    assert_eq!(m.sha256, sha256_hex(&large(2500, 1)));
    let stage = stage_key("run-1", &key);
    world
        .content
        .objects
        .borrow_mut()
        .get_mut(&stage)
        .unwrap()
        .bytes[1500] ^= 1;
    let blob = blob_key(&m.sha256).unwrap();
    let e = block(host.put(&run, Held::Object(&key), &blob, m.size, &m.sha256, None)).unwrap_err();
    assert!(
        format!("{e:?}").contains("does not hash to its SHA-256"),
        "{e:?}"
    );
    assert!(world.content.objects.borrow().get(&blob).is_none());
    assert!(world.content.uploads.borrow().is_empty(), "aborted");
    assert_eq!(world.content.serial.get(), 2, "a stage and a blob started");
    assert!(world.content.flight.peak.get() <= 2);

    // The stage as written: put, and the stage deleted.
    world
        .content
        .objects
        .borrow_mut()
        .get_mut(&stage)
        .unwrap()
        .bytes[1500] ^= 1;
    block(host.put(&run, Held::Object(&key), &blob, m.size, &m.sha256, None)).unwrap();
    let o = world.content.objects.borrow()[&blob].clone();
    assert_eq!(o.bytes, large(2500, 1));
    assert_eq!(o.sha256.as_deref(), Some(m.sha256.as_str()));
    assert_eq!(o.blake3, m.blake3);
    assert!(world.content.keys(STAGE).is_empty());
}

// Shards stepped together (plan.md T4).

const SHARDED: &str = "run-p";

/// `n` small objects under the prefix, each its own bytes, listed a page of `page` at a time.
fn many(world: &World, n: usize, page: usize) {
    for i in 0..n {
        world.s3.put(
            &format!("{PREFIX}{i:03}.txt"),
            format!("object {i}\n").as_bytes(),
        );
    }
    world.s3.page_keys.set(page);
}

/// Each source request takes `ms` of the test clock; requests in flight together overlap.
fn slow(world: &World, ms: i64) {
    *world.s3.latency.borrow_mut() = Some(Latency {
        clock: world.clock.0.clone(),
        ms,
        due: Rc::default(),
    });
}

fn shard_ids(n: u32) -> Vec<String> {
    (0..n).map(|i| format!("{SHARDED}-s{i}")).collect()
}

/// Every line `runs` wrote, by source key: its verdict and SHA-256. No key twice.
fn verdicts(world: &World, runs: &[String]) -> BTreeMap<String, (String, String)> {
    let mut out = BTreeMap::new();
    for run in runs {
        for l in world.lines(run) {
            let verdict = serde_json::to_value(l.verdict).unwrap();
            let had = out.insert(
                l.origin.key.clone(),
                (verdict.as_str().unwrap().to_owned(), l.sha256.clone()),
            );
            assert!(had.is_none(), "{} recorded twice", l.origin.key);
        }
    }
    out
}

/// Runs the alarm until `run` ends: how many alarms it took.
fn alarms_until_done(
    world: &World,
    host: &Host<'_, MemDb, Memory, MemContent, FakeS3, TestClock>,
    run: &str,
) -> usize {
    for n in 1..1000 {
        let next = block(host.alarm()).unwrap();
        if world.status(run) != Status::Running {
            return n;
        }
        world.clock.0.set(world.clock.0.get().max(next));
    }
    panic!("run {run} did not end");
}

/// A run of four shards over a page reads exactly the objects one run reads, with the same
/// verdicts, in less than half the wall time, the source's round trips overlapping; and one
/// index serves both: a run after either finds every object unchanged.
#[test]
fn four_shards_read_what_one_run_reads_in_less_than_half_the_wall_time() {
    let run = |shards: u32| {
        let world = World::new(&source());
        many(&world, 40, 1000);
        slow(&world, 100);
        let mut j = job(SHARDED);
        j.shards = (shards > 1).then_some(shards);
        world.queue(&j, &Budget::default());
        let mut host = world.host();
        // Shards against one run, each one object at a time (T4, before the window).
        host.window = 1;
        let start = world.clock.0.get();
        block(host.start(SHARDED)).unwrap();
        let alarms = alarms_until_done(&world, &host, SHARDED);
        assert_eq!(
            world.status(SHARDED),
            Status::Done,
            "{:?}",
            world.queued(SHARDED)
        );
        let ids = if shards > 1 {
            shard_ids(shards)
        } else {
            vec![SHARDED.to_owned()]
        };
        let lines = verdicts(&world, &ids);
        let wall = world.clock.0.get() - start;
        (world, lines, wall, alarms)
    };
    let (one, one_lines, one_wall, _) = run(1);
    let (four, four_lines, four_wall, alarms) = run(4);
    assert_eq!(one_lines.len(), 40);
    assert_eq!(four_lines, one_lines, "the same objects, the same verdicts");
    assert!(
        four_wall * 2 < one_wall,
        "four shards took {four_wall} ms, one run {one_wall} ms"
    );
    assert_eq!(alarms, 1);
    assert_eq!(*four.db.index.borrow(), *one.db.index.borrow());
    assert_eq!(
        *four
            .content
            .objects
            .borrow()
            .get(&blob_key(&sha256_hex(b"object 7\n")).unwrap())
            .unwrap(),
        *one.content
            .objects
            .borrow()
            .get(&blob_key(&sha256_hex(b"object 7\n")).unwrap())
            .unwrap()
    );
    // Each shard took its own keys, and the parent's record is theirs together.
    for (i, id) in shard_ids(4).iter().enumerate() {
        let q = four.queued_shard(id);
        assert_eq!(q.parent.as_deref(), Some(SHARDED));
        assert_eq!(q.status, "done");
        for l in four.lines(id) {
            assert_eq!(pigeon_buckets_hydrate::shard_of(&l.origin.key, 4), i as u32);
        }
    }
    let p = four.queued(SHARDED);
    assert_eq!(p.status, "done");
    assert_eq!(p.progress.as_ref().map(|p| p.done), Some(40));
    let t = p.timings.expect("summed timings");
    assert_eq!(t.objects, 40);
    assert_eq!(
        t.effects["list"].count, 4,
        "each shard lists the whole source"
    );
    // Nothing of the parent's own is written: it never runs whole.
    assert!(
        four.content
            .keys(&pigeon_content_manifest::run_prefix(SHARDED))
            .is_empty()
    );
    // One index: a second run, sharded or not, leaves every object unchanged.
    let mut again = job("run-q");
    again.shards = Some(2);
    four.queue(&again, &Budget::default());
    let host = four.host();
    block(host.start("run-q")).unwrap();
    alarms_until_done(&four, &host, "run-q");
    let lines = verdicts(&four, &["run-q-s0".into(), "run-q-s1".into()]);
    assert_eq!(lines.len(), 40);
    assert!(lines.values().all(|(v, _)| v == "unchanged"), "{lines:?}");
    four.assert_no_secret();
}

impl World {
    fn queued_shard(&self, run: &str) -> Queued {
        block(get_json::<_, Queued>(&self.state, &shard_key(run)))
            .unwrap()
            .unwrap()
            .0
    }
}

/// The approved budget is split between the shards so it adds up exactly; each has the full
/// minutes, and each is admitted by the parent's approval.
#[test]
fn a_sharded_run_s_budget_is_split_to_add_up_to_the_approved() {
    let world = World::new(&source());
    many(&world, 4, 1000);
    let mut j = job(SHARDED);
    j.shards = Some(3);
    j.max_writes = Some(10);
    j.max_bytes = Some(1003);
    j.max_minutes = Some(30);
    world.queue(
        &j,
        &Budget {
            writes: Some(10),
            bytes: Some(1003),
        },
    );
    let said = block(world.host().start(SHARDED)).unwrap();
    assert!(said.contains("3 shards"), "{said}");
    let shards: Vec<Queued> = shard_ids(3).iter().map(|s| world.queued_shard(s)).collect();
    let sum = |f: &dyn Fn(&Queued) -> Option<u64>| shards.iter().filter_map(f).sum::<u64>();
    assert_eq!(sum(&|q| q.budget.writes), 10);
    assert_eq!(sum(&|q| q.budget.bytes), 1003);
    assert_eq!(sum(&|q| q.job.max_writes), 10);
    assert_eq!(sum(&|q| q.job.max_bytes), 1003);
    for q in &shards {
        assert_eq!((q.budget.minutes, q.job.max_minutes), (Some(30), Some(30)));
        assert_eq!(q.approval, "a-1");
        assert_eq!(world.status(&q.run), Status::Running, "{:?}", q.error);
    }
    assert_eq!(world.db.row(SHARDED).unwrap().unwrap().shards, 3);
    // Taking it again takes nothing twice.
    let said = block(world.host().start(SHARDED)).unwrap();
    assert!(said.contains("idle shards"), "{said}");
    block(world.host().pick_up()).unwrap();
    assert_eq!(world.db.rows().unwrap().len(), 4);
}

/// Stopping the parent stops every shard after the object in hand; a restart continues each
/// shard from its own checkpoint, so every key is read once across both runs.
#[test]
fn stopping_a_sharded_run_stops_every_shard_and_a_restart_continues_each() {
    let world = World::new(&source());
    many(&world, 40, 4);
    slow(&world, 100);
    let mut j = job(SHARDED);
    j.shards = Some(4);
    world.queue(&j, &Budget::default());
    let mut host = world.host();
    host.slice_ms = 1_500;
    block(host.start(SHARDED)).unwrap();
    let next = block(host.alarm()).unwrap();
    world.clock.0.set(world.clock.0.get().max(next));
    assert_eq!(world.status(SHARDED), Status::Running);
    block(host.stop(SHARDED)).unwrap();
    for s in shard_ids(4) {
        assert!(world.db.stop_asked(&s).unwrap(), "{s}");
        assert_eq!(world.queued_shard(&s).status, "stopping");
    }
    alarms_until_done(&world, &host, SHARDED);
    assert_eq!(world.status(SHARDED), Status::Stopped);
    assert_eq!(world.queued(SHARDED).status, "stopped");
    for s in shard_ids(4) {
        assert_eq!(world.status(&s), Status::Stopped, "{s}");
    }
    let first = verdicts(&world, &shard_ids(4));
    assert!(!first.is_empty() && first.len() < 40, "{}", first.len());

    // The restart the console proposes: the job again, each shard from its checkpoint.
    let resumes: Vec<Continue> = shard_ids(4)
        .iter()
        .map(|s| {
            let key = pigeon_content_manifest::checkpoint_key(s);
            let checkpoint = world
                .content
                .objects
                .borrow()
                .get(&key)
                .map(|o| serde_json::from_slice(&o.bytes).unwrap())
                .unwrap_or_default();
            Continue {
                run: s.clone(),
                checkpoint,
            }
        })
        .collect();
    let mut r = job("run-p-2");
    r.shards = Some(4);
    r.resumes = Some(resumes);
    assert!(r.check().is_empty(), "{}", r.check());
    world.queue(&r, &Budget::default());
    let host = world.host();
    block(host.start("run-p-2")).unwrap();
    alarms_until_done(&world, &host, "run-p-2");
    assert_eq!(world.status("run-p-2"), Status::Done);
    let second: Vec<String> = (0..4).map(|i| format!("run-p-2-s{i}")).collect();
    for s in &second {
        assert_eq!(
            world
                .queued_shard(s)
                .job
                .resume
                .as_ref()
                .map(|r| r.run.as_str()),
            Some(s.replace("run-p-2", SHARDED).as_str())
        );
    }
    let rest = verdicts(&world, &second);
    let mut all: Vec<&String> = first.keys().chain(rest.keys()).collect();
    let n = all.len();
    all.sort();
    all.dedup();
    assert_eq!((all.len(), n), (40, 40), "each key once across both runs");
    world.assert_no_secret();
}

/// The runs of an alarm never hold more than the memory budget, an object of a part or more
/// counting two parts; one object over the budget still goes, alone.
#[test]
fn shards_together_hold_no_more_than_the_memory_budget() {
    let world = World::new(&source());
    for i in 0..30u8 {
        world
            .s3
            .put(&format!("{PREFIX}m{i:02}.bin"), &large(700, i));
    }
    world
        .s3
        .put(&format!("{PREFIX}big-1.bin"), &large(3_000, 101));
    world
        .s3
        .put(&format!("{PREFIX}big-2.bin"), &large(3_000, 102));
    world.s3.page_keys.set(1000);
    slow(&world, 10);
    let mut j = job(SHARDED);
    j.shards = Some(4);
    world.queue(&j, &Budget::default());
    let measure = Cell::new((0, false));
    let mut host = small_parts(&world, &world.scratch);
    host.memory = 2_048;
    host.measure = Some(&measure);
    block(host.start(SHARDED)).unwrap();
    alarms_until_done(&world, &host, SHARDED);
    assert_eq!(world.status(SHARDED), Status::Done);
    let (peak, forced) = measure.get();
    assert!((1_400..=2_048).contains(&peak), "held at most {peak}");
    assert!(!forced);
    let lines = verdicts(&world, &shard_ids(4));
    assert_eq!(lines.len(), 32);
    assert!(lines.values().all(|(v, _)| v == "upload"), "{lines:?}");

    // One run, one object over the budget: it goes alone.
    let lone = World::new(&source());
    lone.s3.put(&format!("{PREFIX}a.bin"), &large(900, 1));
    lone.queue(&job("run-1"), &Budget::default());
    let measure = Cell::new((0, false));
    let mut host = small_parts(&lone, &lone.scratch);
    host.memory = 500;
    host.measure = Some(&measure);
    block(host.start("run-1")).unwrap();
    alarms_until_done(&lone, &host, "run-1");
    assert_eq!(lone.status("run-1"), Status::Done);
    assert!(measure.get().0 > 500 && !measure.get().1);
}

/// V2, as 0.12.2 counts it: a large object is admitted for two chunks or two of its own parts,
/// whichever is more (its first read is a whole chunk), so a budget of two chunks per object
/// moves two at once whether its parts are half a read (8 MiB) or a whole one (16 MiB). And
/// as 0.13.2 runs it: one large object at a time, whatever the budget would allow.
#[test]
fn a_budget_of_four_large_objects_moves_two_at_once_whatever_their_parts() {
    let at_once = |part: u64, large_at_once: u32| {
        let world = World::new(&source());
        for i in 0..16u8 {
            world
                .s3
                .put(&format!("{PREFIX}big-{i:02}.bin"), &large(3_000, i));
        }
        world.s3.page_keys.set(1000);
        slow(&world, 10);
        let mut j = job(SHARDED);
        j.shards = Some(4);
        world.queue(&j, &Budget::default());
        let measure = Cell::new((0, false));
        let mut host = small_parts(&world, &world.scratch);
        host.part_of = match part {
            512 => |_| 512,
            _ => |_| 1024,
        };
        host.memory = 4 * 2 * 512;
        host.large_at_once = large_at_once;
        host.measure = Some(&measure);
        block(host.start(SHARDED)).unwrap();
        alarms_until_done(&world, &host, SHARDED);
        assert_eq!(world.status(SHARDED), Status::Done);
        let lines = verdicts(&world, &shard_ids(4));
        assert_eq!(lines.len(), 16);
        assert!(lines.values().all(|(v, _)| v == "upload"), "{lines:?}");
        let (peak, forced) = measure.get();
        assert!(!forced && peak <= host.memory, "held {peak}");
        peak / (2 * 1024)
    };
    assert_eq!(
        at_once(512, 4),
        2,
        "two large objects in flight at once, not four"
    );
    assert_eq!(at_once(1024, 4), 2);
    assert_eq!(
        at_once(512, together::LARGE_AT_ONCE),
        1,
        "one at a time as the Worker runs"
    );
}

/// Stop now (0.13.2): a sharded run asked to stop, whose shards never end their objects in
/// hand (no alarm runs again), is kept stopped at once by `/halt`, every shard with it, and
/// the restart from their checkpoints imports every key.
#[test]
fn stop_now_ends_a_stopping_run_without_its_objects_in_hand() {
    let world = World::new(&source());
    many(&world, 40, 4);
    slow(&world, 100);
    let mut j = job(SHARDED);
    j.shards = Some(4);
    world.queue(&j, &Budget::default());
    let mut host = world.host();
    host.slice_ms = 1_500;
    block(host.start(SHARDED)).unwrap();
    let next = block(host.alarm()).unwrap();
    world.clock.0.set(world.clock.0.get().max(next));
    block(host.stop(SHARDED)).unwrap();
    for s in shard_ids(4) {
        assert_eq!(world.queued_shard(&s).status, "stopping", "{s}");
    }
    // No alarm: its objects in hand never end. Stop now.
    let said = block(host.halt(SHARDED)).unwrap();
    assert!(said.contains("4 shard(s) stopped now"), "{said}");
    for s in shard_ids(4) {
        assert_eq!(world.status(&s), Status::Stopped, "{s}");
        assert_eq!(world.queued_shard(&s).status, "stopped", "{s}");
    }
    assert_eq!(world.status(SHARDED), Status::Stopped);
    assert_eq!(world.queued(SHARDED).status, "stopped");
    // Nothing held, nothing stepped again.
    assert!(world.scratch.borrow().is_empty());
    let next = block(host.alarm()).unwrap();
    world.clock.0.set(world.clock.0.get().max(next));
    for s in shard_ids(4) {
        assert_eq!(world.status(&s), Status::Stopped, "{s}");
    }
    assert_eq!(
        block(host.halt(SHARDED)).unwrap(),
        format!("run {SHARDED}: 0 shard(s) stopped now")
    );

    // The restart from each shard's checkpoint asks again what was in hand.
    let resumes: Vec<Continue> = shard_ids(4)
        .iter()
        .map(|s| {
            let key = pigeon_content_manifest::checkpoint_key(s);
            let checkpoint = world
                .content
                .objects
                .borrow()
                .get(&key)
                .map(|o| serde_json::from_slice(&o.bytes).unwrap())
                .unwrap_or_default();
            Continue {
                run: s.clone(),
                checkpoint,
            }
        })
        .collect();
    let mut r = job("run-p-2");
    r.shards = Some(4);
    r.resumes = Some(resumes);
    world.queue(&r, &Budget::default());
    let host = world.host();
    block(host.start("run-p-2")).unwrap();
    alarms_until_done(&world, &host, "run-p-2");
    assert_eq!(world.status("run-p-2"), Status::Done);
    let second: Vec<String> = (0..4).map(|i| format!("run-p-2-s{i}")).collect();
    let mut all: Vec<String> = verdicts(&world, &shard_ids(4))
        .into_keys()
        .chain(verdicts(&world, &second).into_keys())
        .collect();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 40, "every key across both runs");
    world.assert_no_secret();
}

/// Two shards staging the same bytes at once: both may decide `upload`, and the second put
/// finds the blob there with the same bytes and is done. One blob, no failure, and the index
/// holds every key.
#[test]
fn shards_staging_the_same_bytes_at_once_keep_one_blob() {
    let world = World::new(&source());
    for i in 0..8 {
        world
            .s3
            .put(&format!("{PREFIX}same-{i}.txt"), b"the same bytes\n");
    }
    world.s3.page_keys.set(1000);
    slow(&world, 50);
    // The bucket answers `head` slowly too, so each shard asks before any has put.
    *world.content.latency.borrow_mut() = world.s3.latency.borrow().clone();
    let mut j = job(SHARDED);
    j.shards = Some(4);
    world.queue(&j, &Budget::default());
    let host = world.host();
    block(host.start(SHARDED)).unwrap();
    alarms_until_done(&world, &host, SHARDED);
    assert_eq!(
        world.status(SHARDED),
        Status::Done,
        "{:?}",
        world.queued(SHARDED).error
    );
    let sha = sha256_hex(b"the same bytes\n");
    let lines = verdicts(&world, &shard_ids(4));
    let same: Vec<&(String, String)> = lines
        .iter()
        .filter(|(k, _)| k.contains("same-"))
        .map(|(_, v)| v)
        .collect();
    assert_eq!(same.len(), 8);
    assert!(
        same.iter()
            .all(|(v, s)| s == &sha && (v == "upload" || v == "duplicate"))
    );
    assert!(
        same.iter().filter(|(v, _)| v == "upload").count() >= 2,
        "at least two shards decided at once: {same:?}"
    );
    assert_eq!(world.content.keys(&blob_key(&sha).unwrap()).len(), 1);
    for s in shard_ids(4) {
        assert_eq!(report(&world, &s)["counters"]["failed"], 0, "{s}");
    }
    let index = world.db.index.borrow();
    assert_eq!(index.values().filter(|k| k.sha256 == sha).count(), 8);
}

/// A shard is admitted only as its approved parent's: a job that is not what the parent's
/// `shards()` gives for its index, a budget past its part, another approval, a parent not
/// kept, or a shard's job approved alone, is refused.
#[test]
fn a_forged_shard_is_refused() {
    let world = World::new(&source());
    many(&world, 4, 1000);
    let mut j = job(SHARDED);
    j.shards = Some(2);
    j.max_writes = Some(4);
    world.queue(
        &j,
        &Budget {
            writes: Some(4),
            bytes: None,
        },
    );
    let host = world.host();
    block(host.start(SHARDED)).unwrap();
    let good = world.queued_shard(&format!("{SHARDED}-s0"));
    assert_eq!(block(host.admit_shard(&good)), Ok(()));
    let refused = |f: &dyn Fn(&mut Queued)| {
        let mut q = good.clone();
        f(&mut q);
        block(host.admit_shard(&q)).is_err()
    };
    assert!(refused(&|q| q.job.max_writes = Some(4)));
    assert!(refused(&|q| q.budget.writes = Some(4)));
    assert!(refused(&|q| {
        if let SourceSpec::S3(s) = &mut q.job.source {
            s.prefix = "other/".into();
        }
    }));
    assert!(refused(&|q| q.job.dry_run = true));
    assert!(refused(&|q| q.approval = "a-2".into()));
    assert!(refused(&|q| q.key = "a-2/v1:d/0".into()));
    assert!(refused(&|q| {
        if let Some(s) = q.job.shard.as_mut() {
            s.index = 1;
        }
    }));
    assert!(refused(&|q| {
        if let Some(s) = q.job.shard.as_mut() {
            s.parent = "run-x".into();
        }
    }));
    // A shard's job kept as a run of its own (as if approved alone) is refused when taken.
    let mut alone = good.job.clone();
    alone.run = "run-z".into();
    world.queue(&alone, &Budget::default());
    let said = block(host.start("run-z")).unwrap();
    assert!(said.contains("refused"), "{said}");
    assert_eq!(world.status("run-z"), Status::Failed);
    // And a shard kept under the parent's name with another job.
    let mut forged = good.clone();
    forged.run = format!("{SHARDED}-s5");
    forged.job.run = forged.run.clone();
    forged.status = "queued".into();
    block(put_json(&world.state, &shard_key(&forged.run), &forged)).unwrap();
    block(host.pick_up()).unwrap();
    assert_eq!(world.status(&forged.run), Status::Failed);
    assert!(
        world
            .content
            .keys(&pigeon_content_manifest::run_prefix(&forged.run))
            .is_empty()
    );
}

// The window (plan.md V1).

/// Every line `run` wrote, as the manifest holds it, without the time it was decided.
fn timeless(world: &World, run: &str) -> Vec<Value> {
    world
        .lines(run)
        .into_iter()
        .map(|l| {
            let mut v = json!(l);
            v.as_object_mut().unwrap().remove("at_ms");
            v
        })
        .collect()
}

/// A run over a page of small objects (some with the same bytes, one empty), the source and
/// the bucket each answering in `ms` of the test clock: its world and its wall time.
fn small_page(window: u32, ms: i64) -> (World, i64) {
    let world = World::new(&source());
    many(&world, 40, 1000);
    world.s3.put(&format!("{PREFIX}040.txt"), b"object 3\n");
    world.s3.put(&format!("{PREFIX}041.txt"), b"");
    slow(&world, ms);
    *world.content.latency.borrow_mut() = world.s3.latency.borrow().clone();
    world.queue(&job("run-1"), &Budget::default());
    let mut host = world.host();
    host.window = window;
    let start = world.clock.0.get();
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    assert_eq!(
        world.status("run-1"),
        Status::Done,
        "{:?}",
        world.queued("run-1").error
    );
    let wall = world.clock.0.get() - start;
    (world, wall)
}

#[test]
fn a_window_of_eight_writes_the_lines_of_one_at_a_time_in_under_a_fifth_of_the_time() {
    let (one, one_wall) = small_page(1, 100);
    let (eight, eight_wall) = small_page(8, 100);
    let lines = timeless(&eight, "run-1");
    assert_eq!(lines.len(), 42);
    assert_eq!(
        lines,
        timeless(&one, "run-1"),
        "the same lines, in the same order"
    );
    let r = report(&eight, "run-1");
    let mut r1 = report(&one, "run-1");
    for k in [
        "started_ms",
        "finished_ms",
        "files_per_s",
        "bytes_per_s",
        "timings",
    ] {
        r1[k] = r[k].clone();
    }
    assert_eq!(r, r1, "the same report but for its times");
    assert_eq!(r["counters"]["duplicates"], 1, "{r}");
    let blobs = |w: &World| -> Vec<(String, Vec<u8>)> {
        w.content
            .keys(pigeon_content::BLOBS)
            .into_iter()
            .map(|k| (k.clone(), w.content.objects.borrow()[&k].bytes.clone()))
            .collect()
    };
    assert_eq!(blobs(&eight), blobs(&one));
    assert_eq!(*eight.db.index.borrow(), *one.db.index.borrow());
    assert!(
        eight_wall * 5 < one_wall,
        "a window of eight took {eight_wall} ms, one at a time {one_wall} ms"
    );
    assert!(eight.scratch.borrow().is_empty(), "nothing is held");
    // Idle time is the wall time with no effect under way (plan.md V0, V1): one at a time,
    // the wall time less the effects' sum; with a window the effects overlap, so their sum
    // passes the time any was under way, and the idle time is still what none was.
    let t1 = one.queued("run-1").timings.expect("timings");
    let t8 = eight.queued("run-1").timings.expect("timings");
    assert_eq!(t1.wall_ms - t1.idle_ms, t1.total_ms(), "{t1:?}");
    // Here the clock moves only while an effect is under way: no idle time, though the
    // effects' sum is several times the wall time.
    assert_eq!(t8.idle_ms, 0, "{t8:?}");
    assert!(t8.total_ms() > 3 * t8.wall_ms, "overlapping: {t8:?}");
    assert!(t8.wall_ms <= u64::try_from(eight_wall).unwrap(), "{t8:?}");
    eight.assert_no_secret();
}

/// Small objects behind a large one that waits for memory are read and written meanwhile:
/// it holds its slot, not the window.
#[test]
fn a_large_object_waiting_for_memory_does_not_stop_the_small_ones_behind_it() {
    let run = |window: u32| {
        let world = World::new(&source());
        for i in 0..6 {
            world
                .s3
                .put(&format!("{PREFIX}a-{i}.txt"), format!("a {i}\n").as_bytes());
        }
        world
            .s3
            .put(&format!("{PREFIX}m-large.bin"), &large(5000, 3));
        for i in 0..12 {
            world.s3.put(
                &format!("{PREFIX}z-{i:02}.txt"),
                format!("z {i}\n").as_bytes(),
            );
        }
        slow(&world, 50);
        *world.content.latency.borrow_mut() = world.s3.latency.borrow().clone();
        world.queue(&job("run-1"), &Budget::default());
        // The z objects staged before the large one's read starts.
        let before: Cell<Option<usize>> = Cell::new(None);
        let staged = Cell::new(0usize);
        let fault = |ask: &Ask| -> Option<Problems> {
            if let Ask::Stage {
                key, member: None, ..
            } = ask
            {
                if key.ends_with("m-large.bin") {
                    before.set(Some(staged.get()));
                } else if key.contains("/z-") {
                    staged.set(staged.get() + 1);
                }
            }
            None
        };
        let measure = Cell::new((0, false));
        let mut host = small_parts(&world, &world.scratch);
        host.window = window;
        // Two parts, and another run holds most of it: the large object waits until nothing
        // else of the alarm can go on, then goes alone (T4's rule); the small ones fit beside.
        host.memory = 2 * 1024;
        world.scratch.borrow_mut().insert(
            held_key("another-run", "x"),
            Staged::Memory {
                from: "x".into(),
                bytes: vec![0; 1500],
                metrics: serde_json::from_value(
                    json!({"size": 1500, "sha256": A, "mime": "application/octet-stream", "kind": "other"}),
                )
                .unwrap(),
            },
        );
        host.fault = Some(&fault);
        host.measure = Some(&measure);
        block(host.start("run-1")).unwrap();
        world.drive(&host, "run-1");
        assert_eq!(world.status("run-1"), Status::Done);
        assert_eq!(report(&world, "run-1")["counters"]["uploaded"], 19);
        (
            timeless(&world, "run-1"),
            before.get().unwrap(),
            measure.get(),
        )
    };
    let (one, one_before, (_, forced)) = run(1);
    assert_eq!(
        one_before, 0,
        "one at a time, the large object is read before the z ones"
    );
    assert!(forced);
    let (eight, eight_before, (_, forced)) = run(8);
    assert_eq!(
        eight_before, 12,
        "every small object behind it was read while it waited"
    );
    assert!(forced);
    assert_eq!(eight, one, "the same lines, in listing order");
}

/// A run recorded by 0.4.2 (one object in hand, `current`, its head pending) resumes under a
/// window of eight: that object goes on alone, then the rest of the page at once.
#[test]
fn a_run_recorded_with_one_object_in_hand_resumes_and_widens() {
    let text = include_str!(
        "../../../../capabilities/buckets/hydrate/fixtures/snapshots/0.4.2/heading.snap"
    );
    let snapshot: pigeon_kit::Snapshot = serde_json::from_str(text).unwrap();
    let job: JobSpec = serde_json::from_value(snapshot.state["job"].clone()).unwrap();
    let SourceSpec::S3(src) = &job.source else {
        panic!()
    };
    let world = World::new(src);
    let p = &src.prefix;
    world.s3.put(&format!("{p}a.txt"), b"hello world\n");
    world.s3.put(&format!("{p}b.txt"), b"foo");
    world.s3.put(&format!("{p}c.txt"), b"hello world\n");
    world.s3.put(&format!("{p}d.txt"), b"foo");
    world.queue(&job, &Budget::default());
    world.db.put_snapshot(&job.run, text).unwrap();
    world.db.put_row(&RunRow::running(&job.run, NOW)).unwrap();
    let host = world.host();
    assert_eq!(host.window, WINDOW);
    world.drive(&host, &job.run);
    assert_eq!(world.status(&job.run), Status::Done);
    let trace = world.trace.borrow();
    let asked: Vec<Vec<String>> = trace
        .iter()
        .filter_map(|(s, _)| s["do"].as_array())
        .map(|es| {
            es.iter()
                .map(|e| {
                    format!(
                        "{} {}",
                        e["effect"].as_str().unwrap_or(""),
                        e["key"].as_str().unwrap_or("")
                    )
                })
                .collect()
        })
        .collect();
    assert!(asked[0][0].starts_with("head blobs/"), "{asked:?}");
    assert!(asked[1][0].starts_with("put "), "{asked:?}");
    assert_eq!(
        asked[2],
        ["b.txt", "c.txt", "d.txt"]
            .map(|k| format!("stage {p}{k}"))
            .to_vec(),
        "the rest at once"
    );
    drop(trace);
    let verdicts: Vec<(String, String)> = world
        .lines(&job.run)
        .iter()
        .map(|l| {
            (
                l.origin.key.trim_start_matches(p.as_str()).to_owned(),
                json!(l.verdict).as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        verdicts,
        [
            ("a.txt", "upload"),
            ("b.txt", "upload"),
            ("c.txt", "duplicate"),
            ("d.txt", "duplicate")
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .to_vec()
    );
    assert!(world.scratch.borrow().is_empty());
}

// Idle time (plan.md V5).

/// The state bucket with each operation taking `ms` of the test clock (none with no latency).
struct SlowState<'a>(&'a Memory, Option<Latency>);

impl SlowState<'_> {
    async fn wait(&self) {
        if let Some(l) = &self.1 {
            l.wait().await;
        }
    }
}

impl Store for SlowState<'_> {
    async fn get(&self, key: &str) -> Result<Option<crate::store::Got>, String> {
        self.wait().await;
        self.0.get(key).await
    }
    async fn has(&self, key: &str) -> Result<bool, String> {
        self.wait().await;
        self.0.has(key).await
    }
    async fn put(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        cache_control: Option<&str>,
    ) -> Result<(), String> {
        self.wait().await;
        self.0.put(key, bytes, content_type, cache_control).await
    }
    async fn put_if(&self, key: &str, bytes: Vec<u8>, etag: &str) -> Result<bool, String> {
        self.wait().await;
        self.0.put_if(key, bytes, etag).await
    }
    async fn delete(&self, key: &str) -> Result<(), String> {
        self.wait().await;
        self.0.delete(key).await
    }
    async fn list(&self, prefix: &str) -> Result<Vec<crate::store::Listed>, String> {
        self.wait().await;
        self.0.list(prefix).await
    }
}

/// A four-shard run of `n` small objects, the source at 100 ms a request and the state bucket
/// at `state_ms` an operation, in slices of `slice_ms`: its wall time, the shards' idle time
/// summed (shard time with no effect under way: V1's windows overlap their effects), the
/// alarms, and the state bucket's operations.
fn idle_of(n: usize, state_ms: i64, slice_ms: i64, keep_slices: u32) -> (i64, u64, usize, usize) {
    let world = World::new(&source());
    many(&world, n, 100);
    slow(&world, 100);
    let lat = Latency {
        clock: world.clock.0.clone(),
        ms: state_ms,
        due: world.s3.latency.borrow().as_ref().unwrap().due.clone(),
    };
    let state = SlowState(&world.state, Some(lat));
    let mut j = job(SHARDED);
    j.shards = Some(4);
    world.queue(&j, &Budget::default());
    let mut host = Host::new(
        SPACE,
        &world.db,
        &state,
        &world.content,
        &world.s3,
        &world.clock,
        &world.scratch,
    );
    host.selected = Some(&world.selected);
    host.content_bucket = Some(CONTENT_BUCKET);
    host.keys = Some(&world.keys);
    host.slice_ms = slice_ms;
    host.keep_slices = keep_slices;
    block(host.start(SHARDED)).unwrap();
    let ops = world.state.asked.borrow().len();
    let start = world.clock.0.get();
    let mut alarms = 0;
    for _ in 0..10_000 {
        let next = block(host.alarm()).unwrap();
        alarms += 1;
        if world.status(SHARDED) != Status::Running {
            break;
        }
        world.clock.0.set(world.clock.0.get().max(next));
    }
    assert_eq!(world.status(SHARDED), Status::Done);
    let wall = world.clock.0.get() - start;
    let t = world.queued(SHARDED).timings.unwrap();
    // The shards' effects overlap (their windows), so their sum passes the shard time, and
    // wall less that sum would say no idle time; the time no effect was under way is some.
    assert!(t.total_ms() > t.wall_ms, "{t:?}");
    assert!(t.idle_ms > 0 && t.idle_ms < t.wall_ms, "{t:?}");
    let ops = world.state.asked.borrow().len() - ops;
    (wall, t.idle_ms, alarms, ops)
}

/// Runs `run` an alarm at a time, `gap` ms apart, until it ends: per alarm, whether its record
/// was kept (its `updated_ms` moved) and whether its snapshot was saved anew.
fn keeps(
    world: &World,
    host: &Host<'_, MemDb, Memory, MemContent, FakeS3, TestClock>,
    run: &str,
    gap: i64,
) -> Vec<(bool, bool)> {
    let mut out = Vec::new();
    for _ in 0..500 {
        let (was, snap) = (
            world.queued(run).updated_ms,
            world.db.snapshot(run).unwrap(),
        );
        let next = block(host.alarm()).unwrap();
        out.push((
            world.queued(run).updated_ms != was,
            world.db.snapshot(run).unwrap() != snap,
        ));
        if world.status(run) != Status::Running {
            return out;
        }
        world.clock.0.set(world.clock.0.get().max(next) + gap);
    }
    panic!("run {run} did not end");
}

/// A running run's record is kept with its figures at its first slice, then every
/// `keep_slices` slices or [`KEEP_MS`], whichever is first, and at once when it ends; its
/// snapshot is saved at every slice (plan.md V5).
#[test]
fn a_running_run_s_record_is_kept_every_few_slices_and_its_end_at_once() {
    let world = World::new(&source());
    filled(&world);
    world.clock.1.set(3);
    world.queue(&job("run-1"), &Budget::default());
    let scratch = Scratch::default();
    let mut host = small_parts(&world, &scratch);
    host.slice_effects = 1;
    assert_eq!(host.keep_slices, KEEP_SLICES);
    block(host.start("run-1")).unwrap();
    let got = keeps(&world, &host, "run-1", 0);
    let last = got.len() - 1;
    assert!(last > 3 * KEEP_SLICES as usize, "{} alarms", got.len());
    for (i, (kept, saved)) in got.iter().enumerate() {
        assert!(saved, "the snapshot is saved at slice {i}");
        let want = i == last || i % KEEP_SLICES as usize == 0;
        assert_eq!(*kept, want, "slice {i} of {}", got.len());
    }
    let q = world.queued("run-1");
    assert_eq!(q.status, "done");
    assert_eq!(q.progress.unwrap().done, 7, "its end's figures");
    // A minute between slices: kept at each, however many slices it waits for.
    let world = World::new(&source());
    filled(&world);
    world.clock.1.set(3);
    world.queue(&job("run-1"), &Budget::default());
    let mut host = small_parts(&world, &scratch);
    host.slice_effects = 1;
    host.keep_slices = u32::MAX;
    block(host.start("run-1")).unwrap();
    let got = keeps(&world, &host, "run-1", KEEP_MS);
    assert!(got.iter().all(|(kept, _)| *kept), "{got:?}");
    assert_eq!(world.status("run-1"), Status::Done);
}

/// A row an earlier Worker kept (runtime 0.10.0, without `kept_ms` or `unkept`) reads, and the
/// run it holds is resumed from its snapshot and its record kept at its next slice.
#[test]
fn a_row_kept_before_the_cadence_resumes_and_keeps_its_record() {
    let world = World::new(&source());
    filled(&world);
    world.clock.1.set(3);
    world.queue(&job("run-1"), &Budget::default());
    let scratch = Scratch::default();
    let mut host = small_parts(&world, &scratch);
    host.slice_effects = 1;
    block(host.start("run-1")).unwrap();
    for _ in 0..2 {
        block(host.alarm()).unwrap();
    }
    // As 0.10.0 wrote it: the fields it had, none of V5's.
    let mut row = serde_json::to_value(world.db.row("run-1").unwrap().unwrap()).unwrap();
    let m = row.as_object_mut().unwrap();
    m.remove("kept_ms");
    m.remove("unkept");
    let old: RunRow = serde_json::from_value(json!({
        "run": "run-1",
        "status": "running",
        "updated_ms": m["updated_ms"],
        "answer": null,
        "wake_ms": null,
        "etag": m.get("etag").cloned().unwrap_or(Value::Null),
        "error": null,
        "restart": false,
    }))
    .unwrap();
    assert_eq!((old.kept_ms, old.unkept), (None, 0));
    world.db.put_row(&old).unwrap();
    let was = world.queued("run-1").updated_ms;
    block(host.alarm()).unwrap();
    assert_ne!(
        world.queued("run-1").updated_ms,
        was,
        "kept at its next slice"
    );
    world.drive(&host, "run-1");
    assert_eq!(world.status("run-1"), Status::Done);
    assert_eq!(world.queued("run-1").progress.unwrap().done, 7);
}

/// Four shards over 800 small objects, the state bucket 50 ms an operation: keeping the
/// records every few slices (and summing the parent's only then, from the records just
/// kept) cuts the state bucket's operations by more than a third, and the shards' idle time
/// and the run's wall time with them (plan.md V5).
#[test]
fn keeping_records_every_few_slices_cuts_the_state_bucket_s_share_of_the_wall_time() {
    let (wall_1, idle_1, alarms_1, ops_1) = idle_of(800, 50, 2_000, 1);
    let (wall_3, idle_3, alarms_3, ops_3) = idle_of(800, 50, 2_000, KEEP_SLICES);
    eprintln!(
        "every slice: {wall_1} ms, idle {idle_1} ms, {ops_1} state ops in {alarms_1} alarms; \
         every {KEEP_SLICES}: {wall_3} ms, idle {idle_3} ms, {ops_3} state ops in {alarms_3} alarms",
    );
    assert!(ops_3 * 3 < ops_1 * 2, "{ops_3} against {ops_1}");
    assert!(wall_3 < wall_1, "{wall_3} ms against {wall_1} ms");
    assert!(idle_3 < idle_1, "{idle_3} ms against {idle_1} ms");
}

/// A scan (plan.md V0) lists the source under its prefix and nothing else: no object read,
/// looked up, staged or written, no manifest line; its record and report hold the count, the
/// bytes, the sizes and the top-level prefixes, the shared read its counts alone, and a run of
/// the same source then shows its time left.
#[test]
fn a_scan_lists_the_source_reads_nothing_and_gives_a_run_of_it_its_time_left() {
    use pigeon_web_console::host::imports as view;
    let world = World::new(&source());
    filled(&world);
    let mut j = job("scan-1");
    j.scan = true;
    world.queue(&j, &Budget::default());
    let host = world.host();
    block(host.start("scan-1")).unwrap();
    world.drive(&host, "scan-1");
    assert_eq!(
        world.status("scan-1"),
        Status::Done,
        "{:?}",
        world.queued("scan-1").error
    );
    assert_eq!(world.s3.gets.get(), 0, "no object read");
    assert!(world.db.index.borrow().is_empty(), "nothing indexed");
    let keys: Vec<String> = world.content.objects.borrow().keys().cloned().collect();
    assert!(
        keys.iter()
            .all(|k| k.starts_with("ingest/runs/scan-1/") && !k.contains("/manifest/")),
        "{keys:?}"
    );
    let q = world.queued("scan-1");
    let scan = q.scan.clone().expect("the record keeps the scan");
    assert_eq!((scan.objects, scan.bytes), (7, SOURCE_BYTES));
    assert_eq!(scan.sizes[0].objects, 7);
    assert_eq!(scan.prefixes[""].objects, 6);
    assert_eq!(scan.prefixes["d/"].objects, 1);
    let r = report(&world, "scan-1");
    assert_eq!(r["scan"]["objects"], 7, "{r}");
    let t = q.timings.clone().expect("timed");
    assert!(
        t.effects.keys().all(|k| k == "list" || k == "record"),
        "{t:?}"
    );
    // Shared: counts, never a prefix's name.
    let shared = view::shared::shared_run(&view::row(crate::console::runs::head(&q), None, None));
    assert!(shared.scan.as_ref().is_some_and(|s| s.prefixes.is_empty()));
    assert!(!serde_json::to_string(&shared).unwrap().contains("d/"));
    // A run of the same source, moving: its time left from the scan and its pace.
    let mut running = world.queued("scan-1");
    running.run = "run-2".into();
    running.job.scan = false;
    running.job.run = "run-2".into();
    running.status = "running".into();
    running.scan = None;
    running.queued_ms += 1;
    let mut pace = Timings {
        objects: 3,
        objects_per_s: 1.0,
        ..Timings::default()
    };
    pace.add("stage", 3_000, 30);
    running.timings = Some(pace);
    let kept = [
        crate::console::runs::head(&q),
        crate::console::runs::head(&running),
    ];
    let mut row = view::row(crate::console::runs::head(&running), None, None);
    view::with_eta(&mut row, &kept);
    assert_eq!(
        row.eta_s,
        Some(4),
        "four small objects left at one a second"
    );
    // A scan is refused with shards, so it is never split.
    let mut sharded = job("scan-2");
    sharded.scan = true;
    sharded.shards = Some(2);
    assert!(!sharded.check().is_empty());
}

// Release 0.13.3: fixes found live on 0.13.2 (plan.md V9 to V12).

/// V9: the isolate lost after a manifest part was written and before the slice saved its
/// snapshot (the scratch dropped and the snapshot and rows put back as they were), twice: the
/// resumed run decides those objects again, otherwise (the index holds them now), finds the
/// part there with the same keys, keeps its lines and ends `done`, each key once in the
/// manifest, its index and counters those of a run with no loss.
#[test]
fn a_part_written_before_a_lost_isolate_is_kept_and_the_run_ends_as_with_no_loss() {
    let whole = World::new(&source());
    filled(&whole);
    whole.queue(&job("run-1"), &Budget::default());
    let host = small_parts(&whole, &whole.scratch);
    block(host.start("run-1")).unwrap();
    whole.drive(&host, "run-1");
    assert_eq!(whole.status("run-1"), Status::Done);

    let lost = World::new(&source());
    filled(&lost);
    lost.queue(&job("run-1"), &Budget::default());
    block(small_parts(&lost, &lost.scratch).start("run-1")).unwrap();
    let parts = |w: &World| {
        w.content
            .keys(&format!(
                "{}manifest/",
                pigeon_content_manifest::run_prefix("run-1")
            ))
            .len()
    };
    // The run as its last snapshot after a part was kept: where a lost isolate resumes it,
    // with every object decided since (and the part they were written in) to decide again.
    let kept = |w: &World| (w.db.rows.borrow().clone(), w.db.snaps.borrow().clone());
    let mut last = kept(&lost);
    let mut losses = 0;
    for _ in 0..500 {
        if lost.status("run-1") != Status::Running {
            break;
        }
        let before = parts(&lost);
        let scratch = Scratch::default();
        let mut host = small_parts(&lost, &scratch);
        host.slice_effects = 1;
        let next = block(host.alarm()).unwrap();
        if parts(&lost) > before {
            if losses < 2 {
                let (rows, snaps) = last.clone();
                *lost.db.rows.borrow_mut() = rows;
                *lost.db.snaps.borrow_mut() = snaps;
                losses += 1;
                // Later, so each line decided again has other bytes.
                lost.clock.advance(1000);
                continue;
            }
            last = kept(&lost);
        }
        lost.clock.0.set(lost.clock.0.get().max(next));
    }
    assert_eq!(losses, 2);
    assert_eq!(
        lost.status("run-1"),
        Status::Done,
        "{:?}",
        lost.queued("run-1").error
    );
    let lines = verdicts(&lost, &["run-1".into()]);
    assert_eq!(lines, verdicts(&whole, &["run-1".into()]));
    assert_eq!(lines.len(), 7);
    assert_eq!(*lost.db.index.borrow(), *whole.db.index.borrow());
    assert_eq!(
        report(&lost, "run-1")["counters"],
        report(&whole, "run-1")["counters"]
    );
    lost.assert_no_secret();
}

/// V9: a part already there with other keys is still another writer's.
#[test]
fn a_part_there_with_other_keys_is_still_a_conflict() {
    let world = World::new(&source());
    filled(&world);
    world.queue(&job("run-1"), &Budget::default());
    let host = small_parts(&world, &world.scratch);
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    let prefix = format!("{}manifest/", pigeon_content_manifest::run_prefix("run-1"));
    let keys = world.content.keys(&prefix);
    assert!(keys.len() >= 2, "{keys:?}");
    let other = world.content.objects.borrow()[&keys[1]].bytes.clone();
    let e = block(host.write(
        &job("run-1"),
        &keys[0],
        std::str::from_utf8(&other).unwrap(),
    ))
    .unwrap_err();
    assert!(e.to_string().contains("another part is at"), "{e}");
    assert!(host.there.borrow().is_empty());
}

/// V10: one shard of four with ten objects whose batch is over half the alarm's subrequests
/// (stepped alone, `deferred`, by each alarm that steps it), three of small objects: every
/// shard's record is kept at least once in every three alarms, and the run ends `done`.
#[test]
fn a_run_stepped_alone_gives_way_so_no_shard_stands_still() {
    let world = World::new(&source());
    let (mut big, mut small) = (0, [0u32; 4]);
    for i in 0..10_000u32 {
        let key = format!("{PREFIX}{i:04}.bin");
        let shard = pigeon_buckets_hydrate::shard_of(&key, 4) as usize;
        if shard == 0 && big < 10 {
            world.s3.put(&key, &large(5000, i as u8));
            big += 1;
        } else if shard > 0 && small[shard] < 6 {
            world.s3.put(&key, format!("small {i}\n").as_bytes());
            small[shard] += 1;
        }
        if big == 10 && small[1..].iter().all(|n| *n == 6) {
            break;
        }
    }
    let mut j = job(SHARDED);
    j.shards = Some(4);
    world.queue(&j, &Budget::default());
    let mut host = small_parts(&world, &world.scratch);
    // A large object's stage (24) or put (36) is over half of these.
    host.subrequests = 40;
    host.keep_slices = 1;
    block(host.start(SHARDED)).unwrap();
    let ids = shard_ids(4);
    let mut waited: BTreeMap<String, u32> = BTreeMap::new();
    let mut alone = 0;
    let mut alarms = 0;
    while world.status(SHARDED) == Status::Running {
        let before: Vec<Option<i64>> = ids
            .iter()
            .map(|id| world.queued_shard(id).updated_ms)
            .collect();
        world.clock.advance(1000);
        let next = block(host.alarm()).unwrap();
        alarms += 1;
        assert!(alarms < 500, "the run did not end");
        let mut stepped = 0;
        for (id, b) in ids.iter().zip(before) {
            let q = world.queued_shard(id);
            let n = waited.entry(id.clone()).or_default();
            if q.status != "running" || q.updated_ms != b {
                *n = 0;
                stepped += 1;
            } else {
                *n += 1;
                assert!(*n < 3, "{id} was not kept in 3 alarms (alarm {alarms})");
            }
        }
        if stepped == 1 {
            alone += 1;
        }
        world.clock.0.set(world.clock.0.get().max(next));
    }
    assert_eq!(world.status(SHARDED), Status::Done);
    assert!(alone > 0, "shard 0 went alone");
    assert_eq!(verdicts(&world, &ids).len(), 28);
    assert!(
        world
            .db
            .rows()
            .unwrap()
            .iter()
            .all(|r| r.alone_ms.is_none() || r.status != Status::Running)
    );
}

/// The source's requests for ranges of `key`, by the offset each starts at.
fn ranges_of(world: &World, key: &str) -> Vec<u64> {
    let path = format!("/{}", key.replace('/', "%2F"));
    world
        .s3
        .sent
        .borrow()
        .iter()
        .filter(|r| decode(&r.url).contains(key) || r.url.contains(&path))
        .filter_map(|r| r.headers.iter().find(|(k, _)| k == "range"))
        .filter_map(|(_, v)| {
            v.trim_start_matches("bytes=")
                .split('-')
                .next()?
                .parse()
                .ok()
        })
        .collect()
}

/// V6 (once V11's `too_slow`): a source this slow (each request ten seconds, so a part every
/// ten seconds) stages an object of a hundred parts over many slices, each turn giving the
/// slice back at its end; the object is staged and put whole, each part read once (but the
/// one held past a turn's end), and the run ends with nothing failed and nothing left staged.
#[test]
fn an_object_too_slow_for_an_alarm_goes_on_across_alarms() {
    let world = World::new(&source());
    let big = format!("{PREFIX}big.bin");
    let bytes = large(100 * 512, 3);
    world.s3.put(&big, &bytes);
    world.s3.put(&format!("{PREFIX}small.txt"), b"small\n");
    slow(&world, 10_000);
    world.queue(&job("run-1"), &Budget::default());
    let host = small_parts(&world, &world.scratch);
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    assert_eq!(world.status("run-1"), Status::Done);
    let r = report(&world, "run-1");
    assert_eq!(r["counters"]["failed"], 0, "{r}");
    assert_eq!(r["counters"]["uploaded"], 2, "{r}");
    let blob = blob_key(&sha256_hex(&bytes)).unwrap();
    assert_eq!(world.content.objects.borrow()[&blob].bytes, bytes);
    let reads = ranges_of(&world, &big);
    assert!((100..=120).contains(&reads.len()), "{} reads", reads.len());
    // Its time is the sum of its turns: about a thousand seconds at a part every ten.
    let t = &r["timings"]["effects"]["stage_large"];
    assert!(t["ms"].as_u64().unwrap() >= 900_000, "{t}");
    assert!(world.content.keys(STAGE).is_empty());
    assert!(world.content.uploads.borrow().is_empty());
    assert!(
        world
            .db
            .partials
            .borrow()
            .keys()
            .all(|(run, _)| run == ALARM_STAGE),
        "only the alarm's stage is kept"
    );
}

/// V11: a range that fails twice (`500`) and then answers is read again in place, paused a
/// quarter of a second then five: the object is staged and put without starting again. (A
/// `503 SlowDown` was so before 0.21.10; a throttle now goes back to the run, below.)
#[test]
fn a_range_failing_twice_is_read_again_in_place() {
    let world = World::new(&source());
    let key = format!("{PREFIX}e.bin");
    let bytes = large(3 * 1024, 5);
    world.s3.put(&key, &bytes);
    world.s3.flaky.borrow_mut().insert(2048, 2);
    world.queue(&job("run-1"), &Budget::default());
    let host = small_parts(&world, &world.scratch);
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    assert_eq!(world.status("run-1"), Status::Done);
    assert_eq!(report(&world, "run-1")["counters"]["uploaded"], 1);
    assert_eq!(*world.s3.pauses.borrow(), vec![250, 5000]);
    let reads = ranges_of(&world, &key);
    assert_eq!(reads.iter().filter(|a| **a == 0).count(), 1, "{reads:?}");
    assert_eq!(reads.iter().filter(|a| **a == 2048).count(), 3, "{reads:?}");
    let o = world.content.objects.borrow()[&blob_key(&sha256_hex(&bytes)).unwrap()].clone();
    assert_eq!(o.bytes, bytes);
}

/// 0.21.10: a range of a large object throttled (`503 SlowDown`) twice is not read again in
/// place: the stage gives the throttle back to the run, keeping what it read, and the run
/// waits it out by an alarm; the object goes on from where it was, never failed.
#[test]
fn a_throttled_range_goes_back_to_the_run_and_the_stage_goes_on() {
    let world = World::new(&source());
    let key = format!("{PREFIX}e.bin");
    let bytes = large(3 * 1024, 5);
    world.s3.put(&key, &bytes);
    world.s3.slow_down.borrow_mut().insert(2048, 2);
    world.queue(&job("run-1"), &Budget::default());
    let host = small_parts(&world, &world.scratch);
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    assert_eq!(world.status("run-1"), Status::Done);
    let r = report(&world, "run-1");
    assert_eq!(r["counters"]["uploaded"], 1, "{r}");
    assert_eq!(r["counters"]["failed"], 0, "{r}");
    assert_eq!(r["timings"]["throttled"], 2, "{r}");
    assert!(
        world.s3.pauses.borrow().is_empty(),
        "no wait in the isolate"
    );
    let reads = ranges_of(&world, &key);
    assert_eq!(reads.iter().filter(|a| **a == 0).count(), 1, "{reads:?}");
    assert_eq!(reads.iter().filter(|a| **a == 2048).count(), 3, "{reads:?}");
    let o = world.content.objects.borrow()[&blob_key(&sha256_hex(&bytes)).unwrap()].clone();
    assert_eq!(o.bytes, bytes);
}

/// Steps `run` by its alarms until it ends: each wait between them longer than a second (a
/// `sleep` the run asked, which ended its slice and set the alarm).
fn alarm_waits<O: Objects, I: Imported>(
    world: &World,
    host: &Host<'_, MemDb, Memory, MemContent, FakeS3, TestClock, O, I>,
    run: &str,
) -> Vec<i64> {
    let mut waits = Vec::new();
    for _ in 0..1000 {
        let next = block(host.alarm()).unwrap();
        let now = world.clock.0.get();
        if !matches!(world.status(run), Status::Running) {
            return waits;
        }
        assert_eq!(
            world.db.row(run).unwrap().unwrap().wake_ms.is_some(),
            next > now
        );
        if next > now + 1000 {
            waits.push(next - now);
        }
        world.clock.0.set(now.max(next));
    }
    panic!("run {run} did not end");
}

/// 0.21.10: an object whose reads B2 answers `503 SlowDown` four times, then reads: each
/// throttle is waited out by an alarm (its slice ended, its wake time set, no wait in the
/// isolate), at least its `Retry-After`; the object is uploaded, not failed, and the
/// throttles counted apart in the run's record and its status line.
#[test]
fn a_throttled_source_is_waited_out_by_alarms_and_never_failed() {
    let world = World::new(&source());
    let key = format!("{PREFIX}t.txt");
    world.s3.put(&key, b"read once the source lets us");
    world.s3.slow_down.borrow_mut().insert(0, 4);
    *world.s3.retry_after.borrow_mut() = Some("30".into());
    world.queue(&job("run-1"), &Budget::default());
    let host = small_parts(&world, &world.scratch);
    block(host.start("run-1")).unwrap();
    let waits = alarm_waits(&world, &host, "run-1");
    assert_eq!(world.status("run-1"), Status::Done);
    assert_eq!(waits.len(), 4, "{waits:?}");
    assert!(
        waits.iter().all(|w| (29_000..=120_000).contains(w)),
        "{waits:?}"
    );
    assert!(world.s3.pauses.borrow().is_empty());
    let r = report(&world, "run-1");
    assert_eq!(r["counters"]["uploaded"], 1, "{r}");
    assert_eq!(r["counters"]["failed"], 0, "{r}");
    let t = world.queued("run-1").timings.expect("timings kept");
    assert_eq!(t.throttled, 4);
    assert!(t.throttle_ms >= 4 * 30_000, "{t:?}");
    assert_eq!(t.problems.get("buckets.s3.slow_down"), Some(&4));
    let text = pigeon_web_console::host::imports::retries_text(&t).unwrap();
    assert!(text.contains("throttled 4 times"), "{text}");
    assert!(text.contains("SlowDown"), "{text}");
}

/// A `Retry-After` past five minutes is waited five minutes.
#[test]
fn a_long_retry_after_is_capped() {
    let world = World::new(&source());
    world.s3.put(&format!("{PREFIX}t.txt"), b"later");
    world.s3.slow_down.borrow_mut().insert(0, 1);
    *world.s3.retry_after.borrow_mut() = Some("3600".into());
    world.queue(&job("run-1"), &Budget::default());
    let host = small_parts(&world, &world.scratch);
    block(host.start("run-1")).unwrap();
    let waits = alarm_waits(&world, &host, "run-1");
    assert_eq!(world.status("run-1"), Status::Done);
    assert_eq!(waits.len(), 1, "{waits:?}");
    assert!((299_000..=300_000).contains(&waits[0]), "{waits:?}");
}

/// A source that never stops throttling: each object is recorded failed after its tries
/// (`ATTEMPTS × THROTTLE_TRIES` throttles), the run slowed to its pace, and it ends done.
#[test]
fn an_object_throttled_without_end_is_recorded_failed() {
    let world = World::new(&source());
    for (k, b) in [("a", "one"), ("b", "two"), ("c", "three")] {
        world.s3.put(&format!("{PREFIX}{k}.txt"), b.as_bytes());
    }
    // Every object's read throttled (the fake throttles by offset): all three end failed.
    world.s3.slow_down.borrow_mut().insert(0, u32::MAX);
    world.queue(&job("run-1"), &Budget::default());
    let host = small_parts(&world, &world.scratch);
    block(host.start("run-1")).unwrap();
    let waits = alarm_waits(&world, &host, "run-1");
    assert_eq!(world.status("run-1"), Status::Done);
    let r = report(&world, "run-1");
    assert_eq!(r["counters"]["failed"], 3, "{r}");
    let throttled = r["timings"]["throttled"].as_u64().unwrap();
    assert_eq!(
        throttled,
        3 * u64::from(pigeon_buckets_hydrate::ATTEMPTS * pigeon_buckets_hydrate::THROTTLE_TRIES),
        "{r}"
    );
    assert!(!waits.is_empty());
    assert!(r["timings"]["pace_ms"].as_u64().unwrap() > 0, "{r}");
    assert!(world.s3.pauses.borrow().is_empty());
}

/// V12: an alarm begun and dropped (its isolate lost, waiting on the source): the next one
/// notes `buckets.hydrate.alarm_lost` on the run it steps, with when the lost one began, and
/// the run's record carries it at once; an alarm that ended notes nothing more.
#[test]
fn an_alarm_that_never_ended_is_noted_on_the_runs_the_next_one_steps() {
    let world = World::new(&source());
    filled(&world);
    world.queue(&job("run-1"), &Budget::default());
    let host = small_parts(&world, &world.scratch);
    block(host.start("run-1")).unwrap();
    slow(&world, 100);
    let begun = world.clock.0.get();
    assert!(host.alarm().now_or_never().is_none(), "lost while it waits");
    *world.s3.latency.borrow_mut() = None;
    world.clock.advance(60_000);
    let scratch = Scratch::default();
    let host = small_parts(&world, &scratch);
    block(host.alarm()).unwrap();
    let code = "buckets.hydrate.alarm_lost";
    let t = world.queued("run-1").timings.expect("timings kept");
    assert_eq!(t.problems.get(code), Some(&1), "{t:?}");
    let s = begun.rem_euclid(86_400_000) / 1000;
    assert_eq!(
        t.messages[code],
        format!(
            "an alarm begun at {:02}:{:02}:{:02} UTC never ended",
            s / 3600,
            s / 60 % 60,
            s % 60
        )
    );
    world.drive(&host, "run-1");
    assert_eq!(world.status("run-1"), Status::Done);
    let t = world.queued("run-1").timings.unwrap();
    assert_eq!(t.problems.get(code), Some(&1), "noted once");
    // And the run's view says so, with the time.
    let text = pigeon_web_console::host::imports::retries_text(&t).unwrap();
    assert!(text.contains("never ended"), "{text}");
}

// Large objects across alarms (plan.md V6).

/// A host whose object of a part or more is read 128 bytes first, in parts of 64.
fn tiny<'a>(
    world: &'a World,
    scratch: &'a Scratch,
) -> Host<'a, MemDb, Memory, MemContent, FakeS3, TestClock> {
    let mut h = world.host_with(scratch);
    h.chunk = 128;
    h.part_of = |_| 64;
    h
}

/// V6: an object of 20 GiB, which is 2,560 parts of 8 MiB, here 2,560 parts of 64 bytes, is
/// staged and put over many alarms, each in an isolate of its own (nothing held from the
/// last), each turn of 48 parts; its stage and its blob's upload are each started once and
/// gone on with, and its SHA-256 and BLAKE3, kept as midstates between alarms, are those of
/// the bytes hashed in one pass.
#[test]
fn a_20_gib_object_goes_on_across_alarms_and_lost_isolates_to_the_hashes_of_one_pass() {
    let world = World::new(&source());
    let key = format!("{PREFIX}huge.bin");
    let bytes = large(2560 * 64, 6);
    world.s3.put(&key, &bytes);
    world.queue(&job("run-1"), &Budget::default());
    block(tiny(&world, &world.scratch).start("run-1")).unwrap();
    let mut alarms = 0;
    for _ in 0..1000 {
        let scratch = Scratch::default();
        let host = tiny(&world, &scratch);
        let next = block(host.alarm()).unwrap();
        alarms += 1;
        if world.status("run-1") != Status::Running {
            break;
        }
        world.clock.0.set(world.clock.0.get().max(next));
    }
    assert_eq!(
        world.status("run-1"),
        Status::Done,
        "{:?}",
        world.queued("run-1")
    );
    // 54 turns to stage it and 54 to put it, the put begun in the stage's last alarm.
    assert!(alarms >= 100, "{alarms} alarms");
    let sha = sha256_hex(&bytes);
    let mut b3 = pigeon_content::Blake3::new();
    b3.update(&bytes);
    let blob = blob_key(&sha).unwrap();
    let o = world.content.objects.borrow()[&blob].clone();
    assert_eq!(o.bytes, bytes);
    assert_eq!(o.sha256.as_deref(), Some(sha.as_str()));
    assert_eq!(o.blake3.as_deref(), Some(b3.hex().as_str()));
    assert_eq!(world.content.serial.get(), 2, "one stage, one blob upload");
    assert_eq!(world.content.completed.borrow()[1].1.len(), 2560);
    let r = report(&world, "run-1");
    assert_eq!(r["counters"]["uploaded"], 1, "{r}");
    assert_eq!(r["counters"]["failed"], 0, "{r}");
    assert!(world.content.keys(STAGE).is_empty());
    assert!(world.content.uploads.borrow().is_empty());
    assert!(
        world
            .db
            .partials
            .borrow()
            .keys()
            .all(|(run, _)| run == ALARM_STAGE),
        "only the alarm's stage is kept"
    );
    assert!(world.db.parts.borrow().is_empty());
}

// An imported bucket's objects (plan.md S2).

const IMPORTED: &str = "example-imported";

/// The space's imported bucket in memory: each object with its ETag. A copy pipes into the
/// content bucket, its SHA-256 checked as R2 checks it; each read, copy and piped part counted.
struct FakeR2<'w> {
    content: &'w MemContent,
    objects: RefCell<BTreeMap<String, (Vec<u8>, String)>>,
    reads: Cell<u32>,
    copies: Cell<u32>,
    piped: Cell<u32>,
}

impl<'w> FakeR2<'w> {
    fn new(content: &'w MemContent) -> FakeR2<'w> {
        FakeR2 {
            content,
            objects: RefCell::default(),
            reads: Cell::new(0),
            copies: Cell::new(0),
            piped: Cell::new(0),
        }
    }

    fn put(&self, key: &str, bytes: &[u8]) {
        let etag = sha256_hex(bytes)[..32].to_owned();
        self.objects
            .borrow_mut()
            .insert(key.into(), (bytes.to_vec(), etag));
    }

    fn at(&self, key: &str, etag: Option<&str>) -> Result<(Vec<u8>, String), String> {
        let o = self.objects.borrow();
        let (b, e) = o.get(key).ok_or("NoSuchKey")?;
        if etag.is_some_and(|want| want != e) {
            return Err("PreconditionFailed".into());
        }
        Ok((b.clone(), e.clone()))
    }
}

impl Imported for FakeR2<'_> {
    fn has(&self, bucket: &str) -> bool {
        bucket == IMPORTED
    }

    async fn list(
        &self,
        bucket: &str,
        prefix: &str,
        after: Option<&str>,
        cursor: Option<&str>,
        max: u32,
    ) -> Result<(Vec<Object>, Option<String>), String> {
        assert_eq!(bucket, IMPORTED);
        let from = cursor.or(after);
        let objects: Vec<Object> = self
            .objects
            .borrow()
            .iter()
            .filter(|(k, _)| k.starts_with(prefix) && from.is_none_or(|f| k.as_str() > f))
            .take(max as usize)
            .map(|(k, (b, e))| Object {
                key: k.clone(),
                size: b.len() as u64,
                etag: e.clone(),
                last_modified: "2026-12-01T00:00:00.000Z".into(),
            })
            .collect();
        let next = (objects.len() == max as usize).then(|| objects.last().unwrap().key.clone());
        Ok((objects, next))
    }

    async fn read(
        &self,
        _: &str,
        key: &str,
        etag: Option<&str>,
        offset: u64,
        length: u64,
    ) -> Result<Option<(Vec<u8>, String)>, String> {
        self.reads.set(self.reads.get() + 1);
        let (b, e) = self.at(key, etag)?;
        if offset > 0 && offset >= b.len() as u64 {
            return Ok(None);
        }
        let to = (offset + length).min(b.len() as u64) as usize;
        Ok(Some((b[offset as usize..to].to_vec(), e)))
    }

    async fn copy(
        &self,
        _: &str,
        key: &str,
        etag: &str,
        to: &str,
        content_type: &str,
        sha256: &str,
        blake3: Option<&str>,
    ) -> Result<bool, String> {
        self.copies.set(self.copies.get() + 1);
        let (b, _) = self.at(key, Some(etag))?;
        self.content
            .create(to, b, content_type, Some(sha256), blake3)
            .await
    }

    async fn copy_part(
        &self,
        _: &str,
        key: &str,
        etag: &str,
        offset: u64,
        length: u64,
        to: &str,
        upload: &str,
        number: u16,
    ) -> Result<String, String> {
        self.piped.set(self.piped.get() + 1);
        let (b, _) = self.at(key, Some(etag))?;
        let end = (offset + length).min(b.len() as u64) as usize;
        self.content
            .upload_part(to, upload, number, b[offset as usize..end].to_vec())
            .await
    }
}

/// [`job`], reading the imported bucket.
fn r2_job(run: &str) -> JobSpec {
    let mut j = job(run);
    j.source = SourceSpec::R2(R2Source {
        account: format!("r2:{SPACE}"),
        bucket: IMPORTED.into(),
        prefix: PREFIX.into(),
    });
    j
}

/// S2: a run reading an imported bucket hashes each object once through the binding and
/// writes its blob with no stage: a small one from memory, a larger one piped whole (R2
/// checking its SHA-256), one past the largest whole put piped in parts, over several turns
/// (V6). Nothing is written under the stage's prefix, and the S3 source is never asked.
/// A space that binds no imported bucket refuses the job.
#[test]
fn an_imported_bucket_s_objects_are_piped_into_blobs_without_a_stage() {
    let mut world = World::new(&source());
    world
        .selected
        .options
        .insert("imported".into(), json!(IMPORTED));
    let r2 = FakeR2::new(&world.content);
    let small = b"small\n".to_vec();
    let mid = large(3 * 1024, 4);
    let big = large(10 * 1024, 5);
    r2.put(&format!("{PREFIX}a.txt"), &small);
    r2.put(&format!("{PREFIX}b.bin"), &mid);
    r2.put(&format!("{PREFIX}c.bin"), &big);
    r2.put("other/d.txt", b"not taken");
    assert!(world.host().admit(&r2_job("run-1")).is_err(), "not bound");
    world.queue(&r2_job("run-1"), &Budget::default());
    let mut host = small_parts(&world, &world.scratch).with(None::<&NoObjects>, Some(&r2));
    host.pipe_whole_max = 4096;
    host.pipe_part = 1024;
    host.parts_per_turn = 3;
    assert_eq!(host.admit(&r2_job("run-1")), Ok(()));
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    assert_eq!(
        world.status("run-1"),
        Status::Done,
        "{:?}",
        world.queued("run-1")
    );
    let r = report(&world, "run-1");
    assert_eq!(r["counters"]["uploaded"], 3, "{r}");
    assert_eq!(r["counters"]["failed"], 0, "{r}");
    for bytes in [&small, &mid, &big] {
        let sha = sha256_hex(bytes);
        let mut b3 = pigeon_content::Blake3::new();
        b3.update(bytes);
        let o = world.content.objects.borrow()[&blob_key(&sha).unwrap()].clone();
        assert_eq!(&o.bytes, bytes);
        assert_eq!(o.sha256.as_deref(), Some(sha.as_str()));
        assert_eq!(o.blake3.as_deref(), Some(b3.hex().as_str()));
    }
    assert_eq!(r2.copies.get(), 1, "the middle one piped whole");
    assert_eq!(r2.piped.get(), 10, "the large one in ten parts");
    let completed = world.content.completed.borrow().clone();
    assert_eq!(completed.len(), 1, "{completed:?}");
    assert_eq!(completed[0].1, vec![1024; 10]);
    assert_eq!(world.content.serial.get(), 1, "no stage");
    assert!(world.content.keys(STAGE).is_empty());
    assert!(
        world.s3.sent.borrow().is_empty(),
        "the S3 source never asked"
    );
    assert!(
        world
            .db
            .partials
            .borrow()
            .keys()
            .all(|(run, _)| run == ALARM_STAGE),
        "only the alarm's stage is kept"
    );
}

// Shards in objects of their own (plan.md V3).

/// The orders the space's object gives the shards' objects, and the space's index, which
/// each shard's reads and keeps through it.
struct FakeObjects<'w> {
    space: &'w MemDb,
    orders: RefCell<Vec<(String, String)>>,
}

impl Objects for FakeObjects<'_> {
    async fn shard(&self, run: &str, path: &str) -> Result<String, String> {
        self.orders.borrow_mut().push((run.into(), path.into()));
        Ok("told".into())
    }

    async fn space(&self, path: &str, body: &Value) -> Result<Value, String> {
        answer_space(self.space, path, body)
    }
}

/// A shard's object: its own SQLite and isolate.
#[derive(Default)]
struct ShardObject {
    db: MemDb,
    scratch: Scratch,
}

type Apart<'a> =
    Host<'a, MemDb, Memory, MemContent, FakeS3, TestClock, FakeObjects<'a>, NoImported>;

impl World {
    /// The host of a shard's object, as an order marks it.
    fn shard_host<'a>(&'a self, o: &'a ShardObject, objects: &'a FakeObjects<'a>) -> Apart<'a> {
        o.db.mark_shard_object().unwrap();
        self.host_on(&o.db, &o.scratch)
            .with(Some(objects), None::<&NoImported>)
    }

    /// Gives each order the space's object gave to its shard's object.
    fn deliver<'a>(
        &'a self,
        objects: &'a FakeObjects<'a>,
        shards: &'a BTreeMap<String, ShardObject>,
    ) -> Vec<(String, String)> {
        let orders = std::mem::take(&mut *objects.orders.borrow_mut());
        for (run, path) in &orders {
            let host = self.shard_host(&shards[run], objects);
            match path.as_str() {
                "/start" => block(host.start(run)).map(|_| ()).unwrap(),
                "/stop" => block(host.stop(run)).map(|_| ()).unwrap(),
                "/halt" => block(host.halt(run)).map(|_| ()).unwrap(),
                _ => {}
            }
        }
        orders
    }
}

fn shard_objects(n: u32) -> BTreeMap<String, ShardObject> {
    shard_ids(n)
        .into_iter()
        .map(|s| (s, ShardObject::default()))
        .collect()
}

/// V3: a run of 32 shards (the most since 0.16.0) is split by the space's object, each shard
/// taken and stepped in an object of its own (its own SQLite: one row, its own), the index
/// read and kept in the space's (so it holds every key), and the run's record summed from the
/// shards' records by the space's object: done.
#[test]
fn thirty_two_shards_each_step_in_an_object_of_their_own() {
    let world = World::new(&source());
    many(&world, 64, 1000);
    let mut j = job(SHARDED);
    j.shards = Some(32);
    world.queue(&j, &Budget::default());
    let objects = FakeObjects {
        space: &world.db,
        orders: RefCell::default(),
    };
    let space = world.host().with(Some(&objects), None::<&NoImported>);
    block(space.start(SHARDED)).unwrap();
    let row = world.db.row(SHARDED).unwrap().unwrap();
    assert!(row.apart);
    assert_eq!(world.db.rows().unwrap().len(), 1, "no shard steps here");
    let shards = shard_objects(32);
    let orders = world.deliver(&objects, &shards);
    assert_eq!(orders.len(), 32);
    assert!(orders.iter().all(|(_, p)| p == "/start"));
    for (id, o) in &shards {
        let host = world.shard_host(o, &objects);
        for _ in 0..100 {
            let next = block(host.alarm()).unwrap();
            if o.db.row(id).unwrap().unwrap().status != Status::Running {
                break;
            }
            world.clock.0.set(world.clock.0.get().max(next));
        }
        let rows = o.db.rows().unwrap();
        assert_eq!(rows.len(), 1, "{id}");
        assert_eq!((&rows[0].run, rows[0].status), (id, Status::Done));
        assert!(
            o.db.index.borrow().is_empty(),
            "{id}: the index is the space's"
        );
    }
    block(space.alarm()).unwrap();
    assert_eq!(world.status(SHARDED), Status::Done);
    assert_eq!(world.queued(SHARDED).status, "done");
    assert_eq!(world.queued(SHARDED).progress.unwrap().done, 64);
    assert_eq!(verdicts(&world, &shard_ids(32)).len(), 64);
    assert_eq!(world.db.index.borrow().len(), 64);
}

/// 0.17.15: a split run whose space object's alarm never comes once its shards are stepping
/// (seen live on 0.17.14: the run stood `running`, 0 objects, until a Stop) is summed by the
/// executor's watch (`/wake`, [`Host::watch_apart`]) and ends `done` once its shards have.
#[test]
fn a_split_run_is_summed_and_ends_on_the_watch_without_its_alarm() {
    let world = World::new(&source());
    many(&world, 24, 1000);
    let mut j = job(SHARDED);
    j.shards = Some(4);
    world.queue(&j, &Budget::default());
    let objects = FakeObjects {
        space: &world.db,
        orders: RefCell::default(),
    };
    let space = world.host().with(Some(&objects), None::<&NoImported>);
    block(space.start(SHARDED)).unwrap();
    let shards = shard_objects(4);
    world.deliver(&objects, &shards);
    for (id, o) in &shards {
        let host = world.shard_host(o, &objects);
        for _ in 0..100 {
            let next = block(host.alarm()).unwrap();
            if o.db.row(id).unwrap().unwrap().status != Status::Running {
                break;
            }
            world.clock.0.set(world.clock.0.get().max(next));
        }
        assert_eq!(o.db.row(id).unwrap().unwrap().status, Status::Done, "{id}");
    }
    assert_eq!(
        world.queued(SHARDED).status,
        "running",
        "no alarm has summed it"
    );
    assert_eq!(block(space.watch_apart()).unwrap(), 1);
    assert_eq!(world.status(SHARDED), Status::Done);
    assert_eq!(world.queued(SHARDED).status, "done");
    assert_eq!(world.queued(SHARDED).progress.unwrap().done, 24);
    assert_eq!(
        block(space.watch_apart()).unwrap(),
        0,
        "an ended run is not watched"
    );
}

/// V3: Stop, Stop now and the watch reach each shard's object: the space's alarm wakes each
/// running shard's (and asks again what a record says); Stop asks each to stop after the
/// object in hand; Stop now ends each now; the run's record is then stopped. A run split
/// before 0.16.0 (its shards in the space's object) still steps there.
#[test]
fn stop_stop_now_and_the_watch_reach_each_shard_s_object() {
    let world = World::new(&source());
    many(&world, 40, 4);
    slow(&world, 100);
    let mut j = job(SHARDED);
    j.shards = Some(4);
    world.queue(&j, &Budget::default());
    let objects = FakeObjects {
        space: &world.db,
        orders: RefCell::default(),
    };
    let mut space = world.host().with(Some(&objects), None::<&NoImported>);
    space.slice_ms = 1_500;
    block(space.start(SHARDED)).unwrap();
    let shards = shard_objects(4);
    world.deliver(&objects, &shards);
    for o in shards.values() {
        let mut host = world.shard_host(o, &objects);
        host.slice_ms = 1_500;
        block(host.alarm()).unwrap();
    }
    let now = world.clock.0.get();
    let next = block(space.alarm()).unwrap();
    assert!(next <= now + APART_WATCH_MS);
    let woken = world.deliver(&objects, &shards);
    assert_eq!(woken.len(), 4);
    assert!(woken.iter().all(|(_, p)| p == "/wake"), "{woken:?}");

    block(space.stop(SHARDED)).unwrap();
    let stops = world.deliver(&objects, &shards);
    assert!(stops.iter().all(|(_, p)| p == "/stop"), "{stops:?}");
    for (id, o) in &shards {
        assert!(o.db.stop_asked(id).unwrap(), "{id}");
        assert_eq!(world.queued_shard(id).status, "stopping");
    }
    block(space.halt(SHARDED)).unwrap();
    let halts = world.deliver(&objects, &shards);
    assert_eq!(halts.iter().filter(|(_, p)| p == "/halt").count(), 4);
    for (id, o) in &shards {
        assert_eq!(
            o.db.row(id).unwrap().unwrap().status,
            Status::Stopped,
            "{id}"
        );
    }
    block(space.alarm()).unwrap();
    assert_eq!(world.status(SHARDED), Status::Stopped);
    assert_eq!(world.queued(SHARDED).status, "stopped");

    // Split before 0.16.0: its shards are rows of the space's object, stepped there.
    let old = World::new(&source());
    many(&old, 12, 4);
    old.queue(&j, &Budget::default());
    block(old.host().start(SHARDED)).unwrap();
    assert!(!old.db.row(SHARDED).unwrap().unwrap().apart);
    let objects = FakeObjects {
        space: &old.db,
        orders: RefCell::default(),
    };
    let space = old.host().with(Some(&objects), None::<&NoImported>);
    old.drive(&space, SHARDED);
    assert_eq!(old.status(SHARDED), Status::Done);
    assert!(objects.orders.borrow().is_empty());
}

/// 0.21.0: a run writes its tree beside each manifest part, and an approved tree written
/// later from those parts, a few at an alarm, is the same, byte for byte.
#[test]
fn a_run_writes_its_tree_and_a_tree_written_later_is_the_same() {
    use crate::console::writes::tree_task_key;
    use crate::console::writes::tree_write::TreeTask;
    let world = World::new(&source());
    filled(&world);
    world.s3.page_keys.set(1);
    world.queue(&job("run-1"), &Budget::default());
    let host = small_parts(&world, &world.scratch);
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    assert_eq!(world.status("run-1"), Status::Done);
    let parts = world.content.keys("ingest/runs/run-1/manifest/");
    let trees = world.content.keys("trees/run-1/");
    assert!(parts.len() >= 3, "{parts:?}");
    assert_eq!(
        trees.len(),
        parts.len(),
        "a tree part beside each manifest part"
    );
    let written: BTreeMap<String, Vec<u8>> = trees
        .iter()
        .map(|k| (k.clone(), world.content.objects.borrow()[k].bytes.clone()))
        .collect();
    let csv = String::from_utf8(written.values().next().unwrap().clone()).unwrap();
    assert!(csv.starts_with(pigeon_content_browse::TREE_HEADER), "{csv}");
    assert!(csv.contains("blobs/sha256/"), "{csv}");
    // Gone, then written again by an approved tree.
    for k in &trees {
        block(world.content.delete(k)).unwrap();
    }
    let task = |run: &str| TreeTask {
        run: run.into(),
        proposal: "p-2".into(),
        approval: "a-2".into(),
        key: "a-2/v1:t/0".into(),
        approved_by: "owner".into(),
        queued_ms: NOW,
        status: "queued".into(),
        next: 0,
        parts: 0,
        updated_ms: None,
        error: None,
    };
    for run in ["run-1", "run-none"] {
        block(put_json(&world.state, &tree_task_key(run), &task(run))).unwrap();
    }
    block(host.tree("run-1")).unwrap();
    let mut alarms = 0;
    loop {
        block(host.alarm()).unwrap();
        alarms += 1;
        let t = block(get_json::<_, TreeTask>(
            &world.state,
            &tree_task_key("run-1"),
        ))
        .unwrap()
        .unwrap()
        .0;
        if !t.under_way() {
            assert_eq!(t.status, "done");
            assert_eq!(t.parts, parts.len() as u64);
            break;
        }
        assert!(alarms < 50);
    }
    let again: BTreeMap<String, Vec<u8>> = world
        .content
        .keys("trees/run-1/")
        .iter()
        .map(|k| (k.clone(), world.content.objects.borrow()[k].bytes.clone()))
        .collect();
    assert_eq!(again, written, "the same tree, byte for byte");
    assert_eq!(world.content.keys("ingest/runs/run-1/manifest/"), parts);
    let none = block(get_json::<_, TreeTask>(
        &world.state,
        &tree_task_key("run-none"),
    ))
    .unwrap()
    .unwrap()
    .0;
    assert_eq!(none.status, "failed");
    assert!(world.content.keys("trees/run-none/").is_empty());
}

#[test]
fn a_tree_part_not_written_is_kept_on_the_task_and_tried_again() {
    use crate::console::writes::tree_task_key;
    use crate::console::writes::tree_write::TreeTask;
    let world = World::new(&source());
    filled(&world);
    world.s3.page_keys.set(1);
    world.queue(&job("run-1"), &Budget::default());
    let host = small_parts(&world, &world.scratch);
    block(host.start("run-1")).unwrap();
    world.drive(&host, "run-1");
    let parts = world.content.keys("ingest/runs/run-1/manifest/");
    for k in world.content.keys("trees/run-1/") {
        block(world.content.delete(&k)).unwrap();
    }
    let task = TreeTask {
        run: "run-1".into(),
        proposal: "p-2".into(),
        approval: "a-2".into(),
        key: "a-2/v1:t/0".into(),
        approved_by: "owner".into(),
        queued_ms: NOW,
        status: "queued".into(),
        next: 0,
        parts: 0,
        updated_ms: None,
        error: None,
    };
    block(put_json(&world.state, &tree_task_key("run-1"), &task)).unwrap();
    let kept = || {
        block(get_json::<_, TreeTask>(
            &world.state,
            &tree_task_key("run-1"),
        ))
        .unwrap()
        .unwrap()
        .0
    };
    *world.content.fail_put.borrow_mut() = Some("trees/".into());
    block(host.tree("run-1")).unwrap();
    block(host.alarm()).unwrap();
    let t = kept();
    assert_eq!((t.status.as_str(), t.parts, t.next), ("running", 0, 0));
    let why = t.error.unwrap_or_default();
    assert!(
        why.contains("not written") && why.contains("refused"),
        "{why}"
    );
    assert!(world.content.keys("trees/run-1/").is_empty());
    // The bucket takes it again: the same part first, then the rest; the error is gone.
    *world.content.fail_put.borrow_mut() = None;
    for _ in 0..50 {
        block(host.alarm()).unwrap();
        if !kept().under_way() {
            break;
        }
    }
    let t = kept();
    assert_eq!(t.status, "done");
    assert_eq!(t.parts, parts.len() as u64);
    assert_eq!(t.error, None);
    // 0.21.3: an alarm that ends has reached its last stage, kept in the object's storage.
    assert_eq!(
        world
            .db
            .partial(ALARM_STAGE, ALARM_STAGE)
            .unwrap()
            .as_deref(),
        Some("watch_apart")
    );
    assert_eq!(world.content.keys("trees/run-1/").len(), parts.len());
}

/// 0.21.11 (`pigeon hydrate start --only-over-mib`): an approved start with `only_over` is
/// accepted as the console checks a start, split with it into every shard (each in an object
/// of its own), and its shards take only the objects larger than it: the small ones are passed
/// over unlisted. A restart's job is the run's, `only_over` and all.
#[test]
fn a_sharded_run_with_only_over_takes_only_the_large_objects() {
    let world = World::new(&source());
    many(&world, 20, 6);
    let big: Vec<String> = (0..8)
        .map(|i| {
            let key = format!("{PREFIX}big{i}.bin");
            world.s3.put(&key, &large(1500 + i, i as u8));
            key
        })
        .collect();
    let mut j = job(SHARDED);
    j.shards = Some(4);
    j.only_over = Some(1000);
    // As the console takes the approved subject (`import_start::check`).
    let subject = pigeon_runtime_transport::imports::start_subject(&j).unwrap();
    let checked = crate::console::writes::import_start::check(SPACE, &subject).unwrap();
    assert_eq!(checked.only_over, Some(1000));
    world.queue(&j, &Budget::default());
    let objects = FakeObjects {
        space: &world.db,
        orders: RefCell::default(),
    };
    let space = world.host().with(Some(&objects), None::<&NoImported>);
    block(space.start(SHARDED)).unwrap();
    let shards = shard_objects(4);
    world.deliver(&objects, &shards);
    for (id, o) in &shards {
        assert_eq!(world.queued_shard(id).job.only_over, Some(1000), "{id}");
        let host = world.shard_host(o, &objects);
        for _ in 0..100 {
            let next = block(host.alarm()).unwrap();
            if o.db.row(id).unwrap().unwrap().status != Status::Running {
                break;
            }
            world.clock.0.set(world.clock.0.get().max(next));
        }
        assert_eq!(o.db.row(id).unwrap().unwrap().status, Status::Done, "{id}");
    }
    block(space.alarm()).unwrap();
    assert_eq!(world.status(SHARDED), Status::Done);
    let lines = verdicts(&world, &shard_ids(4));
    let keys: Vec<&String> = lines.keys().collect();
    let want: Vec<&String> = big.iter().collect();
    assert_eq!(keys, want, "only the large objects");
    assert!(lines.values().all(|(v, _)| v == "upload"), "{lines:?}");
}

// Alarms lost and shards that stand still (0.21.11).

/// The object's alarm, as Durable Object storage keeps it: the platform clears it when it
/// runs the alarm ([`FakeAlarms::fire`]).
#[derive(Default)]
struct FakeAlarms(Cell<Option<i64>>);

impl FakeAlarms {
    /// The alarm runs: cleared, as Cloudflare clears one it runs.
    fn fire(&self) -> Option<i64> {
        self.0.take()
    }
}

impl super::ports::Alarms for FakeAlarms {
    async fn get(&self) -> Result<Option<i64>, String> {
        Ok(self.0.get())
    }

    async fn set(&self, at_ms: i64) -> Result<(), String> {
        self.0.set(Some(at_ms));
        Ok(())
    }

    async fn delete(&self) -> Result<(), String> {
        self.0.set(None);
        Ok(())
    }
}

/// A shard's alarm whose isolate is lost mid-slice (after the platform cleared the alarm that
/// ran it, before the slice set the next: seen live, five shards of sixteen stood `running`
/// for fourteen hours) leaves its watchdog set, so the object wakes again; that alarm notes
/// the loss, steps the run narrow (one object in hand) for a while, and the run ends as one
/// never lost. An alarm that ends replaces the watchdog with its next wake.
#[test]
fn a_shard_whose_slice_dies_is_woken_again_by_its_watchdog() {
    let world = World::new(&source());
    many(&world, 30, 6);
    world.queue(&job("run-1"), &Budget::default());
    let alarms = FakeAlarms::default();
    let guard = AlarmGuard::default();
    let trace = Trace::default();
    let mut host = world.host();
    host.trace = Some(&trace);
    host.slice_effects = 4;
    block(host.start("run-1")).unwrap();
    alarms.0.set(Some(world.clock.0.get()));
    // The first alarm steps a slice and ends: its next wake set, no watchdog left.
    let at = alarms.fire().unwrap();
    world.clock.0.set(at);
    let next = block(watched(&alarms, &guard, at, async {
        Some(host.alarm().await.unwrap())
    }))
    .unwrap();
    assert_eq!(alarms.0.get(), next);
    assert_eq!(world.status("run-1"), Status::Running);
    assert!(
        next.unwrap() < at + WATCHDOG_MS,
        "the slice's own next wake"
    );
    // The next is lost mid-slice: its future dropped, as an isolate lost for memory is.
    slow(&world, 100);
    let at = alarms.fire().unwrap().max(world.clock.0.get());
    world.clock.0.set(at);
    let dies = watched(&alarms, &guard, at, async {
        Some(host.alarm().await.unwrap())
    });
    assert!(dies.now_or_never().is_none(), "lost while it waits");
    assert_eq!(
        alarms.0.get(),
        Some(at + WATCHDOG_MS),
        "its watchdog stays set: the object wakes again"
    );
    // The watchdog's alarm, in a new isolate: the loss noted, the run stepped narrow.
    *world.s3.latency.borrow_mut() = None;
    let scratch = Scratch::default();
    let mut host = world.host_with(&scratch);
    let trace = Trace::default();
    host.trace = Some(&trace);
    host.slice_effects = 4;
    let at = alarms.fire().unwrap();
    world.clock.0.set(at);
    let next = block(watched(&alarms, &guard, at, async {
        Some(host.alarm().await.unwrap())
    }))
    .unwrap();
    assert_eq!(alarms.0.get(), next);
    let t = world.queued("run-1").timings.unwrap();
    assert_eq!(t.problems.get("buckets.hydrate.alarm_lost"), Some(&1));
    let until: i64 = world
        .db
        .partial(ALARM_STAGE, NARROW_SLOT)
        .unwrap()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(until, at + NARROW_MS);
    // To its end, as a run never lost.
    for _ in 0..200 {
        if world.status("run-1") != Status::Running {
            break;
        }
        let at = alarms.fire().expect("an alarm is always set while it runs");
        world.clock.0.set(world.clock.0.get().max(at));
        let now = world.clock.0.get();
        block(watched(&alarms, &guard, now, async {
            Some(host.alarm().await.unwrap())
        }))
        .unwrap();
    }
    assert_eq!(world.status("run-1"), Status::Done);
    assert_eq!(verdicts(&world, &["run-1".to_owned()]).len(), 30);
    // Narrow: once the objects in hand when it was lost are done, one object's stage at a
    // time (the window of eight asked five at once before).
    let stages: Vec<usize> = trace
        .borrow()
        .iter()
        .map(|(step, _)| {
            step["do"]
                .to_string()
                .matches("\"effect\":\"stage\"")
                .count()
        })
        .collect();
    let wide = stages.iter().rposition(|n| *n > 1).unwrap_or(0);
    assert!(wide <= 8, "{stages:?}");
    assert!(
        stages[wide + 1..].iter().filter(|n| **n == 1).count() >= 15,
        "{stages:?}"
    );
    // Past `NARROW_MS` the runs are stepped as wide as before.
    world.clock.advance(NARROW_MS);
    assert!(!host.narrowed(false, world.clock.0.get()));
}

/// An alarm while another is under way in the isolate (a wake, the watchdog, an order set it
/// meanwhile) runs no slice and leaves the alarm to the one under way; one begun longer ago
/// than an alarm may last is taken as gone, and one that ended or was dropped lets go.
#[test]
fn an_alarm_never_runs_a_slice_while_another_is_under_way() {
    let alarms = FakeAlarms::default();
    let guard = AlarmGuard::default();
    let ran = Cell::new(0u32);
    let mut under_way = Box::pin(watched(&alarms, &guard, NOW, async {
        ran.set(ran.get() + 1);
        std::future::pending::<()>().await;
        Some(NOW + 1_000)
    }));
    assert!((&mut under_way).now_or_never().is_none());
    assert_eq!(ran.get(), 1);
    assert_eq!(alarms.0.get(), Some(NOW + WATCHDOG_MS));
    let second = block(watched(&alarms, &guard, NOW + 10, async {
        ran.set(ran.get() + 1);
        Some(NOW + 2)
    }))
    .unwrap();
    assert_eq!((second, ran.get()), (None, 1), "no second slice");
    assert_eq!(alarms.0.get(), Some(NOW + WATCHDOG_MS), "left as it was");
    // One begun an alarm's lifetime ago is gone.
    let late = NOW + ALARM_GUARD_MS;
    let third = block(watched(&alarms, &guard, late, async {
        ran.set(ran.get() + 1);
        Some(late + 5)
    }))
    .unwrap();
    assert_eq!((third, ran.get()), (Some(late + 5), 2));
    // Dropped (its isolate's future gone): the guard is let go.
    drop(under_way);
    let fourth = block(watched(&alarms, &guard, NOW + 20, async {
        ran.set(ran.get() + 1);
        None
    }))
    .unwrap();
    assert_eq!((fourth, ran.get()), (None, 3));
    assert_eq!(alarms.0.get(), None, "no wake: no alarm");
}

/// 0.21.11: the space's object pokes a running shard whose record has stood still for
/// `STALE_MS` (`/poke`, not `/wake`); a shard whose row ended while its record still says
/// `running` (its isolate lost between the two) has its record kept again from its row, and
/// the split run then ends; a shard still moving is only woken.
#[test]
fn the_space_s_object_pokes_a_shard_that_stands_still() {
    let world = World::new(&source());
    many(&world, 24, 1000);
    let mut j = job(SHARDED);
    j.shards = Some(2);
    world.queue(&j, &Budget::default());
    let objects = FakeObjects {
        space: &world.db,
        orders: RefCell::default(),
    };
    let space = world.host().with(Some(&objects), None::<&NoImported>);
    block(space.start(SHARDED)).unwrap();
    let shards = shard_objects(2);
    world.deliver(&objects, &shards);
    let ids = shard_ids(2);
    let (lost, moving) = (&ids[0], &ids[1]);
    // Shard 0 ends, but its record is put back as it was before (`running`): its isolate
    // lost after its row was kept done and before its record was.
    let before = block(get_json::<_, Queued>(&world.state, &shard_key(lost)))
        .unwrap()
        .unwrap()
        .0;
    let host = world.shard_host(&shards[lost], &objects);
    for _ in 0..100 {
        let next = block(host.alarm()).unwrap();
        if shards[lost].db.row(lost).unwrap().unwrap().status != Status::Running {
            break;
        }
        world.clock.0.set(world.clock.0.get().max(next));
    }
    assert_eq!(
        shards[lost].db.row(lost).unwrap().unwrap().status,
        Status::Done
    );
    block(put_json(&world.state, &shard_key(lost), &before)).unwrap();
    // Within `STALE_MS`: both woken as before.
    block(space.watch_apart()).unwrap();
    let orders = std::mem::take(&mut *objects.orders.borrow_mut());
    assert!(orders.iter().all(|(_, p)| p == "/wake"), "{orders:?}");
    // Shard 1 keeps moving (its record kept now); shard 0's record stands still.
    world.clock.advance(STALE_MS);
    let mut q = world.queued_shard(moving);
    q.updated_ms = Some(world.clock.0.get());
    block(put_json(&world.state, &shard_key(moving), &q)).unwrap();
    block(space.watch_apart()).unwrap();
    let orders = std::mem::take(&mut *objects.orders.borrow_mut());
    assert!(
        orders.contains(&(lost.clone(), "/poke".into())),
        "{orders:?}"
    );
    assert!(
        orders.contains(&(moving.clone(), "/wake".into())),
        "{orders:?}"
    );
    // The poke keeps its record again from its row; the run is summed with it.
    let said = block(host.poked(lost)).unwrap();
    assert!(said.contains("kept again"), "{said}");
    assert_eq!(world.queued_shard(lost).status, "done");
    assert_eq!(
        block(host.poked(lost)).unwrap(),
        format!("run {lost} is done"),
        "once"
    );
    let other = world.shard_host(&shards[moving], &objects);
    assert!(
        block(other.poked(moving))
            .unwrap()
            .contains("its alarm set")
    );
    let empty = ShardObject::default();
    let none = world.shard_host(&empty, &objects);
    assert!(block(none.poked(moving)).unwrap().contains("not taken"));
    for _ in 0..100 {
        let next = block(other.alarm()).unwrap();
        if shards[moving].db.row(moving).unwrap().unwrap().status != Status::Running {
            break;
        }
        world.clock.0.set(world.clock.0.get().max(next));
    }
    block(space.watch_apart()).unwrap();
    assert_eq!(world.queued(SHARDED).status, "done");
    assert_eq!(verdicts(&world, &ids).len(), 24);
}
