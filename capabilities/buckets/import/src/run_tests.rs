//! The run against a fake Cloudflare: its buckets, tokens and one Super Slurper job.

use std::collections::{BTreeMap, BTreeSet};

use pigeon_kit::machine::{Common, Machine, Reply, Run, Step};
use pigeon_kit::{Env, Problem, Problems};
use serde_json::json;

use crate::compare::Listed;
use crate::job::tests::job;
use crate::machine::*;
use crate::slurper::{self, LogEntry, LogType, Status};
use crate::{JobSpec, Side, codes};

/// What the fake does when asked.
#[derive(Default)]
struct Fake {
    now_ms: i64,
    buckets: BTreeSet<String>,
    source: BTreeMap<String, u64>,
    target: BTreeMap<String, u64>,
    /// Progress answered by each poll in turn; the last repeats.
    polls: Vec<(Status, u64, u64, u64, u64)>,
    polled: usize,
    logs: Vec<LogEntry>,
    minted: Vec<String>,
    revoked: Vec<String>,
    busy: u32,
    remint: u32,
    /// Effects by name that fail, how many times.
    failing: BTreeMap<&'static str, u32>,
    page: usize,
    /// Every effect asked, by name, in order.
    calls: Vec<String>,
    started_with: Option<String>,
    /// Whether a pause loses the tokens' values, as the Worker does (its turn ends with it).
    forgets: bool,
    /// The tokens whose values are held.
    held: BTreeSet<String>,
    /// Why a retry's bucket is refused, when it is.
    refuse: Option<String>,
}

fn failed(what: &str) -> Outcome {
    Outcome::Reply(Reply::Failed {
        problems: Problems::one(Problem::error(codes::SLURPER, format!("{what} failed"))),
    })
}

fn done() -> Outcome {
    Outcome::Reply(Reply::Done)
}

impl Fake {
    fn new() -> Self {
        let source: BTreeMap<String, u64> = [("a/1.jpg", 10), ("a/2.jpg", 20), ("b.txt", 3)]
            .into_iter()
            .map(|(k, s)| (k.to_owned(), s))
            .collect();
        Fake {
            now_ms: Env::test().now_ms,
            source,
            page: 2,
            ..Fake::default()
        }
    }

    fn env(&self) -> Env {
        Env::test().with_now(self.now_ms)
    }

    fn answer(&mut self, effects: &[Effect]) -> Outcome {
        let mut out = done();
        for e in effects {
            match e {
                Effect::Common(Common::Sleep { ms }) => {
                    self.calls.push("sleep".into());
                    self.now_ms += i64::try_from(*ms).unwrap_or(0);
                    if self.forgets {
                        self.held.clear();
                    }
                }
                Effect::Common(c) => self.calls.push(c.kind().into()),
                Effect::Ask(a) => {
                    self.calls.push(a.name().into());
                    if let Some(n) = self.failing.get_mut(a.name())
                        && *n > 0
                    {
                        *n -= 1;
                        return failed(a.name());
                    }
                    out = self.ask(a);
                }
            }
        }
        out
    }

    fn ask(&mut self, a: &Ask) -> Outcome {
        match a {
            Ask::CreateBucket { bucket } => {
                if self.buckets.insert(bucket.clone()) {
                    done()
                } else {
                    Outcome::Answer(Answer::Exists)
                }
            }
            Ask::CheckBucket { bucket, .. } => {
                if let Some(reason) = &self.refuse {
                    Outcome::Answer(Answer::Refused {
                        reason: reason.clone(),
                    })
                } else if self.buckets.contains(bucket) {
                    done()
                } else {
                    Outcome::Answer(Answer::Missing)
                }
            }
            Ask::Mint { .. } => {
                let id = format!("tok-{}", self.minted.len() + 1);
                self.minted.push(id.clone());
                self.held.insert(id.clone());
                Outcome::Answer(Answer::Minted {
                    token: id,
                    expires_on: None,
                })
            }
            Ask::StartJob { token, .. } => {
                if self.busy > 0 {
                    self.busy -= 1;
                    return Outcome::Answer(Answer::Busy);
                }
                if self.remint > 0 {
                    self.remint -= 1;
                    return Outcome::Answer(Answer::Remint);
                }
                if self.forgets && !self.held.contains(token) {
                    return Outcome::Answer(Answer::Remint);
                }
                self.started_with = Some(token.clone());
                Outcome::Answer(Answer::Started {
                    job: "job-1".into(),
                })
            }
            Ask::Poll { .. } => {
                let i = self.polled.min(self.polls.len().saturating_sub(1));
                self.polled += 1;
                let (status, objects, transferred, skipped, failed) = self
                    .polls
                    .get(i)
                    .copied()
                    .unwrap_or((Status::Running, 0, 0, 0, 0));
                Outcome::Answer(Answer::Polled {
                    progress: slurper::Progress {
                        id: "job-1".into(),
                        status,
                        objects,
                        transferred_objects: transferred,
                        skipped_objects: skipped,
                        failed_objects: failed,
                        ..slurper::Progress::default()
                    },
                })
            }
            Ask::Logs { offset, limit, .. } => {
                let from = usize::try_from(*offset).unwrap_or(0).min(self.logs.len());
                let to = (from + *limit as usize).min(self.logs.len());
                Outcome::Answer(Answer::Logs {
                    logs: self.logs[from..to].to_vec(),
                })
            }
            Ask::Revoke { token } => {
                self.revoked.push(token.clone());
                done()
            }
            Ask::Pause { .. } | Ask::Resume { .. } | Ask::Abort { .. } => done(),
            Ask::List { side, token, .. } => {
                let m = match side {
                    Side::Source => &self.source,
                    Side::Target => &self.target,
                };
                let from: usize = token.as_deref().map_or(0, |t| t.parse().unwrap_or(0));
                let objects: Vec<Listed> = m
                    .iter()
                    .skip(from)
                    .take(self.page)
                    .map(|(k, s)| Listed {
                        key: k.clone(),
                        size: *s,
                    })
                    .collect();
                let to = from + objects.len();
                Outcome::Answer(Answer::Listed {
                    objects,
                    next: (to < m.len()).then(|| to.to_string()),
                })
            }
        }
    }

    fn ran(&self, name: &str) -> usize {
        self.calls.iter().filter(|c| *c == name).count()
    }

    fn at(&self, name: &str) -> Option<usize> {
        self.calls.iter().position(|c| c == name)
    }
}

/// Steps until the run ends or waits; `None` when it waits.
fn drive(m: &mut Import, fake: &mut Fake) -> Option<Report> {
    let mut outcome = None;
    for _ in 0..10_000 {
        let env = fake.env();
        match m.step(&env, outcome.take()) {
            Step::Do(effects) => outcome = Some(fake.answer(&effects)),
            Step::Wait => return None,
            Step::Done(r) => return Some(r),
        }
    }
    panic!("the run did not end");
}

fn log(t: LogType, key: Option<&str>) -> LogEntry {
    LogEntry {
        created_at: String::new(),
        job: "job-1".into(),
        log_type: t,
        message: Some("said".into()),
        object_key: key.map(str::to_owned),
    }
}

/// A job that copies all but `b.txt`, which fails; the target lacks it.
fn copied(fake: &mut Fake) {
    fake.target = fake.source.clone();
    fake.target.remove("b.txt");
    fake.polls = vec![
        (Status::Running, 3, 1, 0, 0),
        (Status::Running, 3, 2, 0, 1),
        (Status::Completed, 3, 2, 0, 1),
    ];
    fake.logs = vec![
        log(LogType::MigrationStart, None),
        log(LogType::ImportErrorRetryExhaustion, Some("b.txt")),
        log(LogType::MigrationComplete, None),
    ];
}

#[test]
fn an_approved_import_copies_follows_revokes_and_compares() {
    let mut fake = Fake::new();
    copied(&mut fake);
    let mut m = Import::new(job());
    let first = m.step(&fake.env(), None);
    assert_eq!(
        first,
        Step::Do(vec![Effect::Ask(Ask::CreateBucket {
            bucket: "home-a-temp-photos-a-2026-12-13".into()
        })])
    );
    let outcome = fake.answer(match &first {
        Step::Do(e) => e,
        _ => unreachable!(),
    });
    // The mint lasts the job's approved time, from the run's start.
    let Step::Do(mint) = m.step(&fake.env(), Some(outcome)) else {
        panic!("a mint");
    };
    assert_eq!(
        mint,
        vec![Effect::Ask(Ask::Mint {
            bucket: "home-a-temp-photos-a-2026-12-13".into(),
            ttl_ms: job().max_ms()
        })]
    );
    let outcome = fake.answer(&mint);
    let Step::Do(start) = m.step(&fake.env(), Some(outcome)) else {
        panic!("a start");
    };
    assert!(
        matches!(&start[..], [Effect::Ask(Ask::StartJob { token, bucket, .. })]
        if token == "tok-1" && bucket == "home-a-temp-photos-a-2026-12-13")
    );
    let outcome = fake.answer(&start);
    m.step(&fake.env(), Some(outcome));
    m.asked.clear();
    let mut m2 = m.clone();
    // Re-asked from the state alone: the poll.
    assert!(
        matches!(m2.next(&fake.env()), Step::Do(e) if e == vec![Effect::Ask(Ask::Poll { job: "job-1".into() })])
    );
    let r = drive(&mut m2, &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Done);
    assert_eq!(r.job.as_deref(), Some("job-1"));
    assert_eq!(fake.started_with.as_deref(), Some("tok-1"));
    assert_eq!(r.failed, 1);
    assert_eq!(r.failed_keys[0].key, "b.txt");
    assert_eq!(
        r.failed_keys[0].log_type,
        LogType::ImportErrorRetryExhaustion
    );
    let c = r.comparison.clone().expect("compared");
    assert_eq!((c.same, c.missing, c.extra, c.size_differs), (2, 1, 0, 0));
    assert_eq!(c.missing_keys[0].key, "b.txt");
    assert!(!r.complete());
    // Revoked once the job completed, before the buckets were listed; never aborted.
    assert_eq!(fake.revoked, ["tok-1"]);
    assert!(r.tokens.iter().all(|t| t.revoked));
    assert!(fake.at("revoke") < fake.at("list"));
    assert_eq!(fake.ran("abort"), 0);
    // Polls are paced by the watch, with progress for the host.
    assert_eq!(fake.ran("poll"), 3);
    assert!(fake.ran("sleep") >= 2);
    assert!(fake.ran("progress") >= 2);
    let p = r.progress.expect("progress");
    assert_eq!(
        (p.status, p.objects, p.transferred, p.failed),
        (Status::Completed, 3, 2, 1)
    );
    assert_eq!(r.bucket, "home-a-temp-photos-a-2026-12-13");
}

#[test]
fn a_whole_copy_is_complete() {
    let mut fake = Fake::new();
    fake.target = fake.source.clone();
    fake.polls = vec![(Status::Completed, 3, 3, 0, 0)];
    let r = drive(&mut Import::new(job()), &mut fake).expect("ended");
    assert!(r.complete(), "{r:?}");
    // The logs are read to their end once the job has ended.
    assert_eq!(fake.ran("logs"), 1);
}

#[test]
fn a_size_that_differs_and_a_key_too_many_are_reported() {
    let mut fake = Fake::new();
    fake.target = fake.source.clone();
    fake.target.insert("a/2.jpg".into(), 19);
    fake.target.insert("zz".into(), 1);
    fake.polls = vec![(Status::Completed, 3, 3, 0, 0)];
    let r = drive(&mut Import::new(job()), &mut fake).expect("ended");
    let c = r.comparison.clone().expect("compared");
    assert_eq!((c.size_differs, c.extra), (1, 1));
    assert_eq!(c.size_keys[0].key, "a/2.jpg");
    assert!(!r.complete() && r.ending == Ending::Done);
}

#[test]
fn the_source_is_listed_under_its_prefix() {
    let mut fake = Fake::new();
    fake.polls = vec![(Status::Completed, 0, 0, 0, 0)];
    let mut j = job();
    j.source.prefix = Some("a/".into());
    let mut m = Import::new(j);
    let mut outcome = None;
    let mut lists = Vec::new();
    loop {
        match m.step(&fake.env(), outcome.take()) {
            Step::Do(e) => {
                for x in &e {
                    if let Effect::Ask(Ask::List {
                        side,
                        prefix,
                        bucket,
                        ..
                    }) = x
                    {
                        lists.push((*side, prefix.clone(), bucket.clone()));
                    }
                }
                outcome = Some(fake.answer(&e));
            }
            Step::Done(_) => break,
            Step::Wait => panic!("waits"),
        }
    }
    assert!(lists.contains(&(Side::Source, Some("a/".into()), "photos-a".into())));
    assert!(lists.contains(&(Side::Target, None, "home-a-temp-photos-a-2026-12-13".into())));
}

#[test]
fn every_failed_or_skipped_key_is_read_page_by_page() {
    let mut fake = Fake::new();
    fake.target = fake.source.clone();
    fake.logs = (0..120)
        .map(|i| {
            let t = if i % 2 == 0 {
                LogType::ImportSkippedEmptyObject
            } else {
                LogType::ImportErrorRetryExhaustion
            };
            log(t, Some(&format!("k{i:03}")))
        })
        .chain([log(LogType::MigrationError, None)])
        .collect();
    fake.polls = vec![
        (Status::Running, 200, 79, 60, 60),
        (Status::Completed, 200, 79, 60, 60),
    ];
    let r = drive(&mut Import::new(job()), &mut fake).expect("ended");
    assert_eq!((r.failed, r.skipped), (60, 60));
    assert_eq!(r.skipped_keys[0].key, "k000");
    assert_eq!(r.failed_keys[59].key, "k119");
    assert_eq!(r.notes, ["MigrationError: said"]);
    // Three pages while running (0, 50, 100), and one more after it ended (121).
    assert_eq!(fake.ran("logs"), 4);
}

#[test]
fn a_bucket_that_exists_is_never_reused() {
    let mut fake = Fake::new();
    fake.buckets.insert(job().bucket);
    let r = drive(&mut Import::new(job()), &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Failed);
    assert_eq!(r.problems.codes(), ["buckets.import.exists"]);
    assert_eq!(fake.ran("mint"), 0);
}

#[test]
fn a_busy_account_is_waited_for() {
    let mut fake = Fake::new();
    copied(&mut fake);
    fake.busy = 2;
    let r = drive(&mut Import::new(job()), &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Done);
    assert_eq!(fake.ran("start_job"), 3);
    assert_eq!(fake.ran("mint"), 1);
    assert_eq!(
        r.notes,
        ["the account runs as many jobs as it may: waiting to start"]
    );
}

#[test]
fn a_busy_account_past_the_approved_time_fails() {
    let mut fake = Fake::new();
    fake.busy = u32::MAX;
    let mut j = job();
    j.max_minutes = 12;
    let r = drive(&mut Import::new(j), &mut fake).expect("ended");
    assert_eq!(r.problems.codes(), ["buckets.import.time"]);
    assert_eq!(fake.revoked, ["tok-1"]);
}

#[test]
fn stop_pauses_restart_resumes_and_abandon_aborts() {
    let mut fake = Fake::new();
    fake.polls = vec![(Status::Running, 3, 1, 0, 0)];
    let mut m = Import::new(job());
    // Into the job's first pause between polls.
    let mut outcome = None;
    loop {
        let Step::Do(e) = m.step(&fake.env(), outcome.take()) else {
            panic!("runs");
        };
        let sleeping = e
            .iter()
            .any(|x| matches!(x, Effect::Common(Common::Sleep { .. })));
        outcome = Some(fake.answer(&e));
        if sleeping && m.phase == Phase::Copying {
            break;
        }
    }
    m.stop();
    // The pause is answered; the job is paused and the run waits.
    let Step::Do(e) = m.step(&fake.env(), outcome.take()) else {
        panic!("a pause");
    };
    assert_eq!(
        e,
        vec![Effect::Ask(Ask::Pause {
            job: "job-1".into()
        })]
    );
    let o = fake.answer(&e);
    assert_eq!(m.step(&fake.env(), Some(o)), Step::Wait);
    assert_eq!(m.phase, Phase::Paused);
    assert_eq!(m.step(&fake.env(), None), Step::Wait);
    // Restarted: resumed, then polled.
    m.restart();
    let Step::Do(e) = m.step(&fake.env(), None) else {
        panic!("a resume");
    };
    assert_eq!(
        e,
        vec![Effect::Ask(Ask::Resume {
            job: "job-1".into()
        })]
    );
    let o = fake.answer(&e);
    let Step::Do(e) = m.step(&fake.env(), Some(o)) else {
        panic!("a poll");
    };
    assert_eq!(
        e,
        vec![Effect::Ask(Ask::Poll {
            job: "job-1".into()
        })]
    );
    // Stopped again, then abandoned while paused: aborted and revoked.
    let o = fake.answer(&e);
    m.stop();
    let Step::Do(e) = m.step(&fake.env(), Some(o)) else {
        panic!("a pause");
    };
    let o = fake.answer(&e);
    assert_eq!(m.step(&fake.env(), Some(o)), Step::Wait);
    m.abandon();
    let r = drive(&mut m, &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Aborted);
    assert_eq!(fake.ran("abort"), 1);
    assert_eq!(fake.revoked, ["tok-1"]);
    assert_eq!(fake.ran("list"), 0);
    // An ended run stays ended.
    assert!(matches!(m.step(&fake.env(), None), Step::Done(_)));
    m.abandon();
    m.stop();
    assert_eq!(m.phase, Phase::Aborted);
}

#[test]
fn a_stop_before_the_job_starts_abandons_it() {
    let mut fake = Fake::new();
    let mut m = Import::new(job());
    let Step::Do(e) = m.step(&fake.env(), None) else {
        panic!("create");
    };
    let o = fake.answer(&e);
    let Step::Do(e) = m.step(&fake.env(), Some(o)) else {
        panic!("mint");
    };
    m.stop();
    let o = fake.answer(&e);
    let r = drive_from(&mut m, &mut fake, o).expect("ended");
    assert_eq!(r.ending, Ending::Aborted);
    assert_eq!(fake.ran("start_job"), 0);
    assert_eq!(fake.ran("abort"), 0);
    assert_eq!(fake.revoked, ["tok-1"]);
}

fn drive_from(m: &mut Import, fake: &mut Fake, first: Outcome) -> Option<Report> {
    let mut outcome = Some(first);
    for _ in 0..10_000 {
        match m.step(&fake.env(), outcome.take()) {
            Step::Do(effects) => outcome = Some(fake.answer(&effects)),
            Step::Wait => return None,
            Step::Done(r) => return Some(r),
        }
    }
    panic!("the run did not end");
}

#[test]
fn a_job_not_done_in_its_approved_time_is_aborted() {
    let mut fake = Fake::new();
    fake.polls = vec![(Status::Running, 3, 1, 0, 0)];
    let mut j = job();
    j.max_minutes = 60;
    let r = drive(&mut Import::new(j), &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Failed);
    assert_eq!(r.problems.codes(), ["buckets.import.time"]);
    assert_eq!(fake.ran("abort"), 1);
    assert_eq!(fake.revoked, ["tok-1"]);
    // About an hour of polls, five minutes apart.
    assert!(
        (11..=13).contains(&fake.ran("poll")),
        "{}",
        fake.ran("poll")
    );
}

#[test]
fn a_job_aborted_elsewhere_fails_the_run() {
    let mut fake = Fake::new();
    fake.polls = vec![(Status::Running, 3, 1, 0, 0), (Status::Aborted, 3, 1, 0, 0)];
    let r = drive(&mut Import::new(job()), &mut fake).expect("ended");
    assert_eq!(r.problems.codes(), ["buckets.import.aborted"]);
    assert_eq!(fake.ran("abort"), 0);
    assert_eq!(fake.revoked, ["tok-1"]);
    assert!(r.comparison.is_none());
}

#[test]
fn a_poll_that_fails_is_asked_again_and_one_that_keeps_failing_ends_the_run() {
    let mut fake = Fake::new();
    copied(&mut fake);
    fake.failing.insert("poll", 4);
    let r = drive(&mut Import::new(job()), &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Done);
    assert!(
        r.notes.iter().any(|n| n.starts_with("poll failed")),
        "{:?}",
        r.notes
    );

    let mut fake = Fake::new();
    fake.failing.insert("poll", u32::MAX);
    let r = drive(&mut Import::new(job()), &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Failed);
    assert_eq!(r.problems.codes(), ["buckets.import.slurper"]);
    assert_eq!(fake.ran("poll"), (ATTEMPTS * POLL_FAILURES_MAX) as usize);
    assert_eq!(fake.ran("abort"), 1);
    assert_eq!(fake.revoked, ["tok-1"]);
}

#[test]
fn a_start_that_keeps_failing_fails_and_revokes() {
    let mut fake = Fake::new();
    fake.failing.insert("start_job", ATTEMPTS);
    let r = drive(&mut Import::new(job()), &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Failed);
    assert_eq!(fake.ran("start_job"), ATTEMPTS as usize);
    // Each try after a pause has a token of its own: the host held the last one's value
    // only until the pause.
    assert_eq!(fake.revoked, ["tok-1", "tok-2", "tok-3"]);
    assert_eq!(fake.ran("abort"), 0);
}

/// Seen live (damp-jazz, December 2026): the job's creation failed, the pause before trying
/// again lost the token's value, and the run reported credentials lost three times, never
/// the creation's error.
#[test]
fn a_start_that_keeps_failing_on_the_worker_says_why() {
    let mut fake = Fake::new();
    fake.forgets = true;
    fake.failing.insert("start_job", u32::MAX);
    let r = drive(&mut Import::new(job()), &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Failed);
    let said: Vec<_> = r.problems.iter().map(|p| p.message.clone()).collect();
    assert!(
        said.iter().any(|m| m.contains("start_job failed")),
        "{said:?}"
    );
    assert!(!said.iter().any(|m| m.contains("lost")), "{said:?}");
    assert_eq!(fake.ran("start_job"), ATTEMPTS as usize);
    assert_eq!(fake.minted.len(), ATTEMPTS as usize);
    assert_eq!(fake.revoked.len(), ATTEMPTS as usize);
    assert!(
        r.notes.iter().any(|n| n.contains("start_job failed")),
        "{:?}",
        r.notes
    );
}

#[test]
fn a_start_that_fails_once_on_the_worker_starts_with_a_new_token() {
    let mut fake = Fake::new();
    copied(&mut fake);
    fake.forgets = true;
    fake.failing.insert("start_job", 1);
    let r = drive(&mut Import::new(job()), &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Done);
    assert_eq!(fake.started_with.as_deref(), Some("tok-2"));
    assert_eq!(fake.revoked, ["tok-1", "tok-2"]);
}

#[test]
fn a_revoke_that_keeps_failing_is_left_to_the_sweep() {
    let mut fake = Fake::new();
    copied(&mut fake);
    fake.failing.insert("revoke", ATTEMPTS);
    let r = drive(&mut Import::new(job()), &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Done);
    assert_eq!(r.problems.codes(), ["buckets.import.revoke"]);
    assert!(!r.problems.has_errors());
    assert!(r.tokens.iter().all(|t| !t.revoked));
}

#[test]
fn a_lost_token_is_minted_again_and_both_are_revoked() {
    let mut fake = Fake::new();
    copied(&mut fake);
    fake.remint = 1;
    let r = drive(&mut Import::new(job()), &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Done);
    assert_eq!(fake.started_with.as_deref(), Some("tok-2"));
    assert_eq!(fake.revoked, ["tok-1", "tok-2"]);

    let mut fake = Fake::new();
    fake.remint = u32::MAX;
    let r = drive(&mut Import::new(job()), &mut fake).expect("ended");
    assert_eq!(r.problems.codes(), ["buckets.import.slurper"]);
    assert_eq!(fake.minted.len(), MINTS_MAX as usize);
    assert_eq!(fake.revoked.len(), MINTS_MAX as usize);
}

#[test]
fn a_listing_answered_out_of_order_is_compared_in_order() {
    let mut fake = Fake::new();
    fake.polls = vec![(Status::Completed, 0, 0, 0, 0)];
    let mut m = Import::new(job());
    let mut outcome = None;
    let r = loop {
        match m.step(&fake.env(), outcome.take()) {
            Step::Do(e) => {
                let mut o = fake.answer(&e);
                if let Outcome::Answer(Answer::Listed { objects, .. }) = &mut o {
                    objects.reverse();
                }
                outcome = Some(o);
            }
            Step::Done(r) => break r,
            Step::Wait => panic!("waits"),
        }
    };
    assert!(r.problems.is_empty(), "{:?}", r.problems);
    let c = r.comparison.expect("compared");
    assert_eq!((c.source_objects, c.missing), (3, 3));
    // Pages of two keys, each reversed: the first page's second key is late.
    assert_eq!(c.reordered, 1);
}

/// A listing that answers its first page again, with the continuation it was asked with,
/// would never go on: the run fails under this crate's own code, as before the comparison
/// moved to `buckets` core.
#[test]
fn a_listing_that_would_never_go_on_fails_under_the_import_code() {
    let mut fake = Fake::new();
    fake.polls = vec![(Status::Completed, 0, 0, 0, 0)];
    let mut m = Import::new(job());
    let mut outcome = None;
    let r = loop {
        match m.step(&fake.env(), outcome.take()) {
            Step::Do(e) => {
                let mut o = fake.answer(&e);
                let asked = e.iter().find_map(|x| match x {
                    Effect::Ask(Ask::List {
                        side: Side::Source,
                        token: Some(t),
                        ..
                    }) => Some(t.clone()),
                    _ => None,
                });
                if let (Some(t), Outcome::Answer(Answer::Listed { objects, next })) =
                    (asked, &mut o)
                {
                    *objects = fake
                        .source
                        .iter()
                        .take(fake.page)
                        .map(|(k, s)| Listed {
                            key: k.clone(),
                            size: *s,
                        })
                        .collect();
                    *next = Some(t);
                }
                outcome = Some(o);
            }
            Step::Done(r) => break r,
            Step::Wait => panic!("waits"),
        }
    };
    assert_eq!(r.ending, Ending::Failed);
    assert_eq!(r.problems.codes(), ["buckets.import.list"]);
}

/// Seen live (damp-jazz, December 2026): the job copied every object, then the target's
/// listing kept failing (a bucket token R2 did not take yet) and the run ended failed. Compared
/// again, it lists both buckets anew and ends done, copying nothing.
#[test]
fn a_comparison_that_failed_is_asked_again_and_copies_nothing() {
    let mut fake = Fake::new();
    copied(&mut fake);
    fake.failing.insert("list", ATTEMPTS);
    let mut m = Import::new(job());
    let r = drive(&mut m, &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Failed);
    assert!(r.comparison.as_ref().is_none_or(|c| c.source_objects == 0));
    assert!(m.may_compare_again());
    let calls = fake.calls.len();
    let revoked = fake.revoked.clone();

    // A day later: past the approved time, which a comparison does not need.
    fake.now_ms += 24 * 3_600_000;
    assert!(m.compare_again());
    assert_eq!(m.phase, Phase::Comparing);
    let r = drive(&mut m, &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Done, "{:?}", r.problems);
    assert!(!r.problems.has_errors(), "{:?}", r.problems);
    let c = r.comparison.as_ref().expect("compared");
    assert_eq!((c.source_objects, c.missing), (3, 1));
    assert!(
        r.notes
            .iter()
            .any(|n| n.starts_with("compared again after: list failed")),
        "{:?}",
        r.notes
    );
    assert!(r.ended_ms > r.started_ms);
    // Only listings: no bucket, token, job or revoke.
    assert!(
        fake.calls[calls..].iter().all(|c| c == "list"),
        "{:?}",
        &fake.calls[calls..]
    );
    assert_eq!(fake.revoked, revoked);
    // Done, it may be compared again (the bucket may have changed since).
    assert!(m.may_compare_again());
}

#[test]
fn only_a_run_whose_job_completed_is_compared_again() {
    // Its job never started.
    let mut fake = Fake::new();
    fake.failing.insert("start_job", ATTEMPTS);
    let mut m = Import::new(job());
    drive(&mut m, &mut fake).expect("ended");
    assert!(!m.compare_again());
    assert_eq!(m.phase, Phase::Failed);

    // Still copying.
    let mut fake = Fake::new();
    fake.polls = vec![(Status::Running, 3, 1, 0, 0)];
    let mut m = Import::new(job());
    for _ in 0..8 {
        if let Step::Do(e) = m.step(&fake.env(), None) {
            let o = fake.answer(&e);
            let _ = m.step(&fake.env(), Some(o));
        }
    }
    assert_eq!(m.phase, Phase::Copying);
    let before = m.clone();
    assert!(!m.compare_again());
    assert_eq!(m, before);
}

#[test]
fn too_little_time_left_to_mint_fails() {
    let mut fake = Fake::new();
    let mut m = Import::new(job());
    let Step::Do(e) = m.step(&fake.env(), None) else {
        panic!("create");
    };
    let o = fake.answer(&e);
    fake.now_ms += job().max_ms() - 59_999;
    let r = drive_from(&mut m, &mut fake, o).expect("ended");
    assert_eq!(r.problems.codes(), ["buckets.import.time"]);
    assert_eq!(fake.ran("mint"), 0);
}

#[test]
fn a_run_resumes_from_its_snapshot_and_asks_again() {
    let mut fake = Fake::new();
    copied(&mut fake);
    let env = fake.env();
    let mut run = Run::start(Import::new(job()), "run-1", &env);
    let mut outcome = None;
    // To the first poll.
    let asked = loop {
        let Step::Do(e) = run.step(&fake.env(), outcome.take()) else {
            panic!("runs");
        };
        if e.iter()
            .any(|x| matches!(x.effect, Effect::Ask(Ask::Poll { .. })))
        {
            break e;
        }
        outcome = Some(fake.answer(&e.iter().map(|k| k.effect.clone()).collect::<Vec<_>>()));
    };
    let snap = run.snapshot();
    let text = serde_json::to_string(&snap).expect("json");
    assert!(text.contains("tok-1") && !text.contains("secret"));
    let mut again = Run::<Import>::resume(snap).expect("resumes");
    let Step::Do(same) = again.step(&fake.env(), None) else {
        panic!("asks again");
    };
    assert_eq!(same, asked);
    let mut m = again.machine;
    let o = fake.answer(&same.into_iter().map(|k| k.effect).collect::<Vec<_>>());
    let r = drive_from(&mut m, &mut fake, o).expect("ended");
    assert_eq!(r.ending, Ending::Done);
    // A state that does not read is refused with this crate's code.
    let e = Import::load(json!({"job": 1})).expect_err("refused");
    assert_eq!(e.codes(), ["buckets.import.state"]);
}

#[test]
fn effects_and_answers_on_the_wire() {
    let e: Effect = serde_json::from_value(json!({"effect": "sleep", "ms": 5})).expect("sleep");
    assert_eq!(e, Effect::Common(Common::Sleep { ms: 5 }));
    let e: Effect = serde_json::from_value(json!({"effect": "poll", "job": "j"})).expect("poll");
    assert_eq!(e, Effect::Ask(Ask::Poll { job: "j".into() }));
    let o: Outcome = serde_json::from_value(json!({"reply": "done"})).expect("done");
    assert_eq!(o, done());
    let o: Outcome = serde_json::from_value(json!({"answer": "listed", "objects": [
        {"key": "a", "size": 1, "etag": "x", "last_modified": "2026-12-13T00:00:00Z"}
    ]}))
    .expect("listed, with a whole listing entry");
    assert_eq!(
        o,
        Outcome::Answer(Answer::Listed {
            objects: vec![Listed {
                key: "a".into(),
                size: 1
            }],
            next: None
        })
    );
    let o: Outcome = serde_json::from_value(json!({"answer": "busy"})).expect("busy");
    assert_eq!(o, Outcome::Answer(Answer::Busy));
}

#[test]
fn its_job_is_never_changed_by_the_run() {
    let mut fake = Fake::new();
    copied(&mut fake);
    let mut m = Import::new(job());
    let before: JobSpec = m.job.clone();
    drive(&mut m, &mut fake).expect("ended");
    assert_eq!(m.job, before);
}

const FIRST: &str = "20261213-import-home-a-photos-a-0a1b2c";
const RETRY: &str = "20261221-import-photos-a-d4e5f6";

/// A retry of [`job`]'s run, into its bucket.
fn retry() -> JobSpec {
    job().retry(RETRY, None)
}

/// Seen live: a first run copied about a million objects, 28% of them failed (the source
/// throttling). A retry into the same bucket checks it, never creates it, starts a new job
/// (which never overwrites: only what is missing is copied), and compares the whole buckets.
#[test]
fn a_retry_fills_the_earlier_run_s_bucket_without_creating_it() {
    let mut fake = Fake::new();
    fake.buckets.insert(job().bucket);
    fake.target = fake.source.clone();
    fake.polls = vec![
        (Status::Running, 3, 0, 2, 0),
        (Status::Completed, 3, 1, 2, 0),
    ];
    let mut m = Import::new(retry());
    assert_eq!(m.phase, Phase::CheckingBucket);
    let Step::Do(first) = m.step(&fake.env(), None) else {
        panic!("asks");
    };
    assert_eq!(
        first,
        vec![Effect::Ask(Ask::CheckBucket {
            bucket: "home-a-temp-photos-a-2026-12-13".into(),
            run: FIRST.into(),
        })]
    );
    let o = fake.answer(&first);
    let r = drive_from(&mut m, &mut fake, o).expect("ended");
    assert_eq!(fake.ran("create_bucket"), 0);
    assert_eq!(fake.ran("check_bucket"), 1);
    assert_eq!(
        [fake.ran("mint"), fake.ran("start_job")],
        [1, 1],
        "{:?}",
        fake.calls
    );
    assert!(fake.at("check_bucket") < fake.at("mint"));
    assert!(fake.ran("poll") >= 2 && fake.ran("list") >= 2);
    assert_eq!(r.ending, Ending::Done);
    assert_eq!(r.retry_of.as_deref(), Some(FIRST));
    assert_eq!(
        (r.run.as_str(), r.bucket.as_str()),
        (RETRY, "home-a-temp-photos-a-2026-12-13")
    );
    assert!(r.complete(), "{r:?}");
    assert_eq!(fake.revoked, ["tok-1"]);
    assert_eq!(m.job, retry());
}

#[test]
fn a_retry_whose_bucket_is_gone_fails_and_starts_nothing() {
    let mut fake = Fake::new();
    let r = drive(&mut Import::new(retry()), &mut fake).expect("ended");
    assert_eq!(r.ending, Ending::Failed);
    assert_eq!(r.problems.codes(), ["buckets.import.missing"]);
    assert_eq!(
        fake.ran("create_bucket") + fake.ran("mint") + fake.ran("start_job"),
        0
    );
    assert!(fake.buckets.is_empty(), "never created");
}

#[test]
fn a_retry_into_a_bucket_the_host_did_not_make_for_that_run_fails() {
    let mut fake = Fake::new();
    fake.buckets.insert(job().bucket);
    fake.refuse = Some("no run of this space made it".into());
    let r = drive(&mut Import::new(retry()), &mut fake).expect("ended");
    assert_eq!(r.problems.codes(), ["buckets.import.retry"]);
    assert!(
        r.problems
            .iter()
            .any(|p| p.message.contains("no run of this space made it"))
    );
    assert_eq!(fake.ran("mint") + fake.ran("start_job"), 0);
}

#[test]
fn a_retry_stopped_before_its_job_starts_is_abandoned() {
    let mut fake = Fake::new();
    fake.buckets.insert(job().bucket);
    let mut m = Import::new(retry());
    m.step(&fake.env(), None);
    m.stop();
    let r = drive_from(&mut m, &mut fake, done()).expect("ended");
    assert_eq!(r.ending, Ending::Aborted);
    assert_eq!(fake.ran("start_job"), 0);
}

/// A first run's state and report are written as before `retry_of`: a snapshot saved by an
/// earlier version resumes, and saves, unchanged.
#[test]
fn a_first_run_s_snapshot_reads_and_writes_as_before() {
    let mut fake = Fake::new();
    copied(&mut fake);
    let mut m = Import::new(job());
    assert_eq!(m.phase, Phase::CreatingBucket);
    let r = drive(&mut m, &mut fake).expect("ended");
    let state = m.save();
    let text = state.to_string();
    assert!(
        !text.contains("retry_of") && !text.contains("check_bucket"),
        "{text}"
    );
    assert!(
        !serde_json::to_string(&r)
            .expect("json")
            .contains("retry_of")
    );
    assert_eq!(Import::load(state.clone()).expect("loads").save(), state);
    // An earlier version's fresh state (no phase written) is a first run creating its bucket.
    let old = json!({"job": serde_json::to_value(job()).expect("json")});
    assert_eq!(
        Import::load(old).expect("loads").phase,
        Phase::CreatingBucket
    );
    // A retry's wire.
    let e: Effect =
        serde_json::from_value(json!({"effect": "check_bucket", "bucket": "b", "run": "r"}))
            .expect("check_bucket");
    assert_eq!(
        e,
        Effect::Ask(Ask::CheckBucket {
            bucket: "b".into(),
            run: "r".into()
        })
    );
    let o: Outcome = serde_json::from_value(json!({"answer": "missing"})).expect("missing");
    assert_eq!(o, Outcome::Answer(Answer::Missing));
    let o: Outcome =
        serde_json::from_value(json!({"answer": "refused", "reason": "x"})).expect("refused");
    assert_eq!(o, Outcome::Answer(Answer::Refused { reason: "x".into() }));
}
