//! A run's records beside its manifest: the checkpoint it resumes from, its status while it
//! runs and its report at the end, and the keys of all of them under `ingest/runs/{run}/`.
//! The wire names are stable.

use pigeon_content_archive::Flag;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::line::ManifestLine;

/// Bytes per manifest part at most, and of the report.
pub const PART_BYTES: usize = 8 * 1024 * 1024;
/// Lines per manifest part at most.
pub const PART_LINES: usize = 5_000;
/// Most rows in each of the report's line lists.
pub const LIST_CAP: usize = 200;
/// Most rows in the report's duplicate list.
pub const TOP_DUPLICATES: usize = 50;

/// Counters of a run, in the status, checkpoint and report. A counter left out reads as 0.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Counters {
    pub listed: u64,
    pub listed_bytes: u64,
    pub files: u64,
    pub members: u64,
    pub bytes_read: u64,
    pub uploaded: u64,
    pub uploaded_bytes: u64,
    pub would_upload: u64,
    pub would_upload_bytes: u64,
    pub duplicates: u64,
    pub duplicate_bytes: u64,
    pub conflicts: u64,
    pub failed: u64,
    pub skipped: u64,
    pub archives_opened: u64,
    pub archives_not_opened: u64,
    /// Objects not read: the index holds a stored sighting of the same key, ETag and size.
    #[serde(default)]
    pub unchanged: u64,
    #[serde(default)]
    pub unchanged_bytes: u64,
    /// Zips kept whole as document or package formats, not in `archives_not_opened`.
    #[serde(default)]
    pub containers_kept: u64,
    /// Archives opened completely and not written themselves (verdict `not_kept`).
    #[serde(default)]
    pub archives_not_kept: u64,
    #[serde(default)]
    pub archives_not_kept_bytes: u64,
    /// Originals linked to a transform output by their own name.
    #[serde(default)]
    pub transform_exact: u64,
    /// Originals whose only links are ambiguous.
    #[serde(default)]
    pub transform_ambiguous: u64,
    /// Originals not read because they have an exact link: also counted in `skipped`.
    #[serde(default)]
    pub transform_skipped: u64,
    #[serde(default)]
    pub transform_skipped_bytes: u64,
    /// Originals of a transformed kind with no transform output found.
    #[serde(default)]
    pub transform_none: u64,
    /// Keys at the source the index holds no sighting of (a missing scan), or a run's named
    /// keys not at the source: none read, and written to the run's missing parts
    /// ([`missing_key`]). Left out while 0 (0.1.8).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub missing: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub missing_bytes: u64,
}

impl Counters {
    /// The sum of two shards' counters.
    pub fn add(&mut self, o: &Counters) {
        macro_rules! add {
            ($($f:ident),*) => { $( self.$f = self.$f.saturating_add(o.$f); )* };
        }
        add!(
            listed,
            listed_bytes,
            files,
            members,
            bytes_read,
            uploaded,
            uploaded_bytes,
            would_upload,
            would_upload_bytes,
            duplicates,
            duplicate_bytes,
            conflicts,
            failed,
            skipped,
            archives_opened,
            archives_not_opened,
            unchanged,
            unchanged_bytes,
            containers_kept,
            archives_not_kept,
            archives_not_kept_bytes,
            transform_exact,
            transform_ambiguous,
            transform_skipped,
            transform_skipped_bytes,
            transform_none,
            missing,
            missing_bytes
        );
    }
}

/// Where a run can resume from: `checkpoint.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    /// The next manifest part's number.
    pub seq: u64,
    /// Every listing key at or below this one is finished.
    pub after_key: Option<String>,
    pub counters: Counters,
    /// The listed object whose lines the last parts stopped inside (an archive with more
    /// members than a part takes): not finished, and not in `counters`. A run resuming here
    /// records it again whole, into new parts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<String>,
}

/// The `after_key` above every real key (byte order): a runner resuming after it lists nothing.
pub const FENCE: &str = "\u{10FFFF}\u{10FFFF}\u{10FFFF}\u{10FFFF}";

/// Where a continuation starts: another run's checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resume {
    /// The run continued.
    pub run: String,
    /// Its checkpoint when the continuation was planned.
    pub checkpoint: Checkpoint,
}

/// The resume of a run picking up `run`'s chosen objects from the start: fenced, so only a
/// runner that reads the pick-up does any work.
pub fn fenced(run: &str) -> Resume {
    Resume {
        run: run.to_string(),
        checkpoint: Checkpoint {
            after_key: Some(FENCE.into()),
            ..Checkpoint::default()
        },
    }
}

/// Whether `resume` is a [`fenced`] one.
pub fn is_fenced(resume: &Resume) -> bool {
    resume.checkpoint.after_key.as_deref() == Some(FENCE)
}

/// A run's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Starting,
    Listing,
    Running,
    Done,
    Failed,
    Stopped,
}

impl RunState {
    /// Whether the run has ended.
    pub fn ended(self) -> bool {
        matches!(self, RunState::Done | RunState::Failed | RunState::Stopped)
    }
}

/// A run's live progress: these move as bytes do, so a giant file at the head of the order
/// still shows the run is alive.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub bytes_read: u64,
    pub bytes_sent: u64,
    #[serde(default)]
    pub bytes_extracted: u64,
    pub in_flight: u64,
    pub large_in_flight: u64,
    pub backlog: u64,
    /// When bytes last moved or an object was last recorded (ms since the epoch).
    pub progress_ms: i64,
}

/// The effects a host of an import times ([`Timings::effects`]), by name: listing the source,
/// looking keys up in the index, reading and hashing an object (`stage`; `stage_large` for one
/// of a part or more, 16 MiB, read in ranges, so a source's round trips and its throughput are
/// apart: plan.md T4) or a zip's member, reading a zip's directory, `HEAD` at the destination,
/// writing a blob (`put`; `put_large` for one of a part or more, plan.md V0) or a member's, a
/// manifest part and a run file. A name not here is not shared beyond the space.
pub const TIMED: [&str; 12] = [
    "list",
    "lookup",
    "stage",
    "stage_large",
    "stage_member",
    "open",
    "head",
    "put",
    "put_large",
    "put_member",
    "write",
    "record",
];

/// One effect's measure: how many times it ran, its milliseconds in all by the host's clock,
/// and its bytes (read from the source for `list` and `stage`; written for `put`, `write` and
/// `record`; none for the rest).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Timing {
    pub count: u64,
    pub ms: u64,
    pub bytes: u64,
    /// Of its runs, those that failed and were asked again after a pause (plan.md V0), and
    /// those that failed for good (its last try). Left out while 0.
    #[serde(skip_serializing_if = "is_zero")]
    pub retries: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub failed: u64,
}

/// Problem codes a run's timings count by name ([`Timings::problems`]); past them, under
/// [`OTHER_PROBLEM`].
pub const PROBLEMS_MAX: usize = 32;
/// Where a problem code past [`PROBLEMS_MAX`], or not of a code's shape, is counted.
pub const OTHER_PROBLEM: &str = "other";

/// Whether `code` reads as a problem code (`buckets.s3.answer`): 1 to 64 of a-z, 0-9, `.`,
/// `_` and `-`. Anything else (a message, a path, a URL) is never kept by name.
pub fn is_problem_code(code: &str) -> bool {
    (1..=64).contains(&code.len())
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

impl Timing {
    /// One more run of the effect, of `ms` and `bytes`.
    pub fn add(&mut self, ms: u64, bytes: u64) {
        self.count = self.count.saturating_add(1);
        self.ms = self.ms.saturating_add(ms);
        self.bytes = self.bytes.saturating_add(bytes);
    }
}

/// Where a run's time goes (`status.json`'s and `report.json`'s `timings`, plan.md T0): each
/// effect's [`Timing`], and the run's pace. Only counts and effect names, so it may be
/// shared as a run's counters are. A field left out reads as 0.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Timings {
    /// By effect name ([`TIMED`]).
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub effects: std::collections::BTreeMap<String, Timing>,
    /// Objects decided so far (each listed object once its line is recorded) and the bytes
    /// read from the source for them.
    pub objects: u64,
    pub bytes_read: u64,
    /// The bytes of the objects decided, as listed (`Counters::listed_bytes`).
    pub bytes: u64,
    /// Of those, the objects larger than one part (16 MiB, read in ranges and staged in
    /// parts), and their bytes.
    pub large_objects: u64,
    pub large_bytes: u64,
    /// Objects decided and bytes read a second, over the run's time since it started (this
    /// session's objects and bytes, as `Status::read_rate`).
    pub objects_per_s: f64,
    pub bytes_per_s: f64,
    /// Wall time (plan.md V0): the run's milliseconds since it started, with those of the runs
    /// it continues; summed over a sharded run's shards (shard time).
    #[serde(skip_serializing_if = "is_zero")]
    pub wall_ms: u64,
    /// Of the wall time, what no effect was under way for: the alarm's own work, the run's
    /// records and snapshots, and the waits between alarms (`wall_ms` less the time with any
    /// effect under way: effects that overlap, as a window's (plan.md V1), count once).
    /// In a run's kept timings (before [`Timings::at`]), the idle time of the runs it continues.
    #[serde(skip_serializing_if = "is_zero")]
    pub idle_ms: u64,
    /// The most bytes the runs of one alarm held at once, of the alarms that stepped it.
    #[serde(skip_serializing_if = "is_zero")]
    pub peak_bytes: u64,
    /// The most subrequests one alarm that stepped it had made by the end of its slice.
    #[serde(skip_serializing_if = "is_zero")]
    pub subrequests: u64,
    /// How many times each problem code was answered for an effect that failed, retried or
    /// not (plan.md V0): codes only, at most [`PROBLEMS_MAX`] by name, so it may cross as
    /// counts.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub problems: std::collections::BTreeMap<String, u64>,
    /// The milliseconds the run paused before asking a failed effect again.
    #[serde(skip_serializing_if = "is_zero")]
    pub retry_sleep_ms: u64,
    /// Tries the source answered with a throttle (`buckets.s3.slow_down`: `503 SlowDown`,
    /// `429`), each asked again after a patient wait without counting as one of the object's
    /// tries; and the milliseconds of those waits (apart from [`Timings::retry_sleep_ms`]).
    #[serde(skip_serializing_if = "is_zero")]
    pub throttled: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub throttle_ms: u64,
    /// The pause the run now keeps before each new object's first request to the source,
    /// raised by throttles and eased by successes: 0 while it is not slowed. Summed shards
    /// keep the most.
    #[serde(skip_serializing_if = "is_zero")]
    pub pace_ms: u64,
    /// The latest message answered with each problem code of [`Timings::problems`], with any
    /// URL's query left out and cut to [`MESSAGE_MAX`] characters: what the space's owner
    /// reads to tell one failure from another. A message may name an object or the source, so
    /// it stays on the space: [`Timings::shared`] leaves it out.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub messages: std::collections::BTreeMap<String, String>,
}

/// The most characters of a problem's message [`Timings::messages`] keeps.
pub const MESSAGE_MAX: usize = 300;

/// `message` as [`Timings::messages`] keeps it: each URL's query (a signed request's
/// signature and credential) left out, cut to [`MESSAGE_MAX`] characters.
pub fn kept_message(message: &str) -> String {
    let words: Vec<String> = message
        .split(' ')
        .map(|w| match (w.contains("://"), w.find('?')) {
            (true, Some(q)) => format!("{}?…", &w[..q]),
            _ => w.to_owned(),
        })
        .collect();
    let joined = words.join(" ");
    if joined.chars().count() <= MESSAGE_MAX {
        joined
    } else {
        let mut cut: String = joined.chars().take(MESSAGE_MAX).collect();
        cut.push('…');
        cut
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Timings {
    /// The timings a run file holds (`Status::timings`, `Report::timings`), when they read
    /// as these.
    pub fn of(v: Option<&Value>) -> Option<Timings> {
        v.and_then(|v| serde_json::from_value(v.clone()).ok())
    }

    /// One run of effect `name`, of `ms` and `bytes`.
    pub fn add(&mut self, name: &str, ms: u64, bytes: u64) {
        self.effects
            .entry(name.to_owned())
            .or_default()
            .add(ms, bytes);
    }

    /// Whether nothing is measured.
    pub fn is_empty(&self) -> bool {
        *self == Timings::default()
    }

    /// The milliseconds of every effect.
    pub fn total_ms(&self) -> u64 {
        self.effects
            .values()
            .fold(0u64, |a, t| a.saturating_add(t.ms))
    }

    /// These timings with only the effects [`TIMED`] names: what may cross to another
    /// platform.
    pub fn shared(&self) -> Timings {
        let mut t = self.clone();
        t.effects.retain(|k, _| TIMED.contains(&k.as_str()));
        t.messages.clear();
        t
    }

    /// The effects of `earlier` (a run this one continues) and their objects over one part
    /// added to these: the measure of the runs together. Its pace is this run's.
    pub fn carry(&mut self, earlier: &Timings) {
        for (k, t) in &earlier.effects {
            let mine = self.effects.entry(k.clone()).or_default();
            mine.count = mine.count.saturating_add(t.count);
            mine.ms = mine.ms.saturating_add(t.ms);
            mine.bytes = mine.bytes.saturating_add(t.bytes);
            mine.retries = mine.retries.saturating_add(t.retries);
            mine.failed = mine.failed.saturating_add(t.failed);
        }
        for (code, n) in &earlier.problems {
            self.problem(code, *n);
        }
        self.retry_sleep_ms = self.retry_sleep_ms.saturating_add(earlier.retry_sleep_ms);
        self.throttled = self.throttled.saturating_add(earlier.throttled);
        self.throttle_ms = self.throttle_ms.saturating_add(earlier.throttle_ms);
        for (code, m) in &earlier.messages {
            self.messages
                .entry(code.clone())
                .or_insert_with(|| m.clone());
        }
        self.large_objects = self.large_objects.saturating_add(earlier.large_objects);
        self.large_bytes = self.large_bytes.saturating_add(earlier.large_bytes);
        // A record before wall time was kept counts its effects' time as its wall time: no
        // idle time is made up for it.
        let wall = if earlier.wall_ms > 0 {
            earlier.wall_ms
        } else {
            earlier.total_ms()
        };
        self.wall_ms = self.wall_ms.saturating_add(wall);
        if earlier.wall_ms > 0 {
            self.idle_ms = self.idle_ms.saturating_add(earlier.idle_ms);
        }
        self.peak_bytes = self.peak_bytes.max(earlier.peak_bytes);
        self.subrequests = self.subrequests.max(earlier.subrequests);
    }

    /// A try of effect `name` failed with problem `codes`: asked again after `sleep_ms` when
    /// `retried`, else failed for good (plan.md V0). Codes are counted by name (one not of a
    /// code's shape, or past [`PROBLEMS_MAX`], as [`OTHER_PROBLEM`]).
    pub fn failure<'c>(
        &mut self,
        name: &str,
        codes: impl IntoIterator<Item = &'c str>,
        retried: bool,
        sleep_ms: u64,
    ) {
        let e = self.effects.entry(name.to_owned()).or_default();
        if retried {
            e.retries = e.retries.saturating_add(1);
            self.retry_sleep_ms = self.retry_sleep_ms.saturating_add(sleep_ms);
        } else {
            e.failed = e.failed.saturating_add(1);
        }
        for c in codes {
            self.problem(c, 1);
        }
    }

    /// A try answered with a throttle, asked again after `wait_ms` ([`Timings::throttled`]):
    /// not a retry of [`Timing::retries`], nor a failure. Its problem codes are counted as a
    /// failure's are.
    pub fn throttle<'c>(&mut self, codes: impl IntoIterator<Item = &'c str>, wait_ms: u64) {
        self.throttled = self.throttled.saturating_add(1);
        self.throttle_ms = self.throttle_ms.saturating_add(wait_ms);
        for c in codes {
            self.problem(c, 1);
        }
    }

    /// The latest message answered with problem `code` ([`Timings::messages`]): kept under the
    /// name [`Timings::problems`] counts it by, as [`kept_message`] keeps it.
    pub fn note(&mut self, code: &str, message: &str) {
        let known = is_problem_code(code) && self.problems.contains_key(code);
        let key = if known { code } else { OTHER_PROBLEM };
        if self.problems.contains_key(key) {
            self.messages.insert(key.to_owned(), kept_message(message));
        }
    }

    fn problem(&mut self, code: &str, n: u64) {
        let known = is_problem_code(code)
            && (self.problems.contains_key(code) || self.problems.len() < PROBLEMS_MAX);
        let key = if known { code } else { OTHER_PROBLEM };
        let c = self.problems.entry(key.to_owned()).or_default();
        *c = c.saturating_add(n);
    }

    /// The alarm that stepped the run held `peak_bytes` at most and had made `subrequests`:
    /// kept when more than any before.
    pub fn alarm(&mut self, peak_bytes: u64, subrequests: u64) {
        self.peak_bytes = self.peak_bytes.max(peak_bytes);
        self.subrequests = self.subrequests.max(subrequests);
    }

    /// These timings `elapsed_ms` into the session that keeps them, which had an effect under
    /// way for `busy_ms` of it: its wall time is that added to the runs' it continues, and its
    /// idle time what no effect was under way for, added to theirs. With no `busy_ms` (a host
    /// that measures none), the session's effects are taken to have run one at a time: its
    /// busy time is their `ms` (every effect's, less those of the runs it continues).
    pub fn at(&self, elapsed_ms: u64, busy_ms: Option<u64>) -> Timings {
        let busy = busy_ms.unwrap_or_else(|| self.session_ms());
        Timings {
            wall_ms: self.wall_ms.saturating_add(elapsed_ms),
            idle_ms: self.idle_ms.saturating_add(elapsed_ms.saturating_sub(busy)),
            ..self.clone()
        }
    }

    /// Of kept timings (before [`Timings::at`]), the `ms` of this session's effects: every
    /// effect's, less the busy time of the runs it continues (their wall less their idle
    /// time). Exact when those ran their effects one at a time, as every run before plan.md
    /// V1 did; a host that runs effects at once measures a run's busy time from its start.
    pub fn session_ms(&self) -> u64 {
        self.total_ms()
            .saturating_sub(self.wall_ms.saturating_sub(self.idle_ms))
    }

    /// `shard`'s timings added to these: the measure of a run's shards stepped together
    /// (plan.md T4). Effects, objects and bytes add up, and so do the paces, since the shards
    /// run at once; effect times overlap, so their sum may pass the wall time.
    pub fn sum(&mut self, shard: &Timings) {
        self.carry(shard);
        self.pace_ms = self.pace_ms.max(shard.pace_ms);
        self.objects = self.objects.saturating_add(shard.objects);
        self.bytes_read = self.bytes_read.saturating_add(shard.bytes_read);
        self.bytes = self.bytes.saturating_add(shard.bytes);
        self.objects_per_s += shard.objects_per_s;
        self.bytes_per_s += shard.bytes_per_s;
    }
}

/// `status.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub run: String,
    pub state: RunState,
    pub dry_run: bool,
    pub counters: Counters,
    pub started_ms: i64,
    pub updated_ms: i64,
    /// Bytes read per second over the run.
    pub read_rate: f64,
    /// Seconds left, when the listing is complete.
    pub eta_s: Option<u64>,
    pub last_error: Option<String>,
    /// Where the host's time went: its own shape, kept as it is ([`Timings`] for
    /// `buckets.hydrate`'s, read with [`Timings::of`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timings: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<Activity>,
    /// The runner's last log lines, on a failed run: no object names, no secrets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<String>,
}

impl Status {
    /// A failure before the run has started tracking progress.
    pub fn startup_failed(
        run: &str,
        dry_run: bool,
        started_ms: i64,
        updated_ms: i64,
        error: &str,
    ) -> Self {
        Self {
            run: run.into(),
            state: RunState::Failed,
            dry_run,
            counters: Counters::default(),
            started_ms,
            updated_ms,
            read_rate: 0.0,
            eta_s: None,
            last_error: Some(error.into()),
            timings: None,
            activity: None,
            log: Vec::new(),
        }
    }
}

/// `report.json`, written at the end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub run: String,
    pub state: RunState,
    pub dry_run: bool,
    pub counters: Counters,
    /// Count per flag.
    pub flags: Vec<(Flag, u64)>,
    /// At most [`LIST_CAP`] each.
    pub conflicts: Vec<ManifestLine>,
    pub failures: Vec<ManifestLine>,
    pub not_opened: Vec<ManifestLine>,
    /// The SHA-256 values seen most often, with their count and size, at most
    /// [`TOP_DUPLICATES`].
    pub top_duplicates: Vec<(String, u64, u64)>,
    pub started_ms: i64,
    pub finished_ms: i64,
    #[serde(default)]
    pub files_per_s: f64,
    #[serde(default)]
    pub bytes_per_s: f64,
    /// The run this one continues, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues: Option<String>,
    /// Objects skipped as larger than the run takes, at most [`LIST_CAP`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub too_large: Vec<ManifestLine>,
    /// The run stopped because its write budget was spent; continue it with a new grant.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub budget_spent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timings: Option<Value>,
    /// What a scan found (plan.md V0): a run whose job `scan`s lists the source and nothing
    /// else. Its prefixes are paths: the report stays on the space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan: Option<crate::scan::Scan>,
    /// Why a `failed` run ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `n` a second over `elapsed_ms`; 0 when no time passed.
pub fn rate(n: u64, elapsed_ms: i64) -> f64 {
    if elapsed_ms > 0 {
        n as f64 * 1000.0 / elapsed_ms as f64
    } else {
        0.0
    }
}

impl Report {
    /// The report of a run failed from outside it (a stall watchdog), from its last status:
    /// its counters and timings, `failed` with `error`, at `now_ms`. The lists are empty.
    pub fn failed_from(status: &Status, now_ms: i64, error: &str) -> Self {
        let elapsed = now_ms.saturating_sub(status.started_ms);
        Self {
            run: status.run.clone(),
            state: RunState::Failed,
            dry_run: status.dry_run,
            counters: status.counters.clone(),
            flags: Vec::new(),
            conflicts: Vec::new(),
            failures: Vec::new(),
            not_opened: Vec::new(),
            top_duplicates: Vec::new(),
            started_ms: status.started_ms,
            finished_ms: now_ms,
            files_per_s: rate(status.counters.listed, elapsed),
            bytes_per_s: rate(status.counters.bytes_read, elapsed),
            continues: None,
            too_large: Vec::new(),
            budget_spent: false,
            timings: status.timings.clone(),
            scan: None,
            error: Some(error.to_string()),
        }
    }

    /// The report's JSON within [`PART_BYTES`]: while it is over, the longest of its line
    /// lists is halved.
    pub fn bounded(&mut self) -> Vec<u8> {
        loop {
            let body = serde_json::to_vec(&*self).unwrap_or_default();
            if body.len() <= PART_BYTES {
                return body;
            }
            let longest = [
                &mut self.conflicts,
                &mut self.failures,
                &mut self.not_opened,
                &mut self.too_large,
            ]
            .into_iter()
            .max_by_key(|l| l.len());
            match longest {
                Some(l) if !l.is_empty() => l.truncate(l.len() / 2),
                _ => return body,
            }
        }
    }
}

/// `ingest/runs/{run}/`.
pub fn run_prefix(run: &str) -> String {
    format!("ingest/runs/{run}/")
}

/// The key of `job.json`.
pub fn job_key(run: &str) -> String {
    format!("{}job.json", run_prefix(run))
}

/// The key of manifest part `seq`.
pub fn part_key(run: &str, seq: u64) -> String {
    format!("{}manifest/{seq:08}.jsonl", run_prefix(run))
}

/// The key of `checkpoint.json`.
pub fn checkpoint_key(run: &str) -> String {
    format!("{}checkpoint.json", run_prefix(run))
}

/// The key of `status.json`.
pub fn status_key(run: &str) -> String {
    format!("{}status.json", run_prefix(run))
}

/// The key of `report.json`.
pub fn report_key(run: &str) -> String {
    format!("{}report.json", run_prefix(run))
}

/// Where a run's failures are written, every one of them (0.1.8): a part at each flush that
/// has any, `failures/{seq:08}.json`, a JSON array of [`Failure`]. A run's report lists at
/// most [`LIST_CAP`]; these list all.
pub fn failures_prefix(run: &str) -> String {
    format!("{}failures/", run_prefix(run))
}

/// The key of failures part `seq` of `run`.
pub fn failures_key(run: &str, seq: u64) -> String {
    format!("{}{seq:08}.json", failures_prefix(run))
}

/// Where a run's missing keys are written (0.1.8): a part at each flush that has any,
/// `missing/{seq:08}.json`, a JSON array of source keys: a missing scan's keys with no
/// sighting in the index, or a run's named keys not at the source.
pub fn missing_prefix(run: &str) -> String {
    format!("{}missing/", run_prefix(run))
}

/// The key of missing part `seq` of `run`.
pub fn missing_key(run: &str, seq: u64) -> String {
    format!("{}{seq:08}.json", missing_prefix(run))
}

/// One failed object, as a run's failures parts hold it: its source key (a zip's member's
/// failure is its zip's key), its size and the problem (`code: message`). Never its bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub key: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub problem: String,
}

impl Failure {
    /// The failure a failed manifest line records: its origin's key and listed size (a
    /// member's line names its zip), and its error.
    pub fn of(line: &ManifestLine) -> Failure {
        Failure {
            key: line.origin.key.clone(),
            size: line
                .origin
                .listed_size
                .max(if line.member.is_none() { line.size } else { 0 }),
            problem: line.error.clone().unwrap_or_default(),
        }
    }
}

/// The run and part number of a manifest part's key, if it is one.
pub fn manifest_part(key: &str) -> Option<(&str, u64)> {
    let rest = key.strip_prefix("ingest/runs/")?;
    let (run, part) = rest.split_once("/manifest/")?;
    let digits = part.strip_suffix(".jsonl")?;
    if digits.len() != 8 || !digits.bytes().all(|b| b.is_ascii_digit()) || !valid_run(run) {
        return None;
    }
    Some((run, digits.parse().ok()?))
}

/// Whether `run` is a run id: 1 to 96 characters of `a-z0-9-`.
pub fn valid_run(run: &str) -> bool {
    !run.is_empty()
        && run.len() <= 96
        && run
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The longest run id [`run_id`] makes (0.1.7): a run id may be 96 characters, and a run
/// continuing another (`-2` … `-99`) or split in shards (a parent of at most 88, each shard
/// `-s0` … `-s31`) needs room after it.
pub const NEW_RUN_MAX: usize = 80;

/// A run id: `{yyyymmdd}-{provider}-{name}-{bucket}-{6 hex}`, lowercased, at most
/// [`NEW_RUN_MAX`] characters of `a-z0-9-`: a longer one keeps its date, its provider and its
/// six hex digits and is cut in the middle (the end of the name and bucket). `account` is
/// such as `digitalocean:home-a`; `day` is `yyyymmdd`; `nonce` gives the hex (from
/// [`pigeon_kit::Env`]'s randomness).
pub fn run_id(day: &str, account: &str, bucket: &str, nonce: u32) -> String {
    let raw = format!(
        "{day}-{}-{bucket}-{:06x}",
        account.replace(':', "-"),
        nonce & 0xff_ffff
    );
    let mut s: String = raw
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    if s.len() > NEW_RUN_MAX {
        // Keep the nonce: long source names would otherwise collide on the same day.
        s.truncate(NEW_RUN_MAX - 7);
        let head = s.trim_end_matches('-').len();
        s.truncate(head);
        s.push_str(&format!("-{:06x}", nonce & 0xff_ffff));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn timings_add_up_read_back_and_share_only_the_named_effects() {
        let mut t = Timings::default();
        assert!(t.is_empty());
        t.add("stage", 700, 2_000);
        t.add("stage", 300, 1_000);
        t.add("head", 50, 0);
        t.add("a/private/key", 1, 1);
        assert_eq!(
            t.effects["stage"],
            Timing {
                count: 2,
                ms: 1_000,
                bytes: 3_000,
                ..Timing::default()
            }
        );
        assert_eq!(t.total_ms(), 1_051);
        let shared = t.shared();
        assert!(!shared.effects.contains_key("a/private/key"));
        assert_eq!(shared.effects.len(), 2);
        let v = json!(t);
        assert_eq!(Timings::of(Some(&v)), Some(t.clone()));
        assert_eq!(Timings::of(Some(&json!("other"))), None);
        // Left out reads as 0; an older file without timings reads as none.
        let old: Timings = serde_json::from_value(json!({"objects": 3})).unwrap();
        assert_eq!((old.objects, old.bytes_read), (3, 0));
        let mut later = Timings {
            large_objects: 1,
            large_bytes: 20_000_000,
            ..Timings::default()
        };
        later.add("stage", 10, 20_000_000);
        later.carry(&t);
        assert_eq!(later.effects["stage"].count, 3);
        assert_eq!(later.large_objects, 1);
        // Shards together: everything adds up, the paces too; a large stage is shared.
        let mut together = Timings {
            objects: 2,
            bytes_read: 10,
            objects_per_s: 1.5,
            ..Timings::default()
        };
        let mut shard = Timings {
            objects: 3,
            bytes_read: 5,
            objects_per_s: 0.5,
            ..Timings::default()
        };
        shard.add("stage_large", 9, 30_000_000);
        together.sum(&shard);
        assert_eq!((together.objects, together.bytes_read), (5, 15));
        assert!((together.objects_per_s - 2.0).abs() < 1e-9);
        assert!(together.shared().effects.contains_key("stage_large"));
    }

    #[test]
    fn wall_and_idle_time_and_an_alarm_s_peaks_add_up_and_older_records_read() {
        let mut t = Timings::default();
        t.add("stage", 600, 10);
        t.add("put_large", 200, 30_000_000);
        let now = t.at(1_000, None);
        assert_eq!((now.wall_ms, now.idle_ms), (1_000, 200));
        assert!(now.shared().effects.contains_key("put_large"));
        // Continued: the earlier run's wall time, and its effects', add up.
        let mut later = Timings::default();
        later.carry(&now);
        later.add("stage", 100, 1);
        let then = later.at(500, None);
        assert_eq!((then.wall_ms, then.idle_ms), (1_500, 600));
        // A record from before wall time: its effects are its wall time, no idle made up.
        let old: Timings = serde_json::from_value(json!({
            "effects": {"stage": {"count": 1, "ms": 900, "bytes": 1}}, "objects": 1
        }))
        .unwrap();
        assert_eq!((old.wall_ms, old.idle_ms, old.peak_bytes), (0, 0, 0));
        let mut cont = Timings::default();
        cont.carry(&old);
        assert_eq!(cont.at(0, None).idle_ms, 0);
        // An alarm's peaks are maxima, kept across a continuation and over shards.
        let mut a = Timings::default();
        a.alarm(40 << 20, 300);
        a.alarm(20 << 20, 500);
        assert_eq!((a.peak_bytes, a.subrequests), (40 << 20, 500));
        let mut parent = Timings::default();
        parent.sum(&a.at(100, None));
        parent.sum(&now);
        assert_eq!((parent.peak_bytes, parent.subrequests), (40 << 20, 500));
        assert_eq!(parent.idle_ms, 100 + 200);
        assert_eq!(parent.wall_ms, 1_100);
        // Effects that overlap (plan.md V1): 800 ms of effects under way for 500 ms of the
        // 1,000 count once, as the host measured them; and a continuation adds that idle time.
        let window = t.at(1_000, Some(500));
        assert_eq!((window.wall_ms, window.idle_ms), (1_000, 500));
        let mut on = Timings::default();
        on.carry(&window);
        assert_eq!(on.at(1_000, Some(200)).idle_ms, 500 + 800);
        // Unmeasured, effects are taken one at a time: exact over runs that ran so.
        let mut one = Timings::default();
        one.carry(&now);
        one.add("stage", 300, 1);
        assert_eq!(one.session_ms(), 300);
        assert_eq!(one.at(1_000, None).idle_ms, 200 + 700);
        // Shards' idle time adds up once.
        let mut two = Timings::default();
        two.sum(&window);
        two.sum(&window);
        assert_eq!((two.wall_ms, two.idle_ms), (2_000, 1_000));
        // Retries and failures by effect, problem codes by name only, the pauses summed.
        let mut r = Timings::default();
        r.failure("stage", ["buckets.s3.answer"], true, 2_000);
        r.failure("stage", ["buckets.s3.answer"], false, 0);
        r.failure("put", ["https://example.test/a key"], true, 10_000);
        assert_eq!(
            (r.effects["stage"].retries, r.effects["stage"].failed),
            (1, 1)
        );
        assert_eq!(r.problems["buckets.s3.answer"], 2);
        assert_eq!(r.problems[OTHER_PROBLEM], 1);
        assert_eq!(r.retry_sleep_ms, 12_000);
        let mut c = Timings::default();
        c.carry(&r);
        assert_eq!(
            (c.effects["stage"].retries, c.problems["buckets.s3.answer"]),
            (1, 2)
        );
        for i in 0..PROBLEMS_MAX + 2 {
            c.failure("list", [format!("code.{i}").as_str()], true, 0);
        }
        assert!(c.problems.len() <= PROBLEMS_MAX + 1 && c.problems[OTHER_PROBLEM] > 1);
        // Left out while 0, so a record without them reads and writes as before.
        assert!(!json!(Timings::default()).to_string().contains("idle_ms"));
        let mut plain = Timings::default();
        plain.add("stage", 1, 1);
        let text = json!(plain).to_string();
        assert!(
            !text.contains("retries") && !text.contains("problems"),
            "{text}"
        );
    }

    /// The latest message of each code is kept with a URL's query left out and cut to
    /// `MESSAGE_MAX`, carried to a run that continues it (its own kept first), and never
    /// shared (plan.md V0, 0.12.1).
    #[test]
    fn the_latest_message_of_each_code_stays_on_the_space() {
        let mut t = Timings::default();
        t.failure("stage", ["buckets.s3.answer"], true, 250);
        t.note(
            "buckets.s3.answer",
            "first: https://s3.example.test/b/k?X-Amz-Signature=abc answered 500",
        );
        t.failure("stage", ["buckets.s3.answer"], true, 250);
        t.note(
            "buckets.s3.answer",
            "the source answered 503 at https://s3.example.test/b/k?X-Amz-Credential=key",
        );
        assert_eq!(
            t.messages["buckets.s3.answer"],
            "the source answered 503 at https://s3.example.test/b/k?…"
        );
        // A code never counted keeps no message.
        t.note("host.unavailable", "unseen");
        assert!(!t.messages.contains_key("host.unavailable"));
        let long = "x".repeat(MESSAGE_MAX + 10);
        t.note("buckets.s3.answer", &long);
        assert_eq!(
            t.messages["buckets.s3.answer"].chars().count(),
            MESSAGE_MAX + 1
        );
        let shared = t.shared();
        assert!(shared.messages.is_empty());
        assert!(!serde_json::to_string(&shared).unwrap().contains("messages"));
        let mut later = Timings::default();
        later.failure("put", ["host.unavailable"], true, 250);
        later.note("host.unavailable", "the space did not answer");
        later.carry(&t);
        assert_eq!(later.messages.len(), 2);
        assert_eq!(
            later.messages["host.unavailable"],
            "the space did not answer"
        );
        // A record before 0.12.1 reads without them.
        let old: Timings = serde_json::from_str(r#"{"retry_sleep_ms": 2000}"#).unwrap();
        assert!(old.messages.is_empty());
    }

    /// Throttles are counted apart from retries and failures, their waits summed apart from
    /// the retries' pauses; carried and summed across runs and shards, the pace the most of
    /// the shards'; left out while 0 (0.1.6).
    #[test]
    fn throttles_are_counted_apart() {
        let mut t = Timings::default();
        t.throttle(["buckets.s3.slow_down"], 3_000);
        t.throttle(["buckets.s3.slow_down"], 5_000);
        t.pace_ms = 500;
        assert_eq!((t.throttled, t.throttle_ms), (2, 8_000));
        assert_eq!(t.problems["buckets.s3.slow_down"], 2);
        assert_eq!(t.retry_sleep_ms, 0);
        assert!(t.effects.is_empty());
        let mut later = Timings::default();
        later.carry(&t);
        assert_eq!(
            (later.throttled, later.throttle_ms, later.pace_ms),
            (2, 8_000, 0)
        );
        let mut sum = Timings::default();
        sum.sum(&t);
        let mut other = t.clone();
        other.pace_ms = 2_000;
        sum.sum(&other);
        assert_eq!(
            (sum.throttled, sum.throttle_ms, sum.pace_ms),
            (4, 16_000, 2_000)
        );
        let text = json!(Timings::default()).to_string();
        assert!(
            !text.contains("throttle") && !text.contains("pace_ms"),
            "{text}"
        );
        let old: Timings = serde_json::from_str(r#"{"retry_sleep_ms": 2000}"#).unwrap();
        assert_eq!((old.throttled, old.throttle_ms, old.pace_ms), (0, 0, 0));
    }
}
