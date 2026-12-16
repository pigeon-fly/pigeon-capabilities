//! Delegation grants hosted (plan.md B7; design.md, "Delegation: agents deciding for you"):
//! a delegate's proposer key approves a capability write for the owner, within a grant the
//! owner made with the passkey, and the approval is held before the executor checks it again
//! and runs it.
//!
//! - **Grants** are kept at [`grant_key`] as [`Kept`]: the grant as `approvals.grants` keeps
//!   it, and the proposer keys it names, by key id: as its delegate (`ai-agent:executor`) or as
//!   a proposer (`ai-agent:planner`). A key named by a grant that stands acts as that name: its
//!   write proposals are filed as proposed by it, and it approves as it.
//! - **Making, renewing, widening** take the owner's passkey ([`GRANT_BEGIN`] answers the card
//!   and the options; [`GRANT_FINISH`] checks the assertion against the grant's terms and the
//!   keys it names). A grant id made again keeps its uses taken and its history; a revoked one
//!   is never made again. At most 30 days (`approvals.grants`). The DigitalOcean preset
//!   (`digitalocean_import`: a day, three uses, 1000 exact keys) is taken in place of a grant.
//! - **Revoking** ([`GRANT_REVOKE`]) and **stopping** a held approval ([`PROPOSAL_STOP`]) need
//!   only the signed-in session (`Via::Session`): both only narrow. Revoking ends at once every
//!   approval held under the grant; the executor refuses any it finds later.
//! - **Approving for the owner** ([`approve_delegated_path`], the delegate's key): checked by
//!   `approvals.grants::check` (the allow pattern, limits with today's usage, uses, expiry, the
//!   rules, the floor and the policy), decided (`Approval::decide`, held for the grant's hold:
//!   15 minutes unless it says otherwise, 1 minute to 1 day), a use taken, and handed to the
//!   executor's object, whose alarm wakes again when the hold ends ([`Console::next_wake`]).
//!   Then the executor checks the grant, its limits, the floor, the policy and the basis again
//!   (`approvals.grants::recheck`, `approvals.core::executor::claim`) and dispatches it once.
//! - **Per day**: a `per_day` limit counts what the grant's approvals took today (UTC), from
//!   the approved jobs' own values, held or run, never stopped, refused or expired
//!   ([`Console::usage`]).
//! - **On the record**: `approvals.audit`'s records of the approval (decided for you under the
//!   grant, held; stopped; ended, revoked; ran), the grant made and the grant revoked.

use std::collections::BTreeMap;

use pigeon_approvals::executor::Current;
use pigeon_approvals::record::{Approver, Via};
use pigeon_approvals::{Approval as Record, State};
use pigeon_approvals_grants::presets::Preset;
use pigeon_approvals_grants::{self as grants, Grant, NoRules, Usage};
use pigeon_identity_passkeys::{Assertion, issue, purpose, request_options, write_digest};
use pigeon_kit::Env;
use pigeon_kit::address::SpaceRef;
use pigeon_kit::env::DAY_MS;
use pigeon_kit::problem::Problems;
use pigeon_runtime_transport::Http;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::auth::SessionRecord;
use super::proposals::{Proposal, Status};
use super::{Console, Reply, Req, at, internal, parse};
use crate::store::{Store, get_json, put_json, update};

pub use pigeon_web_console::host::grants::{
    GRANT_BEGIN, GRANT_FINISH, GRANT_REVOKE, GRANTS, PROPOSAL_STOP, SETTINGS_GRANTS,
    approve_delegated_id, approve_delegated_path,
};

/// Where grants are kept: `<id>.json`.
pub const GRANTS_AT: &str = "_pigeon/console/grants/";

/// Where grant `id` is kept.
pub fn grant_key(id: &str) -> String {
    format!("{GRANTS_AT}{id}.json")
}

/// The passkey ceremony's action for a grant made, renewed or widened.
pub const GRANT_ACTION: &str = "grant";

/// A grant as the console keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub grant: Grant,
    /// The proposer keys it names, by key id: as whom each acts (its delegate, or a proposer).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keys: BTreeMap<String, String>,
    /// Who made it, with which passkey, and when it was made and last renewed or widened.
    pub made_by: String,
    pub credential: String,
    pub made_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renewed_ms: Option<i64>,
    /// What the passkey bound: the grant's terms and its keys.
    pub binding: String,
}

impl Kept {
    /// Whether it stands at `now_ms`: not revoked, not expired.
    pub fn stands(&self, now_ms: i64) -> bool {
        self.grant.revoked_ms.is_none() && now_ms < self.grant.expires_ms
    }
}

/// What [`GRANT_BEGIN`] takes: the grant (or a preset, `{"preset": "digitalocean_import",
/// …}`) and the proposer keys it names.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BeginBody {
    grant: Value,
    #[serde(default)]
    keys: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FinishBody {
    grant: Grant,
    #[serde(default)]
    keys: BTreeMap<String, String>,
    assertion: Assertion,
}

#[derive(Deserialize)]
struct IdBody {
    id: String,
    #[serde(default)]
    reason: String,
}

/// What a delegate sends to approve a proposal under a grant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delegated {
    pub grant: String,
    pub reason: String,
}

/// Whether `id` reads as a grant's id: 1 to 64 of `a-z`, `0-9` and `-`.
pub fn grant_id_reads(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A grant's terms, as the passkey binds them: all but what the console fills in (when it
/// was made, its uses taken, its revocation).
fn terms(g: &Grant) -> Value {
    let mut v = serde_json::to_value(g).unwrap_or(Value::Null);
    if let Value::Object(m) = &mut v {
        for k in ["created_ms", "used", "used_ms", "revoked_ms", "revoked_by"] {
            m.remove(k);
        }
    }
    v
}

/// The grant `id` as kept, if it is.
pub async fn kept<S: Store>(state: &S, id: &str) -> Result<Option<Kept>, String> {
    if !grant_id_reads(id) {
        return Ok(None);
    }
    Ok(get_json::<S, Kept>(state, &grant_key(id))
        .await?
        .map(|(k, _)| k))
}

/// The grant an approval's last delegated decision was made under.
pub fn grant_of(a: &Record) -> Option<(&str, &str)> {
    a.delegated().last().and_then(|d| match &d.via {
        Via::Grant(g) => Some((g.as_str(), d.by.as_str())),
        _ => None,
    })
}

/// Whether proposal `p` was approved by a delegate and may be taken to run at `now_ms`: its
/// hold has passed.
pub fn delegated_ready(p: &Proposal, now_ms: i64) -> bool {
    p.approval.is_none()
        && p.write.as_ref().is_some_and(|a| {
            a.state == State::Approved && grant_of(a).is_some() && !a.is_held(now_ms)
        })
}

/// Whether proposal `p` is held at `now_ms`: a delegate approved it, and its hold has not
/// passed.
pub fn held(p: &Proposal, now_ms: i64) -> bool {
    p.write.as_ref().is_some_and(|a| a.is_held(now_ms))
}

/// The start of the UTC day of `now_ms`: per-day limits count from it.
pub fn day_start(now_ms: i64) -> i64 {
    now_ms - now_ms.rem_euclid(DAY_MS)
}

/// The JSON the status and [`GRANTS`] list for a grant: never a key's hash.
pub fn summary(k: &Kept, now_ms: i64) -> Value {
    let g = &k.grant;
    json!({
        "id": g.id,
        "delegate": g.delegate,
        "keys": k.keys,
        "allow": g.allow.iter().map(|a| a.address.to_string()).collect::<Vec<_>>(),
        "expires_ms": g.expires_ms,
        "uses_left": g.uses_left,
        "used": g.used,
        "hold_ms": g.rules.hold_ms(),
        "self_approve": g.rules.self_approve,
        "revoked_ms": g.revoked_ms,
        "stands": k.stands(now_ms),
        "lines": grants::lines(g),
    })
}

fn refused(p: &Problems) -> Reply {
    Reply::error(422, p.to_string())
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// Every grant kept, by id.
    pub async fn grants(&self) -> Result<Vec<Kept>, String> {
        let keys: Vec<String> = self
            .state
            .list(GRANTS_AT)
            .await?
            .into_iter()
            .map(|l| l.key)
            .collect();
        let mut out: Vec<Kept> = super::index::values::<S, Kept>(self.state, &keys)
            .await?
            .into_iter()
            .map(|(_, k)| k)
            .collect();
        out.sort_by(|a, b| a.grant.id.cmp(&b.grant.id));
        Ok(out)
    }

    /// What the runtime carries now, with the grants as kept now: what the executor checks a
    /// delegated approval against.
    pub async fn current_now(&self) -> Result<Current, String> {
        let mut c = self.current();
        c.grants = self.grants().await?.iter().map(|k| k.grant.now()).collect();
        Ok(c)
    }

    /// As whom proposer key `key` acts at `now_ms`: the name a grant that stands gives it,
    /// else its id.
    pub async fn actor(&self, key: &str, now_ms: i64) -> String {
        if key == super::OWNER {
            return key.to_owned();
        }
        match self.grants().await {
            Ok(gs) => gs
                .iter()
                .filter(|k| k.stands(now_ms))
                .find_map(|k| k.keys.get(key).cloned())
                .unwrap_or_else(|| key.to_owned()),
            Err(e) => {
                crate::log(&format!("grants not read: {e}"));
                key.to_owned()
            }
        }
    }

    /// What `grant`'s approvals took today (UTC) toward its `per_day` limits, but `except`:
    /// each approved job's own values, held or run; never one stopped, refused or expired.
    pub async fn usage(
        &self,
        grant: &Grant,
        now_ms: i64,
        except: Option<&str>,
    ) -> Result<Usage, String> {
        let from = day_start(now_ms);
        let mut usage = Usage::new();
        for p in self.proposals().await? {
            let Some(a) = &p.write else { continue };
            if Some(a.id.as_str()) == except
                || !matches!(a.state, State::Approved | State::Executed)
            {
                continue;
            }
            let under = a
                .delegated()
                .any(|d| d.at_ms >= from && matches!(&d.via, Via::Grant(g) if *g == grant.id));
            if under {
                usage = grants::spend(grant, a, usage);
            }
        }
        Ok(usage)
    }

    /// When the executor's alarm must wake next for a held approval: the earliest hold's end
    /// after `now_ms`.
    pub async fn next_wake(&self, now_ms: i64) -> Option<i64> {
        let ps = self.proposals().await.ok()?;
        ps.iter()
            .filter(|p| p.status == Status::Approved)
            .filter_map(|p| p.write.as_ref())
            .filter(|a| a.is_held(now_ms))
            .filter_map(|a| a.held_until_ms)
            .min()
    }

    /// The grant asked for, as it would be kept for `person` at `now_ms`: the preset made,
    /// the person filled in, this space's, its uses and history kept when it is made again,
    /// valid and against what the runtime carries; the keys it names live proposer keys, as
    /// its delegate or a proposer it allows, named by no other grant that stands as another.
    async fn grant_asked(
        &self,
        mut g: Grant,
        keys: &BTreeMap<String, String>,
        person: &str,
        now_ms: i64,
    ) -> Result<Grant, Reply> {
        if !grant_id_reads(&g.id) {
            return Err(Reply::error(
                422,
                "a grant's id is 1 to 64 of a-z, 0-9 and -",
            ));
        }
        if g.space != SpaceRef::local(&self.cfg.space) {
            return Err(Reply::error(
                422,
                format!("the grant is for {}, not {}", g.space, self.cfg.space),
            ));
        }
        g.person = person.to_owned();
        g.revoked_ms = None;
        g.revoked_by = None;
        match kept(self.state, &g.id).await.map_err(internal)? {
            Some(k) if k.grant.revoked_ms.is_some() => {
                return Err(Reply::error(
                    409,
                    format!("grant {} was revoked: make one with another id", g.id),
                ));
            }
            Some(k) => {
                g.created_ms = k.grant.created_ms;
                g.used = k.grant.used;
                g.used_ms = k.grant.used_ms;
            }
            None => {
                g.created_ms = now_ms;
                g.used = Vec::new();
                g.used_ms = Vec::new();
            }
        }
        let mut problems = g.validate(now_ms);
        problems.extend(g.validate_against(&self.current()));
        if !problems.is_empty() {
            return Err(refused(&problems));
        }
        let live: Vec<String> = self
            .proposers()
            .await
            .map_err(internal)?
            .into_iter()
            .filter(|(_, p)| !p.revoked && p.expires_ms > now_ms)
            .map(|(id, _)| id)
            .collect();
        let others = self.grants().await.map_err(internal)?;
        for (key, name) in keys {
            if !live.contains(key) {
                return Err(Reply::error(
                    422,
                    format!("{key} is not a live proposer key of this console"),
                ));
            }
            let proposer = g.rules.proposers.iter().any(|p| p.matches(name));
            if *name != g.delegate && !proposer {
                return Err(Reply::error(
                    422,
                    format!(
                        "key {key} is named {name}: neither the grant's delegate ({}) nor a \
                         proposer it allows",
                        g.delegate
                    ),
                ));
            }
            if let Some(o) = others.iter().find(|o| {
                o.grant.id != g.id && o.stands(now_ms) && o.keys.get(key).is_some_and(|n| n != name)
            }) {
                return Err(Reply::error(
                    409,
                    format!(
                        "key {key} acts as {} under grant {}: one key, one name",
                        o.keys[key], o.grant.id
                    ),
                ));
            }
        }
        if !keys.values().any(|n| *n == g.delegate) {
            return Err(Reply::error(
                422,
                format!(
                    "name the proposer key that approves as {}: a grant no key acts under \
                     approves nothing",
                    g.delegate
                ),
            ));
        }
        Ok(g)
    }

    /// What the owner's passkey binds for grant `g` and its `keys`.
    pub fn grant_binding(
        &self,
        person: &str,
        g: &Grant,
        keys: &BTreeMap<String, String>,
    ) -> (String, String) {
        let d = write_digest(
            GRANT_ACTION,
            person,
            &json!({"space": self.cfg.space, "grant": g.id}),
            &json!({"terms": terms(g), "keys": keys}),
            None,
        );
        (d.to_string(), purpose(GRANT_ACTION, &d))
    }

    /// [`GRANT_BEGIN`]: the grant asked for, as it would be kept, its card (what is allowed
    /// and, apart, what never is), and the passkey's options.
    pub(super) async fn grant_begin(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: BeginBody = parse(req.body)?;
        let g = if b.grant.get("preset").is_some() {
            let p: Preset = serde_json::from_value(b.grant)
                .map_err(|e| Reply::error(422, format!("the preset: {e}")))?;
            p.grant(env.now_ms).map_err(|p| refused(&p))?
        } else {
            serde_json::from_value::<Grant>(b.grant)
                .map_err(|e| Reply::error(422, format!("the grant: {e}")))?
        };
        let g = self.grant_asked(g, &b.keys, &s.person, env.now_ms).await?;
        let (binding, purpose) = self.grant_binding(&s.person, &g, &b.keys);
        let c = issue(env, &purpose);
        self.keep_challenge(&c).await.map_err(internal)?;
        let mine: Vec<String> = self
            .passkeys()
            .await
            .map_err(internal)?
            .into_iter()
            .filter(|k| k.credential.person == s.person)
            .map(|k| k.credential.id)
            .collect();
        Ok(Reply::json(
            200,
            json!({
                "ok": true,
                "lines": grants::lines(&g),
                "binding": binding,
                "options": request_options(&c, &self.rp.id, &mine),
                "grant": g,
                "keys": b.keys,
            }),
        ))
    }

    /// [`GRANT_FINISH`]: the assertion checked against the grant's terms and keys, worked out
    /// again; the grant kept (made, or renewed or widened with its uses taken kept).
    pub(super) async fn grant_finish(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: FinishBody = parse(req.body)?;
        let g = self
            .grant_asked(b.grant, &b.keys, &s.person, env.now_ms)
            .await?;
        let (binding, purpose) = self.grant_binding(&s.person, &g, &b.keys);
        let v = self
            .check_assertion(&b.assertion, &purpose, env.now_ms)
            .await
            .map_err(|e| Reply::error(403, e))?;
        if v.person != s.person {
            return Err(Reply::error(403, "another person's passkey"));
        }
        let key = grant_key(&g.id);
        let before = kept(self.state, &g.id).await.map_err(internal)?;
        let k = Kept {
            grant: g.clone(),
            keys: b.keys.clone(),
            made_by: v.person.clone(),
            credential: v.credential.clone(),
            made_ms: before.as_ref().map_or(env.now_ms, |k| k.made_ms),
            renewed_ms: before.as_ref().map(|_| env.now_ms),
            binding,
        };
        put_json(self.state, &key, &k).await.map_err(internal)?;
        self.audit(&g.id, &granted_record(&k, before.is_some(), env.now_ms))
            .await;
        Ok(Reply::json(
            200,
            json!({"ok": true, "id": g.id, "lines": grants::lines(&g), "renewed": before.is_some()}),
        ))
    }

    /// [`GRANT_REVOKE`]: revoked at once, signed in; every approval held under it ended now.
    pub(super) async fn grant_revoke(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: IdBody = parse(req.body)?;
        let now = env.now_ms;
        match kept(self.state, &b.id).await.map_err(internal)? {
            None => return Err(Reply::error(404, "no such grant")),
            // Revoking again changes nothing.
            Some(k) if k.grant.revoked_ms.is_some() => {
                return Ok(Reply::json(
                    200,
                    json!({"ok": true, "id": b.id, "revoked_ms": k.grant.revoked_ms, "ended": []}),
                ));
            }
            Some(_) => {}
        }
        let mut refusal = None;
        let k = update(self.state, &grant_key(&b.id), |k: &mut Kept| {
            if k.grant.revoked_ms.is_some() {
                return Ok(false);
            }
            match grants::revoke(&mut k.grant, &s.person, now) {
                Ok(()) => Ok(true),
                Err(p) => {
                    refusal = Some(p);
                    Ok(false)
                }
            }
        })
        .await
        .map_err(internal)?
        .ok_or_else(|| Reply::error(404, "no such grant"))?;
        if let Some(p) = refusal {
            return Err(Reply::error(403, p.to_string()));
        }
        self.audit(
            &b.id,
            &pigeon_approvals_audit::revoked(&b.id, &k.grant.delegate, &s.person, false, now),
        )
        .await;
        let mut ended = Vec::new();
        let current = self.current_now().await.map_err(internal)?;
        for p in self.proposals().await.map_err(internal)? {
            let under = p.status == Status::Approved
                && p.write
                    .as_ref()
                    .and_then(grant_of)
                    .is_some_and(|(g, _)| g == b.id);
            if !under {
                continue;
            }
            let mut changed = None;
            update(self.state, &at::proposal(&p.id), |q: &mut Proposal| {
                let Some(a) = q.write.as_mut() else {
                    return Ok(false);
                };
                if q.status != Status::Approved || a.state != State::Approved {
                    return Ok(false);
                }
                let before = a.clone();
                let Err(problems) = pigeon_approvals::executor::grants_stand(a, &current, now)
                else {
                    return Ok(false);
                };
                if let Some(f) = problems.iter().next() {
                    a.end(
                        State::Denied,
                        f.code.clone(),
                        f.message.clone(),
                        json!(f.data),
                    );
                }
                q.status = Status::Refused;
                changed = Some((before, a.clone()));
                Ok(true)
            })
            .await
            .map_err(internal)?;
            if let Some((before, after)) = changed {
                for r in pigeon_approvals_audit::records(Some(&before), &after, now) {
                    self.audit(&p.id, &r).await;
                }
                ended.push(p.id);
            }
        }
        Ok(Reply::json(
            200,
            json!({"ok": true, "id": b.id, "revoked_ms": k.grant.revoked_ms, "ended": ended}),
        ))
    }

    /// [`PROPOSAL_STOP`]: the owner, signed in, stops an approval a delegate made while it is
    /// held (`Approval::stop`): it never runs.
    pub(super) async fn proposal_stop(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: IdBody = parse(req.body)?;
        let now = env.now_ms;
        if b.id.is_empty() || !b.id.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(Reply::error(404, "no such proposal"));
        }
        let mut owner = Approver::owner(s.person.clone(), &SpaceRef::local(&self.cfg.space));
        owner.via = Via::Session;
        let mut refusal = None;
        let mut changed = None;
        update(self.state, &at::proposal(&b.id), |q: &mut Proposal| {
            let Some(a) = q.write.as_mut() else {
                refusal = Some(Reply::error(409, "not a write's proposal"));
                return Ok(false);
            };
            if q.status != Status::Approved {
                refusal = Some(Reply::error(
                    409,
                    "it is not held: there is nothing to stop",
                ));
                return Ok(false);
            }
            let before = a.clone();
            if let Err(p) = a.stop(&owner, &b.reason, now) {
                refusal = Some(Reply::error(409, p.to_string()));
                return Ok(false);
            }
            q.status = Status::Rejected;
            changed = Some((before, a.clone()));
            Ok(true)
        })
        .await
        .map_err(internal)?
        .ok_or_else(|| Reply::error(404, "no such proposal"))?;
        if let Some(r) = refusal {
            return Err(r);
        }
        if let Some((before, after)) = &changed {
            for r in pigeon_approvals_audit::records(Some(before), after, now) {
                self.audit(&b.id, &r).await;
            }
        }
        Ok(Reply::json(
            200,
            json!({"ok": true, "id": b.id, "stopped": true}),
        ))
    }

    /// A delegate's key approves proposal `id` for the owner under a grant
    /// ([`approve_delegated_path`]): the key must be the one the grant names as its delegate;
    /// `approvals.grants::check` decides; the approval is held, a use taken, the executor told.
    pub(super) async fn approve_delegated(
        &self,
        key: &str,
        id: &str,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: Delegated = parse(req.body)?;
        let now = env.now_ms;
        let k = kept(self.state, &b.grant)
            .await
            .map_err(internal)?
            .ok_or_else(|| Reply::error(404, "no such grant"))?;
        let name = k
            .keys
            .get(key)
            .filter(|n| **n == k.grant.delegate)
            .ok_or_else(|| {
                Reply::error(
                    403,
                    format!("this key is not grant {}'s delegate", k.grant.id),
                )
            })?
            .clone();
        let (p, _) = get_json::<S, Proposal>(self.state, &at::proposal(id))
            .await
            .map_err(internal)?
            .ok_or_else(|| Reply::error(404, "no such proposal"))?;
        if !p.open(now) {
            return Err(Reply::error(409, "the proposal no longer waits"));
        }
        let before = p
            .write
            .clone()
            .ok_or_else(|| Reply::error(409, "a delegate approves only a capability write"))?;
        let usage = self.usage(&k.grant, now, None).await.map_err(internal)?;
        let current = self.current_now().await.map_err(internal)?;
        let approver = grants::check(&k.grant, &name, &before, &current, &usage, &NoRules, now)
            .map_err(|p| Reply::error(403, p.to_string()))?;
        let mut after = before.clone();
        let digest = after.digest.to_string();
        after
            .decide(&approver, true, &digest, &b.reason, now)
            .map_err(|p| Reply::error(409, p.to_string()))?;
        if after.state != State::Approved {
            return Err(Reply::error(
                409,
                format!(
                    "it still waits for {}",
                    pigeon_policy::ApproverSet::of(after.missing()).words()
                ),
            ));
        }
        // The use first: an approval whose use was not taken never stands.
        let mut taken = None;
        update(
            self.state,
            &grant_key(&k.grant.id),
            |kk: &mut Kept| match grants::take(&mut kk.grant, &after.id, now) {
                Ok(()) => Ok(true),
                Err(p) => {
                    taken = Some(p);
                    Ok(false)
                }
            },
        )
        .await
        .map_err(internal)?;
        if let Some(p) = taken {
            return Err(Reply::error(403, p.to_string()));
        }
        let mut moved = false;
        let (want, kept_after) = (p.digest.clone(), after.clone());
        update(self.state, &at::proposal(id), |q: &mut Proposal| {
            if q.status != Status::Pending || q.digest != want || q.write.as_ref() != Some(&before)
            {
                return Ok(false);
            }
            q.write = Some(kept_after.clone());
            q.status = Status::Approved;
            moved = true;
            Ok(true)
        })
        .await
        .map_err(internal)?;
        if !moved {
            return Err(Reply::error(
                409,
                "the proposal changed while it was approved",
            ));
        }
        for r in pigeon_approvals_audit::records(Some(&before), &after, now) {
            self.audit(id, &r).await;
        }
        self.queued.borrow_mut().push(id.to_owned());
        let until = after.held_until_ms.unwrap_or(now);
        Ok(Reply::json(
            200,
            json!({
                "ok": true,
                "id": id,
                "approval": after.id,
                "by": name,
                "grant": k.grant.id,
                "held_until_ms": until,
                "runs_in_ms": until - now,
            }),
        ))
    }

    /// Checked again before a delegated approval runs, after its hold: each grant it was
    /// decided under still stands and still covers it, within today's limits without it
    /// (`approvals.grants::recheck`). The executor's claim checks the rest.
    pub(super) async fn recheck(
        &self,
        a: &Record,
        current: &Current,
        now_ms: i64,
    ) -> Result<(), Problems> {
        for d in a.delegated() {
            let Via::Grant(id) = &d.via else { continue };
            let Ok(Some(k)) = kept(self.state, id).await else {
                // Not kept: the claim refuses it (`approvals.core::executor::grants_stand`).
                continue;
            };
            let usage = self
                .usage(&k.grant, now_ms, Some(&a.id))
                .await
                .unwrap_or_default();
            grants::recheck(&k.grant, &d.by, a, current, &usage, now_ms)?;
        }
        Ok(())
    }

    /// The grants as JSON ([`GRANTS`]): for the owner and proposer keys.
    pub(super) async fn grants_reply(&self, now_ms: i64) -> Result<Reply, Reply> {
        let gs = self.grants().await.map_err(internal)?;
        Ok(Reply::json(
            200,
            json!({"ok": true, "grants": gs.iter().map(|k| summary(k, now_ms)).collect::<Vec<_>>()}),
        ))
    }

    /// Settings' Grants.
    pub(super) async fn grants_view(&self, now_ms: i64) -> Result<Reply, Reply> {
        let gs = self.grants().await.map_err(internal)?;
        let lines: Vec<Vec<String>> = gs.iter().map(|k| grants::lines(&k.grant)).collect();
        let views: Vec<_> = gs
            .iter()
            .zip(&lines)
            .map(|(k, l)| pigeon_web_console::host::grants::GrantView {
                id: &k.grant.id,
                delegate: &k.grant.delegate,
                lines: l,
                keys: k
                    .keys
                    .iter()
                    .map(|(a, b)| (a.as_str(), b.as_str()))
                    .collect(),
                expires_ms: k.grant.expires_ms,
                uses_left: k.grant.uses_left,
                revoked_ms: k.grant.revoked_ms,
                expired: now_ms >= k.grant.expires_ms,
            })
            .collect();
        let mut live = gs.iter().filter(|k| k.stands(now_ms)).count();
        let mut html = pigeon_web_console::host::grants::grants_section(&views, now_ms);
        // Read grants (`buckets.read`, plan.md Q), each with what it read today.
        let reads = self.read_grants(now_ms).await.map_err(internal)?;
        let read_lines: Vec<Vec<String>> = reads.iter().map(|g| g.grant.terms.lines()).collect();
        let read_views: Vec<_> = reads
            .iter()
            .zip(&read_lines)
            .map(|(g, l)| pigeon_web_console::host::grants::ReadGrantView {
                id: &g.grant.terms.grant,
                key: &g.grant.terms.key,
                lines: l,
                state: &g.state,
                ends_ms: g.grant.ends_ms,
                revoked_ms: g.grant.revoked_ms,
                revoked_by: g.grant.revoked_by.as_deref(),
                today: g.today.as_ref().map(|u| u.counts.words()),
            })
            .collect();
        live += reads.iter().filter(|g| g.state == "standing").count();
        html.push_str(&pigeon_web_console::host::grants::read_grants_html(
            &read_views,
            now_ms,
        ));
        Ok(pigeon_web_console::host::section(html, Some(live)))
    }
}

/// The audit record of a grant made, renewed or widened with the passkey: its id, delegate,
/// what it allows; never a key's hash.
pub fn granted_record(k: &Kept, renewed: bool, at_ms: i64) -> pigeon_approvals_audit::Record {
    use pigeon_approvals_audit::{Kind, Record};
    let g = &k.grant;
    let allows: Vec<String> = g.allow.iter().map(|a| a.address.to_string()).collect();
    let mut r = Record::new(
        Kind::Decision,
        at_ms,
        k.made_by.clone(),
        format!(
            "{} {} grant {}: {} may approve {} for you, until {}, {} use(s) left",
            k.made_by,
            if renewed {
                "renewed or widened"
            } else {
                "made"
            },
            g.id,
            g.delegate,
            allows.join(", "),
            pigeon_kit::env::format_time(g.expires_ms),
            g.uses_left
        ),
    );
    r.subjects = allows;
    r.by = Some(k.made_by.clone());
    r.approve = Some(true);
    r.via = Some(Via::Passkey);
    r.grant = Some(g.id.clone());
    r
}
