//! The run as a [`Machine`]: walk the index by SHA-256, look at each media file, and make, check,
//! store and record a rendition of each that has none.
//!
//! ```text
//! list → look → for each file: begin → probe → tell → make → check → store → record
//! ```
//!
//! What the file in hand needs next follows from what is known of it ([`crate::work`]), so an
//! effect is asked again exactly as the state needs it: after a retry, a lost container, or a
//! lost isolate.
//!
//! **Never lossy.** It reads sources and adds objects. It deletes only a finished video's own
//! pieces ([`Ask::Drop`]), and a rendition is recorded only after it is checked and stored.

use std::collections::VecDeque;

use pigeon_content::{Kind, SNIFF_BYTES, sniff, valid_sha256};
use pigeon_content_renditions::Blob;
use pigeon_kit::machine::{Common, Machine, Progress, Reply, SchemaRange, Step};
use pigeon_kit::{Code, Declaration, Env, Problem, Problems};
use pigeon_media::worth;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ask::{Answer, Ask, Effect, Entry, Outcome, Seen};
use crate::codes;
use crate::job::{JobSpec, Resume, Shard};
use crate::work::{Need, Trouble, Work, held};

/// Tries of one effect the host could not do, before it counts as failed.
pub const ATTEMPTS: u32 = 3;
/// The pause before each retry.
pub const BACKOFF_MS: [u64; 2] = [2_000, 30_000];
/// Tries of a tool that does not go through: a read of the bucket may have failed under it.
pub const TOOL_TRIES: u32 = 2;
/// Containers lost with one file in hand before it counts as failed: it may be what kills them.
pub const LOST_MAX: u32 = 3;
/// Files in a row that may fail or not read before the run does: something else is wrong.
pub const BAD_ROW: u32 = 25;
/// Sources a page of the index asks for.
pub const PAGE: u32 = 1000;
/// Sources one [`Ask::Look`] asks for at most.
pub const LOOK: usize = 25;
/// Failures and files made that the report lists; past it, they are only counted.
pub const LINES_MAX: usize = 500;

/// Where the run is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Walking,
    Done,
    Stopped,
    Failed,
}

/// The run's counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Counts {
    /// Sources of the index this run went through (its shard's).
    pub listed: u64,
    /// Those that are of a kind asked for.
    pub media: u64,
    /// Those the index names and the bucket does not hold.
    pub absent: u64,
    /// Those larger than the job allows.
    pub too_large: u64,
    /// Those with a record already.
    pub held: u64,
    /// Files taken in hand, and their bytes: what the budget counts.
    pub files: u64,
    pub bytes: u64,
    /// Renditions made, checked, stored and recorded; the bytes of their sources and their own.
    pub made: u64,
    pub made_from_bytes: u64,
    pub made_bytes: u64,
    /// Tried, and recorded as saving too little.
    pub passthrough: u64,
    /// Pictures that move, and files with no picture and no sound: left as they are.
    pub kept: u64,
    /// No tool could read them.
    pub unreadable: u64,
    pub failed: u64,
    /// A dry run's: what a run would take in hand.
    pub would_take: u64,
    pub would_take_bytes: u64,
    /// Video pieces encoded, and those an earlier run had left.
    pub pieces: u64,
    pub pieces_found: u64,
    /// Containers lost.
    pub lost: u64,
}

/// A file not made, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub sha256: String,
    pub size: u64,
    pub mime: String,
    pub reason: String,
}

/// A file made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub sha256: String,
    pub size: u64,
    pub mime: String,
    pub output_size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub similarity: Option<u16>,
    /// The time it took.
    pub ms: u64,
}

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ending {
    /// The whole index walked.
    Done,
    /// By a person, the time or the budget: [`Report::resume`] continues it.
    Stopped,
    Failed,
}

/// What a run ends with. It names files by SHA-256 only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub space: String,
    pub run: String,
    pub image: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard: Option<Shard>,
    pub ending: Ending,
    pub counts: Counts,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<Failure>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub made: Vec<Line>,
    /// The last source decided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub problems: Problems,
    pub started_ms: i64,
    pub ended_ms: i64,
}

impl Report {
    /// Whether every file asked for has a record or was left as it is on purpose.
    pub fn complete(&self) -> bool {
        self.ending == Ending::Done && !self.dry_run && self.counts.failed == 0
    }

    /// Where a run that continues this one starts.
    pub fn resume(&self) -> Option<Resume> {
        (self.ending != Ending::Done).then(|| Resume {
            run: self.run.clone(),
            after: self.after.clone(),
        })
    }
}

/// The run's state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transcode {
    pub job: JobSpec,
    #[serde(default)]
    pub phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    /// The last source listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Whether the last page was read.
    #[serde(default)]
    pub listed: bool,
    /// Sources listed, not yet looked at.
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub pending: VecDeque<Entry>,
    /// Sources looked at that have no record.
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub ready: VecDeque<Blob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<Work>,
    /// Whether the container was started and not lost since.
    #[serde(default)]
    pub up: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default)]
    pub counts: Counts,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<Failure>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub made: Vec<Line>,
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub problems: Problems,
    /// Files in a row that failed or did not read.
    #[serde(default)]
    pub bad_row: u32,
    #[serde(default)]
    pub attempt: u32,
    #[serde(default)]
    pub stopping: bool,
    /// The effects under way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<Effect>,
}

type Next = Step<Effect, Report>;

/// Whether a source may be media, going by the index: it says so, or it does not know.
fn may_be_media(mime: &str) -> bool {
    let top = mime.split('/').next().unwrap_or_default();
    matches!(top, "video" | "audio" | "image" | "")
        || matches!(mime, "application/octet-stream" | "application/ogg")
}

fn said(problems: &Problems) -> String {
    let all: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
    all.join("; ")
}

impl Transcode {
    /// A run of `job`, not yet started. The host checks the job first ([`JobSpec::check`]).
    pub fn new(job: JobSpec) -> Self {
        let after = job.resume.as_ref().and_then(|r| r.after.clone());
        Transcode {
            job,
            phase: Phase::Walking,
            started_ms: None,
            ended_ms: None,
            cursor: after.clone(),
            listed: false,
            pending: VecDeque::new(),
            ready: VecDeque::new(),
            work: None,
            up: false,
            after,
            counts: Counts::default(),
            failures: Vec::new(),
            made: Vec::new(),
            problems: Problems::new(),
            bad_row: 0,
            attempt: 0,
            stopping: false,
            asked: Vec::new(),
        }
    }

    /// Stop before the next file, or the next piece of a long video.
    pub fn stop(&mut self) {
        self.stopping = self.phase == Phase::Walking;
    }

    /// The report, as it stands.
    pub fn report(&self) -> Report {
        Report {
            space: self.job.space.clone(),
            run: self.job.run.clone(),
            image: self.job.image.clone(),
            dry_run: self.job.dry_run,
            shard: self.job.shard.clone(),
            ending: match self.phase {
                Phase::Done => Ending::Done,
                Phase::Stopped => Ending::Stopped,
                Phase::Walking | Phase::Failed => Ending::Failed,
            },
            counts: self.counts.clone(),
            failures: self.failures.clone(),
            made: self.made.clone(),
            after: self.after.clone(),
            problems: self.problems.clone(),
            started_ms: self.started_ms.unwrap_or_default(),
            ended_ms: self.ended_ms.or(self.started_ms).unwrap_or_default(),
        }
    }

    /// Its progress, for the host's bars.
    pub fn progress_now(&self) -> Progress {
        let c = &self.counts;
        Progress {
            unit: "files".into(),
            done: c
                .listed
                .saturating_sub((self.pending.len() + self.ready.len()) as u64),
            total: None,
            label: if self.job.dry_run {
                format!("{} would be taken, {} have a copy", c.would_take, c.held)
            } else {
                format!(
                    "{} made, {} left as they are, {} failed",
                    c.made,
                    c.passthrough + c.kept + c.unreadable,
                    c.failed
                )
            },
        }
    }

    fn ask(&mut self, effects: Vec<Effect>) -> Next {
        self.asked = effects.clone();
        Step::Do(effects)
    }

    /// Asks for `ask`, saving the state first when it may take long.
    fn one(&mut self, ask: Ask) -> Next {
        let mut effects = Vec::new();
        if matches!(ask, Ask::Run { .. } | Ask::ListSources { .. }) {
            effects.push(Effect::Common(Common::Checkpoint));
            effects.push(Effect::Common(Common::Progress(self.progress_now())));
        }
        effects.push(Effect::Ask(ask));
        self.ask(effects)
    }

    fn end(&mut self, env: &Env, phase: Phase) -> Next {
        self.phase = phase;
        self.pending.clear();
        self.ready.clear();
        self.work = None;
        self.asked.clear();
        if phase == Phase::Done && self.counts.failed > 0 {
            self.problems.push(Problem::warning(
                codes::FAILED,
                format!(
                    "{} files were not made: see each one's reason",
                    self.counts.failed
                ),
            ));
        }
        self.ended_ms = Some(env.now_ms);
        Step::Done(self.report())
    }

    fn fail(&mut self, env: &Env, code: Code, message: String) -> Next {
        self.problems.push(Problem::error(code, message));
        self.end(env, Phase::Failed)
    }

    fn stop_for(&mut self, env: &Env, code: Code, message: &str) -> Next {
        self.problems.push(Problem::warning(
            code,
            format!("{message}: stopped, to continue"),
        ));
        self.end(env, Phase::Stopped)
    }

    /// Whether the run takes nothing more in hand, and why.
    fn halt(&mut self, env: &Env) -> Option<Next> {
        if self.stopping {
            return Some(self.end(env, Phase::Stopped));
        }
        let started = self.started_ms.unwrap_or(env.now_ms);
        (env.now_ms >= self.job.stop_at_ms(started))
            .then(|| self.stop_for(env, codes::TIME, "the approved time ran out"))
    }

    /// What the state needs next.
    fn next(&mut self, env: &Env) -> Next {
        if self.phase != Phase::Walking {
            return Step::Done(self.report());
        }
        // Each turn either asks for something or uses up a source.
        loop {
            if self.work.is_some() {
                match self.work_next(env) {
                    Some(n) => return n,
                    None => continue,
                }
            }
            if let Some(n) = self.halt(env) {
                return n;
            }
            if let Some(source) = self.ready.pop_front() {
                if self.job.dry_run {
                    self.counts.would_take += 1;
                    self.counts.would_take_bytes += source.size;
                    self.after = Some(source.sha256);
                    continue;
                }
                let c = &self.counts;
                let full = self.job.max_files.is_some_and(|m| c.files >= m)
                    || self
                        .job
                        .max_bytes
                        .is_some_and(|m| c.bytes.saturating_add(source.size) > m);
                if full {
                    return self.stop_for(
                        env,
                        codes::BUDGET,
                        "the approved files or bytes ran out",
                    );
                }
                self.counts.files += 1;
                self.counts.bytes += source.size;
                self.work = Some(Work::new(source, env.now_ms));
                continue;
            }
            if !self.pending.is_empty() {
                let sha256s = self.pending.iter().take(LOOK).map(|e| e.sha256.clone());
                let sha256s = sha256s.collect();
                return self.one(Ask::Look { sha256s });
            }
            // All that was listed is decided, passed over or not.
            self.after = self.cursor.clone().or(self.after.take());
            if self.listed {
                return self.end(env, Phase::Done);
            }
            let after = self.cursor.clone();
            return self.one(Ask::ListSources { after, limit: PAGE });
        }
    }

    /// What the file in hand needs. None once it is decided.
    fn work_next(&mut self, env: &Env) -> Option<Next> {
        let work = self.work.as_ref()?;
        let ask = match work.next(&self.job.image, &self.job.run) {
            Ok(Need::Ask(ask)) => ask,
            Ok(Need::Keep(_)) => {
                self.counts.kept += 1;
                self.decided(false);
                return None;
            }
            Ok(Need::Finished) => {
                self.finished(env);
                return None;
            }
            Err(t) => return self.trouble(env, t),
        };
        let in_container = matches!(
            ask,
            Ask::Fetch { .. } | Ask::Run { .. } | Ask::Load { .. } | Ask::Store { .. }
        );
        if in_container && !self.up {
            let image = self.job.image.clone();
            return Some(self.one(Ask::Begin { image }));
        }
        // Between two pieces of a long video the run may stop: the pieces made are kept, and a
        // run that continues it finds them.
        if matches!(ask, Ask::Run { .. })
            && work.output.is_none()
            && !work.pieces.is_empty()
            && work.pieces.iter().all(|p| p.stored)
            && let Some(n) = self.halt(env)
        {
            return Some(n);
        }
        Some(self.one(ask))
    }

    /// The file in hand is decided, well or badly.
    fn decided(&mut self, bad: bool) {
        self.bad_row = if bad { self.bad_row + 1 } else { 0 };
        if let Some(w) = self.work.take() {
            self.after = Some(w.source.sha256);
        }
    }

    fn finished(&mut self, env: &Env) {
        if let Some(w) = &self.work
            && let (Some(probe), Some(output)) = (&w.probe, &w.output)
        {
            if worth(probe, output.size) {
                self.counts.made += 1;
                self.counts.made_from_bytes += w.source.size;
                self.counts.made_bytes += output.size;
                if self.made.len() < LINES_MAX {
                    self.made.push(Line {
                        sha256: w.source.sha256.clone(),
                        size: w.source.size,
                        mime: w.source.mime.clone(),
                        output_size: output.size,
                        similarity: w.verified.as_ref().and_then(|v| v.similarity),
                        ms: u64::try_from(env.now_ms - w.started_ms).unwrap_or(0),
                    });
                }
            } else {
                self.counts.passthrough += 1;
            }
        }
        self.decided(false);
    }

    /// The file in hand cannot be made for `reason`; `own` when that is the file's own doing.
    /// None: the walk goes on.
    fn give_up(&mut self, env: &Env, reason: String, own: bool) -> Option<Next> {
        if let Some(w) = &self.work {
            if own && w.probe.is_none() {
                self.counts.unreadable += 1;
            } else {
                self.counts.failed += 1;
            }
            if self.failures.len() < LINES_MAX {
                self.failures.push(Failure {
                    sha256: w.source.sha256.clone(),
                    size: w.source.size,
                    mime: w.source.mime.clone(),
                    reason: reason.clone(),
                });
            }
        }
        self.decided(true);
        (self.bad_row >= BAD_ROW).then(|| {
            self.fail(
                env,
                codes::FAILED,
                format!("{BAD_ROW} files in a row did not go through, the last: {reason}"),
            )
        })
    }

    /// None: ask for what is next.
    fn trouble(&mut self, env: &Env, t: Trouble) -> Option<Next> {
        match t {
            Trouble::Tool(reason) => {
                if let Some(w) = self.work.as_mut() {
                    w.tries += 1;
                    if w.tries < TOOL_TRIES {
                        return None;
                    }
                }
                self.give_up(env, reason, true)
            }
            Trouble::File(reason) => self.give_up(env, reason, true),
            Trouble::Answer(why) => Some(self.fail(env, codes::ANSWER, why)),
        }
    }

    /// A page of the index.
    fn page(&mut self, env: &Env, sources: Vec<Entry>, more: bool) -> Next {
        let mut last = self.cursor.clone();
        for s in &sources {
            if !valid_sha256(&s.sha256) || last.as_deref().is_some_and(|l| s.sha256.as_str() <= l) {
                return self.fail(
                    env,
                    codes::LIST,
                    "the index's sources are not in order: the walk could miss some".into(),
                );
            }
            last = Some(s.sha256.clone());
        }
        if more && sources.is_empty() {
            return self.fail(
                env,
                codes::LIST,
                "an empty page that says more follow".into(),
            );
        }
        self.cursor = last;
        self.listed = !more;
        for s in sources {
            if !self.job.takes(&s.sha256) {
                continue;
            }
            self.counts.listed += 1;
            if s.size == 0 || !may_be_media(&s.mime) {
                continue;
            }
            if self.job.max_size.is_some_and(|m| s.size > m) {
                self.counts.too_large += 1;
                continue;
            }
            self.pending.push_back(s);
        }
        self.next(env)
    }

    /// What the bucket holds of the sources asked for.
    fn seen(&mut self, env: &Env, asked: &[String], seen: Vec<Seen>) -> Next {
        if !asked.iter().eq(seen.iter().map(|s| &s.sha256)) {
            return self.fail(
                env,
                codes::ANSWER,
                "not one look for each source asked".into(),
            );
        }
        for s in seen {
            let Some(entry) = self.pending.pop_front() else {
                break;
            };
            let Some(head) = s.head else {
                self.counts.absent += 1;
                continue;
            };
            let Ok(mut head) = hex::decode(&head) else {
                return self.fail(
                    env,
                    codes::ANSWER,
                    "a file's first bytes are not hex".into(),
                );
            };
            head.truncate(SNIFF_BYTES);
            let (mime, kind) = sniff(&head);
            // What the bytes say wins. Where they say nothing, the index may know a format that
            // has no signature, and a tool decides.
            let (mime, kind) = match (kind, entry.mime.split('/').next()) {
                (Kind::Other, Some("video")) => (entry.mime, Kind::Video),
                (Kind::Other, Some("audio")) => (entry.mime, Kind::Audio),
                (Kind::Other, Some("image")) => (entry.mime, Kind::Image),
                _ => (mime, kind),
            };
            if !self.job.kinds.contains(&kind) {
                continue;
            }
            self.counts.media += 1;
            match held(&entry.sha256, &s.records) {
                Ok(Some(_)) => self.counts.held += 1,
                Ok(None) => self.ready.push_back(Blob {
                    sha256: entry.sha256,
                    size: entry.size,
                    mime,
                }),
                // A record that does not read, or a recipe changed under its version: a person
                // looks before anything is made over it.
                Err(p) => {
                    self.problems.extend(p);
                    return self.fail(
                        env,
                        codes::FAILED,
                        format!("the records of {} do not hold together", entry.sha256),
                    );
                }
            }
        }
        self.next(env)
    }

    /// The host could not do an effect: asked again after a pause, then given up on.
    fn failed(&mut self, env: &Env, ask: Option<Ask>, problems: Problems) -> Next {
        self.attempt += 1;
        if self.attempt < ATTEMPTS {
            let i = (self.attempt as usize - 1).min(BACKOFF_MS.len() - 1);
            let ms = BACKOFF_MS[i];
            return self.ask(vec![Effect::Common(Common::Sleep { ms })]);
        }
        self.attempt = 0;
        let why = said(&problems);
        let name = ask.as_ref().map_or("effect", Ask::name);
        match ask {
            Some(Ask::Drop { .. }) => {
                // The rendition is recorded: only its pieces are left over.
                self.problems.push(Problem::warning(
                    codes::FAILED,
                    format!("a finished video's pieces were not deleted: {why}"),
                ));
                self.finished(env);
                self.next(env)
            }
            Some(Ask::Begin { .. }) => self.fail(
                env,
                codes::CONTAINER,
                format!("the container did not start: {why}"),
            ),
            Some(Ask::ListSources { .. } | Ask::Look { .. }) | None => {
                self.fail(env, codes::LIST, format!("{name} failed: {why}"))
            }
            Some(_) => match self.give_up(env, format!("{name} failed: {why}"), false) {
                Some(n) => n,
                None => self.next(env),
            },
        }
    }

    fn lost(&mut self, env: &Env) -> Next {
        self.up = false;
        self.counts.lost += 1;
        let Some(w) = self.work.as_mut() else {
            return self.next(env);
        };
        w.lose();
        if w.lost >= LOST_MAX {
            let reason = format!("the container was lost {LOST_MAX} times with it in hand");
            if let Some(n) = self.give_up(env, reason, false) {
                return n;
            }
        }
        self.next(env)
    }

    /// Takes the answer to what the file in hand asked.
    fn worked(&mut self, env: &Env, ask: &Ask, answer: Outcome) -> Next {
        let done = answer == Outcome::Reply(Reply::Done);
        let Some(w) = self.work.as_mut() else {
            return self.fail(env, codes::STATE, "no file in hand".into());
        };
        let mut result = Ok(());
        match (ask, answer) {
            (Ask::Begin { .. }, _) if done => self.up = true,
            (Ask::Fetch { .. }, _) if done => (w.fetched, w.fresh) = (true, true),
            (Ask::Tell(_), _) if done => w.told = None,
            (Ask::Load { path, .. }, _) if done => {
                w.fresh = true;
                if let Some(p) = w.pieces.iter_mut().find(|p| !p.here) {
                    p.here = true;
                } else {
                    result = Err(Trouble::Answer(format!("{path} was not wanted")));
                }
            }
            (Ask::Store { .. }, _) if done => match w.output.as_mut() {
                Some(o) => o.stored = true,
                None => {
                    if let Some(p) = w.pieces.iter_mut().find(|p| !p.stored) {
                        p.stored = true;
                    }
                }
            },
            (Ask::Drop { .. }, _) if done => w.pieces.clear(),
            (Ask::Record { .. }, _) if done => w.recorded = true,
            // Another run recorded it since it was looked at. The first record stands.
            (Ask::Record { .. }, Outcome::Answer(Answer::Exists)) => w.recorded = true,
            (Ask::ListWork { prefix }, Outcome::Answer(Answer::Work { objects })) => {
                w.found(prefix, &objects);
                self.counts.pieces_found += w.pieces.len() as u64;
            }
            (Ask::Run { commands, .. }, Outcome::Answer(Answer::Ran { results })) => {
                let before = w.pieces.len();
                result = w.ran(commands, &results);
                self.counts.pieces += w.pieces.len().saturating_sub(before) as u64;
            }
            _ => {
                result = Err(Trouble::Answer(format!(
                    "the answer to `{}` is of another kind",
                    ask.name()
                )));
            }
        }
        match result {
            Ok(()) => {
                if let (Ask::Run { .. }, Some(w)) = (ask, self.work.as_mut()) {
                    w.tries = 0;
                }
                self.next(env)
            }
            Err(t) => match self.trouble(env, t) {
                Some(n) => n,
                None => self.next(env),
            },
        }
    }

    fn answered(&mut self, env: &Env, asked: Vec<Effect>, outcome: Outcome) -> Next {
        let ask = asked.into_iter().find_map(|e| match e {
            Effect::Ask(a) => Some(a),
            Effect::Common(_) => None,
        });
        if let Outcome::Reply(Reply::Failed { problems }) = outcome {
            return self.failed(env, ask, problems);
        }
        let Some(ask) = ask else {
            // A pause ended: what it waited for is asked again.
            return self.next(env);
        };
        self.attempt = 0;
        match (&ask, outcome) {
            (_, Outcome::Answer(Answer::Lost)) => self.lost(env),
            (Ask::ListSources { .. }, Outcome::Answer(Answer::Sources { sources, more })) => {
                self.page(env, sources, more)
            }
            (Ask::Look { sha256s }, Outcome::Answer(Answer::Looked { seen })) => {
                self.seen(env, sha256s, seen)
            }
            (Ask::ListSources { .. } | Ask::Look { .. }, _) => self.fail(
                env,
                codes::ANSWER,
                format!("the answer to `{}` is of another kind", ask.name()),
            ),
            (_, outcome) => self.worked(env, &ask, outcome),
        }
    }
}

impl Machine for Transcode {
    type Effect = Effect;
    type Outcome = Outcome;
    type Receipt = Report;
    const SNAPSHOT_SCHEMA: u32 = 1;
    const RESUMES: SchemaRange = SchemaRange::only(1);

    fn declaration() -> Declaration {
        crate::declaration()
    }

    fn step(&mut self, env: &Env, outcome: Option<Outcome>) -> Next {
        self.started_ms.get_or_insert(env.now_ms);
        let Some(outcome) = outcome else {
            if !self.asked.is_empty() {
                // Resumed, or asked again: the same effects.
                return Step::Do(self.asked.clone());
            }
            return self.next(env);
        };
        let asked = std::mem::take(&mut self.asked);
        self.answered(env, asked, outcome)
    }

    fn save(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    fn load(state: Value) -> Result<Self, Problems> {
        serde_json::from_value(state).map_err(|e| {
            Problems::one(Problem::error(
                codes::STATE,
                format!("a transcode's state does not read: {e}"),
            ))
        })
    }
}
