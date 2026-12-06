//! Federation across platforms in the Worker (plan.md, "Owned through federation", N7), for a
//! space with `federation = true`.
//!
//! **Reads, in** ([`Console::federation`]): another platform exchanges an assertion it signed
//! for a five-minute token at `POST /_pigeon/federation/token`
//! (`spaces.federation::platform::exchange`), and calls a shared read with it at `POST
//! /_pigeon/federation/call` (`permitted_in`, decided again on every call). The two reads are
//! `web.console`'s `proposals` and `account`, as [`proposals_view`] and [`account_view`] give
//! them: the forward address is never in either. Tokens are kept by hash under
//! `_pigeon/federation/tokens/` until they expire.
//!
//! **Seen ids.** An assertion another platform signs (a token exchange or an approval) is used
//! once, so its `jti` is kept until the assertion could no longer be in time, and
//! `identity.oauth`'s checks are given it as seen.
//!
//! Each id is one object, `_pigeon/federation/seen/<sha256 of the jti>`, in the host's state
//! bucket (the data bucket). Its write time is its age: [`clear`] deletes those past
//! [`SEEN_KEEP_MS`], which outlasts any assertion's lifetime and the clock skew allowed on
//! both sides. Seen-then-remembered is not atomic: two requests carrying the same assertion at
//! the same instant could both pass this check. What either could do is bounded elsewhere: an
//! approval fills its slot by a conditional write, so it counts once, and an exchanged token is
//! a read, scoped and short.

use pigeon_cloud_tokens::proposal::Proposal;
use pigeon_identity_oauth::exchange::{self, EXCHANGED_TTL_MS, Exchanged, MAX_LIFETIME_S, SKEW_S};
use pigeon_kit::{Address, Env};
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::console::Snapshot;
use pigeon_spaces_federation::platform::{self, Incoming, rules_for};
use pigeon_web_console::host::federation as fed;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use pigeon_cloud_tokens::proposal::{Approval, Status};
use pigeon_identity_oauth::approval;
use pigeon_identity_passkeys::{Assertion, issue, purpose, request_options, write_digest};
use pigeon_web_console::host::{SessionRecord, Who};

use crate::console::{Console, Reply, Req, bearer, internal};
use crate::keys;
use crate::store::{Store, get_json, put_json, update};

/// Where the seen ids are kept, under the host's prefix.
pub const SEEN: &str = "_pigeon/federation/seen/";

/// How long a seen id is kept: an assertion's longest life, the skew allowed before its `iat`
/// and after its `exp`, and as much again in hand.
pub const SEEN_KEEP_MS: i64 = 2 * (MAX_LIFETIME_S + 2 * SKEW_S) * 1000;

/// The object a `jti` is kept at: hashed, so any id the issuer chose is one key.
pub fn seen_key(jti: &str) -> String {
    format!("{SEEN}{}", hex::encode(Sha256::digest(jti.as_bytes())))
}

/// The ids among `[jti]` this Worker has seen and still keeps, as the checks take them.
pub async fn seen<S: Store>(store: &S, jti: &str) -> Result<Vec<String>, String> {
    Ok(if store.has(&seen_key(jti)).await? {
        vec![jti.to_owned()]
    } else {
        Vec::new()
    })
}

/// Keeps `jti` as seen: called once an assertion carrying it has been accepted.
pub async fn remember<S: Store>(store: &S, jti: &str) -> Result<(), String> {
    store
        .put(
            &seen_key(jti),
            b"{}".to_vec(),
            "application/json",
            Some("no-store"),
        )
        .await
}

/// Deletes the seen ids older than [`SEEN_KEEP_MS`] at `now_ms`.
pub async fn clear<S: Store>(store: &S, now_ms: i64) -> Result<(), String> {
    for l in store.list(SEEN).await? {
        if l.uploaded_ms + SEEN_KEEP_MS < now_ms {
            store.delete(&l.key).await?;
        }
    }
    Ok(())
}

/// The text that stands for a forward address in what is shared.
pub const ADDRESS: &str = "<forward address>";

/// `lines` with every address in `known` replaced by [`ADDRESS`].
fn redact(line: &str, known: &[String]) -> String {
    known
        .iter()
        .filter(|a| !a.is_empty())
        .fold(line.to_owned(), |l, a| l.replace(a.as_str(), ADDRESS))
}

/// The proposals as another platform's console reads them, newest first: what each would do
/// and where it is, never its inputs, who sent it or how it was approved. Any address in
/// `known` (the forward destinations) is replaced.
pub fn proposals_view(
    proposals: &[Proposal],
    known: &[String],
    approver: bool,
    now_ms: i64,
) -> Value {
    let one = |p: &Proposal| fed::SharedProposal {
        id: p.id.clone(),
        status: p.word(now_ms).to_owned(),
        created_ms: p.created_ms,
        expires_ms: p.expires_ms,
        digest: p.digest.clone(),
        lines: p.lines.iter().map(|l| redact(l, known)).collect(),
        kinds: p.kinds.clone(),
        notes: p.notes.iter().map(|l| redact(l, known)).collect(),
        approved_ms: p.approval.as_ref().map(|a| a.at_ms),
        outcome: p.outcome.as_ref().map(|o| fed::SharedOutcome {
            status: format!("{:?}", o.status),
            reason: o.reason.as_deref().map(|r| redact(r, known)),
            at_ms: o.at_ms,
        }),
    };
    json!(fed::SharedProposals {
        proposals: proposals.iter().map(one).collect(),
        approver,
    })
}

/// The executor's last read of the account as another platform's console reads it: names
/// only, and of the forward destinations only how many there are.
pub fn account_view(snapshot: Option<&Snapshot>) -> Value {
    let Some(s) = snapshot else {
        return json!({ "read_at_ms": null });
    };
    let a = &s.read.account;
    let mut ledger = s.read.ledger.clone();
    let destinations = ledger.destinations.len().max(a.destinations.len());
    ledger.destinations.clear();
    json!({
        "read_at_ms": s.read_at_ms,
        "workers": a.workers.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(),
        "buckets": a.buckets,
        "zones": a.zones.iter().map(|z| z.name.as_str()).collect::<Vec<_>>(),
        "ledger": ledger,
        "destinations": destinations,
    })
}

/// What the federation endpoints answer.
#[derive(Debug)]
pub enum Federated {
    /// A token, or a read's answer.
    Answer(Reply),
    /// Refused: answered exactly as the gate answers a name never given, so the web does not
    /// show which names are lent or federate. Why is logged here, never sent.
    AsTheGate(String),
}

/// A refusal: logged, answered as the gate.
fn refused(why: impl std::fmt::Display) -> Federated {
    Federated::AsTheGate(why.to_string())
}

/// Deletes the exchanged tokens past their life at `now_ms`.
pub async fn clear_tokens<S: Store>(store: &S, now_ms: i64) -> Result<(), String> {
    for l in store.list(fed::TOKENS).await? {
        if l.uploaded_ms + EXCHANGED_TTL_MS < now_ms {
            store.delete(&l.key).await?;
        }
    }
    Ok(())
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// The federation endpoints' answer, or none: the path is not one of them, or the space
    /// does not federate. Asked before who the request is from: a call carries its own token.
    pub async fn federation(&self, req: &Req<'_>, env: &Env) -> Option<Federated> {
        if !self.cfg.settings.federation || req.method != "POST" {
            return None;
        }
        let r = match req.bare() {
            fed::TOKEN => self.exchange_in(req, env).await,
            fed::CALL => self.call_in(req, env).await,
            fed::APPROVE => self.approve_in(req, env).await,
            _ => return None,
        };
        Some(match r {
            Ok(reply) => Federated::Answer(reply),
            Err(f) => {
                if let Federated::AsTheGate(why) = &f {
                    crate::log(&format!("federation: refused {}: {why}", req.bare()));
                }
                f
            }
        })
    }

    /// The addresses never shared: the Worker's forward destination and the ones the
    /// executor last saw.
    async fn known_addresses(&self, snapshot: Option<&Snapshot>) -> Vec<String> {
        let mut out: Vec<String> = self.cfg.forward_to.iter().cloned().collect();
        if let Some(s) = snapshot {
            out.extend(s.read.ledger.destinations.iter().cloned());
            out.extend(s.read.account.destinations.iter().map(|d| d.email.clone()));
        }
        out
    }

    async fn snapshot(&self) -> Result<Option<Snapshot>, Federated> {
        Ok(get_json::<S, Snapshot>(self.state, keys::SNAPSHOT)
            .await
            .map_err(refused)?
            .map(|(s, _)| s))
    }

    async fn exchange_in(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Federated> {
        let request: exchange::Request =
            serde_json::from_slice(req.body).map_err(|e| refused(format!("the body: {e}")))?;
        let jti = exchange::read(&request.subject_token)
            .map_err(refused)?
            .claims
            .jti;
        let record = &self.cfg.record;
        let incoming = Incoming {
            audience: self.cfg.origin().to_owned(),
            seen: seen(self.state, &jti).await.map_err(refused)?,
        };
        let rules = rules_for(record, self.cfg.settings.federation);
        let v = platform::exchange(&request, record, record, &incoming, &rules, env.now_ms)
            .map_err(refused)?;
        remember(self.state, &v.jti).await.map_err(refused)?;
        let (kept, answer) = exchange::issue(env, &v);
        put_json(self.state, &fed::token_key(&kept.hash), &kept)
            .await
            .map_err(refused)?;
        crate::log(&format!(
            "federation: a token for {}@{} ({}), {}",
            v.space,
            v.platform,
            v.subject,
            v.scope.join(" ")
        ));
        Ok(Reply::json(200, answer))
    }

    /// A decision another platform's owner made on a proposal waiting here: the assertion
    /// checked against the trust rows (`approval_in`), its id seen once, the approver one the
    /// settings name, the proposal open and its digest the one approved. Until the approver
    /// is known, a refusal answers as the gate; after, it says why.
    async fn approve_in(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Federated> {
        let body: fed::Approve =
            serde_json::from_slice(req.body).map_err(|e| refused(format!("the body: {e}")))?;
        let jti = jti_of(&body.assertion).ok_or_else(|| refused("not an assertion"))?;
        let record = &self.cfg.record;
        let incoming = Incoming {
            audience: self.cfg.origin().to_owned(),
            seen: seen(self.state, &jti).await.map_err(refused)?,
        };
        let rules = rules_for(record, self.cfg.settings.federation);
        let (remote, v) =
            platform::approval_in(&body.assertion, record, &incoming, &rules, env.now_ms)
                .map_err(refused)?;
        remember(self.state, &v.jti).await.map_err(refused)?;
        if remote.target != record.id {
            return Err(refused(format!("a decision for {}", remote.target)));
        }
        if !self.cfg.settings.approves(&remote.space, &remote.platform) {
            return Err(refused(format!(
                "owner:{}@{} is not one of the approvers",
                remote.space, remote.platform
            )));
        }
        let conflict = |why: &str| Federated::Answer(Reply::error(409, why));
        let id = remote.approval.as_str();
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(conflict("no such proposal"));
        }
        let key = crate::console::at::proposal(id);
        let p = get_json::<S, Proposal>(self.state, &key)
            .await
            .map_err(refused)?
            .map(|(p, _)| p)
            .ok_or_else(|| conflict("no such proposal"))?;
        if !p.open(env.now_ms) {
            return Err(conflict("the proposal no longer waits"));
        }
        if p.digest != remote.digest {
            return Err(conflict(
                "the proposal is not the one approved: its digest differs",
            ));
        }
        let person = format!("{}@{}", remote.person, remote.platform);
        let binding = self.binding(&person, &p).0;
        let digest = p.digest.clone();
        let mut moved = false;
        update(self.state, &key, |q: &mut Proposal| {
            if q.status != Status::Pending || q.digest != digest {
                return Ok(false);
            }
            if remote.approve {
                q.status = Status::Approved;
                q.approval = Some(Approval {
                    person: person.clone(),
                    credential: format!("remote:{}", remote.platform),
                    at_ms: env.now_ms,
                    binding: binding.clone(),
                });
            } else {
                q.status = Status::Rejected;
            }
            moved = true;
            Ok(true)
        })
        .await
        .map_err(refused)?;
        if !moved {
            return Err(conflict("the proposal changed while it was decided"));
        }
        self.audit(
            &p.id,
            &crate::console::proposals::decision_record(&p, &person, remote.approve, env.now_ms),
        )
        .await;
        crate::log(&format!(
            "federation: proposal {} {} by {person}",
            p.id,
            if remote.approve {
                "approved"
            } else {
                "rejected"
            }
        ));
        if remote.approve {
            self.queued.borrow_mut().push(p.id.clone());
        }
        Ok(Reply::json(
            200,
            json!({
                "ok": true,
                "id": p.id,
                "status": if remote.approve { "approved, queued" } else { "rejected" },
            }),
        ))
    }

    async fn call_in(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Federated> {
        let token = bearer(req.authorization).ok_or_else(|| refused("no token"))?;
        let key = fed::token_key(&pigeon_identity_oauth::server::hash(token));
        let kept: Exchanged = get_json::<S, Exchanged>(self.state, &key)
            .await
            .map_err(refused)?
            .map(|(t, _)| t)
            .ok_or_else(|| refused("the token is unknown or expired"))?;
        let call: fed::Call =
            serde_json::from_slice(req.body).map_err(|e| refused(format!("the body: {e}")))?;
        let tool = fed::shared(&call.tool)
            .ok_or_else(|| refused(format!("{} is not a read this space shares", call.tool)))?;
        let record = &self.cfg.record;
        let declaration = pigeon_web_console::declaration();
        let spec = fed::spec(&declaration, tool)
            .ok_or_else(|| refused(format!("{tool} is not declared")))?;
        let address = Address::new(record.id.clone(), pigeon_web_console::NAME, tool);
        let rules = rules_for(record, self.cfg.settings.federation);
        platform::permitted_in(&address, &kept, record, record, &spec, &rules, env.now_ms)
            .map_err(refused)?;
        let snapshot = self.snapshot().await?;
        let body = if tool == fed::PROPOSALS {
            let known = self.known_addresses(snapshot.as_ref()).await;
            let proposals = self.proposals().await.map_err(refused)?;
            let approver = self.cfg.settings.approves(&kept.space, &kept.platform);
            proposals_view(&proposals, &known, approver, env.now_ms)
        } else {
            account_view(snapshot.as_ref())
        };
        Ok(Reply::json(200, body))
    }
}

/// HTTPS to another platform's federation endpoints: a JSON body, an optional bearer token,
/// and the status and JSON body answered.
#[allow(async_fn_in_trait)]
pub trait Web {
    async fn post_json(
        &self,
        url: &str,
        bearer: Option<&str>,
        body: &Value,
    ) -> Result<(u16, Value), String>;
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// **Reads, out.** What the owner's console reads from each space of another platform it
    /// accepts (`[[accept]]` for the owner through the console): for each, one assertion signed
    /// with the trust key for the reads allowed here, exchanged for a token there, and each read
    /// called with it. Nothing when the space does not federate or has no trust key.
    pub async fn peer_reads<W: Web>(&self, web: &W, env: &Env) -> Vec<fed::PeerRead> {
        let record = &self.cfg.record;
        if !self.cfg.settings.federation {
            return Vec::new();
        }
        let peers = fed::peers(record);
        if peers.is_empty() {
            return Vec::new();
        }
        let Some(secret) = self.trust_secret() else {
            return peers
                .iter()
                .map(|p| {
                    let mut r = fed::PeerRead::new(p);
                    r.errors
                        .push("no trust key: run `pigeon apply` to make one".into());
                    r
                })
                .collect();
        };
        let mut out = Vec::new();
        for (i, peer) in peers.iter().enumerate() {
            // Each assertion its own id.
            let env = Env {
                now_ms: env.now_ms,
                entropy: Sha256::new()
                    .chain_update(env.entropy)
                    .chain_update((i as u64).to_be_bytes())
                    .finalize()
                    .into(),
            };
            out.push(self.peer_read(web, &env, &secret, peer).await);
        }
        out
    }

    /// The trust key's secret half, decoded.
    fn trust_secret(&self) -> Option<Vec<u8>> {
        use base64::Engine as _;
        let k = self.trust_key.as_deref()?;
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(k.trim())
            .ok()
    }

    async fn peer_read<W: Web>(
        &self,
        web: &W,
        env: &Env,
        secret: &[u8],
        peer: &fed::Peer,
    ) -> fed::PeerRead {
        let record = &self.cfg.record;
        let rules = rules_for(record, self.cfg.settings.federation);
        let mut read = fed::PeerRead::new(peer);
        let mut allowed: Vec<(&str, platform::Outbound)> = Vec::new();
        for tool in &peer.tools {
            match platform::permitted_out(
                &peer.address(tool),
                &fed::caller(),
                record,
                record,
                &fed::owner_access(&record.id),
                &rules,
            ) {
                Ok(o) => allowed.push((tool.as_str(), o)),
                Err(p) => read.errors.push(format!("{tool}: {p}")),
            }
        }
        let Some((_, first)) = allowed.first() else {
            return read;
        };
        let tools: Vec<String> = allowed.iter().map(|(_, o)| o.tool.clone()).collect();
        let claims = exchange::Claims::new(
            env,
            self.cfg.origin(),
            &first.audience,
            &first.person,
            &first.app,
            &first.source,
            &first.target,
            &tools,
        );
        let signed = exchange::public_key(secret)
            .map(|public| pigeon_spaces::trust::key_id(&public))
            .and_then(|kid| exchange::sign(secret, &kid, &claims));
        let assertion = match signed {
            Ok(a) => a,
            Err(p) => {
                read.errors.push(format!("the trust key: {p}"));
                return read;
            }
        };
        let request = exchange::Request {
            subject_token: assertion,
            subject_token_type: exchange::JWT_TYPE.into(),
            audience: Some(first.audience.clone()),
            scope: None,
            requested_token_type: None,
        };
        let origin = peer.origin.trim_end_matches('/');
        let token = match web
            .post_json(&format!("{origin}{}", fed::TOKEN), None, &json!(request))
            .await
        {
            Ok((200, v)) => match v.get("access_token").and_then(Value::as_str) {
                Some(t) => t.to_owned(),
                None => {
                    read.errors.push("the exchange answered no token".into());
                    return read;
                }
            },
            Ok((status, _)) => {
                read.errors
                    .push(format!("the exchange was refused ({status}): is this space trusted there and shared with?"));
                return read;
            }
            Err(e) => {
                read.errors.push(format!("the exchange: {e}"));
                return read;
            }
        };
        for (tool, o) in &allowed {
            let r = web
                .post_json(
                    &format!("{origin}{}", fed::CALL),
                    Some(&token),
                    &json!(fed::Call {
                        tool: o.tool.clone()
                    }),
                )
                .await;
            match r {
                Ok((200, v)) if *tool == fed::PROPOSALS => {
                    match serde_json::from_value::<fed::SharedProposals>(v) {
                        Ok(p) => {
                            read.proposals = Some(p.proposals);
                            read.approver = p.approver;
                        }
                        Err(e) => read.errors.push(format!("{tool}: {e}")),
                    }
                }
                Ok((200, v)) => read.account = Some(v),
                Ok((status, _)) => read.errors.push(format!(
                    "{tool} was refused ({status}): is it still shared?"
                )),
                Err(e) => read.errors.push(format!("{tool}: {e}")),
            }
        }
        read
    }
}

/// The `jti` of a JWT, read before it is checked: what the seen ids are asked for.
fn jti_of(jwt: &str) -> Option<String> {
    use base64::Engine as _;
    let claims = jwt.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(claims)
        .ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    Some(v.get("jti")?.as_str()?.to_owned())
}

/// What the owner's passkey binds when they approve a proposal waiting on another platform:
/// the person, that platform, space and proposal, and the plan's digest.
pub fn remote_binding(person: &str, t: &fed::RemoteTarget) -> String {
    let d = write_digest(
        "approve-remote",
        person,
        &json!({"platform": t.platform, "space": t.space, "proposal": t.id}),
        &json!({"plan": t.digest}),
        None,
    );
    purpose("approve-remote", &d)
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// **Approvals, out.** The owner deciding on a trusted space's proposal from this console:
    /// approving takes their passkey here ([`fed::REMOTE_BEGIN`], [`fed::REMOTE_FINISH`]),
    /// refusing only their session ([`fed::REMOTE_REJECT`]). The decision is signed with the
    /// trust key and sent to the other platform, which decides whether it counts. None when
    /// the path is not one of these or the request is not the owner's.
    pub async fn remote_decision<W: Web>(
        &self,
        who: &Who,
        req: &Req<'_>,
        web: &W,
        env: &Env,
    ) -> Option<Reply> {
        let path = req.bare();
        if ![fed::REMOTE_BEGIN, fed::REMOTE_FINISH, fed::REMOTE_REJECT].contains(&path) {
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
        Some(
            self.remote_route(session, path, req, web, env)
                .await
                .unwrap_or_else(|r| r),
        )
    }

    async fn remote_route<W: Web>(
        &self,
        session: &SessionRecord,
        path: &str,
        req: &Req<'_>,
        web: &W,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let (target, assertion): (fed::RemoteTarget, Option<Value>) = if path == fed::REMOTE_FINISH
        {
            let f: fed::RemoteFinish = Reply::parse(req.body)?;
            (f.target, Some(f.assertion))
        } else {
            (Reply::parse(req.body)?, None)
        };
        let record = &self.cfg.record;
        let peer = fed::peers(record)
            .into_iter()
            .find(|p| p.platform.eq_ignore_ascii_case(&target.platform) && p.space == target.space)
            .ok_or_else(|| Reply::error(404, "not a space this one accepts"))?;
        let rules = rules_for(record, self.cfg.settings.federation);
        let audience = platform::approval_out(record, &peer.platform, &rules)
            .map_err(|p| Reply::error(403, p.to_string()))?;
        let purpose = remote_binding(&session.person, &target);
        let approve = match (path, assertion) {
            (fed::REMOTE_BEGIN, _) => {
                let c = issue(env, &purpose);
                self.keep_challenge(&c).await.map_err(internal)?;
                let mine: Vec<String> = self
                    .passkeys()
                    .await
                    .map_err(internal)?
                    .into_iter()
                    .filter(|k| k.credential.person == session.person)
                    .map(|k| k.credential.id)
                    .collect();
                return Ok(Reply::json(
                    200,
                    request_options(&c, &self.cfg.rp.id, &mine),
                ));
            }
            (_, Some(a)) => {
                let a: Assertion = serde_json::from_value(a)
                    .map_err(|e| Reply::error(400, format!("the assertion: {e}")))?;
                let v = self
                    .check_assertion(&a, &purpose, env.now_ms)
                    .await
                    .map_err(|e| Reply::error(403, e))?;
                if v.person != session.person {
                    return Err(Reply::error(403, "another person's passkey"));
                }
                true
            }
            _ => false,
        };
        let secret = self
            .trust_secret()
            .ok_or_else(|| Reply::error(409, "no trust key: run `pigeon apply` to make one"))?;
        let decision = approval::Decision {
            person: session.person.clone(),
            space: record.id.clone(),
            target: peer.space.clone(),
            approval: target.id.clone(),
            digest: target.digest.clone(),
            approve,
            passkey: approve,
        };
        let claims = approval::Claims::new(env, self.cfg.origin(), &audience, &decision);
        let signed = exchange::public_key(&secret)
            .map(|public| pigeon_spaces::trust::key_id(&public))
            .and_then(|kid| approval::sign(&secret, &kid, &claims))
            .map_err(|p| Reply::error(500, format!("the trust key: {p}")))?;
        let origin = peer.origin.trim_end_matches('/');
        let sent = web
            .post_json(
                &format!("{origin}{}", fed::APPROVE),
                None,
                &json!(fed::Approve { assertion: signed }),
            )
            .await;
        crate::log(&format!(
            "federation: {} proposal {} on {}@{}: {}",
            if approve { "approved" } else { "rejected" },
            target.id,
            peer.space,
            peer.platform,
            match &sent {
                Ok((s, _)) => s.to_string(),
                Err(e) => e.clone(),
            }
        ));
        match sent {
            Ok((200, v)) => Ok(Reply::json(
                200,
                json!({"ok": true, "id": target.id, "status": v.get("status").cloned().unwrap_or(Value::Null)}),
            )),
            Ok((409, v)) => Err(Reply::error(
                409,
                v.get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("refused there"),
            )),
            Ok((status, _)) => Err(Reply::error(
                502,
                format!(
                    "refused there ({status}): is this space one of {}'s approvers?",
                    peer.space
                ),
            )),
            Err(e) => Err(Reply::error(502, e)),
        }
    }
}

#[cfg(test)]
mod pair;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::store::memory::Memory;

    #[test]
    fn an_id_is_seen_once_remembered_until_it_is_cleared() {
        pollster::block_on(async {
            let m = Memory::default();
            *m.now_ms.borrow_mut() = 1_000;
            assert!(seen(&m, "jti-1").await.unwrap().is_empty());
            remember(&m, "jti-1").await.unwrap();
            assert_eq!(seen(&m, "jti-1").await.unwrap(), vec!["jti-1".to_owned()]);
            assert!(seen(&m, "jti-2").await.unwrap().is_empty());
            // Kept while an assertion with it could still be in time.
            clear(&m, 1_000 + SEEN_KEEP_MS).await.unwrap();
            assert_eq!(seen(&m, "jti-1").await.unwrap().len(), 1);
            // Gone after.
            clear(&m, 1_001 + SEEN_KEEP_MS).await.unwrap();
            assert!(seen(&m, "jti-1").await.unwrap().is_empty());
        });
    }

    #[test]
    fn an_id_is_kept_under_its_hash_and_longer_than_any_assertion_lives() {
        let k = seen_key("../odd id/");
        assert!(k.starts_with(SEEN));
        assert_eq!(k.len(), SEEN.len() + 64);
        const { assert!(SEEN_KEEP_MS > (MAX_LIFETIME_S + 2 * SKEW_S) * 1000) };
    }
}
