//! The run against a fake host: an index, a bucket and a container in memory.

use std::collections::BTreeMap;

use pigeon_content::Kind;
use pigeon_content_renditions::{Record, Stored, rendition_key, replaced};
use pigeon_kit::machine::{Common, Machine, Reply, Step};
use pigeon_kit::{Env, Problem, Problems};
use serde_json::json;

use crate::ask::*;
use crate::job::tests::job;
use crate::machine::*;
use crate::work::{PIECES, TOLD};
use crate::{JobSpec, codes};

/// What a source is, for the fake tools.
#[derive(Clone, Copy, PartialEq)]
enum Is {
    /// A video of so many seconds.
    Video(u64),
    /// The same, its picture ending after the first piece.
    ShortPicture(u64),
    Sound,
    Photo,
    Gif,
    Pdf,
    /// Called a video, and no tool reads it.
    Broken,
}

struct Source {
    sha: String,
    size: u64,
    is: Is,
}

fn sha(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}

/// A digest of a name: the same name, the same bytes.
fn of(name: &str) -> String {
    pigeon_kit::change::Digest::of("test", &json!(name))
        .to_string()
        .trim_start_matches("v1:")
        .to_owned()
}

struct Fake {
    now_ms: i64,
    sources: Vec<Source>,
    /// The bucket, less its sources: key to size, SHA-256 and text.
    bucket: BTreeMap<String, (u64, String, String)>,
    /// The container's files, while it is up: path to size and SHA-256.
    files: Option<BTreeMap<String, (u64, String)>>,
    /// Lose the container at this ask for it, counted from 0.
    lose_at: Option<usize>,
    container_asks: usize,
    /// Effects by name that fail, how many times.
    failing: BTreeMap<&'static str, u32>,
    /// The likeness the fake measures, in thousandths.
    alike: u16,
    /// Whether what is made decodes.
    decodes: bool,
    /// The size of what is made of a source, in percent of it.
    percent: u64,
    asks: Vec<Ask>,
    ms_each: i64,
}

fn done() -> Outcome {
    Outcome::Reply(Reply::Done)
}

fn ok(stdout: impl Into<String>, stderr: impl Into<String>) -> Ran {
    Ran {
        exit: Some(0),
        stdout: stdout.into(),
        stderr: stderr.into(),
    }
}

fn bad(stderr: &str) -> Ran {
    Ran {
        exit: Some(1),
        stdout: String::new(),
        stderr: stderr.into(),
    }
}

impl Fake {
    fn new() -> Self {
        let s = |n, size, is| Source {
            sha: sha(n),
            size,
            is,
        };
        Fake {
            now_ms: Env::test().now_ms,
            sources: vec![
                s(0x01, 5_000_000, Is::Video(20)),
                s(0x02, 9_000, Is::Pdf),
                s(0x03, 400_000_000, Is::Video(200)),
                s(0x04, 600_000, Is::Sound),
                s(0x05, 3_000_000, Is::Photo),
                s(0x06, 50_000, Is::Gif),
                s(0x07, 90_000_000, Is::ShortPicture(150)),
                s(0x08, 70_000, Is::Broken),
            ],
            bucket: BTreeMap::new(),
            files: None,
            lose_at: None,
            container_asks: 0,
            failing: BTreeMap::new(),
            alike: 980,
            decodes: true,
            percent: 20,
            asks: Vec::new(),
            ms_each: 1000,
        }
    }

    fn source(&self, place: &str) -> &Source {
        let sha = place.rsplit('/').next().unwrap();
        self.sources.iter().find(|s| s.sha == sha).unwrap()
    }

    fn head(is: Is) -> &'static [u8] {
        match is {
            Is::Video(_) | Is::ShortPicture(_) | Is::Broken => {
                b"\0\0\0\x20ftypisom\0\0\x02\0isommp42"
            }
            Is::Sound => b"\0\0\0\x20ftypM4A \0\0\0\0M4A mp42",
            Is::Photo => b"\xff\xd8\xff\xe0\0\x10JFIF\0",
            Is::Gif => b"GIF89a\x01\0\x01\0",
            Is::Pdf => b"%PDF-1.7",
        }
    }

    /// One command, on the container's files.
    fn tool(&mut self, c: &[String]) -> Ran {
        let line = c.join(" ");
        let last = c.last().unwrap().clone();
        let files = self.files.clone().unwrap();
        match c[0].as_str() {
            "sha256sum" => ok(format!("{}  {last}\n", files[&last].1), ""),
            "stat" => ok(format!("{}\n", files[&last].0), ""),
            "ffprobe" => {
                let video = |secs: u64, width: u32, codec: &str| {
                    json!({
                        "streams": [
                            { "codec_type": "video", "codec_name": codec, "width": width,
                              "height": width * 9 / 16, "avg_frame_rate": "30/1", "pix_fmt": "yuv420p" },
                            { "codec_type": "audio", "codec_name": "aac", "channels": 2, "sample_rate": "48000" }
                        ],
                        "format": { "duration": format!("{secs}.000000") }
                    })
                };
                let sound = |codec: &str| {
                    json!({
                        "streams": [{ "codec_type": "audio", "codec_name": codec, "channels": 1, "sample_rate": "48000" }],
                        "format": { "duration": "60.000000" }
                    })
                };
                let said = if last == format!("{WORK}/out.ogg") {
                    sound("opus")
                } else if last == format!("{WORK}/out.mp4") {
                    // What it was made of is in its bytes' name.
                    let secs = files[&format!("{WORK}/secs")].0;
                    video(secs, 1920, "h264")
                } else {
                    match self.source(&last).is {
                        Is::Video(s) | Is::ShortPicture(s) => video(s, 3840, "hevc"),
                        Is::Sound => sound("pcm_s16le"),
                        _ => return bad("moov atom not found\n"),
                    }
                };
                ok(said.to_string(), "")
            }
            "vipsheader" => {
                let (w, h, loader, more) = if last.ends_with("out.webp") {
                    (2560, 1920, "webpload", "")
                } else {
                    let sha = &files[&last].1;
                    match self.source(sha).is {
                        Is::Gif => (10, 10, "gifload", "n-pages: 4\n"),
                        _ => (4032, 3024, "jpegload", ""),
                    }
                };
                ok(
                    format!(
                        "width: {w}\nheight: {h}\nformat: uchar\nvips-loader: {loader}\n{more}"
                    ),
                    "",
                )
            }
            "ffmpeg" if line.contains("ssim") => ok(
                "",
                format!("[ssim] SSIM Y:0.9 All:0.{:03}000 (17)\n", self.alike),
            ),
            "ffmpeg" if line.ends_with("-f null -") => {
                if self.decodes {
                    ok("", "")
                } else {
                    bad("error while decoding\n")
                }
            }
            "ffmpeg" | "vipsthumbnail" => {
                let to = last.split('[').next().unwrap().to_owned();
                let at = c.iter().position(|a| a == "-i").map(|i| c[i + 1].clone());
                let mut size = 1000;
                let mut secs = None;
                match at {
                    Some(from) if from.starts_with("http") => {
                        let s = self.source(&from);
                        size = s.size * self.percent / 100;
                        if let Is::Video(n) | Is::ShortPicture(n) = s.is {
                            secs = Some(n);
                            let late = !line.contains("-ss 0.000000");
                            if to.ends_with(".ts") {
                                let short = matches!(s.is, Is::ShortPicture(_));
                                size = if short && late { 0 } else { 100_000 };
                            }
                        }
                    }
                    // The join: every file its list names is there.
                    Some(_) => {
                        for (path, _) in files.iter().filter(|(p, _)| p.ends_with(".ts")) {
                            assert!(path.starts_with(WORK));
                        }
                        size = files.values().map(|f| f.0).sum();
                    }
                    None => {}
                }
                let f = self.files.as_mut().unwrap();
                if let Some(n) = secs {
                    f.insert(format!("{WORK}/secs"), (n, String::new()));
                }
                // The same command on the same files gives the same bytes.
                let from = if c[0] == "vipsthumbnail" {
                    files[&format!("{WORK}/source")].1.clone()
                } else {
                    String::new()
                };
                f.insert(to, (size, of(&format!("{line}{from}{size}"))));
                ok("", "")
            }
            other => panic!("no such tool: {other}"),
        }
    }

    fn fresh(&mut self, fresh: bool) {
        let files = self.files.as_mut().expect("the container is up");
        if fresh {
            files.clear();
        }
    }

    fn answer(&mut self, ask: &Ask) -> Outcome {
        self.asks.push(ask.clone());
        self.now_ms += self.ms_each;
        if let Some(n) = self.failing.get_mut(ask.name()).filter(|n| **n > 0) {
            *n -= 1;
            return Outcome::Reply(Reply::Failed {
                problems: Problems::one(Problem::error(codes::FAILED, "the host could not")),
            });
        }
        if matches!(
            ask,
            Ask::Fetch { .. } | Ask::Run { .. } | Ask::Load { .. } | Ask::Store { .. }
        ) {
            self.container_asks += 1;
            if self.lose_at == Some(self.container_asks - 1) {
                self.files = None;
                return Outcome::Answer(Answer::Lost);
            }
        }
        match ask {
            Ask::ListSources { after, .. } => {
                // Two a page, so pages are turned.
                let rest: Vec<&Source> = self
                    .sources
                    .iter()
                    .filter(|s| after.as_ref().is_none_or(|a| s.sha > *a))
                    .collect();
                Outcome::Answer(Answer::Sources {
                    more: rest.len() > 2,
                    sources: rest
                        .iter()
                        .take(2)
                        .map(|s| Entry {
                            sha256: s.sha.clone(),
                            size: s.size,
                            mime: match s.is {
                                Is::Pdf => "application/pdf",
                                // As the index held them before it knew better.
                                _ => "application/octet-stream",
                            }
                            .into(),
                        })
                        .collect(),
                })
            }
            Ask::Look { sha256s } => Outcome::Answer(Answer::Looked {
                seen: sha256s
                    .iter()
                    .map(|sha| {
                        let prefix = pigeon_content_renditions::links_prefix(sha).unwrap();
                        Seen {
                            sha256: sha.clone(),
                            head: Some(hex::encode(Self::head(self.source(sha).is))),
                            records: self
                                .bucket
                                .iter()
                                .filter(|(k, _)| k.starts_with(&prefix))
                                .map(|(k, v)| Text {
                                    key: k.clone(),
                                    text: v.2.clone(),
                                })
                                .collect(),
                        }
                    })
                    .collect(),
            }),
            Ask::Begin { .. } => {
                self.files.get_or_insert_default();
                done()
            }
            Ask::Fetch {
                sha256,
                size,
                to,
                fresh,
            } => {
                self.fresh(*fresh);
                let f = self.files.as_mut().unwrap();
                f.insert(to.clone(), (*size, sha256.clone()));
                done()
            }
            Ask::Run {
                files,
                commands,
                fresh,
                ..
            } => {
                self.fresh(*fresh);
                for f in files {
                    for line in f.text.lines().filter(|l| l.starts_with("file ")) {
                        let path = line.trim_start_matches("file '").trim_end_matches('\'');
                        assert!(self.files.as_ref().unwrap()[path].0 > 0, "{path}");
                    }
                }
                let mut results = Vec::new();
                for c in commands {
                    let r = self.tool(c);
                    let ended = r.exit == Some(0);
                    results.push(r);
                    if !ended {
                        break;
                    }
                }
                Outcome::Answer(Answer::Ran { results })
            }
            Ask::ListWork { prefix } => Outcome::Answer(Answer::Work {
                objects: self
                    .bucket
                    .iter()
                    .filter(|(k, _)| k.starts_with(prefix.as_str()))
                    .map(|(k, v)| Kept {
                        key: k.clone(),
                        size: v.0,
                        sha256: Some(v.1.clone()),
                    })
                    .collect(),
            }),
            Ask::Store {
                path,
                key,
                size,
                sha256,
                ..
            } => {
                let f = &self.files.as_ref().unwrap()[path];
                assert_eq!(f, &(*size, sha256.clone()), "{path}");
                self.bucket
                    .insert(key.clone(), (*size, sha256.clone(), String::new()));
                done()
            }
            Ask::Load {
                key, path, fresh, ..
            } => {
                self.fresh(*fresh);
                let (size, sha, _) = self.bucket[key].clone();
                self.files
                    .as_mut()
                    .unwrap()
                    .insert(path.clone(), (size, sha));
                done()
            }
            Ask::Tell(t) => {
                self.bucket
                    .insert(t.key.clone(), (0, String::new(), t.text.clone()));
                done()
            }
            Ask::Record { key, text, .. } => {
                if self.bucket.contains_key(key) {
                    return Outcome::Answer(Answer::Exists);
                }
                self.bucket
                    .insert(key.clone(), (0, String::new(), text.clone()));
                done()
            }
            Ask::Drop { prefix } => {
                assert!(prefix.starts_with(PIECES) && prefix.len() > PIECES.len() + 60);
                self.bucket.retain(|k, _| !k.starts_with(prefix.as_str()));
                done()
            }
        }
    }

    /// Runs `m` to its end, saved and loaded at every step as a lost isolate would have it.
    fn run(&mut self, m: Transcode) -> Report {
        self.run_until(m, |_, _| false)
    }

    fn run_until(&mut self, mut m: Transcode, stop: impl Fn(&Fake, &Ask) -> bool) -> Report {
        let mut outcome = None;
        for _ in 0..5000 {
            let env = Env {
                now_ms: self.now_ms,
                ..Env::test()
            };
            let step = m.step(&env, outcome.take());
            let mut again = Transcode::load(m.save()).unwrap();
            assert_eq!(again, m);
            match step {
                Step::Done(r) => return r,
                Step::Wait => panic!("it waits for nothing"),
                Step::Do(effects) => {
                    assert_eq!(again.step(&env, None), Step::Do(effects.clone()));
                    m = again;
                    outcome = Some(done());
                    for e in &effects {
                        match e {
                            Effect::Ask(a) => {
                                if stop(self, a) {
                                    m.stop();
                                }
                                outcome = Some(self.answer(a));
                            }
                            Effect::Common(Common::Sleep { ms }) => {
                                self.now_ms += i64::try_from(*ms).unwrap();
                            }
                            Effect::Common(_) => {}
                        }
                    }
                }
            }
        }
        panic!("it does not end");
    }

    fn records(&self) -> Vec<Record> {
        self.bucket
            .iter()
            .filter(|(k, _)| k.starts_with(pigeon_content_renditions::LINKS))
            .map(|(k, v)| Record::read(k, &v.2).unwrap())
            .collect()
    }

    fn keys(&self, prefix: &str) -> usize {
        self.bucket.keys().filter(|k| k.starts_with(prefix)).count()
    }
}

#[test]
fn every_media_file_gets_a_checked_copy_tied_to_it() {
    let mut f = Fake::new();
    let r = f.run(Transcode::new(job()));
    assert_eq!(r.ending, Ending::Done, "{}", r.problems);
    let c = &r.counts;
    assert_eq!((c.listed, c.media, c.files), (8, 7, 7));
    assert_eq!((c.made, c.kept, c.unreadable, c.failed), (5, 1, 1, 0));
    // Pieces of a minute: 20 s is one, 200 s four, 150 s three.
    assert_eq!(c.pieces, 1 + 4 + 3);
    let records = f.records();
    assert_eq!(records.len(), 5);
    for rec in &records {
        let key = rec.output_key().unwrap().unwrap();
        let (size, sha, _) = &f.bucket[&key];
        let stored = Stored {
            size: *size,
            sha256: Some(sha.clone()),
        };
        replaced(rec, &rec.source.sha256, Some(&stored)).unwrap();
        assert_eq!(key, rendition_key(sha).unwrap());
    }
    // What the tools told is kept, the gif's too; the pieces are gone.
    assert_eq!(f.keys(TOLD), 6);
    assert_eq!(f.keys(PIECES), 0);
    assert_eq!(r.failures.len(), 1);
    assert!(
        r.failures[0].reason.contains("moov atom"),
        "{:?}",
        r.failures
    );
    assert!(r.complete());
}

#[test]
fn a_second_run_makes_nothing_again() {
    let mut f = Fake::new();
    f.run(Transcode::new(job()));
    let before = f.bucket.clone();
    let r = f.run(Transcode::new(job()));
    assert_eq!((r.counts.held, r.counts.made), (5, 0));
    assert_eq!(f.bucket, before);
}

#[test]
fn losing_the_container_anywhere_changes_nothing_made() {
    let mut whole = Fake::new();
    whole.run(Transcode::new(job()));
    let asks = whole.container_asks;
    assert!(asks > 25, "{asks}");
    for at in 0..asks {
        let mut f = Fake {
            lose_at: Some(at),
            ..Fake::new()
        };
        let r = f.run(Transcode::new(job()));
        assert_eq!(r.ending, Ending::Done, "lost at {at}: {}", r.problems);
        assert_eq!((r.counts.lost, r.counts.made), (1, 5), "lost at {at}");
        assert!(f.bucket == whole.bucket, "lost at {at}");
    }
}

#[test]
fn a_file_that_keeps_killing_the_container_is_passed_by() {
    let mut f = Fake::new();
    f.sources.truncate(1);
    let mut m = Transcode::new(job());
    let mut outcome = None;
    let report = loop {
        let env = Env::test();
        match m.step(&env, outcome.take()) {
            Step::Done(r) => break r,
            Step::Wait => panic!("waits"),
            Step::Do(effects) => {
                for e in &effects {
                    if let Effect::Ask(a) = e {
                        outcome = Some(if matches!(a, Ask::Run { .. }) {
                            Outcome::Answer(Answer::Lost)
                        } else {
                            f.answer(a)
                        });
                    }
                }
            }
        }
    };
    assert_eq!(report.ending, Ending::Done);
    assert_eq!((report.counts.failed, report.counts.lost), (1, 3));
}

#[test]
fn the_hosts_trouble_is_waited_out_then_counted() {
    let mut f = Fake::new();
    for name in ["look", "begin", "store", "record", "tell", "drop", "run"] {
        f.failing.insert(name, 2);
    }
    let r = f.run(Transcode::new(job()));
    assert_eq!(
        (r.ending, r.counts.made),
        (Ending::Done, 5),
        "{}",
        r.problems
    );

    // Three times is a failure: of the file, for its own effects.
    let mut f = Fake::new();
    f.failing.insert("store", 3);
    let r = f.run(Transcode::new(job()));
    assert_eq!((r.counts.failed, r.counts.made), (1, 4));
    assert!(!r.complete());

    // Of the run, when there is no container.
    let mut f = Fake::new();
    f.failing.insert("begin", 3);
    let r = f.run(Transcode::new(job()));
    assert_eq!(r.ending, Ending::Failed);
    assert_eq!(r.problems.codes(), [codes::CONTAINER.as_str()]);
}

#[test]
fn a_copy_that_does_not_check_is_not_kept() {
    for (alike, decodes) in [(850, true), (980, false)] {
        let mut f = Fake {
            alike,
            decodes,
            ..Fake::new()
        };
        f.sources.truncate(1);
        let r = f.run(Transcode::new(job()));
        assert_eq!((r.counts.made, r.counts.failed), (0, 1));
        assert!(f.records().is_empty());
        assert_eq!(f.keys(pigeon_content_renditions::RENDITIONS), 0);
    }
}

#[test]
fn a_copy_that_saves_too_little_is_recorded_and_not_stored() {
    let mut f = Fake {
        percent: 95,
        ..Fake::new()
    };
    // A JPEG: easy to read as it is.
    f.sources.retain(|s| s.is == Is::Photo);
    f.sources[0].size = 1100;
    let r = f.run(Transcode::new(job()));
    assert_eq!((r.counts.made, r.counts.passthrough), (0, 1));
    assert_eq!(f.records().len(), 1);
    assert_eq!(f.keys(pigeon_content_renditions::RENDITIONS), 0);
    assert_eq!(f.run(Transcode::new(job())).counts.held, 1);
}

#[test]
fn a_run_stopped_inside_a_long_video_goes_on_from_its_pieces() {
    let mut whole = Fake::new();
    whole.run(Transcode::new(job()));
    let mut f = Fake::new();
    let long = sha(0x03);
    let second_piece = |f: &Fake, a: &Ask| f.keys(PIECES) == 1 && matches!(a, Ask::Run { .. });
    let r = f.run_until(Transcode::new(job()), second_piece);
    assert_eq!(r.ending, Ending::Stopped);
    assert!(r.after.as_ref().unwrap() < &long);
    assert_eq!(f.keys(PIECES), 2);
    let r = f.run(Transcode::new(JobSpec {
        resume: r.resume(),
        ..job()
    }));
    assert_eq!((r.ending, r.counts.pieces_found), (Ending::Done, 2));
    assert_eq!(r.counts.made, 4);
    assert!(f.bucket == whole.bucket);
}

#[test]
fn it_stops_at_the_approved_time_and_budget() {
    let mut f = Fake {
        ms_each: 60_000,
        ..Fake::new()
    };
    let r = f.run(Transcode::new(JobSpec {
        max_minutes: 20,
        ..job()
    }));
    assert_eq!(r.ending, Ending::Stopped);
    assert_eq!(r.problems.codes(), [codes::TIME.as_str()]);

    let mut f = Fake::new();
    let mut resume = None;
    let mut made = 0;
    for _ in 0..4 {
        let r = f.run(Transcode::new(JobSpec {
            max_files: Some(2),
            resume,
            ..job()
        }));
        made += r.counts.made;
        assert!(r.counts.files <= 2);
        resume = r.resume();
        if resume.is_none() {
            break;
        }
        assert_eq!(r.problems.codes(), [codes::BUDGET.as_str()]);
    }
    assert_eq!((made, resume), (5, None));

    let r = Fake::new().run(Transcode::new(JobSpec {
        max_bytes: Some(5_000_000),
        ..job()
    }));
    assert_eq!((r.ending, r.counts.files), (Ending::Stopped, 1));
}

#[test]
fn a_dry_run_only_looks() {
    let mut f = Fake::new();
    let r = f.run(Transcode::new(JobSpec {
        dry_run: true,
        kinds: vec![Kind::Video],
        max_size: Some(100_000_000),
        ..job()
    }));
    assert_eq!((r.counts.would_take, r.counts.too_large), (3, 1));
    assert_eq!(r.counts.would_take_bytes, 95_070_000);
    assert!(f.bucket.is_empty());
    let looks = |a: &Ask| matches!(a, Ask::ListSources { .. } | Ask::Look { .. });
    assert!(f.asks.iter().all(looks));
    assert!(!r.complete());
}

#[test]
fn shards_make_together_what_one_run_makes() {
    let mut whole = Fake::new();
    whole.run(Transcode::new(job()));
    let mut f = Fake::new();
    let parts = JobSpec {
        shards: Some(3),
        ..job()
    }
    .split_up()
    .unwrap();
    let made: u64 = parts
        .into_iter()
        .map(|p| f.run(Transcode::new(p)).counts.made)
        .sum();
    assert_eq!(made, 5);
    let outputs = |f: &Fake| -> Vec<String> {
        f.bucket
            .keys()
            .filter(|k| !k.contains("/links/"))
            .cloned()
            .collect()
    };
    assert_eq!(outputs(&f), outputs(&whole));
}

#[test]
fn many_bad_files_in_a_row_end_the_run() {
    let mut f = Fake::new();
    f.sources = (1..=40)
        .map(|n| Source {
            sha: sha(n),
            size: 1000,
            is: Is::Broken,
        })
        .collect();
    let r = f.run(Transcode::new(job()));
    assert_eq!(r.ending, Ending::Failed);
    assert_eq!(r.counts.unreadable, u64::from(BAD_ROW));
}

#[test]
fn records_that_do_not_hold_together_end_the_run() {
    let mut f = Fake::new();
    f.run(Transcode::new(job()));
    let key = f.records()[0].key().unwrap();
    f.bucket.get_mut(&key).unwrap().2 = "{}".into();
    let asks = f.asks.len();
    let r = f.run(Transcode::new(job()));
    assert_eq!(r.ending, Ending::Failed);
    assert_eq!(f.asks.len(), asks + 2, "it only listed and looked");
}

#[test]
fn an_index_out_of_order_ends_the_run() {
    let mut f = Fake::new();
    f.sources.swap(0, 1);
    let r = f.run(Transcode::new(job()));
    assert_eq!(r.ending, Ending::Failed);
    assert!(r.problems.codes().contains(&codes::LIST.as_str()));
}

#[test]
fn every_effect_asked_is_declared() {
    let mut f = Fake {
        lose_at: Some(12),
        ..Fake::new()
    };
    f.run(Transcode::new(job()));
    let declared = crate::declaration().machine.unwrap().effects;
    let mut asked: Vec<&str> = f.asks.iter().map(Ask::name).collect();
    asked.sort_unstable();
    asked.dedup();
    assert_eq!(asked.len() + 3, declared.len(), "{asked:?}");
    for a in &f.asks {
        assert!(declared.iter().any(|d| d == a.name()), "{}", a.name());
        assert_eq!(serde_json::to_value(a).unwrap()["effect"], a.name());
    }
}
