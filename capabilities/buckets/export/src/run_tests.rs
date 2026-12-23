//! The run against a fake host: an R2 source and a B2 destination in memory.

use std::collections::BTreeMap;

use pigeon_kit::machine::{Common, Machine, Reply, Step};
use pigeon_kit::{Env, Problem, Problems};
use pigeon_transfer::sha256_hex;
use serde_json::{Value, json};

use crate::job::tests::job;
use crate::machine::*;
use crate::{JobSpec, codes};

const MIB: u64 = 1024 * 1024;
/// Just over one PUT: two parts.
const BIG: u64 = 16 * MIB + 1000;

/// The bytes of a source object: the same for the same key and size.
fn bytes(key: &str, size: u64) -> Vec<u8> {
    let seed = key
        .bytes()
        .fold(7u8, |a, b| a.wrapping_mul(31).wrapping_add(b));
    (0..size)
        .map(|i| seed.wrapping_add((i % 251) as u8).wrapping_mul(3))
        .collect()
}

#[derive(Clone, Debug)]
struct Stored {
    size: u64,
    sha256: Option<String>,
}

#[derive(Default)]
struct UploadState {
    key: String,
    parts: BTreeMap<u32, (String, u64)>,
}

/// What the fake does when asked.
struct Fake {
    now_ms: i64,
    authorization: Value,
    buckets: Value,
    /// The source's keys and sizes, in the order R2 lists them.
    source: Vec<(String, u64)>,
    dest: BTreeMap<String, Stored>,
    uploads: BTreeMap<String, UploadState>,
    made: u32,
    aborted: Vec<String>,
    /// Effects by name that fail, how many times.
    failing: BTreeMap<&'static str, u32>,
    /// Effects by name B2 throttles (`503 SlowDown`), how many times, and the `Retry-After`
    /// it sends.
    throttling: BTreeMap<&'static str, u32>,
    retry_after: Option<&'static str>,
    /// The sleeps asked, in order.
    sleeps: Vec<u64>,
    /// Whether the destination refuses a write to an existing key (`if-none-match`).
    honours_inm: bool,
    /// Keys another writer puts first, the size it puts, when the run asks to write them.
    sneaks: BTreeMap<String, u64>,
    /// Whether a put stores one byte less than it was sent (a copy that does not verify).
    short: bool,
    page: usize,
    /// Every effect asked, by name, in order.
    calls: Vec<String>,
    asks: Vec<Ask>,
}

fn failed(what: &str) -> Outcome {
    Outcome::Reply(Reply::Failed {
        problems: Problems::one(Problem::error(codes::FAILED, format!("{what} failed"))),
    })
}

fn done() -> Outcome {
    Outcome::Reply(Reply::Done)
}

fn answer(a: Answer) -> Outcome {
    Outcome::Answer(a)
}

fn authorization(capabilities: &[&str]) -> Value {
    json!({
        "accountId": "0000a",
        "authorizationToken": "not-kept",
        "apiInfo": { "storageApi": {
            "apiUrl": "https://api004.backblazeb2.com",
            "s3ApiUrl": "https://s3.us-west-004.backblazeb2.com",
            "allowed": {
                "buckets": [{ "name": "photos-copy-a" }],
                "namePrefix": "from-r2/",
                "capabilities": capabilities,
            }
        }}
    })
}

fn lock(retention: Value) -> Value {
    json!({ "buckets": [{
        "bucketName": "photos-copy-a",
        "fileLockConfiguration": {
            "isClientAuthorizedToRead": true,
            "value": { "isFileLockEnabled": !retention.is_null(), "defaultRetention": retention }
        }
    }]})
}

const WRITES: &[&str] = &["listBuckets", "listFiles", "readFiles", "writeFiles"];

impl Fake {
    fn new() -> Self {
        Fake {
            now_ms: Env::test().now_ms,
            authorization: authorization(WRITES),
            buckets: lock(Value::Null),
            source: vec![
                ("2023/old.txt".into(), 5),
                ("2024/a.txt".into(), 10),
                ("2024/big.bin".into(), BIG),
                ("2024/c/d.jpg".into(), 300),
            ],
            dest: BTreeMap::new(),
            uploads: BTreeMap::new(),
            made: 0,
            aborted: Vec::new(),
            failing: BTreeMap::new(),
            throttling: BTreeMap::new(),
            retry_after: None,
            sleeps: Vec::new(),
            honours_inm: true,
            sneaks: BTreeMap::new(),
            short: false,
            page: 2,
            calls: Vec::new(),
            asks: Vec::new(),
        }
    }

    fn env(&self) -> Env {
        Env::test().with_now(self.now_ms)
    }

    fn size_of(&self, key: &str) -> Option<u64> {
        self.source.iter().find(|(k, _)| k == key).map(|(_, s)| *s)
    }

    fn answer(&mut self, effects: &[Effect]) -> Outcome {
        let mut out = done();
        self.now_ms += 100;
        for e in effects {
            match e {
                Effect::Common(Common::Sleep { ms }) => {
                    self.calls.push("sleep".into());
                    self.sleeps.push(*ms);
                    self.now_ms += i64::try_from(*ms).unwrap_or(0);
                }
                Effect::Common(c) => self.calls.push(c.kind().into()),
                Effect::Ask(a) => {
                    self.calls.push(a.name().into());
                    self.asks.push(a.clone());
                    if let Some(n) = self.failing.get_mut(a.name())
                        && *n > 0
                    {
                        *n -= 1;
                        return failed(a.name());
                    }
                    if let Some(n) = self.throttling.get_mut(a.name())
                        && *n > 0
                    {
                        *n -= 1;
                        return Outcome::Reply(Reply::Failed {
                            problems: Problems::one(pigeon_buckets_s3::answer_problem(
                                503,
                                "<Error><Code>SlowDown</Code><Message>Your account has made too many requests; try again later.</Message></Error>",
                                self.retry_after,
                                self.now_ms,
                            )),
                        });
                    }
                    out = self.ask(a);
                }
            }
        }
        out
    }

    fn sneak(&mut self, key: &str) -> bool {
        match self.sneaks.remove(key) {
            Some(size) => {
                self.dest.insert(key.into(), Stored { size, sha256: None });
                true
            }
            None => false,
        }
    }

    fn ask(&mut self, a: &Ask) -> Outcome {
        match a {
            Ask::CheckKey => answer(Answer::Authorized {
                value: self.authorization.clone(),
            }),
            Ask::Lock => answer(Answer::Buckets {
                value: self.buckets.clone(),
            }),
            Ask::ListSource {
                prefix,
                start_after,
                cursor,
                limit,
            } => {
                assert!(*limit >= 1);
                let all: Vec<&(String, u64)> = self
                    .source
                    .iter()
                    .filter(|(k, _)| k.starts_with(prefix.as_str()))
                    .filter(|(k, _)| start_after.as_ref().is_none_or(|a| k > a))
                    .collect();
                let from: usize = cursor.as_deref().map_or(0, |c| c.parse().unwrap_or(0));
                let objects: Vec<Entry> = all
                    .iter()
                    .skip(from)
                    .take(self.page)
                    .map(|(k, s)| Entry {
                        key: k.clone(),
                        size: *s,
                        etag: Some(format!("e-{k}")),
                    })
                    .collect();
                let to = from + objects.len();
                answer(Answer::Listed {
                    objects,
                    next: (to < all.len()).then(|| to.to_string()),
                })
            }
            Ask::ListDest { prefix, token, .. } => {
                let all: Vec<(&String, &Stored)> = self
                    .dest
                    .iter()
                    .filter(|(k, _)| k.starts_with(prefix.as_str()))
                    .collect();
                let from: usize = token.as_deref().map_or(0, |c| c.parse().unwrap_or(0));
                let objects: Vec<Entry> = all
                    .iter()
                    .skip(from)
                    .take(self.page)
                    .map(|(k, s)| Entry {
                        key: (*k).clone(),
                        size: s.size,
                        etag: None,
                    })
                    .collect();
                let to = from + objects.len();
                answer(Answer::Listed {
                    objects,
                    next: (to < all.len()).then(|| to.to_string()),
                })
            }
            Ask::Head { keys } => {
                assert!(keys.len() <= HEAD_KEYS);
                answer(Answer::Heads {
                    objects: keys
                        .iter()
                        .filter_map(|k| {
                            self.dest.get(k).map(|s| Found {
                                key: k.clone(),
                                size: s.size,
                                sha256: s.sha256.clone(),
                            })
                        })
                        .collect(),
                })
            }
            Ask::Put {
                source_key,
                dest_key,
                size,
                if_none_match,
                ..
            } => {
                assert!(!*if_none_match, "B2 answers 501 to if-none-match");
                assert!(*size <= SINGLE_MAX);
                if self.size_of(source_key) != Some(*size) {
                    return answer(Answer::SourceChanged {
                        size: self.size_of(source_key),
                    });
                }
                if self.sneak(dest_key) || (self.honours_inm && self.dest.contains_key(dest_key)) {
                    return answer(Answer::Exists);
                }
                let sha = sha256_hex(&bytes(source_key, *size));
                let stored = if self.short { size - 1 } else { *size };
                self.dest.insert(
                    dest_key.clone(),
                    Stored {
                        size: stored,
                        sha256: Some(sha.clone()),
                    },
                );
                answer(Answer::Put { sha256: sha })
            }
            Ask::CreateMultipart { dest_key, .. } => {
                if self.sneak(dest_key) || (self.honours_inm && self.dest.contains_key(dest_key)) {
                    return answer(Answer::Exists);
                }
                self.made += 1;
                let id = format!("up-{}", self.made);
                self.uploads.insert(
                    id.clone(),
                    UploadState {
                        key: dest_key.clone(),
                        ..UploadState::default()
                    },
                );
                answer(Answer::Created { upload_id: id })
            }
            Ask::PutPart {
                source_key,
                upload_id,
                part,
                offset,
                length,
                last,
                sha_state,
                ..
            } => {
                let Some(size) = self.size_of(source_key) else {
                    return answer(Answer::SourceChanged { size: None });
                };
                let all = bytes(source_key, size);
                let chunk = &all[*offset as usize..(*offset + *length) as usize];
                let Some(up) = self.uploads.get_mut(upload_id) else {
                    return failed("no such upload");
                };
                up.parts.insert(*part, (format!("\"p{part}\""), *length));
                let mut d = sha_state.clone();
                assert_eq!(d.bytes(), *offset, "the state is the bytes before the part");
                if *last {
                    answer(Answer::PartPut {
                        etag: format!("\"p{part}\""),
                        sha_state: None,
                        sha256: d.finish(chunk),
                    })
                } else {
                    d.update(chunk).expect("a whole number of blocks");
                    answer(Answer::PartPut {
                        etag: format!("\"p{part}\""),
                        sha_state: Some(d),
                        sha256: None,
                    })
                }
            }
            Ask::Complete {
                dest_key,
                upload_id,
                parts,
            } => {
                let Some(up) = self.uploads.remove(upload_id) else {
                    return failed("no such upload");
                };
                assert_eq!(&up.key, dest_key);
                let numbers: Vec<u32> = parts.iter().map(|p| p.number).collect();
                assert_eq!(numbers, up.parts.keys().copied().collect::<Vec<_>>());
                for p in parts {
                    assert_eq!(up.parts[&p.number].0, p.etag);
                }
                let size = up.parts.values().map(|(_, l)| l).sum();
                self.dest
                    .insert(dest_key.clone(), Stored { size, sha256: None });
                done()
            }
            Ask::Abort { upload_id, .. } => {
                self.uploads.remove(upload_id);
                self.aborted.push(upload_id.clone());
                done()
            }
        }
    }

    fn ran(&self, name: &str) -> usize {
        self.calls.iter().filter(|c| *c == name).count()
    }
}

/// Steps until the run ends.
fn drive(m: &mut Export, fake: &mut Fake) -> Report {
    let mut outcome = None;
    for _ in 0..100_000 {
        let env = fake.env();
        match m.step(&env, outcome.take()) {
            Step::Do(effects) => outcome = Some(fake.answer(&effects)),
            Step::Wait => panic!("the run waits"),
            Step::Done(r) => return r,
        }
    }
    panic!("the run did not end");
}

fn run(job: JobSpec, fake: &mut Fake) -> Report {
    assert!(job.check().is_empty(), "{}", job.check());
    drive(&mut Export::new(job), fake)
}

#[test]
fn a_fresh_copy_of_small_and_large_objects() {
    let mut fake = Fake::new();
    let r = run(job(), &mut fake);
    assert_eq!(r.ending, Ending::Done, "{r:?}");
    assert!(r.complete(), "{r:?}");
    let c = &r.counts;
    assert_eq!(
        (c.listed, c.copied, c.same, c.conflict, c.failed),
        (3, 3, 0, 0, 0)
    );
    assert_eq!(c.bytes_copied, 10 + BIG + 300);
    assert_eq!(c.parts, 2);
    // Under the destination's prefix, less the source's; the key outside it is not copied.
    let keys: Vec<&str> = fake.dest.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        ["from-r2/a.txt", "from-r2/big.bin", "from-r2/c/d.jpg"]
    );
    // A single put keeps its SHA-256 as metadata; a multipart's is in the report.
    assert_eq!(
        fake.dest["from-r2/a.txt"].sha256.as_deref(),
        Some(sha256_hex(&bytes("2024/a.txt", 10)).as_str())
    );
    assert_eq!(fake.dest["from-r2/big.bin"].sha256, None);
    assert_eq!(r.multipart.len(), 1);
    let line = &r.multipart[0];
    assert_eq!(
        (
            line.key.as_str(),
            line.dest_key.as_str(),
            line.size,
            line.parts
        ),
        ("2024/big.bin", "from-r2/big.bin", BIG, 2)
    );
    assert_eq!(line.sha256, sha256_hex(&bytes("2024/big.bin", BIG)));
    // Every key HEADed before it was written, every write verified by a HEAD after.
    assert_eq!(fake.ran("put"), 2);
    assert_eq!(fake.ran("create_multipart"), 1);
    assert_eq!(fake.ran("complete"), 1);
    assert!(fake.ran("head") >= 2 + 3);
    assert_eq!(fake.ran("abort"), 0);
    let cmp = r.comparison.clone().expect("compared");
    assert_eq!((cmp.same, cmp.missing, cmp.extra), (3, 0, 0));
    // The key's token is not kept.
    assert!(
        !serde_json::to_string(&r)
            .expect("json")
            .contains("not-kept")
    );
    assert!(fake.ran("checkpoint") >= 2 && fake.ran("progress") >= 2);
}

#[test]
fn a_lost_isolate_resumes_mid_multipart() {
    let mut fake = Fake::new();
    let mut m = Export::new(job());
    let mut outcome = None;
    // Step until the second part is asked: the first one is done.
    let asked = loop {
        match m.step(&fake.env(), outcome.take()) {
            Step::Do(effects) => {
                if effects
                    .iter()
                    .any(|e| matches!(e, Effect::Ask(Ask::PutPart { part: 2, .. })))
                {
                    break effects;
                }
                outcome = Some(fake.answer(&effects));
            }
            other => panic!("{other:?}"),
        }
    };
    // The isolate is lost before the part's answer: the snapshot asks it again, the same.
    let saved = m.save();
    let text = serde_json::to_string(&saved).expect("json");
    assert!(text.contains("up-1"), "the upload id is kept");
    assert!(text.contains(r#"\"p1\""#), "the first part's etag is kept");
    let mut again = Export::load(saved).expect("loads");
    let Step::Do(effects) = again.step(&fake.env(), None) else {
        panic!("asks");
    };
    assert_eq!(effects, asked);
    let Some(Effect::Ask(Ask::PutPart {
        sha_state, offset, ..
    })) = effects.last()
    else {
        panic!("a part");
    };
    assert_eq!(sha_state.bytes(), *offset);
    let outcome = fake.answer(&effects);
    again.step(&fake.env(), Some(outcome));
    let r = drive(&mut again, &mut fake);
    assert!(r.complete(), "{r:?}");
    assert_eq!(fake.made, 1, "one upload, not begun again");
    assert_eq!(
        r.multipart[0].sha256,
        sha256_hex(&bytes("2024/big.bin", BIG))
    );
}

#[test]
fn a_key_already_there_of_the_same_size_is_not_written() {
    let mut fake = Fake::new();
    fake.dest.insert(
        "from-r2/a.txt".into(),
        Stored {
            size: 10,
            sha256: None,
        },
    );
    let r = run(job(), &mut fake);
    assert_eq!((r.counts.copied, r.counts.same), (2, 1));
    assert_eq!(r.counts.same_bytes, 10);
    assert!(
        !fake
            .asks
            .iter()
            .any(|a| matches!(a, Ask::Put { dest_key, .. } if dest_key == "from-r2/a.txt"))
    );
    assert!(r.complete(), "{r:?}");
}

#[test]
fn a_key_of_another_size_is_reported_and_left() {
    let mut fake = Fake::new();
    fake.dest.insert(
        "from-r2/a.txt".into(),
        Stored {
            size: 99,
            sha256: Some("theirs".into()),
        },
    );
    let r = run(job(), &mut fake);
    assert_eq!(r.ending, Ending::Done);
    assert_eq!((r.counts.copied, r.counts.conflict), (2, 1));
    assert_eq!(
        r.conflicts,
        [Conflict {
            key: "2024/a.txt".into(),
            dest_key: "from-r2/a.txt".into(),
            size: 10,
            dest_size: 99
        }]
    );
    assert_eq!(fake.dest["from-r2/a.txt"].size, 99);
    assert_eq!(fake.dest["from-r2/a.txt"].sha256.as_deref(), Some("theirs"));
    assert!(r.problems.codes().contains(&"buckets.export.conflict"));
    assert_eq!(r.comparison.as_ref().map(|c| c.size_differs), Some(1));
    assert!(!r.complete());
}

#[test]
fn a_write_raced_by_another_is_headed_again() {
    let mut fake = Fake::new();
    fake.sneaks.insert("from-r2/c/d.jpg".into(), 300);
    fake.sneaks.insert("from-r2/big.bin".into(), 7);
    let r = run(job(), &mut fake);
    assert_eq!(r.counts.raced, 2);
    assert_eq!(
        (r.counts.copied, r.counts.same, r.counts.conflict),
        (1, 1, 1)
    );
    assert_eq!(fake.made, 0);
}

#[test]
fn a_failed_part_is_tried_again_and_goes_through() {
    let mut fake = Fake::new();
    fake.failing.insert("put_part", 2);
    let r = run(job(), &mut fake);
    assert!(r.complete(), "{r:?}");
    assert_eq!(fake.ran("put_part"), 4);
    assert_eq!(fake.ran("sleep"), 2);
    assert_eq!(fake.made, 1);
}

/// B2 throttling a part (`503 SlowDown`) eight times: waited out patiently, never a failed
/// try; the copy completes, the throttles are counted with their waits.
#[test]
fn a_throttled_part_is_waited_out_and_not_counted_failed() {
    let mut fake = Fake::new();
    fake.throttling.insert("put_part", 8);
    let r = run(job(), &mut fake);
    assert!(r.complete(), "{r:?}");
    assert_eq!(r.counts.failed, 0);
    assert_eq!(r.counts.throttled, 8);
    assert_eq!(fake.ran("put_part"), 2 + 8);
    assert_eq!(fake.sleeps.len(), 8);
    assert_eq!(r.counts.throttle_ms, fake.sleeps.iter().sum::<u64>());
    for (i, ms) in fake.sleeps.iter().enumerate() {
        let ceiling = (2_000u64 << i).min(pigeon_buckets_s3::THROTTLE_CAP_MS);
        assert!(
            (pigeon_buckets_s3::THROTTLE_MIN_MS..=ceiling).contains(ms),
            "{i}: {ms}"
        );
    }
    // A record before throttles were counted reads as none.
    let mut v = serde_json::to_value(&r.counts).unwrap();
    assert!(v.get("throttled").is_some());
    v.as_object_mut().unwrap().remove("throttled");
    v.as_object_mut().unwrap().remove("throttle_ms");
    let old: Counts = serde_json::from_value(v).unwrap();
    assert_eq!((old.throttled, old.throttle_ms), (0, 0));
}

/// A `Retry-After` is waited, at most five minutes; a HEAD batch throttled is not failed.
#[test]
fn retry_after_is_honoured_for_the_destination() {
    let mut fake = Fake::new();
    fake.throttling.insert("head", 2);
    fake.retry_after = Some("900");
    let r = run(job(), &mut fake);
    assert!(r.complete(), "{r:?}");
    assert_eq!(fake.sleeps, [300_000, 300_000]);
    assert_eq!(r.counts.throttle_ms, 600_000);
}

/// B2 that never stops throttling a single put: after `THROTTLE_TRIES` throttles each of
/// its `ATTEMPTS` tries, the key is failed with the throttle as its reason.
#[test]
fn a_put_throttled_without_end_is_failed() {
    let mut fake = Fake::new();
    fake.throttling.insert("put", 1_000);
    let r = run(job(), &mut fake);
    assert_eq!(r.ending, Ending::Done);
    // Each of its small objects (the large one goes in parts).
    assert_eq!(r.counts.failed, 2);
    assert_eq!(r.counts.throttled, 2 * u64::from(THROTTLE_TRIES * ATTEMPTS));
    assert!(r.failures[0].reason.contains("SlowDown"), "{r:?}");
    assert!(r.counts.throttle_ms > 20 * 60_000);
}

#[test]
fn a_part_that_keeps_failing_aborts_its_upload() {
    let mut fake = Fake::new();
    fake.failing.insert("put_part", 99);
    let r = run(job(), &mut fake);
    assert_eq!(r.ending, Ending::Done);
    assert_eq!((r.counts.copied, r.counts.failed), (2, 1));
    assert_eq!(fake.aborted, ["up-1"]);
    assert_eq!(fake.ran("put_part"), ATTEMPTS as usize);
    assert_eq!(r.failures[0].key, "2024/big.bin");
    assert!(r.failures[0].reason.contains("put_part failed"), "{r:?}");
    assert!(!r.complete());
}

#[test]
fn a_failed_complete_is_aborted() {
    let mut fake = Fake::new();
    fake.failing.insert("complete", 99);
    let r = run(job(), &mut fake);
    assert_eq!(r.ending, Ending::Done);
    assert_eq!((r.counts.copied, r.counts.failed), (2, 1));
    assert_eq!(fake.ran("complete"), ATTEMPTS as usize);
    assert_eq!(fake.aborted, ["up-1"]);
    assert!(fake.uploads.is_empty());
    assert!(!fake.dest.contains_key("from-r2/big.bin"));
    let f = &r.failures[0];
    assert_eq!((f.key.as_str(), f.size), ("2024/big.bin", BIG));
    assert!(f.reason.starts_with("not verified"), "{f:?}");
    assert_eq!(r.comparison.as_ref().map(|c| c.missing), Some(1));
    assert!(!r.complete());
}

#[test]
fn a_copy_that_does_not_verify_is_failed_and_kept() {
    let mut fake = Fake::new();
    fake.short = true;
    let r = run(job(), &mut fake);
    assert_eq!((r.counts.copied, r.counts.failed), (1, 2));
    assert!(r.problems.codes().contains(&"buckets.export.verify"));
    // Nothing is deleted: what was written stays, and shows in the comparison.
    assert_eq!(fake.dest["from-r2/a.txt"].size, 9);
    assert!(!r.complete());
}

#[test]
fn a_dry_run_asks_nothing_that_writes() {
    let mut fake = Fake::new();
    fake.dest.insert(
        "from-r2/a.txt".into(),
        Stored {
            size: 10,
            sha256: None,
        },
    );
    let mut j = job();
    j.dry_run = true;
    let r = run(j, &mut fake);
    assert_eq!(r.ending, Ending::Done);
    assert!(fake.asks.iter().all(|a| !a.writes()), "{:?}", fake.calls);
    assert_eq!(fake.ran("list_dest"), 0);
    assert_eq!(fake.dest.len(), 1);
    let c = &r.counts;
    assert_eq!(
        (c.would_copy, c.would_copy_bytes, c.same, c.copied),
        (2, BIG + 300, 1, 0)
    );
    assert!(r.comparison.is_none());
    assert!(!r.complete());
}

#[test]
fn a_default_retention_is_refused_unless_accepted() {
    let retention = json!({ "mode": "governance", "period": { "duration": 30, "unit": "days" } });
    let mut fake = Fake::new();
    fake.buckets = lock(retention.clone());
    let r = run(job(), &mut fake);
    assert_eq!(r.ending, Ending::Failed);
    assert_eq!(r.problems.codes(), ["buckets.export.retention"]);
    assert_eq!(fake.ran("list_source"), 0);
    assert!(fake.dest.is_empty());

    let mut fake = Fake::new();
    fake.buckets = lock(retention);
    let mut j = job();
    j.accept_retention = true;
    let r = run(j, &mut fake);
    assert!(r.complete(), "{r:?}");
    assert!(r.notes.iter().any(|n| n.contains("locked for 30 days")));
    assert_eq!(
        r.lock.and_then(|l| l.default_retention).map(|d| d.days),
        Some(30)
    );
}

#[test]
fn an_unreadable_lock_is_noted() {
    let mut fake = Fake::new();
    fake.buckets = json!({ "buckets": [{
        "bucketName": "photos-copy-a",
        "fileLockConfiguration": { "isClientAuthorizedToRead": false }
    }]});
    let r = run(job(), &mut fake);
    assert!(r.complete(), "{r:?}");
    assert!(r.notes.iter().any(|n| n.contains("not readable")));
}

#[test]
fn a_key_that_may_delete_is_refused() {
    let mut fake = Fake::new();
    let mut caps = WRITES.to_vec();
    caps.push("deleteFiles");
    fake.authorization = authorization(&caps);
    let r = run(job(), &mut fake);
    assert_eq!(r.ending, Ending::Failed);
    let codes = r.problems.codes();
    assert!(codes.contains(&"buckets.backblaze.write_key"), "{codes:?}");
    assert!(codes.contains(&"buckets.export.key"), "{codes:?}");
    assert_eq!(fake.calls, ["check_key"]);
}

#[test]
fn a_key_that_cannot_be_authorized_fails_the_run() {
    let mut fake = Fake::new();
    fake.failing.insert("check_key", 99);
    let r = run(job(), &mut fake);
    assert_eq!(r.ending, Ending::Failed);
    assert!(r.problems.codes().contains(&"buckets.export.key"));
    assert_eq!(fake.ran("check_key"), ATTEMPTS as usize);
}

#[test]
fn the_budget_stops_the_run_and_a_resume_goes_on() {
    let mut fake = Fake::new();
    let mut j = job();
    j.max_writes = Some(1);
    let r = run(j.clone(), &mut fake);
    assert_eq!(r.ending, Ending::Stopped);
    assert_eq!(r.counts.copied, 1);
    assert_eq!(r.after.as_deref(), Some("2024/a.txt"));
    assert_eq!(r.problems.codes(), ["buckets.export.budget"]);
    assert!(r.comparison.is_none());

    // By bytes: the large object would pass them.
    let mut fake2 = Fake::new();
    let mut jb = job();
    jb.max_bytes = Some(BIG);
    let rb = run(jb, &mut fake2);
    assert_eq!(rb.ending, Ending::Stopped);
    assert_eq!(rb.counts.copied, 1);
    assert!(
        rb.problems
            .iter()
            .any(|p| p.message.contains("2024/big.bin"))
    );

    // A run that continues the first, from its last key.
    let mut next = job();
    next.run = "20261221-export-home-a-photos-0a1b2d".into();
    next.resume = r.resume();
    let r2 = run(next, &mut fake);
    assert_eq!(r2.counts.listed, 2, "listed after the key it resumed from");
    assert_eq!(r2.counts.copied, 2);
    assert!(fake.asks.iter().any(|a| matches!(
        a,
        Ask::ListSource { start_after: Some(k), .. } if k == "2024/a.txt"
    )));
    assert!(r2.complete(), "{r2:?}");
}

#[test]
fn the_approved_time_stops_the_run_between_objects() {
    let mut fake = Fake::new();
    let mut j = job();
    j.max_minutes = 1;
    let mut m = Export::new(j);
    // The first step starts the clock; then the time runs out before the walk.
    let Step::Do(e) = m.step(&fake.env(), None) else {
        panic!()
    };
    let o = fake.answer(&e);
    fake.now_ms += 60_000;
    m.step(&fake.env(), Some(o));
    let r = drive(&mut m, &mut fake);
    assert_eq!(r.ending, Ending::Stopped);
    assert_eq!(r.problems.codes(), ["buckets.export.time"]);
    assert!(fake.dest.is_empty());
}

#[test]
fn a_stop_mid_multipart_aborts_the_upload() {
    let mut fake = Fake::new();
    let mut m = Export::new(job());
    let mut outcome = None;
    loop {
        match m.step(&fake.env(), outcome.take()) {
            Step::Do(effects) => {
                let part = effects
                    .iter()
                    .any(|e| matches!(e, Effect::Ask(Ask::PutPart { .. })));
                outcome = Some(fake.answer(&effects));
                if part {
                    break;
                }
            }
            other => panic!("{other:?}"),
        }
    }
    m.stop();
    let r = {
        let env = fake.env();
        match m.step(&env, outcome.take()) {
            Step::Do(effects) => {
                let o = fake.answer(&effects);
                let mut o = Some(o);
                loop {
                    match m.step(&fake.env(), o.take()) {
                        Step::Do(e) => o = Some(fake.answer(&e)),
                        Step::Done(r) => break r,
                        Step::Wait => panic!("waits"),
                    }
                }
            }
            Step::Done(r) => r,
            Step::Wait => panic!("waits"),
        }
    };
    assert_eq!(r.ending, Ending::Stopped);
    assert_eq!(fake.aborted, ["up-1"]);
    assert_eq!(
        r.after.as_deref(),
        Some("2024/a.txt"),
        "the big one is not decided"
    );
    assert_eq!(r.counts.failed, 0);
}

#[test]
fn shards_split_the_keys_and_the_budget() {
    let mut fake = Fake::new();
    for i in 0..20 {
        fake.source.push((format!("2024/s/{i:02}.txt"), 1 + i));
    }
    fake.page = 7;
    let mut parent = job();
    parent.shards = Some(3);
    parent.max_writes = Some(100);
    let shards = parent.shards(3).expect("shards");
    assert_eq!(
        shards
            .iter()
            .map(|s| s.max_writes.unwrap_or(0))
            .sum::<u64>(),
        100
    );
    let mut copied = 0;
    let mut reports = Vec::new();
    for s in shards {
        let r = run(s, &mut fake);
        assert!(r.complete(), "{r:?}");
        copied += r.counts.copied;
        // Each compares its own keys only.
        let c = r.comparison.clone().expect("compared");
        assert_eq!(c.source_objects, r.counts.listed);
        reports.push(r);
    }
    assert_eq!(copied, 23);
    assert_eq!(fake.dest.len(), 23);
    assert!(reports.iter().all(|r| r.counts.copied < 23));

    // A tight budget, split: each shard stops at its own part.
    let mut fake = Fake::new();
    for i in 0..20 {
        fake.source.push((format!("2024/s/{i:02}.txt"), 1 + i));
    }
    let mut parent = job();
    parent.max_writes = Some(3);
    for s in parent.shards(3).expect("shards") {
        let r = run(s, &mut fake);
        assert_eq!(r.ending, Ending::Stopped, "{r:?}");
        assert_eq!(r.counts.copied, 1);
    }
    assert_eq!(fake.dest.len(), 3);
}

#[test]
fn an_r2_listing_out_of_order_is_copied_and_compared() {
    let mut fake = Fake::new();
    // R2 lists `a.docx-DJ-F.docx` before `a.docx`, which byte order puts first.
    fake.source = vec![
        ("2024/a.docx-DJ-F.docx".into(), 4),
        ("2024/a.docx".into(), 3),
        ("2024/b.docx".into(), 2),
    ];
    fake.page = 1;
    let r = run(job(), &mut fake);
    assert_eq!(r.counts.copied, 3);
    let c = r.comparison.clone().expect("compared");
    assert_eq!((c.same, c.missing, c.extra, c.unplaced), (3, 0, 0, 0));
    assert!(r.complete(), "{r:?}");
}

#[test]
fn a_destination_with_keys_of_its_own_is_still_complete() {
    let mut fake = Fake::new();
    fake.dest.insert(
        "from-r2/theirs.txt".into(),
        Stored {
            size: 1,
            sha256: None,
        },
    );
    let r = run(job(), &mut fake);
    assert_eq!(r.comparison.as_ref().map(|c| c.extra), Some(1));
    assert!(r.complete(), "{r:?}");
    assert_eq!(fake.dest["from-r2/theirs.txt"].size, 1);
}

#[test]
fn a_source_object_that_changes_is_failed() {
    let mut fake = Fake::new();
    let mut m = Export::new(job());
    let mut outcome = None;
    // Change `a.txt` once it is HEADed, before its put.
    let r = loop {
        match m.step(&fake.env(), outcome.take()) {
            Step::Do(effects) => {
                if effects
                    .iter()
                    .any(|e| matches!(e, Effect::Ask(Ask::Put { source_key, .. }) if source_key == "2024/a.txt"))
                {
                    fake.source[1].1 = 11;
                }
                outcome = Some(fake.answer(&effects));
            }
            Step::Done(r) => break r,
            Step::Wait => panic!("waits"),
        }
    };
    assert_eq!(r.counts.failed, 1);
    assert!(r.failures[0].reason.contains("changed"), "{r:?}");
}

#[test]
fn the_report_is_complete_only_when_all_is_there() {
    let mut fake = Fake::new();
    let r = run(job(), &mut fake);
    assert!(r.complete());
    let mut x = r.clone();
    x.counts.failed = 1;
    assert!(!x.complete());
    let mut x = r.clone();
    x.ending = Ending::Stopped;
    assert!(!x.complete());
    let mut x = r.clone();
    x.comparison = None;
    assert!(!x.complete());
    let mut x = r.clone();
    if let Some(c) = x.comparison.as_mut() {
        c.missing = 1;
    }
    assert!(!x.complete());
    assert!(r.resume().is_none());
}

#[test]
fn a_listing_that_never_goes_on_fails_the_run() {
    let mut fake = Fake::new();
    let mut m = Export::new(job());
    let mut outcome = None;
    let r = loop {
        match m.step(&fake.env(), outcome.take()) {
            Step::Do(effects) => {
                let o = fake.answer(&effects);
                outcome = Some(match (effects.last(), o) {
                    (
                        Some(Effect::Ask(Ask::ListSource {
                            cursor: Some(c), ..
                        })),
                        Outcome::Answer(Answer::Listed { objects, .. }),
                    ) => Outcome::Answer(Answer::Listed {
                        objects,
                        next: Some(c.clone()),
                    }),
                    (_, o) => o,
                });
            }
            Step::Done(r) => break r,
            Step::Wait => panic!("waits"),
        }
    };
    assert_eq!(r.ending, Ending::Failed);
    assert_eq!(r.problems.codes(), ["buckets.export.list"]);
}

#[test]
fn part_sizes_keep_within_ten_thousand_parts() {
    assert_eq!(part_size(BIG), Some(16 * MIB));
    let huge = 10_000 * 16 * MIB + 1;
    let p = part_size(huge).expect("a size");
    assert!(huge.div_ceil(p) <= 10_000 && p % MIB == 0);
    assert_eq!(part_size(u64::MAX), None);
}

#[test]
fn a_head_batch_that_keeps_failing_fails_its_keys_and_the_walk_goes_on() {
    let mut fake = Fake::new();
    // The first page's HEAD (`2024/a.txt`, `2024/big.bin`) fails every try; the rest answer.
    fake.failing.insert("head", ATTEMPTS);
    let r = run(job(), &mut fake);
    assert_eq!(r.ending, Ending::Done, "{r:?}");
    assert!(!r.complete(), "{r:?}");
    let c = &r.counts;
    assert_eq!((c.listed, c.copied, c.failed), (3, 1, 2), "{r:?}");
    let failed: Vec<(&str, &str, u64)> = r
        .failures
        .iter()
        .map(|f| (f.key.as_str(), f.dest_key.as_str(), f.size))
        .collect();
    assert_eq!(
        failed,
        [
            ("2024/a.txt", "from-r2/a.txt", 10),
            ("2024/big.bin", "from-r2/big.bin", BIG)
        ]
    );
    assert!(
        r.failures
            .iter()
            .all(|f| f.reason == "head failed: head failed"),
        "{r:?}"
    );
    assert_eq!(fake.ran("sleep"), 2);
    // Nothing failed keys were written; the next page's key was.
    assert_eq!(fake.dest.keys().collect::<Vec<_>>(), ["from-r2/c/d.jpg"]);
    assert_eq!(r.comparison.as_ref().map(|c| c.missing), Some(2));
    assert!(r.problems.codes().contains(&"buckets.export.failed"));
    assert!(
        r.notes
            .iter()
            .any(|n| n.contains("a HEAD of 2 keys failed"))
    );
    // A later run HEADs them again, and copies them.
    let again = run(job(), &mut fake);
    assert!(again.complete(), "{again:?}");
    assert_eq!((again.counts.copied, again.counts.same), (2, 1));
}

#[test]
fn heads_that_fail_batch_after_batch_fail_the_run() {
    let mut fake = Fake::new();
    fake.source = (0..20).map(|i| (format!("2024/k{i:02}.txt"), 10)).collect();
    fake.failing.insert("head", 99);
    let r = run(job(), &mut fake);
    assert_eq!(r.ending, Ending::Failed, "{r:?}");
    let batches = HEAD_FAILS_MAX as usize;
    assert_eq!(fake.ran("head"), batches * ATTEMPTS as usize);
    // The batches before the last are counted failed; the last fails the run.
    assert_eq!(r.counts.failed, (batches as u64 - 1) * 2);
    assert!(fake.dest.is_empty());
    assert!(r.problems.codes().contains(&"buckets.export.failed"));
    assert!(
        r.problems
            .iter()
            .any(|p| p.message.contains("5 batches in a row")),
        "{r:?}"
    );
}

#[test]
fn a_head_that_answers_starts_the_count_again() {
    let mut fake = Fake::new();
    fake.source = (0..20).map(|i| (format!("2024/k{i:02}.txt"), 10)).collect();
    let mut m = Export::new(job());
    let mut outcome = None;
    // Every walk HEAD batch fails but every fifth; a verify's HEAD answers.
    let mut batch = 0u32;
    let r = loop {
        match m.step(&fake.env(), outcome.take()) {
            Step::Do(effects) => {
                let walk_head = m.work.is_none()
                    && effects
                        .iter()
                        .any(|e| matches!(e, Effect::Ask(Ask::Head { .. })));
                if walk_head {
                    if m.attempt == 0 {
                        batch += 1;
                    }
                    if batch % HEAD_FAILS_MAX != 0 {
                        fake.calls.push("head".into());
                        outcome = Some(failed("head"));
                        continue;
                    }
                }
                outcome = Some(fake.answer(&effects));
            }
            Step::Done(r) => break r,
            Step::Wait => panic!("waits"),
        }
    };
    assert_eq!(r.ending, Ending::Done, "{r:?}");
    assert_eq!(batch, 10);
    assert_eq!((r.counts.copied, r.counts.failed), (4, 16), "{r:?}");
}

#[test]
fn snapshots_without_head_fails_load() {
    let mut fake = Fake::new();
    let mut m = Export::new(job());
    // Into the walk: listed, HEAD asked.
    let mut outcome = None;
    while !matches!(m.asked.first(), Some(Effect::Ask(Ask::Head { .. }))) {
        let Step::Do(effects) = m.step(&fake.env(), outcome.take()) else {
            panic!("ended");
        };
        outcome = Some(fake.answer(&effects));
    }
    let saved = m.save();
    assert!(saved.get("head_fails").is_none(), "{saved}");
    let loaded = Export::load(saved.clone()).expect("loads");
    assert_eq!(loaded, m);
    // A snapshot that holds one reads it back.
    let mut with = saved;
    with["head_fails"] = json!(2);
    assert_eq!(Export::load(with).expect("loads").head_fails, 2);
    // And the run goes on from the old snapshot.
    let mut loaded = loaded;
    let r = drive(&mut loaded, &mut fake);
    assert!(r.complete(), "{r:?}");
}
