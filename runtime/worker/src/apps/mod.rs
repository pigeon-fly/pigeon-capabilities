//! A space's own app (docs/apps.md): what its `apps.publish` selection says, for the parts of
//! the Worker that serve it, and its releases.
//!
//! - **Started** by the writes `apps.publish.identity` and `apps.publish.start`, proposed and
//!   approved with the passkey as any capability write is (`console::writes`). Once claimed,
//!   [`dispatch`] keeps the run and the executor's alarm steps it ([`work`]).
//! - **Kept** in the console's state bucket under `_pigeon/apps/`: the signing identity's public
//!   parts, each run and each release, and while a release needs them its icon and its archive.
//!   The distribution key is a Worker secret alone: never in a bucket, a log, a record, a reason.
//! - **Answered to the Mac** at `/_pigeon/apps/job/` ([`job`]), for the build this Worker made
//!   and nobody else.
//! - **Read** at [`APPS_STATUS`] by the owner or a proposer key (`pigeon app status`).

pub mod files;
pub mod job;
pub mod work;

#[cfg(target_arch = "wasm32")]
pub mod host;

use pigeon_approvals::executor::Order;
use pigeon_approvals_audit::{Kind, Record as Audit};
use pigeon_apps::Release;
use pigeon_apps_publish::{Identity, IdentityRun, IdentitySpec, Settings, StartSpec};
use pigeon_kit::address::{Address, SpaceRef};
use pigeon_kit::change::Subject;
use pigeon_kit::problem::{Problem, Problems};
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::apps::APPS_STATUS;
use pigeon_spaces::Record;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::console::writes::{DISPATCH, Dispatch};
use crate::console::{Config, Console, Reply};
use crate::store::{Store, get_json, put_json};

pub use work::Tick;

/// The capability a space selects for its app.
pub const APPS_PUBLISH: &str = "apps.publish";

/// What the selection says that serving the app needs. Never a secret: a slot is its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppSettings {
    pub bundle_id: String,
    pub team_id: String,
    /// The association file, OAuth and the contract are served to the app.
    pub sign_in: bool,
    /// Pushes are sent (with `apns_key` and `apns_key_id`).
    pub push: bool,
    pub apns_key_id: String,
    /// The Worker secret holding the APNs key: `NAME` of `${NAME}`.
    pub apns_key_slot: Option<String>,
}

impl AppSettings {
    /// The space's app; none when the record does not select one. The record as written: its
    /// `${NAME}`s not filled.
    pub fn of(record: &Record) -> Option<AppSettings> {
        let o = &record.capabilities.get(APPS_PUBLISH)?.options;
        let text = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        let on = |k: &str| o.get(k).and_then(Value::as_bool).unwrap_or(false);
        let slot = |k: &str| {
            text(k)
                .strip_prefix("${")
                .and_then(|s| s.strip_suffix('}'))
                .map(str::to_owned)
        };
        Some(AppSettings {
            bundle_id: text("bundle_id"),
            team_id: text("team_id"),
            sign_in: on("sign_in"),
            push: on("push"),
            apns_key_id: text("apns_key_id"),
            apns_key_slot: slot("apns_key"),
        })
    }
}

/// `apps.publish`'s writes.
pub const APPS_IDENTITY: &str = "apps.publish.identity";
pub const APPS_START: &str = "apps.publish.start";

/// Where the console answers what `pigeon app status` reads.
pub const STATUS: &str = APPS_STATUS;

/// The signing identity's public parts.
pub const IDENTITY: &str = "_pigeon/apps/identity.json";
/// The identity's runs, by run id.
pub const RUNS: &str = "_pigeon/apps/identity-runs/";
/// The releases, by id.
pub const RELEASES: &str = "_pigeon/apps/releases/";
/// The newest run and release, and the last build number given out.
pub const CURRENT: &str = "_pigeon/apps/current.json";
/// The icons of releases not over yet, by SHA-256.
pub const ICONS: &str = "_pigeon/apps/icons/";
/// The archives on their way to App Store Connect.
pub const ARCHIVES: &str = "_pigeon/apps/ipa/";

/// How many releases the status lists, newest first.
const SHOWN: usize = 10;

pub fn run_key(run: &str) -> String {
    format!("{RUNS}{run}.json")
}

pub fn release_key(release: &str) -> String {
    format!("{RELEASES}{release}.json")
}

pub fn icon_key(sha256: &str) -> String {
    format!("{ICONS}{sha256}.png")
}

pub fn archive_key(release: &str) -> String {
    format!("{ARCHIVES}{release}.ipa")
}

/// An approved write as kept, with what has become of it. Never a secret.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kept<J, W> {
    /// The console's proposal and the approval it ran under.
    pub proposal: String,
    pub approval: String,
    /// The order's idempotency key (`<approval>/<digest>/<index>`).
    pub key: String,
    /// The subject's digest.
    pub subject: String,
    pub approved_by: String,
    pub approved_ms: i64,
    pub job: J,
    pub work: W,
}

pub type KeptRun = Kept<IdentitySpec, IdentityRun>;
pub type KeptRelease = Kept<StartSpec, Release>;

impl<J, W> Kept<J, W> {
    fn of(d: &Dispatch<'_>, job: J, work: W) -> Self {
        let (approved_by, approved_ms) = d.approved();
        Kept {
            proposal: d.proposal.to_owned(),
            approval: d.approval.id.clone(),
            key: d.order.key.clone(),
            subject: d.order.subject.digest().to_string(),
            approved_by,
            approved_ms,
            job,
            work,
        }
    }

    /// An audit record of something this write did: a line, and never a secret.
    fn audit(&self, kind: Kind, write: &str, space: &str, line: String, at_ms: i64) -> Audit {
        let mut r = Audit::new(kind, at_ms, &self.approved_by, line);
        r.approval = Some(self.approval.clone());
        r.digest = Some(self.subject.clone());
        r.subjects = vec![Address::new(space, APPS_PUBLISH, write).to_string()];
        r.by = Some(self.approved_by.clone());
        r.key = Some(self.key.clone());
        r
    }
}

/// [`CURRENT`], as kept.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Current {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_number: Option<u64>,
}

/// The selection's options, whole, from the record as written (its `${NAME}`s not filled).
pub fn settings(cfg: &Config) -> Result<Settings, String> {
    let record = pigeon_spaces::parse(&cfg.record_text).map_err(|p| p.to_string())?;
    pigeon_runtime_transport::apps::settings(&record)
}

/// Whether this space selects an app: what the job's calls and the alarm look at first.
pub fn selected(cfg: &Config) -> bool {
    cfg.record.capabilities.contains_key(APPS_PUBLISH)
}

fn ours(space: &str, named: &str, subject: &Subject) -> Result<(), String> {
    if named != space || !subject.to.is_in(&SpaceRef::local(space)) {
        return Err(format!("the app is for space {named}, not for {space}"));
    }
    Ok(())
}

/// The identity asked for, refused unless it checks and is for `space`.
pub fn check_identity(space: &str, subject: &Subject) -> Result<IdentitySpec, String> {
    let job: IdentitySpec = subject.change_as().map_err(|p| p.to_string())?;
    job.check().into_result(()).map_err(|p| p.to_string())?;
    ours(space, &job.space, subject)?;
    Ok(job)
}

/// The release asked for, refused unless it checks and is for `space`.
pub fn check_start(space: &str, subject: &Subject) -> Result<StartSpec, String> {
    let job: StartSpec = subject.change_as().map_err(|p| p.to_string())?;
    job.check().into_result(()).map_err(|p| p.to_string())?;
    ours(space, &job.space, subject)?;
    Ok(job)
}

/// What the card of one of these writes says, in words.
pub fn card_lines(tool: &str, subject: &Subject) -> Vec<String> {
    match tool {
        APPS_IDENTITY => subject.change_as::<IdentitySpec>().map(|j| j.says()).ok(),
        APPS_START => subject.change_as::<StartSpec>().map(|j| j.says()).ok(),
        _ => None,
    }
    .unwrap_or_default()
}

/// Whether nothing else is under way: one identity or release at a time, since each needs the
/// key and the profile to stay as they are.
async fn free<S: Store>(state: &S, c: &Current) -> Result<(), String> {
    if let Some(run) = &c.run
        && let Some((k, _)) = get_json::<S, KeptRun>(state, &run_key(run)).await?
    {
        pigeon_apps_publish::identity::free(Some(&k.work)).map_err(|p| p.to_string())?;
    }
    if let Some(r) = &c.release
        && let Some((k, _)) = get_json::<S, KeptRelease>(state, &release_key(r)).await?
    {
        pigeon_apps_publish::start::free(Some(&k.work)).map_err(|p| p.to_string())?;
    }
    Ok(())
}

async fn current<S: Store>(state: &S) -> Result<Current, String> {
    Ok(get_json::<S, Current>(state, CURRENT)
        .await?
        .map(|(c, _)| c)
        .unwrap_or_default())
}

fn answer(run: &str, status: &str, kept: String) -> Value {
    json!({ "run": run, "status": status, "queued_for": "Executor", "kept": kept })
}

/// Keeps an approved write for the executor, once: handed on again, it answers as before.
pub async fn dispatch<S: Store>(state: &S, d: &Dispatch<'_>) -> Result<Value, Problems> {
    keep(state, d)
        .await
        .map_err(|m| Problems::one(Problem::error(DISPATCH, m)))
}

async fn keep<S: Store>(state: &S, d: &Dispatch<'_>) -> Result<Value, String> {
    if let Some(v) = kept(state, d.order).await? {
        return Ok(v);
    }
    let space = d.order.subject.to.space.id.clone();
    let mut now = current(state).await?;
    free(state, &now).await?;
    let once = |id: &str| format!("run {id} was started before: an id starts once");
    if d.order.subject.to.tool_ref().to_string() == APPS_IDENTITY {
        let job = check_identity(&space, &d.order.subject)?;
        let id = job.run.clone();
        if state.has(&run_key(&id)).await? {
            return Err(once(&id));
        }
        let work = IdentityRun::new(job.clone(), d.now_ms);
        // Current first: a run kept and not current would never be stepped.
        now.run = Some(id.clone());
        put_json(state, CURRENT, &now).await?;
        put_json(state, &run_key(&id), &Kept::of(d, job, work)).await?;
        return Ok(answer(&id, "queued", run_key(&id)));
    }
    let job = check_start(&space, &d.order.subject)?;
    let id = job.release.clone();
    if state.has(&release_key(&id)).await? {
        return Err(once(&id));
    }
    // The stage is swept; the release keeps its icon until it is over.
    let icon = state
        .get(&pigeon_web_console::host::at::stage(&job.icon_sha256))
        .await?
        .ok_or("the icon is no longer staged: propose the release again")?;
    state
        .put(&icon_key(&job.icon_sha256), icon.bytes, "image/png", None)
        .await?;
    let work = job.release(d.now_ms);
    now.release = Some(id.clone());
    put_json(state, CURRENT, &now).await?;
    put_json(state, &release_key(&id), &Kept::of(d, job, work)).await?;
    Ok(answer(&id, "queued", release_key(&id)))
}

/// What was kept for `order` when it was handed on; none when it never was.
pub async fn kept<S: Store>(state: &S, order: &Order) -> Result<Option<Value>, String> {
    let s = &order.subject;
    if s.to.tool_ref().to_string() == APPS_IDENTITY {
        let Ok(job) = s.change_as::<IdentitySpec>() else {
            return Ok(None);
        };
        let key = run_key(&job.run);
        let k = get_json::<S, KeptRun>(state, &key).await?;
        return Ok(k
            .filter(|(k, _)| k.key == order.key)
            .map(|_| answer(&job.run, "queued", key)));
    }
    let Ok(job) = s.change_as::<StartSpec>() else {
        return Ok(None);
    };
    let key = release_key(&job.release);
    let k = get_json::<S, KeptRelease>(state, &key).await?;
    Ok(k.filter(|(k, _)| k.key == order.key)
        .map(|(k, _)| answer(&job.release, k.work.state.word(), key)))
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// Refuses, as it is proposed, one of these writes that could not run: another app than the
    /// record's, something else under way, an icon that is not staged or not one, no signing
    /// identity. Every other write passes.
    pub(crate) async fn admit_app(
        &self,
        tool: &str,
        subject: &Subject,
        now_ms: i64,
    ) -> Result<(), String> {
        let not_ours =
            "it is not the app the record selects now: run the command again on this commit";
        match tool {
            APPS_IDENTITY => {
                let job = check_identity(&self.cfg.space, subject)?;
                if !job.fits(&settings(self.cfg)?) {
                    return Err(not_ours.into());
                }
            }
            APPS_START => {
                let job = check_start(&self.cfg.space, subject)?;
                let s = settings(self.cfg)?;
                if !job.fits(&s) {
                    return Err(not_ours.into());
                }
                let icon = self
                    .state
                    .get(&pigeon_web_console::host::at::stage(&job.icon_sha256))
                    .await?
                    .ok_or("the icon is not staged")?;
                pigeon_apps::icon::check(&icon.bytes).map_err(|p| p.to_string())?;
                let (id, _) = get_json::<S, Identity>(self.state, IDENTITY)
                    .await?
                    .ok_or("there is no signing identity yet: `pigeon app identity` first")?;
                // Whether the Worker has its key is seen when the release runs.
                id.usable(&s, Some(&id.key), now_ms)
                    .map_err(|p| p.to_string())?;
            }
            _ => return Ok(()),
        }
        free(self.state, &current(self.state).await?).await
    }

    /// [`STATUS`]: the app, its signing identity (what is public of it), the newest run of it,
    /// and the newest releases.
    pub async fn apps_status(&self) -> Result<Reply, Reply> {
        let err = crate::console::internal;
        let app = settings(self.cfg);
        let identity = get_json::<S, Identity>(self.state, IDENTITY)
            .await
            .map_err(err)?
            .map(|(i, _)| {
                json!({
                    "bundle_id": i.bundle_id, "team_id": i.team_id,
                    "certificate_serial": i.certificate.serial,
                    "certificate_expires": i.certificate.expires,
                    "profile": i.profile.name, "profile_expires": i.profile.expires,
                    "capabilities": i.capabilities, "made_ms": i.made_ms,
                })
            });
        let now = current(self.state).await.map_err(err)?;
        let run = match &now.run {
            Some(r) => get_json::<S, KeptRun>(self.state, &run_key(r))
                .await
                .map_err(err)?
                .map(|(k, _)| {
                    json!({
                        "run": r, "status": k.work.stage, "why": k.work.why,
                        "approved_by": k.approved_by, "moved_ms": k.work.moved_ms,
                    })
                }),
            None => None,
        };
        let mut listed = self.state.list(RELEASES).await.map_err(err)?;
        listed.sort_by(|a, b| (b.uploaded_ms, &b.key).cmp(&(a.uploaded_ms, &a.key)));
        let mut releases = Vec::new();
        for l in listed.iter().take(SHOWN) {
            let Some((k, _)) = get_json::<S, KeptRelease>(self.state, &l.key)
                .await
                .map_err(err)?
            else {
                continue;
            };
            let r = &k.work;
            releases.push(json!({
                "release": r.id, "status": r.state, "version": r.version,
                "build_number": r.build_number, "source": r.source, "why": r.why,
                "build_url": r.build.as_ref().and_then(|b| b.url.clone()),
                "processing": r.processing, "approved_by": k.approved_by,
                "started_ms": r.started_ms, "moved_ms": r.moved_ms,
            }));
        }
        releases.sort_by_key(|r| -r["started_ms"].as_i64().unwrap_or(0));
        Ok(Reply::json(
            200,
            json!({
                "ok": true, "space": self.cfg.space,
                "bundle_id": app.as_ref().ok().map(|s| &s.bundle_id),
                "problem": app.as_ref().err(),
                "identity": identity, "identity_run": run, "releases": releases,
            }),
        ))
    }
}
