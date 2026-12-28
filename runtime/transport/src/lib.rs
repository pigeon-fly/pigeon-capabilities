//! Runs a space's host jobs (`cloud.cloudflare::machine`) over the effects they ask for.
//!
//! A job decides; this crate does what it asks: sends a request with the key it names,
//! reads and writes objects, writes what was staged by its hash, uploads the Worker from its
//! modules' hashes, sets a Worker secret from the value held for the run (by its hash, never
//! in the job), mints a token with the parent key (keeping its value here, by id, never in
//! an outcome) and makes a lending key or a trust key. The caller gives the I/O: an [`Http`] (the Worker's
//! `fetch`, or reqwest in the command line), [`Objects`] (the Worker's bindings, or the API) and
//! [`Staged`] (the console's stage, or the files the command line built).
//!
//! [`Runner::run`] drives a job to its end: each effect is answered and its outcome handed
//! back, as `cloud.cloudflare::machine::drive` does for a transcript.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use pigeon_cloud_cloudflare::machine::run::check_digest;
use pigeon_cloud_cloudflare::machine::{Effect, Ended, Job, Key, Outcome, Scripted};
use pigeon_cloud_cloudflare::{Account, Body, Call, Part, Request, Response, Secret};
use pigeon_kit::{Env, Machine, Problem, Problems, Step};
use pigeon_spaces_names::lend::{Lender, SECRET};
use pigeon_spaces_plan::host::run::{check_staged, content_type};

pub mod apps;
pub mod buckets;
pub mod console;
pub mod copies;
pub mod dehydrates;
pub mod exports;
pub mod git;
pub mod imports;
pub mod transcodes;

/// Sends one request to Cloudflare's API with a token's value.
#[allow(async_fn_in_trait)]
pub trait Http {
    async fn send(&self, request: &Request, token: &str) -> Result<Response, String>;

    /// One request to `url` on another host than the API's (a git remote, plan.md A5), with
    /// `headers` and `body`; an answer of more than `max` bytes is refused. None reach one
    /// unless they say so.
    async fn send_to(
        &self,
        method: pigeon_cloud_cloudflare::Method,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
        max: usize,
    ) -> Result<Response, String> {
        let _ = (method, headers, body, max);
        Err(format!("{url}: this transport reaches the API alone"))
    }

    /// Waits `ms` milliseconds, between tries of a request (see [`ARTIFACTS_401_WAITS_MS`]).
    /// The default waits not at all.
    async fn pause(&self, ms: u64) {
        let _ = ms;
    }
}

/// The waits before trying an Artifacts request again that a token minted in this run was
/// refused with HTTP 401: about 30 s in all. Artifacts (in beta, December 2026) refuses a token
/// in its first moments that it takes a few seconds later; Workers and R2 take it at once.
/// Containers requests are given the same: not seen to need it, and a run would else fail alike
/// on every proposal, each with a token of its own.
pub const ARTIFACTS_401_WAITS_MS: &[u64] = &[1_000, 2_000, 4_000, 8_000, 15_000];

/// Objects in buckets, by bucket name.
#[allow(async_fn_in_trait)]
pub trait Objects {
    async fn get(&self, bucket: &str, key: &str) -> Result<Option<Vec<u8>>, String>;
    async fn put(
        &self,
        bucket: &str,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        cache_control: Option<&str>,
    ) -> Result<(), String>;
    async fn delete(&self, bucket: &str, key: &str) -> Result<(), String>;
}

/// The bytes staged (or built) as a SHA-256.
#[allow(async_fn_in_trait)]
pub trait Staged {
    async fn bytes(&self, sha256: &str) -> Result<Vec<u8>, String>;
}

/// The keys a run may use: never printed.
#[derive(Default)]
pub struct Keys {
    /// The key the runtime was given (a bootstrap's long-lived key).
    pub run: Option<String>,
    /// The executor's parent key (`MINT_KEY`).
    pub parent: Option<String>,
    /// The tokens minted in this run, by id.
    minted: BTreeMap<String, String>,
    /// The repositories' git tokens made in this run, by id (plan.md A2): for the caller.
    repo: BTreeMap<String, String>,
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keys(…)")
    }
}

impl Keys {
    pub fn new(run: Option<String>, parent: Option<String>) -> Self {
        Keys {
            run,
            parent,
            minted: BTreeMap::new(),
            repo: BTreeMap::new(),
        }
    }

    /// The git token made in this run as `id`, taken: once.
    pub fn take_repo_token(&mut self, id: &str) -> Option<String> {
        self.repo.remove(id)
    }

    fn value(&self, key: &Key) -> Result<Option<&str>, String> {
        match key {
            Key::None => Ok(None),
            Key::Run => self
                .run
                .as_deref()
                .map(Some)
                .ok_or_else(|| "no key was given for this run".to_owned()),
            Key::Parent => self
                .parent
                .as_deref()
                .map(Some)
                .ok_or_else(|| "no parent key (MINT_KEY) is there".to_owned()),
            Key::Minted(id) => self
                .minted
                .get(id)
                .map(|s| Some(s.as_str()))
                .ok_or_else(|| format!("token {id} was not minted in this run")),
        }
    }
}

/// A fresh 32-byte seed.
pub type Seed = fn() -> Result<[u8; 32], String>;

/// What answers a job's effects.
pub struct Runner<'a, H, O, S> {
    pub account: String,
    pub http: &'a H,
    pub objects: &'a O,
    pub staged: &'a S,
    pub keys: Keys,
    /// A fresh seed, for a lending key or a trust key; none where none may be made.
    pub seed: Option<Seed>,
}

fn failed(message: impl Into<String>) -> Outcome {
    Outcome::Failed {
        message: message.into(),
    }
}

impl<H: Http, O: Objects, S: Staged> Runner<'_, H, O, S> {
    async fn send(&self, request: &Request, key: &Key) -> Result<Response, String> {
        let Some(token) = self.keys.value(key)? else {
            return Err(format!("{} needs a key", request.what()));
        };
        let mut r = self.http.send(request, token).await?;
        // A token just minted can be refused by Artifacts for a few seconds: tried again.
        let service = if request.path.contains("/artifacts/") {
            "Artifacts"
        } else if request.path.contains("/containers/") {
            "Containers"
        } else {
            return Ok(r);
        };
        if !matches!(key, Key::Minted(_)) {
            return Ok(r);
        }
        let mut waited = 0;
        for &ms in ARTIFACTS_401_WAITS_MS {
            if r.status != 401 {
                return Ok(r);
            }
            self.http.pause(ms).await;
            waited += ms;
            r = self.http.send(request, token).await?;
        }
        if r.status == 401 {
            return Err(format!(
                "{}: HTTP 401 for {} s after the token was minted ({} tries): {service} did not \
                 take the minted token",
                request.what(),
                waited / 1000,
                ARTIFACTS_401_WAITS_MS.len() + 1
            ));
        }
        Ok(r)
    }

    /// The outcome of one effect.
    pub async fn answer(&mut self, effect: &Effect) -> Outcome {
        match self.answer_or(effect).await {
            Ok(o) => o,
            Err(e) => failed(e),
        }
    }

    async fn answer_or(&mut self, effect: &Effect) -> Result<Outcome, String> {
        match effect {
            Effect::Send { request, key } => {
                let mut o = Outcome::answer(&self.send(request, key).await?);
                // A repository's create or fork answers with a git token: never kept.
                if request.path.contains("/artifacts/")
                    && let Outcome::Answer { body, .. } = &mut o
                {
                    pigeon_cloud_cloudflare::artifacts::scrub_tokens(body);
                }
                Ok(o)
            }
            Effect::RepoToken {
                namespace,
                repo,
                scope,
                ttl_s,
                key,
            } => {
                let call =
                    Account::new(&self.account).create_repo_token(namespace, repo, *scope, *ttl_s);
                let r = self.send(&call.request, key).await?;
                let t = (call.read)(&r).map_err(|p| p.to_string())?;
                self.keys
                    .repo
                    .insert(t.id.clone(), t.value.expose().to_owned());
                Ok(Outcome::RepoToken {
                    id: t.id,
                    scope: t.scope,
                    expires_at: t.expires_at,
                })
            }
            Effect::Pause { ms } => {
                self.http.pause(*ms).await;
                Ok(Outcome::Done)
            }
            Effect::Get { bucket, key } => {
                Ok(Outcome::object(self.objects.get(bucket, key).await?))
            }
            Effect::Put {
                bucket,
                key,
                bytes,
                content_type,
                cache_control,
            } => {
                self.objects
                    .put(
                        bucket,
                        key,
                        bytes.clone(),
                        content_type,
                        cache_control.as_deref(),
                    )
                    .await?;
                Ok(Outcome::Done)
            }
            Effect::PutStaged {
                bucket,
                key,
                sha256,
                content_type,
                cache_control,
            } => {
                let bytes = self.staged.bytes(sha256).await?;
                check_staged(sha256, &bytes).map_err(|p| p.to_string())?;
                self.objects
                    .put(bucket, key, bytes, content_type, cache_control.as_deref())
                    .await?;
                Ok(Outcome::Done)
            }
            Effect::PutStagedApi {
                bucket,
                key,
                sha256,
                content_type,
                cache_control,
                with,
            } => {
                let bytes = self.staged.bytes(sha256).await?;
                check_staged(sha256, &bytes).map_err(|p| p.to_string())?;
                let call = Account::new(&self.account).put_object(
                    bucket,
                    key,
                    bytes,
                    content_type,
                    cache_control.as_deref(),
                );
                let r = self.send(&call.request, with).await?;
                (call.read)(&r).map_err(|p| p.to_string())?;
                Ok(Outcome::Done)
            }
            Effect::Delete { bucket, key } => {
                self.objects.delete(bucket, key).await?;
                Ok(Outcome::Done)
            }
            Effect::Upload {
                request,
                bundle,
                digest,
                texts,
                key,
            } => {
                let mut loaded = Vec::new();
                for m in &bundle.modules {
                    let bytes = self.staged.bytes(&m.sha256).await?;
                    check_staged(&m.sha256, &bytes).map_err(|p| p.to_string())?;
                    loaded.push((m.clone(), bytes));
                }
                check_digest(
                    bundle,
                    loaded.iter().map(|(m, b)| (m.name.as_str(), b.as_slice())),
                    texts,
                    digest,
                )
                .map_err(|p| p.to_string())?;
                let Body::Multipart(mut parts) = request.body.clone() else {
                    return Err("the upload's request is not multipart".into());
                };
                for (m, bytes) in loaded {
                    let content_type = content_type(&m.name)
                        .map(str::to_owned)
                        .unwrap_or(m.content_type);
                    parts.push(Part {
                        name: m.name.clone(),
                        filename: Some(m.name),
                        content_type,
                        bytes,
                    });
                }
                let full =
                    Request::new(request.method, request.path.clone(), Body::Multipart(parts));
                Ok(Outcome::answer(&self.send(&full, key).await?))
            }
            Effect::Mint { body } => {
                let call = Account::new(&self.account).mint(body);
                let r = self.send(&call.request, &Key::Parent).await?;
                let m = (call.read)(&r).map_err(|p| p.to_string())?;
                self.keys
                    .minted
                    .insert(m.id.clone(), m.value.expose().to_owned());
                Ok(Outcome::Minted {
                    id: m.id,
                    name: m.name,
                    expires_on: m.expires_on,
                })
            }
            Effect::LendKey {
                worker,
                bucket,
                object,
                key,
            } => {
                let seed = self.seed.ok_or("no lending key can be made here")?;
                // The seed lives in the key, which forgets it when dropped.
                let lender = Lender::from_seed(seed()?);
                let call = Account::new(&self.account).put_secret(
                    worker,
                    SECRET,
                    &Secret::new(lender.secret()),
                );
                let r = self.send(&call.request, key).await?;
                (call.read)(&r).map_err(|p| p.to_string())?;
                let public = lender.public();
                self.objects
                    .put(
                        bucket,
                        object,
                        format!("{public}\n").into_bytes(),
                        "text/plain; charset=utf-8",
                        Some("no-store"),
                    )
                    .await?;
                Ok(Outcome::Public { public })
            }
            Effect::TrustKey {
                worker,
                bucket,
                object,
                key,
            } => {
                let seed = self.seed.ok_or("no trust key can be made here")?;
                // A seed is a P-256 scalar unless it is zero or past the group's order (about
                // one in 2^32): then another is drawn.
                let (secret, public) = (0..4)
                    .find_map(|_| {
                        let s = seed().ok()?;
                        let p = pigeon_identity_oauth::exchange::public_key(&s).ok()?;
                        Some((s, p))
                    })
                    .ok_or("no P-256 key could be made from the seeds given")?;
                let call = Account::new(&self.account).put_secret(
                    worker,
                    pigeon_spaces::trust::SECRET,
                    &Secret::new(URL_SAFE_NO_PAD.encode(secret)),
                );
                let r = self.send(&call.request, key).await?;
                (call.read)(&r).map_err(|p| p.to_string())?;
                self.objects
                    .put(
                        bucket,
                        object,
                        format!("{public}\n").into_bytes(),
                        "text/plain; charset=utf-8",
                        Some("no-store"),
                    )
                    .await?;
                Ok(Outcome::Public { public })
            }
            Effect::PutSecret {
                worker,
                name,
                sha256,
                key,
            } => {
                // Held for this run only (the console's request, never a bucket); checked
                // against the hash the job names, then sent in the request's body alone.
                let bytes = self.staged.bytes(sha256).await?;
                check_staged(sha256, &bytes).map_err(|p| p.to_string())?;
                let value = Secret::new(
                    String::from_utf8(bytes).map_err(|_| "the secret is not UTF-8".to_owned())?,
                );
                let call = Account::new(&self.account).put_secret(worker, name, &value);
                let r = self.send(&call.request, key).await?;
                (call.read)(&r).map_err(|p| p.to_string())?;
                Ok(Outcome::Done)
            }
        }
    }

    /// Runs `job` to its end, each effect answered here.
    pub async fn run<J: Job>(&mut self, job: J) -> Ended<J::Done> {
        let mut m = Scripted::new(job);
        let env = Env::test();
        let mut outcome = None;
        loop {
            match m.step(&env, outcome.take()) {
                Step::Do(effects) => {
                    if let Some(e) = effects.first() {
                        outcome = Some(self.answer(e).await);
                    }
                }
                Step::Wait => {
                    return Ended {
                        result: Err(Problems::one(Problem::error(
                            pigeon_cloud_cloudflare::machine::codes::JOB,
                            "the job waits",
                        ))),
                        lines: vec![],
                    };
                }
                Step::Done(e) => return e,
            }
        }
    }
}

/// Sends `call` with `token` over `http` and reads its answer.
pub async fn call<H: Http, R>(http: &H, token: &str, call: Call<R>) -> Result<R, String> {
    let r = http.send(&call.request, token).await?;
    (call.read)(&r).map_err(|p| p.to_string())
}

/// Objects through the API, on the run's key (the command line).
pub struct ApiObjects<'a, H> {
    pub account: String,
    pub http: &'a H,
    pub token: String,
}

impl<H: Http> Objects for ApiObjects<'_, H> {
    async fn get(&self, bucket: &str, key: &str) -> Result<Option<Vec<u8>>, String> {
        call(
            self.http,
            &self.token,
            Account::new(&self.account).get_object(bucket, key),
        )
        .await
    }

    async fn put(
        &self,
        bucket: &str,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        cache_control: Option<&str>,
    ) -> Result<(), String> {
        call(
            self.http,
            &self.token,
            Account::new(&self.account).put_object(bucket, key, bytes, content_type, cache_control),
        )
        .await
    }

    async fn delete(&self, bucket: &str, key: &str) -> Result<(), String> {
        call(
            self.http,
            &self.token,
            Account::new(&self.account).delete_object(bucket, key),
        )
        .await
    }
}

/// Staged bytes held in memory, by SHA-256 (what the command line built).
#[derive(Default)]
pub struct Memory(pub BTreeMap<String, Vec<u8>>);

impl Memory {
    /// Keeps `bytes` by their SHA-256, which it answers.
    pub fn keep(&mut self, bytes: Vec<u8>) -> String {
        let sha = pigeon_web_sha(&bytes);
        self.0.insert(sha.clone(), bytes);
        sha
    }
}

fn pigeon_web_sha(bytes: &[u8]) -> String {
    use sha2::{Digest as _, Sha256};
    hex::encode(Sha256::digest(bytes))
}

impl Staged for Memory {
    async fn bytes(&self, sha256: &str) -> Result<Vec<u8>, String> {
        self.0
            .get(sha256)
            .cloned()
            .ok_or_else(|| format!("nothing was built as {sha256}"))
    }
}

#[cfg(test)]
mod tests;
