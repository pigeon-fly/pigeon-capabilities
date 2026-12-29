//! The `Importer`: `buckets.hydrate`'s host in the Worker (plan.md B4), one Durable Object per
//! space and one more per shard of a split run (0.16.0), bound as `IMPORTER`. `runtime` binds it to workers-rs; everything here is written
//! against [`ports`] so it runs natively in tests.
//!
//! - **Where.** A run writes `blobs/`, `quarantine/` and `ingest/` (its files under
//!   `ingest/runs/<run>/`, large objects staged under [`STAGE`]) in the space's content
//!   bucket: its data bucket, `DATA`, unless the settings still name `[buckets] content`
//!   (plan.md B10). Those prefixes are apart from mail's `mail/` and the host's `_pigeon/`.
//!   Mail keeps its parts as blobs at the same address (`blobs/sha256/…`, with
//!   `x-amz-meta-sha256` and no BLAKE3), but under `mail/`, so an imported copy of a mail part
//!   is a blob of its own. A blob at the import's key with mail's metadata and the same bytes
//!   is a `duplicate`: `content::decide`'s rule 2 compares BLAKE3 only when both sides have one.
//! - **Orders.** `/start {run}` takes a run the console kept `queued`
//!   (`console::writes::import_start::Queued`), checks its job against the space's selection
//!   ([`Host::admit`]) and marks it `running`; `/stop {run}` marks it to stop after the object
//!   in hand (`Import::stop_now`); `/halt {run}` ends a stopping one now, without them
//!   ([`Host::halt`], 0.13.2). The alarm also takes every kept run that is `queued` or
//!   `stopping` ([`Host::pick_up`]): a lost order loses nothing.
//! - **Shards** (plan.md T4). A run approved with `shards = n` (its record at `run_key`) is
//!   split when it is taken ([`Host::take`]): its row is kept but never stepped (`RunRow::shards`),
//!   and `<run>-s0` … `<run>-s<n-1>` are kept at `shard_key` from `JobSpec::shards`, each
//!   admitted only as its approved parent's shard ([`Host::admit_shard`]: the parent's
//!   approval, and the job and budget its `shards()` gives for that index, never a shard field
//!   taken on trust), each its part of the approved bytes and writes and the full minutes. A
//!   stop of the parent stops every shard; its record is the shards' together (status,
//!   progress, timings, first error: [`Host::refresh`]) after each alarm that kept a shard's
//!   record, summed from the records that alarm wrote (the others read at once).
//!   One index (this object's SQLite) serves every shard, so `unchanged` and `duplicate` hold
//!   across them; two shards staging the same bytes at once may both decide `upload`: the
//!   second put finds the blob there (create-only, or a `HEAD` before a multipart one) with
//!   the same bytes and is done, so both lines say `upload` and one blob is kept (a multipart
//!   completion, which takes no condition, may write the same bytes again).
//! - **Slices.** The alarm steps its due runs together, at most [`together::AT_ONCE`], each
//!   for at most [`SLICE_MS`], the [`SLICE_EFFECTS`] batches shared between them, within one
//!   memory budget and one count of subrequests ([`together`]), then saves its snapshot (and at every
//!   `checkpoint` effect), and re-arms: at once while work remains, at a `sleep`'s end, or
//!   after [`SWEEP_MS`] to look for runs again. The run's record (`status`, `progress`,
//!   `timings`, `updated_ms`, `error`) is kept at once when its status changes (taken, ended,
//!   failed, idle) or it goes to sleep, and while it runs at its first slice and then every
//!   [`KEEP_SLICES`] slices or [`KEEP_MS`], whichever comes first (plan.md V5): two writes to
//!   the state bucket a run a slice, and a sharded run's sums, were a measured share of the
//!   time between effects. The snapshot, which a resume reads, is still saved every slice.
//!   A slice is never cut inside a batch: the batch's outcome is given to the machine first,
//!   so a resumed slice asks for its next effects, and asking again for a batch saved
//!   pending is safe because every write is idempotent (create-only, or the same bytes).
//! - **The window** (plan.md V1). Each run holds up to [`Host::window`] objects in hand
//!   ([`WINDOW`], 8; 1 is one at a time, effect for effect as before), and asks for their
//!   effects together (`Import::in_window`). The slice starts each as a future of its own
//!   ([`Host::fly`]), admitted against the memory budget and the subrequests as a batch is,
//!   and counted as one of the slice's effects; it answers the machine with those that have
//!   ended (`Answer::Each`) while the others go on, and starts what it asks next. So an
//!   object that waits for memory, or reads slowly, holds its slot and not the window. At the
//!   slice's end (its time, its effects or its subrequests) no more are started, and those
//!   under way are awaited and answered before the snapshot is saved: the ones not started
//!   are asked again in the next slice. After every step, what the run holds of objects no
//!   longer in hand is let go of (`Import::holding`, [`Host::release`]). Effect times are
//!   each effect's own, so with a window they overlap: their sum can pass the wall time.
//!   The slice measures the time any of the run's effects is under way, once however many
//!   are (`Import::busy`), and idle time is the run's wall time less that.
//! - **Resuming.** A run's snapshot is resumed by `decide_resume` within the selection's pin;
//!   one idle past `buckets.hydrate::MAX_IDLE_MS` is kept `idle` until the owner starts it
//!   again.
//! - **Effects.** `list` (`buckets.s3`'s signed `ListObjectsV2`, sent by `fetch`), `lookup`
//!   (the index in SQLite), `stage` (read with ranged `GET`s, hashed with SHA-256 and BLAKE3:
//!   an object that fits the first, of [`SINGLE_MAX`], is kept in memory, and fingerprinted
//!   with SimHash when the job asks and it is a text; a larger one is streamed into a
//!   multipart upload at [`stage_key`] in the content bucket while it is hashed, in parts of
//!   [`part_size`] its size (8 MiB up to about 84 GB: plan.md V2), each part read while the
//!   one before it goes up; in a dry run, which never puts nor opens it, only read and
//!   hashed), `open` (a zip staged in
//!   memory kept at [`zip_slot`] with its directory, `content.archive::zip`), a member's
//!   `stage` (inflated from that zip and hashed), `directory` and `stage_member` (a zip of
//!   any size read by ranges, plan.md X: from its blob, its stage or the source; its
//!   directory a page at a time, a member inflated as a stream, held whole under a part or
//!   uploaded into a stage in parts as it comes, in one turn), `head` (the content bucket's size and `sha256` and
//!   `blake3` metadata), `put` (create-only, `x-amz-meta-sha256` and
//!   `x-amz-meta-blake3` set, the bytes checked against the SHA-256; from the stage in
//!   parts, each read while the one before it goes up, hashed again on the way, completed
//!   only when they hash to it; verified by a `HEAD` after; the stage deleted), `write` (a manifest part, create-only; its lines that hold bytes update the
//!   index), `record` (a run file, replaced), `checkpoint`, `sleep` and `progress`. Retries
//!   are the machine's: a failure is answered `failed` with its problems.
//! - **Timings** (plan.md T0). Each of the import's own effects is measured by the host's
//!   clock ([`ports::Clock`]) and given to the run (`Import::timed`, by `Ask::name`) with its
//!   bytes: the answer read for `list`, the object read for `stage` (a member's inflated
//!   bytes for `stage_member`), the bytes written for `put`, `write` and `record`, none for
//!   the rest. Time spent inside an effect (a `put` reading its object again from the source
//!   after the isolate lost it) is that effect's. The run keeps them in its snapshot, so they
//!   add up across slices, and in `status.json` and its report; the run's record keeps them
//!   beside `progress` when it is kept ([`Host::keep`]), so a running run's figures are at
//!   most [`KEEP_SLICES`] slices or [`KEEP_MS`] old (about a minute at a slice of
//!   [`SLICE_MS`]), and an ended run's are its last. A run continuing another
//!   (`job.resume`) starts from that run's timings, read from its record, so a restart from a
//!   checkpoint adds up too.
//!   An object of a part or more is timed `stage_large` and `put_large`, apart from the small ones' round trips.
//!   At the end of each slice the run keeps the most bytes the alarm's runs held at once and
//!   the subrequests the alarm had made (`Import::alarm`, maxima), and its figures carry its
//!   wall and idle time (plan.md V0: what of its time since it started no effect
//!   was under way for, the slice measuring once effects that overlap: plan.md V1).
//! - **Scans** (plan.md V0). A job with `scan` is admitted as any start; the machine only asks
//!   `list` (and `record`), and the run's record keeps what it has found beside `progress`
//!   (`Queued::scan`, with its top-level prefixes: the shared read takes its counts alone).
//! - **Found live on 0.13.2** (release 0.13.3, plan.md V9 to V12). A manifest part written
//!   before an isolate was lost, and so before the snapshot, is found again with the same keys
//!   and kept ([`Host::write`]). A run stepped alone (`deferred`) gives the next alarm to the
//!   others (`RunRow::alone_ms`). One object's stage or put of parts is handed over within
//!   [`STAGE_MAX_MS`] of a turn (0.16.0: no longer failed `too_slow`), and a failed range is read again in place
//!   ([`RANGE_RETRIES`]). An alarm that began and never ended is noted on the runs the next
//!   one steps (`buckets.hydrate::codes::ALARM_LOST`).
//! - **Across alarms** (plan.md V6, 0.16.0). A large object's stage and its put of parts are
//!   resumable: the multipart upload id, the offset reached and the SHA-256 and BLAKE3
//!   midstates of the bytes before it are kept in SQLite (`Db::put_partial`, a `Partial`),
//!   each part's ETag beside them (`Db::put_part`). Each part is hashed as it is read, so the
//!   midstate is always that of the bytes before the next part (`content::Sha256Hash` over
//!   SHA-256's compression function, `content::Blake3`'s chaining stack). A turn hands over
//!   after [`PARTS_PER_TURN`] parts, the slice's time or [`STAGE_MAX_MS`] (`LATER`): the
//!   effect is asked again in a later slice and goes on from the last part kept, also after
//!   a lost isolate. So one object may take many alarms and has no size ceiling.
//! - **A Durable Object per shard** (plan.md V3, 0.16.0). A run split with objects
//!   (`RunRow::apart`) orders each shard to the object named `<space>/<shard run>`, which
//!   steps it alone and asks the space's object for the index (`/lookup`, `/index`,
//!   [`answer_space`]). The space's object keeps the parent's row, refreshes its record from
//!   the shard records, forwards `/stop` and `/halt`, and while the parent is not over orders
//!   each shard again every [`APART_WATCH_MS`] (`/start` queued, `/stop` stopping, `/wake`
//!   running), so the executor's watch on the space's object reaches every shard. A run split
//!   before 0.16.0 (not `apart`) keeps stepping its shards in the space's object.
//! - **An imported bucket** (plan.md S2, S5, 0.16.0). A job reading `imported` reads one of
//!   the space's `[buckets] imported`, bound as `IMPORTED_<n>` ([`ports::Imported`]): listed
//!   and read in ranges through the binding, hashed once, and its body piped into the content
//!   bucket's create-only put with `sha256` set, never staged; above [`PIPE_WHOLE_MAX`] in a
//!   multipart upload of piped parts of [`PIPE_PART`] or more. Such a run is tuned for R2
//!   ([`R2_TUNED`]: a window of [`R2_WINDOW`], slices of [`R2_SLICE_MS`], two large objects at
//!   once).
//!
//! - **Throttles** (0.21.10). A source answer that asks for fewer requests (`503 SlowDown`,
//!   B2's "Your account has made too many requests", any `503` or `429`) is a
//!   `buckets.s3.slow_down` problem carrying its `Retry-After` ([`s3`]), never read again in
//!   place: the run waits it out (`buckets.hydrate`: jittered backoff from 2 s to 2 min, its
//!   shard slowed), and every wait it asks is a `sleep`, which ends the run's slice and sets
//!   its wake time ([`RunRow::wake_ms`]): the alarm is set for it, no isolate waits.
//!
//! Limits that shape it (Cloudflare's, as of this writing; check them on a live Worker):
//! a Worker isolate has 128 MB of memory, so an object of up to 16 MiB is held whole, or, for
//! a larger one being staged or put, two of its parts (one going up while the next is read:
//! plan.md T3), 16 MiB for parts of 8 MiB ([`part_size`]: R2 takes at most 10,000 parts of at
//! least 5 MiB but the last, so larger only above about 84 GB), each counted against the
//! alarm's memory budget, whatever the window; a Durable Object alarm has 15 minutes of wall
//! time
//! and by default 30 s of CPU (`limits.cpu_ms` raises it to 5 minutes), which a slice of
//! [`SLICE_MS`] stays well under, and a `stage` or `put` of parts hands over between parts
//! (SHA-256 in WebAssembly is roughly 100 to 300 MB/s, so an object of more than a few GB
//! could pass the CPU limit in one effect before 0.16.0); a SQLite value is at
//! most 2 MB, so a snapshot is kept in chunks; a statement binds at most 100 parameters, so
//! the index is read in batches of [`LOOKUP_BATCH`].

pub mod ports;
pub mod s3;
#[cfg(test)]
mod tests;
pub mod together;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use futures_util::future::{FutureExt, join};
use futures_util::stream::{FuturesUnordered, StreamExt};
use pigeon_buckets::Keys;
use pigeon_buckets_hydrate::{
    Answer, Answered, Ask, DirAt, Effect, Import, JobSpec, MAX_IDLE_MS, Outcome, R2Source,
    RangedRef, SourceSpec, Spot, ZipRef,
};
use pigeon_content::{
    Blake3, Blake3State, Kind, Known, Metrics, Sha256Hash, Sha256State, Verdict, simhash, sniff,
    valid_sha256,
};
use pigeon_content_archive::Directory;
use pigeon_content_archive::zip::{self as zips, Inflate, Summing, Tail};
use pigeon_content_manifest::{ManifestLine, Report, RunState, Scan, Timings};
use pigeon_kit::machine::{Common, Offered, Progress, Reply, Resume, decide_resume};
use pigeon_kit::problem::Code;
use pigeon_kit::{Problem, Problems, Requirement, Run, Snapshot, Step};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::console::imports::Status;
use crate::console::writes::import_start::Queued;
use crate::console::writes::tree_write::TreeTask;
use crate::console::writes::{
    RUNS, RunBudget, SHARDS, TREES_KEPT, run_key, shard_key, tree_task_key,
};
use crate::store::{Store, get_json, put_json, update};
use ports::{Clock, Content, Db, Fetch, Imported, NoImported, NoObjects, Objects, RunRow};
use s3::S3;
use together::{Counted, Together};

pub use pigeon_buckets_hydrate::SINGLE_MAX;

/// The smallest part a large object (one of [`SINGLE_MAX`] or more) is staged and put in
/// (plan.md V2): 8 MiB, over R2's 5 MiB minimum for every part but the last.
pub const PART_MIN: u64 = 8 << 20;
/// The most parts of a multipart upload (R2's, as S3's).
pub const PARTS_MAX: u64 = 10_000;
/// What a part size is rounded up to.
const PART_UNIT: u64 = 1 << 20;

/// The part size a large object of `size` bytes is staged and put in (plan.md V2):
/// `max(PART_MIN, ceil(size / PARTS_MAX))`, rounded up to a whole MiB. So 8 MiB up to
/// 10,000 × 8 MiB (about 84 GB), and larger only where the 10,000-part limit needs it.
/// Derived from the object's size alone, so a stage, its put and either again after an
/// isolate restart cut the same parts without keeping the size anywhere. A run holds two
/// parts of a large object at once (one read while one goes up), so admits `2 ×` this.
pub fn part_size(size: u64) -> u64 {
    size.div_ceil(PARTS_MAX)
        .max(PART_MIN)
        .div_ceil(PART_UNIT)
        .saturating_mul(PART_UNIT)
}

/// The longest an alarm steps runs, in wall time: well under the alarm's 15 minutes and,
/// with I/O waiting most of it, under its default 30 s of CPU.
pub const SLICE_MS: i64 = 20_000;
/// The same for a run reading an imported bucket (plan.md S2): R2 answers in milliseconds and
/// hashing is the work, under the 5 minutes of CPU the Worker asks (`limits.cpu_ms`).
pub const R2_SLICE_MS: i64 = 60_000;
/// How many objects a run reading an imported bucket holds undecided at once (plan.md S2).
pub const R2_WINDOW: u32 = 32;
/// The most parts one turn of a large object's stage or put does before it gives the slice
/// back (plan.md V6): the object then goes on in the next turn, in this alarm or the next.
/// About a hundred subrequests at two a part, so a turn fits beside the others' in an alarm.
pub const PARTS_PER_TURN: u64 = 48;
/// The part an imported bucket's large object is piped in when it is written in parts
/// (plan.md S2): 64 MiB, its bytes never in WebAssembly.
pub const PIPE_PART: u64 = 64 << 20;
/// The largest object of an imported bucket written in one piped put: R2's limit for one
/// upload (5 GiB less 5 MiB). Larger ones are piped in parts of [`PIPE_PART`].
pub const PIPE_WHOLE_MAX: u64 = (5 << 30) - (5 << 20);
/// A running run's record is kept with its figures every this many slices
/// ([`Host::keep_slices`]), or after [`KEEP_MS`], whichever comes first; at once when its status
/// changes (plan.md V5).
pub const KEEP_SLICES: u32 = 3;
/// The longest a running run's record goes without its figures being kept.
pub const KEEP_MS: i64 = 60_000;
/// The most effect batches one alarm runs, whatever the time; each effect of a window counts
/// as one.
pub const SLICE_EFFECTS: usize = 2_000;
/// How many objects a run holds undecided at once, each in its own phase (plan.md V1): small
/// objects are round trips to the source and R2, so eight at once take about an eighth of the
/// time; a large object waiting for memory holds one of the eight.
pub const WINDOW: u32 = 8;
/// The longest one turn of an object's stage or put of parts goes on (0.13.3): 12 minutes,
/// under an alarm's 15, checked before each part. Since 0.16.0 (plan.md V6) the object then
/// gives its turn back and goes on in the next, as at a slice's end; before, it failed
/// `buckets.hydrate::codes::TOO_SLOW` (seen live on 0.13.2, a source at 1 to 5 MB/s).
pub const STAGE_MAX_MS: i64 = 12 * 60 * 1000;
/// How often the space's object looks at a run whose shards step apart (plan.md V3): their
/// records summed, an order each lost asked again, and each shard's object woken.
pub const APART_WATCH_MS: i64 = 60_000;
/// How many times a ranged read of a large object after its first is tried again in place
/// (0.13.3), paused as the machine pauses a failed effect (`buckets.hydrate::BACKOFF_MS`), so a
/// lost connection does not start the object again. A throttle (`buckets.s3.slow_down`, a
/// `503 SlowDown`) is not tried again in place since 0.21.10: it goes back to the run, which
/// waits it out with an alarm rather than in the isolate, the stage's progress kept.
pub const RANGE_RETRIES: usize = 3;
/// The compressed bytes of a zip's member read at a time when it is read by ranges (plan.md
/// X): inflated as they come, so a member of any size holds one read and one part.
pub const MEMBER_READ: u64 = 8 << 20;
/// The directory entries a page of a zip read by ranges holds at most (plan.md X): what the
/// machine keeps of a page in its snapshot.
pub const PAGE_ENTRIES: usize = 500;
/// How long the alarm waits, with no run to step, before it looks for kept runs again.
pub const SWEEP_MS: i64 = 60 * 60 * 1000;
/// Where large objects are staged in the content bucket, by run.
pub const STAGE: &str = "ingest/stage/";
/// The longest piece of a snapshot in one SQLite value (2 MB at most).
pub const SNAPSHOT_CHUNK: usize = 1_000_000;
/// Source keys looked up in one statement (100 bound parameters at most).
pub const LOOKUP_BATCH: usize = 90;
/// The object metadata key holding a blob's SHA-256 (`x-amz-meta-sha256`, as
/// `content::Head` reads it).
pub const SHA256_META: &str = "sha256";
/// The object metadata key holding a blob's BLAKE3, when the host computed one.
pub const BLAKE3_META: &str = "blake3";

/// What the `Importer` refuses or fails with.
pub const IMPORT: Code = Code::new("runtime.import");
/// The alarm every alarm of an `Importer` object sets before its work (0.21.11), replaced by
/// its next wake when it ends ([`watched`]): an alarm whose isolate is lost mid-slice (out of
/// memory or CPU, or evicted) leaves this one set, so the object wakes again whatever
/// becomes of Cloudflare's retries.
pub const WATCHDOG_MS: i64 = 5 * 60 * 1000;
/// How long an alarm counts as under way in this isolate ([`AlarmGuard`]): a Durable Object
/// alarm has 15 minutes of wall time. One begun longer ago is taken as gone.
pub const ALARM_GUARD_MS: i64 = 15 * 60 * 1000;
/// A running shard stepping apart whose record has not been kept for this long is poked by
/// the space's object (0.21.11, [`Host::poked`]): its alarm set for now, and its record kept
/// again from its row when the row has ended.
pub const STALE_MS: i64 = 15 * 60 * 1000;
/// After an alarm found lost, how long the object's runs are stepped narrow (0.21.11): one
/// object in hand at a time, one large object at a time and half the memory budget, so a
/// slice that lost its isolate for memory does not lose it again and again.
pub const NARROW_MS: i64 = 30 * 60 * 1000;
/// Where the time the runs are stepped narrow until is kept (beside [`ALARM_STAGE`]).
pub const NARROW_SLOT: &str = "_narrow";

/// One alarm at a time in an isolate (0.21.11): when an alarm began, while it is under way.
/// Cloudflare runs one alarm of an object at a time; this holds that within the isolate too,
/// whatever sets the alarm while one runs (the watchdog, a wake, an order).
#[derive(Default)]
pub struct AlarmGuard(Cell<Option<i64>>);

/// Held while an alarm's work is under way: let go when it ends or is dropped.
struct Holding<'g>(&'g AlarmGuard);

impl Drop for Holding<'_> {
    fn drop(&mut self) {
        self.0.0.set(None);
    }
}

impl AlarmGuard {
    /// Holds it from `now_ms`, unless an alarm begun less than [`ALARM_GUARD_MS`] ago holds it.
    fn hold(&self, now_ms: i64) -> Option<Holding<'_>> {
        if self
            .0
            .get()
            .is_some_and(|began| now_ms.saturating_sub(began) < ALARM_GUARD_MS)
        {
            return None;
        }
        self.0.set(Some(now_ms));
        Some(Holding(self))
    }
}

/// What an `Importer` object's alarm does around `work` (0.21.11): its watchdog set first
/// ([`WATCHDOG_MS`] from `now_ms`), then the work, then the alarm set for the wake `work`
/// answers (none: deleted). An alarm while another is under way in the isolate
/// ([`AlarmGuard`]) does nothing and leaves the alarm to the one under way: `None`.
/// So an alarm whose isolate is lost, or whose future is dropped, between the two leaves
/// the watchdog: the object is woken again, never left with no alarm.
pub async fn watched<A: ports::Alarms>(
    alarms: &A,
    guard: &AlarmGuard,
    now_ms: i64,
    work: impl std::future::Future<Output = Option<i64>>,
) -> Result<Option<i64>, String> {
    let Some(_held) = guard.hold(now_ms) else {
        crate::log("import: an alarm came while one was under way; left to it");
        return Ok(None);
    };
    alarms.set(now_ms.saturating_add(WATCHDOG_MS)).await?;
    let next = work.await;
    match next {
        Some(at) => alarms.set(at).await?,
        None => alarms.delete().await?,
    }
    Ok(next)
}

/// A large object's stage or put that gave its turn back, to go on in the next (plan.md V6):
/// not a failure, never told the machine, which asks the same effect again.
pub const LATER: Code = Code::new("runtime.import.later");

fn later() -> Problems {
    Problems::one(Problem::note(LATER, "goes on in the next turn"))
}

fn is_later(p: &Problems) -> bool {
    p.0.iter().any(|x| x.code == LATER)
}

fn problem(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(IMPORT, message))
}

/// Notes on a run's timings that the host's last alarm, begun at `began_ms`, never ended
/// (0.13.3): counted under `buckets.hydrate::codes::ALARM_LOST`, with when, as a failure's
/// problem is (`Timings::note`).
fn note_alarm_lost(t: &mut Timings, began_ms: i64) {
    let code = pigeon_buckets_hydrate::codes::ALARM_LOST;
    let code = code.as_str();
    if t.problems.contains_key(code) || t.problems.len() < pigeon_content_manifest::PROBLEMS_MAX {
        let n = t.problems.entry(code.to_owned()).or_default();
        *n = n.saturating_add(1);
    }
    let s = began_ms.rem_euclid(86_400_000) / 1000;
    t.note(
        code,
        &format!(
            "an alarm begun at {:02}:{:02}:{:02} UTC never ended",
            s / 3600,
            s / 60 % 60,
            s % 60
        ),
    );
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// SHA-256 and BLAKE3 at once, over the bytes as they are read; both can be saved between
/// alarms (plan.md V6).
#[derive(Clone, Default)]
struct Hashes {
    sha256: Sha256Hash,
    blake3: Blake3,
}

impl Hashes {
    fn update(&mut self, bytes: &[u8]) {
        self.sha256.update(bytes);
        self.blake3.update(bytes);
    }

    /// Both as [`Hashes::states`] kept them.
    fn restore(sha256: &Sha256State, blake3: &Blake3State) -> Result<Hashes, Problems> {
        Ok(Hashes {
            sha256: Sha256Hash::restore(sha256)?,
            blake3: Blake3::restore(blake3)?,
        })
    }

    fn states(&self) -> (Sha256State, Blake3State) {
        (self.sha256.state(), self.blake3.state())
    }

    /// The metrics of `size` bytes so hashed, of `mime` and `kind`.
    fn metrics(self, size: u64, mime: String, kind: Kind) -> Metrics {
        Metrics {
            size,
            sha256: self.sha256.hex(),
            blake3: Some(self.blake3.hex()),
            simhash: None,
            mime,
            kind,
        }
    }
}

/// The SimHash of a text held whole, as `content::simhash` takes it: invalid UTF-8 replaced.
fn fingerprint(kind: Kind, bytes: &[u8]) -> Option<String> {
    (kind == Kind::Text)
        .then(|| simhash(&String::from_utf8_lossy(bytes)))
        .flatten()
}

/// Where run `run` stages the source object `key` when it is larger than [`SINGLE_MAX`]: by
/// the key's digest, so a key's bytes never name an object.
pub fn stage_key(run: &str, key: &str) -> String {
    let d = sha256_hex(key.as_bytes());
    format!("{STAGE}{run}/{}", &d[..32])
}

/// The space's selection of `buckets.hydrate`: its pin and its options (the source it reads;
/// the secrets' names are not here, only their values, as [`Host::keys`]).
#[derive(Clone, Debug, Default)]
pub struct Selected {
    pub pin: Option<Requirement>,
    pub options: Map<String, Value>,
}

/// A B2 copy a restore reads back (0.23.5): the dehydrate selection's, with its read key's
/// values, held in memory, never written.
pub struct Restore {
    pub from: pigeon_runtime_transport::dehydrates::RestoreSource,
    pub keys: Option<Keys>,
    /// The secrets the selection names that are not set, for a failure's message.
    pub missing: String,
}

/// The object a run holds between `stage` and `put`. Kept in the isolate only: one lost with
/// it is read from the source again when it is put.
#[derive(Clone, Debug)]
pub enum Staged {
    /// Up to [`SINGLE_MAX`], in memory.
    Memory {
        from: String,
        bytes: Vec<u8>,
        metrics: Metrics,
    },
    /// Larger, at [`stage_key`] in the content bucket.
    Parts {
        from: String,
        key: String,
        metrics: Metrics,
    },
    /// Larger, in a dry run: read in ranges and hashed, held nowhere. A dry run never puts
    /// it nor opens it (a zip over [`SINGLE_MAX`] is read by ranges from the source, plan.md
    /// X), so its bytes are not kept; a `put` or `open` of it is refused.
    Read { from: String, metrics: Metrics },
    /// Larger, from an imported bucket (plan.md S2): read in ranges and hashed, held nowhere,
    /// since its put pipes the source itself; `etag` is the object read, which the put holds
    /// the source to.
    Bound {
        from: String,
        etag: String,
        metrics: Metrics,
    },
    /// A zip being walked ([`Ask::Open`]), in memory with its directory, at [`zip_slot`]
    /// while its members are staged one at a time beside it.
    Zip {
        from: String,
        bytes: Vec<u8>,
        metrics: Metrics,
        dir: Directory,
    },
}

impl Staged {
    fn from(&self) -> &str {
        match self {
            Staged::Memory { from, .. }
            | Staged::Parts { from, .. }
            | Staged::Read { from, .. }
            | Staged::Bound { from, .. }
            | Staged::Zip { from, .. } => from,
        }
    }

    fn metrics(&self) -> &Metrics {
        match self {
            Staged::Memory { metrics, .. }
            | Staged::Parts { metrics, .. }
            | Staged::Read { metrics, .. }
            | Staged::Bound { metrics, .. }
            | Staged::Zip { metrics, .. } => metrics,
        }
    }
}

/// What a large object's stage or put has done so far (plan.md V6), kept in the object's
/// SQLite after each part (`Db::put_partial`; the parts uploaded by `Db::put_part`), so one
/// object takes as many turns and alarms as it needs, and a lost isolate loses at most the
/// part under way. A stage's hashes are kept as their midstates (`content::Sha256State`,
/// `Blake3State`), over exactly the bytes uploaded or read so far.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
enum Partial {
    /// Being read in parts of `part` and hashed: into a stage (its key and multipart upload),
    /// or, in a dry run or from an imported bucket, held nowhere.
    Stage {
        part: u64,
        /// The bytes read, hashed (and staged) so far: a whole number of parts.
        offset: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stage: Option<(String, String)>,
        sha256: Sha256State,
        blake3: Blake3State,
        mime: String,
        kind: Kind,
        /// An imported bucket's object: the ETag it is read at.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        etag: Option<String>,
        /// The time its earlier turns took.
        #[serde(default)]
        ms: u64,
    },
    /// Read and hashed: what its put takes, staged at `stage`, or from an imported bucket at
    /// `etag`, or neither in a dry run.
    Staged {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stage: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        etag: Option<String>,
        metrics: Metrics,
        /// The time its stage's turns took before its last.
        #[serde(default)]
        ms: u64,
    },
    /// Being put to `key` in parts of `part` through multipart upload `upload`: from the stage,
    /// its bytes hashed again on the way (`sha256`), or piped from an imported bucket.
    Put {
        key: String,
        upload: String,
        part: u64,
        offset: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<Sha256State>,
        #[serde(default)]
        ms: u64,
    },
}

/// The slot of an object's put among its partials (its stage's is the key).
fn put_slot(name: &str) -> String {
    format!("{name}\0put")
}

/// What a source is read through: S3, or an imported bucket's binding.
enum Src<'j> {
    S3(&'j pigeon_buckets_s3::Source),
    R2(&'j R2Source),
}

/// How the slice treats a run, by its source: an S3 source's limits, or an imported bucket's
/// (plan.md S2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tuned {
    /// Objects undecided at once: [`WINDOW`], [`R2_WINDOW`].
    pub window: u32,
    /// Its slice: [`SLICE_MS`], [`R2_SLICE_MS`].
    pub slice_ms: i64,
    /// Large objects staged or put at once: [`together::LARGE_AT_ONCE`],
    /// [`together::R2_LARGE_AT_ONCE`].
    pub large_at_once: u32,
}

/// An imported bucket's limits (plan.md S2).
pub const R2_TUNED: Tuned = Tuned {
    window: R2_WINDOW,
    slice_ms: R2_SLICE_MS,
    large_at_once: together::R2_LARGE_AT_ONCE,
};

/// Where run `run` holds what it staged of `name` (an object's key, or a member's
/// [`member_from`]): apart by run (a run id has no `/`), so the objects of a window
/// (plan.md V1) and of runs stepped together are held side by side.
pub fn held_key(run: &str, name: &str) -> String {
    format!("{run}/{name}")
}

/// Where a run holds the zip from `key` it walks, beside the member in hand (a NUL no key
/// holds keeps it apart).
pub fn zip_slot(run: &str, key: &str) -> String {
    format!("{run}/{key}\0zip")
}

/// The source key that a scratch entry of `run` holds something of; none for another run's.
fn held_object<'k>(run: &str, entry: &'k str) -> Option<&'k str> {
    let rest = entry.strip_prefix(run)?.strip_prefix('/')?;
    Some(rest.split('\0').next().unwrap_or(rest))
}

/// How a staged member is named among staged objects: its zip's key and its index, apart by
/// a NUL no key holds.
fn member_from(key: &str, index: u64) -> String {
    format!("{key}\0{index}")
}

/// How a member of a zip read by ranges is named among staged objects (plan.md X): its top
/// zip's key and its chain, apart by a NUL; a top zip's member is named as one held whole is.
fn ranged_from(key: &str, chain: &[u64]) -> String {
    let place: Vec<String> = chain.iter().map(u64::to_string).collect();
    format!("{key}\0{}", place.join("."))
}

/// What a `put` writes: an object staged from its key, or a member of the zip at a key.
#[derive(Clone, Copy, Debug)]
enum Held<'a> {
    Object(&'a str),
    Member(&'a str, u64),
    /// A member of a zip read by ranges (plan.md X), nested or not.
    Ranged(&'a RangedRef),
}

impl Held<'_> {
    /// The source key it was read from.
    fn key(&self) -> &str {
        match self {
            Held::Object(k) | Held::Member(k, _) => k,
            Held::Ranged(r) => &r.zip.from,
        }
    }

    /// Its name among staged objects ([`Staged::from`]).
    fn name(&self) -> String {
        match self {
            Held::Object(k) => (*k).to_owned(),
            Held::Member(k, i) => member_from(k, *i),
            Held::Ranged(r) => ranged_from(&r.zip.from, &r.chain),
        }
    }
}

/// What the object keeps in its isolate: each object a run holds ([`held_key`]), and each zip
/// it walks ([`zip_slot`]).
pub type Scratch = RefCell<BTreeMap<String, Staged>>;

/// Each step a host executed, and the outcome given to it (for tests).
pub type Trace = RefCell<Vec<(Value, Option<Value>)>>;

/// A fault asked for before an import effect runs (for tests): its failure is the effect's.
pub type Fault<'a> = dyn Fn(&Ask) -> Option<Problems> + 'a;

/// One effect of a window that ended (plan.md V1): its answer and bytes, or none when it was
/// not let hold its memory before the slice's end, and its milliseconds.
struct Flown {
    ask: Ask,
    done: Option<Result<(Option<Answer>, u64), Problems>>,
    ms: u64,
}

/// The time a run had any of its effects under way in a slice (plan.md V1): effects that
/// overlap, as a window's, count once, so the run's idle time is its wall time less this.
#[derive(Default)]
struct Busy {
    under_way: Cell<u32>,
    since: Cell<i64>,
    ms: Cell<u64>,
}

impl Busy {
    /// An effect starts at `now`.
    fn begin(&self, now: i64) {
        if self.under_way.get() == 0 {
            self.since.set(now);
        }
        self.under_way.set(self.under_way.get().saturating_add(1));
    }

    /// An effect ends at `now`.
    fn end(&self, now: i64) {
        let n = self.under_way.get().saturating_sub(1);
        self.under_way.set(n);
        if n == 0 {
            self.ms
                .set(self.ms.get().saturating_add(self.since_ms(now)));
        }
    }

    fn since_ms(&self, now: i64) -> u64 {
        u64::try_from(now.saturating_sub(self.since.get())).unwrap_or(0)
    }

    /// Its milliseconds up to `now` since the last taken, with those of effects still under
    /// way, which count on from `now`.
    fn take(&self, now: i64) -> u64 {
        let mut ms = self.ms.replace(0);
        if self.under_way.get() > 0 {
            ms = ms.saturating_add(self.since_ms(now));
            self.since.set(now);
        }
        ms
    }
}

/// What a batch of effects came to.
enum Did {
    /// Step the machine with this now.
    Answer(Outcome),
    /// Step it with this at `wake_ms`, in a later alarm.
    Sleep(Outcome, i64),
    /// Nothing to step it with: a large object gave its turn back (plan.md V6), and its effect
    /// is asked again.
    Later,
}

/// The `Importer` for one event: the space, its object's storage and the buckets.
pub struct Host<'a, D, S, C, F, K, O = NoObjects, I = NoImported> {
    /// The space's id: a job writing elsewhere is refused.
    pub space: &'a str,
    /// The space's selection of `buckets.hydrate`; none when it selects none.
    pub selected: Option<&'a Selected>,
    /// The name of the space's content bucket, which jobs write to: its data bucket, or
    /// `[buckets] content` when the settings name one (`HostSettings::content_bucket`, B10).
    pub content_bucket: Option<&'a str>,
    pub db: &'a D,
    /// The console's state bucket, where approved runs are kept.
    pub state: &'a S,
    pub content: &'a C,
    pub fetch: &'a F,
    pub clock: &'a K,
    /// The source's key, from the Worker secrets the selection names: held in memory, never
    /// written.
    pub keys: Option<&'a Keys>,
    /// The secrets the selection names that are not set, for a failure's message.
    pub missing: &'a str,
    /// The B2 copies a restore may read, beside the selection's source.
    pub restores: &'a [Restore],
    pub scratch: &'a Scratch,
    /// What is held whole: an object's first ranged read, of [`SINGLE_MAX`]. One that fills
    /// it is large, staged and put in parts of [`Host::part_of`] its size.
    pub chunk: u64,
    /// A large object's part size, by its size: [`part_size`].
    pub part_of: fn(u64) -> u64,
    /// How long the alarm steps runs: [`SLICE_MS`].
    pub slice_ms: i64,
    pub slice_effects: usize,
    /// Slices between keeps of a running run's record: [`KEEP_SLICES`].
    pub keep_slices: u32,
    /// Each step executed and the outcome given to it, for tests.
    pub trace: Option<&'a Trace>,
    /// Asked before each of the import's own effects runs, for tests: a failure it answers
    /// is the effect's.
    pub fault: Option<&'a Fault<'a>>,
    /// The bytes the runs of an alarm hold at once: [`together::MEMORY_BUDGET`].
    pub memory: u64,
    /// The subrequests past which an alarm starts no batch: [`together::SLICE_SUBREQUESTS`].
    pub subrequests: u32,
    /// The most runs an alarm steps together: [`together::AT_ONCE`].
    pub at_once: usize,
    /// How many effects of an alarm stage or put a large object at once:
    /// [`together::LARGE_AT_ONCE`].
    pub large_at_once: u32,
    /// How many objects each run holds undecided at once (plan.md V1): [`WINDOW`]; 1 is one
    /// at a time, as before.
    pub window: u32,
    /// For tests: the most bytes the runs of an alarm held at once, and whether any was
    /// admitted past the budget because every run waited.
    pub measure: Option<&'a std::cell::Cell<(u64, bool)>>,
    /// The longest one object's stage or put of parts goes on: [`STAGE_MAX_MS`].
    pub stage_max_ms: i64,
    /// The records kept in this alarm, as written: summed by [`Host::refresh`] without
    /// reading them again. None outside an alarm.
    kept: RefCell<Option<BTreeMap<String, Queued>>>,
    /// When the alarm before this one began, when it never ended (0.13.3): noted on each run
    /// this one steps.
    lost: Option<i64>,
    /// Whether this alarm steps its runs narrow, an alarm lately lost ([`NARROW_MS`]).
    narrow: bool,
    /// Manifest parts found already written with the same keys (0.13.3), by run: the lines
    /// the run decided again and the lines there, told to the run ([`Import::part_there`]).
    there: RefCell<Vec<PartThere>>,
    /// The space's other `Importer` objects (plan.md V3): with them, a sharded run's shards
    /// each step in an object of their own; without, here, as before 0.16.0.
    pub objects: Option<&'a O>,
    /// The space's imported buckets, through their bindings (plan.md S2).
    pub imported: Option<&'a I>,
    /// An imported bucket's limits: [`R2_TUNED`].
    pub r2: Tuned,
    /// The most parts one turn of a large object's stage or put does: [`PARTS_PER_TURN`].
    pub parts_per_turn: u64,
    /// An imported bucket's piped parts ([`PIPE_PART`]) and largest whole put
    /// ([`PIPE_WHOLE_MAX`]).
    pub pipe_part: u64,
    pub pipe_whole_max: u64,
    /// When the alarm's slices began: a large object's turn gives the slice back at its run's
    /// slice end (plan.md V6).
    slice_began: Cell<i64>,
    /// The time earlier turns of an object's stage or put took, by [`held_key`], given to its
    /// timing when it ends.
    carried: RefCell<BTreeMap<String, u64>>,
}

/// A manifest part found already written with the same keys: its run, the lines asked to be
/// written, and the lines there.
type PartThere = (String, Vec<ManifestLine>, Vec<ManifestLine>);

impl<'a, D, S, C, F, K> Host<'a, D, S, C, F, K>
where
    D: Db,
    S: Store,
    C: Content,
    F: Fetch,
    K: Clock,
{
    /// A host with the default slice and part sizes, every shard stepped here and no imported
    /// bucket ([`Host::with`] gives it both).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        space: &'a str,
        db: &'a D,
        state: &'a S,
        content: &'a C,
        fetch: &'a F,
        clock: &'a K,
        scratch: &'a Scratch,
    ) -> Self {
        Host {
            space,
            selected: None,
            content_bucket: None,
            db,
            state,
            content,
            fetch,
            clock,
            keys: None,
            missing: "",
            restores: &[],
            scratch,
            chunk: SINGLE_MAX,
            part_of: part_size,
            slice_ms: SLICE_MS,
            slice_effects: SLICE_EFFECTS,
            keep_slices: KEEP_SLICES,
            trace: None,
            fault: None,
            memory: together::MEMORY_BUDGET,
            subrequests: together::SLICE_SUBREQUESTS,
            at_once: together::AT_ONCE,
            large_at_once: together::LARGE_AT_ONCE,
            window: WINDOW,
            measure: None,
            stage_max_ms: STAGE_MAX_MS,
            kept: RefCell::new(None),
            lost: None,
            narrow: false,
            there: RefCell::default(),
            objects: None,
            imported: None,
            r2: R2_TUNED,
            parts_per_turn: PARTS_PER_TURN,
            pipe_part: PIPE_PART,
            pipe_whole_max: PIPE_WHOLE_MAX,
            slice_began: Cell::new(i64::MAX / 2),
            carried: RefCell::default(),
        }
    }
}

impl<'a, D, S, C, F, K, O, I> Host<'a, D, S, C, F, K, O, I>
where
    D: Db,
    S: Store,
    C: Content,
    F: Fetch,
    K: Clock,
    O: Objects,
    I: Imported,
{
    /// This host with the space's other objects (plan.md V3) and its imported buckets
    /// (plan.md S2).
    pub fn with<O2: Objects, I2: Imported>(
        self,
        objects: Option<&'a O2>,
        imported: Option<&'a I2>,
    ) -> Host<'a, D, S, C, F, K, O2, I2> {
        Host {
            space: self.space,
            selected: self.selected,
            content_bucket: self.content_bucket,
            db: self.db,
            state: self.state,
            content: self.content,
            fetch: self.fetch,
            clock: self.clock,
            keys: self.keys,
            missing: self.missing,
            restores: self.restores,
            scratch: self.scratch,
            chunk: self.chunk,
            part_of: self.part_of,
            slice_ms: self.slice_ms,
            slice_effects: self.slice_effects,
            keep_slices: self.keep_slices,
            trace: self.trace,
            fault: self.fault,
            memory: self.memory,
            subrequests: self.subrequests,
            at_once: self.at_once,
            large_at_once: self.large_at_once,
            window: self.window,
            measure: self.measure,
            stage_max_ms: self.stage_max_ms,
            kept: self.kept,
            lost: self.lost,
            narrow: self.narrow,
            there: self.there,
            objects,
            imported,
            r2: self.r2,
            parts_per_turn: self.parts_per_turn,
            pipe_part: self.pipe_part,
            pipe_whole_max: self.pipe_whole_max,
            slice_began: self.slice_began,
            carried: self.carried,
        }
    }

    /// This host with its buckets, source and other objects counted, for the runs of one
    /// alarm.
    #[allow(clippy::type_complexity)]
    fn counted<'b, S2, C2, F2, O2, I2>(
        &'b self,
        state: &'b S2,
        content: &'b C2,
        fetch: &'b F2,
        objects: Option<&'b O2>,
        imported: Option<&'b I2>,
    ) -> Host<'b, D, S2, C2, F2, K, O2, I2> {
        Host {
            space: self.space,
            selected: self.selected,
            content_bucket: self.content_bucket,
            db: self.db,
            state,
            content,
            fetch,
            clock: self.clock,
            keys: self.keys,
            missing: self.missing,
            restores: self.restores,
            scratch: self.scratch,
            chunk: self.chunk,
            part_of: self.part_of,
            slice_ms: self.slice_ms,
            slice_effects: self.slice_effects,
            keep_slices: self.keep_slices,
            trace: self.trace,
            fault: self.fault,
            memory: self.memory,
            subrequests: self.subrequests,
            at_once: self.at_once,
            large_at_once: self.large_at_once,
            window: self.window,
            measure: self.measure,
            stage_max_ms: self.stage_max_ms,
            kept: RefCell::new(None),
            lost: self.lost,
            narrow: self.narrow,
            there: RefCell::default(),
            objects,
            imported,
            r2: self.r2,
            parts_per_turn: self.parts_per_turn,
            pipe_part: self.pipe_part,
            pipe_whole_max: self.pipe_whole_max,
            slice_began: Cell::new(i64::MAX / 2),
            carried: RefCell::default(),
        }
    }

    /// The limits of `job`'s run: an imported bucket's ([`Host::r2`]), else this host's; one
    /// object in hand and one large object at a time while the alarm steps narrow (0.21.11).
    fn tuned(&self, job: &JobSpec) -> Tuned {
        let mut t = match job.source {
            SourceSpec::R2(_) => self.r2,
            _ => Tuned {
                window: self.window,
                slice_ms: self.slice_ms,
                large_at_once: self.large_at_once,
            },
        };
        if self.narrow {
            t.window = 1;
            t.large_at_once = 1;
        }
        t
    }

    /// The bytes the runs of this alarm may hold at once: [`Host::memory`], half of it while
    /// the alarm steps narrow (0.21.11).
    fn budget(&self) -> u64 {
        if self.narrow {
            self.memory / 2
        } else {
            self.memory
        }
    }

    /// Whether this alarm steps its runs narrow (0.21.11): an alarm was found lost now
    /// (`lost`), which keeps them so for [`NARROW_MS`], or one was within that time.
    fn narrowed(&self, lost: bool, now_ms: i64) -> bool {
        if lost {
            let until = now_ms.saturating_add(NARROW_MS).to_string();
            if let Err(e) = self.db.put_partial(ALARM_STAGE, NARROW_SLOT, Some(&until)) {
                crate::log(&format!("import: the narrow steps were not kept: {e}"));
            }
            return true;
        }
        self.db
            .partial(ALARM_STAGE, NARROW_SLOT)
            .ok()
            .flatten()
            .and_then(|t| t.parse::<i64>().ok())
            .is_some_and(|until| now_ms < until)
    }

    /// Whether this object steps one shard of a run apart (plan.md V3).
    fn shard_object(&self) -> bool {
        self.db.is_shard_object().unwrap_or_else(|e| {
            crate::log(&format!("import: {e}"));
            false
        })
    }

    /// Whether the space may run `job` here: a run id that names its keys, this space's content
    /// bucket written, and the bucket the selection names read, within its prefix.
    /// A shard's job is not admitted here: only by its parent's approval
    /// ([`Host::admit_shard`]).
    pub fn admit(&self, job: &JobSpec) -> Result<(), String> {
        // The rest of the job is the machine's to check: one that does not is recorded failed.
        if !pigeon_content_manifest::valid_run(&job.run) {
            return Err("a run id is 1 to 96 of a-z, 0-9 and -".into());
        }
        if job.shard.is_some() {
            return Err("a shard is admitted only as its approved run's shard".into());
        }
        if job.space != self.space {
            return Err(format!(
                "the job writes to {}, not {}",
                job.space, self.space
            ));
        }
        let Some(sel) = self.selected else {
            return Err(format!("{} does not select buckets.hydrate", self.space));
        };
        let opt = |name: &str| sel.options.get(name).and_then(Value::as_str);
        let src = match &job.source {
            SourceSpec::S3(src) => src,
            // An imported bucket (plan.md S2): bound to the Worker, and the one the selection
            // names.
            SourceSpec::R2(src) => {
                if !self.imported.is_some_and(|i| i.has(&src.bucket)) {
                    return Err(format!(
                        "{} is not one of the space's imported buckets ([buckets] imported)",
                        src.bucket
                    ));
                }
                match opt("imported") {
                    Some(want) if want == src.bucket => {}
                    Some(want) => {
                        return Err(format!(
                            "the job reads {}; the space's selection names {want}",
                            src.bucket
                        ));
                    }
                    None => {
                        return Err("the space's selection names no imported bucket".into());
                    }
                }
                if let Some(prefix) = opt("prefix")
                    && !src.prefix.starts_with(prefix)
                {
                    return Err(format!(
                        "the job's prefix is not within the selection's ({prefix})"
                    ));
                }
                return self.admit_dest(job);
            }
            SourceSpec::Local { .. } => {
                return Err("a hosted import reads a bucket, not a local folder".into());
            }
        };
        if let Some(r) = self.restore_of(src) {
            // Exactly the keys approved, each in the copy.
            return match &job.keys {
                Some(keys) if keys.iter().all(|k| k.starts_with(&r.from.prefix)) => {
                    self.admit_dest(job)
                }
                Some(_) => Err(format!(
                    "a key is not under the dehydrated copy's prefix ({})",
                    r.from.prefix
                )),
                None => Err(format!(
                    "{} is read only to restore named keys of a dehydrate",
                    r.from.bucket
                )),
            };
        }
        for (name, have) in [
            ("source", src.account.as_str()),
            ("endpoint", src.endpoint.as_str()),
            ("region", src.region.as_str()),
            ("bucket", src.bucket.as_str()),
        ] {
            if let Some(want) = opt(name)
                && want != have
            {
                return Err(format!(
                    "the job's source {name} is {have}; the space's selection names {want}"
                ));
            }
        }
        if let Some(prefix) = opt("prefix")
            && !src.prefix.starts_with(prefix)
        {
            return Err(format!(
                "the job's prefix is not within the selection's ({prefix})"
            ));
        }
        self.admit_dest(job)
    }

    /// The dehydrated copy `src` is, when it is one and not the selection's own source.
    fn restore_of(&self, src: &pigeon_buckets_s3::Source) -> Option<&'a Restore> {
        let opt = |name: &str| {
            self.selected
                .and_then(|s| s.options.get(name))
                .and_then(Value::as_str)
        };
        if opt("source") == Some(src.account.as_str()) && opt("bucket") == Some(src.bucket.as_str())
        {
            return None;
        }
        self.restores.iter().find(|r| {
            r.from.account == src.account
                && r.from.endpoint == src.endpoint
                && r.from.region == src.region
                && r.from.bucket == src.bucket
                && src.prefix.starts_with(&r.from.prefix)
        })
    }

    /// Whether `job` writes to the space's content bucket.
    fn admit_dest(&self, job: &JobSpec) -> Result<(), String> {
        match self.content_bucket {
            Some(b) if b == job.dest.bucket => Ok(()),
            Some(b) => Err(format!(
                "the job writes to {}, not the space's content bucket {b}",
                job.dest.bucket
            )),
            None => Err("the space has no data bucket to import into ([buckets])".into()),
        }
    }

    /// `/start`: takes the kept run, or starts again one kept `idle`.
    pub async fn start(&self, run: &str) -> Result<String, String> {
        if let Some(row) = self.db.row(run)?
            && row.shards > 1
        {
            if row.apart {
                // Each shard's object starts its own again (plan.md V3).
                for shard in shard_ids(run, row.shards) {
                    self.order(&shard, "/start").await;
                }
                self.refresh(run).await;
                return Ok(format!("run {run}'s shards were told to start again"));
            }
            for shard in shard_ids(run, row.shards) {
                if let Some(mut r) = self.db.row(&shard)?
                    && r.status == Status::Idle
                {
                    r.status = Status::Running;
                    r.restart = true;
                    r.error = None;
                    r.updated_ms = self.clock.now_ms();
                    self.db.put_row(&r)?;
                    self.keep(&shard, Status::Running, None, None).await;
                }
            }
            self.refresh(run).await;
            return Ok(format!("run {run}'s idle shards started again"));
        }
        if let Some(mut row) = self.db.row(run)? {
            if row.status == Status::Idle {
                row.status = Status::Running;
                row.restart = true;
                row.error = None;
                row.updated_ms = self.clock.now_ms();
                self.db.put_row(&row)?;
                self.keep(run, Status::Running, None, None).await;
                return Ok(format!("run {run} started again"));
            }
            return Ok(format!("run {run} is {}", row.status.word()));
        }
        let Some((q, etag)) = get_json::<S, Queued>(self.state, &self.record_key(run)).await?
        else {
            return Err(format!("no run {run} is kept"));
        };
        self.take(q, Some(etag), false).await
    }

    /// `/stop`: the run stops after the object in hand; one not yet taken is taken to stop,
    /// so its files say so.
    pub async fn stop(&self, run: &str) -> Result<String, String> {
        match self.db.row(run)? {
            Some(row) if row.shards > 1 => {
                self.stop_shards(&row).await?;
                self.refresh(run).await;
                Ok(format!("run {run}'s shards stop after the object in hand"))
            }
            Some(row) if row.status == Status::Running => {
                self.db.ask_stop(run)?;
                Ok(format!("run {run} stops after the object in hand"))
            }
            Some(row) => Ok(format!("run {run} is {}", row.status.word())),
            None => {
                let Some((q, etag)) =
                    get_json::<S, Queued>(self.state, &self.record_key(run)).await?
                else {
                    return Err(format!("no run {run} is kept"));
                };
                self.take(q, Some(etag), true).await
            }
        }
    }

    /// `/halt`, the console's Stop now (0.13.2): a run already stopping ends now, without
    /// finishing the objects in hand, for a run whose objects in hand never end (an isolate
    /// lost on each try). Each running shard (or the run) is kept `stopped` at once, what it
    /// held let go of, without a step: its `checkpoint.json` is its last flush's, so a restart
    /// continues from there and asks again what it had in hand (every write is idempotent).
    /// Its `status.json` and report are not written. A shard not yet taken is asked to stop.
    /// An alarm stepping it meanwhile keeps nothing of its slice ([`Host::slice`]).
    /// `/tree`: run `run`'s approved tree is written from its alarm, [`TREE_PARTS`] parts at a
    /// time ([`Host::step_trees`]).
    pub async fn tree(&self, run: &str) -> Result<String, String> {
        match get_json::<S, TreeTask>(self.state, &tree_task_key(run)).await? {
            Some((t, _)) => {
                if t.under_way() {
                    self.db
                        .put_partial(TREES_PENDING, TREES_PENDING, Some("1"))?;
                }
                Ok(format!("run {run}'s tree is {}", t.status))
            }
            None => Err(format!("no tree of run {run} is kept here")),
        }
    }

    /// Writes the trees kept [`TREES_KEPT`] and under way: for each, up to [`TREE_PARTS`]
    /// manifest parts read from the content bucket and their tree parts written beside them,
    /// `trees/{run}/{seq:08}.csv`; done at the first part that is not there. It never writes
    /// a blob or a manifest part. Answers whether any is left to write.
    pub async fn step_trees(&self) -> Result<bool, String> {
        if self.shard_object() {
            return Ok(false);
        }
        let mut left = false;
        for l in self.state.list(TREES_KEPT).await? {
            let Some((mut t, _)) = get_json::<S, TreeTask>(self.state, &l.key).await? else {
                continue;
            };
            if !t.under_way() || !pigeon_content_manifest::valid_run(&t.run) {
                continue;
            }
            t.status = "running".into();
            // A part that fails is kept on the task and tried again on the next alarm (0.21.1);
            // past [`TREE_BYTES`] read, the rest waits for the next alarm too.
            let mut read = 0u64;
            for _ in 0..TREE_PARTS {
                if read >= TREE_BYTES {
                    break;
                }
                let part = pigeon_content_manifest::part_key(&t.run, t.next);
                let bytes = match self.content.get(&part).await {
                    Ok(Some(b)) => b,
                    Ok(None) => {
                        if t.parts == 0 {
                            t.status = "failed".into();
                            t.error = Some(format!("run {} has no manifest part here", t.run));
                        } else {
                            t.status = "done".into();
                            t.error = None;
                        }
                        break;
                    }
                    Err(e) => {
                        t.error = Some(format!("{part}: not read: {e}"));
                        break;
                    }
                };
                read += bytes.len() as u64;
                let body = String::from_utf8_lossy(&bytes);
                if let Some((key, csv)) = pigeon_content_browse::tree_part(&t.run, &part, &body)
                    && let Err(e) = self.content.put(&key, csv.into_bytes(), TREE_TYPE).await
                {
                    t.error = Some(format!("{key}: not written: {e}"));
                    break;
                }
                t.error = None;
                t.next += 1;
                t.parts += 1;
            }
            t.updated_ms = Some(self.clock.now_ms());
            left |= t.under_way();
            crate::log(&format!(
                "import {}: tree {} ({} part(s))",
                t.run, t.status, t.parts
            ));
            put_json(self.state, &l.key, &t).await?;
        }
        Ok(left)
    }

    pub async fn halt(&self, run: &str) -> Result<String, String> {
        let Some(row) = self.db.row(run)? else {
            return self.stop(run).await;
        };
        if row.shards > 1 && row.apart {
            self.stop_shards(&row).await?;
            for shard in shard_ids(run, row.shards) {
                self.order(&shard, "/halt").await;
            }
            self.refresh(run).await;
            return Ok(format!("run {run}'s shards were told to stop now"));
        }
        if row.shards > 1 {
            self.stop_shards(&row).await?;
            let mut n = 0;
            for shard in shard_ids(run, row.shards) {
                if let Some(r) = self.db.row(&shard)?
                    && r.status == Status::Running
                {
                    self.halt_one(r).await?;
                    n += 1;
                }
            }
            self.refresh(run).await;
            return Ok(format!("run {run}: {n} shard(s) stopped now"));
        }
        if row.status == Status::Running {
            self.halt_one(row).await?;
            return Ok(format!("run {run} stopped now"));
        }
        Ok(format!("run {run} is {}", row.status.word()))
    }

    /// Where `run`'s record is kept, for an order: at `shard_key` in a shard's object (plan.md
    /// V3), else at `run_key`.
    fn record_key(&self, run: &str) -> String {
        if self.shard_object() {
            shard_key(run)
        } else {
            run_key(run)
        }
    }

    /// Gives the object of shard `shard` an order (plan.md V3); a failure is logged: the
    /// space's object asks again at its next look ([`Host::refresh_or`]).
    async fn order(&self, shard: &str, path: &str) {
        let Some(o) = self.objects else {
            return;
        };
        match o.shard(shard, path).await {
            Ok(said) => crate::log(&format!("import {shard}: {path}: {said}")),
            Err(e) => crate::log(&format!("import {shard}: {path} was not told: {e}")),
        }
    }

    /// `/poke` (0.21.11): the space's object found shard `run`'s record still for
    /// [`STALE_MS`]; the caller has set this object's alarm for now. A row that has ended
    /// (done, stopped, failed, idle) while its record says otherwise (its isolate lost between
    /// the two writes) has its record kept again from it, so the run ends; a running one is
    /// stepped by the alarm, which keeps its record.
    pub async fn poked(&self, run: &str) -> Result<String, String> {
        let Some(row) = self.db.row(run)? else {
            return Ok(format!("run {run} is not taken here"));
        };
        if matches!(row.status, Status::Running | Status::Stopping) {
            return Ok(format!("run {run} is {}: its alarm set", row.status.word()));
        }
        let Some((q, _)) = get_json::<S, Queued>(self.state, &self.kept_key(run)).await? else {
            return Ok(format!("run {run} has no record"));
        };
        if q.status == row.status.word() || q.status == Status::Abandoned.word() {
            return Ok(format!("run {run} is {}", q.status));
        }
        let kept = self.keep(run, row.status, None, row.error.clone()).await;
        crate::log(&format!(
            "import {run}: its record said {}, its row {}: {}",
            q.status,
            row.status.word(),
            if kept { "kept again" } else { "not kept" }
        ));
        Ok(format!(
            "run {run} is {} (record kept again)",
            row.status.word()
        ))
    }

    /// Keeps one running run `stopped` now: [`Host::halt`].
    async fn halt_one(&self, mut row: RunRow) -> Result<(), String> {
        row.status = Status::Stopped;
        row.error = None;
        row.answer = None;
        row.wake_ms = None;
        row.deferred = false;
        row.alone_ms = None;
        row.updated_ms = self.clock.now_ms();
        self.db.put_row(&row)?;
        self.drop_stage(&row.run).await;
        self.keep(&row.run, Status::Stopped, None, None).await;
        Ok(())
    }

    /// Takes a kept run: refused (`failed`, with why) unless [`Host::admit`] passes; else
    /// marked `running` for the alarm.
    async fn take(&self, q: Queued, etag: Option<String>, stop: bool) -> Result<String, String> {
        if q.parent.is_none() && q.job.shard_count() > 1 {
            return self.split(q, etag, stop).await;
        }
        self.take_one(q, etag, stop).await
    }

    /// Takes a kept run of one shard, or one shard of a sharded run.
    async fn take_one(
        &self,
        q: Queued,
        etag: Option<String>,
        stop: bool,
    ) -> Result<String, String> {
        let run = q.run.clone();
        let now = self.clock.now_ms();
        if !matches!(q.status.as_str(), "queued" | "stopping") {
            return Ok(format!("run {run} is {}", q.status));
        }
        let admitted = if q.job.run != run {
            Err(format!("the job is run {}, kept as {run}", q.job.run))
        } else if q.job.shard.is_some() {
            self.admit_shard(&q).await
        } else {
            self.admit(&q.job)
        };
        if self.db.row(&run)?.is_some() {
            return Ok(format!("run {run} is taken"));
        }
        let mut row = RunRow::running(&run, now);
        row.etag = etag;
        row.parent = q.parent.clone();
        if let Err(why) = admitted {
            row.status = Status::Failed;
            row.error = Some(why.clone());
            self.db.put_row(&row)?;
            self.keep(&run, Status::Failed, None, Some(why.clone()))
                .await;
            return Ok(format!("run {run} refused: {why}"));
        }
        self.db.put_row(&row)?;
        if stop || q.status == "stopping" {
            self.db.ask_stop(&run)?;
        }
        self.keep(&run, Status::Running, None, None).await;
        Ok(format!("run {run} taken"))
    }

    /// Keeps the run's record: its status (a `stopping` one stays so while it runs), progress
    /// and timings, when, and why it failed. Whether it was kept: a failure is logged, and a
    /// running run's next slice keeps it again.
    async fn keep(
        &self,
        run: &str,
        status: Status,
        progress: Option<(Progress, Timings, Option<Scan>)>,
        error: Option<String>,
    ) -> bool {
        let now = self.clock.now_ms();
        let r = update(self.state, &self.kept_key(run), |q: &mut Queued| {
            q.status = if status == Status::Running && q.status == Status::Stopping.word() {
                Status::Stopping.word().to_owned()
            } else {
                status.word().to_owned()
            };
            if let Some((p, t, scan)) = &progress {
                q.progress = Some(p.clone());
                q.timings = Some(t.clone()).filter(|t| !t.is_empty());
                // A scan's figures so far (plan.md V0): the record is the space's own, so its
                // top-level prefixes are kept here; the shared read takes its counts alone.
                if scan.is_some() {
                    q.scan = scan.clone();
                }
            }
            q.updated_ms = Some(now);
            if error.is_some() {
                q.error = error.clone();
            }
            Ok(true)
        })
        .await;
        match r {
            Ok(written) => {
                if let (Some(q), Some(kept)) = (written, self.kept.borrow_mut().as_mut()) {
                    kept.insert(run.to_owned(), q);
                }
                true
            }
            Err(e) => {
                crate::log(&format!("import {run}: its record was not kept: {e}"));
                false
            }
        }
    }

    /// Takes every kept run that is `queued`, and marks to stop every running one kept
    /// `stopping`. A record whose etag is the one last seen is not read again; the others are
    /// read all at once, then taken in turn.
    pub async fn pick_up(&self) -> Result<(), String> {
        // A shard's object takes only the orders the space's gives it (plan.md V3).
        if self.shard_object() {
            return Ok(());
        }
        // Both prefixes listed at once (plan.md V5).
        let (runs, shards) = join(self.state.list(RUNS), self.state.list(SHARDS)).await;
        let listed: Vec<(&str, crate::store::Listed)> = (runs?.into_iter().map(|l| (RUNS, l)))
            .chain(shards?.into_iter().map(|l| (SHARDS, l)))
            .collect();
        let mut changed = Vec::new();
        for (prefix, l) in &listed {
            let Some(run) = l
                .key
                .strip_prefix(prefix)
                .and_then(|k| k.strip_suffix(".json"))
                .filter(|r| pigeon_content_manifest::valid_run(r))
            else {
                continue;
            };
            // A shard stepping in an object of its own is that object's (plan.md V3).
            if *prefix == SHARDS
                && let Some(parent) = parent_of(run)
                && self.db.row(parent)?.is_some_and(|r| r.apart)
            {
                continue;
            }
            let row = self.db.row(run)?;
            if row
                .as_ref()
                .is_some_and(|r| r.etag.as_deref() == Some(l.etag.as_str()))
            {
                continue;
            }
            changed.push((run, &l.key));
        }
        let read = futures_util::future::join_all(
            changed
                .iter()
                .map(|(_, key)| get_json::<S, Queued>(self.state, key)),
        )
        .await;
        for ((run, _), got) in changed.into_iter().zip(read) {
            let (q, etag) = match got {
                Ok(Some(got)) => got,
                Ok(None) => continue,
                Err(e) => {
                    crate::log(&format!("import {run}: {e}"));
                    continue;
                }
            };
            // Read again here: taking an earlier run may have changed it.
            let row = self.db.row(run)?;
            match row {
                None => {
                    let said = self.take(q, Some(etag), false).await?;
                    crate::log(&format!("import: {said}"));
                }
                Some(mut r) => {
                    if r.status == Status::Running && q.status == Status::Stopping.word() {
                        if r.shards > 1 {
                            self.stop_shards(&r).await?;
                        } else {
                            self.db.ask_stop(&r.run)?;
                        }
                    }
                    r.etag = Some(etag);
                    self.db.put_row(&r)?;
                }
            }
        }
        Ok(())
    }

    /// The alarm: picks up kept runs, steps the due runs together, each for a slice, sums the
    /// sharded runs it stepped, and answers when to run again (Unix ms; now when work
    /// remains). Every subrequest it makes is counted ([`together`]).
    pub async fn alarm(&self) -> Result<i64, String> {
        let t = Together::default();
        let (state, content, fetch) = (
            Counted::new(self.state, &t.sent),
            Counted::new(self.content, &t.sent),
            Counted::new(self.fetch, &t.sent),
        );
        // A lost alarm seen (0.13.3): one that began and never ended (its isolate lost) is
        // noted on each run this one steps.
        let lost = self
            .db
            .alarm_began(self.clock.now_ms())
            .unwrap_or_else(|e| {
                crate::log(&format!("import: the alarm's start was not kept: {e}"));
                None
            });
        if let Some(at) = lost {
            crate::log(&format!(
                "import: the alarm begun at {} never ended",
                pigeon_kit::env::format_time(at)
            ));
        }
        let objects = self.objects.map(|o| Counted::new(o, &t.sent));
        let imported = self.imported.map(|i| Counted::new(i, &t.sent));
        let mut host = self.counted(
            &state,
            &content,
            &fetch,
            objects.as_ref(),
            imported.as_ref(),
        );
        host.lost = lost;
        host.narrow = self.narrowed(lost.is_some(), self.clock.now_ms());
        if host.narrow {
            crate::log("import: an alarm was lost lately: its runs are stepped narrow");
        }
        let next = host.step_due(&t).await;
        if let Err(e) = self.db.alarm_ended(self.clock.now_ms()) {
            crate::log(&format!("import: the alarm's end was not kept: {e}"));
        }
        if let Some(m) = self.measure {
            let (peak, forced) = m.get();
            m.set((peak.max(t.peak.get()), forced || t.forced.get()));
        }
        let sent = t.sent.get();
        if sent > self.subrequests {
            crate::log(&format!("import: an alarm made {sent} subrequests"));
        }
        next
    }

    /// Notes the stage the alarm has reached (0.21.3), in the object's own storage: an alarm
    /// whose isolate is lost leaves the last one it reached, which the next alarm reports.
    fn reached(&self, stage: &str) {
        if let Err(e) = self.db.put_partial(ALARM_STAGE, ALARM_STAGE, Some(stage)) {
            crate::log(&format!("import: the alarm's stage was not kept: {e}"));
        }
    }

    /// [`Host::alarm`]'s work, on the counted ports.
    async fn step_due(&self, t: &Together) -> Result<i64, String> {
        self.reached("pick_up");
        if let Err(e) = self.pick_up().await {
            crate::log(&format!("import: kept runs not read: {e}"));
        }
        let start = self.clock.now_ms();
        // Approved trees (0.21.0): a few parts an alarm, beside the runs. Looked for when an
        // order said one waits, or when no run is due (an order lost is found then); not on
        // every alarm of a run, whose state operations are counted.
        let pending = self.db.partial(TREES_PENDING, TREES_PENDING)?.is_some();
        let idle = !self.db.rows()?.iter().any(|r| r.due(start));
        self.reached("trees");
        let trees_left = if pending || idle {
            match self.step_trees().await {
                Ok(left) => left,
                Err(e) => {
                    crate::log(&format!("import: trees not written: {e}"));
                    pending
                }
            }
        } else {
            false
        };
        if pending && !trees_left {
            self.db.put_partial(TREES_PENDING, TREES_PENDING, None)?;
        }
        self.reached("slices");
        self.slice_began.set(start);
        let mut due: Vec<RunRow> = self
            .db
            .rows()?
            .into_iter()
            .filter(|r| r.due(start))
            .collect();
        due.sort_by_key(|r| r.updated_ms);
        // A run whose batch did not fit the last alarm's subrequests goes alone in this one;
        // the alarm after a lone one is the others', without it (0.13.3: fair turns, so a run
        // of large objects, deferred by each lone alarm, does not starve the others).
        match due.iter().position(|r| r.alone_ms.is_some()) {
            Some(i) if due.len() > 1 => {
                let mut lone = due.remove(i);
                lone.alone_ms = None;
                self.db.put_row(&lone)?;
            }
            _ => match due.iter().position(|r| r.deferred) {
                Some(i) => {
                    let mut lone = due.swap_remove(i);
                    lone.alone_ms = Some(start);
                    due = vec![lone];
                }
                None => due.iter_mut().for_each(|r| r.alone_ms = None),
            },
        }
        due.truncate(self.at_once.max(1));
        t.active.set(due.len());
        t.effects.set(self.slice_effects);
        *self.kept.borrow_mut() = Some(BTreeMap::new());
        // The sharded runs whose shards' records changed: summed again (plan.md V5). One whose
        // shard's slice failed is summed too, as before.
        let parents: BTreeSet<String> =
            futures_util::future::join_all(due.into_iter().map(|row| async move {
                let run = row.run.clone();
                let parent = row.parent.clone();
                let kept = match self.slice(row, start, t).await {
                    Ok(kept) => kept,
                    Err(e) => {
                        crate::log(&format!("import {run}: {e}"));
                        true
                    }
                };
                t.leave();
                parent.filter(|_| kept)
            }))
            .await
            .into_iter()
            .flatten()
            .collect();
        self.reached("sum");
        for p in &parents {
            self.refresh(p).await;
        }
        *self.kept.borrow_mut() = None;
        self.reached("watch_apart");
        self.watch_apart().await?;
        let now = self.clock.now_ms();
        let rows = self.db.rows()?;
        let next = rows
            .iter()
            .filter(|r| r.steps())
            .map(|r| r.wake_ms.unwrap_or(now).max(now))
            .chain(
                rows.iter()
                    .filter(|r| r.apart && r.status == Status::Running)
                    .map(|_| now + APART_WATCH_MS),
            )
            .chain(trees_left.then_some(now))
            .min();
        Ok(next.unwrap_or(now + SWEEP_MS))
    }

    /// The runs whose shards step apart (plan.md V3): summed, and each shard's object told
    /// again what its record says and woken. From the alarm, and since 0.17.15 from the
    /// executor's watch (`/wake`) too: a run whose space object's alarm never came to it
    /// (seen live on 0.17.14) is still summed, and ends once its shards have, without a Stop.
    pub async fn watch_apart(&self) -> Result<usize, String> {
        let apart: Vec<String> = self
            .db
            .rows()?
            .into_iter()
            .filter(|r| r.apart && r.status == Status::Running)
            .map(|r| r.run)
            .collect();
        for p in &apart {
            if let Err(e) = self.refresh_or(p, true).await {
                crate::log(&format!("import {p}: its shards were not summed: {e}"));
            }
        }
        Ok(apart.len())
    }

    /// Fails a run with `why`.
    async fn fail(&self, mut row: RunRow, why: String) -> Result<(), String> {
        row.status = Status::Failed;
        row.error = Some(why.clone());
        row.updated_ms = self.clock.now_ms();
        self.db.put_row(&row)?;
        self.drop_stage(&row.run).await;
        self.keep(&row.run, Status::Failed, None, Some(why)).await;
        Ok(())
    }

    /// The run of `row`: new from its kept job, or resumed from its snapshot within the pin.
    /// None when it does not run now (failed or idle, already kept so).
    async fn load(&self, row: &mut RunRow) -> Result<Option<Run<Import>>, String> {
        let env = self.clock.env();
        let Some(text) = self.db.snapshot(&row.run)? else {
            let Some((q, _)) = get_json::<S, Queued>(self.state, &kept_key(row)).await? else {
                self.fail(row.clone(), "its kept record is gone".into())
                    .await?;
                return Ok(None);
            };
            let mut machine = Import::new(q.job, q.budget.machine());
            if let Some(earlier) = self.continued_timings(&machine.job).await {
                machine.timings.carry(&earlier);
            }
            // Its busy time measured from its start (plan.md V1), not taken from its effects.
            machine.busy_ms = Some(0);
            return Ok(Some(Run::start(machine, &row.run, &env)));
        };
        let snapshot: Snapshot = match serde_json::from_str(&text) {
            Ok(s) => s,
            Err(e) => {
                self.fail(row.clone(), format!("its snapshot does not read: {e}"))
                    .await?;
                return Ok(None);
            }
        };
        let max_idle = (!row.restart).then_some(MAX_IDLE_MS);
        row.restart = false;
        let pin = self.selected.and_then(|s| s.pin.as_ref());
        let ours = Offered::of::<Import>();
        let resumed = match decide_resume(&snapshot, pin, &[ours], env.now_ms, max_idle) {
            Resume::On { .. } => Run::<Import>::resume(snapshot),
            Resume::Drain { version } if version == ours.version => Run::<Import>::resume(snapshot),
            Resume::Idle(p) => {
                row.status = Status::Idle;
                row.error = Some(p.to_string());
                row.updated_ms = env.now_ms;
                self.db.put_row(row)?;
                self.keep(&row.run, Status::Idle, None, Some(p.to_string()))
                    .await;
                return Ok(None);
            }
            Resume::Drain { version } => Err(problem(format!(
                "it drains on buckets.hydrate {version}, which this Worker does not carry"
            ))),
            Resume::Corrupt(p) | Resume::Stranded(p) => Err(p),
        };
        match resumed {
            Ok(r) => Ok(Some(r)),
            Err(p) => {
                self.fail(row.clone(), format!("it does not resume: {p}"))
                    .await?;
                Ok(None)
            }
        }
    }

    /// The timings of the run `job` continues from its checkpoint, from that run's record;
    /// none for a run that continues none, or starts from the beginning (as its counters do).
    async fn continued_timings(&self, job: &JobSpec) -> Option<Timings> {
        let r = job.resume.as_ref()?;
        job.start_after()?;
        let key = if job.shard.is_some() {
            shard_key(&r.run)
        } else {
            run_key(&r.run)
        };
        match get_json::<S, Queued>(self.state, &key).await {
            Ok(Some((q, _))) => q.timings,
            Ok(None) => None,
            Err(e) => {
                crate::log(&format!("import {}: {e}", job.run));
                None
            }
        }
    }

    fn save(&self, run: &Run<Import>) -> Result<(), String> {
        let text = serde_json::to_string(&run.snapshot()).map_err(|e| e.to_string())?;
        self.db.put_snapshot(&run.run, &text)
    }

    /// Steps one run until it ends, sleeps, or the slice is spent. Whether its record was
    /// kept: when its status changed, and for a running run every [`Host::keep_slices`] slices
    /// or [`KEEP_MS`], or when it goes to sleep; its snapshot is saved every slice.
    async fn slice(&self, mut row: RunRow, start: i64, t: &Together) -> Result<bool, String> {
        let Some(mut run) = self.load(&mut row).await? else {
            // Failed or idle: kept so.
            return Ok(true);
        };
        // Its source's limits (plan.md S2).
        let tuned = self.tuned(&run.machine.job);
        let deadline = start + tuned.slice_ms;
        run.machine.set_width(tuned.window);
        // A zip larger than it holds whole is walked by ranges (plan.md X).
        run.machine.set_held_max(self.chunk);
        if let Some(at) = self.lost {
            note_alarm_lost(&mut run.machine.timings, at);
        }
        // The time any of its effects is under way this slice (plan.md V1), counted once.
        run.machine.busy(0);
        let busy = Busy::default();
        // The job, apart from the run, for the window's effects under way while it steps.
        let job = run.machine.job.clone();
        let mut outcome: Option<Outcome> = row
            .answer
            .take()
            .and_then(|a| serde_json::from_str(&a).ok());
        row.wake_ms = None;
        row.deferred = false;
        let mut stopped = false;
        let mut first = true;
        // The trace entry of this run's last batch, so runs stepped together pair their own.
        let mut traced_at: Option<usize> = None;
        // The window's effects under way (plan.md V1), and whether this slice starts no more.
        let mut flying = FuturesUnordered::new();
        let mut held_back = false;
        let ended = loop {
            if !stopped && self.db.stop_asked(&row.run)? {
                run.machine.stop_now();
                stopped = true;
            }
            let given = outcome.take();
            let traced = given.as_ref().map(|o| json!(o));
            // Its busy time so far, so the figures this step writes (a flush, the report) hold it.
            run.machine.busy(busy.take(self.clock.now_ms()));
            let step = run.step(&self.clock.env(), given);
            if let Some(tr) = self.trace {
                let mut tr = tr.borrow_mut();
                let entry = match traced_at.take() {
                    Some(i) => tr.get_mut(i),
                    None => tr.last_mut(),
                };
                if let Some(e) = entry
                    && e.1.is_none()
                {
                    e.1 = traced;
                }
            }
            self.release(&job.run, &run.machine.holding()).await;
            match step {
                Step::Done(report) => {
                    self.traced(json!({ "done": report }));
                    break Some(report);
                }
                Step::Wait => break None,
                Step::Do(keyed) if run.machine.in_window() => {
                    let effects: Vec<Effect> = keyed.into_iter().map(|k| k.effect).collect();
                    traced_at = self.traced(json!({ "do": effects }));
                    for e in effects {
                        let Effect::Ask(ask) = e else {
                            continue;
                        };
                        if held_back {
                            continue;
                        }
                        if !first && (self.clock.now_ms() >= deadline || t.effects.get() == 0) {
                            held_back = true;
                            continue;
                        }
                        let est = self.subrequests_of(&job, &[Effect::Ask(ask.clone())]);
                        if !t.room(est, self.subrequests) {
                            row.deferred = est > self.subrequests / 2;
                            held_back = true;
                            continue;
                        }
                        first = false;
                        t.effects.set(t.effects.get().saturating_sub(1));
                        flying.push(self.fly(&job, ask, est, deadline, t, &busy));
                    }
                    // The effects that end first answer first; the others go on meanwhile.
                    let mut each = Vec::new();
                    while each.is_empty() && !flying.is_empty() {
                        t.park();
                        let landed = flying.next().await;
                        t.unpark();
                        let mut landed: Vec<Flown> = landed.into_iter().collect();
                        while let Some(Some(f)) = flying.next().now_or_never() {
                            landed.push(f);
                        }
                        for f in landed {
                            match f.done {
                                // Not let hold its memory before the slice's end: asked again
                                // in the next.
                                None => held_back = true,
                                Some(done) => {
                                    let bytes = done.as_ref().map_or(0, |(_, n)| *n);
                                    run.machine.timed(self.timed_as(&f.ask, bytes), f.ms, bytes);
                                    let outcome = match done {
                                        Ok((Some(a), _)) => Outcome::Answer(a),
                                        Ok((None, _)) => Outcome::Reply(Reply::Done),
                                        Err(problems) => Outcome::Reply(Reply::Failed { problems }),
                                    };
                                    each.push(Answered {
                                        ask: f.ask,
                                        outcome,
                                    });
                                }
                            }
                        }
                    }
                    self.tell_parts_there(&mut run);
                    if each.is_empty() {
                        // Nothing under way: what is left is asked again in the next slice.
                        break None;
                    }
                    outcome = Some(Outcome::Answer(Answer::Each { each }));
                }
                Step::Do(keyed) => {
                    if !first && (self.clock.now_ms() >= deadline || t.effects.get() == 0) {
                        break None;
                    }
                    let effects: Vec<Effect> = keyed.into_iter().map(|k| k.effect).collect();
                    let est = self.subrequests_of(&run.machine.job, &effects);
                    if !t.room(est, self.subrequests) {
                        // Past this alarm's subrequests: the batch waits for the next one,
                        // alone if it would not fit beside the others' (plan.md T4).
                        row.deferred = est > self.subrequests / 2;
                        break None;
                    }
                    let (need, key) = self.memory_of(&job, &effects);
                    let large = effects
                        .iter()
                        .any(|e| matches!(e, Effect::Ask(a) if self.is_large(a)));
                    if large
                        && !t
                            .take_large(tuned.large_at_once, || self.clock.now_ms() >= deadline)
                            .await
                    {
                        t.sent_for(est);
                        break None;
                    }
                    if need > 0
                        && !t
                            .admit(
                                need,
                                self.budget(),
                                || self.held(&job.run, key),
                                || self.clock.now_ms() >= deadline,
                            )
                            .await
                    {
                        if large {
                            t.drop_large();
                        }
                        t.sent_for(est);
                        break None;
                    }
                    first = false;
                    t.effects.set(t.effects.get().saturating_sub(1));
                    traced_at = self.traced(json!({ "do": effects }));
                    let did = self.execute(&mut run, &effects, &busy).await;
                    t.release(need);
                    if large {
                        t.drop_large();
                    }
                    t.observe(self.held_all());
                    t.sent_for(est);
                    match did {
                        Did::Answer(o) => outcome = Some(o),
                        // A large object's turn given back (plan.md V6): asked again in the
                        // next slice.
                        Did::Later => break None,
                        Did::Sleep(o, wake) => {
                            row.answer = serde_json::to_string(&o).ok();
                            row.wake_ms = Some(wake);
                            break None;
                        }
                    }
                }
            }
        };
        // What this alarm held and asked so far (plan.md V0): the run keeps the most of each.
        run.machine.alarm(t.peak.get(), u64::from(t.sent.get()));
        run.machine.busy(busy.take(self.clock.now_ms()));
        // Stopped now ([`Host::halt`]) while this slice ran: it stays as the halt kept it.
        if self
            .db
            .row(&row.run)?
            .is_some_and(|r| r.status == Status::Stopped)
        {
            self.drop_stage(&row.run).await;
            return Ok(false);
        }
        self.save(&run)?;
        row.updated_ms = self.clock.now_ms();
        // The run's figures as they are now, not as at its last page (plan.md T0).
        let env = self.clock.env();
        let progress = Some((
            run.machine.progress(&env),
            run.machine.timings_now(&env),
            run.machine.scan.clone(),
        ));
        match ended {
            Some(report) => self.finish(row, &report, progress).await.map(|_| true),
            None => {
                let now = row.updated_ms;
                row.unkept = row.unkept.saturating_add(1);
                let due = row.wake_ms.is_some()
                    || self.lost.is_some()
                    || row.unkept >= self.keep_slices
                    || row.kept_ms.is_none_or(|k| now.saturating_sub(k) >= KEEP_MS);
                let kept = due && self.keep(&row.run, Status::Running, progress, None).await;
                if kept {
                    row.kept_ms = Some(now);
                    row.unkept = 0;
                }
                self.db.put_row(&row)?;
                Ok(kept)
            }
        }
    }

    /// Tells `run` of each manifest part of its found already written with the same keys
    /// ([`Host::write`], [`Import::part_there`]).
    fn tell_parts_there(&self, run: &mut Run<Import>) {
        let mine: Vec<PartThere> = {
            let mut there = self.there.borrow_mut();
            let (mine, others) = std::mem::take(&mut *there)
                .into_iter()
                .partition(|(r, ..)| *r == run.run);
            *there = others;
            mine
        };
        for (_, wrote, there) in mine {
            run.machine.part_there(&wrote, &there);
        }
    }

    /// Traces a step (for tests): its index.
    fn traced(&self, step: Value) -> Option<usize> {
        let t = self.trace?;
        let mut t = t.borrow_mut();
        t.push((step, None));
        Some(t.len() - 1)
    }

    /// A run that ended: its status from the report's state.
    async fn finish(
        &self,
        mut row: RunRow,
        report: &Report,
        progress: Option<(Progress, Timings, Option<Scan>)>,
    ) -> Result<(), String> {
        let status = match report.state {
            RunState::Done => Status::Done,
            RunState::Stopped => Status::Stopped,
            _ => Status::Failed,
        };
        row.status = status;
        row.error = report.error.clone();
        self.db.put_row(&row)?;
        self.drop_stage(&row.run).await;
        self.keep(&row.run, status, progress, report.error.clone())
            .await;
        Ok(())
    }

    /// Runs one batch: each effect in turn, each of the import's own measured
    /// (`Import::timed`); the first failure answers for the batch.
    async fn execute(&self, run: &mut Run<Import>, effects: &[Effect], busy: &Busy) -> Did {
        let mut answer = None;
        let mut wake = None;
        for e in effects {
            let done: Result<Option<Answer>, Problems> = match e {
                Effect::Common(Common::Checkpoint) => self.save(run).map(|_| None).map_err(problem),
                Effect::Common(Common::Sleep { ms }) => {
                    let ms = i64::try_from(*ms).unwrap_or(i64::MAX);
                    wake = Some(self.clock.now_ms().saturating_add(ms));
                    Ok(None)
                }
                // The record keeps the run's progress as it is when it is next kept.
                Effect::Common(Common::Progress(_)) => Ok(None),
                Effect::Common(other) => Err(problem(format!(
                    "the Importer does not do {}",
                    other.kind()
                ))),
                Effect::Ask(ask) => {
                    let at = self.clock.now_ms();
                    busy.begin(at);
                    let done = match self.fault.and_then(|f| f(ask)) {
                        Some(p) => Err(p),
                        None => self.ask(&run.machine.job, ask).await,
                    };
                    let now = self.clock.now_ms();
                    busy.end(now);
                    if matches!(&done, Err(p) if is_later(p)) {
                        return Did::Later;
                    }
                    let ms = u64::try_from(now.saturating_sub(at))
                        .unwrap_or(0)
                        .saturating_add(self.carried_of(&run.machine.job.run, ask));
                    let bytes = done.as_ref().map_or(0, |(_, n)| *n);
                    run.machine.timed(self.timed_as(ask, bytes), ms, bytes);
                    self.tell_parts_there(run);
                    done.map(|(a, _)| a)
                }
            };
            match done {
                Ok(Some(a)) => answer = Some(a),
                Ok(None) => {}
                Err(problems) => {
                    return Did::Answer(Outcome::Reply(Reply::Failed { problems }));
                }
            }
        }
        let o = answer.map_or(Outcome::Reply(Reply::Done), Outcome::Answer);
        match wake {
            Some(w) => Did::Sleep(o, w),
            None => Did::Answer(o),
        }
    }

    /// The name an effect of `bytes` is timed under (`Import::timed`): an object of a chunk or
    /// more is read in ranges and written in parts, so its `stage` and `put` are timed apart
    /// from the small ones' round trips (plan.md T4, V0).
    fn timed_as(&self, ask: &Ask, bytes: u64) -> &'static str {
        match ask.name() {
            "stage" if bytes >= self.chunk => "stage_large",
            // And its put, written in parts from the stage (plan.md V0).
            "put" if bytes >= self.chunk => "put_large",
            name => name,
        }
    }

    /// One effect of the window (plan.md V1), started now and awaited with the others: it
    /// waits for its memory (an object waiting holds its slot, not the window), then runs,
    /// measured. Counted among the alarm's effects under way from now until it ends.
    fn fly<'f>(
        &'f self,
        job: &'f JobSpec,
        ask: Ask,
        est: u32,
        deadline: i64,
        t: &'f Together,
        busy: &'f Busy,
    ) -> impl std::future::Future<Output = Flown> + 'f {
        let aboard = t.aboard();
        async move {
            let _aboard = aboard;
            let effect = [Effect::Ask(ask)];
            let (need, key) = self.memory_of(job, &effect);
            let key = key.to_owned();
            let [Effect::Ask(ask)] = effect else {
                unreachable!("one effect of the import's own")
            };
            let large = self.is_large(&ask);
            if large
                && !t
                    .take_large(self.tuned(job).large_at_once, || {
                        self.clock.now_ms() >= deadline
                    })
                    .await
            {
                t.sent_for(est);
                return Flown {
                    ask,
                    done: None,
                    ms: 0,
                };
            }
            if need > 0
                && !t
                    .admit(
                        need,
                        self.budget(),
                        || self.held(&job.run, &key),
                        || self.clock.now_ms() >= deadline,
                    )
                    .await
            {
                if large {
                    t.drop_large();
                }
                t.sent_for(est);
                return Flown {
                    ask,
                    done: None,
                    ms: 0,
                };
            }
            let at = self.clock.now_ms();
            busy.begin(at);
            let done = match self.fault.and_then(|f| f(&ask)) {
                Some(p) => Err(p),
                None => self.ask(job, &ask).await,
            };
            let now = self.clock.now_ms();
            busy.end(now);
            let ms = u64::try_from(now.saturating_sub(at)).unwrap_or(0);
            t.release(need);
            if large {
                t.drop_large();
            }
            t.observe(self.held_all());
            t.sent_for(est);
            // A large object's turn given back (plan.md V6): asked again in the next slice.
            if matches!(&done, Err(p) if is_later(p)) {
                return Flown {
                    ask,
                    done: None,
                    ms,
                };
            }
            let ms = ms.saturating_add(self.carried_of(&job.run, &ask));
            Flown {
                ask,
                done: Some(done),
                ms,
            }
        }
    }

    /// Where `run`'s record is kept: at `shard_key` for a shard, else at `run_key`.
    fn kept_key(&self, run: &str) -> String {
        match self.db.row(run) {
            Ok(Some(r)) => kept_key(&r),
            _ => run_key(run),
        }
    }

    /// Splits a sharded run taken (plan.md T4): checked and admitted as a whole, its shards
    /// kept at `shard_key` from `JobSpec::shards` with their parts of its budget, its row kept
    /// (never stepped), then each shard taken as a run of its own. Refused (`failed`, with
    /// why) when it is not admitted or a shard's run id is another run's.
    async fn split(&self, q: Queued, etag: Option<String>, stop: bool) -> Result<String, String> {
        let parent = q.run.clone();
        if !matches!(q.status.as_str(), "queued" | "stopping") {
            return Ok(format!("run {parent} is {}", q.status));
        }
        if self.db.row(&parent)?.is_some() {
            return Ok(format!("run {parent} is taken"));
        }
        let n = q.job.shard_count();
        let stopping = stop || q.status == Status::Stopping.word();
        let mut admitted = if q.job.run == parent {
            q.job
                .check()
                .into_result(())
                .map_err(|p| format!("the job: {p}"))
                .and_then(|_| self.admit(&q.job))
                .and_then(|_| q.job.shards(n).map_err(|p| p.to_string()))
        } else {
            Err(format!("the job is run {}, kept as {parent}", q.job.run))
        };
        let mut shards: Vec<(Queued, bool)> = Vec::new();
        if let Ok(jobs) = &admitted {
            for (i, job) in (0u32..).zip(jobs.iter().cloned()) {
                let id = job.run.clone();
                let kept = match get_json::<S, Queued>(self.state, &shard_key(&id)).await? {
                    Some((k, _))
                        if k.parent.as_deref() == Some(parent.as_str()) && k.key == q.key =>
                    {
                        Some(k)
                    }
                    Some(_) => {
                        admitted = Err(format!("shard {id} is kept for another run"));
                        break;
                    }
                    None => None,
                };
                let clash = self.state.has(&run_key(&id)).await?
                    || self
                        .db
                        .row(&id)?
                        .is_some_and(|r| r.parent.as_deref() != Some(parent.as_str()));
                if clash {
                    admitted = Err(format!("shard {id} is another run's id"));
                    break;
                }
                let fresh = kept.is_none();
                let s = kept.unwrap_or_else(|| Queued {
                    run: id,
                    job,
                    budget: split_budget(&q.budget, n, i),
                    status: if stopping { "stopping" } else { "queued" }.into(),
                    progress: None,
                    timings: None,
                    updated_ms: None,
                    error: None,
                    parent: Some(parent.clone()),
                    ..q.clone()
                });
                shards.push((s, fresh));
            }
        }
        let mut row = RunRow::running(&parent, self.clock.now_ms());
        row.etag = etag;
        row.shards = n;
        // Each shard in an object of its own (plan.md V3), when the space has them.
        row.apart = self.objects.is_some() && !self.shard_object();
        if let Err(why) = admitted {
            row.status = Status::Failed;
            row.error = Some(why.clone());
            self.db.put_row(&row)?;
            self.keep(&parent, Status::Failed, None, Some(why.clone()))
                .await;
            return Ok(format!("run {parent} refused: {why}"));
        }
        for (s, fresh) in &shards {
            if *fresh {
                put_json(self.state, &shard_key(&s.run), s).await?;
            }
        }
        self.db.put_row(&row)?;
        self.keep(&parent, Status::Running, None, None).await;
        for (s, _) in shards {
            if row.apart {
                self.order(&s.run, "/start").await;
                continue;
            }
            let said = self.take_one(s, None, stopping).await?;
            crate::log(&format!("import: {said}"));
        }
        self.refresh(&parent).await;
        Ok(format!("run {parent} taken as {n} shards"))
    }

    /// Whether shard `q` is its approved parent's (plan.md T4): the parent is kept at
    /// `run_key`, approved under the same approval and order, of as many shards, and the
    /// shard's job and budget are exactly what the parent's `shards()` and budget give for its
    /// index; and the parent's job is one this space may run. A shard field is never taken on
    /// trust.
    pub async fn admit_shard(&self, q: &Queued) -> Result<(), String> {
        let Some(s) = &q.job.shard else {
            return Err("not a shard".into());
        };
        let Some((p, _)) = get_json::<S, Queued>(self.state, &run_key(&s.parent)).await? else {
            return Err(format!("its run {} is not kept", s.parent));
        };
        if p.parent.is_some() || p.run != s.parent || p.job.run != s.parent {
            return Err(format!("{} is not an approved run", s.parent));
        }
        if q.parent.as_deref().is_some_and(|x| x != s.parent) {
            return Err(format!(
                "it is kept as a shard of another run than {}",
                s.parent
            ));
        }
        if (p.approval.as_str(), p.key.as_str(), p.subject.as_str())
            != (q.approval.as_str(), q.key.as_str(), q.subject.as_str())
        {
            return Err(format!("it was not approved with run {}", s.parent));
        }
        let n = p.job.shard_count();
        if n != s.count || n <= 1 {
            return Err(format!("run {} is not of {} shards", s.parent, s.count));
        }
        let jobs = p.job.shards(n).map_err(|e| e.to_string())?;
        if jobs.get(s.index as usize) != Some(&q.job) {
            return Err(format!(
                "its job is not shard {} of run {}'s approved job",
                s.index, s.parent
            ));
        }
        if q.budget != split_budget(&p.budget, n, s.index) {
            return Err(format!(
                "its budget is not its part of run {}'s approved budget",
                s.parent
            ));
        }
        self.admit(&p.job)
    }

    /// Asks every shard of sharded run `row` to stop after the object in hand: marked so in
    /// the Importer and in its record (`stopping`); one not yet taken is taken to stop.
    async fn stop_shards(&self, row: &RunRow) -> Result<(), String> {
        let now = self.clock.now_ms();
        for shard in shard_ids(&row.run, row.shards) {
            if let Some(r) = self.db.row(&shard)?
                && r.status == Status::Running
            {
                self.db.ask_stop(&shard)?;
            }
            let r = update(self.state, &shard_key(&shard), |q: &mut Queued| {
                if !Status::from_word(&q.status).is_some_and(Status::stoppable) {
                    return Ok(false);
                }
                q.status = Status::Stopping.word().to_owned();
                q.stop_asked_ms = Some(now);
                Ok(true)
            })
            .await;
            if let Err(e) = r {
                crate::log(&format!("import {shard}: its stop was not kept: {e}"));
            }
            if row.apart {
                self.order(&shard, "/stop").await;
            }
        }
        Ok(())
    }

    /// Keeps sharded run `parent`'s row and record as its shards are together (plan.md T4):
    /// running while any shard is queued, running or stopping; else idle, stopped, failed or
    /// done, the first of those any shard is in (abandoned only when every shard is); the
    /// objects decided and the timings summed, and the first shard's error. A parent the
    /// owner abandoned stays so. Logged when it is not kept: the next alarm that keeps a
    /// shard's record sums them again.
    pub async fn refresh(&self, parent: &str) {
        if let Err(e) = self.refresh_or(parent, false).await {
            crate::log(&format!("import {parent}: its shards were not summed: {e}"));
        }
    }

    /// With `watch`, each shard stepping in an object of its own (plan.md V3) is told again
    /// what its record says (`/start` while queued, `/stop` while stopping) or woken while it
    /// runs (`/wake`): an order lost is not lost, and an alarm lost is set again.
    async fn refresh_or(&self, parent: &str, watch: bool) -> Result<(), String> {
        let Some(mut row) = self.db.row(parent)? else {
            return Ok(());
        };
        if row.shards <= 1 {
            return Ok(());
        }
        let now = self.clock.now_ms();
        let mut statuses = Vec::new();
        let mut done = 0u64;
        let mut timings: Option<Timings> = None;
        let mut error = None;
        // Each shard's record as this alarm kept it, else read: all at once (plan.md V5).
        let ids = shard_ids(parent, row.shards);
        let records = futures_util::future::join_all(ids.iter().map(|shard| async move {
            let cached = self
                .kept
                .borrow()
                .as_ref()
                .and_then(|k| k.get(shard).cloned());
            match cached {
                Some(q) => Ok(Some(q)),
                None => get_json::<S, Queued>(self.state, &shard_key(shard))
                    .await
                    .map(|got| got.map(|(q, _)| q)),
            }
        }))
        .await;
        for (shard, kept) in ids.into_iter().zip(records) {
            let kept = kept?;
            let in_db = self.db.row(&shard)?.map(|r| r.status);
            // A shard stepping apart: as its record says (plan.md V3).
            let recorded = kept.as_ref().and_then(|q| Status::from_word(&q.status));
            let status = match &kept {
                Some(q) if q.status == Status::Abandoned.word() => Status::Abandoned,
                _ => in_db.or(recorded).unwrap_or(Status::Queued),
            };
            if watch && row.apart {
                // 0.21.11: a running shard whose record has stood still for [`STALE_MS`] is
                // poked: its alarm set for now whatever is set, and its record kept again
                // from its row if that has ended.
                let stale = kept
                    .as_ref()
                    .and_then(|q| q.updated_ms)
                    .is_some_and(|at| now.saturating_sub(at) >= STALE_MS);
                let path = match status {
                    Status::Queued => Some("/start"),
                    Status::Stopping => Some("/stop"),
                    Status::Running if stale => Some("/poke"),
                    Status::Running => Some("/wake"),
                    _ => None,
                };
                if let Some(path) = path {
                    self.order(&shard, path).await;
                }
            }
            statuses.push(status);
            if let Some(q) = kept {
                done += q.progress.as_ref().map_or(0, |p| p.done);
                if let Some(t) = &q.timings {
                    timings.get_or_insert_with(Timings::default).sum(t);
                }
                if error.is_none()
                    && let Some(e) = q.error
                {
                    error = Some(format!("shard {shard}: {e}"));
                }
            }
        }
        if let Some(t) = timings.as_mut() {
            t.objects_per_s = pigeon_buckets_hydrate::steady(t.objects_per_s);
            t.bytes_per_s = pigeon_buckets_hydrate::steady(t.bytes_per_s);
        }
        let status = together_status(&statuses);
        if row.status != Status::Abandoned {
            row.status = status;
        }
        row.error = error.clone();
        row.updated_ms = now;
        self.db.put_row(&row)?;
        let progress = Progress {
            unit: "objects".into(),
            done,
            total: None,
            label: pigeon_kit::env::format_time(now),
        };
        update(self.state, &run_key(parent), |q: &mut Queued| {
            let kept = q.status.as_str();
            if kept != Status::Abandoned.word()
                && !(status == Status::Running && kept == Status::Stopping.word())
            {
                q.status = status.word().to_owned();
            }
            q.progress = Some(progress.clone());
            q.timings = timings.clone().filter(|t| !t.is_empty());
            q.updated_ms = Some(now);
            q.error = error.clone();
            Ok(true)
        })
        .await?;
        Ok(())
    }

    /// The bytes `run` holds in the isolate for the object at `key` (the object or a member,
    /// and the zip it walks), and the bytes held for every other object, of any run.
    fn held(&self, run: &str, key: &str) -> (u64, u64) {
        self.scratch
            .borrow()
            .iter()
            .fold((0, 0), |(own, others), (k, v)| {
                let n = in_memory(v);
                if held_object(run, k) == Some(key) {
                    (own + n, others)
                } else {
                    (own, others + n)
                }
            })
    }

    /// The bytes every run holds in the isolate.
    fn held_all(&self) -> u64 {
        self.scratch.borrow().values().map(in_memory).sum()
    }

    /// The bytes a batch will hold beside what its object holds (plan.md T4, V2): an object's
    /// listed size, or for one of [`Host::chunk`] or more two chunks or two of its parts
    /// ([`Host::part_of`]), whichever is more: its first read is a whole chunk, cut into parts
    /// while the next range is read, and the isolate copies each body between JavaScript and
    /// WebAssembly besides (0.12.1 counted two 8 MiB parts, held four such objects at once
    /// under 64 MiB, and the isolate ran out of memory live: 0.12.2 counts as 0.10.0 did,
    /// two at once, which ran for hours); a member's
    /// size, at most two chunks; a zip not held, a chunk; a `put` of an object of a chunk or
    /// more, two of its parts. What the run held of objects no longer in hand is let go of
    /// before ([`Host::release`]), so it never waits on itself. Answers the bytes and the
    /// source key they are for.
    fn memory_of<'e>(&self, job: &JobSpec, effects: &'e [Effect]) -> (u64, &'e str) {
        let run = &job.run;
        let two = self.chunk.saturating_mul(2);
        let parts = |size: u64| (self.part_of)(size).saturating_mul(2).max(two);
        for e in effects {
            let Effect::Ask(ask) = e else {
                continue;
            };
            match ask {
                Ask::Stage {
                    key,
                    size,
                    member: None,
                    ..
                } => {
                    let need = if *size >= self.chunk {
                        parts(*size)
                    } else {
                        (*size).max(1)
                    };
                    return (need, key);
                }
                Ask::Stage {
                    key,
                    size,
                    member: Some(_),
                    ..
                } => return ((*size).min(two).max(1), key),
                // A zip read by ranges (plan.md X): one page of its directory (its names'
                // hashes besides, a few bytes each) ...
                Ask::Directory { zip, .. } => return (zips::PAGE_BYTES * 2, &zip.from),
                // ... or one member: one read and, held whole, the member; else one part in
                // hand and one going up.
                Ask::StageMember { zip, size, .. } => {
                    let held = if *size < self.chunk {
                        *size
                    } else {
                        (self.part_of)(*size).saturating_mul(2)
                    };
                    return (held.saturating_add(MEMBER_READ), &zip.from);
                }
                Ask::Open { from, .. } => {
                    let scratch = self.scratch.borrow();
                    let held = [held_key(run, from), zip_slot(run, from)]
                        .iter()
                        .any(|k| scratch.get(k).is_some_and(|s| s.from() == from));
                    return (if held { 0 } else { self.chunk }, from);
                }
                // An imported bucket's is piped (plan.md S2): none held.
                Ask::Put { from, .. } if matches!(job.source, SourceSpec::R2(_)) => {
                    return (0, from);
                }
                Ask::Put { from, size, .. } if *size >= self.chunk => return (parts(*size), from),
                _ => {}
            }
        }
        (0, "")
    }

    /// Whether `ask` stages or puts an object of [`Host::chunk`] or more: one of
    /// [`Host::large_at_once`] at a time (0.13.2).
    fn is_large(&self, ask: &Ask) -> bool {
        match ask {
            Ask::Stage {
                size, member: None, ..
            }
            | Ask::StageMember { size, .. }
            | Ask::Put { size, .. } => *size >= self.chunk,
            _ => false,
        }
    }

    /// At most how many subrequests a batch makes (plan.md T4): one for a listing, a `HEAD`
    /// or a run file; two for a manifest part; an object's ranged reads (and, staged, each
    /// part's upload, its start and end); a put's writes and checks (an object of a chunk or
    /// more: its stage read and each part uploaded, and its stage read again from the source
    /// if the isolate lost it). Parts are the object's own ([`Host::part_of`], plan.md V2).
    /// The index is SQLite: none.
    pub fn subrequests_of(&self, job: &JobSpec, effects: &[Effect]) -> u32 {
        // One turn's parts at most (plan.md V6).
        let turn = |n: u64| {
            u32::try_from(n.min(self.parts_per_turn).saturating_add(1)).unwrap_or(u32::MAX)
        };
        let parts = |size: u64| turn(size / (self.part_of)(size).max(1));
        let r2 = matches!(job.source, SourceSpec::R2(_));
        effects
            .iter()
            .map(|e| match e {
                Effect::Common(_) => 0,
                Effect::Ask(ask) => match ask {
                    Ask::List { .. } | Ask::Head { .. } | Ask::Record { .. } => 1,
                    // One listing of each named key looked for (0.22.1).
                    Ask::Probe { keys, .. } => u32::try_from(keys.len()).unwrap_or(u32::MAX),
                    Ask::Lookup { .. } => 0,
                    Ask::Write { .. } | Ask::Open { .. } => 2,
                    Ask::Stage {
                        member: Some(_), ..
                    } => 2,
                    Ask::Stage { size, .. } if *size < self.chunk => 1,
                    Ask::Stage { size, .. } if job.dry_run || r2 => parts(*size).saturating_add(1),
                    Ask::Stage { size, .. } => parts(*size).saturating_mul(2).saturating_add(4),
                    // Its tail, and its directory a page at a time (plan.md X): a directory of
                    // about a hundred bytes an entry, an entry for each MiB of the zip at most
                    // for most zips.
                    Ask::Directory { at: None, zip } => {
                        u32::try_from(4 + zip.size / (1 << 30)).unwrap_or(u32::MAX)
                    }
                    Ask::Directory { .. } => 2,
                    // Its header, its reads, and staged in parts their uploads.
                    Ask::StageMember { spot, size, .. } => {
                        // Not given back between turns: a member is read whole in one.
                        let reads =
                            u32::try_from(spot.compressed / MEMBER_READ + 1).unwrap_or(u32::MAX);
                        if *size < self.chunk || job.dry_run {
                            reads.saturating_add(1)
                        } else {
                            let parts = size / (self.part_of)(*size).max(1) + 1;
                            let parts = u32::try_from(parts).unwrap_or(u32::MAX);
                            reads.saturating_add(parts).saturating_add(3)
                        }
                    }
                    Ask::Put { size, .. } if *size < self.chunk => 4,
                    Ask::Put { size, .. } if r2 && *size <= self.pipe_whole_max => 4,
                    Ask::Put { size, .. } if r2 => turn(size / self.pipe_part.max(1))
                        .saturating_mul(2)
                        .saturating_add(6),
                    Ask::Put { size, .. } => parts(*size).saturating_mul(3).saturating_add(6),
                },
            })
            .fold(0u32, u32::saturating_add)
    }

    /// The space's object, when this one steps a shard apart (plan.md V3).
    fn space_object(&self) -> Option<&'a O> {
        self.objects.filter(|_| self.shard_object())
    }

    /// The source `src`, with the key that reads it.
    fn s3(&self, src: &pigeon_buckets_s3::Source) -> S3<'_, F> {
        let (keys, missing) = match self.restore_of(src) {
            Some(r) => (r.keys.as_ref(), r.missing.as_str()),
            None => (self.keys, self.missing),
        };
        S3 {
            fetch: self.fetch,
            keys,
            missing,
        }
    }

    /// Does `ask`: its answer, and its bytes as its timing counts them.
    async fn ask(&self, job: &JobSpec, ask: &Ask) -> Result<(Option<Answer>, u64), Problems> {
        let run = &job.run;
        match ask {
            Ask::List {
                account,
                bucket,
                prefix,
                after,
                token,
                max_keys,
            } => {
                let src = match self.src(job)? {
                    Src::S3(s) => s,
                    Src::R2(s) => {
                        if (account, bucket, prefix) != (&s.account, &s.bucket, &s.prefix) {
                            return Err(problem("a listing of another source than the job's"));
                        }
                        let (objects, next) = self
                            .imported()?
                            .list(
                                bucket,
                                prefix,
                                after.as_deref(),
                                token.as_deref(),
                                *max_keys,
                            )
                            .await
                            .map_err(problem)?;
                        // Its bytes as a listing's: about its keys and ETags.
                        let read = objects
                            .iter()
                            .map(|o: &pigeon_buckets::Object| {
                                (o.key.len() + o.etag.len() + 64) as u64
                            })
                            .sum();
                        return Ok((Some(Answer::Listed { objects, next }), read));
                    }
                };
                if (account, bucket, prefix) != (&src.account, &src.bucket, &src.prefix) {
                    return Err(problem("a listing of another source than the job's"));
                }
                let (objects, next, read) = self
                    .s3(src)
                    .list(
                        &self.clock.env(),
                        src,
                        after.as_deref(),
                        token.as_deref(),
                        *max_keys,
                    )
                    .await?;
                Ok((Some(Answer::Listed { objects, next }), read))
            }
            Ask::Probe {
                account,
                bucket,
                keys,
            } => {
                let (a, b) = job.source.account_bucket();
                if (account.as_str(), bucket.as_str()) != (a, b) {
                    return Err(problem("a look at another source than the job's"));
                }
                if let Some(k) = keys.iter().find(|k| !k.starts_with(job.source.prefix())) {
                    return Err(problem(format!("{k} is not under the source's prefix")));
                }
                // Each named key looked for by a listing of one under it: the key itself is
                // the first, if it is there (0.22.1).
                let mut objects = Vec::new();
                let mut read = 0u64;
                for k in keys {
                    let got: Vec<pigeon_buckets::Object> = match self.src(job)? {
                        Src::S3(s) => {
                            let (o, _, n) = self
                                .s3(s)
                                .list_at(&self.clock.env(), s, k, None, None, 1)
                                .await?;
                            read += n;
                            o
                        }
                        Src::R2(s) => {
                            let (o, _) = self
                                .imported()?
                                .list(&s.bucket, k, None, None, 1)
                                .await
                                .map_err(problem)?;
                            read += (k.len() + 64) as u64;
                            o
                        }
                    };
                    objects.extend(got.into_iter().filter(|o| &o.key == k).take(1));
                }
                Ok((Some(Answer::Probed { objects }), read))
            }
            Ask::Lookup {
                account,
                bucket,
                keys,
            } => {
                // A shard's object reads the space's index (plan.md V3).
                if let Some(o) = self.space_object() {
                    let asked = json!({ "account": account, "bucket": bucket, "keys": keys });
                    let v = o.space("/lookup", &asked).await.map_err(problem)?;
                    let known = serde_json::from_value(v).map_err(|e| problem(e.to_string()))?;
                    return Ok((Some(Answer::Known { known }), 0));
                }
                let mut known = BTreeMap::new();
                for batch in keys.chunks(LOOKUP_BATCH) {
                    known.extend(self.db.lookup(account, bucket, batch).map_err(problem)?);
                }
                Ok((Some(Answer::Known { known }), 0))
            }
            Ask::Stage {
                key,
                size,
                fingerprint,
                member: None,
                ..
            } => {
                let metrics = self
                    .stage(job, key, *size, *fingerprint, self.clock.now_ms())
                    .await?;
                let read = metrics.size;
                Ok((Some(Answer::Staged { metrics }), read))
            }
            Ask::Stage {
                key,
                size,
                fingerprint,
                member: Some(m),
                ..
            } => {
                let metrics = self
                    .stage_member(job, key, m.index, *size, *fingerprint)
                    .await?;
                let read = metrics.size;
                Ok((Some(Answer::Staged { metrics }), read))
            }
            Ask::Open { from, sha256 } => {
                let dir = self.open(job, from, sha256).await?;
                let entries = dir.raws();
                Ok((
                    Some(Answer::Directory {
                        entries,
                        hides: dir.hides,
                        mimetype: dir.mimetype,
                    }),
                    0,
                ))
            }
            Ask::Directory { zip, at: None } => {
                let (answer, read) = self.summed(job, zip).await?;
                Ok((Some(answer), read))
            }
            Ask::Directory { zip, at: Some(at) } => {
                let (answer, read) = self.page(job, zip, at).await?;
                Ok((Some(answer), read))
            }
            Ask::StageMember {
                zip,
                chain,
                spot,
                size,
                fingerprint,
                ..
            } => {
                let metrics = self
                    .stage_ranged(job, zip, chain, spot, *size, *fingerprint)
                    .await?;
                let read = metrics.size;
                Ok((Some(Answer::Staged { metrics }), read))
            }
            Ask::Head { key } => {
                let head = self.content.head(key).await.map_err(problem)?;
                Ok((Some(Answer::Head { head }), 0))
            }
            Ask::Put {
                from,
                key,
                size,
                sha256,
                blake3,
                member,
                ranged,
                ..
            } => {
                let quarantine = format!("{}{run}/", pigeon_content::QUARANTINE);
                if !key.starts_with(pigeon_content::BLOBS) && !key.starts_with(&quarantine) {
                    return Err(problem(format!(
                        "{key} is not a blob or this run's quarantine"
                    )));
                }
                let from = match (ranged, member) {
                    (Some(r), _) => Held::Ranged(r),
                    (None, Some(i)) => Held::Member(from, *i),
                    (None, None) => Held::Object(from),
                };
                self.put(job, from, key, *size, sha256, blake3.as_deref())
                    .await
                    .map(|_| (None, *size))
            }
            Ask::Write { key, body } => {
                if !key.starts_with(&pigeon_content_manifest::run_prefix(run)) {
                    return Err(problem(format!("{key} is not this run's")));
                }
                self.write(job, key, body)
                    .await
                    .map(|_| (None, body.len() as u64))
            }
            Ask::Record { key, value, .. } => {
                if !key.starts_with(&pigeon_content_manifest::run_prefix(run)) {
                    return Err(problem(format!("{key} is not this run's")));
                }
                let bytes = serde_json::to_vec(value).map_err(|e| problem(e.to_string()))?;
                let n = bytes.len() as u64;
                self.content
                    .put(key, bytes, "application/json")
                    .await
                    .map_err(problem)?;
                Ok((None, n))
            }
        }
    }

    /// Lets go of everything `run` holds: its objects in memory, their stages in the content
    /// bucket, and the zips it walks.
    async fn drop_stage(&self, run: &str) {
        self.let_go(run, |_| true).await;
    }

    /// Lets go of what `run` holds of objects no longer in hand (plan.md V1: the machine's
    /// [`Import::holding`]), after each of its steps: an object decided without a write, or
    /// written, and the zip of a walk that is over.
    async fn release(&self, run: &str, holding: &BTreeSet<String>) {
        self.let_go(run, |key| !holding.contains(key)).await;
    }

    /// Lets go of what `run` holds of the source keys `which` picks, and of their stages.
    async fn let_go(&self, run: &str, which: impl Fn(&str) -> bool) {
        let gone: Vec<Staged> = {
            let mut scratch = self.scratch.borrow_mut();
            let keys: Vec<String> = scratch
                .keys()
                .filter(|k| held_object(run, k).is_some_and(&which))
                .cloned()
                .collect();
            keys.iter().filter_map(|k| scratch.remove(k)).collect()
        };
        for held in gone {
            self.drop_staged(run, held).await;
        }
        // And what large objects' stages and puts had done so far (plan.md V6).
        let slots = self.db.partials(run).unwrap_or_else(|e| {
            crate::log(&format!("import {run}: {e}"));
            Vec::new()
        });
        for slot in slots {
            if which(slot.split('\0').next().unwrap_or(&slot)) {
                self.forget(run, &slot).await;
            }
        }
    }

    /// Lets go of one entry `name` of `run` (and its stage).
    async fn drop_entry(&self, run: &str, name: &str) {
        let held = self.scratch.borrow_mut().remove(name);
        if let Some(h) = held {
            self.drop_staged(run, h).await;
        }
    }

    /// Deletes the stage of what was held, if it was staged in parts.
    async fn drop_staged(&self, run: &str, held: Staged) {
        if let Staged::Parts { key, .. } = held
            && let Err(e) = self.content.delete(&key).await
        {
            crate::log(&format!("import {run}: stage not deleted: {e}"));
        }
    }

    /// What `job` reads its objects from: an S3 bucket, or an imported bucket (plan.md S2).
    fn src<'j>(&self, job: &'j JobSpec) -> Result<Src<'j>, Problems> {
        match &job.source {
            SourceSpec::S3(s) => Ok(Src::S3(s)),
            SourceSpec::R2(s) => Ok(Src::R2(s)),
            SourceSpec::Local { .. } => Err(problem("a hosted import reads a bucket")),
        }
    }

    /// The space's imported buckets, or why there are none.
    fn imported(&self) -> Result<&'a I, Problems> {
        self.imported
            .ok_or_else(|| problem("the Worker binds no imported bucket"))
    }

    /// `want` bytes of `key` from `at` (fewer at its end, none past it), and, from an imported
    /// bucket, the ETag read (held to `etag` when given: an object changed since is refused).
    /// With `again`, a failed read is tried again in place, up to [`RANGE_RETRIES`] times,
    /// paused as the machine pauses a failed effect (0.13.3), unless the turn that `began` is
    /// past [`Host::stage_max_ms`].
    #[allow(clippy::too_many_arguments)]
    async fn read_range(
        &self,
        src: &Src<'_>,
        key: &str,
        etag: Option<&str>,
        at: u64,
        want: u64,
        began: i64,
        again: bool,
    ) -> Result<(Vec<u8>, Option<String>), Problems> {
        if want == 0 {
            return Ok((Vec::new(), etag.map(str::to_owned)));
        }
        let env = self.clock.env();
        let mut tries = 0;
        loop {
            let got = match src {
                Src::S3(s) => self
                    .s3(s)
                    .read(&env, s, key, at, want)
                    .await
                    .map(|b| (b.unwrap_or_default(), None)),
                Src::R2(s) => match self.imported() {
                    Ok(i) => i
                        .read(&s.bucket, key, etag, at, want)
                        .await
                        .map(|g| match g {
                            Some((b, e)) => (b, Some(e)),
                            None => (Vec::new(), etag.map(str::to_owned)),
                        })
                        .map_err(problem),
                    Err(p) => Err(p),
                },
            };
            match got {
                Ok(g) => return Ok(g),
                Err(p)
                    if again
                        && tries < RANGE_RETRIES
                        && !self.late(began)
                        && pigeon_buckets_s3::throttled(&p).is_none() =>
                {
                    let pauses = pigeon_buckets_hydrate::BACKOFF_MS;
                    let ms = pauses[tries.min(pauses.len() - 1)];
                    crate::log(&format!(
                        "import: a range of {key} at {at} is read again in {ms} ms: {p}"
                    ));
                    self.fetch.pause(ms).await;
                    tries += 1;
                }
                Err(p) => return Err(p),
            }
        }
    }

    /// What `run`'s stage or put at `slot` has done so far (plan.md V6).
    fn partial(&self, run: &str, slot: &str) -> Result<Option<Partial>, Problems> {
        let Some(text) = self.db.partial(run, slot).map_err(problem)? else {
            return Ok(None);
        };
        match serde_json::from_str(&text) {
            Ok(p) => Ok(Some(p)),
            Err(e) => {
                // One that does not read is started again.
                crate::log(&format!("import {run}: a partial does not read: {e}"));
                Ok(None)
            }
        }
    }

    fn put_partial(&self, run: &str, slot: &str, p: &Partial) -> Result<(), Problems> {
        let text = serde_json::to_string(p).map_err(|e| problem(e.to_string()))?;
        self.db.put_partial(run, slot, Some(&text)).map_err(problem)
    }

    /// Forgets what `run` had done at `slot`: its multipart upload aborted, its stage deleted.
    async fn forget(&self, run: &str, slot: &str) {
        let gone = match self.partial(run, slot) {
            Ok(Some(Partial::Stage {
                stage: Some((key, upload)),
                ..
            }))
            | Ok(Some(Partial::Put { key, upload, .. })) => {
                self.content.abort_multipart(&key, &upload).await
            }
            Ok(Some(Partial::Staged {
                stage: Some(key), ..
            })) => self.content.delete(&key).await,
            _ => Ok(()),
        };
        if let Err(e) = gone {
            crate::log(&format!(
                "import {run}: a stage or upload was not let go of: {e}"
            ));
        }
        if let Err(e) = self.db.put_partial(run, slot, None) {
            crate::log(&format!("import {run}: {e}"));
        }
    }

    /// Keeps the time earlier turns of the object at `slot` took, for its timing.
    fn carry(&self, slot: &str, ms: u64) {
        if ms > 0 {
            self.carried.borrow_mut().insert(slot.to_owned(), ms);
        }
    }

    /// The time earlier turns of `ask`'s object took (plan.md V6), given once.
    fn carried_of(&self, run: &str, ask: &Ask) -> u64 {
        let key = match ask {
            Ask::Stage {
                key, member: None, ..
            } => key,
            Ask::Put {
                from, member: None, ..
            } => from,
            _ => return 0,
        };
        self.carried
            .borrow_mut()
            .remove(&held_key(run, key))
            .unwrap_or(0)
    }

    /// Whether a large object's turn that `began`, `parts` parts in, gives the slice back
    /// (plan.md V6): at [`Host::parts_per_turn`], at its run's slice end, or past
    /// [`Host::stage_max_ms`]. A turn does one part at least.
    fn turn_over(&self, job: &JobSpec, parts: u64, began: i64) -> bool {
        let end = self
            .slice_began
            .get()
            .saturating_add(self.tuned(job).slice_ms);
        parts >= 1
            && (parts >= self.parts_per_turn || self.clock.now_ms() >= end || self.late(began))
    }

    /// Reads `key` from the source and hashes it (SHA-256 and BLAKE3): in memory up to
    /// [`Host::chunk`], else in parts of [`Host::part_of`] `size` (its listed size: so the
    /// parts are the same whenever it is staged again), into a multipart upload at its
    /// [`stage_key`] ([`Host::stage_on`]). With `print`, a text held in memory gets its
    /// SimHash too (one staged in parts does not: it is never held whole).
    ///
    /// A large object goes on across turns and alarms (plan.md V6): what it has done is kept
    /// after each part, and a stage asked again goes on from there; one read and hashed
    /// already is taken as it is, without reading the source again.
    ///
    /// A dry run reads a larger object in ranges and hashes it without staging it
    /// ([`Staged::Read`]): it never puts or opens one, and the metrics are the same, so the
    /// machine answers as it would have, and nothing is written under [`STAGE`]. An imported
    /// bucket's larger object is not staged either ([`Staged::Bound`]): its put pipes the
    /// source (plan.md S2).
    async fn stage(
        &self,
        job: &JobSpec,
        key: &str,
        size: u64,
        print: bool,
        began: i64,
    ) -> Result<Metrics, Problems> {
        let run = &job.run;
        let slot = held_key(run, key);
        let src = self.src(job)?;
        match self.partial(run, key)? {
            Some(Partial::Staged {
                stage,
                etag,
                metrics,
                ..
            }) => {
                let held = staged_from(key, stage, etag, metrics.clone());
                self.scratch.borrow_mut().insert(slot, held);
                return Ok(metrics);
            }
            Some(p @ Partial::Stage { .. }) => {
                return self.stage_on(job, &src, key, p, Vec::new(), began).await;
            }
            Some(Partial::Put { .. }) | None => {}
        }
        self.drop_entry(run, &slot).await;
        let (first, etag) = self
            .read_range(&src, key, None, 0, self.chunk, began, false)
            .await?;
        let (mime, kind) = sniff(&first[..first.len().min(pigeon_content::SNIFF_BYTES)]);
        if (first.len() as u64) < self.chunk {
            let mut hasher = Hashes::default();
            hasher.update(&first);
            let mut metrics = hasher.metrics(first.len() as u64, mime, kind);
            if print {
                metrics.simhash = fingerprint(kind, &first);
            }
            self.scratch.borrow_mut().insert(
                slot,
                Staged::Memory {
                    from: key.to_owned(),
                    bytes: first,
                    metrics: metrics.clone(),
                },
            );
            return Ok(metrics);
        }
        let part = (self.part_of)(size).max(1);
        let stage = if job.dry_run || matches!(src, Src::R2(_)) {
            None
        } else {
            let at = stage_key(run, key);
            let upload = self
                .content
                .start_multipart(&at, "application/octet-stream", None, None)
                .await
                .map_err(problem)?;
            Some((at, upload))
        };
        let (sha256, blake3) = Hashes::default().states();
        let p = Partial::Stage {
            part,
            offset: 0,
            stage,
            sha256,
            blake3,
            mime,
            kind,
            etag,
            ms: 0,
        };
        self.put_partial(run, key, &p)?;
        self.stage_on(job, &src, key, p, first, began).await
    }

    /// Goes on with stage `p` of `key` (plan.md V6): reads from its offset (after `held`, read
    /// already) in parts of its part size, the last shorter, each part hashed then uploaded
    /// while the range that makes up the next is read (plan.md T3: two parts in hand at most);
    /// without a stage (a dry run, an imported bucket) dropped once hashed. A read shorter than
    /// asked is the object's last. What it has done is kept after each part: the offset, the
    /// hashes' midstates over exactly the bytes before it, and the part's etag
    /// (`Db::put_part`). At [`Host::turn_over`] it gives the slice back ([`LATER`]); the
    /// bytes read past its offset are read again in its next turn. A failure keeps what it
    /// had done: the machine's try again goes on from there.
    async fn stage_on(
        &self,
        job: &JobSpec,
        src: &Src<'_>,
        key: &str,
        p: Partial,
        mut held: Vec<u8>,
        began: i64,
    ) -> Result<Metrics, Problems> {
        let Partial::Stage {
            part,
            mut offset,
            stage,
            sha256,
            blake3,
            mime,
            kind,
            etag,
            ms: earlier,
        } = p
        else {
            return Err(problem("not a stage under way"));
        };
        let run = &job.run;
        let part = part.max(1);
        let mut hasher = Hashes::restore(&sha256, &blake3)?;
        let mut number = u16::try_from(offset / part)
            .map_err(|_| problem(format!("more than {PARTS_MAX} parts")))?;
        let mut read = offset + held.len() as u64;
        let mut more = true;
        let mut turn = 0u64;
        let done = loop {
            // A part larger than what is held: filled before it goes up.
            while more && (held.len() as u64) < part {
                let want = part - held.len() as u64;
                let (b, _) = self
                    .read_range(src, key, etag.as_deref(), read, want, began, true)
                    .await?;
                read += b.len() as u64;
                more = b.len() as u64 == want;
                if b.is_empty() {
                    break;
                }
                held.extend_from_slice(&b);
            }
            if held.is_empty() {
                break true;
            }
            let rest = match usize::try_from(part) {
                Ok(n) if held.len() > n => {
                    let rest = held.split_off(n);
                    held.shrink_to_fit();
                    rest
                }
                _ => Vec::new(),
            };
            let body = std::mem::replace(&mut held, rest);
            number = number
                .checked_add(1)
                .filter(|n| u64::from(*n) <= PARTS_MAX)
                .ok_or_else(|| problem(format!("more than {PARTS_MAX} parts")))?;
            hasher.update(&body);
            let n = body.len() as u64;
            turn += 1;
            let over = (more || !held.is_empty()) && self.turn_over(job, turn, began);
            let want = if more && !over {
                part.saturating_sub(held.len() as u64)
            } else {
                0
            };
            let next = self.read_range(src, key, etag.as_deref(), read, want, began, true);
            let next = match &stage {
                Some((at, upload)) => {
                    let (sent, next) =
                        join(self.content.upload_part(at, upload, number, body), next).await;
                    let e = sent.map_err(problem)?;
                    self.db.put_part(run, key, number, &e).map_err(problem)?;
                    next?
                }
                None => {
                    drop(body);
                    next.await?
                }
            };
            offset += n;
            let (sha256, blake3) = hasher.states();
            let spent = u64::try_from(self.clock.now_ms().saturating_sub(began)).unwrap_or(0);
            self.put_partial(
                run,
                key,
                &Partial::Stage {
                    part,
                    offset,
                    stage: stage.clone(),
                    sha256,
                    blake3,
                    mime: mime.clone(),
                    kind,
                    etag: etag.clone(),
                    ms: earlier.saturating_add(spent),
                },
            )?;
            if over {
                break false;
            }
            if want > 0 {
                let (b, _) = next;
                read += b.len() as u64;
                more = b.len() as u64 == want;
                held.extend_from_slice(&b);
            }
        };
        if !done {
            return Err(later());
        }
        if let Some((at, upload)) = &stage {
            let parts = self.db.parts(run, key).map_err(problem)?;
            self.content
                .complete_multipart(at, upload, parts)
                .await
                .map_err(problem)?;
        }
        let metrics = hasher.metrics(offset, mime, kind);
        let stage = stage.map(|(at, _)| at);
        self.put_partial(
            run,
            key,
            &Partial::Staged {
                stage: stage.clone(),
                etag: etag.clone(),
                metrics: metrics.clone(),
                ms: earlier,
            },
        )?;
        let slot = held_key(run, key);
        self.carry(&slot, earlier);
        let held = staged_from(key, stage, etag, metrics.clone());
        self.scratch.borrow_mut().insert(slot, held);
        Ok(metrics)
    }

    /// Whether an object's turn that began at `began` is past [`Host::stage_max_ms`].
    fn late(&self, began: i64) -> bool {
        self.clock.now_ms().saturating_sub(began) >= self.stage_max_ms
    }

    /// The object or member run `job` holds for `from`, staged again from the source when
    /// the isolate lost it (an object of `size` bytes, so in the same parts); refused when
    /// the source's bytes are not the ones decided on. A zip being walked is held at its
    /// [`zip_slot`].
    async fn staged(
        &self,
        job: &JobSpec,
        from: Held<'_>,
        size: u64,
        sha256: &str,
        began: i64,
    ) -> Result<Staged, Problems> {
        let run = &job.run;
        let name = from.name();
        let slot = held_key(run, &name);
        let held = {
            let scratch = self.scratch.borrow();
            scratch
                .get(&slot)
                .filter(|s| s.from() == name)
                .or_else(|| {
                    scratch
                        .get(&zip_slot(run, from.key()))
                        .filter(|s| s.from() == name)
                })
                .cloned()
        };
        let s = match held {
            Some(s) => s,
            None => {
                match from {
                    Held::Object(key) => {
                        self.stage(job, key, size, job.fingerprints, began).await?;
                    }
                    Held::Member(key, index) => {
                        self.stage_member(job, key, index, u64::MAX, job.fingerprints)
                            .await?;
                    }
                    Held::Ranged(r) => {
                        self.stage_ranged(job, &r.zip, &r.chain, &r.spot, size, job.fingerprints)
                            .await?;
                    }
                }
                self.scratch
                    .borrow()
                    .get(&slot)
                    .cloned()
                    .ok_or_else(|| problem("the object was not staged"))?
            }
        };
        if s.metrics().sha256 != sha256 {
            return Err(problem(format!(
                "{} changed at the source since it was read",
                from.key()
            )));
        }
        Ok(s)
    }

    /// Holds the zip staged from `key` at its [`zip_slot`] with its directory: the one held
    /// already, the object in hand, or read again from the source. Refused when its bytes
    /// are not `sha256`'s or it is not held whole (larger than [`SINGLE_MAX`]).
    async fn open(&self, job: &JobSpec, key: &str, sha256: &str) -> Result<Directory, Problems> {
        let run = &job.run;
        let slot = zip_slot(run, key);
        let object = held_key(run, key);
        let held = self.scratch.borrow().get(&slot).and_then(|s| match s {
            Staged::Zip {
                from, metrics, dir, ..
            } if from == key && metrics.sha256 == sha256 => Some(dir.clone()),
            _ => None,
        });
        if let Some(dir) = held {
            return Ok(dir);
        }
        let in_hand = self
            .scratch
            .borrow()
            .get(&object)
            .is_some_and(|s| s.from() == key);
        if !in_hand {
            // A zip opened is held whole, so its listed size is no matter: a chunk's.
            self.stage(job, key, self.chunk, false, self.clock.now_ms())
                .await?;
        }
        let Some(staged) = self.scratch.borrow_mut().remove(&object) else {
            return Err(problem("the zip was not staged"));
        };
        let Staged::Memory { bytes, metrics, .. } = staged else {
            let read = matches!(staged, Staged::Read { .. });
            self.scratch.borrow_mut().insert(object, staged);
            return Err(problem(if read {
                format!("{key} is too large to open, and a dry run does not stage it")
            } else {
                format!("{key} is too large to open")
            }));
        };
        if metrics.sha256 != sha256 {
            return Err(problem(format!(
                "{key} changed at the source since it was read"
            )));
        }
        let dir = pigeon_content_archive::directory(&bytes)
            .map_err(|f| problem(format!("{key}'s directory does not read ({f:?})")))?;
        self.scratch.borrow_mut().insert(
            slot,
            Staged::Zip {
                from: key.to_owned(),
                bytes,
                metrics,
                dir: dir.clone(),
            },
        );
        Ok(dir)
    }

    /// Inflates member `index` (at most `size` bytes) of the zip from `key` that run `job`
    /// walks, and hashes it as [`Host::stage`] does an object, held as the run's object in
    /// hand. The zip is read again from the source when the isolate lost it.
    async fn stage_member(
        &self,
        job: &JobSpec,
        key: &str,
        index: u64,
        size: u64,
        print: bool,
    ) -> Result<Metrics, Problems> {
        let run = &job.run;
        let zip = zip_slot(run, key);
        // The member staged before it in this zip is let go of (one at a time).
        self.scratch.borrow_mut().retain(|k, _| {
            held_object(run, k) != Some(key) || *k == zip || *k == held_key(run, key)
        });
        let walked = self
            .scratch
            .borrow()
            .get(&zip)
            .is_some_and(|s| matches!(s, Staged::Zip { from, .. } if from == key));
        if !walked {
            let sha = self
                .stage(job, key, self.chunk, false, self.clock.now_ms())
                .await?
                .sha256;
            self.open(job, key, &sha).await?;
        }
        let bytes = {
            let scratch = self.scratch.borrow();
            let Some(Staged::Zip { bytes, dir, .. }) = scratch.get(&zip) else {
                return Err(problem("the zip is not held"));
            };
            let entry = usize::try_from(index)
                .ok()
                .and_then(|i| dir.entries.get(i))
                .ok_or_else(|| problem(format!("{key} has no member {index}")))?;
            pigeon_content_archive::zip::member(bytes, entry, size.min(entry.raw.size))
                .map_err(|f| problem(format!("member {index} of {key} does not read ({f:?})")))?
        };
        let mut hasher = Hashes::default();
        hasher.update(&bytes);
        let (mime, kind) = sniff(&bytes[..bytes.len().min(pigeon_content::SNIFF_BYTES)]);
        let mut metrics = hasher.metrics(bytes.len() as u64, mime, kind);
        if print {
            metrics.simhash = fingerprint(kind, &bytes);
        }
        self.scratch.borrow_mut().insert(
            held_key(run, &member_from(key, index)),
            Staged::Memory {
                from: member_from(key, index),
                bytes,
                metrics: metrics.clone(),
            },
        );
        Ok(metrics)
    }

    /// `len` bytes of the zip `zip` from `at` (plan.md X): from its stored blob; else as run
    /// `job` holds it (in memory, or its stage in the content bucket, kept across isolates by
    /// its partial); else from the source by range (an imported bucket's held to the ETag it
    /// was read at). Fewer only at its end.
    async fn zip_read(
        &self,
        job: &JobSpec,
        zip: &ZipRef,
        at: u64,
        len: u64,
        began: i64,
    ) -> Result<Vec<u8>, Problems> {
        let len = len.min(zip.size.saturating_sub(at));
        if len == 0 {
            return Ok(Vec::new());
        }
        if let Some(blob) = &zip.blob {
            return self.content.read(blob, at, len).await.map_err(problem);
        }
        let run = &job.run;
        enum From {
            Stage(String),
            Source(Option<String>),
        }
        let from = {
            let scratch = self.scratch.borrow();
            let held = [held_key(run, &zip.from), zip_slot(run, &zip.from)]
                .iter()
                .filter_map(|k| scratch.get(k))
                .find(|s| s.from() == zip.from && s.metrics().sha256 == zip.sha256)
                .cloned();
            match held {
                Some(Staged::Memory { bytes, .. } | Staged::Zip { bytes, .. }) => {
                    let a = usize::try_from(at).map_err(|e| problem(e.to_string()))?;
                    let b = usize::try_from(at + len).map_err(|e| problem(e.to_string()))?;
                    return Ok(bytes
                        .get(a..b.min(bytes.len()))
                        .unwrap_or_default()
                        .to_vec());
                }
                Some(Staged::Parts { key, .. }) => Some(From::Stage(key)),
                Some(Staged::Bound { etag, .. }) => Some(From::Source(Some(etag))),
                Some(Staged::Read { .. }) => Some(From::Source(None)),
                None => None,
            }
        };
        let from = match from {
            Some(f) => f,
            None => match self.partial(run, &zip.from)? {
                Some(Partial::Staged {
                    stage: Some(key),
                    metrics,
                    ..
                }) if metrics.sha256 == zip.sha256 => From::Stage(key),
                Some(Partial::Staged {
                    etag: Some(etag),
                    metrics,
                    ..
                }) if metrics.sha256 == zip.sha256 => From::Source(Some(etag)),
                _ => From::Source(None),
            },
        };
        match from {
            From::Stage(key) => self.content.read(&key, at, len).await.map_err(problem),
            From::Source(etag) => {
                let src = self.src(job)?;
                let (bytes, _) = self
                    .read_range(&src, &zip.from, etag.as_deref(), at, len, began, true)
                    .await?;
                Ok(bytes)
            }
        }
    }

    /// Where the directory of `zip` is (plan.md X): its last bytes read, and its ZIP64 end
    /// record when that is before them.
    async fn zip_end(
        &self,
        job: &JobSpec,
        zip: &ZipRef,
        began: i64,
    ) -> Result<(zips::End, u64), Problems> {
        let unreadable = |f| problem(format!("{}'s end does not read ({f:?})", zip.from));
        let n = zip.size.min(zips::TAIL_BYTES);
        let tail = self.zip_read(job, zip, zip.size - n, n, began).await?;
        let mut read = tail.len() as u64;
        let end = match zips::tail(&tail, zip.size).map_err(unreadable)? {
            Tail::End(e) => e,
            Tail::Zip64At(at) => {
                let record = self
                    .zip_read(job, zip, at, zips::END64_BYTES, began)
                    .await?;
                read += record.len() as u64;
                zips::end64(&record, at).map_err(unreadable)?
            }
        };
        Ok((end, read))
    }

    /// The directory of `zip` read whole once, a page at a time and held in none (plan.md
    /// X): whether a name repeats, what classifies it, its `mimetype` member's text, and its
    /// first page's place.
    async fn summed(&self, job: &JobSpec, zip: &ZipRef) -> Result<(Answer, u64), Problems> {
        let began = self.clock.now_ms();
        let (end, mut read) = self.zip_end(job, zip, began).await?;
        let unreadable = |f| problem(format!("{}'s directory does not read ({f:?})", zip.from));
        let stop = end.offset + end.size;
        let mut sum = Summing::default();
        let mut at = end.offset;
        let mut held: Vec<u8> = Vec::new();
        while sum.seen < end.count {
            let want = zips::PAGE_BYTES.min(stop - at - held.len() as u64);
            let more = self
                .zip_read(job, zip, at + held.len() as u64, want, began)
                .await?;
            read += more.len() as u64;
            if more.is_empty() {
                return Err(unreadable(pigeon_content_archive::Flag::Unreadable));
            }
            held.extend_from_slice(&more);
            let (entries, next) =
                zips::entries(&held, at, end.count - sum.seen, usize::MAX).map_err(unreadable)?;
            for e in &entries {
                sum.see(e);
            }
            let used = usize::try_from(next - at).map_err(|e| problem(e.to_string()))?;
            held.drain(..used.min(held.len()));
            at = next;
            if self.late(began) {
                return Err(problem(format!(
                    "{}'s directory did not read in one turn",
                    zip.from
                )));
            }
        }
        let mimetype = match sum.mimetype() {
            Some(m) => {
                let n = zips::LOCAL_MAX + m.raw.size;
                let bytes = self.zip_read(job, zip, m.offset, n, began).await?;
                read += bytes.len() as u64;
                zips::mimetype_of(m, &bytes)
            }
            None => None,
        };
        let first = (end.count > 0).then_some(DirAt {
            offset: end.offset,
            index: 0,
            count: end.count,
            end: stop,
        });
        let hides = sum.hides();
        Ok((
            Answer::Summed {
                hides,
                mimetype,
                signs: sum.signs,
                at: first,
            },
            read,
        ))
    }

    /// One page of the directory of `zip` from `at` (plan.md X): at most [`PAGE_ENTRIES`]
    /// entries in at most a page of bytes, and where the next page is.
    async fn page(
        &self,
        job: &JobSpec,
        zip: &ZipRef,
        at: &DirAt,
    ) -> Result<(Answer, u64), Problems> {
        let began = self.clock.now_ms();
        let unreadable = |f| problem(format!("{}'s directory does not read ({f:?})", zip.from));
        let want = zips::PAGE_BYTES.min(at.end.saturating_sub(at.offset));
        let bytes = self.zip_read(job, zip, at.offset, want, began).await?;
        let left = at.count.saturating_sub(at.index);
        let (entries, next_at) =
            zips::entries(&bytes, at.offset, left, PAGE_ENTRIES).map_err(unreadable)?;
        if entries.is_empty() && left > 0 {
            return Err(unreadable(pigeon_content_archive::Flag::Unreadable));
        }
        let index = at.index + entries.len() as u64;
        let next = (index < at.count).then_some(DirAt {
            offset: next_at,
            index,
            ..*at
        });
        Ok((Answer::Page { entries, next }, bytes.len() as u64))
    }

    /// Reads the member of `zip` at `spot` (its place `chain`, at most `size` bytes) by ranges
    /// and inflates it as a stream (plan.md X), hashed as [`Host::stage`] hashes an object:
    /// under [`Host::chunk`] held in memory; larger, uploaded as it comes into a stage in
    /// parts of [`Host::part_of`] `size`, or in a dry run hashed and dropped. In hand at once:
    /// one read of [`MEMBER_READ`], the decompressor's window, and a part. Its size and CRC-32
    /// are the directory's or it is refused. The decompressor cannot be kept between turns,
    /// so it is read in one ([`Host::stage_max_ms`]); one cut off starts over, its upload
    /// aborted.
    async fn stage_ranged(
        &self,
        job: &JobSpec,
        zip: &ZipRef,
        chain: &[u64],
        spot: &Spot,
        size: u64,
        print: bool,
    ) -> Result<Metrics, Problems> {
        let run = &job.run;
        let began = self.clock.now_ms();
        let name = ranged_from(&zip.from, chain);
        let slot = held_key(run, &name);
        // What this zip held of the member before it is let go of (one at a time); one staged
        // already (its partial) is taken as it is.
        let zip_held = [held_key(run, &zip.from), zip_slot(run, &zip.from)];
        self.scratch
            .borrow_mut()
            .retain(|k, _| held_object(run, k) != Some(zip.from.as_str()) || zip_held.contains(k));
        match self.partial(run, &name)? {
            Some(Partial::Staged {
                stage,
                etag: None,
                metrics,
                ..
            }) if metrics.size == size => {
                let held = staged_from(&name, stage, None, metrics.clone());
                self.scratch.borrow_mut().insert(slot, held);
                return Ok(metrics);
            }
            Some(_) => self.forget(run, &name).await,
            None => {}
        }
        let failed = |f| problem(format!("{name} does not read ({f:?})").replace('\0', "#"));
        let header = self
            .zip_read(job, zip, spot.offset, zips::LOCAL_HEADER, began)
            .await?;
        let data = zips::data_at(&header, spot.offset).map_err(failed)?;
        let mut inflate = Inflate::of(spot.method, spot.crc32, size).map_err(failed)?;
        let whole = size < self.chunk;
        let part = (self.part_of)(size).max(1);
        let stage = if whole || job.dry_run {
            None
        } else {
            let at = stage_key(run, &name);
            let upload = self
                .content
                .start_multipart(&at, "application/octet-stream", None, None)
                .await
                .map_err(problem)?;
            Some((at, upload))
        };
        if let Some(st) = &stage {
            let (sha256, blake3) = Hashes::default().states();
            self.put_partial(
                run,
                &name,
                &Partial::Stage {
                    part,
                    offset: 0,
                    stage: Some(st.clone()),
                    sha256,
                    blake3,
                    mime: String::new(),
                    kind: Kind::Other,
                    etag: None,
                    ms: 0,
                },
            )?;
        }
        let room = usize::try_from(if whole { size + 1 } else { part }).unwrap_or(usize::MAX);
        let mut hasher = Hashes::default();
        let mut sniffed: Option<(String, Kind)> = None;
        let mut out: Vec<u8> = Vec::new();
        let mut number = 0u16;
        let mut at = data;
        let stop = data + spot.compressed;
        let mut input: Vec<u8> = Vec::new();
        let mut pos = 0usize;
        loop {
            if pos == input.len() && at < stop {
                input = self
                    .zip_read(job, zip, at, MEMBER_READ.min(stop - at), began)
                    .await?;
                pos = 0;
                if input.is_empty() {
                    return Err(failed(pigeon_content_archive::Flag::Unreadable));
                }
                at += input.len() as u64;
            }
            let before = inflate.inflated();
            let free = room.saturating_sub(out.len());
            let used = inflate
                .step(&input[pos..], &mut out, free)
                .map_err(failed)?;
            pos += used;
            if sniffed.is_none() && (out.len() >= pigeon_content::SNIFF_BYTES || inflate.ended()) {
                sniffed = Some(sniff(&out[..out.len().min(pigeon_content::SNIFF_BYTES)]));
            }
            // A part filled, or the last: hashed, and uploaded unless a dry run.
            if !whole && !out.is_empty() && (out.len() >= room || inflate.ended()) {
                hasher.update(&out);
                let body = std::mem::take(&mut out);
                if let Some((at, upload)) = &stage {
                    number = number
                        .checked_add(1)
                        .filter(|n| u64::from(*n) <= PARTS_MAX)
                        .ok_or_else(|| problem(format!("more than {PARTS_MAX} parts")))?;
                    let e = self
                        .content
                        .upload_part(at, upload, number, body)
                        .await
                        .map_err(problem)?;
                    self.db.put_part(run, &name, number, &e).map_err(problem)?;
                }
            }
            if inflate.ended() {
                break;
            }
            let stuck = used == 0 && inflate.inflated() == before;
            if stuck && pos == input.len() && at >= stop {
                // Its compressed bytes are all read and it has not ended.
                return Err(failed(pigeon_content_archive::Flag::CrcMismatch));
            }
            if self.late(began) {
                return Err(problem(
                    format!("{name} did not inflate in one turn").replace('\0', "#"),
                ));
            }
        }
        inflate.finish().map_err(failed)?;
        let (mime, kind) = sniffed.unwrap_or_else(|| sniff(&[]));
        let kept = if whole {
            hasher.update(&out);
            out
        } else {
            Vec::new()
        };
        let total = inflate.inflated();
        let mut metrics = hasher.metrics(total, mime, kind);
        if whole && print {
            metrics.simhash = fingerprint(kind, &kept);
        }
        let held = match stage {
            None if whole => Staged::Memory {
                from: name.clone(),
                bytes: kept,
                metrics: metrics.clone(),
            },
            None => Staged::Read {
                from: name.clone(),
                metrics: metrics.clone(),
            },
            Some((at, upload)) => {
                let parts = self.db.parts(run, &name).map_err(problem)?;
                self.content
                    .complete_multipart(&at, &upload, parts)
                    .await
                    .map_err(problem)?;
                self.put_partial(
                    run,
                    &name,
                    &Partial::Staged {
                        stage: Some(at.clone()),
                        etag: None,
                        metrics: metrics.clone(),
                        ms: 0,
                    },
                )?;
                Staged::Parts {
                    from: name.clone(),
                    key: at,
                    metrics: metrics.clone(),
                }
            }
        };
        self.scratch.borrow_mut().insert(slot, held);
        Ok(metrics)
    }

    /// What is at `key` already: the same bytes (and the same BLAKE3, when both carry one) is
    /// done; anything else is a conflict.
    async fn already(
        &self,
        key: &str,
        size: u64,
        sha256: &str,
        blake3: Option<&str>,
    ) -> Result<(), Problems> {
        match self.content.head(key).await.map_err(problem)? {
            Some(h) if h.matches_bytes(size, sha256, blake3) => Ok(()),
            Some(_) => Err(problem(format!(
                "{key} was written by another writer, with other bytes or none attested"
            ))),
            None => Err(problem(format!("{key} was not written"))),
        }
    }

    /// Writes the staged object to `key`, create-only, carrying its SHA-256 and BLAKE3, and
    /// checks it there. A `blake3` asked for must be the staged object's. An object staged in
    /// parts is copied in parts ([`Host::copy_parts`]); an imported bucket's large object is
    /// piped from the source (plan.md S2): whole up to [`Host::pipe_whole_max`], R2 checking
    /// its bytes against the SHA-256, else in parts ([`Host::pipe_parts`]). Both go on across
    /// turns and alarms (plan.md V6).
    async fn put(
        &self,
        job: &JobSpec,
        held: Held<'_>,
        key: &str,
        size: u64,
        sha256: &str,
        blake3: Option<&str>,
    ) -> Result<(), Problems> {
        let from = held.key();
        // Its time, staged again or not, is one effect's (0.13.3).
        let began = self.clock.now_ms();
        let staged = self.staged(job, held, size, sha256, began).await?;
        let b3 = staged.metrics().blake3.clone();
        if let (Some(asked), Some(held)) = (blake3, b3.as_deref())
            && asked != held
        {
            return Err(problem(format!(
                "{from} changed at the source since it was read"
            )));
        }
        let b3 = b3.as_deref().or(blake3);
        if staged.metrics().size != size {
            return Err(problem(format!(
                "{from} is {} bytes, not {size}",
                staged.metrics().size
            )));
        }
        match staged {
            Staged::Read { .. } => {
                return Err(problem(format!(
                    "{from} was read for a dry run and not staged: a dry run puts nothing"
                )));
            }
            Staged::Memory { bytes, metrics, .. } | Staged::Zip { bytes, metrics, .. } => {
                if bytes.len() as u64 != size {
                    return Err(problem(format!(
                        "{from} is {} bytes, not {size}",
                        bytes.len()
                    )));
                }
                let made = self
                    .content
                    .create(key, bytes, &metrics.mime, Some(sha256), b3)
                    .await
                    .map_err(problem)?;
                if !made {
                    // Something was there: the same bytes (a batch asked again) is done.
                    return self.already(key, size, sha256, b3).await;
                }
            }
            Staged::Parts {
                key: stage,
                ref metrics,
                ..
            } => {
                // Its put's slot by its name: a member's apart from its zip's (plan.md X).
                let name = held.name();
                if self.content.head(key).await.map_err(problem)?.is_some() {
                    self.forget(&job.run, &put_slot(&name)).await;
                    return self.already(key, size, sha256, b3).await;
                }
                self.copy_parts(
                    job,
                    &name,
                    &stage,
                    key,
                    size,
                    (sha256, b3),
                    &metrics.mime,
                    began,
                )
                .await?;
            }
            Staged::Bound {
                ref etag,
                ref metrics,
                ..
            } => {
                let Src::R2(src) = self.src(job)? else {
                    return Err(problem(
                        "an object bound to an imported bucket, read from S3",
                    ));
                };
                if size <= self.pipe_whole_max {
                    let made = self
                        .imported()?
                        .copy(&src.bucket, from, etag, key, &metrics.mime, sha256, b3)
                        .await
                        .map_err(problem)?;
                    if !made {
                        return self.already(key, size, sha256, b3).await;
                    }
                } else {
                    if self.content.head(key).await.map_err(problem)?.is_some() {
                        self.forget(&job.run, &put_slot(from)).await;
                        return self.already(key, size, sha256, b3).await;
                    }
                    let to = (key, size, (sha256, b3), metrics.mime.as_str());
                    self.pipe_parts(job, src, (from, etag), to, began).await?;
                }
            }
        }
        self.already(key, size, sha256, b3).await?;
        match held {
            // A member written: the zip it is in is still walked.
            Held::Member(..) | Held::Ranged(..) => {
                self.forget(&job.run, &held.name()).await;
                self.drop_entry(&job.run, &held_key(&job.run, &held.name()))
                    .await;
            }
            Held::Object(key) => self.let_go(&job.run, |k| k == key).await,
        }
        Ok(())
    }

    /// The multipart upload to `key` that `job`'s put of `from` goes on with (plan.md V6), in
    /// parts of `part`, and how far it had come: the one under way, else a new one.
    async fn upload_of(
        &self,
        job: &JobSpec,
        from: &str,
        (key, part): (&str, u64),
        (sha256, blake3, mime): (&str, Option<&str>, &str),
    ) -> Result<(String, u64, Option<Sha256State>, u64), Problems> {
        let slot = put_slot(from);
        match self.partial(&job.run, &slot)? {
            Some(Partial::Put {
                key: k,
                upload,
                part: p,
                offset,
                sha256,
                ms,
            }) if k == key && p == part => return Ok((upload, offset, sha256, ms)),
            Some(_) => self.forget(&job.run, &slot).await,
            None => {}
        }
        let upload = self
            .content
            .start_multipart(key, mime, Some(sha256), blake3)
            .await
            .map_err(problem)?;
        Ok((upload, 0, None, 0))
    }

    /// Copies the stage at `stage` to `key` part by part ([`Host::part_of`] `size`, plan.md
    /// V2), hashing on the way; completed only when the bytes are `sha256`'s. Part *n* goes up
    /// while part *n+1* of the stage is read (plan.md T3: two parts in hand at most). The
    /// content bucket is bound to the Worker as R2, which has no copy: the bytes cross the
    /// network again (see plan.md, "Found on the way (T3)"). It goes on across turns (plan.md
    /// V6): the upload, its offset and the hash's midstate kept after each part, and the slice
    /// given back at [`Host::turn_over`]. An upload whose bytes do not hash to `sha256` is
    /// aborted; one that failed otherwise is kept for the machine's try again.
    #[allow(clippy::too_many_arguments)]
    async fn copy_parts(
        &self,
        job: &JobSpec,
        from: &str,
        stage: &str,
        key: &str,
        size: u64,
        (sha256, blake3): (&str, Option<&str>),
        mime: &str,
        began: i64,
    ) -> Result<(), Problems> {
        let run = &job.run;
        let slot = put_slot(from);
        let part = (self.part_of)(size).max(1);
        let (upload, mut offset, state, earlier) = self
            .upload_of(job, from, (key, part), (sha256, blake3, mime))
            .await?;
        let mut hasher = match &state {
            Some(s) => Sha256Hash::restore(s)?,
            None => Sha256Hash::default(),
        };
        let keep = |offset: u64, hasher: &Sha256Hash| {
            let spent = u64::try_from(self.clock.now_ms().saturating_sub(began)).unwrap_or(0);
            self.put_partial(
                run,
                &slot,
                &Partial::Put {
                    key: key.to_owned(),
                    upload: upload.clone(),
                    part,
                    offset,
                    sha256: Some(hasher.state()),
                    ms: earlier.saturating_add(spent),
                },
            )
        };
        if state.is_none() {
            keep(0, &hasher)?;
        }
        let read = |offset: u64| async move {
            let len = part.min(size - offset);
            let bytes = self.content.read(stage, offset, len).await?;
            if bytes.len() as u64 != len {
                return Err(format!("the stage of {key} is short"));
            }
            Ok(bytes)
        };
        let mut held = if offset < size {
            Some(read(offset).await.map_err(problem)?)
        } else {
            None
        };
        let mut turn = 0u64;
        while let Some(bytes) = held.take() {
            hasher.update(&bytes);
            let number = u16::try_from(offset / part + 1)
                .map_err(|_| problem(format!("more than {PARTS_MAX} parts")))?;
            let end = offset + bytes.len() as u64;
            turn += 1;
            let over = end < size && self.turn_over(job, turn, began);
            let next = async {
                if end < size && !over {
                    read(end).await.map(Some)
                } else {
                    Ok(None)
                }
            };
            let (sent, next) =
                join(self.content.upload_part(key, &upload, number, bytes), next).await;
            let e = sent.map_err(problem)?;
            self.db.put_part(run, &slot, number, &e).map_err(problem)?;
            offset = end;
            keep(offset, &hasher)?;
            if over {
                return Err(later());
            }
            held = next.map_err(problem)?;
        }
        if hasher.hex() != sha256 {
            self.forget(run, &slot).await;
            return Err(problem(format!(
                "the stage of {key} does not hash to its SHA-256"
            )));
        }
        let parts = self.db.parts(run, &slot).map_err(problem)?;
        self.content
            .complete_multipart(key, &upload, parts)
            .await
            .map_err(problem)?;
        self.db.put_partial(run, &slot, None).map_err(problem)?;
        self.carry(&held_key(run, from), earlier);
        Ok(())
    }

    /// Pipes imported object `from` (still at `etag`) into `key` in parts of
    /// [`Host::pipe_part`] (plan.md S2), each read from the source by its binding and written
    /// as it comes, its bytes never in WebAssembly; R2 checks no part, so the object is held
    /// to the ETag it was hashed at. Goes on across turns as [`Host::copy_parts`] does.
    async fn pipe_parts(
        &self,
        job: &JobSpec,
        src: &R2Source,
        (from, etag): (&str, &str),
        (key, size, (sha256, blake3), mime): (&str, u64, (&str, Option<&str>), &str),
        began: i64,
    ) -> Result<(), Problems> {
        let run = &job.run;
        let slot = put_slot(from);
        let part = self.pipe_part.max((self.part_of)(size)).max(1);
        let imported = self.imported()?;
        let (upload, mut offset, state, earlier) = self
            .upload_of(job, from, (key, part), (sha256, blake3, mime))
            .await?;
        let keep = |offset: u64| {
            let spent = u64::try_from(self.clock.now_ms().saturating_sub(began)).unwrap_or(0);
            self.put_partial(
                run,
                &slot,
                &Partial::Put {
                    key: key.to_owned(),
                    upload: upload.clone(),
                    part,
                    offset,
                    sha256: None,
                    ms: earlier.saturating_add(spent),
                },
            )
        };
        if state.is_none() && offset == 0 {
            keep(0)?;
        }
        let mut turn = 0u64;
        while offset < size {
            if self.turn_over(job, turn, began) {
                return Err(later());
            }
            let len = part.min(size - offset);
            let number = u16::try_from(offset / part + 1)
                .map_err(|_| problem(format!("more than {PARTS_MAX} parts")))?;
            let e = imported
                .copy_part(&src.bucket, from, etag, offset, len, key, &upload, number)
                .await
                .map_err(problem)?;
            self.db.put_part(run, &slot, number, &e).map_err(problem)?;
            offset += len;
            turn += 1;
            keep(offset)?;
        }
        let parts = self.db.parts(run, &slot).map_err(problem)?;
        self.content
            .complete_multipart(key, &upload, parts)
            .await
            .map_err(problem)?;
        self.db.put_partial(run, &slot, None).map_err(problem)?;
        self.carry(&held_key(run, from), earlier);
        Ok(())
    }

    /// Writes a manifest part, create-only (the same bytes again is done), and indexes its
    /// lines that hold bytes in the space. A dry run indexes nothing. A part already there
    /// with other bytes but the same keys is the one an earlier try wrote (0.13.3): its lines
    /// are indexed and told to the run, not the new ones.
    async fn write(&self, job: &JobSpec, key: &str, body: &str) -> Result<(), Problems> {
        let bytes = body.as_bytes().to_vec();
        let sha = sha256_hex(&bytes);
        let made = self
            .content
            .create(key, bytes, "application/x-ndjson", Some(&sha), None)
            .await
            .map_err(problem)?;
        let parse = |text: &str| {
            pigeon_content_manifest::parse(text)
                .map_err(|(n, e)| problem(format!("line {n} of {key} does not read: {e}")))
        };
        let mut lines = None;
        if !made {
            let there = self.content.get(key).await.map_err(problem)?;
            if there.as_deref() != Some(body.as_bytes()) {
                // Written before the isolate was lost, and before the run's snapshot (0.13.3):
                // the run decided the same objects again, maybe otherwise (the index holds
                // them now). The same keys in the same order is that part: its lines are kept,
                // and the run is told them. Other keys are another writer's.
                let another = || problem(format!("another part is at {key}"));
                let there = there
                    .and_then(|b| String::from_utf8(b).ok())
                    .ok_or_else(another)?;
                let theirs = parse(&there).map_err(|_| another())?;
                let mine = parse(body)?;
                let ids = |ls: &[ManifestLine]| ls.iter().map(|l| l.id.clone()).collect::<Vec<_>>();
                if ids(&theirs) != ids(&mine) {
                    return Err(another());
                }
                crate::log(&format!(
                    "import {}: {key} was written before; its lines are kept",
                    job.run
                ));
                self.there
                    .borrow_mut()
                    .push((job.run.clone(), mine, theirs.clone()));
                lines = Some(theirs);
            }
        }
        // The tree part beside it (`trees/{run}/`), from the lines kept there, in a dry run too:
        // written again whenever the part is.
        let tree = match &lines {
            Some(kept) => pigeon_content_manifest::manifest_part(key).map(|(run, seq)| {
                (
                    pigeon_content_browse::tree_key(run, seq),
                    pigeon_content_browse::tree_csv(kept),
                )
            }),
            None => pigeon_content_browse::tree_part(&job.run, key, body),
        };
        if let Some((tree_key, csv)) = tree {
            self.content
                .put(&tree_key, csv.into_bytes(), TREE_TYPE)
                .await
                .map_err(problem)?;
        }
        if job.dry_run {
            return Ok(());
        }
        let lines = match lines {
            Some(l) => l,
            None => parse(body)?,
        };
        let mut entries = Vec::new();
        for l in lines {
            let holds = matches!(
                l.verdict,
                Verdict::Upload | Verdict::Duplicate | Verdict::Unchanged | Verdict::NotKept
            );
            if !holds || l.member.is_some() || !valid_sha256(&l.sha256) {
                continue;
            }
            let flags = l
                .flags
                .iter()
                .filter_map(|f| serde_json::to_value(f).ok())
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            let known = Known {
                etag: l.origin.etag.clone(),
                size: l.size,
                sha256: l.sha256.clone(),
                blake3: Some(l.blake3.clone()).filter(|b| !b.is_empty()),
                mime: l.mime.clone(),
                kind: l.kind,
                flags,
            };
            entries.push(Indexed {
                account: l.origin.account,
                bucket: l.origin.bucket,
                key: l.origin.key,
                known,
            });
        }
        // A shard's object keeps them in the space's index (plan.md V3).
        if let Some(o) = self.space_object() {
            if !entries.is_empty() {
                o.space("/index", &json!({ "entries": entries }))
                    .await
                    .map_err(problem)?;
            }
            return Ok(());
        }
        for e in entries {
            self.db
                .index(&e.account, &e.bucket, &e.key, &e.known)
                .map_err(problem)?;
        }
        Ok(())
    }
}

/// The manifest parts a tree write reads in one alarm: 8, at most 8 MiB each.
pub const TREE_PARTS: u64 = 8;

/// The manifest bytes a tree write reads in one alarm before it leaves the rest to the next
/// (0.21.1): fewer parts an alarm when the parts are large.
pub const TREE_BYTES: u64 = 16 << 20;

/// Where the `Importer` notes that a tree waits ([`Db::put_partial`], under a name no run id
/// takes): its alarm looks for trees then, not on every alarm.
pub const TREES_PENDING: &str = "_trees";

/// Where the alarm notes the stage it has reached ([`Db::put_partial`], under a name no run id
/// takes; 0.21.3).
pub const ALARM_STAGE: &str = "_alarm";

/// A tree part's content type.
pub const TREE_TYPE: &str = "text/csv; charset=utf-8";

/// What is held of `key` once it is read and hashed in parts: its stage, or (from an imported
/// bucket) the ETag it was read at, or (in a dry run) neither.
fn staged_from(key: &str, stage: Option<String>, etag: Option<String>, metrics: Metrics) -> Staged {
    let from = key.to_owned();
    match (stage, etag) {
        (Some(key), _) => Staged::Parts { from, key, metrics },
        (None, Some(etag)) => Staged::Bound {
            from,
            etag,
            metrics,
        },
        (None, None) => Staged::Read { from, metrics },
    }
}

/// The parent of shard run `run` (`<parent>-s<n>`, `buckets.hydrate::shard_run`).
fn parent_of(run: &str) -> Option<&str> {
    run.rsplit_once("-s")
        .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .map(|(p, _)| p)
}

/// The space's object's answer to a shard's (plan.md V3): `/lookup` reads the content index
/// for `{account, bucket, keys}`, `/index` keeps `{entries: [{account, bucket, key, known}]}`
/// in it. One index serves every shard, as it did when they stepped in one object.
pub fn answer_space<D: Db>(db: &D, path: &str, body: &Value) -> Result<Value, String> {
    #[derive(Deserialize)]
    struct Lookup {
        account: String,
        bucket: String,
        keys: Vec<String>,
    }
    match path {
        "/lookup" => {
            let l: Lookup = serde_json::from_value(body.clone()).map_err(|e| e.to_string())?;
            let mut known = BTreeMap::new();
            for batch in l.keys.chunks(LOOKUP_BATCH) {
                known.extend(db.lookup(&l.account, &l.bucket, batch)?);
            }
            serde_json::to_value(known).map_err(|e| e.to_string())
        }
        "/index" => {
            let entries: Vec<Indexed> =
                serde_json::from_value(body["entries"].clone()).map_err(|e| e.to_string())?;
            for e in &entries {
                db.index(&e.account, &e.bucket, &e.key, &e.known)?;
            }
            Ok(json!({ "indexed": entries.len() }))
        }
        _ => Err(format!("the space's object answers no {path}")),
    }
}

/// A source object's line kept in the content index.
#[derive(Serialize, Deserialize)]
struct Indexed {
    account: String,
    bucket: String,
    key: String,
    known: Known,
}

/// Where the run of `row` is kept: at `shard_key` for a shard of a sharded run.
fn kept_key(row: &RunRow) -> String {
    if row.parent.is_some() {
        shard_key(&row.run)
    } else {
        run_key(&row.run)
    }
}

/// The run ids of `count` shards of `parent`.
fn shard_ids(parent: &str, count: u32) -> Vec<String> {
    (0..count)
        .map(|i| pigeon_buckets_hydrate::shard_run(parent, i))
        .collect()
}

/// Shard `index`'s part of an approved budget split between `count` shards: bytes and writes
/// by `buckets.hydrate::split` (adding up to the approved), the full minutes.
pub fn split_budget(b: &RunBudget, count: u32, index: u32) -> RunBudget {
    let part = |v: Option<u64>| v.map(|v| pigeon_buckets_hydrate::split(v, count, index));
    RunBudget {
        writes: part(b.writes),
        bytes: part(b.bytes),
        minutes: b.minutes,
    }
}

/// The bytes a held object keeps in the isolate: its bytes in memory, none for one staged in
/// parts or only read.
fn in_memory(s: &Staged) -> u64 {
    match s {
        Staged::Memory { bytes, .. } | Staged::Zip { bytes, .. } => bytes.len() as u64,
        Staged::Parts { .. } | Staged::Read { .. } | Staged::Bound { .. } => 0,
    }
}

/// A sharded run's status from its shards': running while any is queued, running or
/// stopping; else idle, stopped, failed, done, the first any is in; abandoned when all are.
pub fn together_status(shards: &[Status]) -> Status {
    if shards
        .iter()
        .any(|s| matches!(s, Status::Queued | Status::Running | Status::Stopping))
    {
        return Status::Running;
    }
    if !shards.is_empty() && shards.iter().all(|s| *s == Status::Abandoned) {
        return Status::Abandoned;
    }
    [Status::Idle, Status::Stopped, Status::Failed]
        .into_iter()
        .find(|w| shards.contains(w))
        .unwrap_or(Status::Done)
}
