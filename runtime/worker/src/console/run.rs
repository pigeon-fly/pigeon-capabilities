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

/// The two buckets, for the executor: the site bucket and the mail bucket by name.
pub struct Buckets<'a, S> {
    pub site_name: &'a str,
    pub site: &'a S,
    pub mail_name: &'a str,
    pub mail: &'a S,
}

impl<S: Store> Buckets<'_, S> {
    fn of(&self, bucket: &str) -> Result<&S, String> {
        if bucket == self.site_name {
            Ok(self.site)
        } else if bucket == self.mail_name {
            Ok(self.mail)
        } else {
            Err(format!("the Worker has no binding for bucket {bucket}"))
        }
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
    fn buckets(&self) -> Buckets<'_, S> {
        Buckets {
            site_name: &self.cfg.settings.ledger.bucket,
            site: self.site,
            mail_name: &self.cfg.settings.mail_bucket,
            mail: self.mail,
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
            seed: None,
        }
    }

    /// Takes the lock for `holder`; false when another run holds it.
    pub async fn lock(&self, holder: &str, now_ms: i64) -> Result<bool, String> {
        let (l, etag) = get_json::<S, Lock>(self.site, keys::LOCK)
            .await?
            .ok_or("no executor lock: run the bootstrap")?;
        if l.holder.is_some() && l.until_ms > now_ms {
            return Ok(false);
        }
        put_json_if(
            self.site,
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
        update(self.site, keys::LOCK, |l: &mut Lock| {
            if l.holder.as_deref() != Some(holder) {
                return Ok(false);
            }
            *l = Lock::default();
            Ok(true)
        })
        .await
        .map(drop)
    }

    async fn record_tokens(&self, tokens: &[TokenUse]) {
        for t in tokens {
            if let Err(e) = put_json(self.site, &at::token(&t.id), t).await {
                crate::log(&format!("token {} not recorded: {e}", t.id));
            }
        }
    }

    /// Every token the executor minted, newest first.
    pub async fn tokens(&self) -> Result<Vec<TokenUse>, String> {
        let mut out = Vec::new();
        for l in self.site.list(at::TOKENS).await? {
            if let Some((t, _)) = get_json::<S, TokenUse>(self.site, &l.key).await? {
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
        let p = update(self.site, &key, |p: &mut Proposal| {
            let bound = p
                .approval
                .as_ref()
                .is_some_and(|a| a.binding == self.binding(&a.person, p).0);
            if p.status != Status::Approved || !bound {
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
        let person = p
            .approval
            .as_ref()
            .map(|a| a.person.clone())
            .unwrap_or_default();
        let outcome = if self.mint_key.is_none() {
            let mut o = Outcome::started(env.now_ms);
            o.reason = Some(format!(
                "no parent key: the owner puts {} into the Worker",
                keys::MINT_SECRET
            ));
            o
        } else {
            let buckets = self.buckets();
            let staged = Staged(self.site);
            let mut runner = self.runner(&buckets, &staged);
            let ended = runner
                .run(Execute {
                    executor: self.cfg.executor(env.now_ms),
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
        update(self.site, &key, |p: &mut Proposal| {
            p.status = status;
            p.outcome = Some(kept.clone());
            Ok(true)
        })
        .await?;
        Ok(Some(outcome))
    }

    /// Reads the account again (a read token, revoked) and keeps it as the snapshot.
    pub async fn refresh(&self, env: &Env) {
        if self.mint_key.is_none() {
            crate::log("the account was not read: no parent key");
            return;
        }
        let buckets = self.buckets();
        let staged = Staged(self.site);
        let mut runner = self.runner(&buckets, &staged);
        let ended = runner
            .run(ReadNow {
                executor: self.cfg.executor(env.now_ms),
                record: self.cfg.record_text.clone(),
                settings: self.cfg.settings_text.clone(),
            })
            .await;
        let snapped = match ended.result {
            Ok(s) => s,
            Err(p) => {
                crate::log(&format!("the account was not read: {p}"));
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
                if let Err(e) = put_json(self.site, keys::SNAPSHOT, &s).await {
                    crate::log(&format!("snapshot not kept: {e}"));
                }
            }
            None => crate::log(&format!(
                "the account was not read: {}",
                snapped.reason.unwrap_or_default()
            )),
        }
    }

    /// The cron: clear what expired; then, under the lock, the sweep, the approved proposals
    /// not yet run, and the snapshot. Answers what it did, for the log.
    pub async fn scheduled(&self, env: &Env) -> Vec<String> {
        let mut said = Vec::new();
        if let Err(e) = self.clear(env.now_ms).await {
            said.push(format!("clearing: {e}"));
        }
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
        if self.mint_key.is_none() {
            said.push(format!("no {}: nothing swept or read", keys::MINT_SECRET));
        } else {
            let buckets = self.buckets();
            let staged = Staged(self.site);
            let mut runner = self.runner(&buckets, &staged);
            let ended = runner
                .run(Sweep {
                    executor: self.cfg.executor(env.now_ms),
                })
                .await;
            match ended.result {
                Ok(ids) => {
                    for id in &ids {
                        let _ = update(self.site, &at::token(id), |t: &mut TokenUse| {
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
        }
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
    /// way. The tokens such a run minted are the sweep's.
    pub async fn stopped_runs(&self, now_ms: i64) -> Result<Vec<String>, String> {
        let mut ids = Vec::new();
        for p in self.proposals().await? {
            if p.status != Status::Running {
                continue;
            }
            update(self.site, &at::proposal(&p.id), |q: &mut Proposal| {
                if q.status != Status::Running {
                    return Ok(false);
                }
                let mut o = Outcome::started(now_ms);
                o.reason = Some(
                    "the run stopped before it ended: nothing after its last step was done; \
                     propose again"
                        .into(),
                );
                q.status = Status::Failed;
                q.outcome = Some(o);
                Ok(true)
            })
            .await?;
            ids.push(p.id);
        }
        Ok(ids)
    }

    /// Clears expired challenges and sessions, marks proposals that waited a day expired, and
    /// deletes staged artifacts no waiting proposal needs, and old history.
    pub async fn clear(&self, now_ms: i64) -> Result<(), String> {
        for l in self.site.list(at::CHALLENGES).await? {
            if l.uploaded_ms + CHALLENGE_KEEP_MS < now_ms {
                self.site.delete(&l.key).await?;
            }
        }
        for l in self.site.list(at::SESSIONS).await? {
            if l.uploaded_ms + SESSION_TTL_MS < now_ms {
                self.site.delete(&l.key).await?;
            }
        }
        let mut needed = std::collections::BTreeSet::new();
        for p in self.proposals().await? {
            if p.status == Status::Pending && p.expires_ms <= now_ms {
                update(self.site, &at::proposal(&p.id), |q: &mut Proposal| {
                    if q.status != Status::Pending {
                        return Ok(false);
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
                self.site.delete(&at::proposal(&p.id)).await?;
            }
        }
        for l in self.site.list(keys::STAGE).await? {
            let sha = &l.key[keys::STAGE.len()..];
            if l.uploaded_ms + STAGE_KEEP_MS < now_ms && !needed.contains(sha) {
                self.site.delete(&l.key).await?;
            }
        }
        for l in self.site.list(at::TOKENS).await? {
            if l.uploaded_ms + HISTORY_KEEP_MS < now_ms {
                self.site.delete(&l.key).await?;
            }
        }
        Ok(())
    }
}
