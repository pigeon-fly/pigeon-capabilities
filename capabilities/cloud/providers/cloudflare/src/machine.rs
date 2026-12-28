//! A space's host jobs as machines (plan.md, "H: hosts as data", H2): the account read
//! ([`read`]), the run of an approved plan ([`run`]) and the executor ([`executor`]) ask for
//! Cloudflare calls and object reads and writes as [`Effect`]s; the runtime does them and
//! answers each with an [`Outcome`].
//!
//! Each job is written as plain sequential code over a [`Script`]: every effect it asks for is
//! answered from the outcomes logged so far, and the first one not yet answered halts the job
//! ([`Halt::Ask`]). A [`Scripted`] machine keeps the job's inputs and that log; each step runs
//! the job again from the start over the longer log. The job is deterministic given its inputs
//! and the log, so a run resumes from a snapshot by its log alone, and a transcript (each
//! effect and the outcome it got) is its fixture.
//!
//! What no effect carries: a token's value (the runtime keeps each minted one by its id,
//! [`Key::Minted`]) and the bytes of a staged object or module (asked for by SHA-256, checked
//! by the runtime: [`Effect::PutStaged`], [`Effect::Upload`]), or a secret's value (held by
//! the runtime for one run and asked for by its SHA-256: [`Effect::PutSecret`]).

pub mod executor;
pub mod git;
pub mod read;
pub mod run;

use pigeon_kit::{Declaration, Env, Machine, Problem, Problems, SchemaRange, Step};
use pigeon_spaces_plan::host::run::BundleRef;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Call, List, Request, Response};

/// The key a call is sent with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "key", content = "id")]
pub enum Key {
    /// The key the runtime was given for the job (the owner's, at a bootstrap).
    Run,
    /// The executor's parent key (`MINT_KEY`): it lists, mints and revokes tokens only.
    Parent,
    /// A token the job minted ([`Effect::Mint`]), by its id.
    Minted(String),
    /// No key: the job only writes through the Worker's bindings.
    None,
}

/// What a job asks the runtime to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Send a request with a key; answered [`Outcome::Answer`].
    Send { request: Request, key: Key },
    /// An object's bytes; answered [`Outcome::Object`].
    Get { bucket: String, key: String },
    /// Write an object; answered [`Outcome::Done`].
    Put {
        bucket: String,
        key: String,
        bytes: Vec<u8>,
        content_type: String,
        cache_control: Option<String>,
    },
    /// Write the bytes staged (or built) as `sha256`, checked against it; answered
    /// [`Outcome::Done`].
    PutStaged {
        bucket: String,
        key: String,
        sha256: String,
        content_type: String,
        cache_control: Option<String>,
    },
    /// [`Effect::PutStaged`] through the API with `with`, for a bucket the Worker running the
    /// job does not bind (a site moving to a new bucket: the Worker that binds it is uploaded
    /// after the publish); answered [`Outcome::Done`].
    PutStagedApi {
        bucket: String,
        key: String,
        sha256: String,
        content_type: String,
        cache_control: Option<String>,
        with: Key,
    },
    /// Delete an object; answered [`Outcome::Done`].
    Delete { bucket: String, key: String },
    /// Wait `ms` milliseconds before asking again for what is not ready yet; answered
    /// [`Outcome::Done`].
    Pause { ms: u64 },
    /// Upload a Worker: `request` carries the metadata part; the runtime adds the bundle's
    /// modules (loaded by hash, checked, their digest with `texts` equal to `digest`) and sends
    /// it; answered [`Outcome::Answer`].
    Upload {
        request: Request,
        bundle: BundleRef,
        digest: String,
        texts: Vec<(String, String)>,
        key: Key,
    },
    /// Mint a token with the parent key from `body` (`cloud.tokens::mint_body`); the runtime
    /// keeps its value by id. Answered [`Outcome::Minted`].
    Mint { body: Value },
    /// Make a lending key: a fresh Ed25519 seed set as Worker `worker`'s secret `LEND_KEY`
    /// (with `key`), its public half written to `bucket`/`object`. Answered
    /// [`Outcome::Public`].
    LendKey {
        worker: String,
        bucket: String,
        object: String,
        key: Key,
    },
    /// Make a trust key: a fresh P-256 scalar set as Worker `worker`'s secret `TRUST_KEY`
    /// (with `key`), its public half written to `bucket`/`object`. Answered
    /// [`Outcome::Public`].
    TrustKey {
        worker: String,
        bucket: String,
        object: String,
        key: Key,
    },
    /// Set Worker `worker`'s secret `name` (with `key`) to the value the runtime holds as
    /// `sha256`: sealed for this one run, checked against it, never in the job, a transcript
    /// or an outcome. Answered [`Outcome::Done`].
    PutSecret {
        worker: String,
        name: String,
        sha256: String,
        key: Key,
    },
    /// Make a git token for Artifacts repository `namespace`/`repo` (with `key`), living
    /// `ttl_s` seconds: the runtime keeps its value by id, for its caller alone. Answered
    /// [`Outcome::RepoToken`] (plan.md A2).
    RepoToken {
        namespace: String,
        repo: String,
        scope: crate::artifacts::Scope,
        ttl_s: u64,
        key: Key,
    },
}

impl Effect {
    /// What it is, for a transcript: its kind and where, with no bytes or secrets.
    pub fn describe(&self) -> Value {
        use serde_json::json;
        let body = |r: &Request| match &r.body {
            crate::Body::Json(v) => v.clone(),
            _ => Value::Null,
        };
        match self {
            Effect::Send { request, key } => json!({
                "effect": "send", "what": request.what(), "body": body(request), "key": key
            }),
            Effect::Get { bucket, key } => {
                json!({"effect": "get", "bucket": bucket, "object": key})
            }
            Effect::Put {
                bucket,
                key,
                content_type,
                ..
            } => {
                json!({"effect": "put", "bucket": bucket, "object": key, "content_type": content_type})
            }
            Effect::PutStaged {
                bucket,
                key,
                sha256,
                ..
            } => json!({"effect": "put_staged", "bucket": bucket, "object": key, "sha256": sha256}),
            Effect::PutStagedApi {
                bucket,
                key,
                sha256,
                with,
                ..
            } => json!({
                "effect": "put_staged_api", "bucket": bucket, "object": key, "sha256": sha256,
                "key": with
            }),
            Effect::Delete { bucket, key } => {
                json!({"effect": "delete", "bucket": bucket, "object": key})
            }
            Effect::Pause { ms } => json!({"effect": "pause", "ms": ms}),
            Effect::Upload {
                request,
                digest,
                key,
                ..
            } => json!({"effect": "upload", "what": request.what(), "digest": digest, "key": key}),
            Effect::Mint { body } => json!({"effect": "mint", "name": body.get("name")}),
            Effect::LendKey {
                worker,
                bucket,
                object,
                key,
            } => {
                json!({"effect": "lend_key", "worker": worker, "bucket": bucket, "object": object, "key": key})
            }
            Effect::TrustKey {
                worker,
                bucket,
                object,
                key,
            } => {
                json!({"effect": "trust_key", "worker": worker, "bucket": bucket, "object": object, "key": key})
            }
            // Not even the value's hash: only where it goes.
            Effect::PutSecret {
                worker, name, key, ..
            } => json!({"effect": "put_secret", "worker": worker, "name": name, "key": key}),
            Effect::RepoToken {
                namespace,
                repo,
                scope,
                ttl_s,
                key,
            } => json!({
                "effect": "repo_token", "namespace": namespace, "repo": repo, "scope": scope,
                "ttl_s": ttl_s, "key": key
            }),
        }
    }
}

/// What the runtime answers an effect with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum Outcome {
    /// A call's answer.
    Answer {
        status: u16,
        #[serde(default)]
        body: Value,
    },
    /// An object's bytes (as text when they are UTF-8, else base64), none when nothing is
    /// there.
    Object {
        #[serde(default)]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base64: Option<String>,
    },
    /// Done.
    Done,
    /// A minted token: never its value.
    Minted {
        id: String,
        name: String,
        #[serde(default)]
        expires_on: Option<String>,
    },
    /// A lending key's public half.
    Public { public: String },
    /// A repository's git token, made: never its value.
    RepoToken {
        id: String,
        scope: String,
        expires_at: String,
    },
    /// The effect could not be done (the network, a binding, a staged object's hash).
    Failed { message: String },
}

impl Outcome {
    /// A response as an answer: its body as JSON when it reads, else as a string.
    pub fn answer(r: &Response) -> Outcome {
        let body = serde_json::from_slice(&r.body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&r.body).into_owned()));
        Outcome::Answer {
            status: r.status,
            body,
        }
    }

    /// An object's bytes as an outcome.
    pub fn object(bytes: Option<Vec<u8>>) -> Outcome {
        use base64::Engine as _;
        match bytes {
            None => Outcome::Object {
                text: None,
                base64: None,
            },
            Some(b) => match String::from_utf8(b) {
                Ok(t) => Outcome::Object {
                    text: Some(t),
                    base64: None,
                },
                Err(e) => Outcome::Object {
                    text: None,
                    base64: Some(base64::engine::general_purpose::STANDARD.encode(e.into_bytes())),
                },
            },
        }
    }
}

/// Why a job stopped before its end.
#[derive(Clone, Debug, PartialEq)]
pub enum Halt {
    /// It asks for this effect, not yet answered.
    Ask(Box<Effect>),
    /// It cannot go on.
    Stop(Problems),
}

impl From<Problems> for Halt {
    fn from(p: Problems) -> Self {
        Halt::Stop(p)
    }
}

/// The problem codes of the machines.
pub mod codes {
    use pigeon_kit::Code;

    /// An effect failed at the runtime, or was answered with the wrong kind of outcome.
    pub const EFFECT: Code = Code::new("cloud.cloudflare.effect");
    /// A run, read or executor's job cannot go on.
    pub const JOB: Code = Code::new("cloud.cloudflare.job");
}

/// A problem stopping a job.
pub fn stop(message: impl Into<String>) -> Halt {
    Halt::Stop(Problems::one(Problem::error(codes::JOB, message)))
}

fn effect_failed(message: impl Into<String>) -> Halt {
    Halt::Stop(Problems::one(Problem::error(codes::EFFECT, message)))
}

/// The outcomes a job is answered from, and what it says as it goes.
pub struct Script<'a> {
    log: &'a [Outcome],
    at: usize,
    /// What the job said, step by step (the log a person reads).
    pub lines: Vec<String>,
}

impl<'a> Script<'a> {
    pub fn new(log: &'a [Outcome]) -> Self {
        Script {
            log,
            at: 0,
            lines: Vec::new(),
        }
    }

    /// Says a line.
    pub fn say(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }

    /// The outcome of `effect`: the next one logged, or a halt asking for it.
    pub fn ask(&mut self, effect: Effect) -> Result<Outcome, Halt> {
        match self.log.get(self.at) {
            Some(o) => {
                self.at += 1;
                Ok(o.clone())
            }
            None => Err(Halt::Ask(Box::new(effect))),
        }
    }

    fn send(&mut self, request: Request, key: &Key) -> Result<Response, Halt> {
        let what = request.what();
        match self.ask(Effect::Send {
            request,
            key: key.clone(),
        })? {
            Outcome::Answer { status, body } => {
                let bytes = match body {
                    Value::String(s) => s.into_bytes(),
                    v => serde_json::to_vec(&v).unwrap_or_default(),
                };
                Ok(Response::new(status, bytes))
            }
            Outcome::Failed { message } => Err(effect_failed(format!("{what}: {message}"))),
            other => Err(effect_failed(format!("{what} was answered {other:?}"))),
        }
    }

    /// A call's answer, read; its problems as they are, for a caller that goes on past them.
    pub fn try_call<R: 'static>(
        &mut self,
        call: Call<R>,
        key: &Key,
    ) -> Result<Result<R, Problems>, Halt> {
        let Call { request, read } = call;
        let r = self.send(request, key)?;
        Ok(read(&r))
    }

    /// A call's answer, read.
    pub fn call<R: 'static>(&mut self, call: Call<R>, key: &Key) -> Result<R, Halt> {
        Ok(self.try_call(call, key)??)
    }

    /// Every page of a list.
    pub fn all<R>(&mut self, list: List<R>, key: &Key) -> Result<Vec<R>, Halt> {
        let mut out = Vec::new();
        let mut at = list.first();
        loop {
            let r = self.send(list.request(&at), key)?;
            let (items, next) = list.read(&at, &r)?;
            out.extend(items);
            match next {
                Some(n) => at = n,
                None => return Ok(out),
            }
        }
    }

    /// An object's bytes; none when nothing is at the key.
    pub fn get(&mut self, bucket: &str, key: &str) -> Result<Option<Vec<u8>>, Halt> {
        use base64::Engine as _;
        match self.ask(Effect::Get {
            bucket: bucket.to_owned(),
            key: key.to_owned(),
        })? {
            Outcome::Object { text: Some(t), .. } => Ok(Some(t.into_bytes())),
            Outcome::Object {
                base64: Some(b), ..
            } => base64::engine::general_purpose::STANDARD
                .decode(b)
                .map(Some)
                .map_err(|e| effect_failed(format!("{bucket}/{key}: {e}"))),
            Outcome::Object { .. } => Ok(None),
            Outcome::Failed { message } => Err(effect_failed(format!("{bucket}/{key}: {message}"))),
            other => Err(effect_failed(format!(
                "{bucket}/{key} was answered {other:?}"
            ))),
        }
    }

    /// Asks for an effect answered [`Outcome::Done`].
    pub fn done(&mut self, effect: Effect) -> Result<(), Halt> {
        let what = effect.describe().to_string();
        match self.ask(effect)? {
            Outcome::Done => Ok(()),
            Outcome::Failed { message } => Err(effect_failed(format!("{what}: {message}"))),
            other => Err(effect_failed(format!("{what} was answered {other:?}"))),
        }
    }

    /// Writes an object.
    pub fn put(
        &mut self,
        bucket: &str,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        cache_control: Option<&str>,
    ) -> Result<(), Halt> {
        self.done(Effect::Put {
            bucket: bucket.to_owned(),
            key: key.to_owned(),
            bytes,
            content_type: content_type.to_owned(),
            cache_control: cache_control.map(str::to_owned),
        })
    }

    /// Writes `value` as JSON, not cached.
    pub fn put_json<V: Serialize>(
        &mut self,
        bucket: &str,
        key: &str,
        value: &V,
    ) -> Result<(), Halt> {
        let bytes = serde_json::to_vec_pretty(value)
            .map_err(|e| stop(format!("{key} does not write: {e}")))?;
        self.put(bucket, key, bytes, "application/json", Some("no-store"))
    }

    /// An object read as JSON; none when nothing is there.
    pub fn get_json<V: DeserializeOwned>(
        &mut self,
        bucket: &str,
        key: &str,
    ) -> Result<Option<V>, Halt> {
        match self.get(bucket, key)? {
            None => Ok(None),
            Some(b) => serde_json::from_slice(&b)
                .map(Some)
                .map_err(|e| stop(format!("{key} does not read: {e}"))),
        }
    }
}

/// A job a [`Scripted`] machine runs: its inputs are its state.
pub trait Job: Serialize + DeserializeOwned {
    /// What it ends with.
    type Done;
    /// Its name, as its effects' keys and its snapshots name it.
    const NAME: &'static str;
    /// What it does, from the start, over `cx`.
    fn run(&self, cx: &mut Script<'_>) -> Result<Self::Done, Halt>;
}

/// How a job ended: what it ended with, or why it stopped; and what it said.
#[derive(Clone, Debug, PartialEq)]
pub struct Ended<D> {
    pub result: Result<D, Problems>,
    pub lines: Vec<String>,
}

/// A job as a machine: its inputs and the outcomes so far.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scripted<J> {
    pub job: J,
    #[serde(default)]
    pub log: Vec<Outcome>,
}

impl<J: Job> Scripted<J> {
    pub fn new(job: J) -> Self {
        Scripted {
            job,
            log: Vec::new(),
        }
    }
}

impl<J: Job> Machine for Scripted<J> {
    type Effect = Effect;
    type Outcome = Outcome;
    type Receipt = Ended<J::Done>;
    const SNAPSHOT_SCHEMA: u32 = 1;
    const RESUMES: SchemaRange = SchemaRange::only(1);

    fn declaration() -> Declaration {
        Declaration::new(
            J::NAME,
            "A space's host job, run over the effects it asks for.",
            pigeon_kit::version!(),
        )
    }

    fn step(&mut self, _env: &Env, outcome: Option<Outcome>) -> Step<Effect, Ended<J::Done>> {
        if let Some(o) = outcome {
            self.log.push(o);
        }
        let mut cx = Script::new(&self.log);
        let r = self.job.run(&mut cx);
        let lines = cx.lines;
        match r {
            Ok(d) => Step::Done(Ended {
                result: Ok(d),
                lines,
            }),
            Err(Halt::Ask(e)) => Step::Do(vec![*e]),
            Err(Halt::Stop(p)) => Step::Done(Ended {
                result: Err(p),
                lines,
            }),
        }
    }

    fn save(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    fn load(state: Value) -> Result<Self, Problems> {
        serde_json::from_value(state).map_err(|e| {
            Problems::one(Problem::error(
                codes::JOB,
                format!("the snapshot does not read: {e}"),
            ))
        })
    }
}

/// Runs `job` over a transcript's outcomes (tests, and a host that answers effects at once):
/// each effect asked is handed to `answer`, until the job ends.
pub fn drive<J: Job>(job: J, answer: &mut dyn FnMut(&Effect) -> Outcome) -> Ended<J::Done> {
    let mut m = Scripted::new(job);
    let env = Env::test();
    let mut outcome = None;
    loop {
        match m.step(&env, outcome.take()) {
            Step::Do(effects) => {
                outcome = effects.first().map(&mut *answer);
            }
            Step::Wait => {
                return Ended {
                    result: Err(Problems::one(Problem::error(codes::JOB, "the job waits"))),
                    lines: vec![],
                };
            }
            Step::Done(e) => return e,
        }
    }
}

#[cfg(test)]
mod tests;
