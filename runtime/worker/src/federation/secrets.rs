//! Secrets for a headless space, approved through federation (plan.md F2).
//!
//! A headless space has no page, so nothing there takes a passkey. Its command line proposes
//! a secret's hash and puts its value as on a console with a page (`console::secrets`, the
//! proposer key); its approvers approve the hash from their own console:
//!
//! ```text
//! approver's console (home-a)                         headless space (home-b)
//! reads web.console.secrets ──POST CALL─────────────▶ slots, the hashes waiting
//! passkey bound to {secret, space, id, slot, hash}
//! signs a pigeon-approval+jwt                          checks it as approve_in does, judged
//!   approval = the waiting id, digest = its binding ─▶ at its iat; marks the hash approved
//!                                                      the command line puts the value
//! ```
//!
//! The assertion's claims are `identity.oauth::approval`'s, unchanged. What tells a secret's
//! approval from a proposal's is the path it is posted to (`FEDERATION_SECRET`, never
//! `/approve`) and its digest (`host::secrets::approval_digest`, which names the space, the
//! slot and the hash): one taken at the other's path finds nothing it matches.
//!
//! Clearing a slot only narrows, so the approver's session is enough: their console signs a
//! refusal-shaped assertion (`approve` and `passkey` false; `approval` the slot, `digest`
//! `host::secrets::clear_digest`) and posts it to `FEDERATION_SECRET_CLEAR`; the space deletes
//! its Worker's secret on a token minted for that alone and audits it as the remote person.
//!
//! The value never comes here: not to the approver's console, nor in a record, an audit
//! record or a log line on either side.

use pigeon_approvals::Remote;
use pigeon_approvals::Via;
use pigeon_identity_oauth::approval;
use pigeon_identity_oauth::exchange::{self, SKEW_S};
use pigeon_kit::Env;
use pigeon_runtime_transport::Http;
use pigeon_spaces_federation::platform::{self, Incoming, rules_for};
use pigeon_web_console::host::secrets::{
    self as hs, FEDERATION_SECRET, FEDERATION_SECRET_CLEAR, REMOTE_SECRET_BEGIN,
    REMOTE_SECRET_CLEAR, REMOTE_SECRET_FINISH, RemoteSecret, RemoteSecretClear, RemoteSecretFinish,
    SecretApproval, SecretAssertion, SecretWaiting, approval_digest, clear_digest,
};
use pigeon_web_console::host::{SessionRecord, Who};
use serde_json::{Value, json};

use super::{Federated, Web, jti_of, refused, remember, seen};
use crate::console::{Console, Reply, Req};
use crate::store::{Store, get_json, update};

/// How long, at least, an approved secret waits for its value once the approval arrives: an
/// approval given while it was open, which arrives after it would have ended, still leaves the
/// command line time to put it.
pub const PUT_GRACE_MS: i64 = 2 * 60_000;

/// The `iat` of a JWT, in milliseconds, read once it has been checked.
fn iat_ms_of(jwt: &str) -> Option<i64> {
    use base64::Engine as _;
    let claims = jwt.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(claims)
        .ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    v.get("iat")?.as_i64()?.checked_mul(1000)
}

/// A refusal once the approver is known: said, as a 409.
fn conflict(why: impl Into<String>) -> Federated {
    Federated::Answer(Reply::error(409, why.into()))
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// An assertion another platform posted at one of the secrets' paths, checked as
    /// `approve_in` checks one: against the trust rows, its id seen once, for this space, its
    /// issuer one of the approvers. Until the approver is known, a refusal answers as a name
    /// never given.
    async fn secret_assertion(&self, req: &Req<'_>, env: &Env) -> Result<(Remote, i64), Federated> {
        let body: SecretAssertion =
            serde_json::from_slice(req.body).map_err(|e| refused(format!("the body: {e}")))?;
        let jti = jti_of(&body.assertion).ok_or_else(|| refused("not an assertion"))?;
        let record = &self.cfg.record;
        let incoming = Incoming {
            audience: self.audience(&body.assertion),
            seen: seen(self.state, &jti).await.map_err(refused)?,
        };
        let rules = rules_for(record, self.cfg.settings.federation);
        let (remote, v) =
            platform::approval_in(&body.assertion, record, &incoming, &rules, env.now_ms)
                .map_err(refused)?;
        remember(self.state, &v.jti).await.map_err(refused)?;
        if remote.target != record.id {
            return Err(refused(format!("a secret for {}", remote.target)));
        }
        if !self.cfg.settings.approves(&remote.space, &remote.platform) {
            return Err(refused(format!(
                "owner:{}@{} is not one of the approvers",
                remote.space, remote.platform
            )));
        }
        let iat_ms = iat_ms_of(&body.assertion).ok_or_else(|| refused("no iat"))?;
        Ok((remote, iat_ms))
    }

    /// An approver's approval of a secret waiting here ([`FEDERATION_SECRET`]): with their
    /// passkey, for the waiting id, its digest the one the hash's binding makes. Judged at the
    /// assertion's `iat`: the secret must have been waiting then, unapproved and unused.
    pub(super) async fn secret_in(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Federated> {
        let (remote, iat_ms) = self.secret_assertion(req, env).await?;
        if !remote.approve || !remote.passkey {
            return Err(conflict(
                "a secret is approved with the approver's passkey: nothing else is taken here",
            ));
        }
        let id = remote.approval.as_str();
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(conflict("no such secret waits"));
        }
        let key = hs::at::waiting(id);
        let w = get_json::<S, SecretWaiting>(self.state, &key)
            .await
            .map_err(refused)?
            .map(|(w, _)| w)
            .ok_or_else(|| conflict("no such secret waits"))?;
        // When the approver approved: never later than now, nor before it was proposed.
        let at = iat_ms.min(env.now_ms);
        if w.used || at >= w.expires_ms || at + SKEW_S * 1000 < w.created_ms {
            return Err(conflict("the secret no longer waits"));
        }
        if w.approved.is_some() {
            return Err(conflict("the secret is approved already"));
        }
        if approval_digest(&self.cfg.record.id, &w.capability, &w.slot, &w.hash) != remote.digest {
            return Err(conflict(
                "the secret is not the one approved: its digest differs",
            ));
        }
        self.slot_ok(&w.capability, &w.slot)
            .map_err(|p| conflict(p.to_string()))?;
        let person = format!("{}@{}", remote.person, remote.platform);
        let mut moved = false;
        update(self.state, &key, |q: &mut SecretWaiting| {
            if q.approved.is_some() || q.used || q.hash != w.hash {
                return Ok(false);
            }
            q.approved = Some(SecretApproval {
                person: person.clone(),
                credential: format!("remote:{}", remote.platform),
                at_ms: env.now_ms,
            });
            q.expires_ms = q.expires_ms.max(env.now_ms + PUT_GRACE_MS);
            moved = true;
            Ok(true)
        })
        .await
        .map_err(refused)?;
        if !moved {
            return Err(conflict("the secret changed while it was approved"));
        }
        let mut record = crate::console::secrets::secret_record(
            &w.capability,
            &w.slot,
            &w.by,
            &person,
            None,
            env.now_ms,
        );
        record.via = Some(Via::Remote {
            platform: remote.platform.clone(),
            passkey: true,
        });
        self.audit(&format!("secret-{}", w.id), &record).await;
        crate::log(&format!(
            "federation: secret {} ({} of {}) approved by {person}",
            w.id, w.slot, w.capability
        ));
        Ok(Reply::json(
            200,
            json!({"ok": true, "id": w.id, "status": "approved"}),
        ))
    }

    /// An approver clearing a slot here ([`FEDERATION_SECRET_CLEAR`]): signed in on their
    /// console (it only narrows), the slot one the record's selections name, its digest the
    /// clear's. The Worker's secret is deleted within this request and the clear audited as
    /// theirs.
    pub(super) async fn secret_clear_in(
        &self,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Federated> {
        let (remote, _) = self.secret_assertion(req, env).await?;
        if remote.approve {
            return Err(conflict("a clear approves nothing: it only narrows"));
        }
        let space = &self.cfg.record.id;
        let slot = self
            .slots()
            .into_iter()
            .find(|s| {
                s.name == remote.approval
                    && clear_digest(space, &s.capability, &s.name) == remote.digest
            })
            .ok_or_else(|| conflict("no such slot: its digest names none here"))?;
        self.secret_ready().map_err(Federated::Answer)?;
        let person = format!("{}@{}", remote.person, remote.platform);
        crate::log(&format!(
            "federation: secret {} of {} cleared by {person}",
            slot.name, slot.capability
        ));
        self.clear_slot(
            env,
            &slot.capability,
            &slot.name,
            &person,
            Via::Remote {
                platform: remote.platform.clone(),
                passkey: remote.passkey,
            },
        )
        .await
        .map_err(Federated::Answer)
    }

    /// **Secrets, out.** The owner approving a trusted space's waiting secret with their
    /// passkey here ([`REMOTE_SECRET_BEGIN`], [`REMOTE_SECRET_FINISH`]), or clearing one of its
    /// slots signed in ([`REMOTE_SECRET_CLEAR`]). The decision is signed with the trust key
    /// and sent there, which decides whether it counts. None when the path is not one of
    /// these or the request is not the owner's.
    pub async fn remote_secret<W: Web>(
        &self,
        who: &Who,
        req: &Req<'_>,
        web: &W,
        env: &Env,
    ) -> Option<Reply> {
        let path = req.bare();
        if ![
            REMOTE_SECRET_BEGIN,
            REMOTE_SECRET_FINISH,
            REMOTE_SECRET_CLEAR,
        ]
        .contains(&path)
        {
            return None;
        }
        let Who::Owner(session) = who else {
            return None;
        };
        if req.method != "POST" {
            return None;
        }
        if !self.same_origin(req) {
            return Some(Reply::error(403, "not from the console's origin"));
        }
        let r = if path == REMOTE_SECRET_CLEAR {
            self.remote_secret_clear(session, req, web, env).await
        } else {
            self.remote_secret_approve(session, path, req, web, env)
                .await
        };
        Some(r.unwrap_or_else(|r| r))
    }

    async fn remote_secret_approve<W: Web>(
        &self,
        session: &SessionRecord,
        path: &str,
        req: &Req<'_>,
        web: &W,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let (target, assertion): (RemoteSecret, Option<Value>) = if path == REMOTE_SECRET_FINISH {
            let f: RemoteSecretFinish = Reply::parse(req.body)?;
            (f.target, Some(f.assertion))
        } else {
            (Reply::parse(req.body)?, None)
        };
        let peer = self.accepted_peer(&target.platform, &target.space)?;
        let purpose = target.purpose(&session.person);
        if let Some(options) = self
            .owner_passkey(session, &purpose, assertion, env)
            .await?
        {
            return Ok(Reply::json(200, options));
        }
        let decision = approval::Decision {
            person: session.person.clone(),
            space: self.cfg.record.id.clone(),
            target: peer.space.clone(),
            approval: target.id.clone(),
            digest: target.digest(),
            approve: true,
            passkey: true,
        };
        let sent = self
            .send_secret_decision(web, env, &peer, FEDERATION_SECRET, &decision)
            .await?;
        crate::log(&format!(
            "federation: approved secret {} ({} of {}) on {}@{}: {}",
            target.id,
            target.slot,
            target.capability,
            peer.space,
            peer.platform,
            sent_word(&sent)
        ));
        answered(sent, &target.id, &peer.space)
    }

    async fn remote_secret_clear<W: Web>(
        &self,
        session: &SessionRecord,
        req: &Req<'_>,
        web: &W,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let target: RemoteSecretClear = Reply::parse(req.body)?;
        let peer = self.accepted_peer(&target.platform, &target.space)?;
        let decision = approval::Decision {
            person: session.person.clone(),
            space: self.cfg.record.id.clone(),
            target: peer.space.clone(),
            approval: target.slot.clone(),
            digest: target.digest(),
            approve: false,
            passkey: false,
        };
        let sent = self
            .send_secret_decision(web, env, &peer, FEDERATION_SECRET_CLEAR, &decision)
            .await?;
        crate::log(&format!(
            "federation: cleared secret {} of {} on {}@{}: {}",
            target.slot,
            target.capability,
            peer.space,
            peer.platform,
            sent_word(&sent)
        ));
        answered(sent, &target.slot, &peer.space)
    }

    /// `decision` signed with the trust key for `peer`'s platform and posted to `path` there.
    async fn send_secret_decision<W: Web>(
        &self,
        web: &W,
        env: &Env,
        peer: &pigeon_web_console::host::federation::Peer,
        path: &str,
        decision: &approval::Decision,
    ) -> Result<Result<(u16, Value), String>, Reply> {
        let record = &self.cfg.record;
        let rules = rules_for(record, self.cfg.settings.federation);
        let audience = platform::approval_out(record, &peer.platform, &rules)
            .map_err(|p| Reply::error(403, p.to_string()))?;
        let secret = self
            .trust_secret()
            .ok_or_else(|| Reply::error(409, "no trust key: run `pigeon apply` to make one"))?;
        let claims = approval::Claims::new(env, self.cfg.origin(), &audience, decision);
        let signed = exchange::public_key(&secret)
            .map(|public| pigeon_spaces::trust::key_id(&public))
            .and_then(|kid| approval::sign(&secret, &kid, &claims))
            .map_err(|p| Reply::error(500, format!("the trust key: {p}")))?;
        let origin = peer.origin.trim_end_matches('/');
        Ok(web
            .post_json(
                &format!("{origin}{path}"),
                None,
                &json!(SecretAssertion { assertion: signed }),
            )
            .await)
    }
}

fn sent_word(sent: &Result<(u16, Value), String>) -> String {
    match sent {
        Ok((s, _)) => s.to_string(),
        Err(e) => e.clone(),
    }
}

/// The other platform's answer, as the owner's console says it.
fn answered(sent: Result<(u16, Value), String>, id: &str, space: &str) -> Result<Reply, Reply> {
    match sent {
        Ok((200, v)) => Ok(Reply::json(
            200,
            json!({"ok": true, "id": id, "status": v.get("status").cloned().unwrap_or(Value::Null)}),
        )),
        Ok((status @ (409 | 422 | 502), v)) => Err(Reply::error(
            status,
            v.get("error")
                .and_then(Value::as_str)
                .unwrap_or("refused there"),
        )),
        Ok((status, _)) => Err(Reply::error(
            502,
            format!("refused there ({status}): is this space one of {space}'s approvers?"),
        )),
        Err(e) => Err(Reply::error(502, e)),
    }
}
