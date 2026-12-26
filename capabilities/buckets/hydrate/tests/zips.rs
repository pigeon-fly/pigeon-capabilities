//! Zips walked by ranges (plan.md X): against a host that reads real zips, as the worker
//! does, every walk records what the walk of a zip held whole records, its lines given to
//! the manifest as they are decided.

use pigeon_buckets_hydrate::{
    Answer, Answered, Ask, DirAt, Effect, File, Import, Outcome, SINGLE_MAX, SPILL_LINES,
};
use pigeon_content_archive::zip::{self, Made, build};
use pigeon_content_archive::{Inflate, Signs, Tail};
use pigeon_kit::machine::{Common, Reply};
use pigeon_kit::{Env, Machine, Run, Step};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const RUN: &str = "20261204-backblaze-home-a-example-source-bucket-0a1b2c";
const P: &str = "example/takeout-2025-12-29";

fn job(extra: Value) -> Value {
    let mut job = json!({"run": RUN, "space": "home-a",
      "source": {"kind": "s3", "account": "backblaze:home-a",
        "endpoint": "https://s3.us-west-004.backblazeb2.com", "region": "us-west-004",
        "bucket": "example-source-bucket", "prefix": format!("{P}/")},
      "dest": {"endpoint": "https://00000000000000000000000000000001.r2.cloudflarestorage.com",
        "bucket": "example-backup-bucket"}});
    if let (Some(j), Some(e)) = (job.as_object_mut(), extra.as_object()) {
        j.extend(e.clone());
    }
    json!({ "job": job })
}

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn metrics(bytes: &[u8]) -> Value {
    let (mime, kind) = pigeon_content::sniff(&bytes[..bytes.len().min(4096)]);
    json!({"size": bytes.len(), "sha256": sha(bytes), "mime": mime, "kind": kind})
}

/// A source and a content bucket that hold real bytes, answering as the worker does: a zip
/// held whole is read with `zip::directory`; one read by ranges, a page of its directory at
/// a time and its members inflated as a stream.
#[derive(Default)]
struct Host {
    objects: Vec<(String, Vec<u8>)>,
    known: BTreeMap<String, Value>,
    blobs: BTreeMap<String, Vec<u8>>,
    staged: BTreeMap<String, Vec<u8>>,
    parts: Vec<String>,
    checkpoints: Vec<Value>,
    asked: BTreeMap<String, u32>,
}

impl Host {
    fn new(objects: Vec<(&str, Vec<u8>)>) -> Host {
        Host {
            objects: objects
                .into_iter()
                .map(|(k, b)| (format!("{P}/{k}"), b))
                .collect(),
            ..Host::default()
        }
    }

    fn object(&self, key: &str) -> &[u8] {
        &self.objects.iter().find(|o| o.0 == key).expect("listed").1
    }

    fn zip(&self, zip: &pigeon_buckets_hydrate::ZipRef) -> Vec<u8> {
        let bytes = match &zip.blob {
            Some(blob) => self.blobs.get(blob).expect("a stored zip").clone(),
            None => self.object(&zip.from).to_vec(),
        };
        assert_eq!(sha(&bytes), zip.sha256, "the zip asked for");
        bytes
    }

    fn staged(&mut self, bytes: Vec<u8>) -> Outcome {
        let m = metrics(&bytes);
        self.staged.insert(sha(&bytes), bytes);
        answer(json!({"answer": "staged", "metrics": m}))
    }

    fn answer(&mut self, ask: &Ask) -> Outcome {
        *self.asked.entry(kind(ask).into()).or_default() += 1;
        let done = Outcome::Reply(Reply::Done);
        match ask {
            Ask::List { .. } => {
                let objects: Vec<Value> = self
                    .objects
                    .iter()
                    .map(|(k, b)| json!({"key": k, "size": b.len(), "etag": format!("e-{k}"), "last_modified": "2025-12-29T10:00:00Z"}))
                    .collect();
                answer(json!({"answer": "listed", "objects": objects}))
            }
            Ask::Probe { keys, .. } => {
                let objects: Vec<Value> = self
                    .objects
                    .iter()
                    .filter(|(k, _)| keys.contains(k))
                    .map(|(k, b)| json!({"key": k, "size": b.len(), "etag": format!("e-{k}"), "last_modified": "2025-12-29T10:00:00Z"}))
                    .collect();
                answer(json!({"answer": "probed", "objects": objects}))
            }
            Ask::Lookup { keys, .. } => {
                let known: BTreeMap<&String, &Value> = keys
                    .iter()
                    .filter_map(|k| self.known.get(k).map(|v| (k, v)))
                    .collect();
                answer(json!({"answer": "known", "known": known}))
            }
            Ask::Stage {
                key, member: None, ..
            } => {
                let bytes = self.object(key).to_vec();
                self.staged(bytes)
            }
            Ask::Stage {
                key,
                member: Some(m),
                size,
                ..
            } => {
                let bytes = self.object(key).to_vec();
                let dir = zip::directory(&bytes).expect("a zip");
                let entry = &dir.entries[usize::try_from(m.index).expect("fits")];
                let inflated = zip::member(&bytes, entry, *size).expect("a member");
                self.staged(inflated)
            }
            Ask::Open { from, sha256 } => {
                let bytes = self.object(from);
                assert_eq!(&sha(bytes), sha256);
                let dir = zip::directory(bytes).expect("a zip");
                answer(
                    json!({"answer": "directory", "entries": dir.raws(), "hides": dir.hides, "mimetype": dir.mimetype}),
                )
            }
            Ask::Directory { zip, at: None } => {
                let bytes = self.zip(zip);
                let total = bytes.len() as u64;
                let from = total.saturating_sub(zip::TAIL_BYTES);
                let end = match zip::tail(&bytes[from as usize..], total).expect("an end") {
                    Tail::End(e) => e,
                    Tail::Zip64At(at) => {
                        let record = &bytes[at as usize..(at + zip::END64_BYTES) as usize];
                        zip::end64(record, at).expect("a ZIP64 end")
                    }
                };
                let dir = zip::directory(&bytes).expect("a zip");
                let at = (end.count > 0).then_some(DirAt {
                    offset: end.offset,
                    index: 0,
                    count: end.count,
                    end: end.offset + end.size,
                });
                let signs = Signs::of(&dir.names());
                answer(
                    json!({"answer": "summed", "hides": dir.hides, "mimetype": dir.mimetype, "signs": signs, "at": at}),
                )
            }
            Ask::Directory { zip, at: Some(at) } => {
                let bytes = self.zip(zip);
                // Pages smaller than the worker's, so a few hundred entries take several.
                let stop = at.end.min(at.offset + (16 << 10));
                let page = &bytes[at.offset as usize..stop as usize];
                let (entries, next_at) =
                    zip::entries(page, at.offset, at.count - at.index, 300).expect("entries");
                let index = at.index + entries.len() as u64;
                let next = (index < at.count).then_some(DirAt {
                    offset: next_at,
                    index,
                    ..*at
                });
                answer(json!({"answer": "page", "entries": entries, "next": next}))
            }
            Ask::StageMember {
                zip, spot, size, ..
            } => {
                let bytes = self.zip(zip);
                let o = spot.offset as usize;
                let data = zip::data_at(&bytes[o..o + 30], spot.offset).expect("a header");
                let compressed = &bytes[data as usize..(data + spot.compressed) as usize];
                let mut inflate = Inflate::of(spot.method, spot.crc32, *size).expect("readable");
                let mut out = Vec::new();
                // Small ranges, as a stream.
                for range in compressed.chunks(4096) {
                    let mut used = 0;
                    while used < range.len() {
                        let n = inflate
                            .step(&range[used..], &mut out, usize::MAX)
                            .expect("inflates");
                        if n == 0 {
                            break;
                        }
                        used += n;
                    }
                }
                while !inflate.ended() {
                    let before = out.len();
                    inflate.step(&[], &mut out, usize::MAX).expect("inflates");
                    if out.len() == before {
                        break;
                    }
                }
                inflate.finish().expect("its CRC-32");
                self.staged(out)
            }
            Ask::Head { key } => match self.blobs.get(key) {
                Some(b) => {
                    answer(json!({"answer": "head", "head": {"size": b.len(), "sha256": sha(b)}}))
                }
                None => answer(json!({"answer": "head"})),
            },
            Ask::Put { key, sha256, .. } => {
                let bytes = self.staged.get(sha256).expect("staged").clone();
                self.blobs.insert(key.clone(), bytes);
                done
            }
            Ask::Write { body, .. } => {
                self.parts.push(body.clone());
                done
            }
            Ask::Record { file, value, .. } => {
                if *file == File::Checkpoint {
                    self.checkpoints.push(value.clone());
                }
                done
            }
        }
    }

    fn lines(&self) -> Vec<Value> {
        self.parts
            .iter()
            .flat_map(|b| b.lines().map(|l| serde_json::from_str(l).expect("a line")))
            .collect()
    }
}

fn kind(ask: &Ask) -> &'static str {
    match ask {
        Ask::Open { .. } => "open",
        Ask::Directory { at: None, .. } => "summed",
        Ask::Directory { .. } => "page",
        Ask::StageMember { .. } => "stage_member",
        Ask::Stage {
            member: Some(_), ..
        } => "stage_held_member",
        other => other.name(),
    }
}

fn answer(v: Value) -> Outcome {
    Outcome::Answer(serde_json::from_value(v).expect("an answer"))
}

/// Runs `job` over `host` to its end, `width` objects at a time, zips over `held_max`
/// walked by ranges; with `resume`, the run is snapshotted and resumed before every answer.
fn drive(
    host: &mut Host,
    job: Value,
    width: u32,
    held_max: Option<u64>,
    resume: bool,
) -> pigeon_content_manifest::Report {
    let env = Env::test();
    let mut m = Import::load(job).expect("a start");
    m.set_width(width);
    if let Some(max) = held_max {
        m.set_held_max(max);
    }
    let mut run = Run::start(m, RUN, &env);
    let mut outcome = None;
    for _ in 0..200_000 {
        if resume && outcome.is_some() {
            let mut again = Run::<Import>::resume(run.snapshot()).expect("resumes");
            again.machine.set_width(width);
            if let Some(max) = held_max {
                again.machine.set_held_max(max);
            }
            run = again;
        }
        match run.step(&env, outcome.take()) {
            Step::Done(r) => return r,
            Step::Wait => panic!("the run waits"),
            Step::Do(keyed) => {
                let effects: Vec<Effect> = keyed.into_iter().map(|k| k.effect).collect();
                if run.machine.in_window() {
                    let each = effects
                        .into_iter()
                        .map(|e| match e {
                            Effect::Ask(ask) => Answered {
                                outcome: host.answer(&ask),
                                ask,
                            },
                            Effect::Common(c) => panic!("the window asks {c:?}"),
                        })
                        .collect();
                    outcome = Some(Outcome::Answer(Answer::Each { each }));
                } else {
                    let mut last = Outcome::Reply(Reply::Done);
                    for e in &effects {
                        match e {
                            Effect::Ask(ask) => {
                                let o = host.answer(ask);
                                if matches!(o, Outcome::Answer(_)) {
                                    last = o;
                                }
                            }
                            Effect::Common(Common::Sleep { .. }) => panic!("the run sleeps"),
                            Effect::Common(_) => {}
                        }
                    }
                    outcome = Some(last);
                }
            }
        }
    }
    panic!("the run did not end");
}

/// Text that does not repeat, so it deflates to about its size.
fn text(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            b"abcdefghijklmnopqrstuvwxyz ,.\n"[(x % 30) as usize]
        })
        .collect()
}

fn small_zip() -> Vec<u8> {
    let inner = build(
        &[
            Made::stored("deep/one.txt", b"one, nested"),
            Made::deflated("deep/two.txt", &text(7, 3000)),
        ],
        false,
    );
    build(
        &[
            Made::stored("photos/", b""),
            Made::stored("photos/a.txt", b"a small text"),
            Made::deflated("photos/b.txt", &text(1, 5000)),
            Made::stored("photos/copy-of-a.txt", b"a small text"),
            Made::stored("inner.zip", &inner),
            Made {
                encrypted: true,
                ..Made::stored("secret.txt", b"hidden")
            },
        ],
        false,
    )
}

fn by_key(lines: &[Value]) -> Vec<(String, Value)> {
    lines
        .iter()
        .map(|l| {
            let place = l["member"]["chain"].to_string();
            (format!("{}#{place}", l["origin"]["key"]), l.clone())
        })
        .collect()
}

/// A zip held whole and the same zip read by ranges record the same lines, its nested zip
/// walked from its blob either way.
#[test]
fn small_zips_record_the_same_lines_walked_whole_or_by_ranges() {
    let objects = || {
        Host::new(vec![
            ("a.zip", small_zip()),
            ("b.txt", b"another small text".to_vec()),
        ])
    };
    let mut whole = objects();
    let r1 = drive(&mut whole, job(json!({})), 1, None, false);
    let mut ranged = objects();
    let r2 = drive(&mut ranged, job(json!({})), 1, Some(0), false);
    assert_eq!(whole.asked.get("open"), Some(&1));
    assert_eq!(whole.asked.get("summed"), Some(&1), "the nested zip");
    assert_eq!(ranged.asked.get("open"), None);
    assert_eq!(ranged.asked.get("summed"), Some(&2));
    assert!(ranged.asked.get("stage_member").is_some_and(|n| *n >= 4));
    assert_eq!(whole.lines(), ranged.lines());
    assert_eq!(r1.counters, r2.counters);

    let lines = whole.lines();
    let nested: Vec<&Value> = lines
        .iter()
        .filter(|l| l["member"]["depth"] == json!(2))
        .collect();
    assert_eq!(nested.len(), 2);
    let inner = lines
        .iter()
        .find(|l| l["member"]["path"] == json!("inner.zip"))
        .expect("the nested zip's line");
    assert_eq!(nested[0]["member"]["parent_sha256"], inner["sha256"]);
    assert_eq!(nested[0]["member"]["chain"], json!([4, 0]));
    assert!(
        inner
            .get("flags")
            .is_none_or(|f| !f.to_string().contains("not_opened")),
        "{inner}"
    );
    let secret = lines
        .iter()
        .find(|l| l["member"]["path"] == json!("secret.txt"))
        .expect("the encrypted member's line");
    assert_eq!(secret["flags"], json!(["encrypted"]));
    // The same in a window of four, and in a run resumed before every answer.
    let mut wide = objects();
    drive(&mut wide, job(json!({})), 4, Some(0), false);
    assert_eq!(by_key(&wide.lines()), by_key(&whole.lines()));
    let mut resumed = objects();
    drive(&mut resumed, job(json!({})), 1, Some(0), true);
    assert_eq!(resumed.lines(), whole.lines());
}

/// A dry run never stores the nested zip, so it is kept whole, flagged; a depth of 1 flags it
/// at the depth.
#[test]
fn a_nested_zip_not_stored_or_past_the_depth_is_not_opened() {
    let mut dry = Host::new(vec![("a.zip", small_zip())]);
    drive(&mut dry, job(json!({"dry_run": true})), 1, Some(0), false);
    let inner = |h: &Host| {
        h.lines()
            .into_iter()
            .find(|l| l["member"]["path"] == json!("inner.zip"))
            .expect("its line")
    };
    assert!(inner(&dry)["flags"].to_string().contains("not_opened"));
    assert!(dry.lines().iter().all(|l| l["member"]["depth"] != json!(2)));
    // Three deep, with a depth of 1: the zip in the zip is walked, the one in that is not.
    let deepest = build(&[Made::stored("x.txt", b"three down")], false);
    let middle = build(&[Made::stored("deepest.zip", &deepest)], false);
    let top = build(&[Made::stored("middle.zip", &middle)], false);
    let mut shallow = Host::new(vec![("top.zip", top)]);
    drive(
        &mut shallow,
        job(json!({"limits": {"max_depth": 1}})),
        1,
        Some(0),
        false,
    );
    let lines = shallow.lines();
    let line = |path: &str| {
        lines
            .iter()
            .find(|l| l["member"]["path"] == json!(path))
            .expect("its line")
            .clone()
    };
    assert_eq!(line("middle.zip")["flags"], json!([]));
    assert_eq!(line("deepest.zip")["member"]["depth"], json!(2));
    let flags = line("deepest.zip")["flags"].to_string();
    assert!(
        flags.contains("depth_limit") && flags.contains("not_opened"),
        "{flags}"
    );
    assert!(lines.iter().all(|l| l["member"]["path"] != json!("x.txt")));
}

/// A zip over one part is never held whole: read by ranges from the source, a ZIP64 one
/// included, its members inflated as a stream and its own line proved complete.
#[test]
fn a_zip_over_one_part_is_walked_by_ranges() {
    let big = text(3, SINGLE_MAX as usize + 1000);
    let zip = build(
        &[
            Made::stored("big.txt", &big),
            Made::deflated("notes.txt", &text(4, 70_000)),
        ],
        true,
    );
    assert!(zip.len() as u64 > SINGLE_MAX);
    let mut host = Host::new(vec![("large.zip", zip.clone())]);
    let report = drive(
        &mut host,
        job(json!({"keep_archives": false})),
        1,
        None,
        false,
    );
    assert_eq!(host.asked.get("open"), None);
    assert_eq!(host.asked.get("stage_member"), Some(&2));
    let lines = host.lines();
    assert_eq!(lines.len(), 3);
    let own = lines
        .iter()
        .find(|l| l["member"].is_null())
        .expect("its own line");
    assert_eq!(own["extracted"]["members"], json!(2));
    assert!(
        own.get("flags")
            .is_none_or(|f| !f.to_string().contains("over_spool"))
    );
    assert!(host.blobs.values().any(|b| *b == big));
    assert_eq!(report.counters.uploaded, 2);
}

/// More members than the snapshot holds: their lines are given to the manifest as they are
/// decided, the parts' checkpoints naming the zip `inside` until it is, its own line last.
#[test]
fn a_zip_of_many_members_spills_its_lines_with_its_own_last() {
    let n = 2100u64;
    let members: Vec<Made> = (0..n)
        .map(|i| Made::stored(&format!("m/{i:05}.txt"), format!("member {i}").as_bytes()))
        .collect();
    let zip = build(&members, false);
    let objects = || {
        Host::new(vec![
            ("a.txt", b"before".to_vec()),
            ("many.zip", zip.clone()),
            ("z.txt", b"after".to_vec()),
        ])
    };
    let mut host = objects();
    let report = drive(&mut host, job(json!({})), 1, None, false);
    // Over MEMBERS_MAX once its directory is read: walked by ranges.
    assert_eq!(host.asked.get("open"), Some(&1));
    assert_eq!(host.asked.get("summed"), Some(&1));
    assert!(host.asked.get("page").is_some_and(|p| *p > 5));
    let lines = host.lines();
    assert_eq!(lines.len() as u64, n + 3);
    let key = format!("{P}/many.zip");
    let zip_lines: Vec<&Value> = lines
        .iter()
        .filter(|l| l["origin"]["key"] == json!(key))
        .collect();
    assert!(
        zip_lines.last().expect("lines")["member"].is_null(),
        "its own line last"
    );
    let indexes: Vec<u64> = zip_lines
        .iter()
        .filter_map(|l| l["member"]["index"].as_u64())
        .collect();
    assert_eq!(indexes, (0..n).collect::<Vec<_>>());
    assert!(host.parts.len() > 1);
    let inside: Vec<&Value> = host
        .checkpoints
        .iter()
        .filter(|c| c["inside"] == json!(key))
        .collect();
    assert!(!inside.is_empty());
    for c in &inside {
        assert_eq!(c["after_key"], json!(format!("{P}/a.txt")));
    }
    assert!(
        host.checkpoints
            .last()
            .expect("a checkpoint")
            .get("inside")
            .is_none()
    );
    assert_eq!(report.counters.listed, 3);
    // A window of four records the same lines, its other objects waiting on the spill.
    let mut wide = objects();
    let r = drive(&mut wide, job(json!({})), 4, None, false);
    assert_eq!(wide.lines(), lines);
    assert_eq!(r.counters, report.counters);
    // Spilled at most SPILL_LINES at a time.
    assert!(SPILL_LINES < n as usize);
}

/// `reopen_kept_archives = "flagged"`: a large zip recorded before, kept whole and flagged
/// `over_spool`, is walked by ranges from its stored blob.
#[test]
fn a_large_zip_kept_whole_before_is_walked_from_its_blob() {
    let big = text(5, SINGLE_MAX as usize + 10);
    let zip = build(
        &[
            Made::stored("big.txt", &big),
            Made::stored("s.txt", b"small"),
        ],
        false,
    );
    let mut host = Host::new(vec![("large.zip", zip.clone())]);
    let key = format!("{P}/large.zip");
    let blob = pigeon_content::blob_key(&sha(&zip)).expect("a key");
    host.blobs.insert(blob, zip.clone());
    host.known.insert(
        key.clone(),
        json!({"etag": format!("e-{key}"), "size": zip.len(), "sha256": sha(&zip),
            "mime": "application/zip", "kind": "archive", "flags": ["over_spool"]}),
    );
    // Off: recorded unchanged, unread.
    let mut off = Host::new(vec![("large.zip", zip.clone())]);
    off.known = host.known.clone();
    drive(&mut off, job(json!({})), 1, None, false);
    assert_eq!(off.asked.get("summed"), None);
    let report = drive(
        &mut host,
        job(json!({"reopen_kept_archives": "flagged"})),
        1,
        None,
        false,
    );
    assert_eq!(host.asked.get("summed"), Some(&1));
    assert_eq!(host.asked.get("stage_member"), Some(&2));
    let lines = host.lines();
    assert_eq!(lines.len(), 3);
    let own = lines
        .iter()
        .find(|l| l["member"].is_null())
        .expect("its own line");
    assert!(
        own.get("flags")
            .is_none_or(|f| !f.to_string().contains("over_spool"))
    );
    assert_eq!(report.counters.uploaded, 2);
}
