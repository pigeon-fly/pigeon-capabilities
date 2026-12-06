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

use crate::console::{Console, Reply, Req, bearer};
use crate::keys;
use crate::store::{Store, get_json, put_json};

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
pub fn proposals_view(proposals: &[Proposal], known: &[String], now_ms: i64) -> Value {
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
            proposals_view(&proposals, &known, env.now_ms)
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
                        Ok(p) => read.proposals = Some(p.proposals),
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
