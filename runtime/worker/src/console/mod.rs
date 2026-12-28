//! The console: passkeys, sessions, the owner's page, proposals and their approval, and the
//! executor that applies an approved plan on a key minted for it (N5).
//!
//! Everything here comes after the lender's signature, and before sign-in answers exactly what
//! the lender answers for a name it never gave: the one refusal (`gate::refused_page`, an empty
//! 404) for every path but the sign-in page at `gate::PATH` (`/_pigeon/gate/`), a fresh
//! challenge of the same shape, and `gate::refused()` for every failed verify or enrolment.
//! Worker secrets a selection names are entered with the passkey ([`secrets`]).
//! Signed in, the page goes to [`Config::page`] (the settings' `console_path`, else `/console/`,
//! or `/` on a lent name that serves no site).
//! Only three things are let past without a session, each with its own secret: the gate's
//! enrolment with a one-time code (the first passkey, `gate::ENROL_OPTIONS` and `gate::ENROL`,
//! [`auth`]), a proposer key (the command line's `propose`), and the gate's sign-in itself.
//!
//! Beside host plans, a proposal may carry a capability write's subject ([`writes`], plan.md B3:
//! `<space>:buckets.hydrate.start`): filed with `approvals`, approved with the same passkey
//! ceremony, checked again by the executor and handed to the capability once.
//! The runs it starts are shown, stopped (the session is enough), abandoned and restarted
//! from the page ([`runs`], plan.md B5).
//! A delegate's proposer key may approve one for the owner under a grant the owner made with
//! the passkey, held before it runs and stoppable until then ([`grants`], plan.md B7).
//!
//! A headless console (`console = "headless"`, [`Config::page`] none) keeps the proposals and
//! the executor and drops the rest: no page, no session, no owner's route, the gate's endpoints
//! answered as the decoy's. Its proposals are approved from other platforms (federation's
//! `approve_in`), and a console with a page does not approve one that would make it headless.
//! The command line's secrets are proposed and put there as on a console with a page, and
//! approved, or their slots cleared, from an approver's console (`federation::secrets`).
//! Its import runs are read, stopped, abandoned and proposed from an approver's console
//! (`federation::runs`, plan.md F3).
//!
//! A person's app signs in with OAuth ([`oauth`], docs/apps.md), reads the console's contract
//! and answers cards with a fresh passkey ([`contract`]); it reaches no other route.
//!
//! State is JSON under `_pigeon/console/` in the data bucket (before `[buckets]`, the site
//! bucket; [`crate::store`]): challenges
//! (one use, five minutes), sessions (12 hours, kept by the hash of their id), passkeys,
//! proposer keys (by hash), proposals, the tokens the executor minted (never a value), the
//! executor's snapshot of the account, the enrolment state and the executor's lock (both made
//! by the bootstrap and only replaced conditionally).

pub mod auth;
pub mod contract;
pub mod domains;
pub mod git;
pub mod grants;
pub mod imports;
pub mod index;
pub mod land;
pub mod oauth;
pub mod page;
pub mod proposals;
pub mod push;
pub mod pushes;
pub mod reads;
pub mod retry;
pub mod run;
pub mod runs;
pub mod secrets;
pub mod site;
pub mod writes;

use pigeon_cloud_cloudflare::machine::executor::Executor;
use pigeon_identity_passkeys::RelyingParty;
use pigeon_kit::Env;
use pigeon_kit::declare::Offer;
use pigeon_runtime_transport::Http;
use pigeon_spaces::host::HostSettings;
use pigeon_spaces_host::Space;
use pigeon_spaces_plan::host::proposal::Inputs;
use pigeon_web_routes::gate;
use serde::Deserialize;

use crate::copy::Want;
use crate::keys;
use crate::store::Store;
use pigeon_approvals::record::Via;
use pigeon_web_console::host::copies::{
    COPY_ABANDON, COPY_CHECK, COPY_COMPARE, COPY_RESUME, COPY_RETRY, COPY_STATUS, COPY_STOP,
};

pub use pigeon_cloud_tokens::proposal::{MAX_PENDING, PROPOSAL_TTL_MS};
pub use pigeon_web_console::host::{
    CSP, CSS, JS, OWNER, PAGE, PASSKEY_REMOVE_BEGIN, PASSKEY_REMOVE_FINISH, PROPOSER_TTL_MS, Reply,
    Req, SESSION_TTL_MS, STAGE_MAX, State, VIEW, Who, at, bearer, hash,
};

/// What the console runs with: the space as the Worker serves it.
#[derive(Clone, Debug)]
pub struct Config {
    pub space: String,
    /// The space's record: whom it trusts and shares with, read on every federated call.
    pub record: pigeon_spaces::Record,
    pub account: String,
    pub worker: Option<String>,
    pub settings: HostSettings,
    /// The record's and the settings' text, for the executor's snapshot.
    pub record_text: String,
    pub settings_text: String,
    /// The Worker's forward destination (`FORWARD_TO`), uploaded again with it.
    pub forward_to: Option<String>,
    /// What the runtime carries, to plan with.
    pub offer: Offer,
    /// The console name's relying party: RP ID the name, its one origin `https://<name>`, the
    /// federation identity (the issuer of every assertion this space signs).
    pub rp: RelyingParty,
    /// Every name the console answers on, each its own relying party (`Space::console_names`,
    /// plan.md L4): [`Config::rp`] first. A request is answered with its host's
    /// ([`Config::party`]); a session, a passkey and a challenge belong to one.
    pub parties: Vec<RelyingParty>,
    /// The path of the console's page: the settings' `console_path`, else `/console/`, or `/`
    /// on a lent name that serves no site (spaces.host's `console_page`, plan.md E3). None for
    /// a headless console: no page, no sign-in, no owner's routes; proposals approved only
    /// from other platforms.
    pub page: Option<String>,
    /// The route table's digest (`/_pigeon/version`'s `routes`), for the status read.
    pub routes: String,
    /// The route table itself, not compiled: what a panel's read is given as `$table`
    /// ([`contract`]). None when it does not make one.
    pub table: Option<pigeon_web_routes::Table>,
}

impl Config {
    /// The console of `space`, on the lent name `name`.
    pub fn new(
        space: &Space,
        record_text: &str,
        settings_text: &str,
        forward_to: Option<String>,
        name: &str,
    ) -> Result<Config, String> {
        let rp = RelyingParty::for_console(name, &format!("https://{name}"))
            .map_err(|p| p.to_string())?;
        // The console name first, then every other name the space has (each once).
        let mut names = vec![name.to_ascii_lowercase()];
        for n in space.console_names() {
            let n = n.to_ascii_lowercase();
            if !names.contains(&n) {
                names.push(n);
            }
        }
        let mut parties = vec![rp.clone()];
        parties.extend(
            pigeon_web_console::host::domains::console_parties(&names[1..])
                .map_err(|p| p.to_string())?,
        );
        Ok(Config {
            space: space.record.id.clone(),
            record: space.record.clone(),
            account: space.account_id(None).map_err(|p| p.to_string())?,
            worker: space.worker(),
            settings: space.settings.clone(),
            record_text: record_text.to_owned(),
            settings_text: settings_text.to_owned(),
            forward_to,
            offer: space.offer.clone(),
            rp,
            parties,
            page: space
                .settings
                .serves_console_page()
                .then(|| space.console_page().to_owned()),
            routes: space
                .routes()
                .and_then(|r| r.digest())
                .map_err(|p| p.to_string())?,
            table: contract::table(space),
        })
    }

    /// Whether the console is headless: it serves no page and signs nobody in.
    pub fn headless(&self) -> bool {
        self.page.is_none()
    }

    /// The console name's origin, `https://<console_name>`: the federation issuer.
    pub fn origin(&self) -> &str {
        self.rp.origins.first().map(String::as_str).unwrap_or("")
    }

    /// The relying party of the console name `host` (any letter case), if it is one.
    pub fn party(&self, host: &str) -> Option<&RelyingParty> {
        let host = host.trim_end_matches('.');
        self.parties
            .iter()
            .find(|p| p.id.eq_ignore_ascii_case(host))
    }

    /// Every console name, the console name first.
    pub fn names(&self) -> Vec<String> {
        self.parties.iter().map(|p| p.id.clone()).collect()
    }

    /// Whether `origin` is one of the console names' origins: an audience this space answers
    /// to (the issuer, or an alias a peer's `[[trust]]` row lists).
    pub fn answers_to(&self, origin: &str) -> bool {
        self.parties
            .iter()
            .any(|p| p.origins.iter().any(|o| o == origin))
    }

    /// The space a proposal's inputs make, refused unless it is this one, in this account.
    pub fn load(&self, inputs: &Inputs) -> Result<Space, String> {
        self.load_with(inputs, &self.offer)
    }

    /// [`Config::load`] with `offer` in place of this build's (a release's, plan.md D1).
    pub fn load_with(&self, inputs: &Inputs, offer: &Offer) -> Result<Space, String> {
        inputs.check().map_err(|p| p.to_string())?;
        let f = self.forward_to.clone();
        let space = Space::load(&inputs.record, &inputs.host, offer, &|v| {
            (v == pigeon_cloud_cloudflare::machine::run::FORWARD_TO)
                .then(|| f.clone())
                .flatten()
        })
        .map_err(|p| p.to_string())?;
        let account = space.account_id(None).map_err(|p| p.to_string())?;
        if space.record.id != self.space || account != self.account {
            return Err("the proposal is for another space or account".into());
        }
        Ok(space)
    }

    /// The executor's jobs' common inputs, at `now_ms`.
    pub fn executor(&self, now_ms: i64) -> Executor {
        Executor {
            account: self.account.clone(),
            space: self.space.clone(),
            worker: self.worker.clone(),
            forward_to: self.forward_to.clone(),
            now_ms,
            offer: self.offer.clone(),
            bound: None,
        }
    }
}

/// The console over its buckets, with the Worker's secrets.
pub struct Console<'a, S, H> {
    pub cfg: &'a Config,
    /// The relying party of the name this request is for: [`Config::rp`] unless
    /// [`Console::on`] chose another of the console's names.
    pub rp: &'a RelyingParty,
    /// Where the console keeps its objects (`_pigeon/`): the data bucket, or before
    /// `[buckets]` the site bucket.
    pub state: &'a S,
    /// The mail, for its count: the data bucket under `mail/`, or the mail bucket.
    pub mail: &'a S,
    /// Every other bucket the Worker is bound to, by name, for the executor (a site's
    /// publish).
    pub buckets: Vec<(String, &'a S)>,
    /// The audit bucket, when there is one: a record per decision and per run.
    pub audit: Option<&'a S>,
    /// Proposals approved by this request, for the Worker to hand to the executor's object.
    pub queued: std::cell::RefCell<Vec<String>>,
    /// Whether this request asked the executor to read the account now.
    pub read_now: std::cell::Cell<bool>,
    /// Whether this request asked something of an import (`crate::copy`): the executor is
    /// woken to do it now.
    pub wake_copies: std::cell::Cell<bool>,
    /// Orders for the `Importer` made by this request or alarm, for its maker to send
    /// ([`imports`]).
    pub imports: std::cell::RefCell<Vec<imports::Order>>,
    /// The proposals this request filed for the owner's passkey, for its maker to push to the
    /// owner's devices once it has answered ([`push`]).
    pub waiting: std::cell::RefCell<Vec<push::Waiting>>,
    /// The content bucket, when bound: the imports' blobs and run files. `DATA`, or `CONTENT`
    /// when the settings name one (plan.md B10).
    pub content: Option<&'a S>,
    /// The imported buckets bound (`IMPORTED_<n>`, plan.md S5), by name: what a read grant
    /// reads by the role `imported` (`buckets.read`, plan.md Q).
    pub imported: Vec<(String, &'a S)>,
    /// The executor's API calls.
    pub http: &'a H,
    /// `MINT_KEY`, once the owner has put it there.
    pub mint_key: Option<String>,
    /// `ENROL`: the enrolment code's hash and expiry.
    pub enrol: Option<String>,
    /// `TRUST_KEY`, for a federating space: what it signs assertions to other platforms with.
    pub trust_key: Option<String>,
    /// `LEND_KEY`, for a registry: what it signs its delegations with (plan.md L4).
    pub lend_key: Option<String>,
    /// The path of the console's page on the name this request is for: [`Config::page`], or
    /// `/` on the own lease's name, which serves no site (plan.md L4, as E3 on a lent name).
    pub page: Option<&'a str>,
    /// What the owner's page shows from the trusted spaces of other platforms, read before it
    /// is rendered ([`Console::peer_reads`]).
    pub peers: Vec<pigeon_web_console::host::federation::PeerRead>,
    /// The Worker's clock in milliseconds, for `server-timing` ([`Console::mark`]); none
    /// where time does not pass (tests).
    pub clock: Option<fn() -> f64>,
    /// Each phase of this request and how long it took, and what was counted on the way.
    pub timing: std::cell::RefCell<Vec<(&'static str, f64)>>,
    pub counted: std::cell::RefCell<Vec<(&'static str, usize)>>,
    pub since: std::cell::Cell<f64>,
}

impl<'a, S, H> Console<'a, S, H> {
    /// A console keeping its objects in `state`, mail in `mail`, and nothing else bound.
    pub fn new(cfg: &'a Config, state: &'a S, mail: &'a S, http: &'a H) -> Self {
        Console {
            cfg,
            rp: &cfg.rp,
            state,
            mail,
            buckets: Vec::new(),
            audit: None,
            queued: Default::default(),
            read_now: Default::default(),
            wake_copies: Default::default(),
            imports: Default::default(),
            waiting: Default::default(),
            content: None,
            imported: Vec::new(),
            http,
            mint_key: None,
            enrol: None,
            trust_key: None,
            lend_key: None,
            page: cfg.page.as_deref(),
            peers: Vec::new(),
            clock: None,
            timing: Default::default(),
            counted: Default::default(),
            since: Default::default(),
        }
    }

    /// The console as it answers a request for `host`: that console name's relying party, for
    /// its passkeys, challenges, sign-in and origin. A host that is not one of the console's
    /// names keeps the console name's (a borrower's lent name before plan L).
    pub fn on(mut self, host: &str) -> Self {
        if let Some(p) = self.cfg.party(host) {
            self.rp = p;
        }
        self
    }

    /// The other console names than this request's: where Settings offers a passkey.
    pub fn other_names(&self) -> Vec<String> {
        self.cfg
            .names()
            .into_iter()
            .filter(|n| *n != self.rp.id)
            .collect()
    }

    /// Starts the clock: the first phase is timed from now.
    pub fn start(&self, clock: fn() -> f64) -> &Self {
        self.since.set(clock());
        self
    }

    /// Ends the phase `name`: the time since the last one ended (or the clock started).
    pub fn mark(&self, name: &'static str) {
        let now = self.clock.map_or(0.0, |c| c());
        let took = if self.clock.is_some() {
            now - self.since.get()
        } else {
            0.0
        };
        self.since.set(now);
        self.timing.borrow_mut().push((name, took));
    }

    /// Counts `n` of `what` on the way (`server-timing`'s descriptions).
    pub fn note(&self, what: &'static str, n: usize) {
        self.counted.borrow_mut().push((what, n));
    }

    /// Whether this request asked for a read now, taken.
    pub fn take_read_now(&self) -> bool {
        self.read_now.replace(false)
    }

    /// Asks the `Importer` for `order` once this request or alarm is done.
    pub fn order(&self, order: imports::Order) {
        self.imports.borrow_mut().push(order);
    }

    /// The orders for the `Importer`, taken.
    pub fn take_orders(&self) -> Vec<imports::Order> {
        std::mem::take(&mut *self.imports.borrow_mut())
    }

    /// The ids approved by this request, taken.
    pub fn take_queued(&self) -> Vec<String> {
        std::mem::take(&mut *self.queued.borrow_mut())
    }
}

impl<S: Store, H> Console<'_, S, H> {
    /// How many bucket operations this request asked for (the mail bucket's too, when it is
    /// another).
    pub fn ops(&self) -> usize {
        let mail = if std::ptr::eq(self.state, self.mail) {
            0
        } else {
            self.mail.ops()
        };
        self.state.ops() + mail
    }

    /// The `server-timing` of this request's answer: each phase, then the bucket operations.
    pub fn server_timing(&self) -> String {
        page::server_timing(&self.timing.borrow(), self.ops(), &self.counted.borrow())
    }

    /// Keeps `record` in the audit bucket, if there is one; a failure is logged, never
    /// stops what it records.
    pub async fn audit(&self, id: &str, record: &pigeon_approvals_audit::Record) {
        let Some(a) = self.audit else { return };
        let key = record.key(id);
        if let Err(e) = crate::store::put_json(a, &key, record).await {
            crate::log(&format!("audit {key} not kept: {e}"));
        }
    }
}

/// The value of the gate's cookie in a `Cookie` header.
pub fn cookie_value(header: Option<&str>) -> Option<&str> {
    gate::session_value(header)
}

fn parse<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, Reply> {
    Reply::parse(body)
}

/// What the owner's `GET` of a path gets from the console's page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageAnswer {
    /// The page itself.
    Page,
    /// A redirect to the page: from the page without its last slash, and from `/console` and
    /// `/console/` when they reach the console (the page's path before `console_path`).
    Redirect,
}

/// The owner's `GET` of `path` (bare, no query) when the console's page is at `page`.
pub fn page_answer(page: &str, path: &str, get: bool) -> Option<PageAnswer> {
    if !get {
        return None;
    }
    let slashless = page.strip_suffix('/').filter(|p| !p.is_empty());
    if path == page {
        Some(PageAnswer::Page)
    } else if Some(path) == slashless || path == "/console" || path == PAGE {
        Some(PageAnswer::Redirect)
    } else {
        None
    }
}

/// Whether `path` (bare) is one of a proposer's routes ([`Console::route`] for a proposer):
/// the account, the status, the stage, proposals (host plans and capability writes), the read
/// asked for, the dry plan, the grants and a delegate's approval under one, and a secret's
/// hash proposed and its value put, and a stopped run's continuation proposed.
pub fn proposer_path(path: &str) -> bool {
    matches!(
        path,
        "/_pigeon/console/account"
            | STATUS
            | "/_pigeon/stage/missing"
            | "/_pigeon/console/proposals"
            | pigeon_runtime_transport::console::READ_PATH
            | proposals::PLAN_PATH
            | writes::WRITE_PATH
            | grants::GRANTS
            | secrets::SECRET_PROPOSE
            | secrets::SECRET_PUT
            | runs::RUN_RESTART
            | retry::RUN_FAILURES
            | retry::RUN_RETRY
            | COPY_STATUS
            | COPY_STOP
            | COPY_RESUME
            | COPY_ABANDON
            | COPY_COMPARE
            | git::TOKEN_PATH
            | land::LAND_PATH
            | crate::apps::STATUS
    ) || reads::PATHS.contains(&path)
        || crate::export::ROUTES.contains(&path)
        || crate::dehydrate::ROUTES.contains(&path)
        || crate::transcode::ROUTES.contains(&path)
        || grants::approve_delegated_id(path).is_some()
        || path
            .strip_prefix('/')
            .is_some_and(|k| k.starts_with(keys::STAGE))
}

/// The status read: the Worker's version and the proposals' outcomes, for the command line.
pub const STATUS: &str = pigeon_runtime_transport::console::STATUS_PATH;

/// How many proposals the status read lists, newest first.
pub const STATUS_PROPOSALS: usize = 20;

/// One of the console's own errors as a reply.
pub(crate) fn internal(e: impl std::fmt::Display) -> Reply {
    Reply::internal(e)
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// Who the request comes from: a session, a proposer key, or nobody.
    /// An app's token says so by its prefix, and is an app or nobody: never the session of a
    /// cookie beside it, which may do more.
    pub async fn who(&self, req: &Req<'_>, now_ms: i64) -> Who {
        if let Some(token) = bearer(req.authorization).filter(|t| oauth::is_app_token(t)) {
            return self.app_of(token, now_ms).await.unwrap_or(Who::Nobody);
        }
        if let Some(v) = cookie_value(req.cookie)
            && let Some(s) = self.session_of(v, now_ms).await
        {
            return Who::Owner(s);
        }
        if let Some(key) = bearer(req.authorization)
            && let Some(id) = self.proposer_of(key, now_ms).await
        {
            return Who::Proposer { id };
        }
        Who::Nobody
    }

    /// The console's answer, or none: then the request is refused (no session) or the
    /// site's (the owner's session). Nothing is answered here for anyone it is not for. A
    /// headless console answers no owner's route: only a proposer's.
    pub async fn route(&self, who: &Who, req: &Req<'_>, env: &Env) -> Option<Reply> {
        let path = req.bare();
        let get = req.method == "GET" || req.method == "HEAD";
        let post = req.method == "POST";
        // An app's sign-in and the contract (docs/apps.md): none of it on a headless console,
        // nor without `sign_in` for anyone but the owner.
        if let Some(r) = self.oauth_route(who, req, env).await {
            return Some(r);
        }
        if let Some(r) = self.contract_route(who, req, env).await {
            return Some(r);
        }
        match who {
            Who::Nobody => None,
            // An app reaches the contract and nothing else.
            Who::App { .. } => None,
            Who::Proposer { id } => self.proposer_route(id, req, env).await,
            Who::Owner(session) => {
                let page = self.page?;
                if post && !self.same_origin(req) {
                    return Some(Reply::error(403, "not from the console's origin"));
                }
                match page_answer(page, path, get) {
                    Some(PageAnswer::Page) => {
                        return Some(self.page(env).await.unwrap_or_else(|r| r));
                    }
                    Some(PageAnswer::Redirect) => {
                        return Some(Reply::Redirect {
                            location: page.into(),
                        });
                    }
                    None => {}
                }
                match (path, get, post) {
                    (p, true, _) if p.starts_with(VIEW) => {
                        Some(self.view(session, req, env).await.unwrap_or_else(|r| r))
                    }
                    (JS, true, _) => Some(page::js()),
                    (CSS, true, _) => Some(page::css()),
                    ("/_pigeon/console/approve/begin", _, true) => Some(
                        self.approve_begin(session, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    ("/_pigeon/console/approve/finish", _, true) => Some(
                        self.approve_finish(session, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    ("/_pigeon/console/reject", _, true) => {
                        Some(self.reject(session, req, env).await.unwrap_or_else(|r| r))
                    }
                    ("/_pigeon/console/passkeys/begin", _, true) => {
                        Some(self.passkey_begin(session, env).await.unwrap_or_else(|r| r))
                    }
                    ("/_pigeon/console/passkeys/finish", _, true) => Some(
                        self.passkey_finish(session, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    (domains::DOMAIN_BEGIN | domains::DOMAIN_FINISH, _, true) => Some(
                        self.passkey_domain(session, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    (PASSKEY_REMOVE_BEGIN | PASSKEY_REMOVE_FINISH, _, true) => Some(
                        self.passkey_remove(session, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    ("/_pigeon/console/proposers", _, true) => {
                        Some(self.proposer_new(req, env).await.unwrap_or_else(|r| r))
                    }
                    ("/_pigeon/console/proposers/revoke", _, true) => {
                        Some(self.proposer_revoke(req).await.unwrap_or_else(|r| r))
                    }
                    (secrets::SECRET_BEGIN, _, true) => Some(
                        self.secret_begin(session, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    (secrets::SECRET_FINISH, _, true) => Some(
                        self.secret_finish(session, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    (grants::GRANT_BEGIN, _, true) => Some(
                        self.grant_begin(session, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    (grants::GRANT_FINISH, _, true) => Some(
                        self.grant_finish(session, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    // Ending an app's sign-in only narrows: signed in is enough.
                    (oauth::APP_REVOKE, _, true) => Some(
                        self.app_revoke(session, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    // Revoking a grant and stopping a held approval only narrow: signed in
                    // is enough (open question 25).
                    (grants::GRANT_REVOKE, _, true) => Some(
                        self.grant_revoke(session, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    (grants::PROPOSAL_STOP, _, true) => Some(
                        self.proposal_stop(session, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    // Clearing a slot only narrows: signed in is enough.
                    (secrets::SECRET_CLEAR, _, true) => Some(
                        self.secret_clear(session, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    (secrets::SECRET_APPROVE_BEGIN | secrets::SECRET_APPROVE_FINISH, _, true) => {
                        Some(
                            self.secret_approve(session, req, env)
                                .await
                                .unwrap_or_else(|r| r),
                        )
                    }
                    // Hydrations (plan.md B5): stopping and abandoning only narrow, so the session
                    // is enough; a restart is proposed, for the passkey.
                    (runs::RUN_STOP, _, true) => {
                        Some(self.run_stop(session, req, env).await.unwrap_or_else(|r| r))
                    }
                    (runs::RUN_HALT, _, true) => {
                        Some(self.run_halt(session, req, env).await.unwrap_or_else(|r| r))
                    }
                    (runs::RUN_ABANDON, _, true) => Some(
                        self.run_abandon(session, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    (runs::RUN_RESTART, _, true) => Some(
                        self.run_restart(OWNER, req, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    (runs::RUN_CHECK, _, true) => {
                        Some(self.run_check(req, env).await.unwrap_or_else(|r| r))
                    }
                    // Imports (plan.md S4): stopping, resuming within the approved time and
                    // abandoning take the session; a start is proposed, for the passkey.
                    (COPY_STOP, _, true) => Some(
                        self.copy_ask(Want::Stop, req, &session.person, Via::Session, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    (COPY_RESUME, _, true) => Some(
                        self.copy_ask(Want::Resume, req, &session.person, Via::Session, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    (COPY_ABANDON, _, true) => Some(
                        self.copy_ask(Want::Abandon, req, &session.person, Via::Session, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    (COPY_COMPARE, _, true) => Some(
                        self.copy_ask(Want::Compare, req, &session.person, Via::Session, env)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    (COPY_CHECK, _, true) => {
                        Some(self.copy_check(req, env).await.unwrap_or_else(|r| r))
                    }
                    // A retry into an ended run's bucket is proposed, for the passkey.
                    (COPY_RETRY, _, true) => {
                        Some(self.copy_retry(OWNER, req, env).await.unwrap_or_else(|r| r))
                    }
                    // A read grant revoked (plan.md Q): it only narrows, so the session is
                    // enough.
                    (reads::REVOKE_PATH, _, true) => Some(
                        self.read_revoke(&session.person, req, env.now_ms)
                            .await
                            .unwrap_or_else(|r| r),
                    ),
                    ("/_pigeon/console/signout", _, true) => {
                        Some(self.sign_out(req).await.unwrap_or_else(|r| r))
                    }
                    _ => self.proposer_route(OWNER, req, env).await,
                }
            }
        }
    }

    /// What a proposer (and the owner) may do: read the snapshot and the status, stage,
    /// propose a host plan or a capability write (a run's continuation among them).
    async fn proposer_route(&self, id: &str, req: &Req<'_>, env: &Env) -> Option<Reply> {
        let path = req.bare();
        let get = req.method == "GET";
        let post = req.method == "POST";
        let r = match (path, get, post) {
            ("/_pigeon/console/account", true, _) => self.snapshot_reply().await,
            (STATUS, true, _) => self.status_reply(env.now_ms).await,
            (crate::apps::STATUS, true, _) => self.apps_status().await,
            ("/_pigeon/stage/missing", _, true) => self.stage_missing(req).await,
            (p, _, true)
                if p.strip_prefix('/')
                    .is_some_and(|k| k.starts_with(keys::STAGE)) =>
            {
                self.stage(&p[1 + keys::STAGE.len()..], req).await
            }
            ("/_pigeon/console/proposals", _, true) => self.propose(id, req, env).await,
            (writes::WRITE_PATH, _, true) => self.propose_write(id, req, env).await,
            (proposals::PLAN_PATH, _, true) => self.dry_plan(req, env).await,
            (grants::GRANTS, true, _) => self.grants_reply(env.now_ms).await,
            (p, _, true) if grants::approve_delegated_id(p).is_some() => {
                let proposal = grants::approve_delegated_id(p).unwrap_or_default();
                self.approve_delegated(id, proposal, req, env).await
            }
            (pigeon_runtime_transport::console::READ_PATH, _, true) => {
                self.ask_zones(req, env).await
            }
            // A headless console's secrets are approved by its approvers, from their own
            // consoles (`federation::secrets`).
            (secrets::SECRET_PROPOSE, _, true) => self.secret_propose(id, req, env).await,
            (secrets::SECRET_PUT, _, true) => self.secret_put(req, env).await,
            // A stopped run's continuation, proposed (plan.md I2): it reads the run's job and
            // checkpoint here, which a proposer can't, and files it as any proposer's write.
            (runs::RUN_RESTART, _, true) => self.run_restart(id, req, env).await,
            // An ended run's failures read, and their retry proposed (0.22.1): keys, sizes
            // and problems only, never bytes.
            (retry::RUN_FAILURES, _, true) => self.run_failures(req).await,
            (retry::RUN_RETRY, _, true) => self.run_retry(id, req, env).await,
            // Imports (plan.md S4), for `pigeon import`: read, and stopped, resumed within the
            // approved time or abandoned as the owner's session may.
            (COPY_STATUS, _, true) => self.copy_status(req).await,
            (COPY_STOP, _, true) => self.copy_ask(Want::Stop, req, id, Via::Session, env).await,
            (COPY_RESUME, _, true) => {
                self.copy_ask(Want::Resume, req, id, Via::Session, env)
                    .await
            }
            (COPY_ABANDON, _, true) => {
                self.copy_ask(Want::Abandon, req, id, Via::Session, env)
                    .await
            }
            (COPY_COMPARE, _, true) => {
                self.copy_ask(Want::Compare, req, id, Via::Session, env)
                    .await
            }
            // Exports (`crate::export`), for `pigeon export` and the page: read, stopped (it
            // narrows) and a stopped run's continuation proposed.
            (p, _, true) if crate::export::ROUTES.contains(&p) => {
                self.export_route(id, req, env).await
            }
            // Dehydrates (`crate::dehydrate`), for `pigeon dehydrate` and the page: read,
            // stopped (it narrows), started, continued and restored as proposals.
            (p, _, true) if crate::dehydrate::ROUTES.contains(&p) => {
                self.dehydrate_route(id, req, env).await
            }
            // Transcodes (`crate::transcode`), for `pigeon transcode` and the page.
            (p, _, true) if crate::transcode::ROUTES.contains(&p) => {
                self.transcode_route(id, req, env).await
            }
            // A space's git host in Artifacts (plan.md A2, A5).
            (git::TOKEN_PATH, _, true) => self.git_token(id, req, env).await,
            (land::LAND_PATH, _, true) => self.git_land(id, req, env).await,
            // Reads under a read grant (plan.md Q): each checked against the key's grants.
            (p, _, _) if reads::PATHS.contains(&p) => {
                return self
                    .bucket_route(id, req, env)
                    .await
                    .map(|r| r.unwrap_or_else(|r| r));
            }
            _ => return None,
        };
        Some(r.unwrap_or_else(|r| r))
    }

    pub(crate) fn same_origin(&self, req: &Req<'_>) -> bool {
        req.origin
            .is_some_and(|o| self.rp.origins.iter().any(|r| r == o))
    }
}

#[cfg(test)]
mod tests;
