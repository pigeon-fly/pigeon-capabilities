//! Proposals: staged artifacts, the proposal planned again on arrival against the executor's
//! snapshot, and the owner's approval with a passkey bound to the plan's digest.

use crate::keys;
use pigeon_cloud_cloudflare::machine::run::check_digest;
use pigeon_cloud_cloudflare::machine::run::check_split;
use pigeon_identity_passkeys::{
    Assertion, Challenge, issue, purpose, request_options, write_digest,
};
use pigeon_kit::Env;
use pigeon_kit::declare::Offer;
pub use pigeon_runtime_transport::console::PLAN_PATH;
use pigeon_runtime_transport::console::space_texts;
use pigeon_runtime_transport::console::{FEATURES, PlanAsked, PlanView, Snapshot, Submission};
use pigeon_runtime_transport::{Http, Staged as _};
use pigeon_spaces_host::offer_as;
use pigeon_spaces_plan::host::HostPlan;
use pigeon_spaces_plan::host::proposal::Inputs;
use pigeon_spaces_plan::host::run::{
    BundleRef, RELEASE_FILE, Release, bundle_digest, check_staged,
};
use pigeon_web::publish::{is_sha256, sha256_hex};
use serde::Deserialize;
use serde_json::{Value, json};

use super::auth::SessionRecord;
use super::{Console, MAX_PENDING, PROPOSAL_TTL_MS, Reply, Req, STAGE_MAX, at, internal, parse};
use crate::store::{Store, get_json, put_json, update};

use pigeon_cloud_cloudflare::machine::executor::MAX_ALSO_ZONES;
pub use pigeon_cloud_tokens::proposal::{Approval, Proposal, Status};

/// A zone a proposal asked the executor to look for, and when.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct Asked {
    pub name: String,
    pub at_ms: i64,
}

/// Whether `z` reads as a zone's name: two or more labels of letters, digits and hyphens.
fn zone_name_reads(z: &str) -> bool {
    z.len() <= 253
        && z.split('.').count() >= 2
        && z.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// The staged objects, by SHA-256, in the site bucket.
pub struct Staged<'a, S>(pub &'a S);

impl<S: Store> pigeon_runtime_transport::Staged for Staged<'_, S> {
    async fn bytes(&self, sha256: &str) -> Result<Vec<u8>, String> {
        if !is_sha256(sha256) {
            return Err(format!("`{sha256}` is not a SHA-256"));
        }
        self.0
            .get(&at::stage(sha256))
            .await?
            .map(|g| g.bytes)
            .ok_or_else(|| format!("nothing is staged as {sha256}"))
    }
}

#[derive(Deserialize)]
struct Hashes {
    hashes: Vec<String>,
}

#[derive(Deserialize)]
struct IdBody {
    id: String,
}

#[derive(Deserialize)]
struct FinishBody {
    id: String,
    assertion: Assertion,
}

/// Through what a person decides on a proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Caller<'a> {
    /// The console's page.
    Page,
    /// Approve all, on the page: its batch.
    Batch(&'a str),
    /// The person's app: its client (docs/apps.md).
    App(&'a str),
}

impl Caller<'_> {
    /// The purpose its challenge is for: a proposal's own, and for an app that client's alone,
    /// so an assertion made for one caller is worth nothing from another.
    fn purpose(self, purpose: String) -> String {
        match self {
            Caller::App(client) => format!("{purpose}:app:{client}"),
            Caller::Page | Caller::Batch(_) => purpose,
        }
    }

    /// What the record of the decision adds.
    fn said(self) -> String {
        match self {
            Caller::Page => String::new(),
            Caller::Batch(b) => format!(" (Approve all, batch {b})"),
            Caller::App(client) => format!(" (from the app, client {client})"),
        }
    }
}

/// What a passkey is asked to sign ([`Console::ask_approval`]).
pub(super) struct AskedApproval {
    pub challenge: Challenge,
    /// The person's passkeys, by credential id.
    pub passkeys: Vec<String>,
    /// The proposal's digest.
    pub digest: String,
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// Every proposal, newest first.
    pub async fn proposals(&self) -> Result<Vec<Proposal>, String> {
        let keys: Vec<String> = self
            .state
            .list(at::PROPOSALS)
            .await?
            .into_iter()
            .map(|l| l.key)
            .collect();
        let mut out: Vec<Proposal> = super::index::values::<S, Proposal>(self.state, &keys)
            .await?
            .into_iter()
            .map(|(_, p)| p)
            .collect();
        out.sort_by_key(|p| -p.created_ms);
        Ok(out)
    }

    /// What the command line reads to see a proposal through: the Worker that answers (its
    /// runtime version, what it takes beyond 0.4.0's (`features`: a proposal's `read_at_ms`,
    /// the dry plan) and route table, so a rollout shows when it is live), when the
    /// account was last read, and the newest proposals with where each is and how its run
    /// ended, and each secret slot a selection names, set or not (and the secrets the command
    /// line proposed, while they wait). Nothing in it is secret: no inputs, no approval's
    /// binding, no token, no secret's value or hash.
    pub(super) async fn status_reply(&self, now_ms: i64) -> Result<Reply, Reply> {
        let read_at_ms = get_json::<S, Snapshot>(self.state, keys::SNAPSHOT)
            .await
            .map_err(internal)?
            .map(|(s, _)| s.read_at_ms);
        let proposals = self.proposals().await.map_err(internal)?;
        let shown = &proposals[..proposals.len().min(super::STATUS_PROPOSALS)];
        let labels = self
            .proposer_labels(shown.iter().map(|p| p.by.as_str()))
            .await;
        let proposals: Vec<_> = shown
            .iter()
            .map(|p| {
                let held = super::page::held_view(p, now_ms);
                json!({
                    "id": p.id,
                    "created_ms": p.created_ms,
                    "expires_ms": p.expires_ms,
                    "status": p.status,
                    "word": if held.is_some() { "held" } else { p.status.word() },
                    "held": held.as_ref().map(|h| json!({
                        "by": h.by,
                        "grant": h.grant,
                        "reason": h.reason,
                        "until_ms": h.until_ms,
                        "words": pigeon_web_console::host::grants::held_words(h),
                    })),
                    "by": p.by,
                    // A proposer key's label, beside its id (plan.md I3): an agent's
                    // proposals told apart from the owner's.
                    "by_label": labels.get(&p.by),
                    "digest": p.digest,
                    "lines": p.lines,
                    "kinds": p.kinds,
                    "write": p.write_tool(),
                    "notes": p.notes,
                    "approved_ms": p.approval.as_ref().map(|a| a.at_ms),
                    "outcome": p.outcome.as_ref().map(|o| json!({
                        "status": o.status,
                        "reason": o.reason,
                        "at_ms": o.at_ms,
                        "log": o.log,
                    })),
                })
            })
            .collect();
        let secrets = self.secrets_status(now_ms).await.map_err(internal)?;
        let runs = self.runs_status().await.map_err(internal)?;
        let grants: Vec<_> = self
            .grants()
            .await
            .map_err(internal)?
            .iter()
            .map(|k| super::grants::summary(k, now_ms))
            .collect();
        // Approved trees (0.21.1): each one's state, parts written and last error.
        let trees: Vec<_> = super::writes::tree_write::all(self.state)
            .await
            .map_err(internal)?
            .iter()
            .map(super::writes::tree_write::summary)
            .collect();
        let mut status = json!({
            "space": self.cfg.space,
            "worker": env!("CARGO_PKG_VERSION"),
            "features": FEATURES,
            "routes": self.cfg.routes,
            "read_at_ms": read_at_ms,
            "read_failed": self.last_read_failed().await,
            "proposals": proposals,
            "secrets": secrets,
            "runs": runs,
            "grants": grants,
            "trees": trees,
        });
        // The space's `Importer`, as it last noted itself (0.21.2).
        if let Some((h, _)) = crate::store::get_json::<S, super::imports::Health>(
            self.state,
            super::imports::HEALTH_KEY,
        )
        .await
        .map_err(internal)?
        {
            status["importer"] = json!(h);
        }
        // A space's git host in Artifacts (plan.md A4): main as last seen, and its moves no
        // landing explains.
        if super::git::artifacts_repo(&self.cfg.record).is_some() {
            status["git"] = json!({
                "main": self.main_seen().await.map_err(internal)?,
                "notices": self.notices().await.map_err(internal)?,
            });
        }
        // A space that lends (plan.md L4): each lease's last message, and under `[registry]`
        // when the delegations were fetched and how many are in force.
        let leases = self.leases_status().await.map_err(internal)?;
        if !leases.is_empty() {
            status["leases"] = json!(leases);
        }
        if let Some(r) = &self.cfg.settings.registry {
            let kept = crate::delegations::read(self.state)
                .await
                .map_err(internal)?;
            status["delegations"] = crate::delegations::status(&kept, &r.key, &self.cfg.space);
        }
        Ok(Reply::json(200, status))
    }

    /// Each name the record lends: its host, to whom, for what, and when it last received a
    /// message (handed over, or kept for the own lease).
    async fn leases_status(&self) -> Result<Vec<serde_json::Value>, String> {
        let record = &self.cfg.record;
        let mut out = Vec::new();
        for l in &record.lend {
            let Some(host) = record.lent_host(l) else {
                continue;
            };
            let last = get_json::<S, crate::delegations::LeaseMail>(
                self.state,
                &crate::delegations::lease_mail_key(&host),
            )
            .await?
            .map(|(m, _)| m.last_ms);
            out.push(json!({
                "host": host,
                "to": l.to,
                "for": l.uses,
                "last_mail_ms": last,
            }));
        }
        Ok(out)
    }

    /// The command line asks the executor to read the account again, looking for zones a
    /// proposal will name that the record does not yet (its first zone, say): the read looks
    /// for each as the record's own (`also_zones`), so the proposal can be planned against it.
    /// Kept a day; at most [`MAX_ALSO_ZONES`], newest first. Answers 202; the read follows.
    pub(super) async fn ask_zones(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Reply> {
        #[derive(Deserialize)]
        struct Ask {
            #[serde(default)]
            zones: Vec<String>,
            /// Read the space's Artifacts as the record's own (plan.md A3).
            #[serde(default)]
            artifacts: bool,
        }
        let ask: Ask = parse(req.body)?;
        if ask.artifacts {
            put_json(self.state, keys::ARTIFACTS_ASKED, &env.now_ms)
                .await
                .map_err(internal)?;
            if ask.zones.is_empty() {
                self.read_now.set(true);
                return Ok(Reply::json(
                    202,
                    json!({"ok": true, "reading": [], "artifacts": true}),
                ));
            }
        }
        let mut names = Vec::new();
        for z in ask.zones {
            let z = z.trim().trim_end_matches('.').to_ascii_lowercase();
            if !zone_name_reads(&z) {
                return Err(Reply::error(422, format!("`{z}` is not a zone's name")));
            }
            if !names.contains(&z) {
                names.push(z);
            }
        }
        if names.is_empty() || names.len() > MAX_ALSO_ZONES {
            return Err(Reply::error(
                422,
                format!("ask for 1 to {MAX_ALSO_ZONES} zones"),
            ));
        }
        let mut asked = self.zones_asked(env.now_ms).await.map_err(internal)?;
        asked.retain(|a| !names.contains(&a.name));
        let mut fresh: Vec<Asked> = names
            .iter()
            .map(|n| Asked {
                name: n.clone(),
                at_ms: env.now_ms,
            })
            .collect();
        fresh.extend(asked);
        fresh.truncate(MAX_ALSO_ZONES);
        put_json(self.state, keys::ZONES_ASKED, &fresh)
            .await
            .map_err(internal)?;
        self.read_now.set(true);
        Ok(Reply::json(
            202,
            json!({"ok": true, "reading": names, "artifacts": ask.artifacts}),
        ))
    }

    /// Whether a proposal asked within the last day to read the space's Artifacts.
    pub(crate) async fn artifacts_asked(&self, now_ms: i64) -> Result<bool, String> {
        Ok(get_json::<S, i64>(self.state, keys::ARTIFACTS_ASKED)
            .await?
            .is_some_and(|(at, _)| now_ms - at < PROPOSAL_TTL_MS))
    }

    /// The zones asked for within the last day.
    pub(crate) async fn zones_asked(&self, now_ms: i64) -> Result<Vec<Asked>, String> {
        let asked = get_json::<S, Vec<Asked>>(self.state, keys::ZONES_ASKED)
            .await?
            .map(|(a, _)| a)
            .unwrap_or_default();
        Ok(asked
            .into_iter()
            .filter(|a| now_ms - a.at_ms < PROPOSAL_TTL_MS)
            .collect())
    }

    pub(super) async fn snapshot_reply(&self) -> Result<Reply, Reply> {
        match get_json::<S, Snapshot>(self.state, keys::SNAPSHOT)
            .await
            .map_err(internal)?
        {
            Some((s, _)) => Ok(Reply::json(200, serde_json::to_value(s).map_err(internal)?)),
            None => Err(Reply::error(
                409,
                "the executor has not read the account yet: it reads it once MINT_KEY is there \
                 and the owner has opened the console, then every hour; a read that fails is \
                 in the Worker's log (\"the account was not read\")",
            )),
        }
    }

    pub(super) async fn stage_missing(&self, req: &Req<'_>) -> Result<Reply, Reply> {
        let h: Hashes = parse(req.body)?;
        let mut missing = Vec::new();
        for x in h.hashes.iter().take(1000) {
            if !is_sha256(x) {
                return Err(Reply::error(400, format!("`{x}` is not a SHA-256")));
            }
            if !self.state.has(&at::stage(x)).await.map_err(internal)? {
                missing.push(x.clone());
            }
        }
        Ok(Reply::json(200, json!({ "missing": missing })))
    }

    /// Stages an artifact at its SHA-256, checked.
    pub(super) async fn stage(&self, sha256: &str, req: &Req<'_>) -> Result<Reply, Reply> {
        if !is_sha256(sha256) {
            return Err(Reply::error(404, "not a SHA-256"));
        }
        if req.body.len() > STAGE_MAX {
            return Err(Reply::error(413, "too large"));
        }
        if sha256_hex(req.body) != sha256 {
            return Err(Reply::error(422, "the body's SHA-256 is not the path's"));
        }
        let key = at::stage(sha256);
        if !self.state.has(&key).await.map_err(internal)? {
            self.state
                .put(
                    &key,
                    req.body.to_vec(),
                    "application/octet-stream",
                    Some("no-store"),
                )
                .await
                .map_err(internal)?;
        }
        Ok(Reply::json(200, json!({"ok": true, "staged": sha256})))
    }

    /// What a proposal of `inputs` plans here: the inputs checked (this space, its site
    /// staged), the offer they plan with (this build's, or the release their bundle carries),
    /// planned against the executor's snapshot. The plan, the offer and the snapshot's
    /// `read_at_ms`.
    pub(super) async fn plan_for(
        &self,
        inputs: &Inputs,
        env: &Env,
    ) -> Result<(HostPlan, Offer, i64), Reply> {
        self.cfg.load(inputs).map_err(|e| Reply::error(422, e))?;
        if let Some(m) = &inputs.site {
            for (k, e) in &m.objects {
                if !self
                    .state
                    .has(&at::stage(&e.sha256))
                    .await
                    .map_err(internal)?
                {
                    return Err(Reply::error(422, format!("{k} is not staged")));
                }
            }
        }
        let offer = self
            .offer_for(inputs)
            .await
            .map_err(|e| Reply::error(422, format!("the Worker bundle: {e}")))?;
        let space = self
            .cfg
            .load_with(inputs, &offer)
            .map_err(|e| Reply::error(422, e))?;
        let (snapshot, _) = get_json::<S, Snapshot>(self.state, keys::SNAPSHOT)
            .await
            .map_err(internal)?
            .ok_or_else(|| Reply::error(409, "the executor has not read the account yet"))?;
        let plan = space
            .plan(
                &snapshot.read,
                inputs.site.as_ref(),
                inputs.bundle.as_ref().and_then(|b| b.digest.clone()),
                env.day_utc(),
                vec![],
            )
            .map_err(|e| Reply::error(422, e.to_string()))?;
        Ok((plan, offer, snapshot.read_at_ms))
    }

    /// The dry plan (`console::PLAN_PATH`): what a proposal of these inputs would plan here,
    /// with its digest, for the command line to show and propose as planned here. The same
    /// checks as a proposal's, for the same keys; nothing is kept.
    pub(super) async fn dry_plan(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Reply> {
        let asked: PlanAsked = parse(req.body)?;
        let (plan, offer, read_at_ms) = self.plan_for(&asked.inputs, env).await?;
        let view = PlanView::of(env!("CARGO_PKG_VERSION"), Some(read_at_ms), &plan, &offer);
        let mut body = serde_json::to_value(view).map_err(internal)?;
        body["ok"] = json!(true);
        Ok(Reply::json(200, body))
    }

    /// A proposal: checked, planned here against the snapshot, refused unless that is the
    /// digest the command line planned; kept for a day.
    pub(super) async fn propose(&self, by: &str, req: &Req<'_>, env: &Env) -> Result<Reply, Reply> {
        let sub: Submission = parse(req.body)?;
        let (plan, offer, read_at_ms) = self.plan_for(&sub.inputs, env).await?;
        if plan.digest != sub.digest {
            return Err(refused_digest(&sub, &plan, &offer, read_at_ms));
        }
        if plan.stopped || plan.changes().count() == 0 {
            return Err(Reply::error(422, "the plan is stopped or changes nothing"));
        }
        let open = self
            .proposals()
            .await
            .map_err(internal)?
            .iter()
            .filter(|p| p.open(env.now_ms))
            .count();
        if open >= MAX_PENDING {
            return Err(Reply::error(
                429,
                format!("{MAX_PENDING} proposals already wait"),
            ));
        }
        let id = hex::encode(env.bytes::<12>("pigeon.console.proposal"));
        let p = Proposal {
            id: id.clone(),
            created_ms: env.now_ms,
            expires_ms: env.now_ms + PROPOSAL_TTL_MS,
            status: Status::Pending,
            by: by.to_owned(),
            inputs: sub.inputs,
            digest: plan.digest.clone(),
            lines: plan.lines.clone(),
            kinds: plan.steps.iter().map(|s| s.kind().to_owned()).collect(),
            approval_bundle: plan.approval.bundle.clone(),
            notes: plan.notes.clone(),
            approval: None,
            outcome: None,
            write: None,
            git_token: None,
        };
        put_json(self.state, &at::proposal(&id), &p)
            .await
            .map_err(internal)?;
        self.notify(&p);
        Ok(Reply::json(
            200,
            json!({"ok": true, "id": id, "digest": p.digest, "lines": p.lines, "expires_ms": p.expires_ms}),
        ))
    }

    /// Whether a proposal's bundle is staged whole and makes the digest it names, with the
    /// texts it is uploaded with.
    /// What a proposal plans and runs with (plan.md D1): this build's offer or, when its bundle
    /// carries a release file, the inline versions that release names. The bundle is checked
    /// first: staged as named, the digest it names, and the digest the host's settings pin.
    pub(super) async fn offer_for(&self, inputs: &Inputs) -> Result<Offer, String> {
        let Some(b) = &inputs.bundle else {
            return Ok(self.cfg.offer.clone());
        };
        let space = self.cfg.load(inputs)?;
        let texts = space_texts(self.cfg.forward_to.as_deref(), &inputs.record, &inputs.host);
        check_split(&space.settings.runtime, &texts).map_err(|p| p.to_string())?;
        let loaded = self.check_bundle(b, inputs, &Staged(self.state)).await?;
        let pin = &space.settings.bundle;
        let made = bundle_digest(loaded.iter().map(|(n, x)| (n.as_str(), x.as_slice())), None);
        if !pin.is_empty() && made != *pin {
            return Err(format!(
                "its modules make {made}, not the {pin} the host's settings pin"
            ));
        }
        let Some((_, bytes)) = loaded.iter().find(|(n, _)| n == RELEASE_FILE.0) else {
            return Ok(self.cfg.offer.clone());
        };
        let release = Release::parse(bytes).map_err(|p| p.to_string())?;
        let runtime = &space.settings.runtime;
        if !runtime.is_empty() && release.version != *runtime {
            return Err(format!(
                "{} names runtime {}, not the {runtime} the host's settings name",
                RELEASE_FILE.0, release.version
            ));
        }
        offer_as(&self.cfg.offer, &release.inline).map_err(|p| p.to_string())
    }

    async fn check_bundle(
        &self,
        b: &BundleRef,
        inputs: &Inputs,
        staged: &Staged<'_, S>,
    ) -> Result<Vec<(String, Vec<u8>)>, String> {
        let digest = b.digest.as_deref().ok_or("the bundle names no digest")?;
        let mut loaded = Vec::new();
        for m in &b.modules {
            let bytes = staged.bytes(&m.sha256).await?;
            check_staged(&m.sha256, &bytes).map_err(|p| p.to_string())?;
            loaded.push((m.name.clone(), bytes));
        }
        let texts = space_texts(self.cfg.forward_to.as_deref(), &inputs.record, &inputs.host);
        check_digest(
            b,
            loaded.iter().map(|(n, x)| (n.as_str(), x.as_slice())),
            &texts,
            digest,
        )
        .map_err(|p| p.to_string())?;
        Ok(loaded)
    }

    /// What the owner's passkey binds for proposal `p`: the person, the space and proposal,
    /// the plan's digest and its approval bundle; for a capability write, its approval's id
    /// and digest (the subjects').
    pub fn binding(&self, person: &str, p: &Proposal) -> (String, String) {
        if let Some(a) = &p.write {
            let d = write_digest(
                "approve",
                person,
                &json!({"space": self.cfg.space, "proposal": p.id}),
                &json!({"approval": a.id, "subjects": a.digest.to_string()}),
                None,
            );
            return (d.to_string(), purpose("approve", &d));
        }
        let d = write_digest(
            "apply",
            person,
            &json!({"space": self.cfg.space, "proposal": p.id}),
            &json!({"plan": p.digest, "approval": p.approval_bundle}),
            None,
        );
        (d.to_string(), purpose("apply", &d))
    }

    pub(crate) async fn open_proposal(&self, id: &str, now_ms: i64) -> Result<Proposal, Reply> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Reply::error(404, "no such proposal"));
        }
        let (p, _) = get_json::<S, Proposal>(self.state, &at::proposal(id))
            .await
            .map_err(internal)?
            .ok_or_else(|| Reply::error(404, "no such proposal"))?;
        if !p.open(now_ms) {
            return Err(Reply::error(409, "the proposal no longer waits"));
        }
        Ok(p)
    }

    pub(super) async fn approve_begin(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: IdBody = parse(req.body)?;
        let asked = self
            .ask_approval(&s.person, Caller::Page, &b.id, env)
            .await?;
        Ok(Reply::json(
            200,
            request_options(&asked.challenge, &self.rp.id, &asked.passkeys),
        ))
    }

    /// A challenge for `person` to approve proposal `id` with, asked for by `caller`: bound to
    /// the proposal as kept now, and to that caller.
    pub(super) async fn ask_approval(
        &self,
        person: &str,
        caller: Caller<'_>,
        id: &str,
        env: &Env,
    ) -> Result<AskedApproval, Reply> {
        let p = self.open_proposal(id, env.now_ms).await?;
        approved_here(&p)?;
        let (_, purpose) = self.binding(person, &p);
        let challenge = issue(env, &caller.purpose(purpose));
        self.keep_challenge(&challenge).await.map_err(internal)?;
        let passkeys: Vec<String> = self
            .passkeys()
            .await
            .map_err(internal)?
            .into_iter()
            .filter(|k| k.credential.person == person)
            .map(|k| k.credential.id)
            .collect();
        Ok(AskedApproval {
            challenge,
            passkeys,
            digest: p.digest,
        })
    }

    /// The approval: the assertion checked against the purpose worked out again from the
    /// proposal as kept now; the proposal marked approved (conditionally), then run.
    pub(super) async fn approve_finish(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: FinishBody = parse(req.body)?;
        let run = self
            .take_approval(&s.person, Caller::Page, &b.id, &b.assertion, env)
            .await?;
        Ok(Reply::json(
            200,
            json!({"ok": true, "id": b.id, "run": run}),
        ))
    }

    /// Proposal `id` approved with `assertion`, `person`'s own, over a challenge
    /// [`Console::ask_approval`] made for this caller and the proposal as kept now. Answers the
    /// run's status and why.
    pub(super) async fn take_approval(
        &self,
        person: &str,
        caller: Caller<'_>,
        id: &str,
        assertion: &Assertion,
        env: &Env,
    ) -> Result<Value, Reply> {
        let p = self.open_proposal(id, env.now_ms).await?;
        approved_here(&p)?;
        let (binding, purpose) = self.binding(person, &p);
        let v = self
            .check_assertion(assertion, &caller.purpose(purpose), env.now_ms)
            .await
            .map_err(|e| Reply::error(403, e))?;
        if v.person != person {
            return Err(Reply::error(403, "another person's passkey"));
        }
        self.approve_kept(&p, &binding, &v.person, &v.credential, caller, env)
            .await
    }

    /// Proposal `p` approved by `person`, whose passkey `credential` signed `binding` (its own
    /// [`Console::binding`]) as `caller` asked for it: marked approved only while it
    /// still waits with that binding, audited, then handed to the executor. Answers the run's
    /// status and why.
    pub(crate) async fn approve_kept(
        &self,
        p: &Proposal,
        binding: &str,
        person: &str,
        credential: &str,
        caller: Caller<'_>,
        env: &Env,
    ) -> Result<Value, Reply> {
        let mut moved = false;
        let mut refused = None;
        update(self.state, &at::proposal(&p.id), |q: &mut Proposal| {
            if q.status != Status::Pending
                || q.digest != p.digest
                || self.binding(person, q).0 != binding
            {
                return Ok(false);
            }
            if let Err(e) = self.decide_write(q, person, true, env.now_ms) {
                refused = Some(e);
                return Ok(false);
            }
            q.status = Status::Approved;
            q.approval = Some(Approval {
                person: person.to_owned(),
                credential: credential.to_owned(),
                at_ms: env.now_ms,
                binding: binding.to_owned(),
            });
            moved = true;
            Ok(true)
        })
        .await
        .map_err(internal)?;
        if let Some(e) = refused {
            return Err(Reply::error(409, format!("not approved: {e}")));
        }
        if !moved {
            return Err(Reply::error(
                409,
                "the proposal changed while it was approved",
            ));
        }
        let proposer = self.by_words(std::slice::from_ref(p)).await.concat();
        let mut record = decision_record(p, &proposer, person, true, env.now_ms);
        record.line.push_str(&caller.said());
        self.audit(&p.id, &record).await;
        // The run is never this request's: a request is canceled when its client goes, and a
        // run cut short leaves the proposal running. The executor's object runs it at once
        // (the Worker hands it the id); before it, the next cron run.
        self.queued.borrow_mut().push(p.id.clone());
        let reason = if self.cfg.settings.executor_object() {
            "the executor applies it now"
        } else {
            "the next cron run (every ten minutes) applies it"
        };
        Ok(json!({"status": "queued", "reason": reason}))
    }

    pub(super) async fn reject(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: IdBody = parse(req.body)?;
        self.reject_as(&s.person, Caller::Page, &b.id, env).await?;
        Ok(Reply::json(200, json!({"ok": true})))
    }

    /// Proposal `id` refused by `person`: it only narrows, so being signed in is enough.
    pub(super) async fn reject_as(
        &self,
        person: &str,
        caller: Caller<'_>,
        id: &str,
        env: &Env,
    ) -> Result<(), Reply> {
        let p = self.open_proposal(id, env.now_ms).await?;
        let mut moved = false;
        update(self.state, &at::proposal(&p.id), |q: &mut Proposal| {
            if q.status != Status::Pending {
                return Ok(false);
            }
            // Refusing only narrows: signed in is enough.
            let _ = self.decide_write(q, person, false, env.now_ms);
            q.status = Status::Rejected;
            moved = true;
            Ok(true)
        })
        .await
        .map_err(internal)?;
        if !moved {
            return Err(Reply::error(409, "the proposal no longer waits"));
        }
        let proposer = self.by_words(std::slice::from_ref(&p)).await.concat();
        let mut record = decision_record(&p, &proposer, person, false, env.now_ms);
        record.line.push_str(&caller.said());
        self.audit(&p.id, &record).await;
        Ok(())
    }
}

/// The refusal of a proposal whose digest is not the one planned here (409): why, as far as
/// can be told, and the plan here as [`PlanView`], for the command line to set beside its own.
/// "The snapshot moved" only when the proposal names the read it was planned against and that
/// read is not the one kept; otherwise the planning differs (another runtime's logic).
pub fn refused_digest(sub: &Submission, plan: &HostPlan, offer: &Offer, read_at_ms: i64) -> Reply {
    let worker = env!("CARGO_PKG_VERSION");
    let (why, error) = match sub.read_at_ms {
        Some(at) if at != read_at_ms => (
            "snapshot_moved",
            format!(
                "the plan here is not the one proposed: the snapshot moved (proposed against the \
                 read of {at}, the executor's is of {read_at_ms}); plan again"
            ),
        ),
        Some(_) => (
            "planned_differently",
            format!(
                "the plan here is not the one proposed: planned by different logic (worker \
                 {worker}), against the same read of the account"
            ),
        ),
        None => (
            "planned_differently",
            format!(
                "the plan here is not the one proposed: planned by different logic (worker \
                 {worker}), or against another read than the executor's (of {read_at_ms}): the \
                 proposal does not say which read it was planned against"
            ),
        ),
    };
    let view = PlanView::of(worker, Some(read_at_ms), plan, offer);
    let mut body = serde_json::to_value(view).unwrap_or_else(|_| json!({}));
    body["ok"] = json!(false);
    body["error"] = json!(error);
    body["why"] = json!(why);
    body["proposed"] = json!(sub.digest);
    body["proposed_read_at_ms"] = json!(sub.read_at_ms);
    Reply::json(409, body)
}

/// Whether `p` may be approved with a passkey on this console: not when its settings make the
/// console headless, which takes this page away. Its approvers approve it from their own
/// consoles, so the remote path has worked once before the page goes (federation's
/// `approve_in` is not refused).
pub fn approved_here(p: &Proposal) -> Result<(), Reply> {
    match pigeon_spaces::host::HostSettings::parse(pigeon_spaces::host::PATH, &p.inputs.host) {
        Ok(s) if s.headless() => Err(Reply::error(
            409,
            "this proposal makes the console headless: approve it from an approver's console \
             (`approvers`), so their approvals are known to work before this page goes",
        )),
        _ => Ok(()),
    }
}

/// The audit record of a decision on `p` by `person`: approved or rejected, with its digest
/// and steps; never a value. Its actor is who filed it, as filed (what a policy matches);
/// `proposer` says it in words, and where that names more (a proposer key's label, plan.md
/// I3) the line says it too.
pub fn decision_record(
    p: &Proposal,
    proposer: &str,
    person: &str,
    approve: bool,
    at_ms: i64,
) -> pigeon_approvals_audit::Record {
    use pigeon_approvals_audit::{Kind, Record};
    let proposed = if proposer != p.by {
        format!(", proposed by {proposer}")
    } else {
        String::new()
    };
    let mut r = Record::new(
        Kind::Decision,
        at_ms,
        p.by.clone(),
        format!(
            "proposal {} {} by {person}{proposed}",
            p.id,
            if approve { "approved" } else { "rejected" }
        ),
    );
    r.approval = Some(p.id.clone());
    r.digest = Some(p.digest.clone());
    r.subjects = p.lines.clone();
    r.by = Some(person.to_owned());
    r.approve = Some(approve);
    r
}
