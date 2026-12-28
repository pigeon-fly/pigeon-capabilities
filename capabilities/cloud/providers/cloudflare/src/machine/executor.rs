//! The executor: the only thing that changes an account once it is stood up. It holds the
//! account's parent key (its only permission is to create API tokens; the Worker secret
//! `MINT_KEY`) and, for each plan the owner approved with a passkey ([`Execute`]):
//!
//! 1. lists the permission groups and the account's tokens with the parent, and checks the
//!    soft ceiling (`cloud.tokens::ceiling`);
//! 2. mints a read-only token, reads the account with it ([`read`](super::read)), and revokes
//!    it;
//! 3. plans again from the proposal's inputs (`spaces.host`) and refuses unless the digest is
//!    the approved one;
//! 4. mints a token for exactly the plan's steps (`cloud.tokens::needs`, 15 minutes), runs the
//!    plan with it ([`run`](super::run), the running Worker's own upload last), and revokes it.
//!
//! Every token minted is recorded (`cloud.tokens::TokenUse`: never its value) before it is
//! used and revoked whatever happens after; [`Sweep`] revokes any left behind. Merged from the
//! first borrower's own executor.

use pigeon_cloud_tokens::{
    Needs, Outcome as RunOutcome, PermissionGroups, READ_TTL_MS, SOFT_CEILING, Status, TokenUse,
    WRITE_TTL_MS, ceiling, listed, mint_body, skewed,
};
use pigeon_kit::{Day, Digest, Env, Problems};
use pigeon_spaces::host::HostSettings;
use pigeon_spaces_host::{Read, Space};
use pigeon_spaces_plan::host::proposal::{Inputs, space_changes};
use pigeon_spaces_plan::host::run::{Authorization, check_approved};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::read::{Got, read};
use super::run::{RunPlan, SPACE_BINDING, texts};
use super::{Effect, Halt, Job, Key, Outcome, Script, stop};
use crate::Account;

/// The key a bootstrap runs on, in words, as the executor's runs never are.
pub const BOOTSTRAP_KEY: &str = "a long-lived key";

/// What every executor job knows: the account and space it serves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Executor {
    pub account: String,
    pub space: String,
    /// The Worker this runs in: read for its workers.dev address, uploaded last.
    #[serde(default)]
    pub worker: Option<String>,
    /// The Worker's forward destination (`FORWARD_TO`), uploaded again with it.
    #[serde(default)]
    pub forward_to: Option<String>,
    /// The time the job runs at (its tokens' names and expiry).
    pub now_ms: i64,
    /// What the runtime carries (`spaces.host::offer`), to plan with.
    pub offer: pigeon_kit::declare::Offer,
    /// The buckets the Worker this runs in binds; none when it binds every bucket a plan
    /// writes. A publish to another is written through the API on the run's token, which then
    /// carries R2 write ([`RunPlan::unbound`]).
    #[serde(default)]
    pub bound: Option<Vec<String>>,
}

impl Executor {
    fn env(&self) -> Env {
        Env::test().with_now(self.now_ms)
    }

    /// The permission groups, once the account has room for another token.
    pub(crate) fn groups(&self, cx: &mut Script<'_>) -> Result<PermissionGroups, Halt> {
        let api = Account::new(&self.account);
        let groups = PermissionGroups::parse(&cx.call(api.permission_groups(), &Key::Parent)?)?;
        let tokens = listed(&serde_json::Value::Array(
            cx.all(api.tokens(), &Key::Parent)?,
        ))?;
        ceiling(&tokens, self.now_ms, SOFT_CEILING)?;
        Ok(groups)
    }

    /// Mints a token for `needs`, recorded in `tokens` before it is used.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn mint(
        &self,
        cx: &mut Script<'_>,
        groups: &PermissionGroups,
        needs: &Needs,
        digest: &Digest,
        ttl_ms: i64,
        purpose: &str,
        proposal: Option<&str>,
        tokens: &mut Vec<TokenUse>,
    ) -> Result<Key, Halt> {
        let body = mint_body(
            needs,
            groups,
            &self.space,
            digest,
            ttl_ms,
            &skewed(&self.env()),
        )?;
        match cx.ask(Effect::Mint { body })? {
            Outcome::Minted {
                id,
                name,
                expires_on,
            } => {
                tokens.push(TokenUse {
                    id: id.clone(),
                    name,
                    purpose: purpose.to_owned(),
                    expires_on,
                    minted_ms: self.now_ms,
                    revoked: false,
                    proposal: proposal.map(str::to_owned),
                });
                Ok(Key::Minted(id))
            }
            Outcome::Failed { message } => Err(stop(format!("minting a token: {message}"))),
            other => Err(stop(format!("minting a token was answered {other:?}"))),
        }
    }

    /// Revokes the last token in `tokens`; a failure is left for the sweep and said in `log`.
    pub(crate) fn revoke_last(
        &self,
        cx: &mut Script<'_>,
        tokens: &mut [TokenUse],
        log: &mut Vec<String>,
    ) -> Result<(), Halt> {
        let Some(t) = tokens.last_mut() else {
            return Ok(());
        };
        let api = Account::new(&self.account);
        match cx.try_call(api.revoke(&t.id), &Key::Parent) {
            Ok(Ok(())) => t.revoked = true,
            Ok(Err(p)) | Err(Halt::Stop(p)) => {
                log.push(format!("token {} not revoked (the sweep will): {p}", t.id))
            }
            Err(ask) => return Err(ask),
        }
        Ok(())
    }

    /// The ids of the zones the space owns, looked up on an account-only token (revoked after);
    /// none, and no token, for a space that owns no zone. A zone not in the account is left
    /// out: the read reports it as missing.
    #[allow(clippy::too_many_arguments)]
    fn zone_ids(
        &self,
        cx: &mut Script<'_>,
        space: &Space,
        groups: &PermissionGroups,
        digest: &Digest,
        proposal: Option<&str>,
        tokens: &mut Vec<TokenUse>,
        log: &mut Vec<String>,
    ) -> Result<Result<Vec<String>, Problems>, Halt> {
        if space.record.zones.is_empty() {
            return Ok(Ok(Vec::new()));
        }
        let needs = Needs::read_for(&self.account, Vec::<String>::new());
        let key = self.mint(
            cx,
            groups,
            &needs,
            digest,
            READ_TTL_MS,
            "read",
            proposal,
            tokens,
        )?;
        let api = Account::new(&self.account);
        let mut ids = Vec::new();
        let mut failed = None;
        for z in &space.record.zones {
            match cx.all(api.zones(&z.name), &key) {
                Ok(found) => ids.extend(crate::zone_named(found, &z.name).map(|z| z.id)),
                Err(Halt::Stop(p)) => {
                    failed = Some(p);
                    break;
                }
                Err(ask) => return Err(ask),
            }
        }
        self.revoke_last(cx, tokens, log)?;
        Ok(match failed {
            Some(p) => Err(p),
            None => Ok(ids),
        })
    }

    /// Reads the account on a read-only token minted for `digest`, and revokes it.
    #[allow(clippy::too_many_arguments)]
    fn read_with(
        &self,
        cx: &mut Script<'_>,
        space: &Space,
        groups: &PermissionGroups,
        digest: &Digest,
        proposal: Option<&str>,
        tokens: &mut Vec<TokenUse>,
        log: &mut Vec<String>,
    ) -> Result<Result<Got, Problems>, Halt> {
        // A token holds a zone's permissions only for the zones it names, by id: a space that
        // owns zones has them looked up first, on an account-only token, so the read's token
        // reads exactly those zones (and no other of the account's).
        let zones = match self.zone_ids(cx, space, groups, digest, proposal, tokens, log)? {
            Ok(ids) => ids,
            Err(p) => return Ok(Err(p)),
        };
        let mut needs = Needs::read_for(&self.account, zones);
        // A space whose repository is in Artifacts reads its namespace, repositories and Queue.
        if pigeon_spaces_plan::artifacts::wanted(&space.record, None).is_some() {
            needs = needs.with_account(pigeon_cloud_tokens::READ_ARTIFACTS);
        }
        let key = self.mint(
            cx,
            groups,
            &needs,
            digest,
            READ_TTL_MS,
            "read",
            proposal,
            tokens,
        )?;
        let got = match read(
            cx,
            &self.account,
            &space.record,
            &space.settings,
            self.worker.as_deref(),
            &key,
        ) {
            Ok(g) => Ok(g),
            Err(Halt::Stop(p)) => Err(p),
            Err(ask) => return Err(ask),
        };
        self.revoke_last(cx, tokens, log)?;
        Ok(got)
    }
}

/// Reads the account for the snapshot a proposal is planned against.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub executor: Executor,
    /// The record and the settings, as the Worker serves them.
    pub record: String,
    pub settings: String,
    /// Zones a proposal will name that the record does not yet: read as the record's own, so
    /// a proposal that adds a zone can be planned against it. At most [`MAX_ALSO_ZONES`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_zones: Vec<String>,
    /// Read the space's Artifacts (namespace `<id>`, repository `<id>`) and its Queue as the
    /// record's own, though the record still keeps its repository elsewhere: so a proposal that
    /// moves it to Artifacts can be planned against the read (plan.md A3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub also_artifacts: bool,
}

/// How many zones beyond the record's one read looks for.
pub const MAX_ALSO_ZONES: usize = 4;

/// What a snapshot ends with: the read (or why not), the tokens it took and what it said.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapped {
    pub read: Option<Read>,
    #[serde(default)]
    pub reason: Option<String>,
    pub tokens: Vec<TokenUse>,
    pub log: Vec<String>,
}

impl Snapshot {
    fn snap(
        &self,
        cx: &mut Script<'_>,
        tokens: &mut Vec<TokenUse>,
        log: &mut Vec<String>,
    ) -> Result<Result<Got, Problems>, Halt> {
        let e = &self.executor;
        let mut space = Space::load(&self.record, &self.settings, &e.offer, &|_| None)?;
        for name in self.also_zones.iter().take(MAX_ALSO_ZONES) {
            let name = name.trim().trim_end_matches('.').to_ascii_lowercase();
            if !name.is_empty() && !space.record.zones.iter().any(|z| z.name == name) {
                space.record.zones.push(pigeon_spaces::record::Zone {
                    name,
                    primary: false,
                    face: Default::default(),
                });
            }
        }
        if self.also_artifacts
            && !matches!(
                space.record.repo,
                Some(pigeon_spaces::Repo::Artifacts { .. })
            )
        {
            let id = space.record.id.clone();
            space.record.repo = Some(pigeon_spaces::Repo::Artifacts {
                namespace: id.clone(),
                repo: id,
            });
        }
        let groups = e.groups(cx)?;
        let digest = Digest::of(&format!("{}.snapshot", e.space), &json!({"at": e.now_ms}));
        e.read_with(cx, &space, &groups, &digest, None, tokens, log)
    }
}

impl Job for Snapshot {
    type Done = Snapped;
    const NAME: &'static str = "cloud.cloudflare.snapshot";

    fn run(&self, cx: &mut Script<'_>) -> Result<Snapped, Halt> {
        let mut tokens = Vec::new();
        let mut log = Vec::new();
        let r = match self.snap(cx, &mut tokens, &mut log) {
            Ok(r) => r,
            Err(Halt::Stop(p)) => Err(p),
            Err(ask) => return Err(ask),
        };
        Ok(match r {
            Ok(g) => Snapped {
                read: Some(g.read),
                reason: None,
                tokens,
                log,
            },
            Err(p) => Snapped {
                read: None,
                reason: Some(p.to_string()),
                tokens,
                log,
            },
        })
    }
}

/// Applies an approved proposal's inputs, if planning them now gives the approved digest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Execute {
    pub executor: Executor,
    /// The proposal's id.
    pub id: String,
    pub inputs: Inputs,
    /// The approved plan's digest.
    pub approved: String,
    /// Who approved it.
    pub person: String,
    pub today: Day,
}

enum Stop {
    Refused(Problems),
    Failed(Problems),
}

impl Job for Execute {
    type Done = RunOutcome;
    const NAME: &'static str = "cloud.cloudflare.execute";

    fn run(&self, cx: &mut Script<'_>) -> Result<RunOutcome, Halt> {
        let mut out = RunOutcome::started(self.executor.now_ms);
        match self.go(cx, &mut out)? {
            Ok(()) => out.status = Status::Applied,
            Err(Stop::Refused(p)) => {
                out.status = Status::Refused;
                out.reason = Some(p.to_string());
            }
            Err(Stop::Failed(p)) => {
                out.status = Status::Failed;
                out.reason = Some(p.to_string());
            }
        }
        Ok(out)
    }
}

/// A halt as the executor's stop: an ask goes up; a stop fails the run.
fn failed<T>(r: Result<T, Halt>) -> Result<Result<T, Stop>, Halt> {
    match r {
        Ok(t) => Ok(Ok(t)),
        Err(Halt::Stop(p)) => Ok(Err(Stop::Failed(p))),
        Err(ask) => Err(ask),
    }
}

macro_rules! go {
    ($e:expr) => {
        match $e {
            Ok(t) => t,
            Err(s) => return Ok(Err(s)),
        }
    };
}

impl Execute {
    /// The space the inputs make, its account checked against the executor's.
    pub fn load(&self) -> Result<Space, Problems> {
        self.inputs.check()?;
        let f = self.executor.forward_to.clone();
        let space = Space::load(
            &self.inputs.record,
            &self.inputs.host,
            &self.executor.offer,
            &|v| (v == super::run::FORWARD_TO).then(|| f.clone()).flatten(),
        )?;
        let account = space.account_id(None)?;
        if account != self.executor.account || space.record.id != self.executor.space {
            return Err(Problems::one(pigeon_kit::Problem::error(
                super::codes::JOB,
                "the proposal is for another space or account than this executor's",
            )));
        }
        Ok(space)
    }

    fn go(&self, cx: &mut Script<'_>, out: &mut RunOutcome) -> Result<Result<(), Stop>, Halt> {
        let e = &self.executor;
        let space = go!(self.load().map_err(Stop::Refused));
        let digest = go!(Digest::parse(&self.approved).map_err(|_| {
            Stop::Refused(Problems::one(pigeon_kit::Problem::error(
                super::codes::JOB,
                format!("`{}` is not a plan digest", self.approved),
            )))
        }));
        let groups = go!(failed(e.groups(cx))?);
        let got = go!(e
            .read_with(
                cx,
                &space,
                &groups,
                &digest,
                Some(&self.id),
                &mut out.tokens,
                &mut out.log,
            )?
            .map_err(Stop::Failed));
        let fresh = go!(space
            .plan(
                &got.read,
                self.inputs.site.as_ref(),
                self.inputs.bundle.as_ref().and_then(|b| b.digest.clone()),
                self.today,
                vec![],
            )
            .map_err(Stop::Refused));
        out.digest = Some(fresh.digest.clone());
        out.lines = fresh.lines.clone();
        go!(check_approved(&self.approved, &fresh).map_err(Stop::Refused));

        let steps = space_changes(&fresh);
        let mut needs =
            go!(
                pigeon_cloud_tokens::needs(&steps, &e.account, &got.read.account.zones)
                    .map_err(Stop::Refused)
            );
        // The space's Artifacts parts are host steps: what each needs, at account scope.
        for s in fresh.changes() {
            if let pigeon_spaces_plan::host::HostStep::Artifacts(a) = s {
                needs = needs.with_account(pigeon_cloud_tokens::artifacts_groups(a));
            }
        }
        // A publish to a bucket this Worker does not bind (a site's new bucket, bound by the
        // Worker uploaded last) goes through the API: the token carries R2 write.
        let unbound = unbound(&fresh, e.bound.as_deref());
        if !unbound.is_empty() {
            needs = needs.with_account(&[pigeon_cloud_tokens::needs::group::R2_WRITE]);
        }
        // A plan that only publishes through the bindings: no token at all.
        let key = if needs.is_empty() {
            Key::None
        } else {
            go!(failed(e.mint(
                cx,
                &groups,
                &needs,
                &digest,
                WRITE_TTL_MS,
                "write",
                Some(&self.id),
                &mut out.tokens,
            ))?)
        };
        let space_text = space_binding(&self.inputs.record, &self.inputs.host);
        let job = RunPlan {
            plan: fresh.clone(),
            auth: Authorization::Approved {
                proposal: self.id.clone(),
                digest: self.approved.clone(),
                person: self.person.clone(),
            },
            bootstrap: BOOTSTRAP_KEY.into(),
            account: e.account.clone(),
            settings: space.settings.clone(),
            carries: space.carries(),
            read: got.read,
            ids: got.ids,
            site: self.inputs.site.clone(),
            bundle: self.inputs.bundle.clone(),
            texts: texts(e.forward_to.as_deref(), Some(&space_text)),
            leases: go!(space.leases(self.today).map_err(Stop::Refused)),
            upload_last: e.worker.clone(),
            unbound,
            key,
        };
        let mut sub = Vec::new();
        std::mem::swap(&mut sub, &mut cx.lines);
        let applied = failed(job.run(cx))?;
        std::mem::swap(&mut sub, &mut cx.lines);
        out.log.extend(sub);
        if !needs.is_empty() {
            e.revoke_last(cx, &mut out.tokens, &mut out.log)?;
        }
        go!(applied);
        Ok(Ok(()))
    }
}

/// The buckets `plan` publishes to that `bound` does not name; none when every bucket is bound.
pub fn unbound(plan: &pigeon_spaces_plan::host::HostPlan, bound: Option<&[String]>) -> Vec<String> {
    let Some(bound) = bound else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for s in plan.changes() {
        if let pigeon_spaces_plan::host::HostStep::Publish(p) = s
            && !bound.contains(&p.bucket)
            && !out.contains(&p.bucket)
        {
            out.push(p.bucket.clone());
        }
    }
    out
}

/// The space's record and settings as the Worker is uploaded with them
/// ([`SPACE_BINDING`]): `{"record": …, "settings": …}`, each the file's TOML written again
/// without its comments ([`compact`]). A text binding holds at most 5 KiB: a longer text is
/// uploaded in several ([`super::run::space_parts`]).
pub fn space_binding(record: &str, settings: &str) -> String {
    json!({"record": compact(record), "settings": compact(settings)}).to_string()
}

/// `text`, a TOML document, written again from what it holds: no comments, no blank lines,
/// the same values. A text that does not read is kept as it is (reading the space refuses it).
pub fn compact(text: &str) -> String {
    match text.parse::<toml::Table>() {
        Ok(t) => toml::to_string(&t).unwrap_or_else(|_| text.to_owned()),
        Err(_) => text.to_owned(),
    }
}

/// The record and the settings a space binding holds.
pub fn read_space_binding(text: &str) -> Result<(String, String), Problems> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| {
        Problems::one(pigeon_kit::Problem::error(
            super::codes::JOB,
            format!("{SPACE_BINDING} does not read: {e}"),
        ))
    })?;
    match (v["record"].as_str(), v["settings"].as_str()) {
        (Some(r), Some(s)) => Ok((r.to_owned(), s.to_owned())),
        _ => Err(Problems::one(pigeon_kit::Problem::error(
            super::codes::JOB,
            format!("{SPACE_BINDING} holds no record and settings"),
        ))),
    }
}

/// Revokes the space's minted tokens that expired or are older than the longest a token
/// lives (`cloud.tokens::sweep`); ends with their ids.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sweep {
    pub executor: Executor,
}

impl Job for Sweep {
    type Done = Vec<String>;
    const NAME: &'static str = "cloud.cloudflare.sweep";

    fn run(&self, cx: &mut Script<'_>) -> Result<Vec<String>, Halt> {
        let e = &self.executor;
        let api = Account::new(&e.account);
        let tokens = listed(&serde_json::Value::Array(
            cx.all(api.tokens(), &Key::Parent)?,
        ))?;
        let ours: Vec<_> = tokens
            .into_iter()
            .filter(|t| pigeon_cloud_tokens::parse(&t.name).is_some_and(|m| m.space == e.space))
            .collect();
        let mut revoked = Vec::new();
        for id in pigeon_cloud_tokens::sweep(&ours, e.now_ms) {
            cx.call(api.revoke(&id), &Key::Parent)
                .map_err(|h| match h {
                    Halt::Stop(p) => stop(format!("revoking {id}: {p}")),
                    ask => ask,
                })?;
            revoked.push(id);
        }
        Ok(revoked)
    }
}

/// The Worker secrets and bindings the runtime itself uses: never set by [`PutSecret`]. Its
/// parent key and enrolment code, the lending and trust keys, the forward destination and
/// the space's text, the buckets' and Durable Objects' bindings; and every `PIGEON_` name.
pub const RUNTIME_NAMES: &[&str] = &[
    "MINT_KEY",
    "ENROL",
    pigeon_spaces_names::lend::SECRET,
    pigeon_spaces::trust::SECRET,
    super::run::FORWARD_TO,
    super::run::SPACE_BINDING,
    crate::apply::EXECUTOR_BINDING,
    "IMPORTER",
    "SITE",
    "GATED",
    "DATA",
    "AUDIT",
    "MAIL",
    "CONTENT",
];

/// The Worker secrets the runtime makes for itself and keeps through [`PutSecret`]: a value no
/// person enters, names in a selection or clears. `APPLE_DIST_KEY` is the space's own app's
/// distribution key (`apps.publish`).
pub const MADE_SECRETS: &[&str] = &["APPLE_DIST_KEY"];

/// Whether `name` may be set as a Worker secret for a capability: a `${NAME}` a selection can
/// name (uppercase letters, digits and `_`, a letter first, at most 64), and none of the
/// runtime's own ([`RUNTIME_NAMES`], [`MADE_SECRETS`], `PIGEON_…`).
pub fn check_secret_name(name: &str) -> Result<(), Problems> {
    if MADE_SECRETS.contains(&name) {
        return Err(Problems::one(
            pigeon_kit::Problem::error(
                super::codes::JOB,
                format!("{name} is made by the runtime: it is never entered or cleared"),
            )
            .with("name", name),
        ));
    }
    settable(name)
}

/// What [`PutSecret`] sets: [`check_secret_name`]'s, and what the runtime made.
fn settable(name: &str) -> Result<(), Problems> {
    let refuse = |why: String| {
        Err(Problems::one(
            pigeon_kit::Problem::error(super::codes::JOB, why).with("name", name),
        ))
    };
    let reads = name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_uppercase())
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    if !reads {
        return refuse(format!("`{name}` is not a secret's name (A-Z, 0-9 and _)"));
    }
    if RUNTIME_NAMES.contains(&name) || name.starts_with("PIGEON_") {
        return refuse(format!("{name} is the runtime's own: it is never set here"));
    }
    Ok(())
}

/// Sets one Worker secret a capability's selection names (`${NAME}`), with a value the owner
/// entered and approved with a passkey: on a token minted for exactly that (Workers Scripts
/// Write, 15 minutes), revoked after; or one the runtime made itself ([`MADE_SECRETS`]). The
/// value is the runtime's, held for this run as its SHA-256 ([`Effect::PutSecret`]): it is never in the job, its lines or its outcome.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PutSecret {
    pub executor: Executor,
    /// The secret's name: the `${NAME}` a selection names.
    pub name: String,
    /// The SHA-256 (hex) of the value the runtime holds for this run.
    pub sha256: String,
}

impl PutSecret {
    fn go(&self, cx: &mut Script<'_>, out: &mut RunOutcome) -> Result<Result<(), Stop>, Halt> {
        let e = &self.executor;
        go!(settable(&self.name).map_err(Stop::Refused));
        let Some(worker) = e.worker.clone() else {
            return Ok(Err(Stop::Refused(Problems::one(
                pigeon_kit::Problem::error(
                    super::codes::JOB,
                    "the space has no Worker of its own to hold a secret",
                ),
            ))));
        };
        let line = format!("set Worker {worker}'s secret {}", self.name);
        out.lines = vec![line.clone()];
        let groups = go!(failed(e.groups(cx))?);
        // The token's name says which secret, never anything of its value.
        let digest = Digest::of(
            &format!("{}.secret", e.space),
            &json!({"name": self.name, "at": e.now_ms}),
        );
        let mut needs = Needs::new(e.account.clone());
        needs
            .account_groups
            .insert(pigeon_cloud_tokens::group::WORKERS_SCRIPTS_WRITE.to_owned());
        let key = go!(failed(e.mint(
            cx,
            &groups,
            &needs,
            &digest,
            WRITE_TTL_MS,
            "secret",
            None,
            &mut out.tokens,
        ))?);
        let put = failed(cx.done(Effect::PutSecret {
            worker,
            name: self.name.clone(),
            sha256: self.sha256.clone(),
            key,
        }))?;
        e.revoke_last(cx, &mut out.tokens, &mut out.log)?;
        go!(put);
        out.log.push(line);
        Ok(Ok(()))
    }
}

impl Job for PutSecret {
    type Done = RunOutcome;
    const NAME: &'static str = "cloud.cloudflare.put_secret";

    fn run(&self, cx: &mut Script<'_>) -> Result<RunOutcome, Halt> {
        let mut out = RunOutcome::started(self.executor.now_ms);
        match self.go(cx, &mut out)? {
            Ok(()) => out.status = Status::Applied,
            Err(Stop::Refused(p)) => {
                out.status = Status::Refused;
                out.reason = Some(p.to_string());
            }
            Err(Stop::Failed(p)) => {
                out.status = Status::Failed;
                out.reason = Some(p.to_string());
            }
        }
        Ok(out)
    }
}

/// Clears one Worker secret a capability's selection names (`${NAME}`): deletes it on a token
/// minted for exactly that (Workers Scripts Write, 15 minutes), revoked after. Clearing only
/// narrows: the console takes a session for it, as for a stop. A secret already gone is
/// cleared.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeleteSecret {
    pub executor: Executor,
    /// The secret's name: the `${NAME}` a selection names.
    pub name: String,
}

impl DeleteSecret {
    fn go(&self, cx: &mut Script<'_>, out: &mut RunOutcome) -> Result<Result<(), Stop>, Halt> {
        let e = &self.executor;
        go!(check_secret_name(&self.name).map_err(Stop::Refused));
        let Some(worker) = e.worker.clone() else {
            return Ok(Err(Stop::Refused(Problems::one(
                pigeon_kit::Problem::error(
                    super::codes::JOB,
                    "the space has no Worker of its own to hold a secret",
                ),
            ))));
        };
        let line = format!("clear Worker {worker}'s secret {}", self.name);
        out.lines = vec![line.clone()];
        let groups = go!(failed(e.groups(cx))?);
        let digest = Digest::of(
            &format!("{}.secret.clear", e.space),
            &json!({"name": self.name, "at": e.now_ms}),
        );
        let mut needs = Needs::new(e.account.clone());
        needs
            .account_groups
            .insert(pigeon_cloud_tokens::group::WORKERS_SCRIPTS_WRITE.to_owned());
        let key = go!(failed(e.mint(
            cx,
            &groups,
            &needs,
            &digest,
            WRITE_TTL_MS,
            "secret",
            None,
            &mut out.tokens,
        ))?);
        let api = Account::new(&e.account);
        let deleted = match cx.try_call(api.delete_secret(&worker, &self.name), &key) {
            Ok(r) => r,
            Err(Halt::Stop(p)) => Err(p),
            Err(ask) => return Err(ask),
        };
        e.revoke_last(cx, &mut out.tokens, &mut out.log)?;
        go!(deleted.map_err(Stop::Failed));
        out.log.push(line);
        Ok(Ok(()))
    }
}

impl Job for DeleteSecret {
    type Done = RunOutcome;
    const NAME: &'static str = "cloud.cloudflare.delete_secret";

    fn run(&self, cx: &mut Script<'_>) -> Result<RunOutcome, Halt> {
        let mut out = RunOutcome::started(self.executor.now_ms);
        match self.go(cx, &mut out)? {
            Ok(()) => out.status = Status::Applied,
            Err(Stop::Refused(p)) => {
                out.status = Status::Refused;
                out.reason = Some(p.to_string());
            }
            Err(Stop::Failed(p)) => {
                out.status = Status::Failed;
                out.reason = Some(p.to_string());
            }
        }
        Ok(out)
    }
}

/// The settings' text is what a proposal carries as its `host`.
pub fn settings_of(text: &str) -> Result<HostSettings, Problems> {
    HostSettings::parse(pigeon_spaces::host::PATH, text)
}
