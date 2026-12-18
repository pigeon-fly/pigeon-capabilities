//! Federation across platforms in the Worker (plan.md, "Owned through federation", N7), for a
//! space with `federation = true`.
//!
//! **Reads, in** ([`Console::federation`]): another platform exchanges an assertion it signed
//! for a five-minute token at `POST /_pigeon/federation/token`
//! (`spaces.federation::platform::exchange`), and calls a shared read with it at `POST
//! /_pigeon/federation/call` (`permitted_in`, decided again on every call). The reads are
//! `web.console`'s `proposals` and `account`, as [`proposals_view`] and [`account_view`] give
//! them (the forward address is never in either), `proposers`, the keys by id only, and
//! `secrets`, the slots and the hashes waiting, never a value, and `imports`, the latest runs
//! by state and counts alone. Tokens are kept by hash under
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
//!
//! **Proposer keys, in and out.** An approver on another platform (one the host's `approvers`
//! name) issues or revokes a proposer key here by its hash: its console signs an
//! `identity.oauth::proposer` assertion after its owner's passkey and posts it to
//! [`fed::PROPOSER`] ([`Console::federation`]); the record is kept by the hash, at most
//! [`MAX_PROPOSERS`] live at once, and the decision kept in the audit bucket. The same console
//! sends them ([`Console::remote_decision`], [`fed::REMOTE_PROPOSER_BEGIN`] and
//! [`fed::REMOTE_PROPOSER_FINISH`]), and reads a space's keys by id ([`fed::PROPOSERS`]).
//!
//! **Secrets, in and out** ([`secrets`], plan.md F2): a headless space shares its secret slots
//! and the hashes waiting (`web.console.secrets`); an approver approves a hash with their
//! passkey and posts an approval assertion to its own path, or clears a slot signed in.
//!
//! **Runs, in and out** ([`runs`], plan.md F3): a space shares its latest runs
//! (`web.console.imports`); an approver stops or abandons one signed in, or proposes a start
//! or a restart there, each a signed call to its own path under `/_pigeon/federation/run/`.

use futures_util::stream::{self, StreamExt as _};
use pigeon_cloud_tokens::proposal::Proposal;
use pigeon_identity_oauth::exchange::{self, EXCHANGED_TTL_MS, Exchanged, MAX_LIFETIME_S, SKEW_S};
use pigeon_kit::{Address, Env};
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::console::Snapshot;
use pigeon_spaces_federation::platform::{self, Incoming, rules_for};
use pigeon_web_console::host::federation as fed;
use pigeon_web_console::host::imports::shared::{RunCall, SharedRuns};
use pigeon_web_console::host::secrets as hs;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use pigeon_cloud_tokens::proposal::{Approval, Status};
use pigeon_identity_oauth::{approval, proposer};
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

/// How many proposer keys may be live (not revoked, not expired) at once: an issue past it is
/// refused until one is revoked or ends.
pub const MAX_PROPOSERS: usize = 8;

/// The text that stands for a forward address in what is shared.
pub const ADDRESS: &str = "<forward address>";

/// `lines` with every address in `known` replaced by [`ADDRESS`].
fn redact(line: &str, known: &[String]) -> String {
    known
        .iter()
        .filter(|a| !a.is_empty())
        .fold(line.to_owned(), |l, a| l.replace(a.as_str(), ADDRESS))
}

/// The proposals as another platform's console reads them, newest first: what each would do,
/// where it is and, for one a proposer key filed, which key (its label in `labels` and its id,
/// plan.md I3: an agent's told apart); never its inputs, how it was approved, or any other
/// proposer's name. Any address in `known` (the forward destinations) is replaced.
pub fn proposals_view(
    proposals: &[Proposal],
    known: &[String],
    labels: &std::collections::BTreeMap<String, String>,
    approver: bool,
    now_ms: i64,
) -> Value {
    let one = |p: &Proposal| fed::SharedProposal {
        id: p.id.clone(),
        by: pigeon_web_console::host::is_proposer_id(&p.by).then(|| {
            let label = labels.get(&p.by).map(String::as_str);
            redact(
                &pigeon_web_console::host::proposer_words(&p.by, label),
                known,
            )
        }),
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
        write: p.write_tool(),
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
    /// Refused: answered with the one refusal (`web.routes::gate::refused_page`, an empty
    /// 404), exactly as a name never given, so the web does not
    /// show which names are lent or federate. Why is logged here, never sent.
    Refused(String),
}

/// A refusal: logged, answered as a name never given.
fn refused(why: impl std::fmt::Display) -> Federated {
    Federated::Refused(why.to_string())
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
            fed::PROPOSER => self.proposer_in(req, env).await,
            hs::FEDERATION_SECRET => self.secret_in(req, env).await,
            hs::FEDERATION_SECRET_CLEAR => self.secret_clear_in(req, env).await,
            path => match RunCall::at(path) {
                Some(call) => self.run_in(call, req, env).await,
                None => return None,
            },
        };
        Some(match r {
            Ok(reply) => Federated::Answer(reply),
            Err(f) => {
                if let Federated::Refused(why) = &f {
                    crate::log(&format!("federation: refused {}: {why}", req.bare()));
                }
                f
            }
        })
    }

    /// The audience an incoming assertion must name: the one it names, when that is one of the
    /// console names' origins (the issuer, or an alias peers pin, plan.md L4); else the issuer,
    /// which it then fails to match.
    pub(crate) fn audience(&self, jwt: &str) -> String {
        match aud_of(jwt) {
            Some(a) if self.cfg.answers_to(&a) => a,
            _ => self.cfg.origin().to_owned(),
        }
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
            audience: self.audience(&request.subject_token),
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
    /// is known, a refusal answers as a name never given; after, it says why.
    ///
    /// **When it is judged** (plan.md F1, settled): at the moment the approver decided, not
    /// when it arrives ([`decided_at`]: the assertion's `iat`, which its checks bound to the
    /// last [`MAX_LIFETIME_S`] and never past now). The proposal, and a write's approval
    /// record, must have been open then; the assertion must still be in time now and its
    /// `jti` unseen. A proposal that expired while its approval was in flight is approved, and
    /// the executor takes it as one approved here. The same holds for a host plan's.
    ///
    /// **A capability write** (plan.md F1): its approval record is decided by the approver
    /// (`Approval::decide_remote`, for the write approval's digest, filling their slot, which
    /// stands in for the owner's), then queued as a local approval is; the executor claims it
    /// once (`executor::claim_through`).
    async fn approve_in(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Federated> {
        let body: fed::Approve =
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
        // Judged when it was decided: never before the proposal was made (within the skew
        // allowed), and the proposal still open then.
        let decided = decided_at(&body.assertion, env.now_ms)
            .ok_or_else(|| refused("the assertion has no time"))?;
        if decided + SKEW_S * 1000 < p.created_ms {
            return Err(conflict("the decision is older than the proposal"));
        }
        let at_ms = decided.max(p.created_ms);
        if !p.open(at_ms) {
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
        // A write's approval record is decided by the approver, as the owner of their space
        // there (`Party::Owner(<space>@<platform>)`), for this approval's id.
        let decision = pigeon_approvals::Remote {
            platform: remote.platform.to_ascii_lowercase(),
            ..remote.clone()
        };
        let mut moved = false;
        let mut why_not = None;
        update(self.state, &key, |q: &mut Proposal| {
            if q.status != Status::Pending || q.digest != digest {
                return Ok(false);
            }
            if let Some(a) = q.write.as_mut() {
                let decision = pigeon_approvals::Remote {
                    approval: a.id.clone(),
                    ..decision.clone()
                };
                let decided = a.decide_remote(&decision, "", at_ms);
                // A refusal only narrows: it stands even when the record cannot take it.
                if remote.approve {
                    if let Err(e) = decided {
                        why_not = Some(e.to_string());
                        return Ok(false);
                    }
                    if a.state != pigeon_approvals::State::Approved {
                        why_not = Some(format!(
                            "it still waits for {}",
                            pigeon_policy::ApproverSet::of(a.missing()).words()
                        ));
                        return Ok(false);
                    }
                }
            }
            if remote.approve {
                q.status = Status::Approved;
                q.approval = Some(Approval {
                    person: person.clone(),
                    credential: format!("remote:{}", remote.platform),
                    at_ms,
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
        if let Some(e) = why_not {
            return Err(conflict(&format!("not approved: {e}")));
        }
        if !moved {
            return Err(conflict("the proposal changed while it was decided"));
        }
        let proposer = self.by_words(std::slice::from_ref(&p)).await.concat();
        self.audit(
            &p.id,
            &crate::console::proposals::decision_record(
                &p,
                &proposer,
                &person,
                remote.approve,
                env.now_ms,
            ),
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

    /// A proposer key another platform's owner issued or revoked for this space: the
    /// assertion checked against the trust rows (`proposer_in`), its id seen once, the owner
    /// one of the approvers. An issue is kept by the key's hash (a hash kept already, or
    /// [`MAX_PROPOSERS`] live, is refused); a revocation marks the one key its id names. Until
    /// the approver is known, a refusal answers as a name never given; after, it says why.
    async fn proposer_in(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Federated> {
        let body: fed::Proposer =
            serde_json::from_slice(req.body).map_err(|e| refused(format!("the body: {e}")))?;
        let jti = jti_of(&body.assertion).ok_or_else(|| refused("not an assertion"))?;
        let record = &self.cfg.record;
        let incoming = Incoming {
            audience: self.audience(&body.assertion),
            seen: seen(self.state, &jti).await.map_err(refused)?,
        };
        let rules = rules_for(record, self.cfg.settings.federation);
        let v = platform::proposer_in(&body.assertion, record, &incoming, &rules, env.now_ms)
            .map_err(refused)?;
        remember(self.state, &v.jti).await.map_err(refused)?;
        if v.target != record.id {
            return Err(refused(format!("a proposer key for {}", v.target)));
        }
        if !self.cfg.settings.approves(&v.space, &v.platform) {
            return Err(refused(format!(
                "owner:{}@{} is not one of the approvers",
                v.space, v.platform
            )));
        }
        let conflict = |why: &str| Federated::Answer(Reply::error(409, why));
        let kept = self.proposers_kept().await.map_err(refused)?;
        let status = match fed::proposer_record(&v, env.now_ms) {
            Some(p) => {
                if kept.iter().any(|(h, _)| *h == v.key_hash) {
                    return Err(conflict("that proposer key is kept here already"));
                }
                let live = kept
                    .iter()
                    .filter(|(_, p)| !p.revoked && p.expires_ms > env.now_ms)
                    .count();
                if live >= MAX_PROPOSERS {
                    return Err(conflict(&format!(
                        "{MAX_PROPOSERS} proposer keys are live here: revoke one first"
                    )));
                }
                put_json(self.state, &crate::console::at::proposer(&v.key_hash), &p)
                    .await
                    .map_err(refused)?;
                "added"
            }
            None => {
                let h = fed::revoked_hash(kept.iter().map(|(h, _)| h.as_str()), v.id())
                    .map_err(|p| conflict(&p.to_string()))?;
                update(
                    self.state,
                    &crate::console::at::proposer(h),
                    |p: &mut pigeon_web_console::host::Proposer| {
                        if p.revoked {
                            return Ok(false);
                        }
                        p.revoked = true;
                        Ok(true)
                    },
                )
                .await
                .map_err(refused)?;
                "revoked"
            }
        };
        let person = format!("{}@{}", v.person, v.platform);
        self.audit(
            &format!("proposer-{}-{status}", v.id()),
            &proposer_audit(&v, &person, env.now_ms),
        )
        .await;
        crate::log(&format!(
            "federation: proposer key {} {status} by {person}",
            v.id()
        ));
        Ok(Reply::json(
            200,
            json!({"ok": true, "id": v.id(), "status": status}),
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
        if pigeon_spaces_federation::shared_read(&call.tool)
            == Some(pigeon_spaces_federation::DELEGATIONS)
        {
            return self.delegations_in(&kept, env);
        }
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
        let body = match tool {
            fed::PROPOSALS => {
                let known = self.known_addresses(snapshot.as_ref()).await;
                let proposals = self.proposals().await.map_err(refused)?;
                let approver = self.cfg.settings.approves(&kept.space, &kept.platform);
                let labels = self
                    .proposer_labels(proposals.iter().map(|p| p.by.as_str()))
                    .await;
                proposals_view(&proposals, &known, &labels, approver, env.now_ms)
            }
            fed::PROPOSERS => json!(fed::proposers_view(
                &self.proposers_kept().await.map_err(refused)?
            )),
            fed::SECRETS => json!(self.secrets_shared(env.now_ms).await.map_err(refused)?),
            fed::IMPORTS => json!(self.runs_shared().await.map_err(refused)?),
            _ => account_view(snapshot.as_ref()),
        };
        Ok(Reply::json(200, body))
    }
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// **The registry's delegations, out** (plan.md L4): the statements this space's record
    /// promises (`statements_for`, signed now with `LEND_KEY`), only the calling space's, for
    /// a peer the record shares `spaces.names.delegations` with (decided again on every call,
    /// as every shared read is). A space without `LEND_KEY` answers the one refusal.
    fn delegations_in(&self, kept: &Exchanged, env: &Env) -> Result<Reply, Federated> {
        use pigeon_spaces_names::delegation::{Statements, statements_for};
        let record = &self.cfg.record;
        let declaration = pigeon_spaces_names::declaration();
        let spec = declaration
            .find_tool(DELEGATIONS_TOOL)
            .cloned()
            .ok_or_else(|| refused("delegations is not declared"))?;
        let address = Address::new(
            record.id.clone(),
            pigeon_spaces_names::NAME,
            DELEGATIONS_TOOL,
        );
        let rules = rules_for(record, self.cfg.settings.federation);
        platform::permitted_in(&address, kept, record, record, &spec, &rules, env.now_ms)
            .map_err(refused)?;
        let lender = self
            .lend_key
            .as_deref()
            .and_then(pigeon_spaces_names::lend::Lender::from_secret)
            .ok_or_else(|| refused("no LEND_KEY to sign delegations with"))?;
        let iat = u64::try_from(env.now_ms).unwrap_or_default();
        let signed = Statements::sign(&lender, &statements_for(record, iat)).only_for(&kept.space);
        Ok(Reply::json(200, json!(signed)))
    }

    /// **The registry's delegations, in** (plan.md L4): for a space with `[registry]`, the
    /// registry's statements read through federation as the console reads a trusted space's
    /// shared reads (its `[[accept]]` row names `spaces.names.delegations`), verified all or
    /// nothing against `[registry] key` and kept ([`crate::delegations`]); a fetch that fails
    /// or does not verify keeps the set before. Answers what it did, for the log; nothing for
    /// a space without `[registry]`.
    pub async fn fetch_delegations<W: Web>(&self, web: &W, env: &Env) -> Vec<String> {
        let Some(registry) = &self.cfg.settings.registry else {
            return Vec::new();
        };
        let before = match crate::delegations::read(self.state).await {
            Ok(k) => k,
            Err(e) => return vec![format!("delegations: {e}")],
        };
        let answer = self.read_delegations(web, env, &registry.space).await;
        let kept = crate::delegations::take(before, answer, &registry.key, env.now_ms);
        let mut said = vec![match &kept.error {
            None => format!(
                "delegations: {} in force from {}",
                kept.in_force(&registry.key, &self.cfg.record.id),
                registry.space
            ),
            Some(e) => format!("delegations: kept the last good set ({e})"),
        }];
        if let Err(e) = crate::delegations::keep(self.state, &kept).await {
            said.push(format!("delegations: not kept: {e}"));
        }
        said
    }

    /// The registry's statements, read once: a token exchanged for the one read, then the
    /// call.
    async fn read_delegations<W: Web>(
        &self,
        web: &W,
        env: &Env,
        registry: &str,
    ) -> Result<pigeon_spaces_names::delegation::Statements, String> {
        let record = &self.cfg.record;
        if !self.cfg.settings.federation {
            return Err("the space does not federate (`federation = true`)".into());
        }
        let secret = self
            .trust_secret()
            .ok_or("no trust key: run `pigeon apply` to make one")?;
        let platform = record
            .accept
            .iter()
            .filter(|a| {
                a.tools.as_ref().is_some_and(|ts| {
                    ts.iter()
                        .any(|t| t == pigeon_spaces_federation::DELEGATIONS)
                })
            })
            .filter_map(|a| pigeon_kit::address::SpaceRef::parse(&a.peer).ok())
            .find(|p| p.id == registry)
            .and_then(|p| p.platform)
            .ok_or_else(|| {
                format!(
                    "no [[accept]] row names {} from {registry}",
                    pigeon_spaces_federation::DELEGATIONS
                )
            })?;
        let trust = record
            .trusts(&platform)
            .ok_or_else(|| format!("{platform} is not trusted ([[trust]])"))?;
        let peer = fed::Peer {
            space: registry.to_owned(),
            platform: trust.platform.to_ascii_lowercase(),
            origin: trust.issuer.clone(),
            tools: Vec::new(),
        };
        let call = Address {
            space: pigeon_kit::address::SpaceRef::remote(
                peer.platform.clone(),
                registry.to_owned(),
            ),
            capability: pigeon_spaces_names::NAME.into(),
            tool: DELEGATIONS_TOOL.into(),
        };
        let rules = rules_for(record, true);
        let out = platform::permitted_out(
            &call,
            &fed::caller(),
            record,
            record,
            &fed::owner_access(&record.id),
            &rules,
        )
        .map_err(|p| p.to_string())?;
        let tools = vec![out.tool.clone()];
        let origin = peer.origin.trim_end_matches('/').to_owned();
        let kept = format!("{origin} {registry} {}", out.tool);
        let mut fresh = false;
        let mut token = match cached_token(&kept, env.now_ms) {
            Some(t) => t,
            None => {
                fresh = true;
                self.exchange_token(web, env, &secret, &peer, &out, &tools)
                    .await?
            }
        };
        let url = format!("{origin}{}", fed::CALL);
        let body = json!(fed::Call {
            tool: out.tool.clone()
        });
        let mut answer = web.post_json(&url, Some(&token.0), &body).await;
        if !fresh && refused_read(&answer) {
            forget_token(&kept);
            token = self
                .exchange_token(web, env, &secret, &peer, &out, &tools)
                .await?;
            answer = web.post_json(&url, Some(&token.0), &body).await;
        }
        match answer {
            Ok((200, v)) => {
                keep_token(&kept, &token.0, token.1);
                serde_json::from_value(v).map_err(|e| format!("the statements: {e}"))
            }
            Ok((status, _)) => Err(format!(
                "{} was refused ({status}): is it still shared?",
                pigeon_spaces_federation::DELEGATIONS
            )),
            Err(e) => Err(e),
        }
    }
}

/// The registry's read, as `spaces.names` declares it.
const DELEGATIONS_TOOL: &str = "delegations";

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
        // Every peer at once, and each one's reads at once: two peers at a time. A peer's reads
        // past a Worker's six open connections wait for one to close.
        let secret = &secret;
        stream::iter(peers.iter().enumerate())
            .map(|(i, peer)| {
                // Each assertion its own id.
                let env = Env {
                    now_ms: env.now_ms,
                    entropy: Sha256::new()
                        .chain_update(env.entropy)
                        .chain_update((i as u64).to_be_bytes())
                        .finalize()
                        .into(),
                };
                async move { self.peer_read(web, &env, secret, peer).await }
            })
            .buffered(PEERS_AT_ONCE)
            .collect()
            .await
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
        let origin = peer.origin.trim_end_matches('/');
        let kept = format!("{origin} {} {}", peer.space, tools.join(" "));
        // A token exchanged before, while it lives; else (or when every read with it is refused:
        // the peer may have forgotten it) a new one.
        let mut fresh = false;
        let mut token = match cached_token(&kept, env.now_ms) {
            Some(t) => t,
            None => {
                fresh = true;
                match self
                    .exchange_token(web, env, secret, peer, first, &tools)
                    .await
                {
                    Ok(t) => t,
                    Err(e) => {
                        read.errors.push(e);
                        return read;
                    }
                }
            }
        };
        let mut answers = self.peer_calls(web, origin, &token, &allowed).await;
        if !fresh && answers.iter().all(refused_read) {
            forget_token(&kept);
            token = match self
                .exchange_token(web, env, secret, peer, first, &tools)
                .await
            {
                Ok(t) => t,
                Err(e) => {
                    read.errors.push(e);
                    return read;
                }
            };
            answers = self.peer_calls(web, origin, &token, &allowed).await;
        }
        if !answers.iter().all(refused_read) {
            keep_token(&kept, &token.0, token.1);
        }
        for ((tool, _), r) in allowed.iter().zip(answers) {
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
                Ok((200, v)) if *tool == fed::PROPOSERS => {
                    match serde_json::from_value::<fed::SharedProposers>(v) {
                        Ok(p) => read.proposers = Some(p.proposers),
                        Err(e) => read.errors.push(format!("{tool}: {e}")),
                    }
                }
                Ok((200, v)) if *tool == fed::SECRETS => {
                    match serde_json::from_value::<hs::SharedSecrets>(v) {
                        Ok(s) => read.secrets = Some(s),
                        Err(e) => read.errors.push(format!("{tool}: {e}")),
                    }
                }
                Ok((200, v)) if *tool == fed::IMPORTS => {
                    match serde_json::from_value::<SharedRuns>(v) {
                        Ok(r) => read.imports = Some(r),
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

    /// Each allowed read called with `token`, all at once, answered in their order.
    async fn peer_calls<W: Web>(
        &self,
        web: &W,
        origin: &str,
        token: &(String, i64),
        allowed: &[(&str, platform::Outbound)],
    ) -> Vec<Result<(u16, Value), String>> {
        let url = format!("{origin}{}", fed::CALL);
        let bodies: Vec<Value> = allowed
            .iter()
            .map(|(_, o)| {
                json!(fed::Call {
                    tool: o.tool.clone()
                })
            })
            .collect();
        futures_util::future::join_all(
            bodies
                .iter()
                .map(|b| web.post_json(&url, Some(&token.0), b)),
        )
        .await
    }

    /// A new token from `peer` for `tools`, and until when to keep it; or why there is none.
    async fn exchange_token<W: Web>(
        &self,
        web: &W,
        env: &Env,
        secret: &[u8],
        peer: &fed::Peer,
        first: &platform::Outbound,
        tools: &[String],
    ) -> Result<(String, i64), String> {
        let claims = exchange::Claims::new(
            env,
            self.cfg.origin(),
            &first.audience,
            &first.person,
            &first.app,
            &first.source,
            &first.target,
            tools,
        );
        let signed = exchange::public_key(secret)
            .map(|public| pigeon_spaces::trust::key_id(&public))
            .and_then(|kid| exchange::sign(secret, &kid, &claims));
        let assertion = signed.map_err(|p| format!("the trust key: {p}"))?;
        let request = exchange::Request {
            subject_token: assertion,
            subject_token_type: exchange::JWT_TYPE.into(),
            audience: Some(first.audience.clone()),
            scope: None,
            requested_token_type: None,
        };
        let origin = peer.origin.trim_end_matches('/');
        match web
            .post_json(&format!("{origin}{}", fed::TOKEN), None, &json!(request))
            .await
        {
            Ok((200, v)) => match v.get("access_token").and_then(Value::as_str) {
                Some(t) => {
                    // As long as the peer says, never past the longest it gives, less a margin.
                    let lives_ms = v
                        .get("expires_in")
                        .and_then(Value::as_i64)
                        .map_or(EXCHANGED_TTL_MS, |s| (s * 1000).min(EXCHANGED_TTL_MS));
                    Ok((t.to_owned(), env.now_ms + lives_ms - TOKEN_MARGIN_MS))
                }
                None => Err("the exchange answered no token".into()),
            },
            Ok((status, _)) => Err(format!(
                "the exchange was refused ({status}): is this space trusted there and shared with?"
            )),
            Err(e) => Err(format!("the exchange: {e}")),
        }
    }
}

/// How many peers are read at once (each with up to five reads at once: a Worker's
/// connections past six wait their turn).
pub const PEERS_AT_ONCE: usize = 2;

/// How long before its end a peer's token is no longer used.
pub const TOKEN_MARGIN_MS: i64 = 30_000;

thread_local! {
    /// The tokens exchanged with peers, kept in the isolate until near their end: by the peer's
    /// origin, space and the reads asked for.
    static PEER_TOKENS: std::cell::RefCell<std::collections::BTreeMap<String, (String, i64)>> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}

/// The token kept for `key`, with until when, if it is still good at `now_ms`.
fn cached_token(key: &str, now_ms: i64) -> Option<(String, i64)> {
    PEER_TOKENS.with(|t| {
        let mut t = t.borrow_mut();
        t.retain(|_, (_, until)| *until > now_ms);
        t.get(key).cloned()
    })
}

fn keep_token(key: &str, token: &str, until_ms: i64) {
    PEER_TOKENS.with(|t| {
        t.borrow_mut()
            .insert(key.to_owned(), (token.to_owned(), until_ms));
    });
}

fn forget_token(key: &str) {
    PEER_TOKENS.with(|t| {
        t.borrow_mut().remove(key);
    });
}

/// Whether a read's answer says its token is no good there: refused, or no JSON (a gate's
/// page). A peer that forgot a token, or ended it, answers so.
fn refused_read(r: &Result<(u16, Value), String>) -> bool {
    matches!(r, Ok((status, v)) if *status != 200 || v.is_null())
}

/// How long after its expiry a proposal is still kept waiting, for an approval decided before
/// it expired and still in flight (plan.md F1: time in transit doesn't count): an assertion
/// lives at most [`MAX_LIFETIME_S`], and the skew allowed on top.
pub const IN_FLIGHT_MS: i64 = (MAX_LIFETIME_S + SKEW_S) * 1000;

/// When the approver decided, by a checked assertion's `iat`, at `now_ms`: never after now (an
/// `iat` ahead, within the skew the checks allow, is now) and never before the assertion's
/// longest life (an `iat` the checks bound by `exp`, which is still to come). Read only after
/// `approval_in` has checked the assertion.
fn decided_at(jwt: &str, now_ms: i64) -> Option<i64> {
    let iat = claim_of(jwt, "iat")?.as_i64()?;
    Some(
        iat.saturating_mul(1000)
            .clamp(now_ms - MAX_LIFETIME_S * 1000, now_ms),
    )
}

/// A claim of a JWT, read without checking it.
fn claim_of(jwt: &str, name: &str) -> Option<Value> {
    use base64::Engine as _;
    let claims = jwt.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(claims)
        .ok()?;
    let mut v: Value = serde_json::from_slice(&bytes).ok()?;
    Some(v.get_mut(name)?.take())
}

/// The `aud` of a JWT, read before it is checked: which of the console's names it was sent to.
fn aud_of(jwt: &str) -> Option<String> {
    Some(claim_of(jwt, "aud")?.as_str()?.to_owned())
}

/// The `jti` of a JWT, read before it is checked: what the seen ids are asked for.
fn jti_of(jwt: &str) -> Option<String> {
    Some(claim_of(jwt, "jti")?.as_str()?.to_owned())
}

/// The audit record of a proposer key `person` (owner of `v.space` on `v.platform`) issued or
/// revoked here, by the key's id.
fn proposer_audit(
    v: &proposer::Verified,
    person: &str,
    at_ms: i64,
) -> pigeon_approvals_audit::Record {
    use pigeon_approvals_audit::{Kind, Record};
    let line = if v.revoke {
        format!("proposer key {} revoked by {person}", v.id())
    } else {
        format!(
            "proposer key {} ({}) issued by {person}, until {}",
            v.id(),
            v.label,
            pigeon_kit::env::format_time(v.expires_ms)
        )
    };
    let mut r = Record::new(Kind::ProposerKey, at_ms, person, line);
    r.by = Some(person.to_owned());
    r.approve = Some(!v.revoke);
    r.via = Some(pigeon_approvals::Via::Passkey);
    r
}

/// What the owner's passkey binds when they approve a proposal waiting on another platform:
/// the person, that platform, space and proposal, and what it is with its digest: a plan's
/// (`{"plan": digest}`) or a capability write's (`{"write": digest}`, the write approval's).
/// A ceremony for one kind is never one for the other (plan.md F1); the assertion sent is the
/// same for both.
pub fn remote_binding(person: &str, t: &fed::RemoteTarget) -> String {
    let d = write_digest(
        "approve-remote",
        person,
        &json!({"platform": t.platform, "space": t.space, "proposal": t.id}),
        &json!({ (t.kind.word()): t.digest }),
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
        let key = [fed::REMOTE_PROPOSER_BEGIN, fed::REMOTE_PROPOSER_FINISH].contains(&path);
        if !key && ![fed::REMOTE_BEGIN, fed::REMOTE_FINISH, fed::REMOTE_REJECT].contains(&path) {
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
        let r = if key {
            self.remote_proposer(session, path, req, web, env).await
        } else {
            self.remote_route(session, path, req, web, env).await
        };
        Some(r.unwrap_or_else(|r| r))
    }

    /// The trusted space `platform`/`space` names, as the record accepts it.
    fn accepted_peer(&self, platform: &str, space: &str) -> Result<fed::Peer, Reply> {
        fed::peers(&self.cfg.record)
            .into_iter()
            .find(|p| p.platform.eq_ignore_ascii_case(platform) && p.space == space)
            .ok_or_else(|| Reply::error(404, "not a space this one accepts"))
    }

    /// The owner's passkey for `purpose`, at begin (the options) or at finish (the assertion
    /// checked, theirs): none at finish when it holds.
    async fn owner_passkey(
        &self,
        session: &SessionRecord,
        purpose: &str,
        assertion: Option<Value>,
        env: &Env,
    ) -> Result<Option<Value>, Reply> {
        let Some(a) = assertion else {
            let c = issue(env, purpose);
            self.keep_challenge(&c).await.map_err(internal)?;
            let mine: Vec<String> = self
                .passkeys()
                .await
                .map_err(internal)?
                .into_iter()
                .filter(|k| k.credential.person == session.person)
                .map(|k| k.credential.id)
                .collect();
            return Ok(Some(json!(request_options(&c, &self.rp.id, &mine))));
        };
        let a: Assertion = serde_json::from_value(a)
            .map_err(|e| Reply::error(400, format!("the assertion: {e}")))?;
        let v = self
            .check_assertion(&a, purpose, env.now_ms)
            .await
            .map_err(|e| Reply::error(403, e))?;
        if v.person != session.person {
            return Err(Reply::error(403, "another person's passkey"));
        }
        Ok(None)
    }

    /// The owner issuing or revoking a trusted space's proposer key: at begin, the passkey's
    /// options and the key's expiry; at finish, the passkey checked for the same key and
    /// expiry, the decision signed with the trust key and sent to [`fed::PROPOSER`] there,
    /// and its answer.
    async fn remote_proposer<W: Web>(
        &self,
        session: &SessionRecord,
        path: &str,
        req: &Req<'_>,
        web: &W,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let (mut target, assertion): (fed::RemoteProposer, Option<Value>) =
            if path == fed::REMOTE_PROPOSER_FINISH {
                let f: fed::RemoteProposerFinish = Reply::parse(req.body)?;
                (f.target, Some(f.assertion))
            } else {
                (Reply::parse(req.body)?, None)
            };
        let record = &self.cfg.record;
        let peer = self.accepted_peer(&target.platform, &target.space)?;
        let rules = rules_for(record, self.cfg.settings.federation);
        let audience = platform::proposer_out(record, &peer.platform, &rules)
            .map_err(|p| Reply::error(403, p.to_string()))?;
        let bad = |p: pigeon_kit::Problems| Reply::error(400, p.to_string());
        if assertion.is_none() {
            target.expires_ms = target.expiry(env.now_ms);
        }
        let purpose = target.purpose(&session.person).map_err(bad)?;
        if let Some(options) = self
            .owner_passkey(session, &purpose, assertion, env)
            .await?
        {
            return Ok(Reply::json(
                200,
                json!(fed::RemoteProposerBegun {
                    options,
                    expires_ms: target.expires_ms,
                }),
            ));
        }
        let secret = self
            .trust_secret()
            .ok_or_else(|| Reply::error(409, "no trust key: run `pigeon apply` to make one"))?;
        let decision = target.decision(&session.person, &record.id).map_err(bad)?;
        let claims = proposer::Claims::new(env, self.cfg.origin(), &audience, &decision);
        let signed = exchange::public_key(&secret)
            .map(|public| pigeon_spaces::trust::key_id(&public))
            .and_then(|kid| proposer::sign(&secret, &kid, &claims))
            .map_err(|p| Reply::error(500, format!("the trust key: {p}")))?;
        let origin = peer.origin.trim_end_matches('/');
        let sent = web
            .post_json(
                &format!("{origin}{}", fed::PROPOSER),
                None,
                &json!(fed::Proposer { assertion: signed }),
            )
            .await;
        let id = proposer::key_id(&decision.key_hash).to_owned();
        crate::log(&format!(
            "federation: {} proposer key {id} on {}@{}: {}",
            if decision.revoke { "revoked" } else { "issued" },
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
                json!({"ok": true, "id": id, "status": v.get("status").cloned().unwrap_or(Value::Null)}),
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
        let (peer, audience) = self.approval_peer(&target)?;
        let purpose = remote_binding(&session.person, &target);
        let approve = match (path, assertion) {
            (fed::REMOTE_BEGIN, _) => {
                let options = self.owner_passkey(session, &purpose, None, env).await?;
                return Ok(Reply::json(200, options.unwrap_or(Value::Null)));
            }
            (_, Some(a)) => {
                self.owner_passkey(session, &purpose, Some(a), env).await?;
                true
            }
            _ => false,
        };
        self.send_decision(
            &session.person,
            &target,
            &peer,
            &audience,
            approve,
            web,
            env,
        )
        .await
    }

    /// The trusted space `t` names, as approvals go out to it, and their audience there.
    pub(crate) fn approval_peer(
        &self,
        t: &fed::RemoteTarget,
    ) -> Result<(fed::Peer, String), Reply> {
        let record = &self.cfg.record;
        let peer = self.accepted_peer(&t.platform, &t.space)?;
        let rules = rules_for(record, self.cfg.settings.federation);
        let audience = platform::approval_out(record, &peer.platform, &rules)
            .map_err(|p| Reply::error(403, p.to_string()))?;
        Ok((peer, audience))
    }

    /// `person`'s decision on `target`, their passkey checked here already when `approve`:
    /// signed with the trust key and sent to the platform it waits on, and its answer.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn send_decision<W: Web>(
        &self,
        person: &str,
        target: &fed::RemoteTarget,
        peer: &fed::Peer,
        audience: &str,
        approve: bool,
        web: &W,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let record = &self.cfg.record;
        let secret = self
            .trust_secret()
            .ok_or_else(|| Reply::error(409, "no trust key: run `pigeon apply` to make one"))?;
        let decision = approval::Decision {
            person: person.to_owned(),
            space: record.id.clone(),
            target: peer.space.clone(),
            approval: target.id.clone(),
            digest: target.digest.clone(),
            approve,
            passkey: approve,
        };
        let claims = approval::Claims::new(env, self.cfg.origin(), audience, &decision);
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

mod approve_all;
#[cfg(test)]
mod pair;
mod runs;
mod secrets;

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
