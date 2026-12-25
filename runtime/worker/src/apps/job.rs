//! What a release's job asks of the Worker (docs/apps.md, "The job's calls"):
//! `POST /_pigeon/apps/job/<step>` on the console's own name, before any session is looked at.
//!
//! A call is answered only to the job of the build this Worker made for the release it names:
//! its identity token, signed by the builder, must say so ([`Console::prove`]) before a byte of
//! its body is read. Whatever is not proven gets the one refusal, and only the log says why.
//!
//! The signing identity is handed out once in a release: the record says so, on condition that
//! nothing else changed it, before the answer is made. An answer lost on the way is a release
//! lost: a new one is started, never the key sent twice.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pigeon_approvals_audit::Kind;
use pigeon_apps::{IPA_MAX, Ipa, State};
use pigeon_apps_apple::{der, export_options};
use pigeon_apps_publish::Identity;
use pigeon_ci_buildkite::oidc;
use pigeon_kit::Env;
use pigeon_kit::problem::Problems;
use pigeon_runtime_transport::Http;
use pigeon_web::publish::sha256_hex;
use serde::Deserialize;
use serde_json::{Value, json};

use super::work::{BRANCH, Io, dist_key};
use super::{IDENTITY, KeptRelease, archive_key, files, icon_key, release_key};
use crate::console::Console;
use crate::store::{Store, get_json, put_json_if};

/// Where the job's calls are answered, and what its token's audience ends with (without the
/// last slash).
pub const PREFIX: &str = "/_pigeon/apps/job/";
/// The most bytes of a call that sends no archive.
const SMALL_MAX: u64 = 8 * 1024;

/// One of the job's calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Start,
    Identity,
    Upload,
    Fail,
}

/// The step `path` (with or without a query) asks for.
pub fn step(path: &str) -> Option<Step> {
    match path.split('?').next()?.strip_prefix(PREFIX)? {
        "start" => Some(Step::Start),
        "identity" => Some(Step::Identity),
        "upload" => Some(Step::Upload),
        "fail" => Some(Step::Fail),
        _ => None,
    }
}

/// Whether `path` is under the job's calls, a step or not.
pub fn is_path(path: &str) -> bool {
    path.starts_with(PREFIX)
}

/// A call's method, host and headers: what is looked at before its body.
#[derive(Clone, Copy, Debug)]
pub struct Call<'a> {
    pub method: &'a str,
    pub host: &'a str,
    pub path: &'a str,
    pub authorization: Option<&'a str>,
    /// `X-Pigeon-Release`.
    pub release: Option<&'a str>,
    /// `X-Pigeon-Sha256`, of an archive.
    pub sha256: Option<&'a str>,
    /// `Content-Length`.
    pub length: Option<u64>,
}

/// A call proven to come from the release's own build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proven {
    pub step: Step,
    pub release: String,
    /// The builder's id of the job.
    job: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FailBody {
    why: String,
}

/// Why a call is refused: for the log, never the caller.
type Why = String;

fn why(p: Problems) -> Why {
    p.to_string()
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// Whether `c` comes from the build of the release it names. The token is read and judged
    /// against the release first; the builder's keys are fetched, and the signature checked,
    /// only for one that fits a release under way.
    pub async fn prove<I: Io>(&self, c: &Call<'_>, io: &I, now_ms: i64) -> Result<Proven, Why> {
        let step = step(c.path).ok_or("no such step")?;
        if c.method != "POST" || !c.host.eq_ignore_ascii_case(&self.cfg.rp.id) {
            return Err("not a call to the console's name".into());
        }
        if !super::selected(self.cfg) {
            return Err("the space selects no app".into());
        }
        let s = super::settings(self.cfg)?;
        let release = c
            .release
            .filter(|r| pigeon_apps::valid_id(r))
            .ok_or("no release is named")?;
        let jwt = c
            .authorization
            .and_then(|a| a.strip_prefix("Bearer "))
            .ok_or("no token")?;
        let max = if step == Step::Upload {
            IPA_MAX
        } else {
            SMALL_MAX
        };
        match c.length {
            Some(n) if n > max => return Err(format!("a body of {n} bytes is too large")),
            None if step == Step::Upload => return Err("the archive's length is not said".into()),
            _ => {}
        }
        let token = oidc::read(jwt.trim()).map_err(why)?;
        let (k, _) = get_json::<S, KeptRelease>(self.state, &release_key(release))
            .await?
            .ok_or("no such release")?;
        let r = &k.work;
        if !r.state.open() || r.stale(now_ms) {
            return Err(format!("release {release} is over"));
        }
        if !k.job.fits(&s) {
            return Err("the record selects another app now".into());
        }
        let build = r.build.as_ref().ok_or("the release has no build yet")?;
        let audience = format!("{}{}", self.cfg.origin(), PREFIX.trim_end_matches('/'));
        token
            .claims
            .check(
                &oidc::Expect {
                    audience: &audience,
                    organization: &k.job.buildkite_org,
                    pipeline: &k.job.buildkite_pipeline,
                    build_number: build.number,
                    commit: &r.source,
                    branch: BRANCH,
                },
                now_ms,
            )
            .map_err(why)?;
        let (status, keys) = io.send("GET", oidc::JWKS, &[], None).await?;
        if status != 200 {
            return Err(format!("the builder's keys were answered {status}"));
        }
        let keys: Value =
            serde_json::from_slice(&keys).map_err(|_| "the builder's keys do not read")?;
        let key = oidc::key(&keys, &token.kid).map_err(why)?;
        if !io
            .verify_rsa(&key, &token.signature, token.signed.as_bytes())
            .await?
        {
            return Err("the token's signature is not the builder's".into());
        }
        Ok(Proven {
            step,
            release: release.to_owned(),
            job: token.claims.job,
        })
    }

    /// Does a proven call and answers it. The executor is woken for what comes next
    /// ([`Console::take_wake_copies`]).
    pub async fn job<I: Io>(
        &self,
        p: &Proven,
        c: &Call<'_>,
        body: Vec<u8>,
        io: &I,
        env: &Env,
    ) -> Result<Value, Why> {
        let id = &p.release;
        let now = env.now_ms;
        let (mut k, etag) = get_json::<S, KeptRelease>(self.state, &release_key(id))
            .await?
            .ok_or("no such release")?;
        let moved = || format!("release {id} changed while it was answered");
        match p.step {
            Step::Start => {
                k.work.start(&p.job, now).map_err(why)?;
                let r = &k.work;
                let icon = self
                    .state
                    .get(&icon_key(&r.icon_sha256))
                    .await?
                    .ok_or("the release's icon is gone")?;
                let files: Vec<Value> = files::rendered_files(
                    r,
                    &k.job.team_id,
                    self.cfg.origin(),
                    icon.bytes,
                )?
                .into_iter()
                .map(|(path, bytes)| json!({ "path": path, "base64": STANDARD.encode(bytes) }))
                .collect();
                if !put_json_if(self.state, &release_key(id), &k, &etag).await? {
                    return Err(moved());
                }
                Ok(json!({
                    "release": id, "build_number": k.work.build_number,
                    "version": k.work.version, "bundle_id": k.work.bundle_id, "files": files,
                }))
            }
            Step::Identity => {
                k.work.hand_identity(&p.job, now).map_err(why)?;
                let s = super::settings(self.cfg)?;
                let key = dist_key(io);
                let identity = get_json::<S, Identity>(self.state, IDENTITY)
                    .await?
                    .map(|(i, _)| i)
                    .ok_or_else(|| "there is no signing identity".to_owned())
                    .and_then(|i| {
                        i.usable(&s, key.as_ref().map(|(_, _, p)| p.as_str()), now)
                            .map(|()| i)
                            .map_err(why)
                    });
                let (identity, pkcs8) = match (identity, key) {
                    (Ok(i), Some((pkcs8, _, _))) => (i, pkcs8),
                    (i, _) => {
                        // Nothing was handed out: the release cannot be signed, and says so.
                        let e = i
                            .err()
                            .unwrap_or_else(|| "the Worker has no signing key".into());
                        self.release_failed(id, &e, now).await;
                        return Err(e);
                    }
                };
                // Marked before it is answered: of two calls at once, one lands.
                if !put_json_if(self.state, &release_key(id), &k, &etag).await? {
                    return Err(moved());
                }
                let line = format!(
                    "app release {id}: the signing identity handed to job {} (certificate {})",
                    p.job, identity.certificate.serial
                );
                let a = k.audit(Kind::Run, "start", &self.cfg.space, line, now);
                self.audit(&format!("app-{id}-identity"), &a).await;
                let uuid = &identity.profile.uuid;
                Ok(json!({
                    "team_id": identity.team_id,
                    "bundle_id": identity.bundle_id,
                    "profile_uuid": uuid,
                    "certificate": identity.certificate.content,
                    "profile": identity.profile.content,
                    "private_key": der::pem_of(&pkcs8),
                    "export_options": export_options(&identity.team_id, &identity.bundle_id, uuid),
                }))
            }
            Step::Upload => {
                let ipa = Ipa {
                    sha256: c.sha256.unwrap_or("").to_ascii_lowercase(),
                    size: body.len() as u64,
                };
                if c.length.is_some_and(|n| n != ipa.size) {
                    return Err("the archive is not as long as said".into());
                }
                let new = k.work.take_ipa(&p.job, ipa.clone(), now).map_err(why)?;
                if !new {
                    // The same archive again: its answer was lost.
                    return Ok(json!({ "state": k.work.state }));
                }
                // An IPA is a zip.
                if !body.starts_with(b"PK") {
                    return Err("the body is not an archive".into());
                }
                if sha256_hex(&body) != ipa.sha256 {
                    return Err("the archive is not the one its hash says".into());
                }
                self.state
                    .put(&archive_key(id), body, "application/octet-stream", None)
                    .await?;
                if !put_json_if(self.state, &release_key(id), &k, &etag).await? {
                    return Err(moved());
                }
                let line = format!(
                    "app release {id}: archive taken from job {} ({} bytes, sha256 {})",
                    p.job, ipa.size, ipa.sha256
                );
                let a = k.audit(Kind::Run, "start", &self.cfg.space, line, now);
                self.audit(&format!("app-{id}-upload"), &a).await;
                self.wake_copies.set(true);
                Ok(json!({ "state": k.work.state }))
            }
            Step::Fail => {
                let b: FailBody =
                    serde_json::from_slice(&body).map_err(|_| "the body does not read")?;
                // Its own job alone, once it has started; before, any job of the build. What
                // reached App Store Connect is no longer the job's to fail.
                if k.work.job.as_ref().is_some_and(|j| *j != p.job) {
                    return Err("the release belongs to another job".into());
                }
                if !matches!(k.work.state, State::Building | State::Signing) {
                    return Err(format!(
                        "a {} release is not the job's",
                        k.work.state.word()
                    ));
                }
                let said = pigeon_apps::release::clean(&b.why);
                self.release_failed(id, &format!("the build said: {said}"), now)
                    .await;
                Ok(json!({ "state": State::Failed }))
            }
        }
    }
}
