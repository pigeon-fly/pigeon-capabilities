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
//! - **Slices.** One alarm steps every run under way for at most [`SLICE_MS`] together; a
//!   machine is saved at each `checkpoint` (before each listing page and each part) and when
//!   the slice ends, with the effects it asked (asked again when it resumes, also after a lost
//!   isolate). A `sleep` sets when the machine is stepped next. A run of `shards` steps each
//!   shard's machine in turn, each saved apart ([`super::state_key`]).
//! - **Taking a run.** A queued run is checked against the space as it is now
//!   (`transport::exports::admit`: a bound bucket, the selection's destination), the binding of
//!   its source and the key's secrets; refused, it fails with why, having asked nothing.

use std::cell::RefCell;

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

use super::ports::{Got, Sent, Source, Web};
use super::{
    Kept, Summary, add_counts, ending_word, export_key, kept_all, report_key, state_key, summarize,
    summary_key,
};
use crate::import::ports::Clock;
use crate::store::{Store, get_json, put_json, update};

/// How long one alarm steps the exports, all runs together.
pub const SLICE_MS: i64 = 60_000;
/// The most effects one alarm answers, all runs together.
pub const EFFECTS_MAX: usize = 5_000;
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
pub struct Exporter<'a, S, W, B, C> {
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
    authorized: RefCell<Option<Authorized>>,
}

fn failed(message: impl Into<String>) -> Outcome {
    Outcome::Reply(Done::Failed {
        problems: Problems::one(Problem::error(EXPORT, message)),
    })
}

fn ok(s: &Sent) -> bool {
    (200..300).contains(&s.status)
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

/// What a machine's turn came to.
struct Turn {
    held: Held,
    report: Option<Report>,
}

impl<'a, S: Store, W: Web, B: Source, C: Clock> Exporter<'a, S, W, B, C> {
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
            authorized: RefCell::new(None),
        }
    }

    /// Steps every run under way whose time has come, for at most [`SLICE_MS`]: what it did,
    /// in lines, and when it should be stepped next (none: nothing under way).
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

    fn deadline(&self, began: i64, effects: usize) -> bool {
        self.clock.now_ms() - began >= SLICE_MS || effects >= EFFECTS_MAX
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

    /// Steps run `k` (each of its machines whose time has come) within the alarm begun at
    /// `began`: when it should be stepped next, and what it did in a line.
    async fn step_run(
        &self,
        k: &Kept,
        began: i64,
        effects: &mut usize,
    ) -> Result<(Option<i64>, String), String> {
        let k = if k.status == "queued" {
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
        for id in &k.machines {
            let (held, _) = get_json::<S, Held>(self.state, &state_key(id))
                .await?
                .ok_or_else(|| format!("machine {id} is not kept"))?;
            let now = self.clock.now_ms();
            let due = stop || held.wake_ms.is_none_or(|w| w <= now);
            let turn = if !held.ended && due && !self.deadline(began, *effects) {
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
                    let m = Export::load(turn.held.machine).map_err(|p| p.to_string())?;
                    add_counts(&mut counts, &m.counts);
                    wake = soonest(
                        wake,
                        Some(turn.held.wake_ms.unwrap_or_else(|| self.clock.now_ms())),
                    );
                }
            }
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
            "export {}: {status}{}",
            k.run,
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
                    if self.deadline(began, *effects) {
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
    async fn authorize(&self) -> Result<Value, String> {
        let keys = self.keys()?;
        let basic = STANDARD.encode(format!("{}:{}", keys.access_key_id, keys.secret_access_key));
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
            ));
        }
        if !ok(&r) {
            return Err(format!("B2's authorization: HTTP {}", r.status));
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
        self.web
            .send(&req.method, &req.url, &req.headers, body)
            .await
    }

    /// The outcome of `ask` for `job`.
    async fn answer(&self, env: &Env, job: &JobSpec, ask: &Ask) -> Outcome {
        match self.answer_or(env, job, ask).await {
            Ok(o) => o,
            Err(e) => failed(e),
        }
    }

    async fn answer_or(&self, env: &Env, job: &JobSpec, ask: &Ask) -> Result<Outcome, String> {
        let answer = |a: Answer| Ok(Outcome::Answer(a));
        let p = |p: Problems| p.to_string();
        match ask {
            Ask::CheckKey => answer(Answer::Authorized {
                value: self.authorize().await?,
            }),
            Ask::Lock => {
                if self.authorized.borrow().is_none() {
                    self.authorize().await?;
                }
                let (token, auth) = {
                    let a = self.authorized.borrow();
                    let a = a.as_ref().ok_or("not authorized")?;
                    (a.token.clone(), a.answer.clone())
                };
                let req = list_buckets(&auth, &job.dest.bucket).map_err(p)?;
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
                    return Err(format!("B2's b2_list_buckets: HTTP {}", r.status));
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
                    return Err(parse_error(r.status, &r.text()));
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
                        s => return Err(format!("HEAD {key}: HTTP {s}")),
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
                    s => Err(parse_error(s, &r.text())),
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
                    s => Err(parse_error(s, &r.text())),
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
                    return Err(parse_error(r.status, &r.text()));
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
                    return Err(parse_error(r.status, &r.text()));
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
                    Err(parse_error(r.status, &r.text()))
                }
            }
        }
    }
}
