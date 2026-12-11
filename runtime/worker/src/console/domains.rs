//! A passkey on another of the console's names (plan.md L4; `web.console::host::domains`). On
//! the name signed in on (`X`), a passkey the owner has there approves one on `Y`
//! ([`DOMAIN_BEGIN`], [`DOMAIN_FINISH`]): the approval becomes a one-time grant kept in the
//! console's state. On `Y`, the gate's enrolment form takes the grant where it takes the first
//! passkey's code ([`Console::grant_options`], [`Console::grant_passkey`]): the passkey is
//! registered on `Y` alone, the grant spent once, an audit record kept and a session begun on
//! `Y`. Every failure on `Y` is the gate's one refusal.

use pigeon_identity_passkeys::{Assertion, Known, Registration};
use pigeon_kit::Env;
use pigeon_runtime_transport::Http;
use pigeon_web_console::host::domains::{
    self, DomainBody, added_record, audit_id, domain_purpose, grant_open, grant_purpose, keep_grant,
};
use serde_json::Value;

use super::auth::{SessionRecord, client_data};
use super::{Console, Reply, Req, State, at, hash, internal, parse};
use crate::keys;
use crate::store::{Store, get_json, update};

pub use pigeon_web_console::host::domains::{DOMAIN_BEGIN, DOMAIN_FINISH};

impl<S: Store, H: Http> Console<'_, S, H> {
    /// [`DOMAIN_BEGIN`] and [`DOMAIN_FINISH`], for the owner signed in on this name.
    pub(super) async fn passkey_domain(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: DomainBody = parse(req.body)?;
        let names = self.cfg.names();
        if req.bare() == DOMAIN_BEGIN {
            let mine: Vec<String> = self
                .passkeys()
                .await
                .map_err(internal)?
                .into_iter()
                .filter(|p| p.credential.person == s.person && p.credential.rp_id == self.rp.id)
                .map(|p| p.credential.id)
                .collect();
            let (c, options) = domains::begin(
                env,
                &s.person,
                &self.cfg.space,
                self.rp,
                &mine,
                &b.rp_id,
                &names,
            )
            .map_err(|p| Reply::error(403, p.to_string()))?;
            self.keep_challenge(&c).await.map_err(internal)?;
            return Ok(Reply::json(200, options));
        }
        let a: &Assertion = b
            .assertion
            .as_ref()
            .ok_or_else(|| Reply::error(400, "no assertion"))?;
        let client = client_data(&a.client_data).map_err(|e| Reply::error(400, e))?;
        self.take_challenge(
            &client.challenge,
            &domain_purpose(&s.person, &self.cfg.space, &b.rp_id),
            env.now_ms,
        )
        .await
        .map_err(|e| Reply::error(403, e))?;
        let key = at::passkey(&hash(&a.id));
        let (stored, _) = get_json::<S, pigeon_web_console::host::Stored>(self.state, &key)
            .await
            .map_err(internal)?
            .ok_or_else(|| Reply::error(403, "not a passkey of this space"))?;
        // The assertion must come from this request's name: the one the session is on.
        if client.origin.trim_end_matches('/') != self.rp.origins.first().map_or("", |o| o) {
            return Err(Reply::error(403, "not from this console name's origin"));
        }
        let known = Known {
            parties: self.cfg.parties.clone(),
            credentials: vec![stored.credential],
        };
        let granted = domains::finish(
            &known,
            &b,
            &client.challenge,
            &client.origin,
            &s.person,
            &names,
            env.bytes::<20>("pigeon.console.passkey.domain"),
            env.now_ms,
        )
        .map_err(|p| Reply::error(403, p.to_string()))?;
        let count = granted.verified.sign_count;
        update(
            self.state,
            &key,
            |p: &mut pigeon_web_console::host::Stored| {
                let was = p.credential.sign_count;
                if (count != 0 || was != 0) && count <= was {
                    return Err("the passkey's counter went backwards".into());
                }
                p.credential.sign_count = count;
                Ok(true)
            },
        )
        .await
        .map_err(|e| Reply::error(403, e))?;
        let grant = granted.grant.clone();
        update(self.state, keys::STATE, |st: &mut State| {
            keep_grant(st, grant.clone(), env.now_ms);
            Ok(true)
        })
        .await
        .map_err(internal)?
        .ok_or_else(|| internal("no console state: run the bootstrap"))?;
        Ok(Reply::json(200, granted.answer()))
    }

    /// The creation options for a live grant `code` on this name, its challenge kept for the
    /// grant; none for anything else.
    pub(super) async fn grant_options(&self, code: &str, env: &Env) -> Result<Value, String> {
        let (state, _) = get_json::<S, State>(self.state, keys::STATE)
            .await?
            .ok_or("no console state")?;
        let g = grant_open(&state, code, self.rp, env.now_ms).map_err(|p| p.to_string())?;
        let exclude: Vec<String> = self
            .passkeys()
            .await?
            .into_iter()
            .map(|p| p.credential.id)
            .collect();
        let (c, options) = domains::grant_options(env, g, self.rp, &exclude);
        self.keep_challenge(&c).await?;
        Ok(options)
    }

    /// The passkey a live grant `code` allows on this name: the registration checked against
    /// the grant's challenge, the grant spent inside the state's conditional write (so once),
    /// the passkey kept and audited, and a session begun on this name; answers its
    /// `Set-Cookie`.
    pub(super) async fn grant_passkey(
        &self,
        code: &str,
        registration: &Registration,
        env: &Env,
    ) -> Result<String, String> {
        let (state, _) = get_json::<S, State>(self.state, keys::STATE)
            .await?
            .ok_or("no console state")?;
        let g = grant_open(&state, code, self.rp, env.now_ms)
            .map_err(|p| p.to_string())?
            .clone();
        let client = client_data(&registration.client_data)?;
        self.take_challenge(&client.challenge, &grant_purpose(&g), env.now_ms)
            .await?;
        let mut added = None;
        update(self.state, keys::STATE, |st: &mut State| {
            let s = domains::grant_enrol(
                st,
                code,
                registration,
                &client.challenge,
                self.rp,
                env.now_ms,
            )
            .map_err(|p| p.to_string())?;
            added = Some(s);
            Ok(true)
        })
        .await?
        .ok_or("no console state")?;
        let stored = added.ok_or("the grant is used")?;
        let id = stored.credential.id.clone();
        let person = stored.credential.person.clone();
        self.add_passkey(
            stored.credential.clone(),
            stored.how.clone(),
            stored.added_ms,
        )
        .await?;
        self.audit(&audit_id(&id), &added_record(&stored)).await;
        self.new_session(env, &person, &id).await
    }
}
