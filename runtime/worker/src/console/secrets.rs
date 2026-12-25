//! Worker secrets entered with the passkey (plan.md B2, `web.console::host::secrets`): the
//! value for a slot a selection names (`${NAME}`) set as this space's Worker secret `NAME`,
//! on a token the executor mints for that alone (`cloud.cloudflare`'s `PutSecret`).
//!
//! The value lives in one request: the owner's [`SECRET_FINISH`] (pasted on the page) or the
//! command line's [`SECRET_PUT`] (once the owner approved its hash). It is held in memory for
//! that run and dropped with it: never written to a bucket, an audit record, an outcome or a
//! log line, never answered. What is kept is the slot's state ([`SecretSet`]: when, by whom)
//! and, for the command line, the slot and the value's hash while it waits
//! ([`SecretWaiting`]).
//!
//! A slot is cleared (the Worker's secret deleted, on a token minted for that alone:
//! `cloud.cloudflare`'s `DeleteSecret`) with the owner's session ([`SECRET_CLEAR`]) or an
//! approver's from another platform (`federation::secrets`): clearing only narrows.

use pigeon_approvals::Via;
use pigeon_cloud_cloudflare::machine::executor::{DeleteSecret, PutSecret, check_secret_name};
use pigeon_cloud_tokens::{Outcome, Status as RunStatus};
use pigeon_identity_passkeys::{Assertion, issue, request_options, value_hash};
use pigeon_kit::{Env, Problems};
use pigeon_runtime_transport::{Http, Keys, Runner};
use pigeon_web::publish::sha256_hex;
use pigeon_web_console::host::secrets::{
    SECRET_WAIT_MS, SecretApproval, SecretProposal, SecretPut, SecretSet, SecretWaiting,
    SharedSecrets, SlotRef, SlotView, at as sat, secrets_section, shared_secrets,
};
use pigeon_web_console::writes::{
    Bound, Slot, Step, Write, bind_with, selected_slots, slot_selected,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::auth::SessionRecord;
use super::{Console, Reply, Req, internal};
use crate::store::{Store, get_json, put_json, update};

pub use pigeon_web_console::host::secrets::{
    SECRET_APPROVE_BEGIN, SECRET_APPROVE_FINISH, SECRET_BEGIN, SECRET_CLEAR, SECRET_FINISH,
    SECRET_PROPOSE, SECRET_PUT, SETTINGS_SECRETS,
};

/// How many secrets from the command line may wait at once.
pub const MAX_WAITING: usize = 10;

/// [`SECRET_BEGIN`]'s body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BeginBody {
    capability: String,
    slot: String,
    hash: String,
}

/// [`SECRET_FINISH`]'s body. No `Debug`: it carries the value.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FinishBody {
    capability: String,
    slot: String,
    value: String,
    assertion: Assertion,
}

#[derive(Deserialize)]
struct IdBody {
    id: String,
    #[serde(default)]
    assertion: Option<Assertion>,
}

/// A body that does not read, as a reply that never repeats it: a body carrying a value is
/// refused in words of its own.
fn parse_quiet<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, Reply> {
    serde_json::from_slice(body).map_err(|_| Reply::error(400, "the body does not read"))
}

fn refused(p: Problems) -> Reply {
    Reply::error(422, p.to_string())
}

/// The value as it is set: trimmed, as its hash is taken (`identity.passkeys::value_hash`).
fn trimmed(value: &str) -> &str {
    value.trim()
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// The record as written, its `${NAME}`s not filled (the served record has them removed).
    fn raw_record(&self) -> Option<pigeon_spaces::Record> {
        pigeon_spaces::parse(&self.cfg.record_text).ok()
    }

    /// Every slot the record's selections name that may be set here: none of the runtime's
    /// own names.
    pub fn slots(&self) -> Vec<Slot> {
        self.raw_record()
            .map(|r| selected_slots(&r))
            .unwrap_or_default()
            .into_iter()
            .filter(|s| check_secret_name(&s.name).is_ok())
            .collect()
    }

    /// Whether `capability`'s selection names `slot`, and the runtime may set it.
    pub(crate) fn slot_ok(&self, capability: &str, slot: &str) -> Result<(), Problems> {
        let record = self.raw_record().ok_or_else(|| {
            Problems::one(pigeon_kit::Problem::error(
                pigeon_kit::codes::console::SECRET,
                "the record does not read",
            ))
        })?;
        slot_selected(&record, capability, slot)?;
        check_secret_name(slot)
    }

    /// The binding of a secret write in this space, for `person`.
    fn secret_bound(
        &self,
        capability: &str,
        slot: &str,
        hash: Option<&str>,
        value: Option<&str>,
        step: Step,
        person: &str,
    ) -> Result<Bound, Reply> {
        let w = Write::Secret {
            space: self.cfg.space.clone(),
            capability: capability.to_owned(),
            slot: slot.to_owned(),
            hash: hash.map(str::to_owned),
            value: value.map(str::to_owned),
        };
        bind_with(&w, step, person, &|c, s| self.slot_ok(c, s)).map_err(refused)
    }

    /// Whether a secret can be set here at all: a Worker of the space's own, and the parent
    /// key to mint with.
    pub(crate) fn secret_ready(&self) -> Result<(), Reply> {
        if self.cfg.worker.is_none() {
            return Err(Reply::error(
                409,
                "the space has no Worker of its own to hold a secret",
            ));
        }
        if self.mint_key.is_none() {
            return Err(Reply::error(
                409,
                format!(
                    "no parent key: the owner puts {} into the Worker first",
                    crate::keys::MINT_SECRET
                ),
            ));
        }
        Ok(())
    }

    /// The passkey's options for a challenge bound to `bound`, for `person`'s passkeys.
    async fn secret_options(&self, bound: &Bound, person: &str, env: &Env) -> Result<Reply, Reply> {
        let c = issue(env, &bound.purpose);
        self.keep_challenge(&c).await.map_err(internal)?;
        let mine: Vec<String> = self
            .passkeys()
            .await
            .map_err(internal)?
            .into_iter()
            .filter(|k| k.credential.person == person)
            .map(|k| k.credential.id)
            .collect();
        Ok(Reply::json(200, request_options(&c, &self.rp.id, &mine)))
    }

    /// Checks `a` against `bound` for the signed-in `person`.
    async fn secret_assert(
        &self,
        a: &Assertion,
        bound: &Bound,
        person: &str,
        now_ms: i64,
    ) -> Result<pigeon_identity_passkeys::Verified, Reply> {
        let v = self
            .check_assertion(a, &bound.purpose, now_ms)
            .await
            .map_err(|e| Reply::error(403, e))?;
        if v.person != person {
            return Err(Reply::error(403, "another person's passkey"));
        }
        Ok(v)
    }

    // On the page: pasted and confirmed in one ceremony.

    pub(super) async fn secret_begin(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: BeginBody = parse_quiet(req.body)?;
        self.secret_ready()?;
        let bound = self.secret_bound(
            &b.capability,
            &b.slot,
            Some(&b.hash),
            None,
            Step::Begin,
            &s.person,
        )?;
        self.secret_options(&bound, &s.person, env).await
    }

    pub(super) async fn secret_finish(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: FinishBody = parse_quiet(req.body)?;
        self.secret_ready()?;
        let bound = self.secret_bound(
            &b.capability,
            &b.slot,
            None,
            Some(&b.value),
            Step::Finish,
            &s.person,
        )?;
        self.secret_assert(&b.assertion, &bound, &s.person, env.now_ms)
            .await?;
        self.set_secret(env, &b.capability, &b.slot, &b.value, &s.person, &s.person)
            .await
    }

    // From the command line: the hash proposed, approved here, then the value sent once.

    /// Every secret the command line proposed, newest first.
    pub async fn secrets_waiting(&self) -> Result<Vec<SecretWaiting>, String> {
        let mut out = Vec::new();
        for l in self.state.list(sat::WAITING).await? {
            if let Some((w, _)) = get_json::<S, SecretWaiting>(self.state, &l.key).await? {
                out.push(w);
            }
        }
        out.sort_by_key(|w| -w.created_ms);
        Ok(out)
    }

    pub(crate) async fn waiting(&self, id: &str, now_ms: i64) -> Result<SecretWaiting, Reply> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Reply::error(404, "no such secret waits"));
        }
        let (w, _) = get_json::<S, SecretWaiting>(self.state, &sat::waiting(id))
            .await
            .map_err(internal)?
            .ok_or_else(|| Reply::error(404, "no such secret waits"))?;
        if !w.open(now_ms) {
            return Err(Reply::error(409, "the secret no longer waits"));
        }
        Ok(w)
    }

    pub(super) async fn secret_propose(
        &self,
        by: &str,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let p: SecretProposal = parse_quiet(req.body)?;
        self.secret_ready()?;
        // The hash is checked as a binding's (a SHA-256 in base64url), for the owner.
        self.secret_bound(
            &p.capability,
            &p.slot,
            Some(&p.hash),
            None,
            Step::Begin,
            super::OWNER,
        )?;
        let open = self
            .secrets_waiting()
            .await
            .map_err(internal)?
            .iter()
            .filter(|w| w.open(env.now_ms))
            .count();
        if open >= MAX_WAITING {
            return Err(Reply::error(
                429,
                format!("{MAX_WAITING} secrets already wait"),
            ));
        }
        let id = hex::encode(env.bytes::<12>("pigeon.console.secret"));
        let w = SecretWaiting {
            id: id.clone(),
            capability: p.capability,
            slot: p.slot,
            hash: p.hash,
            by: by.to_owned(),
            created_ms: env.now_ms,
            expires_ms: env.now_ms + SECRET_WAIT_MS,
            approved: None,
            used: false,
        };
        put_json(self.state, &sat::waiting(&id), &w)
            .await
            .map_err(internal)?;
        Ok(Reply::json(
            200,
            json!({"ok": true, "id": id, "expires_ms": w.expires_ms}),
        ))
    }

    /// The owner's approval of a secret the command line proposed: [`SECRET_APPROVE_BEGIN`]
    /// answers the passkey's options, [`SECRET_APPROVE_FINISH`] checks the assertion.
    pub(super) async fn secret_approve(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let finish = req.bare() == SECRET_APPROVE_FINISH;
        let b: IdBody = parse_quiet(req.body)?;
        let w = self.waiting(&b.id, env.now_ms).await?;
        if w.approved.is_some() {
            return Err(Reply::error(409, "the secret is approved already"));
        }
        let bound = self.secret_bound(
            &w.capability,
            &w.slot,
            Some(&w.hash),
            None,
            Step::Begin,
            &s.person,
        )?;
        if !finish {
            self.secret_ready()?;
            return self.secret_options(&bound, &s.person, env).await;
        }
        let a = b
            .assertion
            .as_ref()
            .ok_or_else(|| Reply::error(400, "no assertion"))?;
        let v = self.secret_assert(a, &bound, &s.person, env.now_ms).await?;
        let mut moved = false;
        update(self.state, &sat::waiting(&w.id), |q: &mut SecretWaiting| {
            if q.approved.is_some() || q.used || q.hash != w.hash {
                return Ok(false);
            }
            q.approved = Some(SecretApproval {
                person: v.person.clone(),
                credential: v.credential.clone(),
                at_ms: env.now_ms,
            });
            moved = true;
            Ok(true)
        })
        .await
        .map_err(internal)?;
        if !moved {
            return Err(Reply::error(
                409,
                "the secret changed while it was approved",
            ));
        }
        self.audit(
            &format!("secret-{}", w.id),
            &secret_record(&w.capability, &w.slot, &w.by, &s.person, None, env.now_ms),
        )
        .await;
        Ok(Reply::json(
            200,
            json!({"ok": true, "id": w.id, "status": "approved"}),
        ))
    }

    /// The command line's value, once its hash is approved: taken once, then set.
    pub(super) async fn secret_put(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Reply> {
        let p: SecretPut = parse_quiet(req.body)?;
        let w = self.waiting(&p.id, env.now_ms).await?;
        let Some(approval) = w.approved.clone() else {
            return Err(Reply::error(
                409,
                "the secret waits for the owner's passkey",
            ));
        };
        if trimmed(&p.value).is_empty() || value_hash(&p.value) != w.hash {
            return Err(Reply::error(
                422,
                "the value is not the one whose hash was approved",
            ));
        }
        self.secret_ready()?;
        self.slot_ok(&w.capability, &w.slot).map_err(refused)?;
        let mut taken = false;
        update(self.state, &sat::waiting(&w.id), |q: &mut SecretWaiting| {
            if q.used || q.approved.is_none() || q.hash != w.hash {
                return Ok(false);
            }
            q.used = true;
            taken = true;
            Ok(true)
        })
        .await
        .map_err(internal)?;
        if !taken {
            return Err(Reply::error(409, "the secret was sent already"));
        }
        self.set_secret(
            env,
            &w.capability,
            &w.slot,
            &p.value,
            &approval.person,
            &w.by,
        )
        .await
    }

    /// Puts `value` as the Worker's secret `name`: held in memory by its SHA-256 for the
    /// executor's one job, on a token minted for it alone, and dropped with it. A reason that
    /// would repeat the value says `[secret]` instead.
    async fn put_secret(&self, env: &Env, name: &str, value: &str) -> Outcome {
        let value = trimmed(value);
        let sha256 = sha256_hex(value.as_bytes());
        let mut held = pigeon_runtime_transport::Memory::default();
        held.0.insert(sha256.clone(), value.as_bytes().to_vec());
        let buckets = self.buckets();
        let mut runner = Runner {
            account: self.cfg.account.clone(),
            http: self.http,
            objects: &buckets,
            staged: &held,
            keys: Keys::new(None, self.mint_key.clone()),
            seed: None,
        };
        let ended = runner
            .run(PutSecret {
                executor: self.cfg.executor(env.now_ms),
                name: name.to_owned(),
                sha256,
            })
            .await;
        drop(runner);
        drop(held);
        let mut o = ended.result.unwrap_or_else(|p| {
            let mut o = Outcome::started(env.now_ms);
            o.reason = Some(p.to_string());
            o
        });
        scrub(&mut o, value);
        self.record_tokens(&o.tokens).await;
        o
    }

    /// Puts a secret the runtime made itself (`MADE_SECRETS`: an app's distribution key). It is
    /// no slot: nothing marks it set, and its maker keeps the audit.
    pub(crate) async fn put_made_secret(
        &self,
        env: &Env,
        name: &str,
        value: &str,
    ) -> Result<(), String> {
        let o = self.put_secret(env, name, value).await;
        if o.status == RunStatus::Applied {
            return Ok(());
        }
        Err(format!(
            "{name} was not kept: {}",
            o.reason.as_deref().unwrap_or("the run failed")
        ))
    }

    /// Sets `value` as the Worker's secret `name` within this request ([`Console::put_secret`]).
    /// What is kept, answered and audited names the slot, never the value.
    async fn set_secret(
        &self,
        env: &Env,
        capability: &str,
        name: &str,
        value: &str,
        person: &str,
        actor: &str,
    ) -> Result<Reply, Reply> {
        let o = self.put_secret(env, name, value).await;
        let set = o.status == RunStatus::Applied;
        if set {
            put_json(
                self.state,
                &sat::secret(name),
                &SecretSet {
                    name: name.to_owned(),
                    capability: capability.to_owned(),
                    set_ms: env.now_ms,
                    by: person.to_owned(),
                },
            )
            .await
            .map_err(internal)?;
        }
        self.audit(
            &format!("secret-{name}"),
            &secret_record(capability, name, actor, person, Some(&o), env.now_ms),
        )
        .await;
        if !set {
            return Err(Reply::error(
                502,
                format!(
                    "{name} was not set: {}",
                    o.reason.as_deref().unwrap_or("the run failed")
                ),
            ));
        }
        Ok(Reply::json(
            200,
            json!({"ok": true, "capability": capability, "slot": name, "status": "set", "set_ms": env.now_ms}),
        ))
    }

    /// The owner clears a slot, signed in: [`SECRET_CLEAR`], `{capability, slot}`.
    pub(super) async fn secret_clear(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: SlotRef = parse_quiet(req.body)?;
        self.slot_ok(&b.capability, &b.slot).map_err(refused)?;
        self.secret_ready()?;
        self.clear_slot(env, &b.capability, &b.slot, &s.person, Via::Session)
            .await
    }

    /// Deletes the Worker's secret `name` within this request, on a token minted for that
    /// alone, and forgets that it was set; audited as `person`'s, `via` how they decided.
    /// The slot is checked first by the caller ([`Console::slot_ok`]).
    pub(crate) async fn clear_slot(
        &self,
        env: &Env,
        capability: &str,
        name: &str,
        person: &str,
        via: Via,
    ) -> Result<Reply, Reply> {
        let none = pigeon_runtime_transport::Memory::default();
        let buckets = self.buckets();
        let mut runner = Runner {
            account: self.cfg.account.clone(),
            http: self.http,
            objects: &buckets,
            staged: &none,
            keys: Keys::new(None, self.mint_key.clone()),
            seed: None,
        };
        let ended = runner
            .run(DeleteSecret {
                executor: self.cfg.executor(env.now_ms),
                name: name.to_owned(),
            })
            .await;
        drop(runner);
        let o = ended.result.unwrap_or_else(|p| {
            let mut o = Outcome::started(env.now_ms);
            o.reason = Some(p.to_string());
            o
        });
        self.record_tokens(&o.tokens).await;
        let cleared = o.status == RunStatus::Applied;
        if cleared {
            self.state
                .delete(&sat::secret(name))
                .await
                .map_err(internal)?;
        }
        self.audit(
            &format!("secret-{name}-clear"),
            &clear_record(capability, name, person, via, &o, env.now_ms),
        )
        .await;
        if !cleared {
            return Err(Reply::error(
                502,
                format!(
                    "{name} was not cleared: {}",
                    o.reason.as_deref().unwrap_or("the run failed")
                ),
            ));
        }
        Ok(Reply::json(
            200,
            json!({"ok": true, "capability": capability, "slot": name, "status": "cleared"}),
        ))
    }

    /// The `web.console.secrets` read another platform's console calls: each slot set or not,
    /// and the secrets still open with their hashes. Never a value.
    pub(crate) async fn secrets_shared(&self, now_ms: i64) -> Result<SharedSecrets, String> {
        let slots = self.slot_states().await?;
        let waiting = self.secrets_waiting().await?;
        Ok(shared_secrets(&slots, &waiting, now_ms))
    }

    /// Each slot with whether it is set, and the secrets the command line proposed: for the
    /// status and Settings. Never a value or a hash.
    pub(crate) async fn slot_states(&self) -> Result<Vec<(Slot, Option<SecretSet>)>, String> {
        let mut out = Vec::new();
        for slot in self.slots() {
            let set = get_json::<S, SecretSet>(self.state, &sat::secret(&slot.name))
                .await?
                .map(|(s, _)| s);
            out.push((slot, set));
        }
        Ok(out)
    }

    /// The status's `secrets`: each slot, `set` or not and when; and those waiting.
    pub(super) async fn secrets_status(&self, now_ms: i64) -> Result<Value, String> {
        let slots: Vec<Value> = self
            .slot_states()
            .await?
            .into_iter()
            .map(|(s, set)| {
                json!({
                    "capability": s.capability,
                    "slot": s.name,
                    "option": s.option,
                    "set": set.is_some(),
                    "set_ms": set.as_ref().map(|x| x.set_ms),
                    "by": set.as_ref().map(|x| x.by.clone()),
                })
            })
            .collect();
        let waiting: Vec<Value> = self
            .secrets_waiting()
            .await?
            .iter()
            .filter(|w| w.open(now_ms))
            .map(|w| {
                json!({
                    "id": w.id,
                    "capability": w.capability,
                    "slot": w.slot,
                    "word": w.word(now_ms),
                    "expires_ms": w.expires_ms,
                })
            })
            .collect();
        Ok(json!({"slots": slots, "waiting": waiting}))
    }

    /// Settings' Secrets.
    pub(super) async fn secrets_view(&self, now_ms: i64) -> Result<Reply, Reply> {
        let states = self.slot_states().await.map_err(internal)?;
        let waiting = self.secrets_waiting().await.map_err(internal)?;
        let views: Vec<SlotView<'_>> = states
            .iter()
            .map(|(slot, set)| SlotView {
                slot,
                set: set.as_ref(),
            })
            .collect();
        let n = views.len();
        Ok(pigeon_web_console::host::section(
            secrets_section(&views, &waiting, now_ms),
            Some(n),
        ))
    }

    /// Deletes the secrets that waited past their time (kept a day after, for the status).
    pub(super) async fn clear_secrets(&self, now_ms: i64) -> Result<(), String> {
        for w in self.secrets_waiting().await? {
            if w.expires_ms + super::PROPOSAL_TTL_MS < now_ms || (w.used && w.expires_ms < now_ms) {
                self.state.delete(&sat::waiting(&w.id)).await?;
            }
        }
        Ok(())
    }
}

/// Puts `[secret]` wherever an outcome would repeat `value` (an API's error, say).
pub fn scrub(o: &mut Outcome, value: &str) {
    if value.is_empty() {
        return;
    }
    let clean = |s: &mut String| {
        if s.contains(value) {
            *s = s.replace(value, "[secret]");
        }
    };
    if let Some(r) = o.reason.as_mut() {
        clean(r);
    }
    for l in o.log.iter_mut().chain(o.lines.iter_mut()) {
        clean(l);
    }
}

/// The audit record of a slot cleared, or not: the slot, who cleared it and how; no value was
/// ever there to keep.
pub fn clear_record(
    capability: &str,
    name: &str,
    person: &str,
    via: Via,
    o: &Outcome,
    at_ms: i64,
) -> pigeon_approvals_audit::Record {
    use pigeon_approvals_audit::{Kind, Record};
    let applied = o.status == RunStatus::Applied;
    let line = if applied {
        format!("secret {name} of {capability} cleared by {person}")
    } else {
        format!("secret {name} of {capability} not cleared")
    };
    let mut r = Record::new(Kind::Run, at_ms, person, line.clone());
    r.subjects = vec![line];
    r.by = Some(person.to_owned());
    r.via = Some(via);
    r.run = Some(if applied {
        pigeon_approvals::RunStatus::Done
    } else {
        pigeon_approvals::RunStatus::Failed
    });
    if let Some(reason) = &o.reason {
        r.reason = reason.clone();
    }
    r
}

/// The audit record of a secret approved (`outcome` none) or set: the slot, who asked and
/// who approved, how it ended; never the value or its hash.
pub fn secret_record(
    capability: &str,
    name: &str,
    actor: &str,
    person: &str,
    outcome: Option<&Outcome>,
    at_ms: i64,
) -> pigeon_approvals_audit::Record {
    use pigeon_approvals_audit::{Kind, Record};
    let line = match outcome {
        None => format!("secret {name} of {capability} approved by {person}"),
        Some(o) if o.status == RunStatus::Applied => {
            format!("secret {name} of {capability} set by {person}")
        }
        Some(_) => format!("secret {name} of {capability} not set"),
    };
    let kind = if outcome.is_some() {
        Kind::Run
    } else {
        Kind::Decision
    };
    let mut r = Record::new(kind, at_ms, actor, line.clone());
    r.subjects = vec![line];
    r.by = Some(person.to_owned());
    if let Some(o) = outcome {
        r.run = Some(if o.status == RunStatus::Applied {
            pigeon_approvals::RunStatus::Done
        } else {
            pigeon_approvals::RunStatus::Failed
        });
        if let Some(reason) = &o.reason {
            r.reason = reason.clone();
        }
    } else {
        r.approve = Some(true);
    }
    r
}
