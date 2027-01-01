//! The dehydrator: `buckets.dehydrate`'s host in the Worker, stepped by the space's
//! `Importer` object (its alarm, and the `/dehydrate` order that wakes it) and each machine by
//! an `Importer` object of its own (`<space>/dehydrate/<machine>`), written against
//! [`super::ports`] and [`Store`] so it runs natively in tests. It answers each effect as the
//! `buckets.dehydrate` README's host contract says:
//!
//! - **`mail_refs`**: every SHA-256 the space's mail names, gathered once per run (the parent's)
//!   and kept at [`super::mail_key`]: under the mail prefix (`mail/` in the data bucket), every
//!   key of `blobs/sha256/` (the bytes mail holds), and every 64-hex string in the key and the
//!   JSON of every object of `index/records/`, `index/lines/`, `index/deliveries/` and
//!   `derived/` (a record's message and text, a line's blob, a parsed message's HTML and
//!   attachments). Listed a page at a time across slices; answered only once every page is
//!   read, so a run never judges without it. Over-inclusion only keeps more.
//! - **`page`**: the content index ([`super::index`]), the space's object's own or asked of it;
//!   `stored` filled for a blob a dehydrate purged, by a HEAD of its key in the space's bucket.
//! - **`rendition`** (0.23.4): each record the index names, read from the space's content
//!   bucket, and its copy's size and SHA-256 there now, by `content.renditions::replaced`. The
//!   SHA-256 is the one R2 checked the bytes by when they were put; a copy put in parts has
//!   none, and is read back by ranges and hashed, the state kept as a read's.
//! - **`head`**, **`read`**, **`lock`**: B2's S3 API, signed with the B2 account's read key (a
//!   lock with its lock key), every request uncached. A read goes by 16 MiB ranges (the range
//!   unsigned), the SHA-256 state kept at [`super::read_key`] between slices. A lock reads the
//!   retention, never shortens it (`buckets.s3::never_shortens`), puts it with its
//!   `Content-MD5` and reads it back. A throttle (`503`, `429`, `SlowDown`) is answered
//!   `buckets.s3.slow_down` with its `Retry-After`.
//! - **`export_record`**: the multipart lines of the export reports kept in the state bucket.
//! - **`mark`**, **`tombstone`**: upserts in the index; a tombstone open or purged marks the
//!   blob's key at [`super::dehydrated_key`] (a restored one unmarks it).
//! - **`delete`**: only `blobs/sha256/<2>/<2>/<64 hex>`, the content-addressed key of its
//!   SHA-256, in the space's content bucket; absent is done. Mail's own keys are never named.
//! - **Taking a run**: checked against the selection (`transport::dehydrates::admit`), its mode
//!   approved, each B2 account's read key authorized and read-only, a lock's lock key checked
//!   by `buckets.backblaze::check_lock_authorization`, and a bucket's default retention by
//!   `check_default_retention` (a warning in an inventory, required before a purge).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pigeon_buckets::Keys;
use pigeon_buckets_backblaze::{
    AUTHORIZE_URL, Destination, READ_CAPABILITIES, check_default_retention,
    check_lock_authorization, list_buckets, parse_lock,
};
use pigeon_buckets_dehydrate::{
    Answer, Ask, Dehydrate, Effect, Found, Indexed, JobSpec, Mode, Outcome, Report,
};
use pigeon_buckets_s3::{
    Decision, Endpoint, get_object, get_object_retention, head_object, never_shortens,
    parse_head_lock, parse_object_retention, parse_put_retention, put_object_retention,
};
use pigeon_content::{Sha256Hash, Sha256State, Tombstone, blob_key, blob_sha256};
use pigeon_content_dehydrate::{Location, Mark, MarkState, Rendition};
use pigeon_content_renditions::{
    Outcome as Made, Record as MadeRecord, Stored, links_prefix, replaced,
};
use pigeon_kit::machine::{Common, Machine, Reply as Done};
use pigeon_kit::problem::Code;
use pigeon_kit::{Env, Problem, Problems, Step};
use pigeon_spaces::Record;
use pigeon_spaces::host::HostSettings;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::index::PageAsk;
use super::ports::{Index, NoObjects, Objects, Sent, Web};
use super::{
    Dehydrated, Kept, Summary, add_counts, dehydrate_key, dehydrated_key, ending_word, kept_all,
    kept_of, mail_key, read_key, report_key, state_key, summarize, summary_key,
};
use crate::import::ports::Clock;
use crate::store::{Store, get_json, put_json, update};

/// How long one slice steps.
pub const SLICE_MS: i64 = crate::export::host::SLICE_MS;
/// The most effects one slice answers.
pub const EFFECTS_MAX: usize = crate::export::host::EFFECTS_MAX;
/// The subrequests past which a slice asks no more.
pub const SUBREQUESTS_MAX: u32 = crate::export::host::SUBREQUESTS_MAX;
/// How often the space's object sums a run and orders its machines' objects again.
pub const WATCH_MS: i64 = crate::export::host::WATCH_MS;
/// The bytes one ranged read of a copy asks.
pub const READ_RANGE: u64 = 16 << 20;
/// How long a queued run waits for its mode's write before it fails.
pub const MODE_WAIT_MS: i64 = 15 * 60_000;
/// The problem of an effect the host could not do.
pub const DEHYDRATE: Code = Code::new("runtime.dehydrate");
/// The mail prefixes whose objects' JSON names blobs; `blobs/sha256/` is read by its keys.
pub const MAIL_PREFIXES: &[&str] = &[
    "blobs/sha256/",
    "index/records/",
    "index/lines/",
    "index/deliveries/",
    "derived/",
];
/// The `x-amz-meta-` name of a copy's SHA-256.
pub const META_SHA256: &str = "sha256";

/// What the export reports recorded of their multipart copies: by B2 account and
/// `<bucket>/<key>`, the size and SHA-256.
type Exported = BTreeMap<(String, String), (u64, String)>;

/// A machine as kept at [`state_key`].
#[derive(Debug, Serialize, Deserialize)]
pub struct Held {
    pub machine: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_ms: Option<i64>,
    #[serde(default)]
    pub ended: bool,
}

/// The mail references being gathered, as kept at [`mail_key`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailScan {
    /// Which of [`MAIL_PREFIXES`] is listed now.
    #[serde(default)]
    pub at: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Keys of the page in hand still to read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<String>,
    /// Objects read so far.
    #[serde(default)]
    pub read: u64,
    #[serde(default)]
    pub sha256s: BTreeSet<String>,
    /// Every prefix listed to its end and every object read.
    #[serde(default)]
    pub done: bool,
}

/// A copy's read in hand, as kept at [`read_key`] between slices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub location: Location,
    pub size: u64,
    pub state: Sha256State,
}

/// A B2 key's authorization: its token (this isolate's only) and the rest.
struct Authorized {
    token: String,
    answer: Value,
}

/// Why an effect failed: its problems, a throttle among them told apart.
pub struct Fail(pub Problems);

impl From<String> for Fail {
    fn from(message: String) -> Self {
        Fail(Problems::one(Problem::error(DEHYDRATE, message)))
    }
}

impl From<&str> for Fail {
    fn from(message: &str) -> Self {
        Fail::from(message.to_owned())
    }
}

impl From<Problems> for Fail {
    fn from(p: Problems) -> Self {
        Fail(p)
    }
}

/// What an effect came to: its outcome, or more of it to do in the next slice.
enum Got {
    Outcome(Outcome),
    Pending,
}

/// What one range of a read came to.
enum Ranged {
    Bytes(Vec<u8>),
    /// The copy is gone, or not of its size: the read starts over, if at all.
    Changed(String),
}

fn ok(s: &Sent) -> bool {
    (200..300).contains(&s.status)
}

/// B2's answer `r` that is not the call's, said as `message`: a throttle as
/// `buckets.s3.slow_down` with its `Retry-After`.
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

fn sleeping(m: &Dehydrate) -> bool {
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

/// The subrequests the effects `asked` make at most (a page's HEADs of purged blobs, a
/// lock's three), and the machine's save.
fn cost(asked: &[Effect]) -> u32 {
    let each = |e: &Effect| match e {
        Effect::Ask(Ask::Page { limit, .. }) => limit.saturating_add(1),
        Effect::Ask(Ask::Rendition { records, .. }) => {
            u32::try_from(records.len().saturating_mul(2)).unwrap_or(u32::MAX)
        }
        Effect::Ask(Ask::Lock { .. }) => 4,
        Effect::Ask(Ask::Mark { .. } | Ask::Tombstone { .. }) => 3,
        // Gathered or read a part at a time: each checks its own budget.
        Effect::Ask(Ask::MailRefs { .. } | Ask::Read { .. }) => 2,
        Effect::Ask(_) | Effect::Common(Common::Checkpoint) => 1,
        Effect::Common(_) => 0,
    };
    asked.iter().map(each).fold(1, u32::saturating_add)
}

/// Every 64-hex string in `text`, lowercased: the SHA-256s a mail object names.
pub fn hex64(text: &str, into: &mut BTreeSet<String>) {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_hexdigit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_hexdigit() {
            i += 1;
        }
        if i - start == 64 {
            into.insert(text[start..i].to_ascii_lowercase());
        }
    }
}

/// What a machine's turn came to.
struct Turn {
    held: Held,
    report: Option<Report>,
}

/// The dehydrator over its ports, for one alarm or order.
pub struct Dehydrator<'a, S, W, C, I, O = NoObjects> {
    pub record: &'a Record,
    pub settings: &'a HostSettings,
    /// The console's state bucket.
    pub state: &'a S,
    /// The space's content bucket (`blobs/sha256/…`).
    pub content: &'a S,
    /// The space's mail, under its prefix.
    pub mail: &'a S,
    pub web: &'a W,
    pub clock: &'a C,
    pub index: &'a I,
    /// The Worker secrets the selection's `keys` name, by name: only those set.
    pub secrets: &'a BTreeMap<String, String>,
    objects: Option<&'a O>,
    authorized: RefCell<BTreeMap<(String, bool), Authorized>>,
    exports: RefCell<Option<Exported>>,
    sent: Cell<u32>,
    ops_at: usize,
}

impl<'a, S: Store, W: Web, C: Clock, I: Index> Dehydrator<'a, S, W, C, I, NoObjects> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        record: &'a Record,
        settings: &'a HostSettings,
        state: &'a S,
        content: &'a S,
        mail: &'a S,
        web: &'a W,
        clock: &'a C,
        index: &'a I,
        secrets: &'a BTreeMap<String, String>,
    ) -> Self {
        Dehydrator {
            record,
            settings,
            state,
            content,
            mail,
            web,
            clock,
            index,
            secrets,
            objects: None,
            authorized: RefCell::default(),
            exports: RefCell::default(),
            sent: Cell::new(0),
            ops_at: state.ops() + content.ops() + mail.ops(),
        }
    }
}

impl<'a, S, W, C, I, O> Dehydrator<'a, S, W, C, I, O> {
    /// The same dehydrator with the space's other objects: a run it takes is taken apart.
    pub fn with_objects<P>(self, objects: &'a P) -> Dehydrator<'a, S, W, C, I, P> {
        Dehydrator {
            record: self.record,
            settings: self.settings,
            state: self.state,
            content: self.content,
            mail: self.mail,
            web: self.web,
            clock: self.clock,
            index: self.index,
            secrets: self.secrets,
            objects: Some(objects),
            authorized: self.authorized,
            exports: self.exports,
            sent: self.sent,
            ops_at: self.ops_at,
        }
    }
}

impl<'a, S: Store, W: Web, C: Clock, I: Index, O: Objects> Dehydrator<'a, S, W, C, I, O> {
    /// The subrequests made so far: to B2 and to the buckets.
    pub fn subrequests(&self) -> u32 {
        let ops =
            (self.state.ops() + self.content.ops() + self.mail.ops()).saturating_sub(self.ops_at);
        self.sent
            .get()
            .saturating_add(u32::try_from(ops).unwrap_or(u32::MAX))
    }

    fn one(&self) {
        self.sent.set(self.sent.get().saturating_add(1));
    }

    fn deadline(&self, began: i64, effects: usize, est: u32) -> bool {
        self.clock.now_ms() - began >= SLICE_MS
            || effects >= EFFECTS_MAX
            || self.subrequests().saturating_add(est) > SUBREQUESTS_MAX
    }

    /// The space's object's alarm: takes every queued run and sums every run under way,
    /// stepping its machines here (none apart) or ordering their objects. What it did, and when
    /// it should be stepped next.
    pub async fn alarm(&self) -> (Vec<String>, Option<i64>) {
        let began = self.clock.now_ms();
        let kept = match kept_all(self.state).await {
            Ok(k) => k,
            Err(e) => {
                return (
                    vec![format!("dehydrates not read: {e}")],
                    Some(began + 60_000),
                );
            }
        };
        let (mut said, mut next, mut effects) = (Vec::new(), None, 0);
        for k in kept.iter().filter(|k| !k.ended()) {
            match self.step_run(k, began, &mut effects).await {
                Ok((wake, line)) => {
                    said.push(line);
                    next = soonest(next, wake);
                }
                Err(e) => {
                    said.push(format!("dehydrate {}: {e}", k.run));
                    next = soonest(next, Some(self.clock.now_ms() + 60_000));
                }
            }
        }
        (said, next)
    }

    /// The executor's watch on the space's object: every run taken apart and under way summed,
    /// its machines' objects ordered again.
    pub async fn watch(&self) -> Vec<String> {
        let began = self.clock.now_ms();
        let kept = match kept_all(self.state).await {
            Ok(k) => k,
            Err(e) => return vec![format!("dehydrates not read: {e}")],
        };
        let mut said = Vec::new();
        let mut effects = 0;
        for k in kept.iter().filter(|k| k.apart && !k.ended()) {
            match self.step_run(k, began, &mut effects).await {
                Ok((_, line)) => said.push(line),
                Err(e) => said.push(format!("dehydrate {}: {e}", k.run)),
            }
        }
        said
    }

    /// A machine's object's alarm: machine `machine` of run `parent`, stepped for one slice.
    pub async fn shard(&self, parent: &str, machine: &str) -> (String, Option<i64>) {
        match self.shard_or(parent, machine).await {
            Ok(x) => x,
            Err(e) => (
                format!("dehydrate {machine}: {e}"),
                Some(self.clock.now_ms() + 60_000),
            ),
        }
    }

    async fn shard_or(&self, parent: &str, machine: &str) -> Result<(String, Option<i64>), String> {
        let began = self.clock.now_ms();
        let Some((k, _)) = get_json::<S, Kept>(self.state, &dehydrate_key(parent)).await? else {
            return Ok((
                format!("dehydrate {machine}: run {parent} is not kept"),
                None,
            ));
        };
        if !k.apart || !k.machines.iter().any(|m| m == machine) {
            return Ok((
                format!("dehydrate {machine}: not a machine of run {parent} stepped apart"),
                None,
            ));
        }
        if k.ended() {
            return Ok((
                format!("dehydrate {machine}: run {parent} is {}", k.status),
                None,
            ));
        }
        let (held, _) = get_json::<S, Held>(self.state, &state_key(machine))
            .await?
            .ok_or_else(|| format!("machine {machine} is not kept"))?;
        if held.ended {
            self.tell_space(machine).await;
            return Ok((format!("dehydrate {machine}: ended"), None));
        }
        let stop = k.asked.is_some();
        if !stop && let Some(w) = held.wake_ms.filter(|w| *w > began) {
            return Ok((format!("dehydrate {machine}: asleep"), Some(w)));
        }
        let mut effects = 0;
        let turn = self.turn(machine, held, stop, began, &mut effects).await?;
        if let Some(r) = turn.report {
            self.tell_space(machine).await;
            return Ok((
                format!("dehydrate {machine}: {}", ending_word(r.ending)),
                None,
            ));
        }
        let now = self.clock.now_ms();
        let wake = turn.held.wake_ms.unwrap_or(now);
        Ok((
            format!(
                "dehydrate {machine}: {effects} effects, {} subrequests in {} s, next in {} s",
                self.subrequests(),
                (now - began).max(0) / 1000,
                (wake - now).max(0) / 1000
            ),
            Some(wake),
        ))
    }

    async fn tell_space(&self, machine: &str) {
        if let Some(o) = self.objects
            && let Err(e) = o.space().await
        {
            crate::log(&format!(
                "dehydrate {machine}: the space's object not told: {e}"
            ));
        }
    }

    async fn order(&self, machine: &str, parent: &str, now: bool) {
        let Some(o) = self.objects else {
            return;
        };
        if let Err(e) = o.shard(machine, parent, now).await {
            crate::log(&format!("dehydrate {machine}: its object not told: {e}"));
        }
    }

    /// Takes a queued run whose mode is approved: checked against the space and its keys,
    /// its machines made. Refused, it fails with why. One still waiting for its mode's write
    /// is left queued (failed after [`MODE_WAIT_MS`]).
    async fn take(&self, k: &Kept) -> Result<Kept, String> {
        let now = self.clock.now_ms();
        if !k.approved() && now - k.queued_ms < MODE_WAIT_MS {
            return Ok(k.clone());
        }
        let env = self.clock.env();
        let mut notes = Vec::new();
        let refused = if k.approved() {
            self.admit(&env, &k.job, &mut notes).await.err()
        } else {
            Some(format!(
                "its write content.dehydrate.{} was not approved beside its start",
                k.job.mode.name()
            ))
        };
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
                    machine: Dehydrate::new(j.clone()).save(),
                    wake_ms: None,
                    ended: false,
                };
                put_json(self.state, &state_key(&j.run), &held).await?;
            }
        }
        let ids: Vec<String> = machines.into_iter().map(|j| j.run).collect();
        let ends = k.job.deadline_ms(now);
        let apart = self.objects.is_some() && !ids.is_empty();
        update(self.state, &dehydrate_key(&k.run), |kept: &mut Kept| {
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
                    kept.notes = notes.clone();
                }
            }
            Ok(true)
        })
        .await?
        .ok_or_else(|| format!("dehydrate {} is gone", k.run))
    }

    /// Whether the space runs `job` now: the selection admits it, every B2 account's read key
    /// is set and read-only, a lock's lock key may set retention and nothing more, and before
    /// a purge every bucket keeps new files locked by default as long as the policy asks (a
    /// note in an inventory).
    async fn admit(&self, env: &Env, job: &JobSpec, notes: &mut Vec<String>) -> Result<(), String> {
        pigeon_runtime_transport::dehydrates::admit(self.record, self.settings, job)?;
        let s = pigeon_runtime_transport::dehydrates::selection(self.record)?;
        let lock = job.mode == Mode::Lock && !job.dry_run;
        for (account, bucket, prefix) in s.copies() {
            let region = s.region_of(&account).unwrap_or_default().to_owned();
            let name = account
                .strip_prefix(pigeon_content_dehydrate::ACCOUNT_PREFIX)
                .unwrap_or(&account)
                .to_owned();
            let answer = self
                .authorize(env, &account, false)
                .await
                .map_err(|Fail(p)| p.to_string())?;
            read_only(&answer, &bucket, &prefix)
                .map_err(|e| format!("{account}'s read key: {e}"))?;
            if lock {
                let answer = self
                    .authorize(env, &account, true)
                    .await
                    .map_err(|Fail(p)| p.to_string())?;
                let dest = Destination {
                    name: name.clone(),
                    region: region.clone(),
                    bucket: bucket.clone(),
                    prefix: prefix.clone(),
                };
                check_lock_authorization(&dest, &answer)
                    .map_err(|p| format!("{account}'s lock key: {p}"))?;
            }
            if matches!(job.mode, Mode::Inventory | Mode::Purge) {
                let held = self
                    .default_retention(env, &account, &bucket, job.policy.min_lock_days)
                    .await;
                match (held, job.mode) {
                    (Ok(()), _) => {}
                    (Err(e), Mode::Purge) if !job.dry_run => {
                        return Err(format!(
                            "{bucket}'s default retention: {e}: a purge needs every new file \
                             locked {} days by default",
                            job.policy.min_lock_days
                        ));
                    }
                    (Err(e), _) => notes.push(format!("{bucket}'s default retention: {e}")),
                }
            }
        }
        Ok(())
    }

    /// Whether B2 `bucket` locks new files by default for `min_days`.
    async fn default_retention(
        &self,
        env: &Env,
        account: &str,
        bucket: &str,
        min_days: u32,
    ) -> Result<(), String> {
        let lock_key = self.keys_of(account, true).is_ok();
        let answer = self
            .authorize(env, account, lock_key)
            .await
            .map_err(|Fail(p)| p.to_string())?;
        let token = self
            .authorized
            .borrow()
            .get(&(account.to_owned(), lock_key))
            .map(|a| a.token.clone())
            .ok_or("not authorized")?;
        let req = list_buckets(&answer, bucket).map_err(|p| p.to_string())?;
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
            return Err(format!("b2_list_buckets: HTTP {}", r.status));
        }
        let v: Value =
            serde_json::from_slice(&r.body).map_err(|e| format!("b2_list_buckets: {e}"))?;
        let lock = parse_lock(&v, bucket).map_err(|p| p.to_string())?;
        check_default_retention(&lock, min_days).map_err(|p| p.to_string())
    }

    /// Steps run `k` within the slice begun at `began`.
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
        if k.status == "queued" {
            return Ok((
                Some(self.clock.now_ms() + 60_000),
                format!("dehydrate {}: waits for its mode's write", k.run),
            ));
        }
        if k.ended() {
            return Ok((
                None,
                format!(
                    "dehydrate {}: {}{}",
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
        let mut counts = pigeon_buckets_dehydrate::Counts::default();
        let mut kept: BTreeMap<String, u64> = BTreeMap::new();
        let mut reports = Vec::new();
        let mut all_ended = true;
        let mut open = Vec::new();
        for id in &k.machines {
            let (held, _) = get_json::<S, Held>(self.state, &state_key(id))
                .await?
                .ok_or_else(|| format!("machine {id} is not kept"))?;
            let now = self.clock.now_ms();
            let due = stop || held.wake_ms.is_none_or(|w| w <= now);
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
                    for (why, n) in kept_of(&r) {
                        *kept.entry(why).or_default() += n;
                    }
                    reports.push(r);
                }
                None => {
                    all_ended = false;
                    open.push(id.clone());
                    let m = Dehydrate::load(turn.held.machine).map_err(|p| p.to_string())?;
                    add_counts(&mut counts, &m.counts);
                    for (why, n) in kept_of(&m.report()) {
                        *kept.entry(why).or_default() += n;
                    }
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
            wake = Some(self.clock.now_ms() + WATCH_MS);
        }
        let now = self.clock.now_ms();
        let summary: Option<Summary> =
            (all_ended && !k.machines.is_empty()).then(|| summarize(&k.run, k.job.mode, &reports));
        if let Some(s) = &summary {
            put_json(self.state, &summary_key(&k.run), s).await?;
            // The mail references gathered for the run are not kept past it.
            for id in &k.machines {
                self.state.delete(&mail_key(id)).await?;
            }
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
        let asked = k.asked.clone();
        update(self.state, &dehydrate_key(&k.run), |r: &mut Kept| {
            r.status = status.clone();
            r.figures = counts.clone();
            r.kept = kept.clone();
            r.updated_ms = Some(now);
            r.wake_ms = wake;
            if summary.is_some() {
                if error.is_some() {
                    r.error = error.clone();
                }
                r.asked = None;
            } else if r.asked.is_none() && asked.is_some() {
                r.asked = asked.clone();
            }
            Ok(true)
        })
        .await?;
        let line = format!(
            "dehydrate {}: {status}{}{}",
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

    async fn hold(&self, id: &str, m: &Dehydrate, wake_ms: Option<i64>) -> Result<Held, String> {
        let held = Held {
            machine: m.save(),
            wake_ms,
            ended: false,
        };
        put_json(self.state, &state_key(id), &held).await?;
        Ok(held)
    }

    /// One machine's turn: stepped until it sleeps, ends, or the slice is spent.
    async fn turn(
        &self,
        id: &str,
        held: Held,
        stop: bool,
        began: i64,
        effects: &mut usize,
    ) -> Result<Turn, String> {
        let mut m = Dehydrate::load(held.machine).map_err(|p| p.to_string())?;
        if stop {
            m.stop();
        }
        let mut outcome = sleeping(&m).then_some(Outcome::Reply(Done::Done));
        loop {
            let env = self.clock.env();
            match m.step(&env, outcome.take()) {
                Step::Do(asked) => {
                    *effects += 1;
                    if self.deadline(began, *effects, cost(&asked)) {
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
                        Some(a) => match self.answer(&env, id, &m.job, a, began).await {
                            Got::Outcome(o) => o,
                            Got::Pending => {
                                // Saved with its effect asked: asked again, and gone on with,
                                // next slice.
                                let held = self.hold(id, &m, Some(self.clock.now_ms())).await?;
                                return Ok(Turn { held, report: None });
                            }
                        },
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
                    self.state.delete(&read_key(id)).await?;
                    return Ok(Turn {
                        held,
                        report: Some(r),
                    });
                }
            }
        }
    }

    /// The Worker secrets of `account`'s read key (`lock` false) or lock key.
    fn keys_of(&self, account: &str, lock: bool) -> Result<Keys, String> {
        let s = pigeon_runtime_transport::dehydrates::selection(self.record)?;
        let k = s
            .keys_of(account)
            .ok_or_else(|| format!("{account} has no keys row in the selection"))?;
        let (id, secret) = if lock {
            match (&k.lock_key_id, &k.lock_secret) {
                (Some(i), Some(s)) => (i.clone(), s.clone()),
                _ => return Err(format!("{account}'s keys row names no lock key")),
            }
        } else {
            (k.read_key_id.clone(), k.read_secret.clone())
        };
        let get = |name: &str| {
            self.secrets.get(name).cloned().ok_or_else(|| {
                format!("${{{name}}} is not set: the owner sets it with the passkey")
            })
        };
        Ok(Keys {
            access_key_id: get(&id)?,
            secret_access_key: get(&secret)?,
        })
    }

    /// B2's authorization of `account`'s read key or lock key: its token kept in this isolate.
    async fn authorize(&self, env: &Env, account: &str, lock: bool) -> Result<Value, Fail> {
        if let Some(a) = self.authorized.borrow().get(&(account.to_owned(), lock)) {
            return Ok(a.answer.clone());
        }
        let keys = self.keys_of(account, lock)?;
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
                "B2 refused {account}'s {} key (HTTP 401): check the secrets its keys row names",
                if lock { "lock" } else { "read" }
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
        self.authorized.borrow_mut().insert(
            (account.to_owned(), lock),
            Authorized {
                token,
                answer: v.clone(),
            },
        );
        Ok(v)
    }

    fn endpoint(&self, account: &str) -> Result<Endpoint, String> {
        let s = pigeon_runtime_transport::dehydrates::selection(self.record)?;
        let region = s
            .region_of(account)
            .ok_or_else(|| format!("{account} has no region in the selection"))?;
        Ok(Endpoint {
            base: format!("https://s3.{region}.backblazeb2.com"),
            region: region.to_owned(),
        })
    }

    async fn send(&self, req: &pigeon_buckets_s3::Request, body: Vec<u8>) -> Result<Sent, String> {
        self.one();
        self.web
            .send(&req.method, &req.url, &req.headers, body)
            .await
    }

    async fn answer(&self, env: &Env, id: &str, job: &JobSpec, ask: &Ask, began: i64) -> Got {
        match self.answer_or(env, id, job, ask, began).await {
            Ok(g) => g,
            Err(Fail(problems)) => Got::Outcome(Outcome::Reply(Done::Failed { problems })),
        }
    }

    async fn answer_or(
        &self,
        env: &Env,
        id: &str,
        job: &JobSpec,
        ask: &Ask,
        began: i64,
    ) -> Result<Got, Fail> {
        let answer = |a: Answer| Ok(Got::Outcome(Outcome::Answer(a)));
        let done = || Ok(Got::Outcome(Outcome::Reply(Done::Done)));
        match ask {
            Ask::MailRefs { from, below } => {
                // Each shard keeps its own: shards start together, and R2 refuses several
                // writes of one object at once (10058).
                let Some(all) = self.mail_refs(&job.run, began).await? else {
                    return Ok(Got::Pending);
                };
                let sha256s = all
                    .into_iter()
                    .filter(|s| s.as_str() >= from.as_str())
                    .filter(|s| below.as_ref().is_none_or(|b| s.as_str() < b.as_str()))
                    .collect();
                answer(Answer::MailRefs { sha256s })
            }
            Ask::Page {
                from,
                after,
                below,
                limit,
                only,
            } => {
                let asked = PageAsk {
                    from: from.clone(),
                    after: after.clone(),
                    below: below.clone(),
                    limit: *limit,
                    only: only.clone(),
                };
                let v = self.index.ask(&json!({ "page": asked })).await?;
                let mut blobs: Vec<Indexed> = serde_json::from_value(v["blobs"].clone())
                    .map_err(|e| format!("the index's page does not read: {e}"))?;
                for b in &mut blobs {
                    let purged = b.blob.purged()
                        || b.mark
                            .as_ref()
                            .is_some_and(|m| m.state == MarkState::Purged);
                    if purged {
                        let key = blob_key(&b.blob.sha256).map_err(Fail)?;
                        b.stored = Some(self.content.has(&key).await?);
                    }
                }
                answer(Answer::Page {
                    blobs,
                    more: v["more"].as_bool().unwrap_or(false),
                })
            }
            Ask::Rendition { sha256, records } => self.rendition(id, sha256, records, began).await,
            Ask::Head { location } => {
                let ep = self.endpoint(&location.account)?;
                let keys = self.keys_of(&location.account, false)?;
                let req = head_object(env, &ep, &location.bucket, &location.key, &keys);
                let r = self.send(&req, Vec::new()).await?;
                match r.status {
                    404 => answer(Answer::Head { object: None }),
                    _ if ok(&r) => {
                        let size = r
                            .header("content-length")
                            .and_then(|l| l.trim().parse().ok())
                            .ok_or_else(|| format!("HEAD {}: no content-length", location.key))?;
                        let lock = parse_head_lock(&r.headers);
                        answer(Answer::Head {
                            object: Some(Found {
                                size,
                                sha256: lock
                                    .meta
                                    .get(META_SHA256)
                                    .map(|s| s.trim().to_ascii_lowercase()),
                                retain_until_ms: lock.retain_until_ms,
                                mode: lock.lock_mode.map(|m| m.as_str().to_ascii_lowercase()),
                            }),
                        })
                    }
                    s => Err(refused(env, &r, format!("HEAD {}: HTTP {s}", location.key))),
                }
            }
            Ask::ExportRecord { location } => {
                let (size, sha256) = self.export_record(location).await?.unzip();
                answer(Answer::ExportRecord { size, sha256 })
            }
            Ask::Read { location, size } => self.read(env, id, location, *size, began).await,
            Ask::Lock { location, until_ms } => {
                let ep = self.endpoint(&location.account)?;
                let keys = self.keys_of(&location.account, true)?;
                let get = |e: &Env| {
                    get_object_retention(e, &ep, &location.bucket, &location.key, None, &keys)
                };
                let r = self.send(&get(env).map_err(Fail)?, Vec::new()).await?;
                let current = parse_object_retention(
                    r.status,
                    &r.text(),
                    r.header("retry-after"),
                    env.now_ms,
                )
                .map_err(Fail)?;
                match never_shortens(current.as_ref(), *until_ms, env.now_ms).map_err(Fail)? {
                    Decision::Keep => {
                        let c = current.ok_or("a retention kept with none")?;
                        answer(Answer::Locked {
                            retain_until_ms: c.retain_until_ms,
                            mode: c.mode.as_str().to_ascii_lowercase(),
                        })
                    }
                    Decision::Set { retain_until_ms } => {
                        let (req, body) = put_object_retention(
                            env,
                            &ep,
                            &location.bucket,
                            &location.key,
                            None,
                            retain_until_ms,
                            &keys,
                        )
                        .map_err(Fail)?;
                        let r = self.send(&req, body.into_bytes()).await?;
                        parse_put_retention(
                            r.status,
                            &r.text(),
                            r.header("retry-after"),
                            env.now_ms,
                        )
                        .map_err(Fail)?;
                        let r = self.send(&get(env).map_err(Fail)?, Vec::new()).await?;
                        let now = parse_object_retention(
                            r.status,
                            &r.text(),
                            r.header("retry-after"),
                            env.now_ms,
                        )
                        .map_err(Fail)?
                        .ok_or("B2 reads back no retention after it was set")?;
                        answer(Answer::Locked {
                            retain_until_ms: now.retain_until_ms,
                            mode: now.mode.as_str().to_ascii_lowercase(),
                        })
                    }
                }
            }
            Ask::Mark { mark } => {
                self.index.ask(&json!({ "mark": mark })).await?;
                self.mark_served(mark).await?;
                done()
            }
            Ask::Tombstone { tombstone } => {
                self.index.ask(&json!({ "tombstone": tombstone })).await?;
                self.tombstone_served(tombstone).await?;
                done()
            }
            Ask::Delete { key } => {
                self.delete_blob(key).await?;
                done()
            }
        }
    }

    /// Whether one of the `records` gives the blob `sha256` a lighter copy that the space's
    /// content bucket holds now, whole and by its SHA-256.
    async fn rendition(
        &self,
        id: &str,
        sha256: &str,
        records: &[String],
        began: i64,
    ) -> Result<Got, Fail> {
        let prefix = links_prefix(sha256).map_err(Fail)?;
        let mut why = None;
        for key in records {
            if !key.starts_with(&prefix) {
                return Err(format!("{key} is not a record of {sha256}").into());
            }
            let Some(g) = self.content.get(key).await? else {
                why = Some("its record is not in the bucket".to_owned());
                continue;
            };
            let record = MadeRecord::read(key, &String::from_utf8_lossy(&g.bytes)).map_err(Fail)?;
            let stored = match record.output_key().map_err(Fail)? {
                None => None,
                Some(at) => match self.content.sum(&at).await? {
                    None => None,
                    Some((size, Some(sha))) => Some(Stored {
                        size,
                        sha256: Some(sha),
                    }),
                    Some((size, None)) => match self.hashed_here(id, &at, size, began).await? {
                        Some(sha) => Some(Stored {
                            size,
                            sha256: Some(sha),
                        }),
                        None => return Ok(Got::Pending),
                    },
                },
            };
            match (replaced(&record, sha256, stored.as_ref()), &record.result) {
                (Ok(()), Made::Rendered { output, .. }) => {
                    return Ok(Got::Outcome(Outcome::Answer(Answer::Rendition {
                        rendition: Some(Rendition {
                            sha256: output.sha256.clone(),
                            size: output.size,
                        }),
                        why: None,
                    })));
                }
                (Ok(()), Made::Passthrough { .. }) => {}
                (Err(p), _) => {
                    why = p.iter().next().map(|p| p.message.clone());
                }
            }
        }
        Ok(Got::Outcome(Outcome::Answer(Answer::Rendition {
            rendition: None,
            why,
        })))
    }

    /// The SHA-256 of the object at `key` of the space's content bucket, read back by ranges,
    /// the state kept between slices as a copy's read is; none while more is to read.
    async fn hashed_here(
        &self,
        id: &str,
        key: &str,
        size: u64,
        began: i64,
    ) -> Result<Option<String>, Fail> {
        let at = read_key(id);
        let location = Location {
            account: "space".into(),
            bucket: String::new(),
            key: key.to_owned(),
        };
        let mut h = match get_json::<S, Reading>(self.state, &at).await? {
            Some((r, _)) if r.location == location && r.size == size => {
                Sha256Hash::restore(&r.state).map_err(Fail)?
            }
            _ => Sha256Hash::new(),
        };
        let mut moved = false;
        while h.len() < size {
            if moved && self.deadline(began, 0, 2) {
                let r = Reading {
                    location,
                    size,
                    state: h.state(),
                };
                put_json(self.state, &at, &r).await?;
                return Ok(None);
            }
            moved = true;
            let offset = h.len();
            let len = READ_RANGE.min(size - offset);
            let got = self.content.range(key, offset, len).await?;
            match got {
                Some((bytes, whole)) if whole == size && bytes.len() as u64 == len => {
                    h.update(&bytes);
                }
                _ => {
                    self.state.delete(&at).await?;
                    return Err(format!("{key} changed while it was read").into());
                }
            }
        }
        if moved {
            self.state.delete(&at).await?;
        }
        Ok(Some(h.hex()))
    }

    /// Deletes the content blob at `key` of the space's content bucket: only the
    /// content-addressed key of a SHA-256 (`blobs/sha256/<2>/<2>/<64 hex>`), refused
    /// otherwise. Absent is done.
    pub async fn delete_blob(&self, key: &str) -> Result<(), Fail> {
        let refused = || Fail::from(format!("{key} is not a content blob's key: not deleted"));
        let sha = blob_sha256(key).map_err(|_| refused())?;
        if blob_key(sha).map_err(|_| refused())? != key {
            return Err(refused());
        }
        Ok(self.content.delete(key).await?)
    }

    /// The marker of `t`'s blob: open or purged marks it, restored unmarks it.
    async fn tombstone_served(&self, t: &Tombstone) -> Result<(), String> {
        use pigeon_content::State;
        let key = blob_key(&t.sha256).map_err(|p| p.to_string())?;
        let at = dehydrated_key(&key);
        match t.state {
            State::Restored => self.state.delete(&at).await,
            State::Open | State::Purged => {
                let location = get_json::<S, Dehydrated>(self.state, &at)
                    .await?
                    .and_then(|(d, _)| d.location);
                let d = Dehydrated {
                    sha256: t.sha256.clone(),
                    state: if t.state == State::Open {
                        "open".into()
                    } else {
                        "purged".into()
                    },
                    approval: t.approval.clone(),
                    location,
                    at_ms: t.at_ms,
                };
                put_json(self.state, &at, &d).await
            }
        }
    }

    /// The marker of `m`'s blob: its location once marked tombstoned or purged; unmarked once
    /// restored.
    async fn mark_served(&self, m: &Mark) -> Result<(), String> {
        let key = blob_key(&m.sha256).map_err(|p| p.to_string())?;
        let at = dehydrated_key(&key);
        match m.state {
            MarkState::Restored => self.state.delete(&at).await,
            MarkState::Tombstoned | MarkState::Purged => {
                if let Some((mut d, _)) = get_json::<S, Dehydrated>(self.state, &at).await?
                    && m.location.is_some()
                    && d.location != m.location
                {
                    d.location = m.location.clone();
                    put_json(self.state, &at, &d).await?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// What an export recorded of `location`: its size and SHA-256 (multipart copies only,
    /// whose SHA-256 is in no metadata).
    async fn export_record(&self, location: &Location) -> Result<Option<(u64, String)>, String> {
        if self.exports.borrow().is_none() {
            let mut out = BTreeMap::new();
            for l in self.state.list(crate::export::REPORTS).await? {
                let Some((r, _)) =
                    get_json::<S, pigeon_buckets_export::Report>(self.state, &l.key).await?
                else {
                    continue;
                };
                if r.dry_run {
                    continue;
                }
                for line in &r.multipart {
                    out.insert(
                        (
                            r.dest.account.clone(),
                            format!("{}/{}", r.dest.bucket, line.dest_key),
                        ),
                        (line.size, line.sha256.clone()),
                    );
                }
            }
            *self.exports.borrow_mut() = Some(out);
        }
        Ok(self.exports.borrow().as_ref().and_then(|m| {
            m.get(&(
                location.account.clone(),
                format!("{}/{}", location.bucket, location.key),
            ))
            .cloned()
        }))
    }

    /// The SHA-256s mail names, once every object is read; none while more is to read (kept
    /// at [`mail_key`] for the next slice).
    async fn mail_refs(&self, machine: &str, began: i64) -> Result<Option<BTreeSet<String>>, Fail> {
        let key = mail_key(machine);
        let mut scan = get_json::<S, MailScan>(self.state, &key)
            .await?
            .map(|(s, _)| s)
            .unwrap_or_default();
        let mut moved = false;
        while !scan.done {
            // Room for the scan's own save.
            if moved && self.deadline(began, 0, 2) {
                put_json(self.state, &key, &scan).await?;
                return Ok(None);
            }
            moved = true;
            if let Some(k) = scan.pending.pop() {
                let got = self.mail.get(&k).await?;
                if let Some(g) = got {
                    hex64(&String::from_utf8_lossy(&g.bytes), &mut scan.sha256s);
                }
                scan.read += 1;
                continue;
            }
            let Some(prefix) = MAIL_PREFIXES.get(scan.at) else {
                scan.done = true;
                break;
            };
            let page = self
                .mail
                .page(prefix, None, scan.cursor.as_deref(), 1000)
                .await?;
            for o in &page.objects {
                hex64(&o.key, &mut scan.sha256s);
                if *prefix != "blobs/sha256/" && o.key.ends_with(".json") {
                    scan.pending.push(o.key.clone());
                }
            }
            match page.cursor {
                Some(c) => scan.cursor = Some(c),
                None => {
                    scan.cursor = None;
                    scan.at += 1;
                }
            }
        }
        if moved {
            put_json(self.state, &key, &scan).await?;
        }
        Ok(Some(scan.sha256s))
    }

    /// Reads the copy at `location` by ranges and hashes it, the state kept between slices.
    async fn read(
        &self,
        env: &Env,
        id: &str,
        location: &Location,
        size: u64,
        began: i64,
    ) -> Result<Got, Fail> {
        let at = read_key(id);
        let mut h = match get_json::<S, Reading>(self.state, &at).await? {
            Some((r, _)) if r.location == *location && r.size == size => {
                Sha256Hash::restore(&r.state).map_err(Fail)?
            }
            _ => Sha256Hash::new(),
        };
        let ep = self.endpoint(&location.account)?;
        let keys = self.keys_of(&location.account, false)?;
        let kept = h.len();
        let save = |h: &Sha256Hash| Reading {
            location: location.clone(),
            size,
            state: h.state(),
        };
        while h.len() < size {
            if h.len() > kept && self.deadline(began, 0, 2) {
                put_json(self.state, &at, &save(&h)).await?;
                return Ok(Got::Pending);
            }
            let offset = h.len();
            let len = READ_RANGE.min(size - offset);
            match self
                .read_range(env, &ep, location, &keys, offset, len)
                .await
            {
                Ok(Ranged::Bytes(b)) => {
                    h.update(&b);
                }
                Ok(Ranged::Changed(why)) => {
                    self.state.delete(&at).await?;
                    return Err(why.into());
                }
                // Nothing read of it: tried again as any effect.
                Err(f) if h.is_empty() => return Err(f),
                // Part way: what is read is kept, and the run told how far it came.
                Err(Fail(problems)) => {
                    if h.len() > kept {
                        put_json(self.state, &at, &save(&h)).await?;
                    }
                    return Ok(Got::Outcome(Outcome::Answer(Answer::Reading {
                        read: h.len(),
                        problems,
                    })));
                }
            }
        }
        if size > 0 {
            self.state.delete(&at).await?;
        }
        Ok(Got::Outcome(Outcome::Answer(Answer::Read {
            size: h.len(),
            sha256: h.hex(),
        })))
    }

    /// One range of the copy at `location`: its bytes, or that the copy is no longer what was
    /// asked. A failure (a throttle among them) is the request's own.
    async fn read_range(
        &self,
        env: &Env,
        ep: &Endpoint,
        location: &Location,
        keys: &Keys,
        offset: u64,
        len: u64,
    ) -> Result<Ranged, Fail> {
        let req = get_object(
            env,
            ep,
            &location.bucket,
            &location.key,
            Some((offset, len)),
            keys,
        );
        let r = self.send(&req, Vec::new()).await?;
        if r.status == 404 {
            return Ok(Ranged::Changed(format!("{} is not in B2", location.key)));
        }
        if !ok(&r) {
            return Err(refused(
                env,
                &r,
                format!(
                    "GET {} (bytes {offset}+{len}): HTTP {}",
                    location.key, r.status
                ),
            ));
        }
        if r.body.len() as u64 != len {
            return Ok(Ranged::Changed(format!(
                "{} answered {} bytes at {offset}, not {len}: its size changed",
                location.key,
                r.body.len()
            )));
        }
        Ok(Ranged::Bytes(r.body))
    }
}

/// Whether B2's authorization `answer` is of a read-only key that reads `bucket` under
/// `prefix`: every capability one `buckets.backblaze` counts as reading (no write, no delete,
/// no retention), `readFiles` among them, the bucket allowed (or every bucket) and its name
/// prefix, if any, one `prefix` is under.
pub fn read_only(answer: &Value, bucket: &str, prefix: &str) -> Result<(), String> {
    let allowed = &answer["apiInfo"]["storageApi"]["allowed"];
    let caps: Vec<&str> = allowed["capabilities"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !caps.contains(&"readFiles") {
        return Err("it cannot read files (readFiles)".into());
    }
    if let Some(c) = caps.iter().find(|c| !READ_CAPABILITIES.contains(c)) {
        return Err(format!(
            "it may also {c}: a dehydrate reads with a read-only key"
        ));
    }
    match allowed["buckets"].as_array() {
        Some(b) if !b.iter().any(|x| x["name"].as_str() == Some(bucket)) => {
            return Err(format!("it does not read {bucket}"));
        }
        _ => {}
    }
    if let Some(p) = allowed["namePrefix"].as_str()
        && !prefix.starts_with(p)
    {
        return Err(format!("it reads only under {p}, not {prefix}"));
    }
    Ok(())
}

impl<'a, S: Store, W: Web, C: Clock, I: Index, O: Objects> Dehydrator<'a, S, W, C, I, O> {
    /// What the state bucket holds of run `run`, for tests and the status: its summary.
    pub async fn summary(&self, run: &str) -> Result<Option<Summary>, String> {
        Ok(get_json::<S, Summary>(self.state, &summary_key(run))
            .await?
            .map(|(s, _)| s))
    }
}
