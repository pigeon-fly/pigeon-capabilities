//! A person's app signed in (docs/apps.md, "Signing in"): OAuth 2.1 with PKCE as
//! `identity.oauth::server` decides it, its clients, codes and tokens kept here.
//!
//! Served only where the record's `apps.publish` has `sign_in` on, on a console with a page,
//! on the console's names; anywhere else none of these paths answers, and the request is
//! refused as today.
//!
//! - **Registering** takes no sign-in, so it is bounded: a body of [`MAX_BODY`], one redirect,
//!   [`apps::CALLBACK`] of this very name, at most [`MAX_PENDING`] clients nobody has allowed,
//!   each gone after [`PENDING_TTL_MS`].
//! - **Allowing** takes the owner's session (the gate, with `next`) and the consent page's
//!   form, whose one-use ticket is bound to that session. The client is the person's from
//!   then on, at most [`MAX_CLIENTS`] of them.
//! - **Tokens**: a code once within 5 minutes, an access token an hour, a refresh token once
//!   within 30 days. A spent refresh token used again ends the client: one of the two that
//!   hold it is not the app. Everything secret is kept by hash.
//! - **Ending** a client ([`Console::end_client`]) takes its record first, without which no
//!   token of it is good, then its tokens and its device.

use pigeon_approvals_audit::{Kind, Record};
use pigeon_identity_oauth::codes as oauth_codes;
use pigeon_identity_oauth::server::{
    self, AuthorizeRequest, CODE_TTL_MS, Client, CodeRecord, Grant, REFRESH_TTL_MS, TokenRecord,
};
use pigeon_identity_oauth::urls::{field, parse_query, with_query};
use pigeon_identity_passkeys::b64url;
use pigeon_kit::{Env, Problem, Problems};
use pigeon_runtime_transport::Http;
use pigeon_web_console::host;
use pigeon_web_console::host::apps::{self, AppRow, Consent};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::auth::SessionRecord;
use super::{Config, Console, Reply, Req, Who, internal, parse};
use crate::apps::AppSettings;
use crate::store::{Store, get_json, put_json, take, update};

pub use pigeon_web_console::host::apps::APP_REVOKE;

/// Clients registered that nobody has allowed.
pub const PENDING: &str = "_pigeon/apps/oauth/pending/";
/// Clients allowed.
pub const CLIENTS: &str = "_pigeon/apps/oauth/clients/";
/// Consent forms shown and not yet sent, by their ticket's hash.
pub const CONSENTS: &str = "_pigeon/apps/oauth/consents/";
/// Codes, access tokens and refresh tokens (by client), by hash.
pub const CODES: &str = "_pigeon/apps/oauth/codes/";
pub const ACCESS: &str = "_pigeon/apps/oauth/access/";
pub const REFRESH: &str = "_pigeon/apps/oauth/refresh/";

/// The largest body any of these paths takes.
pub const MAX_BODY: usize = 4 * 1024;
/// The most clients kept that nobody has allowed, and how long each is.
pub const MAX_PENDING: usize = 32;
pub const PENDING_TTL_MS: i64 = 10 * 60 * 1000;
/// The most clients allowed at once.
pub const MAX_CLIENTS: usize = 20;
/// How long a consent form may be answered.
pub const CONSENT_TTL_MS: i64 = 5 * 60 * 1000;

const ACCESS_PREFIX: &str = "pgn_at_";
const REFRESH_PREFIX: &str = "pgn_rt_";

/// Whether a bearer is an app's access token, by its prefix.
pub fn is_app_token(bearer: &str) -> bool {
    bearer.starts_with(ACCESS_PREFIX)
}

/// The space's app, where it signs in: `sign_in` is on in the record as written, and the
/// console has a page. None is the console of a space without one.
pub fn signs_in(cfg: &Config) -> Option<AppSettings> {
    if cfg.headless() {
        return None;
    }
    let record = pigeon_spaces::parse(&cfg.record_text).ok()?;
    AppSettings::of(&record).filter(|a| a.sign_in)
}

/// Whether `method` at `path` on a console name asks for the association file of an app that
/// signs in: the console's to answer, though the path is outside `/_pigeon/`. Otherwise it is
/// the site's, as any path is.
pub fn associates(cfg: &Config, method: &str, path: &str) -> bool {
    matches!(method, "GET" | "HEAD")
        && crate::lend::bare(path) == apps::ASSOCIATION
        && signs_in(cfg).is_some()
}

/// A client nobody has allowed yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Pending {
    client: Client,
    created_ms: i64,
}

/// A client a person allowed: one app on one device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allowed {
    pub client: Client,
    pub person: String,
    pub allowed_ms: i64,
    /// When it last had tokens.
    pub seen_ms: i64,
    /// When its sign-in ends unless it has tokens again.
    pub until_ms: i64,
    /// Its one good access token, by hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<String>,
}

/// A consent form shown: what it allows, to whom it was shown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Asked {
    request: AuthorizeRequest,
    client: Client,
    person: String,
    /// The session it was shown to.
    session: String,
    expires_ms: i64,
}

/// A code, and whom its tokens are for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Code {
    code: CodeRecord,
    person: String,
}

/// A refresh token, and whether it was used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Refresh {
    token: TokenRecord,
    #[serde(default)]
    spent: bool,
}

/// Whether `id` is a client's as made here: 24 hexadecimal digits, so safe in a key.
fn is_client_id(id: &str) -> bool {
    id.len() == 24
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn pending_at(id: &str) -> String {
    format!("{PENDING}{id}.json")
}

fn client_at(id: &str) -> String {
    format!("{CLIENTS}{id}.json")
}

fn code_at(hash: &str) -> String {
    format!("{CODES}{hash}.json")
}

fn access_at(hash: &str) -> String {
    format!("{ACCESS}{hash}.json")
}

fn refresh_at(client: &str, hash: &str) -> String {
    format!("{REFRESH}{client}/{hash}.json")
}

fn problems(code: pigeon_kit::Code, message: &str) -> Problems {
    Problems::one(Problem::error(code, message))
}

/// An OAuth endpoint's refusal: the RFC's error word and why.
fn refused(status: u16, p: &Problems) -> Reply {
    Reply::json(status, server::error_body(p))
}

fn failed(e: impl std::fmt::Display) -> Reply {
    crate::log(&format!("oauth: {e}"));
    Reply::json(
        500,
        json!({"error": "server_error", "error_description": "try again"}),
    )
}

fn invalid_grant(why: &str) -> Reply {
    refused(400, &problems(oauth_codes::INVALID_GRANT, why))
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// The answer to an app's sign-in: [`apps::ASSOCIATION`] and the paths under
    /// [`apps::OAUTH`]; none for any other path, and none where no app signs in.
    pub(super) async fn oauth_route(&self, who: &Who, req: &Req<'_>, env: &Env) -> Option<Reply> {
        let path = req.bare();
        if path != apps::ASSOCIATION && !path.starts_with(apps::OAUTH) {
            return None;
        }
        let app = signs_in(self.cfg)?;
        let get = matches!(req.method, "GET" | "HEAD");
        let post = req.method == "POST";
        if req.body.len() > MAX_BODY {
            return Some(refused(
                413,
                &problems(oauth_codes::INVALID_REQUEST, "the body is too large"),
            ));
        }
        match path {
            apps::ASSOCIATION if get => Some(apps::association(&app.team_id, &app.bundle_id)),
            apps::CALLBACK if get => Some(apps::callback()),
            apps::REGISTER if post => {
                Some(self.oauth_register(req, env).await.unwrap_or_else(|r| r))
            }
            apps::TOKEN if post => Some(self.oauth_token(req, env).await.unwrap_or_else(|r| r)),
            apps::REVOKE if post => Some(self.oauth_revoke(req, env).await.unwrap_or_else(|r| r)),
            apps::AUTHORIZE if get => match who {
                Who::Owner(s) => Some(
                    self.oauth_ask(&app, s, req, env)
                        .await
                        .unwrap_or_else(|r| r),
                ),
                Who::Nobody => {
                    let gate = crate::serve::GateRules::of(&self.cfg.settings);
                    Some(apps::go(gate.paths.sign_in(req.path)))
                }
                Who::App { .. } | Who::Proposer { .. } => None,
            },
            apps::AUTHORIZE if post => match who {
                Who::Owner(s) => Some(self.oauth_answer(s, req, env).await.unwrap_or_else(|r| r)),
                _ => None,
            },
            _ => None,
        }
    }

    /// The one redirect a client may register: the callback on this request's console name.
    fn callback_uri(&self) -> String {
        let origin = self.rp.origins.first().map(String::as_str).unwrap_or("");
        format!("{origin}{}", apps::CALLBACK)
    }

    async fn oauth_register(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Reply> {
        let asked: Value = serde_json::from_slice(req.body).map_err(|_| {
            refused(
                400,
                &problems(oauth_codes::INVALID_REQUEST, "the body does not read"),
            )
        })?;
        let asked = server::register(&asked).map_err(|p| refused(400, &p))?;
        if asked.redirect_uris != [self.callback_uri()] {
            return Err(refused(
                400,
                &problems(
                    oauth_codes::INVALID_REDIRECT_URI,
                    "the one redirect is this console's own callback",
                ),
            ));
        }
        let waiting = self
            .sweep(PENDING, PENDING_TTL_MS, env.now_ms)
            .await
            .map_err(failed)?;
        if waiting >= MAX_PENDING {
            return Err(Reply::json(
                429,
                json!({"error": "temporarily_unavailable",
                       "error_description": "too many sign-ins were begun: try again in ten minutes"}),
            ));
        }
        let client = Client {
            id: hex::encode(env.bytes::<12>("pigeon.apps.client")),
            name: asked.client_name,
            redirect_uris: asked.redirect_uris,
        };
        put_json(
            self.state,
            &pending_at(&client.id),
            &Pending {
                client: client.clone(),
                created_ms: env.now_ms,
            },
        )
        .await
        .map_err(failed)?;
        Ok(Reply::json(201, server::registered(&client)))
    }

    /// Deletes what is older than `ttl_ms` under `prefix`; answers how many are left.
    async fn sweep(&self, prefix: &str, ttl_ms: i64, now_ms: i64) -> Result<usize, String> {
        let mut left = 0;
        for l in self.state.list(prefix).await? {
            if l.uploaded_ms.saturating_add(ttl_ms) <= now_ms {
                self.state.delete(&l.key).await?;
            } else {
                left += 1;
            }
        }
        Ok(left)
    }

    /// The client `id` that may be allowed: one that waits, in time, or one allowed before.
    async fn client_to_allow(&self, id: &str, now_ms: i64) -> Result<Option<Client>, String> {
        if !is_client_id(id) {
            return Ok(None);
        }
        if let Some((p, _)) = get_json::<S, Pending>(self.state, &pending_at(id)).await?
            && p.created_ms.saturating_add(PENDING_TTL_MS) > now_ms
        {
            return Ok(Some(p.client));
        }
        Ok(get_json::<S, Allowed>(self.state, &client_at(id))
            .await?
            .map(|(a, _)| a.client))
    }

    /// `GET authorize`, signed in: the consent page, for a request that checks.
    async fn oauth_ask(
        &self,
        app: &AppSettings,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let query = parse_query(req.path.split_once('?').map_or("", |(_, q)| q));
        let id = field(&query, "client_id").unwrap_or("");
        let client = self
            .client_to_allow(id, env.now_ms)
            .await
            .map_err(internal)?;
        // Never sent back with an error: whoever made a request that does not check is told
        // nothing.
        let request = server::authorize(client.as_ref(), &query).map_err(|p| {
            let why = p.iter().next().map(|p| p.message.clone());
            apps::consent_refused(400, &why.unwrap_or_default())
        })?;
        let Some(client) = client else {
            return Err(apps::consent_refused(400, "this client is not registered"));
        };
        // A client allowed on another name keeps its own callback.
        if request.redirect_uri != self.callback_uri() {
            return Err(apps::consent_refused(
                400,
                "the app signs in on another of the console's names",
            ));
        }
        self.sweep(CONSENTS, CONSENT_TTL_MS, env.now_ms)
            .await
            .map_err(internal)?;
        let ticket = b64url(&env.bytes::<32>("pigeon.apps.consent"));
        put_json(
            self.state,
            &format!("{CONSENTS}{}.json", super::hash(&ticket)),
            &Asked {
                request,
                client: client.clone(),
                person: s.person.clone(),
                session: s.id_hash.clone(),
                expires_ms: env.now_ms + CONSENT_TTL_MS,
            },
        )
        .await
        .map_err(internal)?;
        Ok(apps::consent(&Consent {
            space: &self.cfg.space,
            host: &self.rp.id,
            client: &client.name,
            bundle_id: &app.bundle_id,
            ticket: &ticket,
        }))
    }

    /// `POST authorize`: the consent form sent. Its origin is the console's, its ticket is
    /// taken once, and it is this session's.
    async fn oauth_answer(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        if !self.same_origin(req) {
            return Err(apps::consent_refused(403, "not from the console's origin"));
        }
        let form = parse_query(&String::from_utf8_lossy(req.body));
        let gone = || apps::consent_refused(400, "this page was answered, or is too old");
        let ticket = field(&form, "ticket").unwrap_or("");
        let taken = take(
            self.state,
            &format!("{CONSENTS}{}.json", super::hash(ticket)),
        )
        .await
        .map_err(internal)?
        .ok_or_else(gone)?;
        let asked: Asked = serde_json::from_slice(&taken).map_err(|_| gone())?;
        if asked.expires_ms <= env.now_ms || asked.session != s.id_hash || asked.person != s.person
        {
            return Err(gone());
        }
        if field(&form, "answer") != Some("allow") {
            let mut fields = vec![("error", "access_denied")];
            if let Some(state) = &asked.request.state {
                fields.push(("state", state.as_str()));
            }
            return Ok(apps::go(with_query(&asked.request.redirect_uri, &fields)));
        }
        self.allow(&asked, env).await?;
        self.sweep(CODES, CODE_TTL_MS, env.now_ms)
            .await
            .map_err(internal)?;
        let (code, to) = server::grant_code(env, &asked.request);
        put_json(
            self.state,
            &code_at(&code.hash),
            &Code {
                code,
                person: asked.person,
            },
        )
        .await
        .map_err(internal)?;
        Ok(apps::go(to))
    }

    /// The client is the person's from now on.
    async fn allow(&self, asked: &Asked, env: &Env) -> Result<(), Reply> {
        let id = &asked.client.id;
        let kept = self.apps_kept().await.map_err(internal)?;
        let (ended, live): (Vec<_>, Vec<_>) = kept.iter().partition(|a| a.until_ms <= env.now_ms);
        for a in ended.iter().filter(|a| a.client.id != *id) {
            self.end_client(&a.client.id).await.map_err(internal)?;
        }
        let before = kept.iter().find(|a| a.client.id == *id);
        if before.is_none() && live.len() >= MAX_CLIENTS {
            return Err(apps::consent_refused(
                409,
                "too many apps are signed in: revoke one in Settings first",
            ));
        }
        // Another person's sign-in on the same client ends whole.
        if before.is_some_and(|a| a.person != asked.person) {
            self.end_client(id).await.map_err(internal)?;
        }
        put_json(
            self.state,
            &client_at(id),
            &Allowed {
                client: asked.client.clone(),
                person: asked.person.clone(),
                allowed_ms: env.now_ms,
                seen_ms: env.now_ms,
                // The code's time; tokens make it a refresh token's.
                until_ms: env.now_ms + CODE_TTL_MS,
                access: None,
            },
        )
        .await
        .map_err(internal)?;
        self.state.delete(&pending_at(id)).await.map_err(internal)?;
        let mut record = Record::new(
            Kind::Call,
            env.now_ms,
            asked.person.clone(),
            format!(
                "{} let the app {} sign in (client {id})",
                asked.person, asked.client.name
            ),
        );
        record.by = Some(asked.person.clone());
        self.audit(&format!("app-{id}-{}", env.now_ms), &record)
            .await;
        Ok(())
    }

    async fn oauth_token(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Reply> {
        let form = parse_query(&String::from_utf8_lossy(req.body));
        let grant = server::grant(&form).map_err(|p| refused(400, &p))?;
        match &grant {
            Grant::AuthorizationCode {
                code, client_id, ..
            } => {
                let kept = take(self.state, &code_at(&server::hash(code)))
                    .await
                    .map_err(failed)?
                    .and_then(|b| serde_json::from_slice::<Code>(&b).ok());
                server::check_code(kept.as_ref().map(|c| &c.code), &grant, env.now_ms)
                    .map_err(|p| refused(400, &p))?;
                let person = kept.map(|c| c.person).unwrap_or_default();
                // Signed in again: what it held before is not good any more.
                self.delete_all(&format!("{REFRESH}{client_id}/"))
                    .await
                    .map_err(failed)?;
                self.issue(client_id, &person, env).await
            }
            Grant::RefreshToken {
                refresh_token,
                client_id,
            } => {
                let gone = || invalid_grant("the refresh token is unknown or has expired");
                if !is_client_id(client_id) {
                    return Err(gone());
                }
                let key = refresh_at(client_id, &server::hash(refresh_token));
                let mut first = false;
                let kept = update(self.state, &key, |r: &mut Refresh| {
                    first = !r.spent;
                    r.spent = true;
                    Ok(first)
                })
                .await
                .map_err(failed)?;
                let Some(kept) = kept else {
                    return Err(gone());
                };
                if !first {
                    self.end_client(client_id).await.map_err(failed)?;
                    self.app_ended(
                        client_id,
                        &kept.token.service_user_id,
                        "a refresh token was used twice",
                        env,
                    )
                    .await;
                    return Err(gone());
                }
                server::check_refresh(Some(&kept.token), &grant, env.now_ms)
                    .map_err(|p| refused(400, &p))?;
                self.issue(client_id, &kept.token.service_user_id, env)
                    .await
            }
            Grant::TokenExchange(_) => Err(refused(
                400,
                &problems(
                    oauth_codes::UNSUPPORTED_GRANT_TYPE,
                    "only a code or a refresh token",
                ),
            )),
        }
    }

    /// New tokens for a client that is still `person`'s, in place of its old access token. The
    /// client's record names the access token before it is kept, so one ended meanwhile gets
    /// none that is good.
    async fn issue(&self, id: &str, person: &str, env: &Env) -> Result<Reply, Reply> {
        let (tokens, answer) = server::issue_pair(env, id, person);
        let hash_of = |kind: &str| tokens.iter().find(|t| t.kind == kind);
        let (Some(access), Some(refresh)) = (hash_of("access"), hash_of("refresh")) else {
            return Err(failed("no tokens were made"));
        };
        let (mut mine, mut old) = (false, None);
        update(self.state, &client_at(id), |a: &mut Allowed| {
            mine = a.person == person;
            if mine {
                old = a.access.replace(access.hash.clone());
                a.seen_ms = env.now_ms;
                a.until_ms = env.now_ms + REFRESH_TTL_MS;
            }
            Ok(mine)
        })
        .await
        .map_err(failed)?;
        if !mine {
            return Err(invalid_grant("the app is no longer signed in"));
        }
        if let Some(old) = old {
            self.state.delete(&access_at(&old)).await.map_err(failed)?;
        }
        // A spent token is kept while it could still be used, to tell when it is used again.
        self.sweep(&format!("{REFRESH}{id}/"), REFRESH_TTL_MS, env.now_ms)
            .await
            .map_err(failed)?;
        put_json(self.state, &access_at(&access.hash), access)
            .await
            .map_err(failed)?;
        put_json(
            self.state,
            &refresh_at(id, &refresh.hash),
            &Refresh {
                token: refresh.clone(),
                spent: false,
            },
        )
        .await
        .map_err(failed)?;
        if !self.state.has(&client_at(id)).await.map_err(failed)? {
            self.state
                .delete(&access_at(&access.hash))
                .await
                .map_err(failed)?;
            self.end_client(id).await.map_err(failed)?;
            return Err(invalid_grant("the app is no longer signed in"));
        }
        Ok(Reply::json(200, answer))
    }

    /// `POST revoke` (RFC 7009): the client whose token it is ends. It always answers 200, so
    /// it tells nobody whether a token was good.
    async fn oauth_revoke(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Reply> {
        let form = parse_query(&String::from_utf8_lossy(req.body));
        let token = field(&form, "token").unwrap_or("");
        let client = field(&form, "client_id").unwrap_or("");
        let hash = server::hash(token);
        let found = if is_app_token(token) {
            get_json::<S, TokenRecord>(self.state, &access_at(&hash))
                .await
                .map_err(failed)?
                .map(|(t, _)| t)
        } else if token.starts_with(REFRESH_PREFIX) && is_client_id(client) {
            get_json::<S, Refresh>(self.state, &refresh_at(client, &hash))
                .await
                .map_err(failed)?
                .map(|(r, _)| r.token)
        } else {
            None
        };
        if let Some(t) = found.filter(|t| t.expires_ms > env.now_ms) {
            self.end_client(&t.client_id).await.map_err(failed)?;
            self.app_ended(&t.client_id, &t.service_user_id, "it signed out", env)
                .await;
        }
        Ok(Reply::json(200, json!({})))
    }

    /// Whose access token `token` is: an app allowed and not ended, its one good token, in
    /// time, where the space's app still signs in.
    pub(super) async fn app_of(&self, token: &str, now_ms: i64) -> Option<Who> {
        signs_in(self.cfg)?;
        let hash = server::hash(token);
        let (t, _) = get_json::<S, TokenRecord>(self.state, &access_at(&hash))
            .await
            .ok()??;
        if t.kind != "access" || t.hash != hash || t.expires_ms <= now_ms {
            return None;
        }
        let (a, _) = get_json::<S, Allowed>(self.state, &client_at(&t.client_id))
            .await
            .ok()??;
        (a.access.as_deref() == Some(hash.as_str()) && a.person == t.service_user_id).then_some(
            Who::App {
                person: a.person,
                client: t.client_id,
            },
        )
    }

    /// The clients allowed, newest first.
    pub async fn apps_kept(&self) -> Result<Vec<Allowed>, String> {
        let keys: Vec<String> = self
            .state
            .list(CLIENTS)
            .await?
            .into_iter()
            .map(|l| l.key)
            .collect();
        let mut out: Vec<Allowed> = super::index::values::<S, Allowed>(self.state, &keys)
            .await?
            .into_iter()
            .map(|(_, a)| a)
            .collect();
        out.sort_by_key(|a| -a.allowed_ms);
        Ok(out)
    }

    async fn delete_all(&self, prefix: &str) -> Result<(), String> {
        for l in self.state.list(prefix).await? {
            self.state.delete(&l.key).await?;
        }
        Ok(())
    }

    /// Ends client `id`: its record first, then its tokens and its device.
    pub async fn end_client(&self, id: &str) -> Result<(), String> {
        if !is_client_id(id) {
            return Ok(());
        }
        let access = get_json::<S, Allowed>(self.state, &client_at(id))
            .await?
            .and_then(|(a, _)| a.access);
        self.state.delete(&client_at(id)).await?;
        if let Some(h) = access {
            self.state.delete(&access_at(&h)).await?;
        }
        self.delete_all(&format!("{REFRESH}{id}/")).await?;
        if let Some(key) = super::push::device_key(id) {
            self.state.delete(&key).await?;
        }
        Ok(())
    }

    async fn app_ended(&self, id: &str, person: &str, why: &str, env: &Env) {
        let mut record = Record::new(
            Kind::Revoked,
            env.now_ms,
            person.to_owned(),
            format!("the app's sign-in ended (client {id}): {why}"),
        );
        record.by = Some(person.to_owned());
        self.audit(&format!("app-{id}-{}-ended", env.now_ms), &record)
            .await;
    }

    /// Settings' Revoke ([`APP_REVOKE`]).
    pub(super) async fn app_revoke(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        #[derive(Deserialize)]
        struct Body {
            id: String,
        }
        let b: Body = parse(req.body)?;
        if !is_client_id(&b.id) || !self.state.has(&client_at(&b.id)).await.map_err(internal)? {
            return Err(Reply::error(404, "no such app"));
        }
        self.end_client(&b.id).await.map_err(internal)?;
        self.app_ended(&b.id, &s.person, "revoked in Settings", env)
            .await;
        Ok(Reply::json(200, json!({"ok": true})))
    }

    /// Settings' Apps.
    pub(super) async fn apps_view(&self, now_ms: i64) -> Result<Reply, Reply> {
        let kept = self.apps_kept().await.map_err(internal)?;
        let rows: Vec<AppRow<'_>> = kept
            .iter()
            .filter(|a| a.until_ms > now_ms)
            .map(|a| AppRow {
                id: &a.client.id,
                name: &a.client.name,
                allowed_ms: a.allowed_ms,
                seen_ms: a.seen_ms,
                until_ms: a.until_ms,
            })
            .collect();
        Ok(host::section(
            apps::apps_section(&rows, now_ms),
            Some(rows.len()),
        ))
    }
}
