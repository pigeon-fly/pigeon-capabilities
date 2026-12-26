//! The local importer on fakes: an S3 server in memory (the source bucket and R2's content
//! bucket both, signed requests checked), temporary folders, and a clock that moves only when
//! told.
//! Every `buckets.hydrate` transcript replays through the host; a folder is imported end to end;
//! a run cut dead after any number of batches resumes with no object recorded or written
//! twice; Ctrl-C (and a stop file) stops it cleanly and `--resume` continues it; a pigeon
//! upgraded within the pin resumes and one outside it refuses; a second run records every
//! object unchanged; blobs carry their BLAKE3 (another at the key is a conflict) and texts their
//! SimHash; a zip's members are lines and blobs of their own, a zip held whole is reopened, and
//! a run killed mid-walk resumes without writing a member twice; and no secret is in any file
//! kept.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use pigeon_buckets::{Keys, Object};
use pigeon_buckets_hydrate::{Ask, Budget, DestSpec, Import, JobSpec, SourceSpec};
use pigeon_content::{Known, Verdict, blob_key};
use pigeon_content_manifest::ManifestLine;
use pigeon_kit::fixtures::{Transcript, contains};
use pigeon_kit::{Env, Problems, Requirement, Run, Snapshot};
use serde_json::{Map, Value, json};

use super::command::{continue_run, job_of, new_record, new_run_id, source_of, status};
use super::folder::{self, Folder};
use super::ports::{Answer, Clock, Http, Index as _};
use super::s3::{Bucket, R2, R2_REGION, completion_xml, upload_id};
use super::state::{IndexFile, RunDir, space_dir, state_dir, watch_eof};
use super::*;

const SPACE: &str = "home-a";
const CONTENT_BUCKET: &str = "example-backup-bucket";
const SOURCE_BUCKET: &str = "example-source-bucket";
const DEST_ENDPOINT: &str = "https://00000000000000000000000000000001.r2.cloudflarestorage.com";
const NOW: i64 = 1_796_378_400_000;
const R2_KEY_ID: &str = "R2EXAMPLEKEYID000001";
const R2_SECRET: &str = "example-r2-secret-never-stored";
const SOURCE_KEY_ID: &str = "AKEXAMPLEKEYID000001";
const SOURCE_SECRET: &str = "example-source-secret-never-stored";
const A: &str = "a948904f2f0f479b8f8197694b30184b0d2ed1c1cd2a1ec0fb85d299a192a447";
const B: &str = "2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae";
const PREFIX: &str = "example/takeout-2025-12-29/";

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(f)
}

// The fakes.

#[derive(Clone, Debug, PartialEq)]
struct Obj {
    bytes: Vec<u8>,
    sha256: Option<String>,
    blake3: Option<String>,
    etag: String,
}

/// A multipart upload: bucket, key, its sha256 and blake3 metadata, parts.
type Upload = (
    String,
    String,
    (Option<String>, Option<String>),
    BTreeMap<u16, Vec<u8>>,
);

/// A listing page, scripted: the token it answers, its objects, and the next token.
type Page = (Option<String>, Vec<Object>, Option<String>);

/// An S3-compatible server in memory, path-style, for every bucket: the source's and R2's.
#[derive(Default)]
struct FakeNet {
    /// By bucket, then key.
    objects: RefCell<BTreeMap<String, BTreeMap<String, Obj>>>,
    uploads: RefCell<BTreeMap<String, Upload>>,
    serial: Cell<u32>,
    /// Pages a transcript lists, in place of the source's own listing.
    pages: RefCell<Vec<Page>>,
    page_keys: Cell<usize>,
    /// Objects written create-only (a single put or a completion), by `bucket/key`.
    created: RefCell<BTreeMap<String, usize>>,
    /// Ranged reads of the source, by key.
    gets: RefCell<BTreeMap<String, usize>>,
    /// Every request, as sent.
    sent: RefCell<Vec<String>>,
    /// Answers 501 to a conditional completion, as a bucket without the condition there.
    no_completion_condition: Cell<bool>,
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

fn answer(status: u16, body: &[u8]) -> Answer {
    Answer {
        status,
        headers: Vec::new(),
        body: body.to_vec(),
    }
}

fn error(status: u16, code: &str) -> Answer {
    answer(
        status,
        format!("<Error><Code>{code}</Code></Error>").as_bytes(),
    )
}

impl FakeNet {
    fn new() -> FakeNet {
        let n = FakeNet::default();
        n.page_keys.set(1000);
        n
    }

    fn put_source(&self, key: &str, bytes: &[u8]) {
        let etag = format!("etag-{}", &sha256_hex(bytes)[..8]);
        self.objects
            .borrow_mut()
            .entry(SOURCE_BUCKET.into())
            .or_default()
            .insert(
                key.into(),
                Obj {
                    bytes: bytes.to_vec(),
                    sha256: None,
                    blake3: None,
                    etag,
                },
            );
    }

    fn dest(&self) -> BTreeMap<String, Obj> {
        self.objects
            .borrow()
            .get(CONTENT_BUCKET)
            .cloned()
            .unwrap_or_default()
    }

    fn dest_keys(&self, prefix: &str) -> Vec<String> {
        self.dest()
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect()
    }

    fn json(&self, key: &str) -> Value {
        let d = self.dest();
        let o = d.get(key).unwrap_or_else(|| panic!("{key} is not there"));
        serde_json::from_slice(&o.bytes).unwrap()
    }

    fn lines(&self, run: &str) -> Vec<ManifestLine> {
        let prefix = format!("{}manifest/", pigeon_content_manifest::run_prefix(run));
        let d = self.dest();
        self.dest_keys(&prefix)
            .iter()
            .flat_map(|k| {
                pigeon_content_manifest::parse(std::str::from_utf8(&d[k].bytes).unwrap()).unwrap()
            })
            .collect()
    }

    fn list(&self, bucket: &str, query: &BTreeMap<String, String>) -> Answer {
        let token = query.get("continuation-token").cloned();
        let pages = self.pages.borrow();
        if !pages.is_empty() {
            let Some((_, objects, next)) = pages.iter().find(|p| p.0 == token) else {
                return error(400, "InvalidToken");
            };
            return answer(200, list_xml(objects, next.as_deref()).as_bytes());
        }
        let prefix = query.get("prefix").cloned().unwrap_or_default();
        let after = token
            .as_deref()
            .map(|t| t.trim_start_matches("after:").to_owned())
            .or_else(|| query.get("start-after").cloned());
        let max: usize = query["max-keys"].parse().unwrap();
        let max = max.min(self.page_keys.get().max(1));
        let objects = self.objects.borrow();
        let all: Vec<Object> = objects
            .get(bucket)
            .map(|b| {
                b.iter()
                    .filter(|(k, _)| k.starts_with(&prefix))
                    .filter(|(k, _)| after.as_deref().is_none_or(|a| k.as_str() > a))
                    .map(|(k, o)| Object {
                        key: k.clone(),
                        size: o.bytes.len() as u64,
                        etag: o.etag.clone(),
                        last_modified: "2025-12-29T10:00:00Z".into(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let page: Vec<Object> = all.iter().take(max).cloned().collect();
        let next = (all.len() > max).then(|| format!("after:{}", page.last().unwrap().key));
        answer(200, list_xml(&page, next.as_deref()).as_bytes())
    }

    fn serve(
        &self,
        method: &str,
        bucket: &str,
        key: &str,
        query: &BTreeMap<String, String>,
        headers: &BTreeMap<String, String>,
        body: Vec<u8>,
    ) -> Answer {
        let id = format!("{bucket}/{key}");
        let exists = self
            .objects
            .borrow()
            .get(bucket)
            .is_some_and(|b| b.contains_key(key));
        let create_only = headers.get("if-none-match").map(String::as_str) == Some("*");
        match (method, key.is_empty()) {
            ("GET", true) => self.list(bucket, query),
            ("HEAD", false) => {
                let objects = self.objects.borrow();
                let Some(o) = objects.get(bucket).and_then(|b| b.get(key)) else {
                    return answer(404, b"");
                };
                let mut a = answer(200, b"");
                a.headers
                    .push(("content-length".into(), o.bytes.len().to_string()));
                a.headers.push(("etag".into(), format!("\"{}\"", o.etag)));
                if let Some(s) = &o.sha256 {
                    a.headers.push(("x-amz-meta-sha256".into(), s.clone()));
                }
                if let Some(b) = &o.blake3 {
                    a.headers.push(("x-amz-meta-blake3".into(), b.clone()));
                }
                a
            }
            ("GET", false) => {
                *self.gets.borrow_mut().entry(key.to_owned()).or_default() += 1;
                let objects = self.objects.borrow();
                let Some(o) = objects.get(bucket).and_then(|b| b.get(key)) else {
                    return error(404, "NoSuchKey");
                };
                let Some(r) = headers.get("range") else {
                    return answer(200, &o.bytes);
                };
                let (a, b) = r.trim_start_matches("bytes=").split_once('-').unwrap();
                let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
                if a >= o.bytes.len() {
                    return answer(416, b"");
                }
                answer(206, &o.bytes[a..=b.min(o.bytes.len() - 1)])
            }
            ("PUT", false) if query.contains_key("partNumber") => {
                let mut ups = self.uploads.borrow_mut();
                let Some(u) = ups.get_mut(&query["uploadId"]) else {
                    return error(404, "NoSuchUpload");
                };
                assert_eq!((u.0.as_str(), u.1.as_str()), (bucket, key));
                let n: u16 = query["partNumber"].parse().unwrap();
                u.3.insert(n, body);
                let mut a = answer(200, b"");
                a.headers.push(("etag".into(), format!("\"etag-{n}\"")));
                a
            }
            ("PUT", false) => {
                if headers.get("x-amz-content-sha256") != Some(&sha256_hex(&body)) {
                    return error(400, "XAmzContentSHA256Mismatch");
                }
                if create_only && exists {
                    return error(412, "PreconditionFailed");
                }
                let sha = headers.get("x-amz-meta-sha256").cloned();
                let blake3 = headers.get("x-amz-meta-blake3").cloned();
                if create_only {
                    *self.created.borrow_mut().entry(id).or_default() += 1;
                }
                let etag = sha256_hex(&body)[..16].to_owned();
                self.objects
                    .borrow_mut()
                    .entry(bucket.into())
                    .or_default()
                    .insert(
                        key.into(),
                        Obj {
                            bytes: body,
                            sha256: sha,
                            blake3,
                            etag,
                        },
                    );
                answer(200, b"")
            }
            ("POST", false) if query.contains_key("uploads") => {
                self.serial.set(self.serial.get() + 1);
                let up = format!("up-{}", self.serial.get());
                self.uploads.borrow_mut().insert(
                    up.clone(),
                    (
                        bucket.into(),
                        key.into(),
                        (
                            headers.get("x-amz-meta-sha256").cloned(),
                            headers.get("x-amz-meta-blake3").cloned(),
                        ),
                        BTreeMap::new(),
                    ),
                );
                answer(
                    200,
                    format!(
                        "<InitiateMultipartUploadResult><UploadId>{up}</UploadId></InitiateMultipartUploadResult>"
                    )
                    .as_bytes(),
                )
            }
            ("POST", false) if query.contains_key("uploadId") => {
                if create_only && self.no_completion_condition.get() {
                    return error(501, "NotImplemented");
                }
                if create_only && exists {
                    self.uploads.borrow_mut().remove(&query["uploadId"]);
                    return error(412, "PreconditionFailed");
                }
                let Some((b, k, (sha, blake3), parts)) =
                    self.uploads.borrow_mut().remove(&query["uploadId"])
                else {
                    return error(404, "NoSuchUpload");
                };
                assert_eq!((b.as_str(), k.as_str()), (bucket, key));
                let listed = String::from_utf8_lossy(&body).matches("<Part>").count();
                assert_eq!(listed, parts.len(), "the completion lists every part");
                let bytes: Vec<u8> = parts.into_values().flatten().collect();
                *self.created.borrow_mut().entry(id).or_default() += 1;
                let etag = format!("{}-mp", &sha256_hex(&bytes)[..16]);
                self.objects
                    .borrow_mut()
                    .entry(bucket.into())
                    .or_default()
                    .insert(
                        key.into(),
                        Obj {
                            bytes,
                            sha256: sha,
                            blake3,
                            etag,
                        },
                    );
                answer(200, b"<CompleteMultipartUploadResult/>")
            }
            ("DELETE", false) if query.contains_key("uploadId") => {
                self.uploads.borrow_mut().remove(&query["uploadId"]);
                answer(204, b"")
            }
            ("DELETE", false) => {
                if let Some(b) = self.objects.borrow_mut().get_mut(bucket) {
                    b.remove(key);
                }
                answer(204, b"")
            }
            _ => error(400, "NotUnderstood"),
        }
    }
}

impl Http for FakeNet {
    async fn send(
        &self,
        req: &pigeon_buckets_s3::Request,
        body: Vec<u8>,
    ) -> Result<Answer, String> {
        self.sent
            .borrow_mut()
            .push(format!("{req:?} {}", String::from_utf8_lossy(&body)));
        let headers: BTreeMap<String, String> = req.headers.iter().cloned().collect();
        let auth = headers.get("authorization").ok_or("unsigned")?;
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
        let (bucket, key) = path.split_once('/').unwrap_or((path, ""));
        let want = if bucket == CONTENT_BUCKET {
            assert!(req.url.starts_with(DEST_ENDPOINT), "{}", req.url);
            R2_KEY_ID
        } else {
            SOURCE_KEY_ID
        };
        assert!(auth.contains(&format!("Credential={want}/")), "{auth}");
        Ok(self.serve(&req.method, bucket, &decode(key), &query, &headers, body))
    }
}

struct TestClock(Cell<i64>);

impl TestClock {
    fn advance(&self, ms: i64) {
        self.0.set(self.0.get() + ms);
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.0.get()
    }

    fn env(&self) -> Env {
        Env::new(self.0.get(), [7; 32])
    }

    fn sleep(&self, ms: u64) {
        self.advance(i64::try_from(ms).unwrap());
    }
}

/// A folder of its own under the system's temporary folder, removed when dropped.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let p =
            std::env::temp_dir().join(format!("pigeon-import-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Temp(p)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Everything a local import touches.
struct World {
    net: FakeNet,
    clock: TestClock,
    tmp: Temp,
    stop: AtomicBool,
    trace: Trace,
}

impl World {
    fn new(name: &str) -> World {
        World {
            net: FakeNet::new(),
            clock: TestClock(Cell::new(NOW)),
            tmp: Temp::new(name),
            stop: AtomicBool::new(false),
            trace: Trace::default(),
        }
    }

    fn state(&self) -> PathBuf {
        self.tmp.0.join("state")
    }

    fn folder(&self) -> PathBuf {
        self.tmp.0.join("folder")
    }

    fn index(&self) -> IndexFile {
        IndexFile::open(space_dir(&self.state(), SPACE).join("index.jsonl")).unwrap()
    }

    fn r2(&self) -> R2<'_, FakeNet, TestClock> {
        R2 {
            http: &self.net,
            clock: &self.clock,
            endpoint: pigeon_buckets_s3::Endpoint {
                base: DEST_ENDPOINT.into(),
                region: R2_REGION.into(),
            },
            bucket: CONTENT_BUCKET.into(),
            keys: Keys {
                access_key_id: R2_KEY_ID.into(),
                secret_access_key: R2_SECRET.into(),
            },
        }
    }

    fn dir(&self, run: &str) -> RunDir {
        RunDir::of(&self.state(), SPACE, run)
    }

    /// Keeps a new run of `job` here, as `pigeon hydrate` does.
    fn new_run(&self, job: &JobSpec, budget: Budget, prefix: &str) -> Run<Import> {
        let d = self.dir(&job.run);
        d.create().unwrap();
        d.put_job(job).unwrap();
        d.put_record(&new_record(job, prefix, self.clock.now_ms()))
            .unwrap();
        Run::start(
            Import::new(job.clone(), budget),
            &job.run,
            &self.clock.env(),
        )
    }

    /// Steps `run` as one process would: its own host, index and source.
    fn drive(&self, run: &mut Run<Import>, how: &How<'_>) -> Ended {
        let content = self.r2();
        let index = self.index();
        let d = self.dir(&run.run);
        let rec = d.record().unwrap();
        match run.machine.job.source.clone() {
            SourceSpec::Local { root, .. } => {
                let f = Folder::new(PathBuf::from(root));
                let mut host = Host::new(&content, &f, &index, &self.clock, &d, &self.stop);
                how.set(&mut host);
                host.prefix = rec.prefix.clone();
                block(host.drive(run)).unwrap()
            }
            SourceSpec::S3(src) => {
                let b = Bucket {
                    http: &self.net,
                    source: src,
                    keys: Some(Keys {
                        access_key_id: SOURCE_KEY_ID.into(),
                        secret_access_key: SOURCE_SECRET.into(),
                    }),
                };
                let mut host = Host::new(&content, &b, &index, &self.clock, &d, &self.stop);
                how.set(&mut host);
                block(host.drive(run)).unwrap()
            }
            SourceSpec::R2(_) => unreachable!("the CLI reads no imported bucket"),
        }
    }

    /// Every byte this machine keeps and the bucket stores, and every request sent: no secret
    /// may be among them, and no key id in what is kept.
    fn assert_no_secret(&self) {
        let mut kept: Vec<String> = Vec::new();
        let mut stack = vec![self.state()];
        while let Some(d) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&d) else {
                continue;
            };
            for e in entries.flatten() {
                if e.file_type().unwrap().is_dir() {
                    stack.push(e.path());
                } else {
                    kept.push(format!(
                        "{} {}",
                        e.path().display(),
                        String::from_utf8_lossy(&std::fs::read(e.path()).unwrap())
                    ));
                }
            }
        }
        assert!(!kept.is_empty());
        for (k, o) in self.net.dest() {
            kept.push(format!("{k} {}", String::from_utf8_lossy(&o.bytes)));
        }
        for s in &kept {
            for secret in [R2_SECRET, SOURCE_SECRET, R2_KEY_ID, SOURCE_KEY_ID] {
                assert!(!s.contains(secret), "a key is kept: {s}");
            }
        }
        for s in self.net.sent.borrow().iter() {
            for secret in [R2_SECRET, SOURCE_SECRET] {
                assert!(!s.contains(secret), "a secret was sent");
            }
        }
    }
}

/// How a test sets up a host.
#[derive(Default)]
struct How<'a> {
    chunk: Option<u64>,
    save_ms: Option<i64>,
    cut_after: Option<usize>,
    trace: Option<&'a Trace>,
    fault: Option<&'a Fault<'a>>,
}

impl<'a> How<'a> {
    fn set<'h, C, S, I, K>(&self, h: &mut Host<'h, C, S, I, K>)
    where
        'a: 'h,
        C: ports::Content,
        S: ports::Source,
        I: ports::Index,
        K: Clock,
    {
        if let Some(c) = self.chunk {
            h.chunk = c;
        }
        if let Some(s) = self.save_ms {
            h.save_ms = s;
        }
        h.cut_after = self.cut_after;
        h.trace = self.trace;
        h.fault = self.fault;
    }
}

fn small() -> How<'static> {
    How {
        chunk: Some(1024),
        ..How::default()
    }
}

fn done(e: Ended) -> Report {
    match e {
        Ended::Done(r) => *r,
        Ended::Cut => panic!("cut"),
    }
}

fn large(n: usize, seed: u8) -> Vec<u8> {
    (0..n)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// The source's objects: two the same, one empty, two larger than a part of 1 KiB (one exactly
/// three parts), and one outside the prefix.
fn files() -> Vec<(String, Vec<u8>)> {
    vec![
        (format!("{PREFIX}a.txt"), b"hello world\n".to_vec()),
        (format!("{PREFIX}b.txt"), b"hello world\n".to_vec()),
        (format!("{PREFIX}c.txt"), b"foo".to_vec()),
        (format!("{PREFIX}d/empty"), Vec::new()),
        (format!("{PREFIX}e.bin"), large(2500, 1)),
        (format!("{PREFIX}f.bin"), large(3 * 1024, 2)),
        (format!("{PREFIX}g.txt"), b"bar\n".to_vec()),
        ("other/h.txt".into(), b"not taken".to_vec()),
    ]
}

fn fill_folder(world: &World) {
    for (k, b) in files() {
        let p = world.folder().join(&k);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    }
}

fn fill_bucket(world: &World) {
    for (k, b) in files() {
        world.net.put_source(&k, &b);
    }
    world.net.page_keys.set(3);
}

fn dest() -> DestSpec {
    DestSpec {
        endpoint: DEST_ENDPOINT.into(),
        bucket: CONTENT_BUCKET.into(),
    }
}

fn folder_job(world: &World, run: &str) -> JobSpec {
    let root = std::fs::canonicalize(world.folder()).unwrap();
    JobSpec {
        run: run.into(),
        space: SPACE.into(),
        source: SourceSpec::Local {
            account: format!("local:{SPACE}"),
            root: root.to_str().unwrap().into(),
        },
        dest: dest(),
        ..JobSpec::default()
    }
}

fn bucket_source() -> pigeon_buckets_s3::Source {
    pigeon_buckets_s3::Source {
        account: "backblaze:home-a".into(),
        endpoint: "https://s3.us-west-004.example.test".into(),
        region: "us-west-004".into(),
        bucket: SOURCE_BUCKET.into(),
        prefix: PREFIX.into(),
    }
}

fn bucket_job(run: &str) -> JobSpec {
    JobSpec {
        run: run.into(),
        space: SPACE.into(),
        source: SourceSpec::S3(bucket_source()),
        dest: dest(),
        ..JobSpec::default()
    }
}

/// A folder run of the files under the prefix, kept and started.
fn folder_run(world: &World, run: &str) -> Run<Import> {
    world.new_run(&folder_job(world, run), Budget::default(), PREFIX)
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

type Faults = BTreeMap<String, VecDeque<(i64, Option<Problems>)>>;

/// Sets up `world` so the host's effects answer as `t` does, and the faults each call of an
/// effect meets: time moved, and a failure (as the Worker's replay does).
fn script(name: &str, t: &Transcript, job: &JobSpec, world: &World, index: &IndexFile) -> Faults {
    let SourceSpec::S3(src) = &job.source else {
        panic!("{name}: an S3 job")
    };
    let mut faults = Faults::new();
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
                    .net
                    .pages
                    .borrow_mut()
                    .push((token.clone(), objects, next.clone()));
                token = next;
            }
            Some("known") => {
                if let Some(known) = outcome["known"].as_object() {
                    for (k, v) in known {
                        let v: Known = serde_json::from_value(v.clone()).unwrap();
                        index.index(&src.account, &src.bucket, k, &v).unwrap();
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
                        .net
                        .objects
                        .borrow_mut()
                        .entry(SOURCE_BUCKET.into())
                        .or_default()
                        .entry(o.key)
                        .or_insert(Obj {
                            bytes: vec![0; size],
                            sha256: None,
                            blake3: None,
                            etag: o.etag,
                        });
                }
            }
            Some("staged") => {
                let sha = outcome["metrics"]["sha256"].as_str().unwrap().to_owned();
                let stage = effect("stage").unwrap();
                // A member is read from its zip, staged before it.
                if stage.get("member").is_none() {
                    world
                        .net
                        .put_source(stage["key"].as_str().unwrap(), &preimage(&sha));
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
                    world
                        .net
                        .objects
                        .borrow_mut()
                        .entry(CONTENT_BUCKET.into())
                        .or_default()
                        .insert(
                            key,
                            Obj {
                                bytes,
                                sha256: sha,
                                blake3: h["blake3"].as_str().map(str::to_owned),
                                etag: "there".into(),
                            },
                        );
                }
            }
            _ => {}
        }
    }
    faults
}

/// What a finished run leaves: its files, its blobs, its lines in the index, its record.
fn check_results(name: &str, world: &World, job: &JobSpec, receipt: &Value) {
    let run = &job.run;
    let prefix = pigeon_content_manifest::run_prefix(run);
    assert_eq!(
        world.net.json(&format!("{prefix}report.json")),
        *receipt,
        "{name}: report.json is the receipt"
    );
    assert_eq!(
        world.net.json(&format!("{prefix}status.json"))["state"],
        receipt["state"],
        "{name}: status.json"
    );
    assert_eq!(world.net.json(&format!("{prefix}job.json")), json!(job));
    let d = world.net.dest();
    for (step, outcome) in world.trace.borrow().iter() {
        let Some(effects) = step["do"].as_array() else {
            continue;
        };
        let ok = outcome
            .as_ref()
            .is_some_and(|o| o["reply"] == "done" || o.get("answer").is_some());
        for e in effects.iter().filter(|_| ok) {
            let key = e["key"].as_str().unwrap_or_default();
            match e["effect"].as_str() {
                Some("put") => {
                    let o = &d[key];
                    let sha = e["sha256"].as_str().unwrap();
                    assert_eq!(o.sha256.as_deref(), Some(sha), "{name}: {key}'s metadata");
                    assert_eq!(sha256_hex(&o.bytes), sha, "{name}: {key}'s bytes");
                    assert_eq!(
                        o.blake3,
                        Some(pigeon_content::blake3_hex(&o.bytes)),
                        "{name}: {key}'s BLAKE3"
                    );
                }
                Some("write") => {
                    assert_eq!(
                        d[key].bytes,
                        e["body"].as_str().unwrap().as_bytes(),
                        "{name}"
                    );
                }
                _ => {}
            }
        }
    }
    let (account, bucket) = job.source.account_bucket();
    let index = world.index();
    // A member's line is not indexed: its zip's key is.
    for l in world
        .net
        .lines(run)
        .into_iter()
        .filter(|l| l.member.is_none())
    {
        let holds = matches!(
            l.verdict,
            Verdict::Upload | Verdict::Duplicate | Verdict::Unchanged
        );
        let indexed = index
            .lookup(account, bucket, std::slice::from_ref(&l.origin.key))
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
                    d.contains_key(&blob_key(&l.sha256).unwrap()),
                    "{name}: the blob of {}",
                    l.origin.key
                );
            }
        }
    }
    if job.dry_run {
        assert!(
            world
                .net
                .created
                .borrow()
                .keys()
                .all(|k| !k.contains("blobs/"))
        );
        assert!(world.net.dest_keys(pigeon_content::QUARANTINE).is_empty());
    }
    let rec = world.dir(run).record().unwrap();
    assert!(rec.counters.is_some(), "{name}: the record's counters");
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
    let world = World::new("replay");
    let index = world.index();
    let faults = RefCell::new(script(name, &t, &job, &world, &index));
    drop(index);
    let clock = &world.clock;
    let fault = |ask: &Ask| -> Option<Problems> {
        let kind = json!(ask)["effect"].as_str().unwrap().to_owned();
        let mut f = faults.borrow_mut();
        let (advance, failed) = f.get_mut(&kind)?.pop_front()?;
        clock.advance(advance);
        failed
    };
    let mut run = world.new_run(&job, budget, "");
    let how = How {
        trace: Some(&world.trace),
        fault: Some(&fault),
        ..How::default()
    };
    let receipt = json!(done(world.drive(&mut run, &how)));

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
    assert_eq!(trace.last().unwrap().0["done"], receipt);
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
    assert_eq!(files.len(), 15, "{files:?}");
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        replay(&name, &std::fs::read_to_string(&f).unwrap());
    }
}

// A folder, end to end.

#[test]
fn a_folder_is_imported_end_to_end() {
    let world = World::new("folder");
    fill_folder(&world);
    let mut run = folder_run(&world, "run-1");
    let r = done(world.drive(&mut run, &small()));
    assert_eq!(command::status_of(&r), "done");
    let c = json!(r.counters);
    assert_eq!(c["listed"], 7, "{c}");
    assert_eq!(c["uploaded"], 6, "{c}");
    assert_eq!(c["duplicates"], 1, "{c}");

    // The run's files, exactly where the Worker writes them.
    let prefix = pigeon_content_manifest::run_prefix("run-1");
    for f in ["job.json", "status.json", "checkpoint.json", "report.json"] {
        assert!(
            world.net.dest().contains_key(&format!("{prefix}{f}")),
            "{f}"
        );
    }
    assert_eq!(
        world.net.json(&format!("{prefix}job.json")),
        json!(run.machine.job)
    );
    let lines = world.net.lines("run-1");
    let keys: Vec<&str> = lines.iter().map(|l| l.origin.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "example/takeout-2025-12-29/a.txt",
            "example/takeout-2025-12-29/b.txt",
            "example/takeout-2025-12-29/c.txt",
            "example/takeout-2025-12-29/d/empty",
            "example/takeout-2025-12-29/e.bin",
            "example/takeout-2025-12-29/f.bin",
            "example/takeout-2025-12-29/g.txt",
        ]
    );
    // Each blob once, with its SHA-256 attested; the large ones in parts.
    let d = world.net.dest();
    for (k, bytes) in files().iter().filter(|(k, _)| k.starts_with(PREFIX)) {
        let blob = blob_key(&sha256_hex(bytes)).unwrap();
        let o = &d[&blob];
        assert_eq!(&o.bytes, bytes, "{k}");
        assert_eq!(o.sha256.as_deref(), Some(sha256_hex(bytes).as_str()));
        if bytes.len() >= 1024 {
            assert!(o.etag.ends_with("-mp"), "{k} in parts");
        }
    }
    assert!(
        world
            .net
            .created
            .borrow()
            .iter()
            .all(|(k, n)| *n == 1 || !k.contains("blobs/")),
        "{:?}",
        world.net.created.borrow()
    );
    // The lines record the folder as the bucket, and the file's time and size as its ETag.
    let l = &lines[0];
    assert_eq!(l.origin.account, "local:home-a");
    assert_eq!(l.origin.bucket, run.machine.job.source.account_bucket().1);
    assert!(l.origin.etag.as_deref().unwrap().ends_with("-c"), "{l:?}");
    // The index holds them; the record says done.
    let index = world.index();
    let (a, b) = run.machine.job.source.account_bucket();
    let known = index.lookup(a, b, &[keys[0].to_owned()]).unwrap();
    assert_eq!(known[keys[0]].sha256, A);
    let rec = world.dir("run-1").record().unwrap();
    assert_eq!(rec.counters.unwrap()["listed"], 7);
    world.assert_no_secret();
}

#[test]
fn a_second_run_over_an_unchanged_folder_records_every_object_unchanged() {
    let world = World::new("second");
    fill_folder(&world);
    let mut one = folder_run(&world, "run-1");
    done(world.drive(&mut one, &small()));
    let created = world.net.created.borrow().clone();

    let mut two = folder_run(&world, "run-2");
    let r = done(world.drive(&mut two, &small()));
    let c = json!(r.counters);
    assert_eq!(c["listed"], 7, "{c}");
    assert_eq!(c["unchanged"], 7, "{c}");
    assert!(
        world
            .net
            .lines("run-2")
            .iter()
            .all(|l| l.verdict == Verdict::Unchanged)
    );
    let blobs = |m: &BTreeMap<String, usize>| {
        m.iter()
            .filter(|(k, _)| k.contains("blobs/"))
            .map(|(k, n)| (k.clone(), *n))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        blobs(&world.net.created.borrow()),
        blobs(&created),
        "no blob written again"
    );

    // A file changed is read again; the rest stay unchanged.
    std::fs::write(world.folder().join(format!("{PREFIX}g.txt")), b"baz!\n").unwrap();
    let mut three = folder_run(&world, "run-3");
    let r = done(world.drive(&mut three, &small()));
    let c = json!(r.counters);
    assert_eq!(
        (c["unchanged"].clone(), c["uploaded"].clone()),
        (json!(6), json!(1)),
        "{c}"
    );
}

#[test]
fn a_bucket_is_imported_with_its_large_objects_staged_on_disk() {
    let world = World::new("bucket");
    fill_bucket(&world);
    let mut run = world.new_run(&bucket_job("run-1"), Budget::default(), "");
    let r = done(world.drive(&mut run, &small()));
    let c = json!(r.counters);
    assert_eq!(
        (c["listed"].clone(), c["uploaded"].clone()),
        (json!(7), json!(6)),
        "{c}"
    );
    let stage = world.dir("run-1").dir.join("stage");
    assert!(
        std::fs::read_dir(&stage).map_or(true, |mut d| d.next().is_none()),
        "a stage is left"
    );
    // Each object read once: in parts of 1 KiB, and nothing read again to put it.
    let gets = world.net.gets.borrow();
    assert_eq!(gets[&format!("{PREFIX}a.txt")], 1);
    assert_eq!(gets[&format!("{PREFIX}e.bin")], 3);
    assert_eq!(
        gets[&format!("{PREFIX}f.bin")],
        4,
        "three parts and the end"
    );
    drop(gets);
    let mut again = world.new_run(&bucket_job("run-2"), Budget::default(), "");
    let r = done(world.drive(&mut again, &small()));
    assert_eq!(json!(r.counters)["unchanged"], 7);
    world.assert_no_secret();
}

#[test]
fn only_keys_and_keys_are_honoured_for_a_folder() {
    let world = World::new("keys");
    fill_folder(&world);
    let mut job = folder_job(&world, "run-1");
    job.only_keys = Some(vec![format!("{PREFIX}c.txt"), format!("{PREFIX}g.txt")]);
    let mut run = world.new_run(&job, Budget::default(), PREFIX);
    done(world.drive(&mut run, &small()));
    let keys: Vec<String> = world
        .net
        .lines("run-1")
        .into_iter()
        .map(|l| l.origin.key)
        .collect();
    assert_eq!(keys, [format!("{PREFIX}c.txt"), format!("{PREFIX}g.txt")]);

    let mut job = folder_job(&world, "run-2");
    job.keys = Some(vec!["other/h.txt".into()]);
    let mut run = world.new_run(&job, Budget::default(), PREFIX);
    let trace = Trace::default();
    let how = How {
        trace: Some(&trace),
        ..small()
    };
    done(world.drive(&mut run, &how));
    let listed = trace.borrow().iter().any(|(s, _)| {
        s["do"]
            .as_array()
            .is_some_and(|es| es.iter().any(|e| e["effect"] == "list"))
    });
    assert!(!listed, "the keys are read without a listing");
    let lines = world.net.lines("run-2");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].sha256, sha256_hex(b"not taken"));
}

#[test]
fn a_dry_run_writes_its_files_but_no_blob_and_indexes_nothing() {
    let world = World::new("dry");
    fill_folder(&world);
    let mut job = folder_job(&world, "run-1");
    job.dry_run = true;
    let mut run = world.new_run(&job, Budget::default(), PREFIX);
    let r = done(world.drive(&mut run, &small()));
    assert!(r.dry_run);
    assert!(world.net.dest_keys(pigeon_content::BLOBS).is_empty());
    assert_eq!(world.net.lines("run-1").len(), 7);
    assert!(
        !space_dir(&world.state(), SPACE)
            .join("index.jsonl")
            .exists()
    );
}

// Killed, stopped, resumed.

/// Every source key once across `runs`' lines, and each blob written at most once.
fn assert_once(world: &World, runs: &[&str]) {
    let mut keys: Vec<String> = runs
        .iter()
        .flat_map(|r| world.net.lines(r))
        .map(|l| l.origin.key)
        .collect();
    let n = keys.len();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), n, "an object recorded twice: {keys:?}");
    assert_eq!(n, 7, "{keys:?}");
    for (k, n) in world.net.created.borrow().iter() {
        assert!(*n == 1 || !k.contains("blobs/"), "{k} written {n} times");
    }
}

fn resumed(world: &World, run: &str, pin: Option<&str>) -> Result<Run<Import>, String> {
    let text = world.dir(run).snapshot().unwrap().unwrap();
    let snapshot: Snapshot = serde_json::from_str(&text).unwrap();
    let pin = pin.map(|p| Requirement::parse(p).unwrap());
    resume(snapshot, pin.as_ref(), world.clock.now_ms(), false, false)
}

#[test]
fn a_run_killed_after_any_batch_resumes_with_no_object_recorded_twice() {
    let whole = World::new("whole");
    fill_folder(&whole);
    let mut run = folder_run(&whole, "run-1");
    let trace = Trace::default();
    let how = How {
        trace: Some(&trace),
        ..small()
    };
    done(whole.drive(&mut run, &how));
    let batches = trace.borrow().len() - 1;
    let expected = whole.net.json(&format!(
        "{}report.json",
        pigeon_content_manifest::run_prefix("run-1")
    ))["counters"]
        .clone();

    for save_ms in [0, SAVE_MS] {
        for cut in 1..batches {
            let world = World::new("cut");
            fill_folder(&world);
            let mut run = folder_run(&world, "run-1");
            let how = How {
                cut_after: Some(cut),
                save_ms: Some(save_ms),
                ..small()
            };
            assert!(matches!(world.drive(&mut run, &how), Ended::Cut));
            // A new process: the run from its snapshot, a new host, the index read again.
            let mut again = resumed(&world, "run-1", Some("^0.5")).unwrap();
            let how = How {
                save_ms: Some(save_ms),
                ..small()
            };
            let r = done(world.drive(&mut again, &how));
            assert_eq!(command::status_of(&r), "done", "cut {cut}");
            assert_eq!(json!(r.counters), expected, "cut {cut}, save {save_ms}");
            assert_once(&world, &["run-1"]);
            world.assert_no_secret();
        }
    }
}

#[test]
fn with_every_batch_saved_only_the_object_in_hand_is_read_again() {
    let world = World::new("exact");
    fill_bucket(&world);
    let mut run = world.new_run(&bucket_job("run-1"), Budget::default(), "");
    // Cut after the first object was staged, decided and put, and the second staged.
    let how = How {
        cut_after: Some(7),
        save_ms: Some(0),
        ..small()
    };
    assert!(matches!(world.drive(&mut run, &how), Ended::Cut));
    let read: usize = world.net.gets.borrow().values().sum();
    let mut again = resumed(&world, "run-1", None).unwrap();
    let how = How {
        save_ms: Some(0),
        ..small()
    };
    done(world.drive(&mut again, &how));
    let gets = world.net.gets.borrow();
    let twice: Vec<&String> = gets
        .iter()
        .filter(|(_, n)| **n > 1)
        .map(|(k, _)| k)
        .collect();
    // The large objects are read in parts; of the rest, only the one in hand twice.
    let small_twice: Vec<&&String> = twice.iter().filter(|k| !k.ends_with(".bin")).collect();
    assert!(
        small_twice.len() <= 1,
        "{twice:?} (read {read} before the cut)"
    );
    drop(gets);
    assert_once(&world, &["run-1"]);
}

#[test]
fn ctrl_c_stops_after_the_object_in_hand_and_resume_continues_it() {
    let world = World::new("stop");
    fill_folder(&world);
    let mut run = folder_run(&world, "run-1");
    let staged = Cell::new(0);
    let stop = &world.stop;
    let fault = |ask: &Ask| -> Option<Problems> {
        if matches!(ask, Ask::Stage { .. }) {
            staged.set(staged.get() + 1);
            if staged.get() == 3 {
                // Ctrl-C while the third object is read.
                stop.store(true, Ordering::SeqCst);
            }
        }
        None
    };
    let how = How {
        fault: Some(&fault),
        ..small()
    };
    let r = done(world.drive(&mut run, &how));
    assert_eq!(command::status_of(&r), "stopped");
    assert_eq!(
        json!(r.counters)["listed"],
        3,
        "the object in hand is finished"
    );
    let prefix = pigeon_content_manifest::run_prefix("run-1");
    assert_eq!(
        world.net.json(&format!("{prefix}status.json"))["state"],
        "stopped"
    );
    let mut rec = world.dir("run-1").record().unwrap();
    rec.status = "stopped".into();
    world.dir("run-1").put_record(&rec).unwrap();

    // `--resume run-1`: a new run from its checkpoint.
    world.stop.store(false, Ordering::SeqCst);
    let (_, mut next, nrec) = continue_run(
        &world.state(),
        SPACE,
        &world.dir("run-1"),
        &rec,
        Some(&Requirement::parse("^0.5").unwrap()),
        world.clock.now_ms(),
        &world.clock.env(),
    )
    .unwrap();
    assert_eq!(nrec.run, "run-2");
    assert_eq!(nrec.continues.as_deref(), Some("run-1"));
    assert_eq!(nrec.prefix, PREFIX, "the folder's prefix carries over");
    let r = done(world.drive(&mut next, &small()));
    assert_eq!(command::status_of(&r), "done");
    assert_eq!(r.continues.as_deref(), Some("run-1"));
    assert_eq!(json!(r.counters)["listed"], 7, "the counts go on");
    assert_once(&world, &["run-1", "run-2"]);

    // A stop file stops a run as Ctrl-C does.
    let mut three = folder_run(&world, "run-3");
    world.dir("run-3").ask_stop().unwrap();
    let r = done(world.drive(&mut three, &small()));
    assert_eq!(command::status_of(&r), "stopped");
    world.assert_no_secret();
}

#[test]
fn an_upgrade_within_the_pin_resumes_and_one_outside_refuses() {
    let world = World::new("pin");
    fill_folder(&world);
    let mut run = folder_run(&world, "run-1");
    let how = How {
        cut_after: Some(9),
        save_ms: Some(0),
        ..small()
    };
    assert!(matches!(world.drive(&mut run, &how), Ended::Cut));
    // As if an older pigeon within the caret wrote the snapshot.
    let text = world.dir("run-1").snapshot().unwrap().unwrap();
    let mut s: Snapshot = serde_json::from_str(&text).unwrap();
    let ours = ours().version;
    s.version = pigeon_kit::Version::new(ours.major, ours.minor, 0);
    let s = s.sealed();
    world
        .dir("run-1")
        .put_snapshot(&serde_json::to_string(&s).unwrap())
        .unwrap();

    let caret = format!("^{}.{}", ours.major, ours.minor);
    let outside = format!("^{}.{}", ours.major, ours.minor + 1);
    // Outside the pin: refused, unless drained on purpose.
    let e = resumed(&world, "run-1", Some(&outside)).unwrap_err();
    assert!(e.contains("does not meet") && e.contains("--drain"), "{e}");
    let pin = Requirement::parse(&outside).unwrap();
    assert!(resume(s.clone(), Some(&pin), world.clock.now_ms(), false, true).is_ok());
    // A new start is refused too.
    let sel = Selected {
        pin: Some(pin),
        options: Map::new(),
    };
    assert!(command_pin(&sel).is_err());
    // Within it: resumed on this pigeon, and finished.
    let mut again = resumed(&world, "run-1", Some(&caret)).unwrap();
    let r = done(world.drive(&mut again, &small()));
    assert_eq!(command::status_of(&r), "done");
    assert_once(&world, &["run-1"]);
    let rec = world.dir("run-1").record().unwrap();
    assert_eq!(rec.version, ours.to_string());

    // A snapshot of a later major is stranded.
    let mut later: Snapshot = s.clone();
    later.version = pigeon_kit::Version::new(ours.major + 1, 0, 0);
    let later = later.sealed();
    let pin = Requirement::parse(&format!("^{}", ours.major + 1)).unwrap();
    assert!(resume(later, Some(&pin), world.clock.now_ms(), false, true).is_err());
    // An idle one waits for --restart.
    let far =
        world.clock.now_ms() + i64::try_from(pigeon_buckets_hydrate::MAX_IDLE_MS).unwrap() + 1;
    let e = resume(s.clone(), None, far, false, false).unwrap_err();
    assert!(e.contains("--restart"), "{e}");
    assert!(resume(s, None, far, true, false).is_ok());
}

/// The check a new start makes of the pin.
fn command_pin(sel: &Selected) -> Result<(), String> {
    let v = ours().version;
    match &sel.pin {
        Some(p) if !p.matches(&v) => Err(format!("{p} {v}")),
        _ => Ok(()),
    }
}

#[test]
fn a_bucket_without_the_condition_on_completion_is_completed_after_its_head() {
    let world = World::new("nocond");
    fill_bucket(&world);
    world.net.no_completion_condition.set(true);
    let mut run = world.new_run(&bucket_job("run-1"), Budget::default(), "");
    let r = done(world.drive(&mut run, &small()));
    assert_eq!(json!(r.counters)["uploaded"], 6);
    let blob = blob_key(&sha256_hex(&large(3 * 1024, 2))).unwrap();
    assert!(world.net.dest().contains_key(&blob));
}

// What the job, the admission and the state say.

#[test]
fn a_job_is_admitted_only_into_this_space_s_content_bucket() {
    let world = World::new("admit");
    fill_folder(&world);
    let mut options = Map::new();
    options.insert("bucket".into(), json!(SOURCE_BUCKET));
    options.insert(
        "endpoint".into(),
        json!("https://s3.us-west-004.example.test"),
    );
    let sel = Selected {
        pin: Some(Requirement::parse("^0.5").unwrap()),
        options,
    };
    let job = folder_job(&world, "run-1");
    assert!(admit(SPACE, Some(&sel), Some(CONTENT_BUCKET), &job).is_ok());
    assert!(
        admit(
            SPACE,
            Some(&sel),
            Some(CONTENT_BUCKET),
            &bucket_job("run-1")
        )
        .is_ok()
    );
    let e = admit(SPACE, None, Some(CONTENT_BUCKET), &job).unwrap_err();
    assert!(e.contains("does not select"), "{e}");
    let e = admit(SPACE, Some(&sel), Some("home-a-site"), &job).unwrap_err();
    assert!(e.contains("content bucket"), "{e}");
    let e = admit("home-b", Some(&sel), Some(CONTENT_BUCKET), &job).unwrap_err();
    assert!(e.contains("not home-b"), "{e}");
    let mut other = bucket_job("run-1");
    if let SourceSpec::S3(s) = &mut other.source {
        s.bucket = "another-bucket".into();
    }
    let e = admit(SPACE, Some(&sel), Some(CONTENT_BUCKET), &other).unwrap_err();
    assert!(e.contains("selection names"), "{e}");
    let mut bad = job.clone();
    bad.run = "Not A Run".into();
    assert!(admit(SPACE, Some(&sel), Some(CONTENT_BUCKET), &bad).is_err());

    // plan.md B10: without `[buckets] content` the content bucket is the data bucket.
    let settings = pigeon_spaces::host::HostSettings::parse(
        pigeon_spaces::host::PATH,
        &format!(
            "runtime = \"0.6.0\"\nconsole = true\ncompatibility_date = \"2026-11-01\"\n\n\
             [buckets]\nsite = \"home-a-site\"\n\
             data = \"{CONTENT_BUCKET}\"\naudit = \"home-a-data-audit\"\n"
        ),
    )
    .unwrap();
    assert_eq!(settings.content_bucket(), Some(CONTENT_BUCKET));
    assert!(admit(SPACE, Some(&sel), settings.content_bucket(), &job).is_ok());
    let e = admit(SPACE, Some(&sel), None, &job).unwrap_err();
    assert!(e.contains("no data bucket"), "{e}");
}

#[test]
fn the_command_builds_the_job_it_is_given() {
    let world = World::new("job");
    fill_folder(&world);
    let a = command::StartArgs {
        dry_run: true,
        only_keys: vec!["b".into(), "a".into(), "b".into()],
        max_minutes: Some(30),
        fingerprints: true,
        reopen_kept_archives: true,
        ..command::StartArgs::default()
    };
    let src = source_of(world.folder().to_str().unwrap(), &a, SPACE, &Map::new()).unwrap();
    let SourceSpec::Local { account, root } = &src else {
        panic!("a folder")
    };
    assert_eq!(account, "local:home-a");
    assert!(root.starts_with('/'));
    let job = job_of(&a, "run-1", SPACE, src, dest());
    assert!(job.check().is_empty(), "{}", job.check());
    assert_eq!(job.only_keys, Some(vec!["a".into(), "b".into()]));
    assert!(job.dry_run);
    assert!(job.fingerprints);
    assert_eq!(
        job.reopen_kept_archives,
        pigeon_buckets_hydrate::ReopenKeptArchives::Incomplete
    );

    let mut options = Map::new();
    for (k, v) in [
        ("source", "backblaze:home-a"),
        ("endpoint", "https://s3.example.test"),
        ("region", "us-west-004"),
    ] {
        options.insert(k.into(), json!(v));
    }
    let src = source_of("s3://home-a-photos/2024/", &a, SPACE, &options).unwrap();
    let SourceSpec::S3(s) = src else {
        panic!("a bucket")
    };
    assert_eq!(
        (s.bucket.as_str(), s.prefix.as_str(), s.region.as_str()),
        ("home-a-photos", "2024/", "us-west-004")
    );
    assert!(source_of("s3://b/p", &a, SPACE, &Map::new()).is_err());
    assert!(source_of("/no/such/folder/here", &a, SPACE, &Map::new()).is_err());

    let id = new_run_id(NOW, "Home_A", &[0xab, 0xcd, 0xef, 0x01]);
    assert_eq!(id, "20261204-home-a-abcdef");
    assert!(pigeon_content_manifest::valid_run(&id));
}

#[test]
fn status_lists_the_runs_kept_here() {
    let world = World::new("status");
    fill_folder(&world);
    let mut run = folder_run(&world, "run-1");
    done(world.drive(&mut run, &small()));
    let mut rec = world.dir("run-1").record().unwrap();
    rec.status = "done".into();
    world.dir("run-1").put_record(&rec).unwrap();
    let mut two = folder_run(&world, "run-2");
    let how = How {
        cut_after: Some(4),
        ..small()
    };
    world.drive(&mut two, &how);
    let all = status(&world.state(), SPACE, None).unwrap();
    assert!(all.contains("run-1  done"), "{all}");
    assert!(all.contains("run-2  running, or cut off"), "{all}");
    let one = status(&world.state(), SPACE, Some("run-2")).unwrap();
    assert!(one.contains("pigeon hydrate --resume run-2"), "{one}");
    assert!(one.contains(&format!("under {PREFIX}")), "{one}");
    assert!(
        status(&world.state(), "home-b", None)
            .unwrap()
            .contains("no imports")
    );
}

#[test]
fn the_state_is_kept_in_the_os_s_data_folder_unless_given() {
    let none = |_: &str| None;
    assert_eq!(
        state_dir(Some(PathBuf::from("/x")), &none),
        Some(PathBuf::from("/x"))
    );
    let home = |v: &str| (v == "HOME").then(|| "/home/person-b".to_owned());
    let d = state_dir(None, &home).unwrap();
    if cfg!(target_os = "macos") {
        assert_eq!(
            d,
            Path::new("/home/person-b/Library/Application Support/pigeon")
        );
    } else if !cfg!(windows) {
        assert_eq!(d, Path::new("/home/person-b/.local/share/pigeon"));
        let xdg = |v: &str| (v == "XDG_DATA_HOME").then(|| "/data".to_owned());
        assert_eq!(state_dir(None, &xdg).unwrap(), Path::new("/data/pigeon"));
    }
}

#[test]
fn a_folder_lists_in_the_shape_of_a_bucket() {
    let world = World::new("lister");
    fill_folder(&world);
    let w = folder::walk(&world.folder()).unwrap();
    let keys: Vec<&str> = w.objects.iter().map(|o| o.key.as_str()).collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
    assert!(keys.contains(&"example/takeout-2025-12-29/d/empty"));
    assert!(
        w.objects
            .iter()
            .all(|o| o.etag.ends_with(&format!("-{:x}", o.size)))
    );
    assert!(w.objects[0].last_modified.ends_with('Z'));

    let (p, next) = folder::page(&w.objects, PREFIX, None, None, 3);
    assert_eq!(p.len(), 3);
    assert_eq!(next.as_deref(), Some(p[2].key.as_str()));
    let (p2, _) = folder::page(&w.objects, PREFIX, None, next.as_deref(), 3);
    assert!(p2[0].key > p[2].key);
    let (all, next) = folder::page(&w.objects, PREFIX, None, None, 1000);
    assert_eq!(all.len(), 7);
    assert_eq!(next, None);
    let (after, _) = folder::page(
        &w.objects,
        PREFIX,
        Some(&format!("{PREFIX}c.txt")),
        None,
        1000,
    );
    assert_eq!(after[0].key, format!("{PREFIX}d/empty"));
    let (other, _) = folder::page(&w.objects, "other/", None, None, 1000);
    assert_eq!(other.len(), 1);
    assert_eq!(folder::etag(0x10, 3), "10-3");
    for bad in ["", "/a", "a//b", "a/../b", "./a", "a\\b"] {
        assert!(!folder::safe_key(bad), "{bad}");
    }
    assert!(folder::safe_key("a/b c.txt"));
    let f = Folder::new(world.folder());
    let read = block(f.read(&Env::test(), "../x", 0, 10));
    assert!(read.is_err(), "nothing outside the folder is read");
}

#[test]
fn r2_s_answers_read_as_s3_writes_them() {
    assert_eq!(
        upload_id(
            "<InitiateMultipartUploadResult><UploadId>a&amp;b</UploadId></InitiateMultipartUploadResult>"
        ),
        Some("a&b".into())
    );
    assert_eq!(upload_id("<x/>"), None);
    assert_eq!(
        completion_xml(&[(1, "\"e1\"".into()), (2, "e2".into())]),
        "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber><ETag>\"e1\"</ETag></Part><Part><PartNumber>2</PartNumber><ETag>\"e2\"</ETag></Part></CompleteMultipartUpload>"
    );
}

#[test]
fn the_run_stops_when_its_supervisor_s_end_of_the_pipe_closes() {
    let flag = Arc::new(AtomicBool::new(false));
    watch_eof(std::io::Cursor::new(b"x".to_vec()), flag.clone())
        .join()
        .unwrap();
    assert!(flag.load(Ordering::SeqCst));
}

#[test]
fn a_kept_index_is_read_back_the_last_line_winning() {
    let world = World::new("index");
    let k = |sha: &str| Known {
        etag: Some("e".into()),
        size: 3,
        sha256: sha.into(),
        blake3: None,
        mime: "text/plain".into(),
        kind: pigeon_content::Kind::Text,
        flags: Vec::new(),
    };
    let i = world.index();
    i.index("local:home-a", "/f", "a", &k(A)).unwrap();
    i.index("local:home-a", "/f", "a", &k(B)).unwrap();
    i.index("local:home-a", "/g", "a", &k(A)).unwrap();
    let again = world.index();
    let got = again
        .lookup("local:home-a", "/f", &["a".into(), "b".into()])
        .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got["a"].sha256, B);
    std::fs::write(
        space_dir(&world.state(), SPACE).join("index.jsonl"),
        "not json\n",
    )
    .unwrap();
    assert!(IndexFile::open(space_dir(&world.state(), SPACE).join("index.jsonl")).is_err());
}

// BLAKE3, SimHash and zips (buckets.hydrate 0.4).

#[test]
fn blobs_carry_their_blake3_and_texts_their_simhash() {
    let world = World::new("blake3");
    fill_folder(&world);
    let mut job = folder_job(&world, "run-1");
    job.fingerprints = true;
    let mut run = world.new_run(&job, Budget::default(), PREFIX);
    done(world.drive(&mut run, &small()));
    let (a, b) = job.source.account_bucket();
    let index = world.index();
    let lines = world.net.lines("run-1");
    // In memory and from a folder's file in parts alike, the blob carries the BLAKE3 the line
    // and the index record.
    for bytes in [b"hello world\n".to_vec(), large(3 * 1024, 2)] {
        let sha = sha256_hex(&bytes);
        let b3 = pigeon_content::blake3_hex(&bytes);
        let o = world.net.dest()[&blob_key(&sha).unwrap()].clone();
        assert_eq!(o.blake3.as_deref(), Some(b3.as_str()));
        let line = lines
            .iter()
            .find(|l| l.sha256 == sha && l.verdict == Verdict::Upload)
            .unwrap();
        assert_eq!(line.blake3, b3);
        let indexed = index
            .lookup(a, b, std::slice::from_ref(&line.origin.key))
            .unwrap();
        assert_eq!(
            indexed[&line.origin.key].blake3.as_deref(),
            Some(b3.as_str())
        );
    }
    let text = lines
        .iter()
        .find(|l| l.origin.key.ends_with("a.txt"))
        .unwrap();
    assert!(text.simhash.is_some());
    assert_eq!(text.simhash, pigeon_content::simhash("hello world\n"));
    // Bytes that are not text, and a text staged in parts, have none.
    assert!(
        lines
            .iter()
            .filter(|l| l.origin.key.ends_with(".bin"))
            .all(|l| l.simhash.is_none())
    );

    // A bucket's large object, staged on disk, carries it too.
    let world = World::new("blake3-bucket");
    fill_bucket(&world);
    let mut run = world.new_run(&bucket_job("run-1"), Budget::default(), "");
    done(world.drive(&mut run, &small()));
    for (k, bytes) in files().iter().filter(|(k, _)| k.starts_with(PREFIX)) {
        let o = &world.net.dest()[&blob_key(&sha256_hex(bytes)).unwrap()];
        assert_eq!(o.blake3, Some(pigeon_content::blake3_hex(bytes)), "{k}");
    }
    let sent = world.net.sent.borrow();
    assert!(
        sent.iter()
            .any(|s| s.contains("uploads") && s.contains("x-amz-meta-blake3")),
        "a multipart upload is created carrying the BLAKE3"
    );
}

#[test]
fn a_blob_with_another_blake3_at_its_key_is_a_conflict() {
    let world = World::new("blake3-conflict");
    fill_folder(&world);
    world
        .net
        .objects
        .borrow_mut()
        .entry(CONTENT_BUCKET.into())
        .or_default()
        .insert(
            blob_key(A).unwrap(),
            Obj {
                bytes: b"hello world\n".to_vec(),
                sha256: Some(A.into()),
                blake3: Some("00".repeat(32)),
                etag: "there".into(),
            },
        );
    let mut job = folder_job(&world, "run-1");
    job.only_keys = Some(vec![format!("{PREFIX}a.txt")]);
    let mut run = world.new_run(&job, Budget::default(), PREFIX);
    done(world.drive(&mut run, &small()));
    let lines = world.net.lines("run-1");
    assert_eq!(lines[0].verdict, Verdict::Conflict);
    let q = pigeon_content::quarantine_key("run-1", A).unwrap();
    let o = world.net.dest()[&q].clone();
    assert_eq!(o.blake3, Some(pigeon_content::blake3_hex(b"hello world\n")));
    // The blob there is left as it was.
    let there = &world.net.dest()[&blob_key(A).unwrap()];
    assert_eq!(there.blake3, Some("00".repeat(32)));
}

/// A folder holding a zip of three files (one twice) beside a file.
fn zipped(world: &World) {
    let dir = world.folder().join(PREFIX);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), b"hello world\n").unwrap();
    std::fs::write(dir.join("photos.zip"), zip1()).unwrap();
}

#[test]
fn a_zips_members_are_lines_and_blobs_of_their_own() {
    let world = World::new("zip");
    zipped(&world);
    let mut job = folder_job(&world, "run-1");
    job.limits.max_member_bytes = 16;
    let mut run = world.new_run(&job, Budget::default(), PREFIX);
    let r = done(world.drive(&mut run, &small()));
    assert_eq!(command::status_of(&r), "done");
    let lines = world.net.lines("run-1");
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
        assert_eq!(m.member.as_ref().unwrap().parent_sha256, Z1);
        assert_eq!(m.origin.key, format!("{PREFIX}photos.zip"));
    }
    let d = world.net.dest();
    for (sha, bytes) in [(B, b"foo".to_vec()), (Z1, zip1())] {
        let o = &d[&blob_key(sha).unwrap()];
        assert_eq!(o.bytes, bytes);
        assert_eq!(o.blake3, Some(pigeon_content::blake3_hex(&bytes)));
    }
    let zip = lines
        .iter()
        .find(|l| l.member.is_none() && l.origin.key.ends_with(".zip"))
        .unwrap();
    assert_eq!(zip.verdict, Verdict::Upload);
    assert!(zip.flags.is_empty(), "opened completely: {:?}", zip.flags);
    assert_eq!(json!(r.counters)["members"], 4);
    // The index holds the zip by its key, not its members.
    let (a, b) = job.source.account_bucket();
    let known = world
        .index()
        .lookup(a, b, &[format!("{PREFIX}photos.zip")])
        .unwrap();
    assert_eq!(known[&format!("{PREFIX}photos.zip")].sha256, Z1);
    for (k, n) in world.net.created.borrow().iter() {
        assert!(*n == 1 || !k.contains("blobs/"), "{k} written {n} times");
    }
}

/// plan.md X: a zip larger than the host holds whole: deflated and stored members, some
/// larger than [`small`]'s chunk, one encrypted, and a zip in it.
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
        ],
        true,
    )
}

/// plan.md X: read by ranges from a bucket (the larger members staged on disk, the nested zip
/// read from its blob), a zip records the lines and blobs a host that held it whole does, and
/// leaves nothing staged.
#[test]
fn a_zip_read_by_ranges_records_what_one_held_whole_does() {
    let run_of = |name: &str, how: &How<'_>| {
        let world = World::new(name);
        world.net.put_source(&format!("{PREFIX}x.zip"), &zip_x());
        let mut run = world.new_run(&bucket_job("run-1"), Budget::default(), "");
        let r = done(world.drive(&mut run, how));
        assert_eq!(command::status_of(&r), "done");
        world
    };
    let whole = run_of("x-whole", &How::default());
    let ranged = run_of("x-ranged", &small());
    let lines = |w: &World| {
        let mut l = w.net.lines("run-1");
        for x in &mut l {
            x.at_ms = 0;
        }
        l
    };
    assert_eq!(lines(&ranged), lines(&whole));
    let blobs = |w: &World| {
        w.net
            .dest()
            .into_iter()
            .filter(|(k, _)| k.starts_with(pigeon_content::BLOBS))
            .map(|(k, o)| (k, o.bytes))
            .collect::<Vec<_>>()
    };
    assert_eq!(blobs(&ranged), blobs(&whole));
    let l = lines(&ranged);
    let inner = l
        .iter()
        .find(|x| x.member.as_ref().is_some_and(|m| m.path == "inner.zip"))
        .unwrap();
    assert!(inner.flags.is_empty(), "walked: {:?}", inner.flags);
    assert_eq!(
        l.iter()
            .filter(|x| x.member.as_ref().is_some_and(|m| m.depth == 2))
            .count(),
        2
    );
    let stage = ranged.dir("run-1").dir.join("stage");
    assert!(
        std::fs::read_dir(&stage).map_or(true, |mut d| d.next().is_none()),
        "a stage is left"
    );
}

#[test]
fn a_zip_held_whole_is_reopened_and_then_left_unchanged() {
    let world = World::new("reopen");
    zipped(&world);
    // As a run before members were walked left it: the zip's blob, flagged not opened.
    let zip = zip1();
    world
        .net
        .objects
        .borrow_mut()
        .entry(CONTENT_BUCKET.into())
        .or_default()
        .insert(
            blob_key(Z1).unwrap(),
            Obj {
                bytes: zip.clone(),
                sha256: Some(Z1.into()),
                blake3: None,
                etag: "there".into(),
            },
        );
    let job = folder_job(&world, "run-1");
    let (a, b) = job.source.account_bucket();
    let listed = folder::walk(&world.folder()).unwrap();
    let etag = listed
        .objects
        .iter()
        .find(|o| o.key.ends_with("photos.zip"))
        .unwrap()
        .etag
        .clone();
    world
        .index()
        .index(
            a,
            b,
            &format!("{PREFIX}photos.zip"),
            &Known {
                etag: Some(etag),
                size: zip.len() as u64,
                sha256: Z1.into(),
                blake3: None,
                mime: "application/zip".into(),
                kind: pigeon_content::Kind::Archive,
                flags: vec!["not_opened".into()],
            },
        )
        .unwrap();
    // Without reopening, it is unchanged.
    let mut one = world.new_run(&job, Budget::default(), PREFIX);
    done(world.drive(&mut one, &small()));
    let lines = world.net.lines("run-1");
    assert!(lines.iter().all(|l| l.member.is_none()));
    assert!(
        lines
            .iter()
            .any(|l| l.origin.key.ends_with(".zip") && l.verdict == Verdict::Unchanged)
    );
    // Reopened, its members are walked; the zip is a duplicate, not written again.
    let mut j = folder_job(&world, "run-2");
    j.reopen_kept_archives = pigeon_buckets_hydrate::ReopenKeptArchives::Incomplete;
    let mut two = world.new_run(&j, Budget::default(), PREFIX);
    done(world.drive(&mut two, &small()));
    let lines = world.net.lines("run-2");
    let own = lines
        .iter()
        .find(|l| l.member.is_none() && l.origin.key.ends_with(".zip"))
        .unwrap();
    assert_eq!(own.verdict, Verdict::Duplicate);
    assert!(own.flags.is_empty());
    assert_eq!(lines.iter().filter(|l| l.member.is_some()).count(), 4);
    assert!(world.net.dest().contains_key(&blob_key(B).unwrap()));
    assert!(
        !world
            .net
            .created
            .borrow()
            .contains_key(&format!("{CONTENT_BUCKET}/{}", blob_key(Z1).unwrap())),
        "the zip is not written again"
    );
    // Opened completely now: a later reopening run leaves it unchanged.
    let j = JobSpec {
        run: "run-3".into(),
        ..j
    };
    let mut three = world.new_run(&j, Budget::default(), PREFIX);
    done(world.drive(&mut three, &small()));
    let third = world.net.lines("run-3");
    assert!(
        third.iter().all(|l| l.verdict == Verdict::Unchanged),
        "{third:?}"
    );
}

/// What a run's lines say: each line's key, member path, verdict and SHA-256.
fn said(world: &World, run: &str) -> Vec<(String, Option<String>, Verdict, String)> {
    world
        .net
        .lines(run)
        .into_iter()
        .map(|l| (l.origin.key, l.member.map(|m| m.path), l.verdict, l.sha256))
        .collect()
}

#[test]
fn a_run_killed_mid_walk_resumes_without_writing_a_member_twice() {
    let whole = World::new("walk-whole");
    zipped(&whole);
    let mut job = folder_job(&whole, "run-1");
    job.keep_archives = false;
    let mut run = whole.new_run(&job, Budget::default(), PREFIX);
    let trace = Trace::default();
    let how = How {
        trace: Some(&trace),
        ..small()
    };
    let r = done(whole.drive(&mut run, &how));
    assert_eq!(command::status_of(&r), "done");
    let batches = trace.borrow().len() - 1;
    let expected = json!(r.counters);
    let lines = said(&whole, "run-1");
    // Not kept: every member is held, so the zip's own bytes are not written.
    let own = whole
        .net
        .lines("run-1")
        .into_iter()
        .find(|l| l.member.is_none() && l.origin.key.ends_with(".zip"))
        .unwrap();
    assert_eq!(own.verdict, Verdict::NotKept);
    assert_eq!(own.extracted.as_ref().unwrap().members, 4);
    assert!(!whole.net.dest().contains_key(&blob_key(Z1).unwrap()));
    let blobs = |w: &World| w.net.dest_keys(pigeon_content::BLOBS);
    let walked = trace.borrow().iter().any(|(s, _)| {
        s["do"]
            .as_array()
            .is_some_and(|es| es.iter().any(|e| e["effect"] == "open"))
    });
    assert!(walked);

    for save_ms in [0, SAVE_MS] {
        for cut in 1..batches {
            let world = World::new("walk-cut");
            zipped(&world);
            let mut job = folder_job(&world, "run-1");
            job.keep_archives = false;
            let mut run = world.new_run(&job, Budget::default(), PREFIX);
            let how = How {
                cut_after: Some(cut),
                save_ms: Some(save_ms),
                ..small()
            };
            assert!(matches!(world.drive(&mut run, &how), Ended::Cut));
            // A new process: the zip it walked is gone, and read again from the folder.
            let mut again = resumed(&world, "run-1", Some("^0.5")).unwrap();
            let how = How {
                save_ms: Some(save_ms),
                ..small()
            };
            let r = done(world.drive(&mut again, &how));
            assert_eq!(command::status_of(&r), "done", "cut {cut}");
            assert_eq!(json!(r.counters), expected, "cut {cut}, save {save_ms}");
            assert_eq!(said(&world, "run-1"), lines, "cut {cut}, save {save_ms}");
            assert_eq!(blobs(&world), blobs(&whole), "cut {cut}");
            for (k, n) in world.net.created.borrow().iter() {
                assert!(
                    *n == 1 || !k.contains("blobs/"),
                    "cut {cut}: {k} written {n} times"
                );
            }
        }
    }
}

/// plan.md S3: a record that still selects `buckets.import` is told the migration before
/// anything runs here; renamed, it reads.
#[test]
fn a_record_under_the_former_name_is_told_the_migration() {
    const SPACE: &str =
        include_str!("../../../../capabilities/spaces/host/fixtures/hydrate/space.toml");
    const HOST: &str =
        include_str!("../../../../capabilities/spaces/host/fixtures/hydrate/host.toml");
    let tmp = Temp::new("renamed");
    std::fs::create_dir_all(tmp.0.join(".pigeon")).unwrap();
    std::fs::write(tmp.0.join(".pigeon/host.toml"), HOST).unwrap();
    let old = SPACE
        .replace("\"buckets.hydrate\"", "\"buckets.import\"")
        .replace("pin = \"^0.5\"", "pin = \"^0.4\"");
    assert!(old.contains("pin = \"^0.4\""), "{old}");
    std::fs::write(tmp.0.join(".pigeon/space.toml"), &old).unwrap();
    let e = super::command::space_imports(&tmp.0)
        .err()
        .expect("refused")
        .to_string();
    assert!(
        e.contains("buckets.import is now buckets.hydrate") && e.contains("pin = \"^0.5\""),
        "{e}"
    );
    std::fs::write(tmp.0.join(".pigeon/space.toml"), SPACE).unwrap();
    let sp = super::command::space_imports(&tmp.0).expect("reads");
    assert!(sp.selected.is_some());
}
