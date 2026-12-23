//! The exporter: `buckets.export`'s host in the Worker, stepped by the space's `Importer`
//! object (its alarm, and the `/export` order that wakes it), written against [`super::ports`]
//! so it runs natively in tests. It answers each effect as the export's README's host contract
//! says:
//!
//! - **The key.** `check_key` authorizes with B2 (`GET buckets.backblaze::AUTHORIZE_URL`, Basic
//!   `key_id:secret`, the Worker secrets the `buckets.export` selection names); the answer's
//!   `authorizationToken` is kept in this isolate's memory only and taken out of what the run
//!   is answered, so it is never in a snapshot or a report. `lock` sends `b2_list_buckets` with
//!   it (authorizing again first when the isolate that held it was lost).
//! - **The source** is one of the space's bound buckets, read through its binding: listed with
//!   R2's cursor (`startAfter` on a resumed run's first page), read whole for a single put or
//!   by range for a part, each read held to the ETag listed (`onlyIf`): an object that changed
//!   is answered `source_changed`.
//! - **The destination**: every request to B2's S3 API (`Destination::bind`) is signed with
//!   `buckets.s3`'s builders and the key: ListObjectsV2, HEAD (concurrently, a batch at a
//!   time), PutObject (the body's SHA-256 signed and kept as `x-amz-meta-sha256`), and a
//!   multipart upload's create, parts (each hashed into the object's resumable SHA-256,
//!   `transfer::ChainDigest`, and signed with its own), completion and abort. A `412` is
//!   answered `exists`.
//! - **Slices.** A slice steps for at most [`SLICE_MS`], [`EFFECTS_MAX`] effects and
//!   [`SUBREQUESTS_MAX`] subrequests (every request to B2, every read of the source and every
//!   operation on the state bucket counted, each effect's estimated before it is asked); a
//!   machine is saved at each `checkpoint` (before each listing page and each part) and when
//!   the slice ends, with the effects it asked (asked again when it resumes, also after a lost
//!   isolate). A `sleep` sets when the machine is stepped next.
//! - **An object per machine** (0.21.7). A run taken with [`Exporter::with_objects`] is taken
//!   apart ([`super::Kept::apart`]): each machine (the run's own, or each shard's `<run>-sN`)
//!   is stepped by an `Importer` object of its own, named [`super::shard_object`], with its
//!   own alarm and slice ([`Exporter::shard`]), and the B2 token held in that object's memory.
//!   The space's object takes the run and orders each machine's object at once, then every
//!   [`WATCH_MS`] (and on each `/export` order, the executor's watch: [`Exporter::watch`])
//!   sums the machines from the state bucket, keeps the run's figures, its summary once all
//!   have ended, and orders each machine not ended again: at once for a stop, else as a wake
//!   that sets a lost alarm again. A machine's object tells the space's when its machine
//!   ends. A run taken before 0.21.7 keeps every machine stepped by the space's object, in
//!   turns within one slice, until it ends, as it was: its machines are never handed over.
//! - **Taking a run.** A queued run is checked against the space as it is now
//!   (`transport::exports::admit`: a bound bucket, the selection's destination), the binding of
//!   its source and the key's secrets; refused, it fails with why, having asked nothing.

use std::cell::{Cell, RefCell};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::future::join_all;
use pigeon_buckets::Keys;
use pigeon_buckets_backblaze::{AUTHORIZE_URL, list_buckets};
use pigeon_buckets_export::{
    Answer, Ask, Effect, Entry, Export, Found, JobSpec, META_SHA256, Outcome, PartDone, Report,
};
use pigeon_buckets_s3::{
    Endpoint, Payload, abort_multipart_upload, complete_multipart_upload, create_multipart_upload,
    etag_of, head_object, list_objects, parse_complete_multipart, parse_error,
    parse_initiate_multipart, parse_list_objects, put_object, sha256_hex, upload_part,
};
use pigeon_kit::machine::{Common, Machine, Reply as Done};
use pigeon_kit::problem::Code;
use pigeon_kit::{Env, Problem, Problems, Step};
use pigeon_spaces::Record;
use pigeon_spaces::host::HostSettings;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ports::{Got, NoObjects, Objects, Sent, Source, Web};
use super::{
    Kept, Summary, add_counts, ending_word, export_key, kept_all, report_key, state_key, summarize,
    summary_key,
};
use crate::import::ports::Clock;
use crate::store::{Store, get_json, put_json, update};

/// How long one slice steps: a machine's own in its object, or every machine of the runs
/// taken before 0.21.7 together in the space's. The hydrate's longest slice (an imported
/// bucket's, `import::R2_SLICE_MS`), under the alarm's 15 minutes and the 5 minutes of CPU the
/// Worker asks.
pub const SLICE_MS: i64 = 60_000;
/// The most effects one slice answers.
pub const EFFECTS_MAX: usize = 5_000;
/// The subrequests past which a slice asks no more effects: the hydrate's
/// (`import::together::SLICE_SUBREQUESTS`), under Cloudflare's 1000 an invocation, with room
/// for the machine's last save. A machine stepping alone for a whole slice would otherwise
/// pass it on small objects (a HEAD batch of 50, then a read and a put for each).
pub const SUBREQUESTS_MAX: u32 = crate::import::together::SLICE_SUBREQUESTS;
/// How often the space's object sums a run taken apart and orders its machines' objects
/// again: the hydrate's (`import::APART_WATCH_MS`).
pub const WATCH_MS: i64 = crate::import::APART_WATCH_MS;
/// The problem of an effect the host could not do.
pub const EXPORT: Code = Code::new("runtime.export");

/// A machine as kept at [`state_key`].
#[derive(Debug, Serialize, Deserialize)]
pub struct Held {
    pub machine: Value,
    /// When it is stepped next (a `sleep`'s end); none to step it at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_ms: Option<i64>,
    /// Its report is kept at [`report_key`].
    #[serde(default)]
    pub ended: bool,
}

/// What B2 answered the key's authorization: its token (kept here only) and the rest.
struct Authorized {
    token: String,
    answer: Value,
}

/// The exporter over its ports, for one alarm or order.
pub struct Exporter<'a, S, W, B, C, O = NoObjects> {
    pub record: &'a Record,
    pub settings: &'a HostSettings,
    pub state: &'a S,
    pub web: &'a W,
    pub source: &'a B,
    pub clock: &'a C,
    /// The destination's key, from the Worker secrets the selection names.
    pub keys: Option<Keys>,
    /// What is missing of the key, named (`${EXPORT_KEY_ID}`), when it is not set.
    pub missing: String,
    /// The space's other objects: with them a run is taken apart (0.21.7).
    objects: Option<&'a O>,
    authorized: RefCell<Option<Authorized>>,
    /// Subrequests made to B2 and the source so far.
    sent: Cell<u32>,
    /// The state bucket's operations when this began.
    ops_at: usize,
}

/// Why a HEAD of `key` failed: B2's status, and the error code and message it sends as headers
/// when it does (a HEAD's answer has no body), held to a line.
fn head_failed(key: &str, r: &Sent) -> String {
    let clean = |v: &str| -> String {
        v.chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect::<String>()
            .trim()
            .to_owned()
    };
    let mut why = format!("HEAD {key}: HTTP {}", r.status);
    if let Some(code) = r
        .header("x-amz-error-code")
        .map(clean)
        .filter(|c| !c.is_empty())
    {
        why.push(' ');
        why.push_str(&code);
    }
    if let Some(m) = r
        .header("x-amz-error-message")
        .map(clean)
        .filter(|m| !m.is_empty())
    {
        why.push_str(": ");
        why.push_str(&m);
    }
    why
}

fn ok(s: &Sent) -> bool {
    (200..300).contains(&s.status)
}

/// Why an effect failed (0.21.10): its problems, a throttle among them told apart.
struct Fail(Problems);

impl From<String> for Fail {
    fn from(message: String) -> Self {
        Fail(Problems::one(Problem::error(EXPORT, message)))
    }
}

impl From<&str> for Fail {
    fn from(message: &str) -> Self {
        Fail::from(message.to_owned())
    }
}

/// B2's answer `r` that is not the call's, said as `message`: a throttle (`503 SlowDown`, any
/// `503` or `429`, `TooManyRequests`) as `buckets.s3.slow_down` with its `Retry-After`, which
/// the run waits out without counting it a failed try; any other as before.
fn refused(env: &Env, r: &Sent, message: String) -> Fail {
    let text = r.text();
    let code = text
        .split_once("<Code>")
        .and_then(|(_, rest)| rest.split_once("</Code>"))
        .map(|(c, _)| c.trim().to_owned())
        .or_else(|| r.header("x-amz-error-code").map(|c| c.trim().to_owned()));
    if pigeon_buckets_s3::is_throttle(r.status, code.as_deref()) {
        Fail(Problems::one(pigeon_buckets_s3::throttle_or_answer(
            r.status,
            code.as_deref(),
            message,
            r.header("retry-after"),
            env.now_ms,
        )))
    } else {
        Fail::from(message)
    }
}

/// [`refused`], said as [`parse_error`] says it.
fn refused_s3(env: &Env, r: &Sent) -> Fail {
    refused(env, r, parse_error(r.status, &r.text()))
}

fn sleeping(m: &Export) -> bool {
    m.asked
        .iter()
        .any(|e| matches!(e, Effect::Common(Common::Sleep { .. })))
}

fn soonest(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, y) => x.or(y),
    }
}

/// The subrequests the effects `asked` will make at most, and the machine's save after them.
fn cost(asked: &[Effect]) -> u32 {
    let each = |e: &Effect| match e {
        Effect::Ask(Ask::Head { keys }) => u32::try_from(keys.len()).unwrap_or(u32::MAX),
        // A read of the source and a write to B2; the lock's authorization and its listing.
        Effect::Ask(Ask::Put { .. } | Ask::PutPart { .. } | Ask::Lock) => 2,
        Effect::Ask(_) | Effect::Common(Common::Checkpoint) => 1,
        Effect::Common(_) => 0,
    };
    asked.iter().map(each).fold(1, u32::saturating_add)
}

/// What a machine's turn came to.
struct Turn {
    held: Held,
    report: Option<Report>,
}

impl<'a, S: Store, W: Web, B: Source, C: Clock> Exporter<'a, S, W, B, C, NoObjects> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        record: &'a Record,
        settings: &'a HostSettings,
        state: &'a S,
        web: &'a W,
        source: &'a B,
        clock: &'a C,
        keys: Option<Keys>,
        missing: String,
    ) -> Self {
        Exporter {
            record,
            settings,
            state,
            web,
            source,
            clock,
            keys,
            missing,
            objects: None,
            authorized: RefCell::new(None),
            sent: Cell::new(0),
            ops_at: state.ops(),
        }
    }
}

impl<'a, S, W, B, C, O> Exporter<'a, S, W, B, C, O> {
    /// The same exporter with the space's other objects: a run it takes is taken apart.
    pub fn with_objects<P>(self, objects: &'a P) -> Exporter<'a, S, W, B, C, P> {
        Exporter {
            record: self.record,
            settings: self.settings,
            state: self.state,
            web: self.web,
            source: self.source,
            clock: self.clock,
            keys: self.keys,
            missing: self.missing,
            objects: Some(objects),
            authorized: self.authorized,
            sent: self.sent,
            ops_at: self.ops_at,
        }
    }
}

impl<'a, S: Store, W: Web, B: Source, C: Clock, O: Objects> Exporter<'a, S, W, B, C, O> {
    /// The subrequests made so far: to B2, to the source and to the state bucket.
    pub fn subrequests(&self) -> u32 {
        let ops = self.state.ops().saturating_sub(self.ops_at);
        self.sent
            .get()
            .saturating_add(u32::try_from(ops).unwrap_or(u32::MAX))
    }

    fn one(&self) {
        self.sent.set(self.sent.get().saturating_add(1));
    }

    /// The space's object's alarm: takes every queued run, steps every machine of a run taken
    /// before 0.21.7 whose time has come within one slice, and sums every run taken apart,
    /// ordering its machines' objects. What it did, in lines, and when it should be stepped
    /// next (none: nothing under way).
    pub async fn alarm(&self) -> (Vec<String>, Option<i64>) {
        let began = self.clock.now_ms();
        let mut said = Vec::new();
        let mut next = None;
        let kept = match kept_all(self.state).await {
            Ok(k) => k,
            Err(e) => return (vec![format!("exports not read: {e}")], Some(began + 60_000)),
        };
        let mut effects = 0;
        for k in kept.iter().filter(|k| !k.ended()) {
            match self.step_run(k, began, &mut effects).await {
                Ok((wake, line)) => {
                    said.push(line);
                    next = soonest(next, wake);
                }
                Err(e) => {
                    said.push(format!("export {}: {e}", k.run));
                    next = soonest(next, Some(self.clock.now_ms() + 60_000));
                }
            }
        }
        (said, next)
    }

    /// The executor's watch on the space's object (its `/export` order): every run taken apart
    /// and under way summed, and each of its machines' objects ordered again, whatever became
    /// of the space's object's alarm. Queued runs are left to the alarm, which takes them.
    pub async fn watch(&self) -> Vec<String> {
        let began = self.clock.now_ms();
        let kept = match kept_all(self.state).await {
            Ok(k) => k,
            Err(e) => return vec![format!("exports not read: {e}")],
        };
        let mut said = Vec::new();
        let mut effects = 0;
        for k in kept.iter().filter(|k| k.apart && !k.ended()) {
            match self.step_run(k, began, &mut effects).await {
                Ok((_, line)) => said.push(line),
                Err(e) => said.push(format!("export {}: {e}", k.run)),
            }
        }
        said
    }

    /// A machine's object's alarm (0.21.7): machine `machine` of run `parent`, taken apart,
    /// stepped for one slice of its own. What it did in a line, and when it should be stepped
    /// next: none once the machine or the run has ended (the space's object told when the
    /// machine ends), or when the run is not one taken apart with this machine.
    pub async fn shard(&self, parent: &str, machine: &str) -> (String, Option<i64>) {
        match self.shard_or(parent, machine).await {
            Ok(x) => x,
            Err(e) => (
                format!("export {machine}: {e}"),
                Some(self.clock.now_ms() + 60_000),
            ),
        }
    }

    async fn shard_or(&self, parent: &str, machine: &str) -> Result<(String, Option<i64>), String> {
        let began = self.clock.now_ms();
        let Some((k, _)) = get_json::<S, Kept>(self.state, &export_key(parent)).await? else {
            return Ok((format!("export {machine}: run {parent} is not kept"), None));
        };
        if !k.apart || !k.machines.iter().any(|m| m == machine) {
            return Ok((
                format!("export {machine}: not a machine of run {parent} stepped apart"),
                None,
            ));
        }
        if k.ended() {
            return Ok((
                format!("export {machine}: run {parent} is {}", k.status),
                None,
            ));
        }
        let (held, _) = get_json::<S, Held>(self.state, &state_key(machine))
            .await?
            .ok_or_else(|| format!("machine {machine} is not kept"))?;
        if held.ended {
            self.tell_space(machine).await;
            return Ok((format!("export {machine}: ended"), None));
        }
        let stop = k.asked.is_some();
        if !stop && let Some(w) = held.wake_ms.filter(|w| *w > began) {
            return Ok((format!("export {machine}: asleep"), Some(w)));
        }
        let mut effects = 0;
        let turn = self.turn(machine, held, stop, began, &mut effects).await?;
        if let Some(r) = turn.report {
            self.tell_space(machine).await;
            return Ok((format!("export {machine}: {}", ending_word(r.ending)), None));
        }
        let now = self.clock.now_ms();
        let wake = turn.held.wake_ms.unwrap_or(now);
        Ok((
            format!(
                "export {machine}: {} effects, {} subrequests in {} s{}, next in {} s",
                effects,
                self.subrequests(),
                (now - began).max(0) / 1000,
                if stop { ", stopping" } else { "" },
                (wake - now).max(0) / 1000
            ),
            Some(wake),
        ))
    }

    /// Tells the space's object machine `machine` ended; a failure is only logged: its watch
    /// sums the run anyway.
    async fn tell_space(&self, machine: &str) {
        if let Some(o) = self.objects
            && let Err(e) = o.space().await
        {
            crate::log(&format!(
                "export {machine}: the space's object not told: {e}"
            ));
        }
    }

    /// Orders machine `machine` of run `parent` to its object: at once, or as a wake.
    async fn order(&self, machine: &str, parent: &str, now: bool) {
        let Some(o) = self.objects else {
            return;
        };
        match o.shard(machine, parent, now).await {
            Ok(_) => {}
            Err(e) => crate::log(&format!("export {machine}: its object not told: {e}")),
        }
    }

    /// Whether the slice begun at `began` is spent, after `effects` effects, before effects
    /// estimated to make `est` subrequests.
    fn deadline(&self, began: i64, effects: usize, est: u32) -> bool {
        self.clock.now_ms() - began >= SLICE_MS
            || effects >= EFFECTS_MAX
            || self.subrequests().saturating_add(est) > SUBREQUESTS_MAX
    }

    /// Takes a queued run: checked against the space now, its machines made (one per shard).
    /// Refused, it fails with why.
    async fn take(&self, k: &Kept) -> Result<Kept, String> {
        let now = self.clock.now_ms();
        let refused = self.admit(&k.job).err();
        let machines = match &refused {
            Some(_) => Vec::new(),
            None => k
                .job
                .shards(k.job.shard_count())
                .map_err(|p| p.to_string())?,
        };
        for j in &machines {
            if !self.state.has(&state_key(&j.run)).await? {
                let held = Held {
                    machine: Export::new(j.clone()).save(),
                    wake_ms: None,
                    ended: false,
                };
                put_json(self.state, &state_key(&j.run), &held).await?;
            }
        }
        let ids: Vec<String> = machines.into_iter().map(|j| j.run).collect();
        let ends = k.job.deadline_ms(now);
        // 0.21.7: with the space's other objects, each machine is stepped by its own.
        let apart = self.objects.is_some() && !ids.is_empty();
        update(self.state, &export_key(&k.run), |kept: &mut Kept| {
            if kept.status != "queued" {
                return Ok(false);
            }
            kept.updated_ms = Some(now);
            match &refused {
                Some(e) => {
                    kept.status = "failed".into();
                    kept.error = Some(e.clone());
                    kept.asked = None;
                    kept.wake_ms = None;
                }
                None => {
                    kept.status = "running".into();
                    kept.apart = apart;
                    kept.machines = ids.clone();
                    kept.started_ms = Some(now);
                    kept.ends_ms = Some(ends);
                    kept.wake_ms = Some(now);
                }
            }
            Ok(true)
        })
        .await?
        .ok_or_else(|| format!("export {} is gone", k.run))
    }

    /// Whether the space runs `job` now: the selection and settings admit it, the Worker binds
    /// its source, and the key's secrets are set.
    fn admit(&self, job: &JobSpec) -> Result<(), String> {
        pigeon_runtime_transport::exports::admit(self.record, self.settings, job)?;
        if !self.source.has(&job.source.bucket) {
            return Err(format!(
                "the Worker does not bind {}: approve the plan that binds it first",
                job.source.bucket
            ));
        }
        job.dest.destination().bind().map_err(|p| p.to_string())?;
        if self.keys.is_none() {
            return Err(format!(
                "the destination's key is not set: the owner sets {} with the passkey",
                if self.missing.is_empty() {
                    "the buckets.export selection's key_id and secret"
                } else {
                    &self.missing
                }
            ));
        }
        Ok(())
    }

    /// Steps run `k` within the slice begun at `began`: each of its machines whose time has
    /// come, for a run taken before 0.21.7; for one taken apart, its machines summed and their
    /// objects ordered (at once when it was just taken or a stop is asked). When it should be
    /// stepped next, and what it did in a line.
    async fn step_run(
        &self,
        k: &Kept,
        began: i64,
        effects: &mut usize,
    ) -> Result<(Option<i64>, String), String> {
        let fresh = k.status == "queued";
        let k = if fresh {
            self.take(k).await?
        } else {
            k.clone()
        };
        if k.ended() {
            return Ok((
                None,
                format!(
                    "export {}: {}{}",
                    k.run,
                    k.status,
                    k.error
                        .as_deref()
                        .map(|e| format!(": {e}"))
                        .unwrap_or_default()
                ),
            ));
        }
        let stop = k.asked.is_some();
        let mut wake = None;
        let mut counts = pigeon_buckets_export::Counts::default();
        let mut reports = Vec::new();
        let mut all_ended = true;
        let mut open = Vec::new();
        for id in &k.machines {
            let (held, _) = get_json::<S, Held>(self.state, &state_key(id))
                .await?
                .ok_or_else(|| format!("machine {id} is not kept"))?;
            let now = self.clock.now_ms();
            let due = stop || held.wake_ms.is_none_or(|w| w <= now);
            // A machine of a run taken apart is its own object's to step.
            let turn = if !k.apart && !held.ended && due && !self.deadline(began, *effects, 1) {
                self.turn(id, held, stop, began, effects).await?
            } else {
                Turn { held, report: None }
            };
            let report = match turn.report {
                Some(r) => Some(r),
                None if turn.held.ended => get_json::<S, Report>(self.state, &report_key(id))
                    .await?
                    .map(|(r, _)| r),
                None => None,
            };
            match report {
                Some(r) => {
                    add_counts(&mut counts, &r.counts);
                    reports.push(r);
                }
                None => {
                    all_ended = false;
                    open.push(id.clone());
                    let m = Export::load(turn.held.machine).map_err(|p| p.to_string())?;
                    add_counts(&mut counts, &m.counts);
                    wake = soonest(
                        wake,
                        Some(turn.held.wake_ms.unwrap_or_else(|| self.clock.now_ms())),
                    );
                }
            }
        }
        if k.apart && !all_ended {
            for id in &open {
                self.order(id, &k.run, fresh || stop).await;
            }
            // The space's object looks again at the watch's pace, whenever the machines wake.
            wake = Some(self.clock.now_ms() + WATCH_MS);
        }
        let now = self.clock.now_ms();
        let summary: Option<Summary> =
            (all_ended && !k.machines.is_empty()).then(|| summarize(&k.run, &reports));
        if let Some(s) = &summary {
            put_json(self.state, &summary_key(&k.run), s).await?;
        }
        let status = match &summary {
            Some(s) => ending_word(s.ending).to_owned(),
            None if stop => "stopping".to_owned(),
            None => "running".to_owned(),
        };
        let error = summary.as_ref().and_then(|s| {
            s.problems
                .iter()
                .find(|p| p.is_error())
                .map(|p| p.message.clone())
        });
        let complete = summary.as_ref().map(|s| s.complete && !s.dry_run);
        let asked = k.asked.clone();
        update(self.state, &export_key(&k.run), |kept: &mut Kept| {
            kept.status = status.clone();
            kept.figures = counts.clone();
            kept.updated_ms = Some(now);
            kept.wake_ms = wake;
            if summary.is_some() {
                kept.error = error.clone();
                kept.complete = complete;
                // The stop done; one asked since is moot.
                kept.asked = None;
            } else if kept.asked.is_none() && asked.is_some() {
                kept.asked = asked.clone();
            }
            Ok(true)
        })
        .await?;
        let line = format!(
            "export {}: {status}{}{}",
            k.run,
            if k.apart && summary.is_none() {
                format!(", {} of {} machine(s) apart", open.len(), k.machines.len())
            } else {
                String::new()
            },
            wake.map(|w| format!(", next in {} s", (w - now).max(0) / 1000))
                .unwrap_or_default()
        );
        Ok((wake, line))
    }

    async fn hold(&self, id: &str, m: &Export, wake_ms: Option<i64>) -> Result<Held, String> {
        let held = Held {
            machine: m.save(),
            wake_ms,
            ended: false,
        };
        put_json(self.state, &state_key(id), &held).await?;
        Ok(held)
    }

    /// One machine's turn: stepped until it sleeps, ends, or the alarm's slice is spent.
    async fn turn(
        &self,
        id: &str,
        held: Held,
        stop: bool,
        began: i64,
        effects: &mut usize,
    ) -> Result<Turn, String> {
        let mut m = Export::load(held.machine).map_err(|p| p.to_string())?;
        if stop {
            m.stop();
        }
        // A pause is over (its time came, or a stop was asked): answered done.
        let mut outcome = sleeping(&m).then_some(Outcome::Reply(Done::Done));
        loop {
            let env = self.clock.env();
            match m.step(&env, outcome.take()) {
                Step::Do(asked) => {
                    *effects += 1;
                    if self.deadline(began, *effects, cost(&asked)) {
                        // Saved with its effects asked: they are asked again next time.
                        let held = self.hold(id, &m, Some(self.clock.now_ms())).await?;
                        return Ok(Turn { held, report: None });
                    }
                    let mut ask = None;
                    for e in &asked {
                        match e {
                            Effect::Ask(a) => ask = Some(a.clone()),
                            Effect::Common(Common::Checkpoint) => {
                                self.hold(id, &m, None).await?;
                            }
                            Effect::Common(Common::Sleep { ms }) => {
                                let ms = i64::try_from(*ms).unwrap_or(i64::MAX);
                                let wake = self.clock.now_ms().saturating_add(ms);
                                let held = self.hold(id, &m, Some(wake)).await?;
                                return Ok(Turn { held, report: None });
                            }
                            Effect::Common(_) => {}
                        }
                    }
                    outcome = Some(match &ask {
                        Some(a) => self.answer(&env, &m.job, a).await,
                        None => Outcome::Reply(Done::Done),
                    });
                }
                Step::Wait => {
                    let held = self.hold(id, &m, Some(self.clock.now_ms())).await?;
                    return Ok(Turn { held, report: None });
                }
                Step::Done(r) => {
                    put_json(self.state, &report_key(id), &r).await?;
                    let held = Held {
                        machine: m.save(),
                        wake_ms: None,
                        ended: true,
                    };
                    put_json(self.state, &state_key(id), &held).await?;
                    return Ok(Turn {
                        held,
                        report: Some(r),
                    });
                }
            }
        }
    }

    fn keys(&self) -> Result<&Keys, String> {
        self.keys.as_ref().ok_or_else(|| {
            format!(
                "the destination's key is not set: the owner sets {} with the passkey",
                self.missing
            )
        })
    }

    /// B2's authorization of the key: its token kept in this isolate, the rest answered.
    async fn authorize(&self, env: &Env) -> Result<Value, Fail> {
        let keys = self.keys()?;
        let basic = STANDARD.encode(format!("{}:{}", keys.access_key_id, keys.secret_access_key));
        self.one();
        let r = self
            .web
            .send(
                "GET",
                AUTHORIZE_URL,
                &[("authorization".into(), format!("Basic {basic}"))],
                Vec::new(),
            )
            .await?;
        if r.status == 401 {
            return Err(format!(
                "B2 refused the key (HTTP 401): check the secrets {}",
                if self.missing.is_empty() {
                    "the selection names"
                } else {
                    &self.missing
                }
            )
            .into());
        }
        if !ok(&r) {
            return Err(refused(
                env,
                &r,
                format!("B2's authorization: HTTP {}", r.status),
            ));
        }
        let mut v: Value = serde_json::from_slice(&r.body)
            .map_err(|e| format!("B2's authorization does not read: {e}"))?;
        let token = v
            .as_object_mut()
            .and_then(|o| o.remove("authorizationToken"))
            .and_then(|t| t.as_str().map(str::to_owned))
            .ok_or("B2's authorization has no token")?;
        *self.authorized.borrow_mut() = Some(Authorized {
            token,
            answer: v.clone(),
        });
        Ok(v)
    }

    fn dest(&self, job: &JobSpec) -> Result<(Endpoint, String), String> {
        let d = job.dest.destination().bind().map_err(|p| p.to_string())?;
        Ok((d.endpoint(), d.bucket))
    }

    async fn send(&self, req: &pigeon_buckets_s3::Request, body: Vec<u8>) -> Result<Sent, String> {
        self.one();
        self.web
            .send(&req.method, &req.url, &req.headers, body)
            .await
    }

    /// The outcome of `ask` for `job`.
    async fn answer(&self, env: &Env, job: &JobSpec, ask: &Ask) -> Outcome {
        match self.answer_or(env, job, ask).await {
            Ok(o) => o,
            Err(Fail(problems)) => Outcome::Reply(Done::Failed { problems }),
        }
    }

    async fn answer_or(&self, env: &Env, job: &JobSpec, ask: &Ask) -> Result<Outcome, Fail> {
        let answer = |a: Answer| Ok(Outcome::Answer(a));
        let p = |p: Problems| p.to_string();
        match ask {
            Ask::CheckKey => answer(Answer::Authorized {
                value: self.authorize(env).await?,
            }),
            Ask::Lock => {
                if self.authorized.borrow().is_none() {
                    self.authorize(env).await?;
                }
                let (token, auth) = {
                    let a = self.authorized.borrow();
                    let a = a.as_ref().ok_or("not authorized")?;
                    (a.token.clone(), a.answer.clone())
                };
                let req = list_buckets(&auth, &job.dest.bucket).map_err(p)?;
                self.one();
                let r = self
                    .web
                    .send(
                        &req.method,
                        &req.url,
                        &[
                            ("authorization".into(), token),
                            ("content-type".into(), "application/json".into()),
                        ],
                        req.body.to_string().into_bytes(),
                    )
                    .await?;
                if !ok(&r) {
                    return Err(refused(
                        env,
                        &r,
                        format!("B2's b2_list_buckets: HTTP {}", r.status),
                    ));
                }
                let value = serde_json::from_slice(&r.body)
                    .map_err(|e| format!("b2_list_buckets does not read: {e}"))?;
                answer(Answer::Buckets { value })
            }
            Ask::ListSource {
                prefix,
                start_after,
                cursor,
                limit,
            } => {
                self.one();
                let (objects, next) = self
                    .source
                    .list(
                        &job.source.bucket,
                        prefix,
                        start_after.as_deref(),
                        cursor.as_deref(),
                        *limit,
                    )
                    .await?;
                answer(Answer::Listed { objects, next })
            }
            Ask::ListDest {
                prefix,
                token,
                limit,
            } => {
                let (ep, bucket) = self.dest(job)?;
                let req = list_objects(
                    env,
                    &ep,
                    &bucket,
                    Some(prefix),
                    None,
                    *limit,
                    token.as_deref(),
                    self.keys()?,
                );
                let r = self.send(&req, Vec::new()).await?;
                if !ok(&r) {
                    return Err(refused_s3(env, &r));
                }
                let l = parse_list_objects(&r.text()).map_err(p)?;
                answer(Answer::Listed {
                    objects: l
                        .objects
                        .into_iter()
                        .map(|o| Entry {
                            key: o.key,
                            size: o.size,
                            etag: None,
                        })
                        .collect(),
                    next: l.next,
                })
            }
            Ask::Head { keys } => {
                let (ep, bucket) = self.dest(job)?;
                let k = self.keys()?;
                let heads = keys.iter().map(|key| {
                    let req = head_object(env, &ep, &bucket, key, k);
                    async move { (key, self.send(&req, Vec::new()).await) }
                });
                let mut objects = Vec::new();
                for (key, r) in join_all(heads).await {
                    let r = r?;
                    match r.status {
                        404 => {}
                        s if (200..300).contains(&s) => {
                            let size = r
                                .header("content-length")
                                .and_then(|l| l.trim().parse().ok())
                                .ok_or_else(|| format!("HEAD {key}: no content-length"))?;
                            objects.push(Found {
                                key: key.clone(),
                                size,
                                sha256: r
                                    .header(&format!("x-amz-meta-{META_SHA256}"))
                                    .map(|s| s.trim().to_owned()),
                            });
                        }
                        _ => return Err(refused(env, &r, head_failed(key, &r))),
                    }
                }
                answer(Answer::Heads { objects })
            }
            Ask::Put {
                source_key,
                dest_key,
                size,
                etag,
                if_none_match,
            } => {
                self.one();
                let bytes = match self
                    .source
                    .get(&job.source.bucket, source_key, etag.as_deref(), None)
                    .await?
                {
                    Got::Gone => return answer(Answer::SourceChanged { size: None }),
                    Got::Changed { size } => {
                        return answer(Answer::SourceChanged { size: Some(size) });
                    }
                    Got::Bytes(b) if b.len() as u64 != *size => {
                        return answer(Answer::SourceChanged {
                            size: Some(b.len() as u64),
                        });
                    }
                    Got::Bytes(b) => b,
                };
                let h = sha256_hex(&bytes);
                let (ep, bucket) = self.dest(job)?;
                let req = put_object(
                    env,
                    &ep,
                    &bucket,
                    dest_key,
                    *size,
                    &Payload::Sha256(h.clone()),
                    &[(META_SHA256.to_owned(), h.clone())],
                    *if_none_match,
                    self.keys()?,
                )
                .map_err(p)?;
                let r = self.send(&req, bytes).await?;
                match r.status {
                    412 => answer(Answer::Exists),
                    _ if ok(&r) => answer(Answer::Put { sha256: h }),
                    _ => Err(refused_s3(env, &r)),
                }
            }
            Ask::CreateMultipart {
                dest_key,
                if_none_match,
            } => {
                let (ep, bucket) = self.dest(job)?;
                let req = create_multipart_upload(
                    env,
                    &ep,
                    &bucket,
                    dest_key,
                    &[],
                    *if_none_match,
                    self.keys()?,
                )
                .map_err(p)?;
                let r = self.send(&req, Vec::new()).await?;
                match r.status {
                    412 => answer(Answer::Exists),
                    _ if ok(&r) => answer(Answer::Created {
                        upload_id: parse_initiate_multipart(&r.text()).map_err(p)?,
                    }),
                    _ => Err(refused_s3(env, &r)),
                }
            }
            Ask::PutPart {
                source_key,
                etag,
                dest_key,
                upload_id,
                part,
                offset,
                length,
                last,
                sha_state,
            } => {
                self.one();
                let bytes = match self
                    .source
                    .get(
                        &job.source.bucket,
                        source_key,
                        etag.as_deref(),
                        Some((*offset, *length)),
                    )
                    .await?
                {
                    Got::Gone => return answer(Answer::SourceChanged { size: None }),
                    Got::Changed { size } => {
                        return answer(Answer::SourceChanged { size: Some(size) });
                    }
                    Got::Bytes(b) if b.len() as u64 != *length => {
                        return answer(Answer::SourceChanged { size: None });
                    }
                    Got::Bytes(b) => b,
                };
                let mut state = sha_state.clone();
                let (sha_state, sha256) = if *last {
                    let sha = state
                        .clone()
                        .finish(&bytes)
                        .ok_or("the object's SHA-256 does not finish on this part")?;
                    (None, Some(sha))
                } else {
                    state
                        .update(&bytes)
                        .ok_or("a part is not a whole number of SHA-256 blocks")?;
                    (Some(state), None)
                };
                let (ep, bucket) = self.dest(job)?;
                let req = upload_part(
                    env,
                    &ep,
                    &bucket,
                    dest_key,
                    upload_id,
                    *part,
                    *length,
                    &Payload::Sha256(sha256_hex(&bytes)),
                    self.keys()?,
                )
                .map_err(p)?;
                let r = self.send(&req, bytes).await?;
                if !ok(&r) {
                    return Err(refused_s3(env, &r));
                }
                answer(Answer::PartPut {
                    etag: etag_of(&r.headers).map_err(p)?,
                    sha_state,
                    sha256,
                })
            }
            Ask::Complete {
                dest_key,
                upload_id,
                parts,
            } => {
                let (ep, bucket) = self.dest(job)?;
                let parts: Vec<(u32, String)> = parts
                    .iter()
                    .map(|PartDone { number, etag }| (*number, etag.clone()))
                    .collect();
                let (req, body) = complete_multipart_upload(
                    env,
                    &ep,
                    &bucket,
                    dest_key,
                    upload_id,
                    &parts,
                    self.keys()?,
                )
                .map_err(p)?;
                let r = self.send(&req, body.into_bytes()).await?;
                if !ok(&r) {
                    return Err(refused_s3(env, &r));
                }
                parse_complete_multipart(&r.text()).map_err(p)?;
                Ok(Outcome::Reply(Done::Done))
            }
            Ask::Abort {
                dest_key,
                upload_id,
            } => {
                let (ep, bucket) = self.dest(job)?;
                let req =
                    abort_multipart_upload(env, &ep, &bucket, dest_key, upload_id, self.keys()?)
                        .map_err(p)?;
                let r = self.send(&req, Vec::new()).await?;
                if ok(&r) || r.status == 404 {
                    Ok(Outcome::Reply(Done::Done))
                } else {
                    Err(refused_s3(env, &r))
                }
            }
        }
    }
}
