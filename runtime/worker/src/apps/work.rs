//! The executor's work on an app: the signing identity's run and the release's, stepped by its
//! alarm. What to do next is the capability's to say (`apps.publish`'s `next`); this does it and
//! keeps the record, each time on condition that it is still where it was.
//!
//! A step whose answer is lost with its isolate is looked up on the next alarm, never asked
//! again blindly: the build by its meta-data, the certificate by its key, the upload by its
//! number.

use pigeon_approvals_audit::Kind;
use pigeon_apps::{Build, State, next_build_number};
use pigeon_apps_apple::api::{self, Certificate, Profile};
use pigeon_apps_apple::{csr, der, token, upload};
use pigeon_apps_publish::{
    DIST_KEY, Identity, IdentityStep, Next, Settings, Stage, next, start::wait_ms,
};
use pigeon_ci_buildkite::builds;
use pigeon_ci_buildkite::oidc::Key;
use pigeon_kit::Env;
use pigeon_kit::problem::Problems;
use pigeon_runtime_transport::Http;
use pigeon_web::publish::sha256_hex;
use serde_json::Value;

use super::{
    CURRENT, Current, IDENTITY, KeptRelease, KeptRun, archive_key, icon_key, release_key, run_key,
};
use crate::console::Console;
use crate::store::{Store, get_json, put_json, update};

/// The meta-data a build is found again by.
pub const META: &str = "pigeon-release";
/// The branch a build is asked for on: what the job's token must say.
pub const BRANCH: &str = "main";
/// How long before a step that failed for now is tried again.
const AGAIN_MS: i64 = 60_000;
/// How long before the Worker is looked at again for a secret it was just given.
const KEY_LOOK_MS: i64 = 30_000;
/// The most steps one alarm takes.
const STEPS: usize = 12;

/// The world as an app's work needs it: the runtime's, or a test's double.
///
/// An error never holds a URL past its host, a header or a key: a part's URL is a permission
/// by itself.
#[allow(async_fn_in_trait)]
pub trait Io {
    /// One request; the answer's status and body.
    async fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<Vec<u8>>,
    ) -> Result<(u16, Vec<u8>), String>;
    /// The Worker's secret `name`.
    fn secret(&self, name: &str) -> Option<String>;
    /// A new RSA key of 2048 bits, PKCS#8.
    async fn new_rsa(&self) -> Result<Vec<u8>, String>;
    /// RSASSA-PKCS1-v1_5 with SHA-256 over `data`, by a PKCS#8 key.
    async fn sign_rsa(&self, pkcs8: &[u8], data: &[u8]) -> Result<Vec<u8>, String>;
    /// Whether `signature` over `data` is `key`'s, RSASSA-PKCS1-v1_5 with SHA-256.
    async fn verify_rsa(&self, key: &Key, signature: &[u8], data: &[u8]) -> Result<bool, String>;
}

/// What an alarm did, and when to step again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tick {
    pub said: Vec<String>,
    pub wake_ms: Option<i64>,
}

/// Why a step stopped.
#[derive(Debug)]
enum Halt {
    /// For now: said, and tried again after so long.
    Later(String, i64),
    /// For good: the run fails with this reason.
    Fail(String),
}

impl From<Problems> for Halt {
    fn from(p: Problems) -> Halt {
        if api::retryable(&p) {
            Halt::Later(p.to_string(), AGAIN_MS)
        } else {
            Halt::Fail(p.to_string())
        }
    }
}

/// The bucket or the network: for now.
fn later(e: String) -> Halt {
    Halt::Later(e, AGAIN_MS)
}

enum Flow {
    /// Step again now.
    Again,
    /// Step again after so long.
    Wait(i64),
    Over,
}

/// The PKCS#8 bytes of the Worker's distribution key and the SHA-256 of its public half.
pub(super) fn dist_key<I: Io>(io: &I) -> Option<(Vec<u8>, Vec<u8>, String)> {
    let pkcs8 = der::private_pem(&io.secret(DIST_KEY)?).ok()?;
    let public = der::rsa_public(&pkcs8).ok()?;
    let print = sha256_hex(&public);
    Some((pkcs8, public, print))
}

/// App Store Connect, asked with the team's token.
async fn apple<I: Io>(io: &I, s: &Settings, now_ms: i64, ask: api::Ask) -> Result<Value, Halt> {
    let key = io
        .secret(&s.asc_key)
        .ok_or_else(|| Halt::Fail(format!("the secret {} is not set", s.asc_key)))?;
    let token = token::token(&key, &s.asc_issuer_id, &s.asc_key_id, now_ms)?;
    let mut headers = vec![("authorization".to_owned(), format!("Bearer {token}"))];
    let body = match &ask.body {
        Some(b) => {
            headers.push(("content-type".to_owned(), "application/json".to_owned()));
            Some(serde_json::to_vec(b).map_err(|e| Halt::Fail(e.to_string()))?)
        }
        None => None,
    };
    let url = format!("{}{}", api::HOST, ask.path);
    let (status, body) = io
        .send(ask.method.as_str(), &url, &headers, body)
        .await
        .map_err(later)?;
    Ok(api::answer(status, &body)?)
}

/// Buildkite, asked with the API token.
async fn buildkite<I: Io>(io: &I, s: &Settings, ask: builds::Ask) -> Result<Value, Halt> {
    let token = io
        .secret(&s.buildkite_token)
        .ok_or_else(|| Halt::Fail(format!("the secret {} is not set", s.buildkite_token)))?;
    let mut headers = vec![(
        "authorization".to_owned(),
        format!("Bearer {}", token.trim()),
    )];
    let method = if ask.body.is_some() { "POST" } else { "GET" };
    let body = match &ask.body {
        Some(b) => {
            headers.push(("content-type".to_owned(), "application/json".to_owned()));
            Some(serde_json::to_vec(b).map_err(|e| Halt::Fail(e.to_string()))?)
        }
        None => None,
    };
    let url = format!("{}{}", builds::HOST, ask.path);
    let (status, body) = io.send(method, &url, &headers, body).await.map_err(later)?;
    Ok(builds::answer(status, &body)?)
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// Steps the space's identity run and its release, whichever is under way.
    pub async fn apps<I: Io>(&self, env: &Env, io: &I) -> Tick {
        let mut tick = Tick::default();
        if !super::selected(self.cfg) {
            return tick;
        }
        let now = match super::current(self.state).await {
            Ok(c) => c,
            Err(e) => {
                tick.said.push(format!("app: {e}"));
                tick.wake_ms = Some(env.now_ms + AGAIN_MS);
                return tick;
            }
        };
        if let Some(run) = &now.run {
            self.step_run(run, env, io, &mut tick).await;
        }
        if let Some(release) = &now.release {
            self.step_release(release, env, io, &mut tick).await;
        }
        tick
    }

    async fn step_run<I: Io>(&self, run: &str, env: &Env, io: &I, tick: &mut Tick) {
        let wait = match self.identity_step(run, env, io).await {
            Ok(Flow::Over) => None,
            Ok(Flow::Again) => Some(0),
            Ok(Flow::Wait(ms)) => Some(ms),
            Err(Halt::Later(why, ms)) => {
                tick.said
                    .push(format!("identity {run}: {why}; again later"));
                Some(ms)
            }
            Err(Halt::Fail(why)) => {
                tick.said.push(format!("identity {run} failed: {why}"));
                self.run_over(run, &why, env.now_ms).await;
                None
            }
        };
        wake(tick, env.now_ms, wait);
    }

    async fn run_over(&self, run: &str, why: &str, now_ms: i64) {
        let mut ended = false;
        let k = update(self.state, &run_key(run), |k: &mut KeptRun| {
            ended = k.work.open();
            k.work.fail(why, now_ms);
            Ok(ended)
        })
        .await;
        if ended && let Ok(Some(k)) = k {
            let line = format!("app identity {run} failed: {why}");
            let r = k.audit(Kind::Ended, "identity", &self.cfg.space, line, now_ms);
            self.audit(&format!("app-{run}-failed"), &r).await;
        }
    }

    /// One step of an identity's run.
    async fn identity_step<I: Io>(&self, run: &str, env: &Env, io: &I) -> Result<Flow, Halt> {
        let now = env.now_ms;
        let key = run_key(run);
        let Some((k, _)) = get_json::<S, KeptRun>(self.state, &key)
            .await
            .map_err(later)?
        else {
            return Ok(Flow::Over);
        };
        if !k.work.open() {
            return Ok(Flow::Over);
        }
        let s = super::settings(self.cfg).map_err(Halt::Fail)?;
        if !k.job.fits(&s) {
            return Err(Halt::Fail("the record selects another app now".into()));
        }
        let kept = get_json::<S, Identity>(self.state, IDENTITY)
            .await
            .map_err(later)?
            .map(|(i, _)| i);
        let here = dist_key(io);
        let print = here.as_ref().map(|(_, _, p)| p.as_str());
        match k.work.next(print, kept.as_ref(), now) {
            IdentityStep::Over => Ok(Flow::Over),
            IdentityStep::Fail(why) => Err(Halt::Fail(why)),
            IdentityStep::Wait => Ok(Flow::Wait(KEY_LOOK_MS)),
            IdentityStep::MakeKey => {
                let pkcs8 = io.new_rsa().await.map_err(Halt::Fail)?;
                let print = sha256_hex(&der::rsa_public(&pkcs8)?);
                // Kept before the Worker has it: setting a secret restarts this object.
                update(self.state, &key, |k: &mut KeptRun| {
                    k.work.key = Some(print.clone());
                    k.work.key_ms = Some(now);
                    k.work.stage = Stage::Key;
                    k.work.moved_ms = now;
                    Ok(true)
                })
                .await
                .map_err(later)?;
                let line = format!(
                    "app identity {run}: key made (public half {})",
                    &print[..12]
                );
                let r = k.audit(Kind::Run, "identity", &self.cfg.space, line, now);
                self.audit(&format!("app-{run}-key"), &r).await;
                self.put_made_secret(env, DIST_KEY, &der::pem_of(&pkcs8))
                    .await
                    .map_err(Halt::Fail)?;
                Ok(Flow::Wait(KEY_LOOK_MS))
            }
            IdentityStep::Ask => {
                let Some((pkcs8, public, print)) = here else {
                    return Ok(Flow::Wait(KEY_LOOK_MS));
                };
                self.ask_apple(&k, &s, &pkcs8, &public, &print, env, io)
                    .await
            }
        }
    }

    /// With the Worker's key: the bundle id and what it may do, the key's certificate, a new
    /// profile. Each is looked for before it is made, so a run cut short goes on.
    #[allow(clippy::too_many_arguments)]
    async fn ask_apple<I: Io>(
        &self,
        k: &KeptRun,
        s: &Settings,
        pkcs8: &[u8],
        public: &[u8],
        print: &str,
        env: &Env,
        io: &I,
    ) -> Result<Flow, Halt> {
        let now = env.now_ms;
        let ask = |a: api::Ask| apple(io, s, now, a);
        let job = &k.job;
        let v = ask(api::find_bundle(&job.bundle_id)).await?;
        let bundle = match api::read_bundle(&v, &job.bundle_id)? {
            Some(id) => id,
            None => {
                let v = ask(api::register_bundle(&job.bundle_id, &job.name)).await?;
                api::made_id(&v, "the bundle id")?
            }
        };
        let needed = api::needed(job.sign_in, job.push);
        let mut has = api::read_capabilities(&ask(api::capabilities(&bundle)).await?);
        for kind in needed {
            if !has.iter().any(|h| h == kind) {
                ask(api::add_capability(&bundle, kind)).await?;
                has.push(kind.to_owned());
            }
        }
        let there = ask(api::certificates()).await?;
        let certificate: Certificate = match api::read_certificates(&there, public)
            .into_iter()
            .find(|c| pigeon_apps_publish::identity::holds(&c.expires, now))
        {
            Some(c) => c,
            None => {
                let info = csr::info("pigeon distribution", public);
                let signature = io.sign_rsa(pkcs8, &info).await.map_err(Halt::Fail)?;
                let request = csr::request(&info, &signature);
                let v = ask(api::create_certificate(&request)).await?;
                api::read_certificate(&v, public)?
            }
        };
        // A name of its own for each try: a profile whose answer was lost keeps its name.
        let mut name = String::new();
        update(self.state, &run_key(&job.run), |k: &mut KeptRun| {
            name = k.work.profile_name();
            Ok(true)
        })
        .await
        .map_err(later)?;
        let v = ask(api::create_profile(&name, &bundle, &certificate.id)).await?;
        let profile: Profile = api::read_profile(&v)?;
        let identity = Identity {
            bundle_id: job.bundle_id.clone(),
            team_id: job.team_id.clone(),
            key: print.to_owned(),
            certificate,
            profile,
            capabilities: has,
            run: job.run.clone(),
            made_ms: now,
        };
        put_json(self.state, IDENTITY, &identity)
            .await
            .map_err(later)?;
        update(self.state, &run_key(&job.run), |k: &mut KeptRun| {
            k.work.stage = Stage::Done;
            k.work.moved_ms = now;
            Ok(true)
        })
        .await
        .map_err(later)?;
        let line = format!(
            "app identity {} made: certificate {}, profile {}",
            job.run, identity.certificate.serial, identity.profile.uuid
        );
        let r = k.audit(Kind::Ended, "identity", &self.cfg.space, line, now);
        self.audit(&format!("app-{}", job.run), &r).await;
        Ok(Flow::Over)
    }

    async fn step_release<I: Io>(&self, id: &str, env: &Env, io: &I, tick: &mut Tick) {
        let mut wait = Some(0);
        for _ in 0..STEPS {
            match self.release_step(id, env, io).await {
                Ok(Flow::Again) => continue,
                Ok(Flow::Wait(ms)) => wait = Some(ms),
                Ok(Flow::Over) => wait = None,
                Err(Halt::Later(why, ms)) => {
                    tick.said.push(format!("release {id}: {why}; again later"));
                    wait = Some(ms);
                }
                Err(Halt::Fail(why)) => {
                    tick.said.push(format!("release {id} failed: {why}"));
                    self.release_failed(id, &why, env.now_ms).await;
                    wait = None;
                }
            }
            break;
        }
        wake(tick, env.now_ms, wait);
    }

    /// Ends release `id` with a reason, unless it is over; what it held is let go.
    pub(super) async fn release_failed(&self, id: &str, why: &str, now_ms: i64) {
        let mut ended = false;
        let k = update(self.state, &release_key(id), |k: &mut KeptRelease| {
            ended = k.work.state.open();
            k.work.fail(why, now_ms);
            Ok(ended)
        })
        .await;
        match k {
            Ok(Some(k)) if ended => {
                let line = format!(
                    "app release {id} failed: {}",
                    k.work.why.as_deref().unwrap_or("")
                );
                let r = k.audit(Kind::Ended, "start", &self.cfg.space, line, now_ms);
                self.audit(&format!("app-{id}-failed"), &r).await;
                self.let_go(&k).await;
            }
            Ok(_) => {}
            Err(e) => crate::log(&format!("release {id} was not failed: {e}")),
        }
    }

    /// The archive and the icon a release that is over held. A failure is logged: each is
    /// small, or replaced by nothing else.
    async fn let_go(&self, k: &KeptRelease) {
        for key in [archive_key(&k.work.id), icon_key(&k.work.icon_sha256)] {
            if let Err(e) = self.state.delete(&key).await {
                crate::log(&format!("{key} was not deleted: {e}"));
            }
        }
    }

    /// Changes release `id` while it is still in `state`; false when it moved meanwhile.
    async fn while_in(
        &self,
        id: &str,
        state: State,
        mut f: impl FnMut(&mut pigeon_apps::Release),
    ) -> Result<bool, Halt> {
        let mut done = false;
        update(self.state, &release_key(id), |k: &mut KeptRelease| {
            done = k.work.state == state;
            if done {
                f(&mut k.work);
            }
            Ok(done)
        })
        .await
        .map_err(later)?;
        Ok(done)
    }

    /// One step of a release.
    async fn release_step<I: Io>(&self, id: &str, env: &Env, io: &I) -> Result<Flow, Halt> {
        let now = env.now_ms;
        let Some((k, _)) = get_json::<S, KeptRelease>(self.state, &release_key(id))
            .await
            .map_err(later)?
        else {
            return Ok(Flow::Over);
        };
        let r = &k.work;
        let todo = next(r, now);
        if todo == Next::Over {
            return Ok(Flow::Over);
        }
        let s = super::settings(self.cfg).map_err(Halt::Fail)?;
        if !k.job.fits(&s) {
            return Err(Halt::Fail("the record selects another app now".into()));
        }
        let ask = |a: api::Ask| apple(io, &s, now, a);
        let number = r.build_number.unwrap_or(0);
        match &todo {
            Next::Over => Ok(Flow::Over),
            Next::Fail(why) => Err(Halt::Fail(why.clone())),
            Next::Number => {
                let print = dist_key(io).map(|(_, _, p)| p);
                let identity = get_json::<S, Identity>(self.state, IDENTITY)
                    .await
                    .map_err(later)?
                    .map(|(i, _)| i)
                    .ok_or_else(|| Halt::Fail("there is no signing identity".into()))?;
                identity.usable(&s, print.as_deref(), now)?;
                let app = api::read_app(&ask(api::find_app(&s.bundle_id)).await?, &s.bundle_id)?;
                let theirs = api::read_highest(&ask(api::builds(&app)).await?);
                // The number is given out before it is used: none is given twice.
                let mut c: Current = super::current(self.state).await.map_err(later)?;
                let number = next_build_number(theirs, c.last_number);
                c.last_number = Some(number);
                put_json(self.state, CURRENT, &c).await.map_err(later)?;
                self.while_in(id, State::Queued, |r| r.build_number = Some(number))
                    .await?;
                Ok(Flow::Again)
            }
            Next::Build => {
                let mut mine = false;
                self.while_in(id, State::Queued, |r| {
                    mine = r.asked_ms.is_none();
                    if mine {
                        r.asked_ms = Some(now);
                    }
                })
                .await?;
                if !mine {
                    return Ok(Flow::Wait(wait_ms(&Next::FindBuild)));
                }
                let new = builds::NewBuild {
                    commit: r.source.clone(),
                    branch: BRANCH.into(),
                    message: format!("{} {} ({number})", r.name, r.version),
                    env: vec![
                        ("PIGEON_ORIGIN".into(), self.cfg.origin().to_owned()),
                        ("PIGEON_RELEASE".into(), id.to_owned()),
                    ],
                    meta_data: vec![(META.into(), id.to_owned())],
                };
                let new = builds::create(&s.buildkite_org, &s.buildkite_pipeline, &new)?;
                let made = buildkite(io, &s, new).await?;
                self.built(&k, builds::read(&made)?, now).await
            }
            Next::FindBuild => {
                let find = builds::find(&s.buildkite_org, &s.buildkite_pipeline, META, id)?;
                let found = match buildkite(io, &s, find).await {
                    Ok(v) => builds::read_found(&v)?,
                    // A token that may not read builds: the wait ends it.
                    Err(Halt::Fail(e)) => return Err(Halt::Later(e, AGAIN_MS)),
                    Err(e) => return Err(e),
                };
                match found.filter(|b| b.commit == r.source) {
                    Some(b) => self.built(&k, b, now).await,
                    None => Ok(Flow::Wait(wait_ms(&todo))),
                }
            }
            Next::WatchBuild => {
                let Some(b) = &r.build else {
                    return Err(Halt::Fail("the release has no build".into()));
                };
                let get = builds::get(&s.buildkite_org, &s.buildkite_pipeline, b.number)?;
                // Not being able to look does not end a release: its own time does.
                let b = match buildkite(io, &s, get).await {
                    Ok(v) => builds::read(&v)?,
                    Err(Halt::Fail(e) | Halt::Later(e, _)) => {
                        return Err(Halt::Later(e, wait_ms(&todo)));
                    }
                };
                if !b.lost() && b.state != "passed" {
                    return Ok(Flow::Wait(wait_ms(&todo)));
                }
                // The job may have sent its archive while this looked.
                let still = get_json::<S, KeptRelease>(self.state, &release_key(id))
                    .await
                    .map_err(later)?
                    .is_some_and(|(k, _)| matches!(k.work.state, State::Building | State::Signing));
                if !still {
                    return Ok(Flow::Again);
                }
                Err(Halt::Fail(format!(
                    "the build ended ({}) without sending the app",
                    b.state
                )))
            }
            Next::Upload => {
                let app = api::read_app(&ask(api::find_app(&s.bundle_id)).await?, &s.bundle_id)?;
                // Looked for first: an upload whose answer was lost. A look that is refused
                // does not stop the upload, whose number App Store Connect takes once.
                let there = match ask(upload::find_upload(&app, number)).await {
                    Ok(v) => upload::read_uploads(&v, &r.version, number),
                    Err(Halt::Fail(_)) => None,
                    Err(e) => return Err(e),
                };
                let uid = match there {
                    Some(u) => u,
                    None => {
                        let v = ask(upload::create_upload(&app, &r.version, number)).await?;
                        api::made_id(&v, "the upload")?
                    }
                };
                self.while_in(id, State::Uploading, |r| r.upload.id = Some(uid.clone()))
                    .await?;
                Ok(Flow::Again)
            }
            Next::Reserve => {
                let (Some(uid), Some(ipa)) = (&r.upload.id, &r.ipa) else {
                    return Err(Halt::Fail("the release has no archive".into()));
                };
                let v = ask(upload::create_file(uid, ipa.size)).await?;
                let file = api::made_id(&v, "the file")?;
                self.while_in(id, State::Uploading, |r| r.upload.file = Some(file.clone()))
                    .await?;
                Ok(Flow::Again)
            }
            Next::Send => {
                let (Some(file), Some(ipa)) = (&r.upload.file, &r.ipa) else {
                    return Err(Halt::Fail("the release has no archive".into()));
                };
                let v = ask(upload::read_file(file)).await?;
                if !upload::file_whole(&v) {
                    for p in upload::parts(&v, ipa.size)? {
                        let (bytes, _) = self
                            .state
                            .range(&archive_key(id), p.offset, p.length)
                            .await
                            .map_err(later)?
                            .filter(|(b, _)| b.len() as u64 == p.length)
                            .ok_or_else(|| Halt::Fail("the archive is gone".into()))?;
                        // Its own headers alone: the team's token is not for that host.
                        let (status, _) = io
                            .send(&p.method, &p.url, &p.headers, Some(bytes))
                            .await
                            .map_err(later)?;
                        if !(200..300).contains(&status) {
                            return Err(Halt::Later(
                                format!("a part of the upload was answered {status}"),
                                AGAIN_MS,
                            ));
                        }
                    }
                    ask(upload::commit_file(file)).await?;
                }
                let moved = self
                    .while_in(id, State::Uploading, |r| {
                        r.upload.sent = true;
                        r.state = State::Processing;
                        r.moved_ms = now;
                    })
                    .await?;
                if moved {
                    let line =
                        format!("app release {id}: build {number} sent to App Store Connect");
                    let a = k.audit(Kind::Run, "start", &self.cfg.space, line, now);
                    self.audit(&format!("app-{id}-sent"), &a).await;
                    self.let_go(&k).await;
                }
                Ok(Flow::Wait(wait_ms(&Next::WatchProcessing)))
            }
            Next::WatchProcessing => {
                let Some(uid) = &r.upload.id else {
                    return Err(Halt::Fail("the release has no upload".into()));
                };
                match upload::read_state(&ask(upload::upload_state(uid)).await?) {
                    upload::Processing::Going(word) => {
                        self.while_in(id, State::Processing, |r| {
                            r.processing = Some(word.clone());
                        })
                        .await?;
                        Ok(Flow::Wait(wait_ms(&todo)))
                    }
                    upload::Processing::Refused(found) => Err(Halt::Fail(format!(
                        "App Store Connect refused the build: {found}"
                    ))),
                    upload::Processing::Done => {
                        self.while_in(id, State::Processing, |r| {
                            r.processing = Some("VALID".into());
                            r.state = State::Ready;
                            r.moved_ms = now;
                        })
                        .await?;
                        let line = format!("app release {id}: build {number} is in TestFlight");
                        let a = k.audit(Kind::Ended, "start", &self.cfg.space, line, now);
                        self.audit(&format!("app-{id}"), &a).await;
                        Ok(Flow::Over)
                    }
                }
            }
        }
    }

    /// The build release `k` asked for is made: kept, and looked at again in a while.
    async fn built(&self, k: &KeptRelease, b: builds::Build, now: i64) -> Result<Flow, Halt> {
        let id = &k.work.id;
        let build = Build {
            id: b.id,
            number: b.number,
            url: b.web_url,
        };
        let moved = self
            .while_in(id, State::Queued, |r| {
                r.build = Some(build.clone());
                r.state = State::Building;
                r.moved_ms = now;
            })
            .await?;
        if moved {
            let line = format!(
                "app release {id} started: {} {} ({}), build {} of commit {}",
                k.work.name,
                k.work.version,
                k.work.build_number.unwrap_or(0),
                build.number,
                k.work.source
            );
            let a = k.audit(Kind::Run, "start", &self.cfg.space, line, now);
            self.audit(&format!("app-{id}-started"), &a).await;
        }
        Ok(Flow::Wait(wait_ms(&Next::WatchBuild)))
    }
}

fn wake(tick: &mut Tick, now_ms: i64, wait: Option<i64>) {
    if let Some(ms) = wait {
        let at = now_ms + ms;
        tick.wake_ms = Some(tick.wake_ms.map_or(at, |w| w.min(at)));
    }
}
