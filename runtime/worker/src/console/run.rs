//! The executor in the Worker: one run at a time under an R2 lock object (no Durable Object),
//! the approved proposal applied on minted keys (`cloud.cloudflare::machine::executor`, its
//! effects answered by `pigeon-runtime-transport`), every token recorded; and the cron: the
//! sweep, approved proposals not yet run, the snapshot, and clearing what has expired.

use pigeon_cloud_cloudflare::machine::executor::{Execute, Snapshot as ReadNow, Sweep};
use pigeon_cloud_tokens::{Outcome, Status as RunStatus, TokenUse};
use pigeon_kit::Env;
use pigeon_runtime_transport::console::Snapshot;
use pigeon_runtime_transport::{Http, Keys, Objects, Runner};

use super::proposals::{Proposal, Staged, Status};
use super::{Console, SESSION_TTL_MS, at};
use crate::keys;
use crate::store::{Store, get_json, put_json, put_json_if, update};

pub use pigeon_cloud_tokens::proposal::{
    CHALLENGE_KEEP_MS, HISTORY_KEEP_MS, LOCK_MS, Lock, STAGE_KEEP_MS,
};

/// A fresh seed for a key an approved plan makes (a lending or trust key): the platform's
/// randomness, Web Crypto in the Worker. It goes straight into the key and the secret.
fn seed() -> Result<[u8; 32], String> {
    let mut s = [0u8; 32];
    getrandom::getrandom(&mut s).map_err(|e| format!("randomness: {e}"))?;
    Ok(s)
}

/// Why the executor's last read of the account failed (`keys::READ_FAILED`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReadFailed {
    pub at_ms: i64,
    pub reason: String,
}

/// The Worker's buckets, for the executor: the console's state bucket (the ledger's), the
/// mail bucket before `[buckets]`, and every other bucket bound, by name.
pub struct Buckets<'a, S> {
    pub state_name: &'a str,
    pub state: &'a S,
    pub mail_name: &'a str,
    pub mail: &'a S,
    pub named: &'a [(String, &'a S)],
}

impl<S: Store> Buckets<'_, S> {
    /// The names of the buckets bound: what the executor writes through a binding.
    pub fn names(&self) -> Vec<String> {
        let mut out = vec![self.state_name.to_owned(), self.mail_name.to_owned()];
        out.extend(self.named.iter().map(|(n, _)| n.clone()));
        out
    }

    fn of(&self, bucket: &str) -> Result<&S, String> {
        if bucket == self.state_name {
            return Ok(self.state);
        }
        if let Some((_, s)) = self.named.iter().find(|(n, _)| n == bucket) {
            return Ok(s);
        }
        if bucket == self.mail_name {
            return Ok(self.mail);
        }
        Err(format!("the Worker has no binding for bucket {bucket}"))
    }
}

impl<S: Store> Objects for Buckets<'_, S> {
    async fn get(&self, bucket: &str, key: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.of(bucket)?.get(key).await?.map(|g| g.bytes))
    }

    async fn put(
        &self,
        bucket: &str,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        cache_control: Option<&str>,
    ) -> Result<(), String> {
        self.of(bucket)?
            .put(key, bytes, content_type, cache_control)
            .await
    }

    async fn delete(&self, bucket: &str, key: &str) -> Result<(), String> {
        self.of(bucket)?.delete(key).await
    }
}

impl<S: Store, H: Http> Console<'_, S, H> {
    pub(super) fn buckets(&self) -> Buckets<'_, S> {
        Buckets {
            state_name: &self.cfg.settings.ledger.bucket,
            state: self.state,
            mail_name: &self.cfg.settings.mail_bucket,
            mail: self.mail,
            named: &self.buckets,
        }
    }

    /// What answers the executor's effects: the API on the parent key and the tokens it
    /// mints, the buckets through their bindings, the stage.
    fn runner<'b>(
        &'b self,
        buckets: &'b Buckets<'b, S>,
        staged: &'b Staged<'b, S>,
    ) -> Runner<'b, H, Buckets<'b, S>, Staged<'b, S>> {
        Runner {
            account: self.cfg.account.clone(),
            http: self.http,
            objects: buckets,
            staged,
            keys: Keys::new(None, self.mint_key.clone()),
            seed: Some(seed),
        }
    }

    /// Takes the lock for `holder`; false when another run holds it.
    pub async fn lock(&self, holder: &str, now_ms: i64) -> Result<bool, String> {
        let (l, etag) = get_json::<S, Lock>(self.state, keys::LOCK)
            .await?
            .ok_or("no executor lock: run the bootstrap")?;
        if l.holder.is_some() && l.until_ms > now_ms {
            return Ok(false);
        }
        put_json_if(
            self.state,
            keys::LOCK,
            &Lock {
                holder: Some(holder.into()),
                until_ms: now_ms + LOCK_MS,
            },
            &etag,
        )
        .await
    }

    /// Lets the lock go, if `holder` still has it.
    pub async fn unlock(&self, holder: &str) -> Result<(), String> {
        update(self.state, keys::LOCK, |l: &mut Lock| {
            if l.holder.as_deref() != Some(holder) {
                return Ok(false);
            }
            *l = Lock::default();
            Ok(true)
        })
        .await
        .map(drop)
    }

    pub(super) async fn record_tokens(&self, tokens: &[TokenUse]) {
        for t in tokens {
            if let Err(e) = put_json(self.state, &at::token(&t.id), t).await {
                crate::log(&format!("token {} not recorded: {e}", t.id));
            }
        }
    }

    /// Every token the executor minted, newest first.
    pub async fn tokens(&self) -> Result<Vec<TokenUse>, String> {
        let mut out = Vec::new();
        for l in self.state.list(at::TOKENS).await? {
            if let Some((t, _)) = get_json::<S, TokenUse>(self.state, &l.key).await? {
                out.push(t);
            }
        }
        out.sort_by_key(|t| -t.minted_ms);
        Ok(out)
    }

    /// Runs approved proposal `id` under the lock: none when the lock is held (the cron takes
    /// it later).
    pub async fn run_approved(&self, env: &Env, id: &str) -> Result<Option<Outcome>, String> {
        let holder = hex::encode(env.bytes::<8>("pigeon.console.lock"));
        if !self.lock(&holder, env.now_ms).await? {
            return Ok(None);
        }
        let r = self.run_locked(env, id).await;
        if let Err(e) = self.unlock(&holder).await {
            crate::log(&format!("lock not let go: {e}"));
        }
        r
    }

    async fn run_locked(&self, env: &Env, id: &str) -> Result<Option<Outcome>, String> {
        let key = at::proposal(id);
        // Approved → running, conditionally: never twice.
        let mut taken = false;
        let p = update(self.state, &key, |p: &mut Proposal| {
            let bound = p
                .approval
                .as_ref()
                .is_some_and(|a| a.binding == self.binding(&a.person, p).0)
                || super::grants::delegated_ready(p, env.now_ms);
            // A delegate's approval waits out its hold: left approved, never taken before.
            if p.status != Status::Approved || !bound || super::grants::held(p, env.now_ms) {
                return Ok(false);
            }
            p.status = Status::Running;
            taken = true;
            Ok(true)
        })
        .await?
        .ok_or("no such proposal")?;
        if !taken {
            return Ok(None);
        }
        if p.write.is_some() {
            return self.run_write(env, p).await.map(Some);
        }
        let person = p
            .approval
            .as_ref()
            .map(|a| a.person.clone())
            .unwrap_or_default();
        let offer = self.offer_for(&p.inputs).await;
        let outcome = if p.git_token.is_some() {
            // A git token's proposal applies nothing: its proposer claims the token.
            self.run_git_token(&p, env.now_ms)
        } else if self.mint_key.is_none() {
            let mut o = Outcome::started(env.now_ms);
            o.reason = Some(format!(
                "no parent key: the owner puts {} into the Worker",
                keys::MINT_SECRET
            ));
            o
        } else if let Err(reason) = &offer {
            let mut o = Outcome::started(env.now_ms);
            o.status = RunStatus::Refused;
            o.reason = Some(format!("the Worker bundle: {reason}"));
            o
        } else {
            let mut executor = self.cfg.executor(env.now_ms);
            if let Ok(offer) = offer {
                executor.offer = offer;
            }
            let buckets = self.buckets();
            executor.bound = Some(buckets.names());
            let staged = Staged(self.state);
            let mut runner = self.runner(&buckets, &staged);
            let ended = runner
                .run(Execute {
                    executor,
                    id: id.to_owned(),
                    inputs: p.inputs.clone(),
                    approved: p.digest.clone(),
                    person,
                    today: env.day_utc(),
                })
                .await;
            let o = ended.result.unwrap_or_else(|problems| {
                let mut o = Outcome::started(env.now_ms);
                o.reason = Some(problems.to_string());
                o.log = ended.lines.clone();
                o
            });
            self.record_tokens(&o.tokens).await;
            if o.status == RunStatus::Applied {
                // Read with the texts just applied, not this Worker's own: the run replaced
                // it, and what it turned on (a trust key, a lent name) is read by them alone.
                self.refresh_with(env, &p.inputs.record, &p.inputs.host)
                    .await;
            } else if o.status == RunStatus::Failed {
                // A failed run may have changed the account before its step failed (a bucket
                // made, part of a publish): read it again, with this Worker's texts (the
                // upload goes last, so it did not replace this Worker), or the next proposal
                // is planned against a read the account no longer is, and refused at its run.
                self.refresh(env).await;
            }
            o
        };
        let status = match outcome.status {
            RunStatus::Applied => Status::Applied,
            RunStatus::Refused => Status::Refused,
            RunStatus::Failed => Status::Failed,
        };
        let kept = outcome.clone();
        update(self.state, &key, |p: &mut Proposal| {
            p.status = status;
            p.outcome = Some(kept.clone());
            Ok(true)
        })
        .await?;
        self.audit(id, &run_record(&p, &outcome, env.now_ms)).await;
        Ok(Some(outcome))
    }

    /// Reads the account again (a read token, revoked) and keeps it as the snapshot.
    pub async fn refresh(&self, env: &Env) {
        self.refresh_with(env, &self.cfg.record_text, &self.cfg.settings_text)
            .await;
    }

    /// [`Console::refresh`] with the record and settings given: after an apply, the texts the
    /// run applied, which the Worker that ran it does not yet hold.
    pub async fn refresh_with(&self, env: &Env, record: &str, settings: &str) {
        if self.mint_key.is_none() {
            crate::log("the account was not read: no parent key");
            return;
        }
        let also_zones = match self.zones_asked(env.now_ms).await {
            Ok(a) => a.into_iter().map(|a| a.name).collect(),
            Err(e) => {
                crate::log(&format!("the zones asked for do not read: {e}"));
                Vec::new()
            }
        };
        let also_artifacts = self.artifacts_asked(env.now_ms).await.unwrap_or_else(|e| {
            crate::log(&format!(
                "whether Artifacts were asked for does not read: {e}"
            ));
            false
        });
        let buckets = self.buckets();
        let staged = Staged(self.state);
        let mut runner = self.runner(&buckets, &staged);
        let ended = runner
            .run(ReadNow {
                executor: self.cfg.executor(env.now_ms),
                record: record.to_owned(),
                settings: settings.to_owned(),
                also_zones,
                also_artifacts,
            })
            .await;
        let snapped = match ended.result {
            Ok(s) => s,
            Err(p) => {
                self.read_failed(env.now_ms, &p.to_string()).await;
                return;
            }
        };
        self.record_tokens(&snapped.tokens).await;
        for l in snapped.log {
            crate::log(&l);
        }
        match snapped.read {
            Some(read) => {
                let s = Snapshot {
                    read,
                    read_at_ms: env.now_ms,
                };
                match put_json(self.state, keys::SNAPSHOT, &s).await {
                    Err(e) => crate::log(&format!("snapshot not kept: {e}")),
                    Ok(()) => {
                        self.keep_read_at(env.now_ms).await;
                        if let Err(e) = self.state.delete(keys::READ_FAILED).await {
                            crate::log(&format!("the last read's failure was not cleared: {e}"));
                        }
                    }
                }
            }
            None => {
                self.read_failed(env.now_ms, &snapped.reason.unwrap_or_default())
                    .await
            }
        }
    }

    /// Keeps why a read failed, for the status (`read_failed`), and logs it.
    async fn read_failed(&self, now_ms: i64, reason: &str) {
        crate::log(&format!("the account was not read: {reason}"));
        let kept = ReadFailed {
            at_ms: now_ms,
            reason: reason.to_owned(),
        };
        if let Err(e) = put_json(self.state, keys::READ_FAILED, &kept).await {
            crate::log(&format!("the read's failure was not kept: {e}"));
        }
    }

    /// Why the last read failed, when it did and none has succeeded since.
    pub async fn last_read_failed(&self) -> Option<ReadFailed> {
        get_json::<S, ReadFailed>(self.state, keys::READ_FAILED)
            .await
            .ok()
            .flatten()
            .map(|(f, _)| f)
    }

    /// The executor's object's alarm (runtime 0.2): one at a time by construction, so no lock.
    /// A proposal still running died with the last alarm and is marked failed; then `queue`,
    /// oldest first, and any other approved proposal (one whose hand-over was lost). Answers
    /// what it did, for the log.
    pub async fn alarm(&self, env: &Env, queue: &[String]) -> Vec<String> {
        let mut said = Vec::new();
        match self.stopped_runs(env.now_ms).await {
            Ok(ids) => {
                for id in ids {
                    said.push(format!("proposal {id}: the run stopped"));
                    self.audit(&id, &stopped_record(&id, env.now_ms)).await;
                }
            }
            Err(e) => said.push(format!("stopped runs: {e}")),
        }
        let mut ids: Vec<String> = queue.to_vec();
        if let Ok(ps) = self.proposals().await {
            let mut rest: Vec<&Proposal> = ps
                .iter()
                .filter(|p| p.status == Status::Approved && !ids.contains(&p.id))
                .collect();
            rest.sort_by_key(|p| p.approval.as_ref().map(|a| a.at_ms).unwrap_or_default());
            ids.extend(rest.into_iter().map(|p| p.id.clone()));
        }
        for id in ids {
            match self.run_locked(env, &id).await {
                Ok(Some(o)) => said.push(format!("proposal {id}: {:?}", o.status)),
                Ok(None) => said.push(format!("proposal {id}: not approved; left")),
                Err(e) => said.push(format!("proposal {id}: {e}")),
            }
        }
        said
    }

    /// What the alarm does every hour, and the cron did every ten minutes: clear what
    /// expired, revoke this space's leftover minted tokens, read the account. Without a lock:
    /// the caller holds one (the cron) or is one (the object).
    pub async fn tend(&self, env: &Env) -> Vec<String> {
        let mut said = Vec::new();
        if let Err(e) = self.clear(env.now_ms).await {
            said.push(format!("clearing: {e}"));
        }
        if self.mint_key.is_none() {
            said.push(format!("no {}: nothing swept or read", keys::MINT_SECRET));
            return said;
        }
        let buckets = self.buckets();
        let staged = Staged(self.state);
        let mut runner = self.runner(&buckets, &staged);
        let ended = runner
            .run(Sweep {
                executor: self.cfg.executor(env.now_ms),
            })
            .await;
        match ended.result {
            Ok(ids) => {
                for id in &ids {
                    let _ = update(self.state, &at::token(id), |t: &mut TokenUse| {
                        t.revoked = true;
                        Ok(true)
                    })
                    .await;
                }
                said.push(format!("swept {} token(s)", ids.len()));
            }
            Err(e) => said.push(format!("sweep: {e}")),
        }
        self.refresh(env).await;
        // A space's git host in Artifacts (plan.md A4): main's tip against what was seen.
        said.extend(self.reconcile_main(env).await);
        said
    }

    /// The cron: clear what expired; then, under the lock, the sweep, the approved proposals
    /// not yet run, and the snapshot. Answers what it did, for the log.
    pub async fn scheduled(&self, env: &Env) -> Vec<String> {
        let mut said = Vec::new();
        let holder = hex::encode(env.bytes::<8>("pigeon.console.cron"));
        match self.lock(&holder, env.now_ms).await {
            Ok(true) => {}
            Ok(false) => {
                said.push("the executor is busy".into());
                return said;
            }
            Err(e) => {
                said.push(e);
                return said;
            }
        }
        // Holding the lock, no run is under way: a proposal still running is one whose run
        // stopped before it ended (its request canceled, or the Worker stopped).
        match self.stopped_runs(env.now_ms).await {
            Ok(ids) => said.extend(
                ids.iter()
                    .map(|id| format!("proposal {id}: the run stopped")),
            ),
            Err(e) => said.push(format!("stopped runs: {e}")),
        }
        said.extend(self.tend(env).await);
        if let Err(e) = self.unlock(&holder).await {
            said.push(e);
        }
        // Approved proposals the approval's own request did not run.
        if let Ok(ps) = self.proposals().await {
            for p in ps.iter().filter(|p| p.status == Status::Approved) {
                match self.run_approved(env, &p.id).await {
                    Ok(Some(o)) => said.push(format!("proposal {}: {:?}", p.id, o.status)),
                    Ok(None) => said.push(format!("proposal {}: waits", p.id)),
                    Err(e) => said.push(format!("proposal {}: {e}", p.id)),
                }
            }
        }
        said
    }

    /// Marks failed every proposal left running; called under the lock, when no run is under
    /// way. One whose publish stopped partway says how far it got (`stopped after N of M
    /// uploads`). The tokens such a run minted are the sweep's.
    pub async fn stopped_runs(&self, now_ms: i64) -> Result<Vec<String>, String> {
        let mut ids = Vec::new();
        for p in self.proposals().await? {
            if p.status != Status::Running {
                continue;
            }
            if let Some((status, o, a)) = self.write_stopped(&p, now_ms).await {
                update(self.state, &at::proposal(&p.id), |q: &mut Proposal| {
                    if q.status != Status::Running {
                        return Ok(false);
                    }
                    q.status = status;
                    q.outcome = Some(o.clone());
                    q.write = Some(a.clone());
                    Ok(true)
                })
                .await?;
                ids.push(p.id);
                continue;
            }
            let finished = self.uploaded_last(&p).await;
            let landed = self.landed(&p).await;
            update(self.state, &at::proposal(&p.id), |q: &mut Proposal| {
                if q.status != Status::Running {
                    return Ok(false);
                }
                let mut o = Outcome::started(now_ms);
                if finished {
                    o.status = RunStatus::Applied;
                    o.reason = Some(
                        "the run stopped after its last step, the Worker's own upload (a new \
                         version restarts the executor): applied, its outcome not recorded"
                            .into(),
                    );
                    q.status = Status::Applied;
                } else {
                    o.reason = Some(match &landed {
                        Some(l) => format!(
                            "{} of the site's publish, then the run ended: what landed is \
                             kept, so a new proposal puts only the rest; propose again",
                            l.words()
                        ),
                        None => "the run stopped before it ended: nothing after its last step \
                                 was done; propose again"
                            .into(),
                    });
                    q.status = Status::Failed;
                }
                q.outcome = Some(o);
                Ok(true)
            })
            .await?;
            ids.push(p.id);
        }
        Ok(ids)
    }

    /// How far `p`'s publish got, when its run kept that and stopped partway
    /// (`cloud.cloudflare`'s run, `web::publish::Landed`): none when it never published, or
    /// ended its publish.
    async fn landed(&self, p: &Proposal) -> Option<pigeon_web::publish::Landed> {
        let site = p.inputs.site.as_ref()?;
        let loc = &self.cfg.settings.manifest;
        let buckets = self.buckets();
        let store = buckets.of(&loc.bucket).ok()?;
        let key = pigeon_web::publish::landed_key(&loc.key);
        let (l, _) = get_json::<S, pigeon_web::publish::Landed>(store, &key)
            .await
            .ok()??;
        (l.run == p.id && l.output == site.output).then_some(l)
    }

    /// Whether `p`'s plan uploads the Worker, and the Worker was uploaded with `p`'s bundle:
    /// the upload is a run's last step, so the run did everything.
    async fn uploaded_last(&self, p: &Proposal) -> bool {
        let (Some(worker), Some(digest)) = (
            self.cfg.worker.as_deref(),
            p.inputs.bundle.as_ref().and_then(|b| b.digest.as_deref()),
        ) else {
            return false;
        };
        let uploads_worker = p.lines.iter().any(|l| {
            l.starts_with(&format!("upload Worker {worker}"))
                || l.starts_with(&format!("upload a new version of Worker {worker}"))
        });
        if !uploads_worker {
            return false;
        }
        let loc = &self.cfg.settings.uploads;
        let buckets = self.buckets();
        let Ok(store) = buckets.of(&loc.bucket) else {
            return false;
        };
        match get_json::<S, pigeon_spaces_plan::host::Uploads>(store, &loc.key).await {
            Ok(Some((u, _))) => u.bundles.get(worker).map(String::as_str) == Some(digest),
            _ => false,
        }
    }

    /// Clears expired challenges and sessions (and, federating, old assertion ids), marks
    /// proposals that waited a day expired, and deletes staged artifacts no waiting proposal
    /// needs, and old history.
    pub async fn clear(&self, now_ms: i64) -> Result<(), String> {
        if self.cfg.settings.federation {
            crate::federation::clear(self.state, now_ms).await?;
            crate::federation::clear_tokens(self.state, now_ms).await?;
        }
        for l in self.state.list(at::CHALLENGES).await? {
            if l.uploaded_ms + CHALLENGE_KEEP_MS < now_ms {
                self.state.delete(&l.key).await?;
            }
        }
        for l in self.state.list(at::SESSIONS).await? {
            if l.uploaded_ms + SESSION_TTL_MS < now_ms {
                self.state.delete(&l.key).await?;
            }
        }
        // A federating space keeps a proposal waiting a little past its time, for an approval
        // decided before then and still in flight (plan.md F1).
        let in_flight = if self.cfg.settings.federation {
            crate::federation::IN_FLIGHT_MS
        } else {
            0
        };
        let mut needed = std::collections::BTreeSet::new();
        for p in self.proposals().await? {
            if p.status == Status::Pending && p.expires_ms + in_flight <= now_ms {
                update(self.state, &at::proposal(&p.id), |q: &mut Proposal| {
                    if q.status != Status::Pending {
                        return Ok(false);
                    }
                    if let Some(a) = q.write.as_mut() {
                        a.expire(now_ms);
                    }
                    q.status = Status::Expired;
                    Ok(true)
                })
                .await?;
                continue;
            }
            if matches!(
                p.status,
                Status::Pending | Status::Approved | Status::Running
            ) {
                if let Some(m) = &p.inputs.site {
                    needed.extend(m.objects.values().map(|e| e.sha256.clone()));
                }
                if let Some(b) = &p.inputs.bundle {
                    needed.extend(b.modules.iter().map(|m| m.sha256.clone()));
                }
            } else if p.created_ms + HISTORY_KEEP_MS < now_ms {
                self.state.delete(&at::proposal(&p.id)).await?;
            }
        }
        for l in self.state.list(keys::STAGE).await? {
            let sha = &l.key[keys::STAGE.len()..];
            if l.uploaded_ms + STAGE_KEEP_MS < now_ms && !needed.contains(sha) {
                self.state.delete(&l.key).await?;
            }
        }
        for l in self.state.list(at::TOKENS).await? {
            if l.uploaded_ms + HISTORY_KEEP_MS < now_ms {
                self.state.delete(&l.key).await?;
            }
        }
        self.clear_secrets(now_ms).await
    }
}

/// The audit record of a run's end: the proposal, its digest, its steps, who approved it, the
/// outcome and its reason; never a value.
pub fn run_record(p: &Proposal, o: &Outcome, at_ms: i64) -> pigeon_approvals_audit::Record {
    use pigeon_approvals_audit::{Kind, Record};
    let by = p.approval.as_ref().map(|a| a.person.clone());
    let what = match o.status {
        RunStatus::Applied => "applied",
        RunStatus::Refused => "refused",
        RunStatus::Failed => "failed",
    };
    let tokens: Vec<&str> = o.tokens.iter().map(|t| t.id.as_str()).collect();
    let line = if tokens.is_empty() {
        format!("proposal {} {what}", p.id)
    } else {
        format!("proposal {} {what}; tokens {}", p.id, tokens.join(", "))
    };
    let mut r = Record::new(Kind::Run, at_ms, p.by.clone(), line);
    r.approval = Some(p.id.clone());
    r.digest = Some(p.digest.clone());
    r.subjects = p.lines.clone();
    r.by = by;
    r.run = Some(match o.status {
        RunStatus::Applied => pigeon_approvals::RunStatus::Done,
        RunStatus::Refused | RunStatus::Failed => pigeon_approvals::RunStatus::Failed,
    });
    if let Some(reason) = &o.reason {
        r.reason = reason.clone();
    }
    r
}

/// The audit record of a run found stopped.
pub fn stopped_record(id: &str, at_ms: i64) -> pigeon_approvals_audit::Record {
    use pigeon_approvals_audit::{Kind, Record};
    let mut r = Record::new(
        Kind::Ended,
        at_ms,
        "executor",
        format!("proposal {id}: the run stopped before it ended"),
    );
    r.approval = Some(id.to_owned());
    r.run = Some(pigeon_approvals::RunStatus::Failed);
    r
}
