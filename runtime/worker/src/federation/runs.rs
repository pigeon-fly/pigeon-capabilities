//! A space's runs across federation (plan.md F3; `web.console::host::imports::shared`).
//!
//! A headless space has no page, so its approvers watch, stop and start its imports from
//! their own console:
//!
//! ```text
//! approver's console (home-a)                         headless space (home-b)
//! reads web.console.imports ──POST CALL─────────────▶ the latest runs: state, counts
//! signed in: Stop, Abandon, Restart, Check, Start
//! signs a refusal-shaped pigeon-approval+jwt          checks it as approve_in does: trust
//!   approval = the run (or the call's word),           rows, jti once, for this space, its
//!   digest = the call's, naming space and run/form ─▶  issuer an approver, the read shared;
//!                                                      then does what the local call does
//! ```
//!
//! Stop and Abandon only narrow, so the approver's session is enough, as the owner's is
//! locally: the space does exactly what `RUN_STOP` and `RUN_ABANDON` do (`Console::stop_run`,
//! `Console::abandon_run`) and audits it as the remote person, `Via::Remote` without a
//! passkey. Restart and Start propose a `buckets.hydrate.start` write there, filed as proposed
//! by that approver for the approvers the settings name (plan.md F0); it is approved with the
//! passkey over `/_pigeon/federation/approve` (F1), never here. Check answers what the
//! capability's `check` says of the form's job, without where listing would start (a key).
//!
//! What crosses is only what the shared read shows, and the approver's own form: never a
//! source key, a manifest line or a run's error text.

use pigeon_approvals::Via;
use pigeon_identity_oauth::approval;
use pigeon_identity_oauth::exchange;
use pigeon_kit::Env;
use pigeon_runtime_transport::Http;
use pigeon_spaces_federation::platform::{self, Incoming, rules_for};
use pigeon_web_console::host::Who;
use pigeon_web_console::host::federation as fed;
use pigeon_web_console::host::imports::shared::{
    RemoteRun, RemoteStart, RunAssertion, RunCall, form_digest, run_digest, shared_check,
};
use pigeon_web_console::host::imports::{RunAsk, check_section};
use serde_json::{Value, json};

use super::{Federated, Web, jti_of, refused, remember, seen};
use crate::console::{Console, Reply, Req};
use crate::store::Store;

/// A refusal once the approver is known: said, as a 409.
fn conflict(why: impl Into<String>) -> Federated {
    Federated::Answer(Reply::error(409, why.into()))
}

/// A local call's refusal, answered as it says.
fn answered_here(r: Reply) -> Federated {
    Federated::Answer(r)
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// An approver's call on one of this space's runs (`call`, at its own path): the
    /// assertion checked against the trust rows, its id seen once, for this space, refusal-
    /// shaped, its issuer one of the approvers and `web.console.imports` shared with them;
    /// its digest the call's. Until the approver is known, a refusal answers as a name never
    /// given.
    pub(super) async fn run_in(
        &self,
        call: RunCall,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Federated> {
        let body: RunAssertion =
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
            return Err(refused(format!("a run call for {}", remote.target)));
        }
        if !self.cfg.settings.approves(&remote.space, &remote.platform) {
            return Err(refused(format!(
                "owner:{}@{} is not one of the approvers",
                remote.space, remote.platform
            )));
        }
        if !fed::shares(
            record,
            &remote.space,
            &remote.platform,
            &remote.person,
            fed::IMPORTS,
        ) {
            return Err(refused(format!(
                "{} is not shared with {}@{}",
                fed::full(fed::IMPORTS),
                remote.space,
                remote.platform
            )));
        }
        if remote.approve {
            return Err(conflict(
                "a run call approves nothing: a start is approved as a proposal, with the passkey",
            ));
        }
        let space = &record.id;
        let person = format!("{}@{}", remote.person, remote.platform);
        let via = Via::Remote {
            platform: remote.platform.to_ascii_lowercase(),
            passkey: false,
        };
        let reply = if call.names_run() {
            if body.form.is_some() || run_digest(call, space, &remote.approval) != remote.digest {
                return Err(conflict(format!(
                    "not a {} of run {}: its digest differs",
                    call.word(),
                    remote.approval
                )));
            }
            let ask = RunAsk {
                run: remote.approval.clone(),
            };
            match call {
                RunCall::Stop => self.stop_run(&ask, &person, via, env).await,
                RunCall::Abandon => self.abandon_run(&ask, &person, via, env).await,
                RunCall::Halt => self.halt_run(&ask, &person, via, env).await,
                _ => self.restart_run(&ask, &person, env).await,
            }
        } else {
            let form = body
                .form
                .as_ref()
                .ok_or_else(|| conflict(format!("a {} carries the form", call.word())))?;
            if remote.approval != call.word() || form_digest(call, space, form) != remote.digest {
                return Err(conflict(format!(
                    "not the form checked: the {}'s digest differs",
                    call.word()
                )));
            }
            if call == RunCall::Check {
                self.check_form(form, env).map(|(job, answer, _)| {
                    Reply::json(
                        200,
                        json!({"ok": true, "run": job.run, "dry_run": job.dry_run,
                            "check": shared_check(&answer)}),
                    )
                })
            } else {
                self.propose_form(form, &person, env).await
            }
        }
        .map_err(answered_here)?;
        crate::log(&format!(
            "federation: run {} ({}) by {person}: {}",
            call.word(),
            remote.approval,
            reply.status()
        ));
        Ok(reply)
    }

    /// **Runs, out.** The owner asking a trusted space's run to stop, be abandoned or be
    /// continued, or checking and proposing a start there, from this console
    /// ([`RunCall::remote_path`]): signed in (each only narrows, or only proposes). The call is
    /// signed with the trust key and sent there, which decides whether it counts. None when
    /// the path is not one of these or the request is not the owner's.
    pub async fn remote_run<W: Web>(
        &self,
        who: &Who,
        req: &Req<'_>,
        web: &W,
        env: &Env,
    ) -> Option<Reply> {
        let call = RunCall::remote_at(req.bare())?;
        let Who::Owner(session) = who else {
            return None;
        };
        if req.method != "POST" {
            return None;
        }
        if !self.same_origin(req) {
            return Some(Reply::error(403, "not from the console's origin"));
        }
        let r = self
            .remote_run_call(call, &session.person, req, web, env)
            .await;
        Some(r.unwrap_or_else(|r| r))
    }

    async fn remote_run_call<W: Web>(
        &self,
        call: RunCall,
        person: &str,
        req: &Req<'_>,
        web: &W,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let (platform, space, approval, digest, form) = if call.names_run() {
            let t: RemoteRun = Reply::parse(req.body)?;
            let d = run_digest(call, &t.space, &t.run);
            (t.platform, t.space, t.run, d, None)
        } else {
            let t: RemoteStart = Reply::parse(req.body)?;
            let d = form_digest(call, &t.space, &t.form);
            (t.platform, t.space, call.word().to_owned(), d, Some(t.form))
        };
        let peer = self.accepted_peer(&platform, &space)?;
        if !peer.tools.iter().any(|t| t == fed::IMPORTS) {
            return Err(Reply::error(
                409,
                format!(
                    "this space does not read {}'s {}: accept it first",
                    peer.space,
                    fed::full(fed::IMPORTS)
                ),
            ));
        }
        let record = &self.cfg.record;
        let rules = rules_for(record, self.cfg.settings.federation);
        let audience = platform::approval_out(record, &peer.platform, &rules)
            .map_err(|p| Reply::error(403, p.to_string()))?;
        let secret = self
            .trust_secret()
            .ok_or_else(|| Reply::error(409, "no trust key: run `pigeon apply` to make one"))?;
        let decision = approval::Decision {
            person: person.to_owned(),
            space: record.id.clone(),
            target: peer.space.clone(),
            approval: approval.clone(),
            digest,
            approve: false,
            passkey: false,
        };
        let claims = approval::Claims::new(env, self.cfg.origin(), &audience, &decision);
        let signed = exchange::public_key(&secret)
            .map(|public| pigeon_spaces::trust::key_id(&public))
            .and_then(|kid| approval::sign(&secret, &kid, &claims))
            .map_err(|p| Reply::error(500, format!("the trust key: {p}")))?;
        let origin = peer.origin.trim_end_matches('/');
        let sent = web
            .post_json(
                &format!("{origin}{}", call.path()),
                None,
                &json!(RunAssertion {
                    assertion: signed,
                    form: form.clone(),
                }),
            )
            .await;
        crate::log(&format!(
            "federation: run {} ({approval}) on {}@{}: {}",
            call.word(),
            peer.space,
            peer.platform,
            match &sent {
                Ok((s, _)) => s.to_string(),
                Err(e) => e.clone(),
            }
        ));
        match sent {
            Ok((200, mut v)) => {
                if call == RunCall::Check {
                    let run = v["run"].as_str().unwrap_or_default().to_owned();
                    let dry = v["dry_run"].as_bool().unwrap_or(false);
                    v["html"] = json!(check_section(&run, &v["check"], dry, env.now_ms));
                }
                Ok(Reply::json(200, v))
            }
            Ok((status @ (404 | 409 | 422 | 429), v)) if v.is_object() => Err(Reply::error(
                status,
                v.get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("refused there"),
            )),
            Ok((status, _)) => Err(Reply::error(
                502,
                format!(
                    "refused there ({status}): is this space one of {}'s approvers, and its \
                     imports shared with it?",
                    peer.space
                ),
            )),
            Err(e) => Err(Reply::error(502, e)),
        }
    }
}
