//! The site's session handoff, as the console keeps it (plan.md W2; `web.routes::handoff`): the
//! owner, signed in on the console's name, reads a site's private pages on another of the
//! space's hosts, where the console's passkeys cannot be used.
//!
//! - [`Console::site_ticket`]: the console's [`handoff::TICKET`], with the owner's session, issues
//!   a ticket for one of the space's site hosts ([`crate::serve::site_hosts`]), signed with a key
//!   derived from `MINT_KEY`, bound to the host and the person, for a minute. Its id is kept
//!   under [`TICKETS`] until it is taken.
//! - [`Console::site_session`]: the site host's [`handoff::SESSION`] checks the ticket, takes its
//!   id (once: a second use finds nothing), keeps a site session under [`SESSIONS`] for 12
//!   hours, writes an audit record (who, host, until), and sets the cookie.
//! - [`Console::site_session_of`]: the site session a request's cookie names, for that host only.
//! - [`Console::site_sign_out`]: [`handoff::SIGN_OUT`] ends it.
//!
//! Every refusal of the site host's endpoints is the site's 404: nothing says why.

use pigeon_kit::Env;
use pigeon_runtime_transport::Http;
use pigeon_web_routes::{gate, handoff, names::normal_host};
use serde::{Deserialize, Serialize};

use super::{Console, Reply, Req, Who, hash, internal};
use crate::store::{Store, get_json, put_json, take};

/// Where the tickets issued and not yet taken are kept, by their id's hash.
pub const TICKETS: &str = "_pigeon/console/site-tickets/";
/// Where the site sessions are kept, by their id's hash.
pub const SESSIONS: &str = "_pigeon/console/site-sessions/";

fn ticket_at(id: &str) -> String {
    format!("{TICKETS}{}.json", hash(id))
}

fn session_at(id: &str) -> String {
    format!("{SESSIONS}{}.json", hash(id))
}

/// A ticket issued: kept until it is taken or expires.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issued {
    pub host: String,
    pub person: String,
    pub expires_ms: i64,
}

/// A site session: who, on which host, until when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteSession {
    pub person: String,
    pub host: String,
    pub created_ms: i64,
    pub expires_ms: i64,
}

/// What a site host's handoff endpoint answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Handoff {
    /// `302` to this location.
    Go(String),
    /// `302` to `next` with this `Set-Cookie`.
    Session { set_cookie: String, next: String },
    /// The site's 404.
    Nothing,
}

/// The audit record of a site session begun: who, for which host, until when.
pub fn session_record(s: &SiteSession) -> pigeon_approvals_audit::Record {
    use pigeon_approvals_audit::{Kind, Record};
    let mut r = Record::new(
        Kind::Call,
        s.created_ms,
        s.person.clone(),
        format!(
            "{} signed in to read {}'s private pages, until {}",
            s.person,
            s.host,
            pigeon_kit::env::format_time(s.expires_ms)
        ),
    );
    r.subjects = vec![format!("site-session:{}", s.host)];
    r.by = Some(s.person.clone());
    r
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// The key tickets are signed with: derived from `MINT_KEY` (never the key itself). None
    /// before the owner has put it there: then no ticket is issued or taken.
    fn ticket_key(&self) -> Option<[u8; 32]> {
        self.mint_key.as_deref().map(handoff::ticket_key)
    }

    /// `GET` [`handoff::TICKET`]`?host=&next=`, with the owner's session: a ticket for `host`,
    /// one of `hosts` (the space's site hosts), and a redirect to its [`handoff::SESSION`]. None
    /// for any other path, or without the owner's session (the path is then the console's, as
    /// any other: refused, or sent to sign in).
    pub async fn site_ticket(
        &self,
        who: &Who,
        req: &Req<'_>,
        env: &Env,
        hosts: &[String],
    ) -> Option<Reply> {
        if req.bare() != handoff::TICKET || !(req.method == "GET" || req.method == "HEAD") {
            return None;
        }
        let Who::Owner(session) = who else {
            return None;
        };
        let host = handoff::param(req.path, "host").map(|h| normal_host(&h));
        let Some(host) = host.filter(|h| hosts.contains(h)) else {
            return Some(Reply::error(404, "not a host of this space's site"));
        };
        let next = handoff::param(req.path, "next")
            .filter(|n| gate::safe_next(n).is_some())
            .unwrap_or_else(|| "/".into());
        let Some(key) = self.ticket_key() else {
            return Some(Reply::error(
                503,
                "no MINT_KEY yet: a site session's ticket is signed with a key derived from it",
            ));
        };
        let (token, t) = handoff::issue(&key, env, &host, &session.person, &next);
        let issued = Issued {
            host: t.host.clone(),
            person: t.person.clone(),
            expires_ms: t.expires_ms,
        };
        if let Err(e) = put_json(self.state, &ticket_at(&t.id), &issued).await {
            return Some(internal(e));
        }
        Some(Reply::Redirect {
            location: handoff::to_site(&host, &token, &t.next),
        })
    }

    /// `GET` [`handoff::SESSION`]`?ticket=` on the site host `host`: the ticket checked (its
    /// key, host and minute) and taken once, a site session kept and audited, its cookie set
    /// and the ticket's `next` gone to. Any failure is [`Handoff::Nothing`].
    pub async fn site_session(&self, path: &str, host: &str, env: &Env) -> Handoff {
        let Some(key) = self.ticket_key() else {
            crate::log("site session: no MINT_KEY");
            return Handoff::Nothing;
        };
        let Some(token) = handoff::param(path, "ticket") else {
            return Handoff::Nothing;
        };
        let t = match handoff::open(&key, &token, host, env.now_ms) {
            Ok(t) => t,
            Err(why) => {
                crate::log(&format!("site session: the ticket is refused ({why:?})"));
                return Handoff::Nothing;
            }
        };
        match take(self.state, &ticket_at(&t.id)).await {
            Ok(Some(_)) => {}
            Ok(None) => {
                crate::log("site session: the ticket was taken already, or never issued");
                return Handoff::Nothing;
            }
            Err(e) => {
                crate::log(&format!("site session: the ticket did not read: {e}"));
                return Handoff::Nothing;
            }
        }
        let id = handoff::session_id(env);
        let s = SiteSession {
            person: t.person.clone(),
            host: t.host.clone(),
            created_ms: env.now_ms,
            expires_ms: env.now_ms + handoff::SESSION_TTL_MS,
        };
        if let Err(e) = put_json(self.state, &session_at(&id), &s).await {
            crate::log(&format!("site session: not kept: {e}"));
            return Handoff::Nothing;
        }
        let audit_id = format!("site-session-{}", &hash(&id)[..12]);
        self.audit(&audit_id, &session_record(&s)).await;
        Handoff::Session {
            set_cookie: handoff::session_cookie(&id),
            next: t.next,
        }
    }

    /// The site session `cookie_header` names, if it is one for `host` and still good at
    /// `now_ms`; none on a headless console, which signs nobody in.
    pub async fn site_session_of(
        &self,
        cookie_header: Option<&str>,
        host: &str,
        now_ms: i64,
    ) -> Option<SiteSession> {
        if self.cfg.headless() {
            return None;
        }
        let id = handoff::session_value(cookie_header)?;
        let (s, _) = get_json::<S, SiteSession>(self.state, &session_at(id))
            .await
            .ok()??;
        (s.expires_ms > now_ms && s.host == normal_host(host)).then_some(s)
    }

    /// [`handoff::SIGN_OUT`]: the site session ended, its cookie cleared, to `/`.
    pub async fn site_sign_out(&self, cookie_header: Option<&str>) -> Handoff {
        if let Some(id) = handoff::session_value(cookie_header)
            && let Err(e) = self.state.delete(&session_at(id)).await
        {
            crate::log(&format!("site sign-out: {e}"));
        }
        Handoff::Session {
            set_cookie: handoff::cleared_cookie(),
            next: "/".into(),
        }
    }
}

#[cfg(test)]
mod tests;
