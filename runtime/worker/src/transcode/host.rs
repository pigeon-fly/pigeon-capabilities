//! `media.transcode`'s host in the Worker, written against [`super::ports`] so it runs natively
//! in tests. Two objects share it:
//!
//! - **[`Runs`]**, in the space's `Importer` object: takes an approved run, makes its machines
//!   (one for each shard), orders each to an object of its own, and sums them, at the watch's
//!   pace and whenever one says it has ended.
//! - **[`Stepper`]**, in a machine's `Transcoder` object: steps that machine in slices, one
//!   effect at a time, and owns the one container its commands run in.
//!
//! A machine is saved in its object's own store before each effect on the container, so an
//! isolate that is lost asks the same effect again and no earlier one: an earlier one could
//! undo, in the container, what came after it. It is saved in the bucket at the end of each
//! slice, for the views.
//!
//! Each container is known by an id given when it is started and saved with the machine. An
//! effect asked of another, or of none, is answered `lost`.

use futures_util::future::try_join_all;
use pigeon_content_renditions::{Record, Row, links_prefix};
use pigeon_kit::machine::{Common, Machine as _, Reply as Done, Step};
use pigeon_kit::problem::{Code, Problem, Problems};
use pigeon_media_transcode::{
    Answer, Ask, Effect, Entry, Outcome, PIECES, Report, Seen, Text, Transcode,
};
use pigeon_spaces::Record as SpaceRecord;
use pigeon_spaces::host::HostSettings;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::ports::{Bucket, Container, Index, Objects, Own};
use super::shell::{Found, Go};
use super::{
    Kept, Summary, add_counts, ending_word, kept_all, report_key, run_key, state_key, summarize,
    summary_key,
};
use crate::import::ports::Clock;
use crate::store::{Store, get_json, put_json, update};

/// How long one slice steps; an effect begun in it is finished.
pub const SLICE_MS: i64 = 60_000;
/// How long one look waits for commands under way.
pub const WAIT_MS: u64 = 15_000;
/// The requests past which a slice asks no more, under Cloudflare's 1000 an invocation.
pub const REQUESTS_MAX: u32 = crate::import::together::SLICE_SUBREQUESTS;
/// How often the space's object sums a run and orders its machines' objects again.
pub const WATCH_MS: i64 = crate::import::APART_WATCH_MS;
/// The problem of an effect the host could not do.
pub const TRANSCODE: Code = Code::new("runtime.transcode");

/// The names in an object's own store: its machine, and the source its container may read.
const HELD: &str = "held";
pub const IN_HAND: &str = "in_hand";

/// A machine as kept: in its object's own store, and at [`state_key`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Held {
    pub machine: Value,
    /// When it is stepped next (a `sleep`'s end); none to step it at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_ms: Option<i64>,
    /// Its report is kept at [`report_key`].
    #[serde(default)]
    pub ended: bool,
    /// The container it had when it was saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
}

fn soonest(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, y) => x.or(y),
    }
}

/// The space's runs, for one alarm or order of its `Importer` object.
pub struct Runs<'a, S, C, O> {
    pub record: &'a SpaceRecord,
    pub settings: &'a HostSettings,
    pub state: &'a S,
    pub clock: &'a C,
    pub objects: &'a O,
}

impl<S: Store, C: Clock, O: Objects> Runs<'_, S, C, O> {
    /// Takes every queued run and sums every one under way, ordering its machines' objects:
    /// what it did, in lines, and when it should look again (none: nothing under way).
    pub async fn step(&self) -> (Vec<String>, Option<i64>) {
        let kept = match kept_all(self.state).await {
            Ok(k) => k,
            Err(e) => {
                let again = self.clock.now_ms() + 60_000;
                return (vec![format!("the runs were not read: {e}")], Some(again));
            }
        };
        let (mut said, mut next) = (Vec::new(), None);
        for k in kept.iter().filter(|k| !k.ended()) {
            let (line, wake) = match self.one(k).await {
                Ok(x) => x,
                Err(e) => (e, Some(self.clock.now_ms() + 60_000)),
            };
            said.push(format!("{}: {line}", k.run));
            next = soonest(next, wake);
        }
        (said, next)
    }

    /// Whether the space can run the job now.
    fn admit(&self, k: &Kept) -> Result<(), String> {
        pigeon_runtime_transport::transcodes::admit(self.record, self.settings, &k.job)?;
        if !self.objects.bound() {
            return Err(
                "this Worker has no container for media: approve the plan that sets it up first"
                    .into(),
            );
        }
        Ok(())
    }

    /// Takes a queued run: checked against the space as it is now, its machines made.
    async fn take(&self, k: &Kept) -> Result<Kept, String> {
        let now = self.clock.now_ms();
        let jobs = match self.admit(k) {
            Ok(()) => k.job.split_up().map_err(|p| p.to_string()),
            Err(e) => Err(e),
        };
        let mut ids = Vec::new();
        for j in jobs.iter().flatten() {
            if !self.state.has(&state_key(&j.run)).await? {
                let held = Held {
                    machine: Transcode::new(j.clone()).save(),
                    wake_ms: None,
                    ended: false,
                    container: None,
                };
                put_json(self.state, &state_key(&j.run), &held).await?;
            }
            ids.push(j.run.clone());
        }
        update(self.state, &run_key(&k.run), |kept: &mut Kept| {
            if kept.status != "queued" {
                return Ok(false);
            }
            kept.updated_ms = Some(now);
            match &jobs {
                Err(e) => {
                    kept.status = "failed".into();
                    kept.error = Some(e.clone());
                    kept.asked = None;
                }
                Ok(_) => {
                    kept.status = "running".into();
                    kept.machines = ids.clone();
                    kept.started_ms = Some(now);
                    kept.ends_ms = Some(k.job.deadline_ms(now));
                }
            }
            Ok(true)
        })
        .await?
        .ok_or_else(|| "its record is gone".to_owned())
    }

    /// Sums a run, taking it first when it is queued.
    async fn one(&self, k: &Kept) -> Result<(String, Option<i64>), String> {
        let fresh = k.status == "queued";
        let k = if fresh {
            self.take(k).await?
        } else {
            k.clone()
        };
        if k.ended() {
            let why = k.error.as_deref().map(|e| format!(": {e}"));
            return Ok((format!("{}{}", k.status, why.unwrap_or_default()), None));
        }
        let stop = k.asked.is_some();
        let mut counts = pigeon_media_transcode::Counts::default();
        let mut reports = Vec::new();
        let mut open = Vec::new();
        for id in &k.machines {
            if let Some((r, _)) = get_json::<S, Report>(self.state, &report_key(id)).await? {
                add_counts(&mut counts, &r.counts);
                reports.push(r);
                continue;
            }
            open.push(id);
            let (held, _) = get_json::<S, Held>(self.state, &state_key(id))
                .await?
                .ok_or_else(|| format!("machine {id} is not kept"))?;
            let m = Transcode::load(held.machine).map_err(|p| p.to_string())?;
            add_counts(&mut counts, &m.counts);
        }
        for id in &open {
            if let Err(e) = self.objects.machine(id, &k.run, fresh || stop).await {
                crate::log(&format!("transcode {id}: its object was not told: {e}"));
            }
        }
        let now = self.clock.now_ms();
        let summary: Option<Summary> = open.is_empty().then(|| summarize(&k.run, &reports));
        if let Some(s) = &summary {
            put_json(self.state, &summary_key(&k.run), s).await?;
        }
        let status = match &summary {
            Some(s) => ending_word(s.ending),
            None if stop => "stopping",
            None => "running",
        };
        update(self.state, &run_key(&k.run), |kept: &mut Kept| {
            kept.status = status.to_owned();
            kept.figures = counts.clone();
            kept.updated_ms = Some(now);
            if let Some(s) = &summary {
                kept.error = s
                    .problems
                    .iter()
                    .find(|p| p.is_error())
                    .map(|p| p.message.clone());
                kept.complete = Some(s.complete);
                // The stop is done; one asked since is moot.
                kept.asked = None;
            }
            Ok(true)
        })
        .await?;
        let line = if summary.is_some() {
            status.to_owned()
        } else {
            format!("{status}, {} of {} open", open.len(), k.machines.len())
        };
        Ok((line, summary.is_none().then_some(now + WATCH_MS)))
    }
}

/// Why an effect was not answered.
enum Fail {
    /// The container is gone, or is another.
    Lost,
    /// The host could not.
    Not(String),
}

impl From<String> for Fail {
    fn from(e: String) -> Self {
        Fail::Not(e)
    }
}

/// What an effect came to.
enum Got {
    Answered(Outcome),
    /// Commands still under way: ask again.
    UnderWay,
}

/// One machine, for one alarm of its `Transcoder` object.
pub struct Stepper<'a, S, W, I, B, K, C, O> {
    pub state: &'a S,
    pub own: &'a W,
    pub index: &'a I,
    pub bucket: &'a B,
    pub container: &'a K,
    pub clock: &'a C,
    pub objects: &'a O,
}

impl<S, W, I, B, K, C, O> Stepper<'_, S, W, I, B, K, C, O>
where
    S: Store,
    W: Own,
    I: Index,
    B: Bucket,
    K: Container,
    C: Clock,
    O: Objects,
{
    /// Steps machine `machine` of run `parent` for one slice: what it did in a line, and when it
    /// should be stepped next. None once it has ended, or is not one to step.
    pub async fn slice(&self, parent: &str, machine: &str) -> (String, Option<i64>) {
        match self.slice_or(parent, machine).await {
            Ok(x) => x,
            Err(e) => (e, Some(self.clock.now_ms() + 60_000)),
        }
    }

    async fn slice_or(&self, parent: &str, machine: &str) -> Result<(String, Option<i64>), String> {
        let k = get_json::<S, Kept>(self.state, &run_key(parent)).await?;
        let k = match k {
            Some((k, _)) if k.machines.iter().any(|m| m == machine) => k,
            _ => {
                self.container.end().await;
                return Ok((format!("not a machine of a run {parent} kept here"), None));
            }
        };
        let own = self.own.get(HELD)?;
        let held: Held = match own.and_then(|t| serde_json::from_str(&t).ok()) {
            Some(h) => h,
            None => {
                let kept = get_json::<S, Held>(self.state, &state_key(machine)).await?;
                kept.ok_or("its state is not kept")?.0
            }
        };
        if held.ended || k.ended() {
            self.container.end().await;
            if !k.ended() {
                self.tell_space().await;
            }
            return Ok(("ended".into(), None));
        }
        let began = self.clock.now_ms();
        let stop = k.asked.is_some();
        if !stop && let Some(w) = held.wake_ms.filter(|w| *w > began) {
            return Ok(("asleep".into(), Some(w)));
        }
        let mut turn = Turn {
            id: machine,
            began,
            effects: 0,
            requests: 0,
            container: held.container,
        };
        let mut m = Transcode::load(held.machine).map_err(|p| p.to_string())?;
        if stop {
            m.stop();
        }
        let ended = self.turn(&mut turn, &mut m).await?;
        let Some(wake) = ended else {
            self.tell_space().await;
            return Ok((ending_word(m.report().ending).to_owned(), None));
        };
        let now = self.clock.now_ms();
        Ok((
            format!(
                "{} effects in {} s, next in {} s",
                turn.effects,
                (now - began).max(0) / 1000,
                (wake - now).max(0) / 1000
            ),
            Some(wake),
        ))
    }

    async fn tell_space(&self) {
        if let Err(e) = self.objects.space().await {
            // Its watch sums the run anyway.
            crate::log(&format!("transcode: the space's object was not told: {e}"));
        }
    }

    fn held(&self, t: &Turn<'_>, m: &Transcode, wake_ms: Option<i64>, ended: bool) -> Held {
        Held {
            machine: m.save(),
            wake_ms,
            ended,
            container: t.container.clone(),
        }
    }

    /// Keeps the machine in this object alone.
    fn keep(&self, t: &Turn<'_>, m: &Transcode) -> Result<(), String> {
        let text = serde_json::to_string(&self.held(t, m, None, false));
        self.own.put(HELD, &text.map_err(|e| e.to_string())?)
    }

    /// Keeps the machine here and in the bucket, to be stepped at `wake_ms`.
    async fn hand_over(
        &self,
        t: &Turn<'_>,
        m: &Transcode,
        wake_ms: Option<i64>,
    ) -> Result<(), String> {
        let held = self.held(t, m, wake_ms, wake_ms.is_none());
        let text = serde_json::to_string(&held).map_err(|e| e.to_string())?;
        self.own.put(HELD, &text)?;
        put_json(self.state, &state_key(t.id), &held).await
    }

    /// Steps the machine until it sleeps, ends (answered none) or the slice is spent: when to
    /// step it next.
    async fn turn(&self, t: &mut Turn<'_>, m: &mut Transcode) -> Result<Option<i64>, String> {
        let slept = m
            .asked
            .iter()
            .any(|e| matches!(e, Effect::Common(Common::Sleep { .. })));
        // A pause is over: its time came, or a stop was asked.
        let mut outcome = slept.then_some(Outcome::Reply(Done::Done));
        loop {
            let asked = match m.step(&self.clock.env(), outcome.take()) {
                Step::Do(asked) => asked,
                Step::Wait => {
                    let now = self.clock.now_ms();
                    self.hand_over(t, m, Some(now)).await?;
                    return Ok(Some(now));
                }
                Step::Done(r) => {
                    // The report first: a machine said to have ended has one.
                    put_json(self.state, &report_key(t.id), &r).await?;
                    self.hand_over(t, m, None).await?;
                    self.own.put(IN_HAND, "")?;
                    self.container.end().await;
                    return Ok(None);
                }
            };
            let spent = self.clock.now_ms() - t.began >= SLICE_MS || t.requests >= REQUESTS_MAX;
            if spent {
                // Its effects are asked again in the next slice.
                let now = self.clock.now_ms();
                self.hand_over(t, m, Some(now)).await?;
                return Ok(Some(now));
            }
            let mut ask = None;
            for e in asked {
                match e {
                    Effect::Ask(a) => ask = Some(a),
                    Effect::Common(Common::Checkpoint) => self.keep(t, m)?,
                    Effect::Common(Common::Sleep { ms }) => {
                        let ms = i64::try_from(ms).unwrap_or(i64::MAX);
                        let wake = self.clock.now_ms().saturating_add(ms);
                        self.hand_over(t, m, Some(wake)).await?;
                        return Ok(Some(wake));
                    }
                    Effect::Common(_) => {}
                }
            }
            t.effects += 1;
            let Some(ask) = ask else {
                outcome = Some(Outcome::Reply(Done::Done));
                continue;
            };
            match self.answer(t, m, &ask).await? {
                Got::Answered(o) => outcome = Some(o),
                // Asked with no outcome, the machine asks the same.
                Got::UnderWay => {}
            }
        }
    }

    /// Does one effect. An error here ends the slice: the object's own store did not take it.
    async fn answer(&self, t: &mut Turn<'_>, m: &Transcode, ask: &Ask) -> Result<Got, String> {
        let on_container = matches!(
            ask,
            Ask::Fetch { .. } | Ask::Run { .. } | Ask::Load { .. } | Ask::Store { .. }
        );
        if on_container {
            let source = m.work.as_ref().map_or("", |w| w.source.sha256.as_str());
            if self.own.get(IN_HAND)?.as_deref() != Some(source) {
                self.own.put(IN_HAND, source)?;
            }
            self.keep(t, m)?;
        }
        let done = match self.done(t, ask, on_container).await {
            Ok(g) => g,
            Err(Fail::Lost) => Got::Answered(Outcome::Answer(Answer::Lost)),
            Err(Fail::Not(_)) if on_container && self.container.up() != t.container => {
                Got::Answered(Outcome::Answer(Answer::Lost))
            }
            Err(Fail::Not(e)) => {
                crate::log(&format!("transcode {}: {}: {e}", t.id, ask.name()));
                Got::Answered(Outcome::Reply(Done::Failed {
                    problems: Problems::one(Problem::error(TRANSCODE, e)),
                }))
            }
        };
        Ok(done)
    }

    async fn done(&self, t: &mut Turn<'_>, ask: &Ask, on_container: bool) -> Result<Got, Fail> {
        if on_container && (t.container.is_none() || self.container.up() != t.container) {
            return Err(Fail::Lost);
        }
        t.requests += 1;
        let done = || Ok(Got::Answered(Outcome::Reply(Done::Done)));
        let answer = match ask {
            Ask::ListSources { after, limit } => {
                let v = self
                    .index
                    .ask(&json!({ "sources": { "after": after, "limit": limit } }))
                    .await?;
                #[derive(Deserialize)]
                struct Page {
                    sources: Vec<Entry>,
                    more: bool,
                }
                let p: Page = serde_json::from_value(v).map_err(|e| e.to_string())?;
                Answer::Sources {
                    sources: p.sources,
                    more: p.more,
                }
            }
            Ask::Look { sha256s } => {
                let seen = try_join_all(sha256s.iter().map(|s| self.look(s))).await?;
                let records: usize = seen.iter().map(|s| s.records.len()).sum();
                let n = u32::try_from(2 * seen.len() + records).unwrap_or(u32::MAX);
                t.requests = t.requests.saturating_add(n);
                Answer::Looked { seen }
            }
            Ask::Begin { image } => {
                t.container = Some(self.container.begin(image).await?);
                return done();
            }
            Ask::Fetch {
                sha256,
                size,
                to,
                fresh,
            } => {
                let key = pigeon_content::blob_key(sha256).map_err(|p| p.to_string())?;
                self.container.put(&key, *size, to, *fresh).await?;
                return done();
            }
            Ask::Load {
                key,
                path,
                size,
                fresh,
            } => {
                self.container.put(key, *size, path, *fresh).await?;
                return done();
            }
            Ask::Store {
                path,
                key,
                size,
                sha256,
                mime,
            } => {
                self.container.take(path, key, *size, sha256, mime).await?;
                return done();
            }
            Ask::Run {
                files,
                commands,
                limit_ms,
                fresh,
            } => {
                let go = Go {
                    files,
                    commands,
                    limit_ms: *limit_ms,
                    fresh: *fresh,
                };
                match self.container.run(&go, WAIT_MS).await? {
                    Found::Running => return Ok(Got::UnderWay),
                    Found::Gone => {
                        return Err(Fail::Not(
                            "the commands were killed in the container".into(),
                        ));
                    }
                    Found::Ended(results) => Answer::Ran { results },
                }
            }
            Ask::ListWork { prefix } => Answer::Work {
                objects: self.bucket.list(prefix).await?,
            },
            Ask::Tell(text) => {
                self.bucket.put_text(text).await?;
                return done();
            }
            Ask::Record { key, text, row } => {
                t.requests += 2;
                if !self.record(key, text, row).await? {
                    return Ok(Got::Answered(Outcome::Answer(Answer::Exists)));
                }
                return done();
            }
            Ask::Drop { prefix } => {
                self.drop_work(prefix).await?;
                return done();
            }
        };
        Ok(Got::Answered(Outcome::Answer(answer)))
    }

    /// One source's first bytes and its records.
    async fn look(&self, sha256: &str) -> Result<Seen, String> {
        let key = pigeon_content::blob_key(sha256).map_err(|p| p.to_string())?;
        let prefix = links_prefix(sha256).map_err(|p| p.to_string())?;
        let head = self
            .bucket
            .head_bytes(&key, pigeon_content::SNIFF_BYTES as u64)
            .await?;
        let mut records = Vec::new();
        for o in self.bucket.list(&prefix).await? {
            if let Some(text) = self.bucket.text(&o.key).await? {
                records.push(Text { key: o.key, text });
            }
        }
        Ok(Seen {
            sha256: sha256.to_owned(),
            head: head.map(hex::encode),
            records,
        })
    }

    /// Writes a record, unless another is there, and the index's row of whichever is: whether it
    /// is this one. Asked again after an isolate was lost between the two, it finds its own.
    async fn record(&self, key: &str, text: &str, row: &Row) -> Result<bool, String> {
        let this = Text {
            key: key.to_owned(),
            text: text.to_owned(),
        };
        let mut ours = true;
        let mut row = row.clone();
        if !self.bucket.create_text(&this).await? {
            let there = self.bucket.text(key).await?.ok_or("the record went away")?;
            if there != text {
                ours = false;
                row = Record::read(key, &there).map_err(|p| p.to_string())?.row();
            }
        }
        self.index.ask(&json!({ "row": row })).await?;
        Ok(ours)
    }

    /// Deletes a finished video's pieces: only ever under one source's folder of [`PIECES`].
    pub(super) async fn drop_work(&self, prefix: &str) -> Result<(), String> {
        let one = prefix
            .strip_prefix(PIECES)
            .and_then(|rest| rest.strip_suffix('/'))
            .is_some_and(pigeon_content::valid_sha256);
        if !one {
            return Err(format!(
                "{prefix} is not one source's pieces: nothing is deleted"
            ));
        }
        let keys: Vec<String> = self
            .bucket
            .list(prefix)
            .await?
            .into_iter()
            .map(|o| o.key)
            .collect();
        if let Some(k) = keys.iter().find(|k| !k.starts_with(prefix)) {
            return Err(format!("{k} is not under {prefix}: nothing is deleted"));
        }
        if keys.is_empty() {
            return Ok(());
        }
        self.bucket.delete(&keys).await
    }
}

/// One slice of a machine.
struct Turn<'a> {
    id: &'a str,
    began: i64,
    effects: usize,
    requests: u32,
    container: Option<String>,
}
