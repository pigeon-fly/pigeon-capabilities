//! The run against a fake host: a content index, mail references and a B2 bucket in memory.

use std::collections::{BTreeMap, BTreeSet};

use pigeon_content::{State, Tombstone};
use pigeon_content_dehydrate::{
    Blob, DAY_MS, DEHYDRATED, Mark, MarkState, Reason, Rendition, Sighting,
};
use pigeon_kit::machine::{Common, Machine, Reply, Step};
use pigeon_kit::{Env, Problem, Problems};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::job::tests::job;
use crate::machine::*;
use crate::{JobSpec, Mode, codes};

const NOW: i64 = 1_796_378_400_000;

fn sha(name: &str) -> String {
    hex::encode(Sha256::digest(name.as_bytes()))
}

#[derive(Clone, Debug)]
struct Copy {
    size: u64,
    sha256: String,
    meta: Option<String>,
    retain_until_ms: Option<i64>,
    mode: Option<String>,
}

struct Fake {
    now_ms: i64,
    /// The index: blobs by SHA-256.
    blobs: BTreeMap<String, Blob>,
    marks: BTreeMap<String, Mark>,
    tombstones: Vec<Tombstone>,
    mail: BTreeSet<String>,
    /// The space's bucket's keys.
    r2: BTreeSet<String>,
    /// B2: by key (one bucket).
    b2: BTreeMap<String, Copy>,
    /// Lighter copies the space's bucket holds: by source, the copy's SHA-256.
    made: BTreeMap<String, String>,
    /// Sources the index names a record of, whether or not its copy is there.
    recorded: BTreeSet<String>,
    failing: BTreeMap<&'static str, u32>,
    throttling: BTreeMap<&'static str, u32>,
    sleeps: Vec<u64>,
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

impl Fake {
    /// Blobs named `names`, each sighted in `photos-a` at `2024/<name>`, and its copy in B2.
    fn new(names: &[&str]) -> Self {
        let mut f = Fake {
            now_ms: NOW,
            blobs: BTreeMap::new(),
            marks: BTreeMap::new(),
            tombstones: Vec::new(),
            mail: BTreeSet::new(),
            r2: BTreeSet::new(),
            b2: BTreeMap::new(),
            made: BTreeMap::new(),
            recorded: BTreeSet::new(),
            failing: BTreeMap::new(),
            throttling: BTreeMap::new(),
            sleeps: Vec::new(),
            asks: Vec::new(),
        };
        for n in names {
            f.add(n, 100 + n.len() as u64);
        }
        f.r2.insert("index/lines/0001.jsonl".into());
        f.r2.insert("ingest/runs/run-a/manifest/00000000.jsonl".into());
        f
    }

    fn add(&mut self, name: &str, size: u64) {
        let s = sha(name);
        self.blobs.insert(
            s.clone(),
            Blob {
                sha256: s.clone(),
                size,
                sightings: vec![Sighting {
                    account: "r2:home-a".into(),
                    bucket: "photos-a".into(),
                    key: format!("2024/{name}"),
                    member: None,
                }],
                ..Blob::default()
            },
        );
        self.r2.insert(pigeon_content::blob_key(&s).expect("a key"));
        self.b2.insert(
            format!("from-r2/2024/{name}"),
            Copy {
                size,
                sha256: s,
                meta: None,
                retain_until_ms: None,
                mode: None,
            },
        );
    }

    fn copy(&mut self, name: &str) -> &mut Copy {
        self.b2
            .get_mut(&format!("from-r2/2024/{name}"))
            .expect("a copy")
    }

    fn page(
        &self,
        from: &str,
        after: Option<&str>,
        below: Option<&str>,
        limit: u32,
        only: Option<&Vec<String>>,
    ) -> Outcome {
        let mut out = Vec::new();
        let mut more = false;
        for (s, b) in &self.blobs {
            if s.as_str() < from
                || after.is_some_and(|a| s.as_str() <= a)
                || below.is_some_and(|b| s.as_str() >= b)
                || only.is_some_and(|o| !o.contains(s))
            {
                continue;
            }
            if out.len() as u32 >= limit {
                more = true;
                break;
            }
            let mut b = b.clone();
            b.tombstones = self
                .tombstones
                .iter()
                .filter(|t| &t.sha256 == s)
                .cloned()
                .collect();
            let key = pigeon_content::blob_key(s).expect("a key");
            out.push(Indexed {
                blob: b,
                mark: self.marks.get(s).cloned(),
                stored: Some(self.r2.contains(&key)),
                renditions: self
                    .recorded
                    .iter()
                    .filter(|r| *r == s)
                    .map(|r| format!("renditions/links/{}/{r}/video.v1.json", &r[..2]))
                    .collect(),
            });
        }
        Outcome::Answer(Answer::Page { blobs: out, more })
    }

    fn ask(&mut self, a: &Ask) -> Outcome {
        match a {
            Ask::MailRefs { .. } => Outcome::Answer(Answer::MailRefs {
                sha256s: self.mail.iter().cloned().collect(),
            }),
            Ask::Page {
                from,
                after,
                below,
                limit,
                only,
            } => self.page(
                from,
                after.as_deref(),
                below.as_deref(),
                *limit,
                only.as_ref(),
            ),
            Ask::Rendition { sha256, records } => {
                assert!(!records.is_empty(), "asked only of a blob with a record");
                let rendition = self.made.get(sha256).map(|r| Rendition {
                    sha256: r.clone(),
                    size: 10,
                });
                let why = rendition.is_none().then(|| "it is not there".to_owned());
                Outcome::Answer(Answer::Rendition { rendition, why })
            }
            Ask::Head { location } => Outcome::Answer(Answer::Head {
                object: self.b2.get(&location.key).map(|c| Found {
                    size: c.size,
                    sha256: c.meta.clone(),
                    retain_until_ms: c.retain_until_ms,
                    mode: c.mode.clone(),
                }),
            }),
            Ask::ExportRecord { .. } => Outcome::Answer(Answer::ExportRecord {
                size: None,
                sha256: None,
            }),
            Ask::Read { location, .. } => match self.b2.get(&location.key) {
                Some(c) => Outcome::Answer(Answer::Read {
                    size: c.size,
                    sha256: c.sha256.clone(),
                }),
                None => failed("read"),
            },
            Ask::Lock { location, until_ms } => match self.b2.get_mut(&location.key) {
                Some(c) => {
                    let until = c.retain_until_ms.unwrap_or_default().max(*until_ms);
                    c.retain_until_ms = Some(until);
                    c.mode = Some("governance".into());
                    Outcome::Answer(Answer::Locked {
                        retain_until_ms: until,
                        mode: "governance".into(),
                    })
                }
                None => failed("lock"),
            },
            Ask::Mark { mark } => {
                self.marks.insert(mark.sha256.clone(), mark.clone());
                done()
            }
            Ask::Tombstone { tombstone } => {
                self.tombstones.retain(|t| {
                    !(t.sha256 == tombstone.sha256 && t.approval == tombstone.approval)
                });
                self.tombstones.push(tombstone.clone());
                done()
            }
            Ask::Delete { key } => {
                assert!(key.starts_with("blobs/sha256/"), "{key}");
                self.r2.remove(key);
                done()
            }
        }
    }

    fn answer(&mut self, effects: &[Effect]) -> Outcome {
        let mut out = done();
        for e in effects {
            match e {
                Effect::Common(Common::Sleep { ms }) => {
                    self.sleeps.push(*ms);
                    self.now_ms += i64::try_from(*ms).unwrap_or(0);
                }
                Effect::Common(_) => {}
                Effect::Ask(a) => {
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
                                "<Error><Code>SlowDown</Code><Message>Too many requests</Message></Error>",
                                None,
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

    fn run_machine(&mut self, m: &mut Dehydrate) -> Report {
        let mut outcome = None;
        for _ in 0..100_000 {
            self.now_ms += 1;
            match m.step(&Env::at(self.now_ms), outcome.take()) {
                Step::Do(effects) => outcome = Some(self.answer(&effects)),
                Step::Wait => panic!("the run waits"),
                Step::Done(r) => return r,
            }
        }
        panic!("the run did not end")
    }

    fn run(&mut self, j: JobSpec) -> Report {
        let mut m = Dehydrate::new(j);
        self.run_machine(&mut m)
    }

    fn asked(&self, name: &str) -> usize {
        self.asks.iter().filter(|a| a.name() == name).count()
    }
}

fn with(mode: Mode) -> JobSpec {
    let mut j = job();
    j.mode = mode;
    j
}

fn lock_all(f: &mut Fake, days: i64) {
    for c in f.b2.values_mut() {
        c.retain_until_ms = Some(NOW + days * DAY_MS);
        c.mode = Some("governance".into());
    }
}

/// Verify, lock and tombstone every blob.
fn tombstone_all(f: &mut Fake) {
    let r = f.run(with(Mode::Verify));
    assert_eq!(r.ending, Ending::Done, "{r:?}");
    let r = f.run(with(Mode::Lock));
    assert_eq!(r.ending, Ending::Done, "{r:?}");
    let r = f.run(with(Mode::Tombstone));
    assert_eq!(r.ending, Ending::Done, "{r:?}");
}

#[test]
fn a_mail_shared_blob_is_kept() {
    let mut f = Fake::new(&["a.jpg", "b.jpg"]);
    lock_all(&mut f, 120);
    f.mail.insert(sha("a.jpg"));
    let r = f.run(with(Mode::Verify));
    assert_eq!(r.ending, Ending::Done);
    assert_eq!(r.counts.verified, 1);
    assert_eq!(r.counts.dehydratable, 1);
    assert_eq!(r.kept.get(&Reason::Mail), Some(&1));
    assert_eq!(f.marks[&sha("a.jpg")].state, MarkState::Kept);
    assert_eq!(f.marks[&sha("a.jpg")].reason, Some(Reason::Mail));
    assert_eq!(f.marks[&sha("b.jpg")].state, MarkState::Verified);
    // Nothing of a's was read from B2.
    assert_eq!(f.asked("read"), 1);
    // A tombstone run then leaves a alone.
    let r = f.run(with(Mode::Tombstone));
    assert_eq!(r.counts.tombstoned, 1);
    assert!(f.tombstones.iter().all(|t| t.sha256 == sha("b.jpg")));
}

#[test]
fn a_missing_short_or_different_copy_is_kept() {
    let mut f = Fake::new(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"]);
    lock_all(&mut f, 120);
    f.b2.remove("from-r2/2024/a.jpg");
    f.copy("b.jpg").size -= 1;
    f.copy("c.jpg").sha256 = sha("other");
    let r = f.run(with(Mode::Verify));
    assert_eq!(r.kept.get(&Reason::NoCopy), Some(&1));
    assert_eq!(r.kept.get(&Reason::SizeDiffers), Some(&1));
    assert_eq!(r.kept.get(&Reason::HashDiffers), Some(&1));
    assert_eq!(r.counts.verified, 1);
    // Only the copies of the right size were read.
    assert_eq!(f.asked("read"), 2);
    assert_eq!(r.rules[0].missing, 1);
    assert_eq!(r.rules[0].found, 3);
}

#[test]
fn an_inventory_is_sized_so_unverified_and_counts_candidates_by_rule() {
    let mut f = Fake::new(&["a.jpg", "b.jpg"]);
    f.b2.remove("from-r2/2024/b.jpg");
    let r = f.run(with(Mode::Inventory));
    assert_eq!(r.ending, Ending::Done);
    assert_eq!(r.kept.get(&Reason::Unverified), Some(&1));
    assert_eq!(r.kept.get(&Reason::NoCopy), Some(&1));
    assert_eq!(r.counts.candidates, 1);
    assert_eq!(r.rules[0].candidates, 1);
    assert_eq!(r.rules[0].blobs, 2);
    assert_eq!(f.asked("read"), 0);
    assert_eq!(f.asked("export_record"), 1);
    assert!(
        f.asks.iter().all(|a| !a.writes()),
        "an inventory writes nothing"
    );
}

#[test]
fn a_lock_short_of_ninety_days_is_unlocked_until_a_lock_run() {
    let mut f = Fake::new(&["a.jpg"]);
    lock_all(&mut f, 30);
    let r = f.run(with(Mode::Verify));
    assert_eq!(r.counts.verified, 1);
    assert_eq!(r.counts.dehydratable, 0);
    assert_eq!(f.marks[&sha("a.jpg")].reason, Some(Reason::Unlocked));
    let r = f.run(with(Mode::Tombstone));
    assert_eq!(r.kept.get(&Reason::Unlocked), Some(&1));
    assert!(f.tombstones.is_empty());
    let r = f.run(with(Mode::Lock));
    assert_eq!(r.counts.locked, 1);
    let until = f.copy("a.jpg").retain_until_ms.expect("locked");
    assert!(until >= NOW + (90 + 7 + 7) * DAY_MS);
    assert_eq!(f.marks[&sha("a.jpg")].state, MarkState::Locked);
    // A second lock run asks B2 to lock nothing more.
    let locks = f.asked("lock");
    let r = f.run(with(Mode::Lock));
    assert_eq!(r.counts.already_locked, 1);
    assert_eq!(f.asked("lock"), locks);
    let r = f.run(with(Mode::Tombstone));
    assert_eq!(r.counts.tombstoned, 1);
    let t = &f.tombstones[0];
    assert_eq!((t.reason.as_str(), t.state), (DEHYDRATED, State::Open));
    assert_eq!(t.approval, job().run);
    assert_eq!(Some(&t.evidence), f.marks[&sha("a.jpg")].digest.as_ref());
}

#[test]
fn a_sized_copy_is_never_tombstoned_unverified() {
    let mut f = Fake::new(&["a.jpg"]);
    lock_all(&mut f, 120);
    let r = f.run(with(Mode::Tombstone));
    assert_eq!(r.kept.get(&Reason::Unverified), Some(&1));
    assert!(f.tombstones.is_empty());
}

#[test]
fn purge_only_after_the_grace_and_only_blob_keys() {
    let mut f = Fake::new(&["a.jpg", "b.jpg"]);
    lock_all(&mut f, 120);
    tombstone_all(&mut f);
    assert_eq!(f.tombstones.len(), 2);
    let before = f.r2.clone();
    let r = f.run(with(Mode::Purge));
    assert_eq!(r.counts.not_yet, 2);
    assert_eq!(f.asked("delete"), 0);
    assert_eq!(f.r2, before);
    f.now_ms += 8 * DAY_MS;
    let r = f.run(with(Mode::Purge));
    assert_eq!(r.ending, Ending::Done, "{r:?}");
    assert_eq!(r.counts.purged, 2);
    let deleted: Vec<String> = f
        .asks
        .iter()
        .filter_map(|a| match a {
            Ask::Delete { key } => Some(key.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(deleted.len(), 2);
    assert!(deleted.iter().all(|k| k.starts_with("blobs/sha256/")));
    assert!(f.r2.contains("index/lines/0001.jsonl"));
    assert!(f.r2.contains("ingest/runs/run-a/manifest/00000000.jsonl"));
    assert!(f.tombstones.iter().all(|t| t.state == State::Purged));
    assert_eq!(f.marks[&sha("a.jpg")].state, MarkState::Purged);
    // The index rows stay; a run after passes over them.
    assert_eq!(f.blobs.len(), 2);
    let r = f.run(with(Mode::Verify));
    assert_eq!(r.counts.gone, 2);
}

#[test]
fn a_changed_copy_refuses_the_purge() {
    let mut f = Fake::new(&["a.jpg"]);
    lock_all(&mut f, 120);
    tombstone_all(&mut f);
    f.copy("a.jpg").sha256 = sha("replaced");
    f.now_ms += 8 * DAY_MS;
    let r = f.run(with(Mode::Purge));
    assert_eq!(r.counts.purged, 0);
    assert_eq!(r.kept.get(&Reason::HashDiffers), Some(&1));
    assert_eq!(f.asked("delete"), 0);
    assert_eq!(f.tombstones[0].state, State::Open);
}

#[test]
fn a_mail_ref_during_the_grace_keeps_the_blob_and_shows_it_again() {
    let mut f = Fake::new(&["a.jpg"]);
    lock_all(&mut f, 120);
    tombstone_all(&mut f);
    f.mail.insert(sha("a.jpg"));
    f.now_ms += 8 * DAY_MS;
    let r = f.run(with(Mode::Purge));
    assert_eq!(r.counts.purged, 0);
    assert_eq!(r.kept.get(&Reason::Mail), Some(&1));
    assert_eq!(r.counts.restored, 1);
    assert_eq!(f.asked("delete"), 0);
    assert_eq!(f.tombstones[0].state, State::Restored);
}

#[test]
fn a_dry_run_writes_nothing() {
    let mut f = Fake::new(&["a.jpg"]);
    lock_all(&mut f, 120);
    tombstone_all(&mut f);
    f.now_ms += 8 * DAY_MS;
    let before = f.asks.len();
    let mut j = with(Mode::Purge);
    j.dry_run = true;
    let r = f.run(j);
    assert_eq!(r.counts.would_purge, 1);
    assert!(f.asks[before..].iter().all(|a| !a.writes()));
    assert_eq!(f.tombstones[0].state, State::Open);
}

#[test]
fn throttled_heads_and_reads_are_waited_out() {
    let mut f = Fake::new(&["a.jpg", "b.jpg"]);
    lock_all(&mut f, 120);
    f.throttling.insert("head", 5);
    f.throttling.insert("read", 4);
    let r = f.run(with(Mode::Verify));
    assert_eq!(r.ending, Ending::Done);
    assert_eq!(r.counts.verified, 2);
    assert_eq!(r.counts.failed, 0);
    assert_eq!(r.counts.throttled, 9);
    assert!(r.counts.throttle_ms >= 9 * pigeon_buckets_s3::THROTTLE_MIN_MS);
}

#[test]
fn a_pace_is_short_and_soon_let_go() {
    let mut p = Pace::default();
    for _ in 0..20 {
        p.throttled();
    }
    assert_eq!(p.ms, PACE_MAX_MS);
    // One more refusal starts the count of calm answers over.
    for _ in 1..PACE_EASE_AFTER {
        p.succeeded();
    }
    p.throttled();
    assert_eq!((p.ms, p.calm), (PACE_MAX_MS, 0));
    // Then it eases by a third at a time, and is let go within a hundred answers.
    for _ in 0..PACE_EASE_AFTER {
        p.succeeded();
    }
    assert_eq!(p.ms, PACE_MAX_MS * 2 / 3);
    for _ in 0..100 {
        p.succeeded();
    }
    assert!(p.is_idle(), "{p:?}");
}

#[test]
fn a_longer_pace_kept_before_is_held_to_the_longest() {
    let mut f = Fake::new(&["a.jpg", "b.jpg", "c.jpg"]);
    lock_all(&mut f, 120);
    let mut m = Dehydrate::new(with(Mode::Verify));
    m.pace.ms = 10_000;
    let r = f.run_machine(&mut m);
    assert_eq!(r.ending, Ending::Done);
    assert_eq!(r.counts.verified, 3);
    assert!(!f.sleeps.is_empty());
    assert!(
        f.sleeps.iter().all(|ms| *ms <= PACE_MAX_MS),
        "{:?}",
        f.sleeps
    );
}

/// A verify of one large copy throttled `parts` times, each after more of it was read (`moves`)
/// or at the same place.
fn read_in_parts(parts: u64, moves: bool) -> Report {
    let mut f = Fake::new(&["a.jpg"]);
    lock_all(&mut f, 120);
    let mut m = Dehydrate::new(with(Mode::Verify));
    let (mut outcome, mut read) = (None, 0);
    for _ in 0..100_000 {
        f.now_ms += 1;
        // Saved and read again at each step, as a host does between its slices.
        m = Dehydrate::load(m.save()).unwrap();
        let effects = match m.step(&Env::at(f.now_ms), outcome.take()) {
            Step::Do(effects) => effects,
            Step::Wait => panic!("the run waits"),
            Step::Done(r) => return r,
        };
        let reads = effects
            .iter()
            .any(|e| matches!(e, Effect::Ask(Ask::Read { .. })));
        outcome = Some(if reads && read < parts {
            if moves {
                read += 1;
            }
            Outcome::Answer(Answer::Reading {
                read: read.max(1),
                problems: Problems::one(pigeon_buckets_s3::answer_problem(
                    503,
                    "<Error><Code>SlowDown</Code></Error>",
                    None,
                    f.now_ms,
                )),
            })
        } else {
            f.answer(&effects)
        });
    }
    panic!("the run did not end")
}

#[test]
fn a_read_that_comes_further_has_its_tries_anew() {
    // Far more throttles than one effect's tries bear, each after more of the copy was read.
    let parts = u64::from(ATTEMPTS * (THROTTLE_TRIES + 1)) * 5;
    let r = read_in_parts(parts, true);
    assert_eq!(r.ending, Ending::Done);
    assert_eq!(r.counts.verified, 1, "{:?}", r.failures);
    assert_eq!(r.counts.failed, 0);
    assert_eq!(r.counts.throttled, parts);
    // One that comes no further still fails, so a run ends.
    let r = read_in_parts(parts, false);
    assert_eq!(r.counts.failed, 1);
    assert_eq!(r.counts.verified, 0);
}

#[test]
fn a_failing_read_counts_the_blob_failed_and_goes_on() {
    let mut f = Fake::new(&["a.jpg", "b.jpg"]);
    lock_all(&mut f, 120);
    f.failing.insert("read", ATTEMPTS);
    let r = f.run(with(Mode::Verify));
    assert_eq!(r.ending, Ending::Done);
    assert_eq!(r.counts.failed, 1);
    assert_eq!(r.counts.verified, 1);
    assert!(r.failures[0].reason.starts_with("read failed"));
    // Unreadable mail references fail the run before anything is judged.
    let mut f = Fake::new(&["a.jpg"]);
    f.failing.insert("mail_refs", ATTEMPTS);
    let r = f.run(with(Mode::Verify));
    assert_eq!(r.ending, Ending::Failed);
    assert_eq!(f.asked("page"), 0);
}

#[test]
fn shards_split_the_sha256_space() {
    let names: Vec<String> = (0..40).map(|i| format!("{i}.jpg")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut f = Fake::new(&refs);
    lock_all(&mut f, 120);
    let mut j = with(Mode::Verify);
    j.shards = Some(4);
    let mut seen = 0;
    for s in j.shards(4).expect("shards") {
        let r = f.run(s);
        assert_eq!(r.ending, Ending::Done);
        assert!(r.counts.blobs < 40);
        seen += r.counts.blobs;
    }
    assert_eq!(seen, 40);
    assert_eq!(f.asked("read"), 40);
}

#[test]
fn a_budget_stops_the_run_and_a_resume_goes_on() {
    let mut f = Fake::new(&["a.jpg", "b.jpg", "c.jpg"]);
    lock_all(&mut f, 120);
    let mut j = with(Mode::Verify);
    j.max_reads = Some(1);
    let r = f.run(j);
    assert_eq!(r.ending, Ending::Stopped);
    assert_eq!(r.counts.reads, 1);
    assert!(r.problems.codes().contains(&"buckets.dehydrate.budget"));
    let mut j = with(Mode::Verify);
    j.run = "20261204-dehydrate-home-a-0a1b2c-2".into();
    j.resume = r.resume();
    let r2 = f.run(j);
    assert_eq!(r2.ending, Ending::Done);
    assert_eq!(r.counts.verified + r2.counts.verified, 3);
}

#[test]
fn restore_before_and_after_a_purge() {
    let mut f = Fake::new(&["a.jpg", "b.jpg"]);
    lock_all(&mut f, 120);
    tombstone_all(&mut f);
    // Before a purge: the tombstones reopen, nothing to read back.
    let mut j = with(Mode::Restore);
    j.only = Some(vec![sha("a.jpg")]);
    let heads = f.asked("head");
    let r = f.run(j);
    assert_eq!(r.counts.restored, 1);
    assert!(r.hydrate.is_empty());
    assert_eq!(f.asked("head"), heads, "a restore asks B2 nothing");
    assert!(
        f.tombstones
            .iter()
            .any(|t| t.sha256 == sha("a.jpg") && t.state == State::Restored)
    );
    // b purged after its grace: a restore names its B2 key.
    f.now_ms += 8 * DAY_MS;
    let r = f.run(with(Mode::Purge));
    assert_eq!(r.counts.purged, 1);
    let r = f.run(with(Mode::Restore));
    assert_eq!(r.counts.to_hydrate, 1);
    assert_eq!(r.hydrate.len(), 1);
    assert_eq!(r.hydrate[0].account, "backblaze:home-a");
    assert_eq!(r.hydrate[0].bucket, "photos-copy-a");
    assert_eq!(r.hydrate[0].keys, ["from-r2/2024/b.jpg"]);
    // Once a hydrate put the bytes back, the restore closes the tombstone.
    f.r2.insert(pigeon_content::blob_key(&sha("b.jpg")).expect("a key"));
    let r = f.run(with(Mode::Restore));
    assert_eq!(r.counts.restored, 1);
    assert!(r.hydrate.is_empty());
    assert!(f.tombstones.iter().all(|t| t.state == State::Restored));
}

#[test]
fn a_snapshot_resumes_and_one_from_before_reads() {
    let mut f = Fake::new(&["a.jpg", "b.jpg"]);
    lock_all(&mut f, 120);
    f.throttling.insert("read", 1);
    let mut m = Dehydrate::new(with(Mode::Verify));
    // Step until the first read is asked, save, and resume from the snapshot.
    let mut outcome = None;
    loop {
        f.now_ms += 1;
        match m.step(&Env::at(f.now_ms), outcome.take()) {
            Step::Do(effects) => {
                let reading = effects
                    .iter()
                    .any(|e| matches!(e, Effect::Ask(Ask::Read { .. })));
                if reading {
                    break;
                }
                outcome = Some(f.answer(&effects));
            }
            other => panic!("{other:?}"),
        }
    }
    let saved = m.save();
    let mut resumed = Dehydrate::load(saved.clone()).expect("loads");
    assert_eq!(resumed, m);
    let r = f.run_machine(&mut resumed);
    assert_eq!(r.counts.verified, 2);
    // A snapshot written before the serde-default fields (no pace, throttles, counts of
    // throttles, mail, rules) still reads.
    let old = json!({
        "job": serde_json::to_value(with(Mode::Verify)).expect("json"),
        "phase": "walking",
        "listed": false,
        "counts": { "blobs": 0, "bytes": 0 }
    });
    let mut m = Dehydrate::load(old).expect("an older snapshot reads");
    assert!(m.pace.is_idle());
    let r = f.run_machine(&mut m);
    assert_eq!(r.ending, Ending::Done);
    assert!(Dehydrate::load(json!({ "phase": "walking" })).is_err());
}

#[test]
fn a_tombstoned_blob_keeps_its_state_and_its_lock_can_be_lengthened() {
    let mut f = Fake::new(&["a.jpg"]);
    lock_all(&mut f, 120);
    tombstone_all(&mut f);
    let r = f.run(with(Mode::Verify));
    assert_eq!(r.counts.already_tombstoned, 1);
    assert_eq!(f.marks[&sha("a.jpg")].state, MarkState::Tombstoned);
    // Late: the lock has worn down below 90 days; a lock run lengthens it.
    f.now_ms += 40 * DAY_MS;
    let r = f.run(with(Mode::Lock));
    assert_eq!(r.counts.locked, 1, "{r:?}");
    assert_eq!(f.marks[&sha("a.jpg")].state, MarkState::Tombstoned);
    let r = f.run(with(Mode::Purge));
    assert_eq!(r.counts.purged, 1, "{r:?}");
}

#[test]
fn a_shorten_brings_the_purge_forward_and_never_back() {
    let mut f = Fake::new(&["a.jpg", "b.jpg"]);
    lock_all(&mut f, 120);
    tombstone_all(&mut f);
    let after = |f: &Fake, days: i64| {
        f.tombstones
            .iter()
            .all(|t| t.purge_after_ms == t.at_ms + days * DAY_MS)
    };
    assert!(after(&f, 7));
    // A day on, a purge is refused within the 7 days' grace.
    f.now_ms += DAY_MS + 1;
    assert_eq!(f.run(with(Mode::Purge)).counts.not_yet, 2);

    // A dry run counts, writes nothing.
    let mut j = with(Mode::Shorten);
    j.policy.grace_days = 1;
    j.dry_run = true;
    let heads = f.asked("head");
    let r = f.run(j.clone());
    assert_eq!(r.counts.would_shorten, 2, "{:?}", r.counts);
    assert!(after(&f, 7));

    // The grace lowered to a day: each purgeable a day after it was written; no B2 request,
    // the marks left as they were.
    j.dry_run = false;
    let r = f.run(j.clone());
    assert_eq!(r.ending, Ending::Done, "{r:?}");
    assert_eq!(r.counts.shortened, 2, "{:?}", r.counts);
    assert_eq!(f.asked("head"), heads, "a shorten asks B2 nothing");
    assert!(after(&f, 1));
    assert!(f.tombstones.iter().all(|t| t.state == State::Open));
    assert_eq!(f.marks[&sha("a.jpg")].state, MarkState::Tombstoned);

    // Never later: a longer grace leaves them, as does the same one again.
    let mut longer = j.clone();
    longer.policy.grace_days = 30;
    let r = f.run(longer);
    assert_eq!((r.counts.shortened, r.counts.already_short), (0, 2));
    assert!(after(&f, 1));

    // And the purge now goes on, on fresh evidence as ever.
    let r = f.run(with(Mode::Purge));
    assert_eq!(r.counts.purged, 2, "{:?}", r.counts);
    // A purged or restored tombstone is not one to shorten.
    let r = f.run(j);
    assert_eq!((r.counts.shortened, r.counts.not_tombstoned), (0, 2));
}

#[test]
fn a_shorten_to_no_grace_lets_the_purge_go_on_now() {
    let mut f = Fake::new(&["a.jpg"]);
    lock_all(&mut f, 120);
    tombstone_all(&mut f);
    assert_eq!(f.run(with(Mode::Purge)).counts.not_yet, 1);
    let mut j = with(Mode::Shorten);
    j.policy.grace_days = 0;
    let r = f.run(j);
    assert_eq!(r.counts.shortened, 1, "{:?}", r.counts);
    assert!(f.tombstones.iter().all(|t| t.purge_after_ms == t.at_ms));
    let r = f.run(with(Mode::Purge));
    assert_eq!(r.counts.purged, 1, "{:?}", r.counts);
}

/// `a` has a lighter copy, `b` a record whose copy is gone, `c` none.
fn lighter() -> (Fake, impl Fn(Mode) -> JobSpec) {
    let mut f = Fake::new(&["a.mov", "b.mov", "c.pdf"]);
    f.recorded.insert(sha("a.mov"));
    f.recorded.insert(sha("b.mov"));
    f.made.insert(sha("a.mov"), sha("a.mp4"));
    let job = |mode| {
        let mut j = with(mode);
        j.policy.require_rendition = true;
        j.policy.min_lock_days = 365;
        j
    };
    (f, job)
}

#[test]
fn only_a_blob_with_a_lighter_copy_is_dehydrated() {
    let (mut f, job) = lighter();
    for mode in [Mode::Inventory, Mode::Verify, Mode::Lock, Mode::Tombstone] {
        let r = f.run(job(mode));
        assert_eq!(r.ending, Ending::Done, "{r:?}");
        // After the verify, `b` is not taken up again: it was never verified.
        let never = u64::from(matches!(mode, Mode::Lock | Mode::Tombstone));
        assert_eq!(
            r.kept.get(&Reason::NoRendition),
            Some(&(2 - never)),
            "{mode:?}"
        );
        // An inventory reads nothing back, so `a` is only a candidate.
        if mode == Mode::Inventory {
            assert_eq!(r.counts.candidates, 1);
        } else {
            assert_eq!(r.counts.kept, 2, "{mode:?}");
        }
        assert_eq!(r.failures, vec![], "{mode:?}");
    }
    // Nothing was read of, or locked for, what stays.
    assert_eq!(f.asked("read"), 1);
    assert_eq!(f.asked("lock"), 1);
    assert_eq!(f.asked("head"), 4);
    let until = f.copy("a.mov").retain_until_ms.expect("locked");
    assert!(until >= NOW + 365 * DAY_MS);
    f.now_ms += 8 * DAY_MS;
    let r = f.run(job(Mode::Purge));
    assert_eq!(r.counts.purged, 1, "{r:?}");
    for (name, there) in [("a.mov", false), ("b.mov", true), ("c.pdf", true)] {
        let key = pigeon_content::blob_key(&sha(name)).expect("a key");
        assert_eq!(f.r2.contains(&key), there, "{name}");
    }
}

#[test]
fn blobs_passed_over_do_not_hide_a_run_whose_every_request_fails() {
    let names: Vec<String> = (0..60).map(|i| format!("{i}.mov")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut f = Fake::new(&refs);
    // One in three has a lighter copy, so others are passed over between any two.
    let mut shas: Vec<String> = names.iter().map(|n| sha(n)).collect();
    shas.sort();
    for s in shas.iter().step_by(3) {
        f.recorded.insert(s.clone());
        f.made.insert(s.clone(), sha("lighter"));
    }
    f.failing.insert("head", u32::MAX);
    let mut j = with(Mode::Verify);
    j.policy.require_rendition = true;
    let r = f.run(j);
    assert_eq!(r.ending, Ending::Failed);
    assert_eq!(r.counts.failed, u64::from(FAILS_MAX));
}

#[test]
fn a_purge_keeps_a_blob_whose_lighter_copy_went_away() {
    for forgotten in [false, true] {
        let (mut f, job) = lighter();
        for mode in [Mode::Verify, Mode::Lock, Mode::Tombstone] {
            f.run(job(mode));
        }
        assert_eq!(f.tombstones.len(), 1);
        f.now_ms += 8 * DAY_MS;
        f.made.clear();
        if forgotten {
            f.recorded.clear();
        }
        // A dry run changes nothing.
        let mut dry = job(Mode::Purge);
        dry.dry_run = true;
        f.run(dry);
        assert_eq!(f.tombstones[0].state, State::Open);
        let r = f.run(job(Mode::Purge));
        assert_eq!((r.counts.purged, r.counts.restored), (0, 1), "{r:?}");
        assert_eq!(f.asked("delete"), 0);
        // Its bytes stay and it is shown again.
        assert_eq!(f.tombstones[0].state, State::Restored);
        assert_eq!(f.marks[&sha("a.mov")].state, MarkState::Restored);
        assert_eq!(f.marks[&sha("a.mov")].reason, Some(Reason::NoRendition));
    }
}

#[test]
fn a_lighter_copy_not_answered_deletes_nothing() {
    let (mut f, job) = lighter();
    for mode in [Mode::Verify, Mode::Lock, Mode::Tombstone] {
        f.run(job(mode));
    }
    f.now_ms += 8 * DAY_MS;
    f.failing.insert("rendition", ATTEMPTS);
    let r = f.run(job(Mode::Purge));
    assert_eq!((r.counts.failed, r.counts.purged), (1, 0), "{r:?}");
    assert_eq!(f.tombstones[0].state, State::Open);
}

#[test]
fn without_the_rule_no_lighter_copy_is_asked_for() {
    let (mut f, _) = lighter();
    let r = f.run(with(Mode::Verify));
    assert_eq!(r.counts.verified, 3);
    assert_eq!(f.asked("rendition"), 0);
}
