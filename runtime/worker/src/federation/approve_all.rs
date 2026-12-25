//! **Approve all** (0.21.1): the owner approving every proposal their page lists waiting, this
//! space's and the trusted spaces', with one passkey (`web.console::host::approve_all`).
//!
//! At begin each listed proposal is looked at as its own approval would: this space's must
//! still wait with the digest listed (and not make the console headless); a trusted space's
//! must be one approvals go out to. Each kept one adds the binding its own passkey ceremony
//! would sign ([`Console::binding`], [`remote_binding`]); the passkey signs the batch's
//! purpose, a digest of the person, this space, the batch and those bindings sorted. The
//! batch is kept [`APPROVE_ALL_TTL_MS`]. At finish the assertion is checked once against it,
//! the batch is marked used, and each proposal, in the list's order, is approved its own way
//! (this space's: [`Console::approve_kept`], its binding worked out again and compared; a
//! trusted space's: [`Console::send_decision`], whose platform checks its digest) or skipped.

use pigeon_identity_passkeys::{Assertion, purpose, write_digest};
use pigeon_kit::Env;
use pigeon_runtime_transport::Http;
use pigeon_web_console::host::approve_all::{
    APPROVE_ALL_BEGIN, APPROVE_ALL_FINISH, APPROVE_ALL_MAX, APPROVE_ALL_TTL_MS, ApproveAll,
    ApproveAllBegun, ApproveAllDone, ApproveAllFinish, BatchItem, BatchResult, batch_key,
};
use pigeon_web_console::host::{SessionRecord, Who};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Web, remote_binding};
use crate::console::proposals::{Caller, approved_here};
use crate::console::{Console, Reply, Req, internal};
use crate::store::{Store, get_json, put_json, update};

/// A batch as kept until used or expired.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub id: String,
    pub person: String,
    /// The proposals the passkey approves, in the list's order, each with its binding.
    pub items: Vec<Kept>,
    /// Those left out at begin, with why.
    pub skipped: Vec<BatchResult>,
    pub purpose: String,
    pub created_ms: i64,
    pub expires_ms: i64,
    pub used: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub item: BatchItem,
    pub binding: String,
}

/// What the passkey signs for `kept`: `person`, the space, the batch and each proposal's own
/// binding, sorted, so the order the page listed them in does not change it.
pub fn batch_purpose(person: &str, space: &str, batch: &str, kept: &[Kept]) -> String {
    let mut lines: Vec<String> = kept
        .iter()
        .map(|k| {
            format!(
                "{}\t{}\t{}\t{}",
                k.item.platform.as_deref().unwrap_or(""),
                k.item.space,
                k.item.id,
                k.binding
            )
        })
        .collect();
    lines.sort();
    let d = write_digest(
        "approve-all",
        person,
        &json!({"space": space, "batch": batch}),
        &json!({ "bindings": lines }),
        None,
    );
    purpose("approve-all", &d)
}

/// A refusal's words, for a result.
fn why(r: &Reply) -> String {
    match r {
        Reply::Json { body, .. } => body
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("refused")
            .to_owned(),
        _ => "refused".to_owned(),
    }
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// [`APPROVE_ALL_BEGIN`] and [`APPROVE_ALL_FINISH`], for the owner, from the console's
    /// origin; none for any other path or anyone else.
    pub async fn approve_all<W: Web>(
        &self,
        who: &Who,
        req: &Req<'_>,
        web: &W,
        env: &Env,
    ) -> Option<Reply> {
        let path = req.bare();
        if path != APPROVE_ALL_BEGIN && path != APPROVE_ALL_FINISH {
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
        let r = if path == APPROVE_ALL_BEGIN {
            self.approve_all_begin(session, req, env).await
        } else {
            self.approve_all_finish(session, req, web, env).await
        };
        Some(r.unwrap_or_else(|r| r))
    }

    /// One listed proposal's binding, as its own approval would sign it; why not, else.
    async fn listed(&self, person: &str, item: &BatchItem, now_ms: i64) -> Result<String, String> {
        if let Some(t) = item.remote() {
            self.approval_peer(&t).map_err(|r| why(&r))?;
            return Ok(remote_binding(person, &t));
        }
        if item.space != self.cfg.space {
            return Err(format!("not a proposal of {}", self.cfg.space));
        }
        let p = self
            .open_proposal(&item.id, now_ms)
            .await
            .map_err(|r| why(&r))?;
        approved_here(&p).map_err(|r| why(&r))?;
        if p.digest != item.digest {
            return Err("it changed since the page was read".into());
        }
        Ok(self.binding(person, &p).0)
    }

    async fn approve_all_begin(
        &self,
        session: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: ApproveAll = Reply::parse(req.body)?;
        if b.items.is_empty() {
            return Err(Reply::error(400, "no proposal is listed"));
        }
        if b.items.len() > APPROVE_ALL_MAX {
            return Err(Reply::error(
                400,
                format!("at most {APPROVE_ALL_MAX} proposals at once"),
            ));
        }
        for (i, a) in b.items.iter().enumerate() {
            if b.items[..i].iter().any(|x| x.same(a)) {
                return Err(Reply::error(
                    400,
                    format!("proposal {} is listed twice", a.id),
                ));
            }
        }
        let mut items = Vec::new();
        let mut skipped = Vec::new();
        for item in b.items {
            match self.listed(&session.person, &item, env.now_ms).await {
                Ok(binding) => items.push(Kept { item, binding }),
                Err(e) => skipped.push(BatchResult::of(&item, "skipped", Some(e))),
            }
        }
        if items.is_empty() {
            return Err(Reply::json(
                409,
                json!({"ok": false, "error": "none of them waits as listed: read the page again", "skipped": skipped}),
            ));
        }
        let id = hex::encode(env.bytes::<12>("pigeon.console.approve-all"));
        let purpose = batch_purpose(&session.person, &self.cfg.space, &id, &items);
        let options = self
            .owner_passkey(session, &purpose, None, env)
            .await?
            .unwrap_or(Value::Null);
        let batch = Batch {
            id: id.clone(),
            person: session.person.clone(),
            items,
            skipped: skipped.clone(),
            purpose,
            created_ms: env.now_ms,
            expires_ms: env.now_ms + APPROVE_ALL_TTL_MS,
            used: false,
        };
        put_json(self.state, &batch_key(&id), &batch)
            .await
            .map_err(internal)?;
        Ok(Reply::json(
            200,
            json!(ApproveAllBegun {
                batch: id,
                options,
                expires_ms: batch.expires_ms,
                count: batch.items.len(),
                skipped,
            }),
        ))
    }

    async fn approve_all_finish<W: Web>(
        &self,
        session: &SessionRecord,
        req: &Req<'_>,
        web: &W,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let f: ApproveAllFinish = Reply::parse(req.body)?;
        if f.batch.is_empty() || !f.batch.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Reply::error(404, "no such batch"));
        }
        let key = batch_key(&f.batch);
        let (batch, _) = get_json::<S, Batch>(self.state, &key)
            .await
            .map_err(internal)?
            .ok_or_else(|| Reply::error(404, "no such batch"))?;
        if batch.person != session.person {
            return Err(Reply::error(403, "another person's batch"));
        }
        if batch.used {
            return Err(Reply::error(409, "the batch was used: approve all again"));
        }
        if env.now_ms >= batch.expires_ms {
            return Err(Reply::error(409, "the batch expired: approve all again"));
        }
        let a: Assertion = serde_json::from_value(f.assertion)
            .map_err(|e| Reply::error(400, format!("the assertion: {e}")))?;
        let v = self
            .check_assertion(&a, &batch.purpose, env.now_ms)
            .await
            .map_err(|e| Reply::error(403, e))?;
        if v.person != session.person {
            return Err(Reply::error(403, "another person's passkey"));
        }
        let mut taken = false;
        update(self.state, &key, |b: &mut Batch| {
            if b.used {
                return Ok(false);
            }
            b.used = true;
            taken = true;
            Ok(true)
        })
        .await
        .map_err(internal)?;
        if !taken {
            return Err(Reply::error(409, "the batch was used: approve all again"));
        }
        let mut results = batch.skipped.clone();
        for k in &batch.items {
            let r = match k.item.remote() {
                Some(t) => {
                    self.approve_theirs(&session.person, &t, &k.binding, web, env)
                        .await
                }
                None => {
                    self.approve_ours(&v.person, &v.credential, k, &batch.id, env)
                        .await
                }
            };
            results.push(match r {
                Ok(()) => BatchResult::of(&k.item, "approved", None),
                Err((outcome, reason)) => BatchResult::of(&k.item, outcome, Some(reason)),
            });
        }
        let approved = results.iter().filter(|r| r.outcome == "approved").count();
        crate::log(&format!(
            "console: approve all {}: {approved} of {} approved",
            batch.id,
            results.len()
        ));
        Ok(Reply::json(
            200,
            json!(ApproveAllDone {
                ok: true,
                batch: batch.id,
                results,
            }),
        ))
    }

    /// One of this space's: still waiting with the binding the passkey signed, approved as
    /// if alone.
    async fn approve_ours(
        &self,
        person: &str,
        credential: &str,
        k: &Kept,
        batch: &str,
        env: &Env,
    ) -> Result<(), (&'static str, String)> {
        let skip = |r: Reply| ("skipped", why(&r));
        let p = self
            .open_proposal(&k.item.id, env.now_ms)
            .await
            .map_err(skip)?;
        approved_here(&p).map_err(skip)?;
        if self.binding(person, &p).0 != k.binding {
            return Err(("skipped", "it changed after Approve all began".into()));
        }
        self.approve_kept(
            &p,
            &k.binding,
            person,
            credential,
            Caller::Batch(batch),
            env,
        )
        .await
        .map(|_| ())
        .map_err(|r| {
            (
                if r.status() == 409 {
                    "skipped"
                } else {
                    "failed"
                },
                why(&r),
            )
        })
    }

    /// A trusted space's: its decision signed and sent, as Approve with passkey on its card
    /// sends it; its platform checks the digest and that it still waits.
    async fn approve_theirs<W: Web>(
        &self,
        person: &str,
        t: &pigeon_web_console::host::federation::RemoteTarget,
        binding: &str,
        web: &W,
        env: &Env,
    ) -> Result<(), (&'static str, String)> {
        if remote_binding(person, t) != binding {
            return Err(("skipped", "it changed after Approve all began".into()));
        }
        let (peer, audience) = self.approval_peer(t).map_err(|r| ("skipped", why(&r)))?;
        self.send_decision(person, t, &peer, &audience, true, web, env)
            .await
            .map(|_| ())
            .map_err(|r| {
                (
                    if r.status() == 409 {
                        "skipped"
                    } else {
                        "failed"
                    },
                    why(&r),
                )
            })
    }
}
