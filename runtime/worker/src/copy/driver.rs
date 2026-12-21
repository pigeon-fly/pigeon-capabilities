//! The executor's side of a bucket import (plan.md S4): each alarm steps every run under way
//! ([`Console::copies`]) and answers what its `buckets.import` machine asks.
//!
//! - **Cloudflare's API** on tokens minted with the parent key (`MINT_KEY`), as the executor's
//!   other runs are: for each alarm that calls it, one account token (`Workers R2 Storage
//!   Write` and `Read`, 15 minutes) for the bucket's creation and the Super Slurper calls,
//!   revoked when the alarm ends; the job's bucket token (`cloud.tokens::bucket_mint_body`) when
//!   the machine asks, its value held in memory only until the job is created (lost with the
//!   isolate, the machine mints another: `remint`), revoked by the machine before it ends.
//!   Every token is recorded (`purpose` `write` or `bucket`), never its value.
//! - **The source** listed over its S3 API with the space's source keys (the `buckets.hydrate`
//!   selection's slots), **the temporary bucket** over R2's S3 API with a bucket token of its
//!   own minted for the listing, revoked when the alarm ends; refused (401, 403) before it has
//!   listed once, it is asked again for about 30 s ([`LIST_REFUSED_WAITS_MS`]).
//! - **Waits**: a machine's pause (5 minutes between polls, a busy account, a retry) ends the
//!   run's turn and sets when it is stepped next; the alarm wakes by the soonest. An owner's
//!   ask cuts a pause short.
//! - **Resumable**: the machine is saved after every effect but a listing page, and before
//!   every [`LIST_SAVE_EVERY`] pages (a page is asked again from the last saved one); one
//!   alarm lists at most [`LIST_PAGES_MAX`] pages of a run, then wakes at once for the rest. A
//!   bucket's creation is marked before it is asked, so one asked again after a lost isolate
//!   takes the bucket it made.
//! - **A retry's bucket** (`check_bucket`): refused unless this space keeps the ended run it
//!   retries with that same bucket ([`Console::retry_owned`]), then read on Cloudflare's API
//!   with the alarm's account token (`GET /r2/buckets/<bucket>`): there, `done`; 404, `missing`.

use std::collections::BTreeMap;

use pigeon_buckets::Keys;
use pigeon_buckets_import::slurper::{
    self, CONCURRENT_LIMIT, CreateJob, Created, Envelope, LogEntry, Source, Target, TargetVendor,
};
use pigeon_buckets_import::{Answer, Ask, Effect, Import, Listed, Outcome, Report, Side, codes};
use pigeon_buckets_s3::{EMPTY_SHA256, Endpoint, object_path, parse_error, signed};
use pigeon_cloud_cloudflare::{Account, Body, Method as CfMethod, Request, Response};
use pigeon_cloud_tokens::{
    BUCKET_TTL_MAX_MS, Needs, PermissionGroups, TokenUse, bucket_mint_body, group, mint_body,
    s3_credentials,
};
use pigeon_kit::machine::{Common, Machine, Reply as Done, Step};
use pigeon_kit::{Digest, Env, Problem, Problems};
use pigeon_runtime_transport::Http;
use pigeon_web_console::host::at;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Kept, Want, copy_key, ending_word, report_key, state_key, word};
use crate::console::Console;
use crate::store::{Store, get_json, put_json, update};

/// A run's S3 listings: a signed request sent as it is, answered with its status and body.
#[allow(async_fn_in_trait)]
pub trait Fetch {
    async fn send(&self, req: &pigeon_buckets_s3::Request) -> Result<(u16, Vec<u8>), String>;
}

/// The most effects one run is answered in one alarm; past it, it goes on at the next.
pub const STEPS_MAX: usize = 400;
/// The listing pages one run is answered in one alarm; past it, it goes on at the next, at
/// once. A comparison of 100,000 objects a side is about 200 pages.
pub const LIST_PAGES_MAX: usize = 50;
/// A comparison is saved before every this many listing pages, so an alarm cut short (its
/// isolate lost, its time spent) goes on from the last page saved, not from the first.
pub const LIST_SAVE_EVERY: usize = 20;
/// How long the alarm's account token lives.
pub const API_TTL_MS: i64 = 15 * 60_000;
/// How long a listing's bucket token lives.
pub const LIST_TTL_MS: i64 = 30 * 60_000;

/// What one alarm did: its lines, and when it should wake for the runs.
#[derive(Debug, Default)]
pub struct Tick {
    pub said: Vec<String>,
    pub wake_ms: Option<i64>,
    /// Whether a run is under way (not paused, not ended).
    pub under_way: bool,
}

/// A run's machine as kept at [`state_key`], with the ask that may have been done when it
/// was last saved.
#[derive(Debug, Serialize, Deserialize)]
pub struct Held {
    pub machine: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<String>,
}

fn failed(message: impl Into<String>) -> Outcome {
    Outcome::Reply(Done::Failed {
        problems: Problems::one(Problem::error(codes::SLURPER, message)),
    })
}

fn json_of(r: &Response) -> Value {
    serde_json::from_slice(&r.body).unwrap_or(Value::Null)
}

fn said(what: &str, r: &Response) -> String {
    let v = json_of(r);
    let errors: Vec<String> = v["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| {
            format!(
                "{} ({})",
                e["message"].as_str().unwrap_or(""),
                e["code"].as_u64().unwrap_or(0)
            )
        })
        .collect();
    if errors.is_empty() {
        // Super Slurper answers some refusals without the envelope's errors: its body, cut.
        let body = String::from_utf8_lossy(&r.body);
        let body: String = body.trim().chars().take(400).collect();
        if !body.is_empty() {
            return format!("{what}: HTTP {}: {body}", r.status);
        }
    }
    format!("{what}: HTTP {} {}", r.status, errors.join("; "))
}

/// The waits between prechecks of the target's credentials, just minted: about 30 s in all,
/// as a token can take a few seconds to be taken everywhere.
pub const TARGET_PRECHECK_WAITS_MS: &[u64] = &[1_000, 2_000, 4_000, 8_000, 15_000];

/// The waits before listing the temporary bucket again when R2 refuses (401 or 403) a listing
/// token minted in this alarm, before it has listed once: about 30 s in all, as a token can
/// take a few seconds to be taken everywhere.
pub const LIST_REFUSED_WAITS_MS: &[u64] = &[1_000, 2_000, 4_000, 8_000, 15_000];

/// What answers a run's effects in one alarm.
struct Cf<'a, H, F> {
    http: &'a H,
    fetch: &'a F,
    account: String,
    space: String,
    parent: Option<&'a str>,
    keys: Option<&'a Keys>,
    missing: &'a str,
    env: Env,
    groups: Option<PermissionGroups>,
    /// The alarm's account token: id and value.
    api: Option<(String, String)>,
    /// The listing tokens, by bucket: id and value.
    listers: BTreeMap<String, (String, String)>,
    /// The buckets a listing token has listed: a refusal then is not its newness.
    listed: std::collections::BTreeSet<String>,
    /// Bucket tokens' values minted in this alarm, by id.
    values: BTreeMap<String, String>,
    /// Tokens minted, to record.
    used: Vec<TokenUse>,
    /// Tokens the runs revoked (minted in an earlier alarm, perhaps).
    revoked: Vec<String>,
}

impl<H: Http, F: Fetch> Cf<'_, H, F> {
    fn parent(&self) -> Result<&str, String> {
        self.parent.ok_or_else(|| {
            format!(
                "no parent key ({}): the owner puts it there",
                crate::keys::MINT_SECRET
            )
        })
    }

    async fn groups(&mut self) -> Result<PermissionGroups, String> {
        if let Some(g) = &self.groups {
            return Ok(g.clone());
        }
        let parent = self.parent()?.to_owned();
        let v = pigeon_runtime_transport::call(
            self.http,
            &parent,
            Account::new(&self.account).permission_groups(),
        )
        .await?;
        let g = PermissionGroups::parse(&v).map_err(|p| p.to_string())?;
        self.groups = Some(g.clone());
        Ok(g)
    }

    /// Mints with the parent key: the token's id, name, expiry and value.
    async fn mint(
        &mut self,
        body: &Value,
        purpose: &str,
        proposal: &str,
    ) -> Result<(String, Option<String>, String), String> {
        let parent = self.parent()?.to_owned();
        let m = pigeon_runtime_transport::call(
            self.http,
            &parent,
            Account::new(&self.account).mint(body),
        )
        .await?;
        self.used.push(TokenUse {
            id: m.id.clone(),
            name: m.name.clone(),
            purpose: purpose.to_owned(),
            expires_on: m.expires_on.clone(),
            minted_ms: self.env.now_ms,
            revoked: false,
            proposal: Some(proposal.to_owned()),
        });
        Ok((m.id, m.expires_on, m.value.expose().to_owned()))
    }

    async fn api(&mut self, k: &Kept) -> Result<String, String> {
        if let Some((_, v)) = &self.api {
            return Ok(v.clone());
        }
        let groups = self.groups().await?;
        let mut needs = Needs::new(&self.account);
        needs.account_groups.insert(group::R2_WRITE.to_owned());
        needs.account_groups.insert(group::R2_READ.to_owned());
        let digest = Digest::parse(&k.subject).map_err(|p| p.to_string())?;
        let body = mint_body(&needs, &groups, &self.space, &digest, API_TTL_MS, &self.env)
            .map_err(|p| p.to_string())?;
        let (id, _, value) = self.mint(&body, "write", &k.proposal).await?;
        self.api = Some((id, value.clone()));
        Ok(value)
    }

    async fn bucket_token(
        &mut self,
        k: &Kept,
        bucket: &str,
        ttl_ms: i64,
    ) -> Result<(String, Option<String>, String), String> {
        let groups = self.groups().await?;
        let body = bucket_mint_body(
            &self.account,
            bucket,
            "default",
            &groups,
            &self.space,
            ttl_ms.clamp(60_000, BUCKET_TTL_MAX_MS),
            &self.env,
        )
        .map_err(|p| p.to_string())?;
        self.mint(&body, pigeon_cloud_tokens::PURPOSE_BUCKET, &k.proposal)
            .await
    }

    /// Super Slurper's connectivity precheck of one side of a job (`side`, the target's or the
    /// source's part of its body): Ok when it can use the side's credentials. The target's,
    /// just minted, is tried again for about 30 s ([`TARGET_PRECHECK_WAITS_MS`]).
    async fn precheck<B: Serialize>(
        &mut self,
        k: &Kept,
        side: &B,
        target: bool,
    ) -> Result<(), String> {
        let which = if target {
            slurper::PrecheckSide::Target
        } else {
            slurper::PrecheckSide::Source
        };
        let what = format!("the {}'s precheck", which.as_str());
        let body = serde_json::to_value(side).map_err(|e| format!("{what}'s body: {e}"))?;
        let waits: &[u64] = if target {
            TARGET_PRECHECK_WAITS_MS
        } else {
            &[]
        };
        let mut waited = 0;
        let mut tries = 0;
        loop {
            tries += 1;
            let r = self
                .slurper(
                    k,
                    slurper::Call::precheck(&self.account.clone(), which),
                    Body::Json(body.clone()),
                )
                .await?;
            let checked = (200..300).contains(&r.status)
                && Envelope::<slurper::Connectivity>::read(&json_of(&r)).is_ok_and(|c| c.ok());
            if checked {
                return Ok(());
            }
            match waits.get(tries - 1) {
                Some(&ms) => {
                    self.http.pause(ms).await;
                    waited += ms;
                }
                None => {
                    let mut said = said(&what, &r);
                    if waited > 0 {
                        said.push_str(&format!(" (after {} s, {tries} tries)", waited / 1000));
                    }
                    return Err(said);
                }
            }
        }
    }

    async fn send_api(&mut self, k: &Kept, req: &Request) -> Result<Response, String> {
        let token = self.api(k).await?;
        self.http.send(req, &token).await
    }

    async fn slurper(
        &mut self,
        k: &Kept,
        call: Result<slurper::Call, Problems>,
        body: Body,
    ) -> Result<Response, String> {
        let call = call.map_err(|p| p.to_string())?;
        let method = match call.method {
            slurper::Method::Get => CfMethod::Get,
            slurper::Method::Post => CfMethod::Post,
            slurper::Method::Put => CfMethod::Put,
        };
        self.send_api(k, &Request::new(method, call.path, body))
            .await
    }

    async fn read<T: serde::de::DeserializeOwned>(
        &mut self,
        k: &Kept,
        what: &str,
        call: Result<slurper::Call, Problems>,
    ) -> Result<T, String> {
        let r = self.slurper(k, call, Body::None).await?;
        if !(200..300).contains(&r.status) {
            return Err(said(what, &r));
        }
        Envelope::<T>::read(&json_of(&r)).map_err(|p| p.to_string())
    }

    async fn done(
        &mut self,
        k: &Kept,
        what: &str,
        call: Result<slurper::Call, Problems>,
    ) -> Outcome {
        match self.slurper(k, call, Body::None).await {
            Ok(r) if (200..300).contains(&r.status) => Outcome::Reply(Done::Done),
            Ok(r) => failed(said(what, &r)),
            Err(e) => failed(e),
        }
    }

    /// One page of a listing over S3.
    async fn list(
        &mut self,
        k: &Kept,
        side: Side,
        bucket: &str,
        prefix: Option<&str>,
        token: Option<&str>,
        max_keys: u32,
    ) -> Result<(Vec<Listed>, Option<String>), String> {
        let (endpoint, keys) = match side {
            Side::Source => {
                let s = &k.job.source;
                let keys = self.keys.cloned().ok_or_else(|| {
                    format!(
                        "the source's key is not set: the owner sets {} with the passkey",
                        self.missing
                    )
                })?;
                let endpoint = Endpoint {
                    base: s.endpoint.trim_end_matches('/').to_owned(),
                    region: s.region.clone().unwrap_or_else(|| "us-east-1".into()),
                };
                (endpoint, keys)
            }
            Side::Target => {
                let (id, value) = match self.listers.get(bucket) {
                    Some(t) => t.clone(),
                    None => {
                        let (id, _, value) = self.bucket_token(k, bucket, LIST_TTL_MS).await?;
                        self.listers
                            .insert(bucket.to_owned(), (id.clone(), value.clone()));
                        (id, value)
                    }
                };
                let c = s3_credentials(&id, &value);
                let endpoint = Endpoint {
                    base: pigeon_runtime_transport::imports::r2_endpoint(&self.account),
                    region: "auto".into(),
                };
                let keys = Keys {
                    access_key_id: c.access_key_id,
                    secret_access_key: c.secret_access_key,
                };
                (endpoint, keys)
            }
        };
        let q = pigeon_buckets_s3::list_objects_query(prefix, None, max_keys, token);
        let req = signed(
            &self.env,
            "GET",
            &endpoint,
            &object_path(bucket, ""),
            &q,
            &[],
            EMPTY_SHA256,
            &keys,
        );
        // The temporary bucket's token, just minted, may be refused for a few seconds: asked
        // again after each of [`LIST_REFUSED_WAITS_MS`] until it lists once.
        let fresh = side == Side::Target && !self.listed.contains(bucket);
        let waits: &[u64] = if fresh { LIST_REFUSED_WAITS_MS } else { &[] };
        let (mut waited, mut tries) = (0, 0);
        let (status, body) = loop {
            tries += 1;
            let (status, body) = self.fetch.send(&req).await?;
            if !matches!(status, 401 | 403) {
                break (status, body);
            }
            match waits.get(tries - 1) {
                Some(&ms) => {
                    self.http.pause(ms).await;
                    waited += ms;
                }
                None => {
                    let mut e = parse_error(status, &String::from_utf8_lossy(&body));
                    if waited > 0 {
                        e.push_str(&format!(
                            " (the listing token, just minted, refused for {} s, {tries} tries)",
                            waited / 1000
                        ));
                    }
                    return Err(e);
                }
            }
        };
        let text = String::from_utf8_lossy(&body);
        if !(200..300).contains(&status) {
            return Err(parse_error(status, &text));
        }
        if side == Side::Target {
            self.listed.insert(bucket.to_owned());
        }
        let l = pigeon_buckets_s3::parse_list_objects(&text).map_err(|p| p.to_string())?;
        Ok((
            l.objects
                .into_iter()
                .map(|o| Listed {
                    key: o.key,
                    size: o.size,
                })
                .collect(),
            l.next,
        ))
    }

    /// The outcome of `ask` for run `k`; `made` when this run marked the bucket's creation
    /// before (a 409 is then the bucket it made).
    async fn answer(&mut self, k: &Kept, ask: &Ask, made: bool) -> Outcome {
        let a = &self.account.clone();
        match ask {
            Ask::CreateBucket { bucket } => {
                let call = Account::new(a).create_bucket(bucket, None);
                match self.send_api(k, &call.request).await {
                    Ok(r) if (200..300).contains(&r.status) => Outcome::Reply(Done::Done),
                    Ok(r) if r.status == 409 && made => Outcome::Reply(Done::Done),
                    Ok(r) if r.status == 409 => Outcome::Answer(Answer::Exists),
                    Ok(r) => failed(said("the bucket's creation", &r)),
                    Err(e) => failed(e),
                }
            }
            Ask::CheckBucket { bucket, .. } => {
                let req = Request::new(
                    CfMethod::Get,
                    format!("/accounts/{a}/r2/buckets/{bucket}"),
                    Body::None,
                );
                match self.send_api(k, &req).await {
                    Ok(r) if (200..300).contains(&r.status) => Outcome::Reply(Done::Done),
                    Ok(r) if r.status == 404 => Outcome::Answer(Answer::Missing),
                    Ok(r) => failed(said("the bucket's check", &r)),
                    Err(e) => failed(e),
                }
            }
            Ask::Mint { bucket, ttl_ms } => match self.bucket_token(k, bucket, *ttl_ms).await {
                Ok((id, expires_on, value)) => {
                    self.values.insert(id.clone(), value);
                    Outcome::Answer(Answer::Minted {
                        token: id,
                        expires_on,
                    })
                }
                Err(e) => failed(e),
            },
            Ask::StartJob {
                source,
                bucket,
                token,
            } => {
                let Some(keys) = self.keys else {
                    return failed(format!(
                        "the source's key is not set: the owner sets {} with the passkey",
                        self.missing
                    ));
                };
                let Some(value) = self.values.get(token).cloned() else {
                    return Outcome::Answer(Answer::Remint);
                };
                let c = s3_credentials(token, &value);
                let job = CreateJob::new(
                    Source::S3 {
                        bucket: source.bucket.clone(),
                        endpoint: Some(source.endpoint.clone()),
                        region: source.region.clone(),
                        path_prefix: source.prefix.clone(),
                        keys: None,
                        secret: slurper::Secret {
                            access_key_id: keys.access_key_id.clone(),
                            secret_access_key: keys.secret_access_key.clone(),
                        },
                    },
                    Target {
                        vendor: TargetVendor::R2,
                        bucket: bucket.clone(),
                        secret: slurper::Secret {
                            access_key_id: c.access_key_id,
                            secret_access_key: c.secret_access_key,
                        },
                        jurisdiction: None,
                    },
                );
                let job = match job {
                    Ok(j) => j,
                    Err(p) => return Outcome::Reply(Done::Failed { problems: p }),
                };
                // Each side's credentials tried first, so a refusal says which (plan.md S4).
                if let Err(e) = self.precheck(k, &job.target, true).await {
                    return failed(e);
                }
                // Refused with the endpoint as named, the source is tried with its bucket in the
                // endpoint's host, as Super Slurper takes Backblaze B2 (seen live).
                let mut job = job;
                if let Err(e) = self.precheck(k, &job.source, false).await {
                    let Some(moved) = job.source.bucket_in_host() else {
                        return failed(e);
                    };
                    if self.precheck(k, &moved, false).await.is_err() {
                        return failed(e);
                    }
                    job.source = moved;
                }
                let body = match serde_json::to_value(&job) {
                    Ok(b) => b,
                    Err(e) => return failed(format!("the job's body: {e}")),
                };
                match self
                    .slurper(k, slurper::Call::create(a), Body::Json(body))
                    .await
                {
                    Ok(r) if r.status == CONCURRENT_LIMIT => Outcome::Answer(Answer::Busy),
                    Ok(r) if (200..300).contains(&r.status) => {
                        match Envelope::<Created>::read(&json_of(&r)) {
                            Ok(c) if !c.id.is_empty() => {
                                // The value is not needed again: the job holds its key.
                                self.values.remove(token);
                                Outcome::Answer(Answer::Started { job: c.id })
                            }
                            Ok(_) => failed("Super Slurper answered no job id"),
                            Err(p) => Outcome::Reply(Done::Failed { problems: p }),
                        }
                    }
                    Ok(r) => failed(said("the job's creation", &r)),
                    Err(e) => failed(e),
                }
            }
            Ask::Poll { job } => {
                match self
                    .read::<slurper::Progress>(
                        k,
                        "the job's progress",
                        slurper::Call::progress(a, job),
                    )
                    .await
                {
                    Ok(progress) => Outcome::Answer(Answer::Polled { progress }),
                    Err(e) => failed(e),
                }
            }
            Ask::Logs { job, offset, limit } => {
                match self
                    .read::<Vec<LogEntry>>(
                        k,
                        "the job's logs",
                        slurper::Call::logs(a, job, *offset, *limit),
                    )
                    .await
                {
                    Ok(logs) => Outcome::Answer(Answer::Logs { logs }),
                    Err(e) => failed(e),
                }
            }
            Ask::Pause { job } => {
                self.done(k, "the job's pause", slurper::Call::pause(a, job))
                    .await
            }
            Ask::Resume { job } => {
                self.done(k, "the job's resume", slurper::Call::resume(a, job))
                    .await
            }
            Ask::Abort { job } => {
                self.done(k, "the job's abort", slurper::Call::abort(a, job))
                    .await
            }
            Ask::Revoke { token } => {
                let parent = match self.parent() {
                    Ok(p) => p.to_owned(),
                    Err(e) => return failed(e),
                };
                match pigeon_runtime_transport::call(
                    self.http,
                    &parent,
                    Account::new(a).revoke(token),
                )
                .await
                {
                    Ok(()) => {
                        self.values.remove(token);
                        self.revoked(token);
                        self.revoked.push(token.clone());
                        Outcome::Reply(Done::Done)
                    }
                    Err(e) => failed(e),
                }
            }
            Ask::List {
                side,
                bucket,
                prefix,
                token,
                max_keys,
            } => match self
                .list(
                    k,
                    *side,
                    bucket,
                    prefix.as_deref(),
                    token.as_deref(),
                    *max_keys,
                )
                .await
            {
                Ok((objects, next)) => Outcome::Answer(Answer::Listed { objects, next }),
                Err(e) => failed(e),
            },
        }
    }

    /// Marks `token` revoked among the ones to record.
    fn revoked(&mut self, token: &str) {
        for t in self.used.iter_mut().filter(|t| t.id == token) {
            t.revoked = true;
        }
    }

    /// Revokes the alarm's own tokens (the account token, the listing tokens).
    async fn close(&mut self) -> Vec<String> {
        let mut said = Vec::new();
        let mut ids: Vec<String> = self.api.take().map(|(id, _)| id).into_iter().collect();
        self.listed.clear();
        ids.extend(
            std::mem::take(&mut self.listers)
                .into_values()
                .map(|(id, _)| id),
        );
        self.values.clear();
        let Ok(parent) = self.parent().map(str::to_owned) else {
            return said;
        };
        for id in ids {
            match pigeon_runtime_transport::call(
                self.http,
                &parent,
                Account::new(&self.account).revoke(&id),
            )
            .await
            {
                Ok(()) => self.revoked(&id),
                Err(e) => said.push(format!(
                    "token {id} not revoked: the sweep revokes it ({e})"
                )),
            }
        }
        said
    }
}

fn sleeping(m: &Import) -> bool {
    m.asked
        .iter()
        .any(|e| matches!(e, Effect::Common(Common::Sleep { .. })))
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// Steps every import under way whose time has come, or that the owner asked something
    /// of: the executor's alarm, with the S3 `fetch` and the source's `keys` (`missing` names
    /// the secrets not set).
    pub async fn copies<F: Fetch>(
        &self,
        env: &Env,
        fetch: &F,
        keys: Option<&Keys>,
        missing: &str,
    ) -> Tick {
        let mut tick = Tick::default();
        let kept = match self.copies_kept().await {
            Ok(k) => k,
            Err(e) => {
                tick.said.push(format!("imports not read: {e}"));
                return tick;
            }
        };
        let mut cf = Cf {
            http: self.http,
            fetch,
            account: self.cfg.account.clone(),
            space: self.cfg.space.clone(),
            parent: self.mint_key.as_deref(),
            keys,
            missing,
            env: env.clone(),
            groups: None,
            api: None,
            listers: BTreeMap::new(),
            listed: std::collections::BTreeSet::new(),
            values: BTreeMap::new(),
            used: Vec::new(),
            revoked: Vec::new(),
        };
        let soonest = |a: Option<i64>, b: Option<i64>| match (a, b) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (x, y) => x.or(y),
        };
        for k in kept.iter().filter(|k| k.under_way()) {
            let due = k.asked.is_some() || k.wake_ms.is_some_and(|w| w <= env.now_ms);
            let wake = if due {
                match self.step_copy(&mut cf, k, env).await {
                    Ok((w, line)) => {
                        tick.said.push(line);
                        w
                    }
                    Err(e) => {
                        tick.said.push(format!("import {}: {e}", k.run));
                        Some(env.now_ms + pigeon_buckets_import::POLL_MS as i64)
                    }
                }
            } else {
                k.wake_ms
            };
            tick.wake_ms = soonest(tick.wake_ms, wake);
        }
        tick.said.extend(cf.close().await);
        for t in &cf.used {
            if let Err(e) = put_json(self.state, &at::token(&t.id), t).await {
                tick.said.push(format!("token {} not recorded: {e}", t.id));
            }
        }
        // A token minted in an earlier alarm and revoked in this one: its record says so.
        for id in cf
            .revoked
            .iter()
            .filter(|id| !cf.used.iter().any(|t| &t.id == *id))
        {
            let r = update(self.state, &at::token(id), |t: &mut TokenUse| {
                t.revoked = true;
                Ok(true)
            })
            .await;
            if let Err(e) = r {
                tick.said
                    .push(format!("token {id} not marked revoked: {e}"));
            }
        }
        tick.under_way = match self.copies_kept().await {
            Ok(k) => k.iter().any(|k| k.under_way() && k.status != "paused"),
            Err(_) => tick.wake_ms.is_some(),
        };
        tick
    }

    /// Steps run `k` until it waits, ends or has had [`STEPS_MAX`] effects: when it should be
    /// stepped next, and what it did in a line.
    async fn step_copy<F: Fetch>(
        &self,
        cf: &mut Cf<'_, H, F>,
        k: &Kept,
        env: &Env,
    ) -> Result<(Option<i64>, String), String> {
        let held = get_json::<S, Held>(self.state, &state_key(&k.run)).await?;
        let (mut m, mut pending) = match held {
            Some((h, _)) => (
                Import::load(h.machine).map_err(|p| p.to_string())?,
                h.pending,
            ),
            None => (Import::new(k.job.clone()), None),
        };
        let asked = k.asked.clone();
        if let Some(a) = &asked {
            match a.want {
                Want::Stop => m.stop(),
                Want::Resume => m.restart(),
                Want::Abandon => m.abandon(),
                Want::Compare => {
                    // An ended run whose job completed lists again; any other, nothing.
                    m.compare_again();
                }
            }
        }
        // A pause is over (its time came, or the owner asked something): answered done.
        let mut outcome = sleeping(&m).then_some(Outcome::Reply(Done::Done));
        let mut wake = None;
        let mut report: Option<Report> = None;
        let mut steps = 0;
        let mut lists = 0;
        loop {
            if steps >= STEPS_MAX {
                wake = Some(env.now_ms);
                break;
            }
            steps += 1;
            match m.step(env, outcome.take()) {
                Step::Do(effects) => {
                    let ask = effects.iter().find_map(|e| match e {
                        Effect::Ask(a) => Some(a.clone()),
                        Effect::Common(_) => None,
                    });
                    let made = ask
                        .as_ref()
                        .is_some_and(|a| pending.as_deref() == Some(a.name()));
                    // Saved with its effects asked, before they are done: a lost isolate asks
                    // them again. A bucket's creation is marked; a listing page is saved only
                    // before every `LIST_SAVE_EVERY` pages (it is asked again from the last
                    // page saved), and an alarm asks at most `LIST_PAGES_MAX`: the page under
                    // way is saved asked below, and asked at the next alarm, at once.
                    if matches!(ask, Some(Ask::List { .. })) {
                        if lists >= LIST_PAGES_MAX {
                            wake = Some(env.now_ms);
                            break;
                        }
                        if lists % LIST_SAVE_EVERY == 0 {
                            pending = None;
                            self.hold(&k.run, &m, &pending).await?;
                        }
                        lists += 1;
                    } else {
                        pending = match &ask {
                            Some(a @ Ask::CreateBucket { .. }) => Some(a.name().to_owned()),
                            _ => None,
                        };
                        self.hold(&k.run, &m, &pending).await?;
                    }
                    let slept = effects.iter().find_map(|e| match e {
                        Effect::Common(Common::Sleep { ms }) => Some(*ms),
                        _ => None,
                    });
                    if let Some(ms) = slept {
                        let ms = i64::try_from(ms).unwrap_or(i64::MAX);
                        wake = Some(env.now_ms.saturating_add(ms));
                        break;
                    }
                    outcome = Some(match &ask {
                        // A retry's bucket: first, whether this space made it for that run.
                        Some(a @ Ask::CheckBucket { bucket, run }) => {
                            match self.retry_owned(k, bucket, run).await {
                                Ok(None) => cf.answer(k, a, made).await,
                                Ok(Some(reason)) => Outcome::Answer(Answer::Refused { reason }),
                                Err(e) => failed(e),
                            }
                        }
                        Some(a) => cf.answer(k, a, made).await,
                        None => Outcome::Reply(Done::Done),
                    });
                }
                Step::Wait => break,
                Step::Done(r) => {
                    report = Some(r);
                    break;
                }
            }
        }
        self.hold(&k.run, &m, &pending).await?;
        if let Some(r) = &report {
            put_json(self.state, &report_key(&k.run), r).await?;
        }
        let status = match &report {
            Some(r) => ending_word(r.ending).to_owned(),
            None => word(m.phase).to_owned(),
        };
        let figures = m.progress.clone().map(|c| super::Figures {
            objects: c.objects,
            transferred: c.transferred,
            skipped: c.skipped,
            failed: c.failed,
        });
        let error = report
            .as_ref()
            .and_then(|r| r.problems.iter().find(|p| p.is_error()))
            .map(|p| p.message.clone());
        let (ends, job_id, now) = (m.deadline_ms(), m.job_id.clone(), env.now_ms);
        let (failed, skipped) = (m.failed, m.skipped);
        let complete = report.as_ref().map(Report::complete);
        update(self.state, &copy_key(&k.run), |kept: &mut Kept| {
            kept.status = status.clone();
            // The ask done; one made since is kept for the next alarm.
            if kept.asked == asked {
                kept.asked = None;
            }
            kept.wake_ms = wake;
            if let Some(f) = &figures {
                kept.figures = f.clone();
            }
            kept.figures.failed = kept.figures.failed.max(failed);
            kept.figures.skipped = kept.figures.skipped.max(skipped);
            kept.ends_ms = ends;
            kept.job_id = job_id.clone();
            kept.updated_ms = Some(now);
            // Compared again, its former error is the new run's to say, or none.
            if error.is_some() || asked.as_ref().is_some_and(|a| a.want == Want::Compare) {
                kept.error = error.clone();
            }
            kept.complete = complete;
            Ok(true)
        })
        .await?;
        let line = format!(
            "import {}: {status}{}",
            k.run,
            wake.map(|w| format!(", next in {} s", (w - now).max(0) / 1000))
                .unwrap_or_default()
        );
        Ok((wake, line))
    }

    /// Whether run `k` may retry into `bucket`: it is a retry of `run` into that bucket, and
    /// this space keeps run `run`, ended, of this space, with that same bucket. None when it
    /// may; else why not.
    pub async fn retry_owned(
        &self,
        k: &Kept,
        bucket: &str,
        run: &str,
    ) -> Result<Option<String>, String> {
        let space = &self.cfg.space;
        if k.job.retry_of.as_deref() != Some(run) || k.job.bucket != bucket {
            return Ok(Some(format!(
                "run {} does not retry run {run} into {bucket}",
                k.run
            )));
        }
        if !pigeon_buckets_import::valid_run(run) || run == k.run {
            return Ok(Some(format!("{run} is not another run's id")));
        }
        let Some((earlier, _)) = get_json::<S, Kept>(self.state, &copy_key(run)).await? else {
            return Ok(Some(format!("no import {run} is kept in {space}")));
        };
        if earlier.job.space != *space {
            return Ok(Some(format!(
                "import {run} copied for {}, not {space}",
                earlier.job.space
            )));
        }
        if earlier.job.bucket != bucket {
            return Ok(Some(format!(
                "import {run} filled {}, not {bucket}",
                earlier.job.bucket
            )));
        }
        if !earlier.ended() {
            return Ok(Some(format!(
                "import {run} is {}: only an ended run is retried",
                earlier.status
            )));
        }
        Ok(None)
    }

    async fn hold(&self, run: &str, m: &Import, pending: &Option<String>) -> Result<(), String> {
        put_json(
            self.state,
            &state_key(run),
            &Held {
                machine: m.save(),
                pending: pending.clone(),
            },
        )
        .await
    }
}
