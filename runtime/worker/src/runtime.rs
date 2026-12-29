//! The Worker's events, bound to workers-rs: `fetch`, `email` and `scheduled`, for a lender
//! or a borrower as the space's settings say.
//!
//! Bindings (the upload's metadata): with `[buckets]`, each bucket by its role (`SITE` the
//! site, public files at their path and private ones under `_private/`, `DATA` mail under
//! `mail/` and the host's objects under `_pigeon/`, `AUDIT` the audit records, and `CONTENT`
//! what `buckets.hydrate` copies in, only when `[buckets] content` names one: without it the
//! imports go into `DATA`, plan.md B10) and `EXECUTOR`, the executor's Durable Object, and
//! `IMPORTER`, the importer's, for a space importing buckets; before it, `SITE` (the site bucket, the host's objects in it)
//! and `MAIL` (the mail bucket). `PIGEON_SPACE` (the record and settings; `PIGEON_SPACE_2`… when long) and `FORWARD_TO`
//! (plain text; unset, mail is stored, not forwarded). Secrets, kept by every upload: a lender's `LEND_KEY` (signs what it
//! forwards to a lent name, and a registry's delegations); a borrower's `ENROL` (the enrolment code's hash) and `MINT_KEY`
//! (the executor's parent key, put there by the owner alone); a federating space's `TRUST_KEY`
//! (the ES256 key it signs assertions to other platforms with, made by an apply).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use futures_util::StreamExt;
use pigeon_cloud_cloudflare as cf;
use pigeon_content::Head;
use pigeon_email_receive::Context as MailContext;
use pigeon_kit::Env as KitEnv;
use pigeon_spaces_names::MailForwarding;
use pigeon_spaces_names::delegation::Delegation;
use pigeon_spaces_names::lend::{self as names, Answer, Back, Leases, Lender, Signed};
use pigeon_web_routes::gate::{self as routes_gate, Page};
use pigeon_web_routes::handoff;
use worker::{
    ByteStream, CacheMode, Conditional, Context, Env, Fetch, ForwardableEmailMessage, Headers,
    HttpMetadata, Method, Object, Range, Request, RequestInit, RequestRedirect, Response, Result,
    UploadedPart, event,
};

use crate::console::{self, Console, Reply, Req};
use crate::gate::{Passkeys, Verdict};
use crate::lend::{self, Verified};
use crate::mail::{self, Arrived, Done, Incoming, SHA256_META};
use crate::serve::{self, Decision, OwnName};
use crate::space::{Served, served};
use crate::store::{Got, Listed, Store};

/// The binding the space is read from.
/// The binding the forward destination is read from.
const FORWARD_TO: &str = pigeon_cloud_cloudflare::machine::run::FORWARD_TO;

pub(crate) fn now_ms() -> i64 {
    worker::Date::now().as_millis() as i64
}

/// The clock a console's `server-timing` is kept by (it moves only across I/O in a Worker).
fn clock_ms() -> f64 {
    worker::js_sys::Date::now()
}

fn var(env: &Env, name: &str) -> Option<String> {
    env.var(name)
        .ok()
        .map(|v| v.to_string())
        .filter(|v| !v.trim().is_empty())
        .map(|v| v.trim().to_owned())
}

fn secret(env: &Env, name: &str) -> Option<String> {
    env.secret(name)
        .ok()
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())
}

/// The space this Worker serves; none (logged) when it does not read.
pub(crate) fn space(env: &Env) -> Option<Rc<Served>> {
    let text = pigeon_cloud_cloudflare::machine::run::joined_space(|n| {
        env.var(n).ok().map(|v| v.to_string())
    });
    match served(text, var(env, FORWARD_TO)) {
        Ok(s) => Some(s),
        Err(e) => {
            worker::console_log!("the space does not read: {e}");
            None
        }
    }
}

/// The env a challenge is drawn from: the clock and 32 bytes of the runtime's randomness.
fn kit_env() -> Result<KitEnv> {
    let mut entropy = [0u8; 32];
    getrandom::getrandom(&mut entropy).map_err(|e| worker::Error::RustError(e.to_string()))?;
    Ok(KitEnv {
        now_ms: now_ms(),
        entropy,
    })
}

// Buckets by what they hold.

/// Whether the space's buckets are bound by role (`[buckets]`).
fn by_role(s: &Served) -> bool {
    s.space.settings.buckets.is_some()
}

/// The binding of bucket `name`: by its role, or before `[buckets]`, `MAIL` for the mail
/// bucket and `SITE` for any other.
fn binding_of(s: &Served, name: &str) -> &'static str {
    match &s.space.settings.buckets {
        Some(b) => b
            .role(name)
            .map(pigeon_spaces::host::Role::binding)
            .unwrap_or("DATA"),
        None if name == s.space.settings.mail_bucket => "MAIL",
        None => "SITE",
    }
}

/// The bucket a site is served from: `SITE`, with `[buckets]` or before it. Every read of it
/// goes through [`site_object`].
fn site_bucket(env: &Env) -> Result<worker::Bucket> {
    env.bucket("SITE")
}

/// Where the host keeps its own objects: `DATA`, or before `[buckets]` `SITE`.
pub(crate) fn state_store(env: &Env, s: &Served) -> Result<R2> {
    Ok(R2::new(
        env.bucket(if by_role(s) { "DATA" } else { "SITE" })?,
        "",
    ))
}

/// The bucket that holds the space's content by hash (`HostSettings::content_role`); none when
/// the Worker binds none.
pub(crate) fn content_bucket(env: &Env, s: &Served) -> Option<worker::Bucket> {
    let role = s.space.settings.content_role()?;
    env.bucket(role.binding()).ok()
}

/// Where mail is kept: `DATA` under `mail/`, or before `[buckets]` `MAIL`.
fn mail_binding(env: &Env, s: &Served) -> Result<(worker::Bucket, &'static str)> {
    if by_role(s) {
        Ok((env.bucket("DATA")?, s.space.settings.mail_prefix()))
    } else {
        Ok((env.bucket("MAIL")?, ""))
    }
}

/// What the console works on, owned: its state, the mail, the other bound buckets by name,
/// the audit bucket; and the content bucket, where the console reads the imports' run files.
struct Stores {
    state: R2,
    mail: R2,
    named: Vec<(String, R2)>,
    audit: Option<R2>,
    /// `buckets.hydrate`'s destination (plan.md, B4, B10): `DATA`, or `CONTENT` when the
    /// settings still name a content bucket and the Worker is bound to it.
    content: Option<R2>,
    /// The imported buckets the Worker is bound to (`IMPORTED_<n>`), by name: read under a
    /// read grant (plan.md Q).
    imported: Vec<(String, R2)>,
}

impl Stores {
    fn of(env: &Env, s: &Served) -> Result<Stores> {
        let (mail, prefix) = mail_binding(env, s)?;
        let mut named = Vec::new();
        let mut audit = None;
        let mut content = None;
        if let Some(b) = &s.space.settings.buckets {
            use pigeon_spaces::host::Role;
            for (role, name) in b.all() {
                match role {
                    Role::Site => {
                        named.push((name.to_owned(), R2::new(env.bucket(role.binding())?, "")))
                    }
                    Role::Audit => audit = Some(R2::new(env.bucket(role.binding())?, "")),
                    Role::Content | Role::Data => {}
                }
            }
            // The imports' bucket (B10): `DATA` unless `[buckets] content` names one. A Worker
            // uploaded before a named one was bound has no `CONTENT`: none.
            if let Some(role) = s.space.settings.content_role() {
                content = env.bucket(role.binding()).ok().map(|b| R2::new(b, ""));
            }
        }
        // `IMPORTED_<n>`, in the order the settings name them (plan.md S5).
        let imported = s
            .space
            .settings
            .buckets
            .iter()
            .flat_map(|b| b.imported.iter().enumerate())
            .filter_map(|(n, name)| {
                let binding = pigeon_spaces::host::imported_binding(n);
                env.bucket(&binding)
                    .ok()
                    .map(|b| (name.clone(), R2::new(b, "")))
            })
            .collect();
        Ok(Stores {
            state: state_store(env, s)?,
            mail: R2::new(mail, prefix),
            named,
            audit,
            content,
            imported,
        })
    }
}

/// A fixed answer with exactly its headers (a gate answer's own content policy among them;
/// nothing of the site's is added). An empty body (the refusal's) is sent as no body, for
/// `GET` and `HEAD` alike, so both go out the same.
fn page(p: &Page, head: bool) -> Result<Response> {
    let h = Headers::new();
    for (k, v) in &p.headers {
        h.set(k, v)?;
    }
    let r = if head || p.body.is_empty() {
        Response::empty()?
    } else {
        Response::ok(p.body.clone())?
    };
    Ok(r.with_status(p.status).with_headers(h))
}

/// The one refusal (`serve::refused`), at once: a borrower's, whose lender holds it to the
/// floor.
fn refuse_now() -> Result<Response> {
    page(&serve::refused(), false)
}

/// Waits out what is left of `names::MIN_REFUSAL_MS` since the request arrived at
/// `arrived_ms`. The isolate's clock moves only across I/O, so an answer made without any
/// waits the whole floor.
async fn floor(arrived_ms: i64) {
    let ms = names::refusal_wait_ms(arrived_ms, now_ms());
    if ms > 0 {
        worker::Delay::from(std::time::Duration::from_millis(ms as u64)).await;
    }
}

/// The one refusal, a lender's: not before the floor.
async fn refuse(arrived_ms: i64) -> Result<Response> {
    floor(arrived_ms).await;
    refuse_now()
}

fn plain(status: u16, text: &str) -> Result<Response> {
    let h = Headers::new();
    h.set("content-type", "text/plain; charset=utf-8")?;
    h.set("cache-control", "no-store")?;
    Ok(Response::ok(text)?.with_status(status).with_headers(h))
}

fn json(status: u16, body: &serde_json::Value) -> Result<Response> {
    let h = Headers::new();
    h.set("content-type", "application/json")?;
    Ok(Response::ok(body.to_string())?
        .with_status(status)
        .with_headers(h))
}

fn security(headers: &Headers, s: &Served) -> Result<()> {
    for (k, v) in serve::security_headers(s.csp()) {
        headers.set(k, v)?;
    }
    Ok(())
}

fn redirect(s: &Served, location: &str, status: u16, cache: &str) -> Result<Response> {
    let h = Headers::new();
    h.set("location", location)?;
    h.set("cache-control", cache)?;
    security(&h, s)?;
    Ok(Response::empty()?.with_status(status).with_headers(h))
}

fn object_headers(s: &Served, obj: &Object, key: &str, behind: bool) -> Result<Headers> {
    let h = Headers::new();
    let meta = obj.http_metadata();
    h.set(
        "content-type",
        meta.content_type
            .as_deref()
            .unwrap_or_else(|| serve::content_type(key)),
    )?;
    if behind {
        // Behind the gate nothing is cached by others.
        h.set("cache-control", "private, no-store")?;
    } else {
        h.set(
            "cache-control",
            meta.cache_control
                .as_deref()
                .unwrap_or(s.space.settings.static_cache.as_str()),
        )?;
    }
    h.set("etag", &obj.http_etag())?;
    security(&h, s)?;
    Ok(h)
}

/// Whether `req` is one its lender forwarded (a borrower's lent name or protected origin):
/// answered privately, with a lent name's one 404.
fn behind_lender(s: &Served, req: &Request) -> bool {
    let host = req
        .url()
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();
    s.behind_lender(&host)
}

/// The site's object at `key` as a response for a visitor with `session` or without, honouring
/// `If-None-Match`; none when it is missing. The one way the site bucket is read: the keys
/// [`serve::site_keys`] gives, in order (`_private/<key>` first with a session, never without
/// one; never a `_pigeon/` key). What comes from `_private/`, and anything sent to a visitor with
/// a session, is `private, no-store`. With `sign_in`, the page (a 404's) carries that link.
async fn site_object(
    s: &Served,
    req: &Request,
    env: &Env,
    key: &str,
    status: u16,
    session: bool,
    sign_in: Option<&str>,
) -> Result<Option<Response>> {
    let bucket = site_bucket(env)?;
    let etag = req.headers().get("if-none-match")?;
    for k in serve::site_keys(key, session) {
        let mut get = bucket.get(&k);
        if let (Some(tag), 200) = (&etag, status) {
            get = get.only_if(Conditional {
                etag_does_not_match: Some(tag.trim_matches('"').to_owned()),
                ..Default::default()
            });
        }
        let Some(obj) = get.execute().await? else {
            continue;
        };
        let private = session || k.starts_with(pigeon_web::PRIVATE_PREFIX);
        let headers = object_headers(s, &obj, key, private || behind_lender(s, req))?;
        let head = req.method() == Method::Head;
        return Ok(Some(match (obj.body(), sign_in) {
            // An object without a body answered a condition: not modified.
            (None, _) => Response::empty()?.with_status(304).with_headers(headers),
            (Some(_), _) if head => Response::empty()?.with_status(status).with_headers(headers),
            (Some(body), Some(href)) => {
                let html = String::from_utf8_lossy(&body.bytes().await?).into_owned();
                headers.delete("etag")?;
                Response::ok(pigeon_web_routes::handoff::with_link(&html, href))?
                    .with_status(status)
                    .with_headers(headers)
            }
            (Some(body), None) => Response::from_body(body.response_body()?)?
                .with_status(status)
                .with_headers(headers),
        }));
    }
    Ok(None)
}

/// The 404: a lent name's fixed one, or a lender's with the site's 404 page when `with_page`
/// (read as any page is, for the visitor), with the sign-in link `sign_in`.
async fn not_found(
    s: &Served,
    req: &Request,
    env: &Env,
    with_page: bool,
    sign_in: Option<&str>,
    session: bool,
) -> Result<Response> {
    if with_page
        && let Some(r) =
            site_object(s, req, env, serve::NOT_FOUND_PAGE, 404, session, sign_in).await?
    {
        return Ok(r);
    }
    if behind_lender(s, req) {
        return page(&serve::not_found(), false);
    }
    let h = Headers::new();
    h.set("content-type", "text/plain; charset=utf-8")?;
    h.set("cache-control", "no-store")?;
    security(&h, s)?;
    Ok(Response::ok("Not found")?.with_status(404).with_headers(h))
}

/// What the site answers for a decision about it, for visitor `v` (decided before any read).
async fn site(
    s: &Served,
    req: &Request,
    env: &Env,
    d: Decision,
    v: &serve::Visitor,
) -> Result<Response> {
    match d {
        Decision::MethodNotAllowed => {
            let h = Headers::new();
            h.set("allow", "GET, HEAD")?;
            Ok(Response::empty()?.with_status(405).with_headers(h))
        }
        Decision::Redirect {
            location,
            status,
            cache,
        } => redirect(s, &location, status, &cache),
        Decision::SignIn { location } => redirect(s, &location, 302, "no-store"),
        Decision::Version => Response::from_json(&serde_json::json!({
            "space": s.id(),
            "routes": s.routes_digest,
            "worker": env!("CARGO_PKG_VERSION"),
        })),
        Decision::NotFound { page, sign_in } => {
            not_found(s, req, env, page, sign_in.as_deref(), v.session).await
        }
        Decision::Object { key, index } => {
            if let Some(r) = site_object(s, req, env, &key, 200, v.session, None).await? {
                return Ok(r);
            }
            if let Some(dir) = index {
                let bucket = site_bucket(env)?;
                for k in serve::site_keys(&dir.key, v.session) {
                    if bucket.head(&k).await?.is_some() {
                        // Signed in, the directory may be a private one: kept by no cache.
                        let cache = if v.session {
                            "private, no-store"
                        } else {
                            "public, max-age=3600"
                        };
                        return redirect(s, &dir.location, 301, cache);
                    }
                }
            }
            let path = path_and_query(req)?;
            match serve::on_miss(&s.gate, v, &path) {
                Decision::SignIn { location } => redirect(s, &location, 302, "no-store"),
                Decision::NotFound { page, sign_in } => {
                    not_found(s, req, env, page, sign_in.as_deref(), v.session).await
                }
                _ => not_found(s, req, env, true, None, v.session).await,
            }
        }
        // The gate's decisions are a borrower's, answered before the site.
        Decision::Gate
        | Decision::Refused
        | Decision::Challenge
        | Decision::Verify
        | Decision::EnrolOptions
        | Decision::Enrol
        | Decision::Mail => {
            let method = req.method().to_string();
            let path = req.path();
            let p = serve::borrower_page(&d, &method, &path, &s.gate.paths)
                .unwrap_or_else(serve::refused);
            page(&p, method == "HEAD")
        }
    }
}

/// The request's path with its `?query`.
fn path_and_query(req: &Request) -> Result<String> {
    let url = req.url()?;
    Ok(match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    })
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, ctx: Context) -> Result<Response> {
    let arrived = now_ms();
    // A media container's read of its source: the only request it can make.
    if let Some(answer) = crate::transcoder::source(&req, &env, &ctx).await? {
        return Ok(answer);
    }
    let Some(s) = space(&env) else {
        return plain(404, "Not found");
    };
    let host = req.url()?.host_str().unwrap_or_default().to_owned();
    if s.behind_lender(&host) {
        borrower(req, &env, &s, &ctx).await
    } else {
        lender(req, &env, &s, &ctx, arrived).await
    }
}

// The lender.

/// How long an isolate keeps the lease table it read.
pub const LEASES_TTL_MS: i64 = 30_000;

thread_local! {
    static LEASES: RefCell<Option<(i64, Rc<Leases>)>> = const { RefCell::new(None) };
}

/// The lease table, read from `SITE` at most every [`LEASES_TTL_MS`]; empty until one is
/// written (every name then answers as never given). A table that does not read keeps the one
/// before.
async fn leases(env: &Env, s: &Served) -> Rc<Leases> {
    let now = now_ms();
    let cached = LEASES.with(|c| c.borrow().clone());
    if let Some((at, l)) = &cached
        && now - at < LEASES_TTL_MS
    {
        return l.clone();
    }
    let read = async {
        let (binding, key) = match &s.space.settings.leases {
            Some(l) => (binding_of(s, &l.bucket), l.key.as_str()),
            None => ("SITE", names::LEASES_KEY),
        };
        let Some(obj) = env.bucket(binding)?.get(key).execute().await? else {
            return Ok::<_, worker::Error>(Some(Leases::default()));
        };
        let Some(body) = obj.body() else {
            return Ok(Some(Leases::default()));
        };
        let bytes = body.bytes().await?;
        Ok(serde_json::from_slice::<Leases>(&bytes).ok())
    };
    let fresh = match read.await {
        Ok(Some(l)) => Rc::new(l),
        Ok(None) | Err(_) => {
            worker::console_log!("lease table: does not read; keeping the last");
            cached.map(|(_, l)| l).unwrap_or_default()
        }
    };
    LEASES.with(|c| *c.borrow_mut() = Some((now, fresh.clone())));
    fresh
}

thread_local! {
    static DELEGATED: RefCell<Option<(i64, Rc<Vec<Delegation>>)>> = const { RefCell::new(None) };
}

/// The registry's delegations in force (plan.md L4), read from the data bucket at most every
/// [`LEASES_TTL_MS`] and verified against `[registry] key`; none for a space without
/// `[registry]` and before the first fetch (nothing a registry names is served then). Kept
/// statements that do not read keep the ones before.
async fn delegations(env: &Env, s: &Served) -> Rc<Vec<Delegation>> {
    let Some(registry) = &s.space.settings.registry else {
        return Rc::default();
    };
    let now = now_ms();
    let cached = DELEGATED.with(|c| c.borrow().clone());
    if let Some((at, d)) = &cached
        && now - at < LEASES_TTL_MS
    {
        return d.clone();
    }
    let read = async {
        let store = state_store(env, s).map_err(|e| e.to_string())?;
        crate::delegations::read(&store).await
    };
    let fresh = match read.await {
        Ok(k) => Rc::new(k.delegations(&registry.key)),
        Err(e) => {
            worker::console_log!("delegations: do not read ({e}); keeping the last");
            cached.map(|(_, d)| d).unwrap_or_default()
        }
    };
    DELEGATED.with(|c| *c.borrow_mut() = Some((now, fresh.clone())));
    fresh
}

/// The lease table as the space may answer from it now: under `[registry]`, only the rows the
/// registry's delegations cover (`crate::delegations::serving`), so a withdrawn or narrowed
/// delegation answers as a name never given at once.
async fn serving(env: &Env, s: &Served) -> Rc<Leases> {
    let table = leases(env, s).await;
    if s.space.settings.registry.is_none() {
        return table;
    }
    let d = delegations(env, s).await;
    Rc::new(crate::delegations::serving(&table, s.id(), true, &d))
}

/// Marks a message received for the lease `host` (`pigeon status` shows it); a failure is
/// logged.
async fn lease_mail_seen(env: &Env, s: &Served, host: &str) {
    let marked = match state_store(env, s) {
        Ok(store) => crate::delegations::mail_seen(&store, host, now_ms()).await,
        Err(e) => Err(e.to_string()),
    };
    if let Err(e) = marked {
        worker::console_log!("mail: the lease's last message was not marked: {e}");
    }
}

fn lend_key(env: &Env) -> Option<Lender> {
    env.secret(names::SECRET)
        .ok()
        .and_then(|s| Lender::from_secret(&s.to_string()))
}

async fn lender(
    req: Request,
    env: &Env,
    s: &Served,
    ctx: &Context,
    arrived: i64,
) -> Result<Response> {
    let url = req.url()?;
    let host = url.host_str().unwrap_or_default().to_owned();
    let path = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    };
    // A name that moved (`[[moved]]`) answers `301` first, before the lease table; federation's
    // endpoints still answer there.
    if let Some(location) = serve::moved(&s.moved, &host, &path) {
        return redirect(s, &location, 301, serve::MOVED_CACHE);
    }
    // A name under an own zone that no route serves, for a space that lends (plan.md L4):
    // its own lease, served here; another space's lease, forwarded; or a name never given. A
    // borrower with a zone that lends nothing answers it with the site's 404.
    if s.lent_host(&host) {
        let table = serving(env, s).await;
        if let Some(cfg) = &s.console
            && table.table.is_own(&host, now_ms())
        {
            return own_lease(req, env, s, cfg, &host, &path, ctx, arrived).await;
        }
        return lent(req, env, &table, &host, &path, arrived, &s.gate.paths).await;
    }
    // The lender's own console, on each of its names (plan.md L4).
    if let Some(cfg) = &s.console
        && cfg.party(&host).is_some()
        && (serve::lender_console_path(&path, cfg.page.as_deref())
            || console::oauth::associates(cfg, req.method().as_ref(), &path))
    {
        return lender_console(req, env, s, cfg, &host, &path, ctx, arrived).await;
    }
    // The site's session handoff, on a site host that is not a console name (plan.md W2).
    if lend::bare(&path).starts_with(handoff::PREFIX) {
        return site_handoff(req, env, s, &host, &path).await;
    }
    let method = req.method().to_string();
    // Who asks is decided first, from the cookie alone: no site object is read before it.
    let v = visitor(env, s, &req, &host).await?;
    let d = serve::decide(&s.routes, s.primary(), &method, &host, &path, &v, &s.gate);
    site(s, &req, env, d, &v).await
}

/// Who asks for the site on `host`: signed in by the console's session on a console name, by
/// a site session (`web.routes::handoff`) on the space's other hosts. Only a request with a
/// cookie is looked up; a headless console, or none, signs nobody in.
async fn visitor(env: &Env, s: &Served, req: &Request, host: &str) -> Result<serve::Visitor> {
    let console_host = s.console.as_ref().is_some_and(|c| c.party(host).is_some());
    let mut v = serve::Visitor {
        session: false,
        console_host,
    };
    let Some(cfg) = s.console.as_ref().filter(|c| !c.headless()) else {
        return Ok(v);
    };
    let Some(cookie) = req.headers().get("cookie")? else {
        return Ok(v);
    };
    let stores = Stores::of(env, s)?;
    let console = console_of(cfg, env, &stores).on(host);
    let now = now_ms();
    v.session = if console_host {
        match console::cookie_value(Some(&cookie)) {
            Some(id) => console.session_of(id, now).await.is_some(),
            None => false,
        }
    } else {
        console
            .site_session_of(Some(&cookie), host, now)
            .await
            .is_some()
    };
    Ok(v)
}

/// The handoff's paths on a site host (`web.routes::handoff`): sign-in sends the visitor to the
/// console's gate; the session endpoint takes a ticket and sets the site session; sign-out ends
/// it. Anything else under the prefix, or a host the space issues no site session for, is the
/// site's 404.
async fn site_handoff(
    req: Request,
    env: &Env,
    s: &Served,
    host: &str,
    path: &str,
) -> Result<Response> {
    let v = serve::Visitor::default();
    let nothing = |req: Request| async move {
        let d = serve::Decision::NotFound {
            page: true,
            sign_in: None,
        };
        site(s, &req, env, d, &v).await
    };
    let Some(cfg) = s.console.as_ref().filter(|c| !c.headless()) else {
        return nothing(req).await;
    };
    let names = cfg.names();
    let host = pigeon_web_routes::names::normal_host(host);
    if !serve::site_hosts(&s.routes, &names).contains(&host) {
        return nothing(req).await;
    }
    let method = req.method().to_string().to_ascii_uppercase();
    let get = method == "GET" || method == "HEAD";
    let cookie = req.headers().get("cookie")?;
    let stores = Stores::of(env, s)?;
    let console = console_of(cfg, env, &stores).on(&host);
    let kit = kit_env()?;
    let answer = match lend::bare(path) {
        handoff::SIGN_IN if get => {
            let next = handoff::param(path, "next").unwrap_or_default();
            console::site::Handoff::Go(handoff::to_console(&cfg.rp.id, &s.gate.paths, &host, &next))
        }
        handoff::SESSION if get => console.site_session(path, &host, &kit).await,
        handoff::SIGN_OUT if get || method == "POST" => {
            console.site_sign_out(cookie.as_deref()).await
        }
        _ => console::site::Handoff::Nothing,
    };
    match answer {
        console::site::Handoff::Go(location) => redirect(s, &location, 302, "no-store"),
        console::site::Handoff::Session { set_cookie, next } => {
            let r = redirect(s, &next, 302, "no-store")?;
            r.headers().set("set-cookie", &set_cookie)?;
            Ok(r)
        }
        console::site::Handoff::Nothing => nothing(req).await,
    }
}

/// A lent name, or one never given: the lease table answers. Every refusal and every gate
/// endpoint's answer, the lender's own or the borrower's, waits for the floor
/// (`names::MIN_REFUSAL_MS`) counted from `arrived`, and a borrower's refusal is replaced by the
/// lender's own, so neither its time nor its headers tell a lease from a name never given.
async fn lent(
    mut req: Request,
    env: &Env,
    table: &Leases,
    host: &str,
    path: &str,
    arrived: i64,
    gate_paths: &routes_gate::Paths,
) -> Result<Response> {
    let cookie = req.headers().get("cookie")?.unwrap_or_default();
    let authorization = req.headers().get("authorization")?.unwrap_or_default();
    let method = req.method();
    let head = method == Method::Head;
    // The body is read whatever the answer, as a forward reads it: a name never given takes an
    // upload as long as a lease does, so how far one gets before the answer tells nothing.
    let body = match method {
        Method::Get | Method::Head => Vec::new(),
        _ => req.bytes().await.unwrap_or_default(),
    };
    let now = now_ms();
    let p = match names::answer_at(
        gate_paths,
        table,
        host,
        method.as_ref(),
        path,
        &cookie,
        &authorization,
        now,
    ) {
        Answer::Proxy(p) => p,
        Answer::Challenge => {
            let (options, _) = routes_gate::challenge(&kit_env()?, host);
            floor(arrived).await;
            return page(&routes_gate::json_page(&options), false);
        }
        a => {
            let fixed = serve::lender_page(&a, method.as_ref(), path, gate_paths)
                .unwrap_or_else(serve::refused);
            if a.waits() {
                floor(arrived).await;
            }
            return page(&fixed, head);
        }
    };
    let Some(key) = lend_key(env) else {
        worker::console_log!("lent name: no LEND_KEY; refused");
        return refuse(arrived).await;
    };
    let signed = Signed::new(method.as_ref(), &p.host, &p.path, now, &body);
    let incoming: Vec<(String, String)> = req.headers().entries().collect();
    let h = Headers::new();
    for (k, v) in names::request_headers(&incoming, &p.drop_cookies, key.headers(&signed)) {
        h.append(&k, &v)?;
    }
    let mut init = RequestInit::new();
    init.with_method(method)
        .with_headers(h)
        .with_redirect(RequestRedirect::Manual);
    if !body.is_empty() {
        init.with_body(Some(
            worker::js_sys::Uint8Array::from(body.as_slice()).into(),
        ));
    }
    let resp = match Fetch::Request(Request::new_with_init(&p.url, &init)?)
        .send()
        .await
    {
        Ok(r) => Some(r),
        Err(e) => {
            worker::console_log!("lent name: the origin did not answer: {e}");
            None
        }
    };
    let status = resp.as_ref().map(Response::status_code);
    let mut resp = resp;
    // A gate lease's 404 is read: empty, it is the borrower's refusal, sent as the lender's own.
    let read_404 = match (&mut resp, p.gated && status == Some(404)) {
        (Some(r), true) => Some(r.bytes().await.unwrap_or_default()),
        _ => None,
    };
    let back = p.back(status, read_404.as_ref().is_none_or(Vec::is_empty));
    let (Some(back), Some(mut resp)) = (back, resp) else {
        return match back {
            Some(_) => refuse(arrived).await,
            None => plain(502, "Bad gateway"),
        };
    };
    let set_cookies: Vec<String> = resp
        .headers()
        .get_all("set-cookie")
        .unwrap_or_default()
        .into_iter()
        .filter(|c| pigeon_spaces_names::plan::set_cookie_passes(c))
        .collect();
    match back {
        Back::Refused => refuse(arrived).await,
        Back::NotSignedIn => {
            floor(arrived).await;
            page(&routes_gate::refused(), false)
        }
        Back::Endpoint => {
            // The borrower's answer in the gate's own headers, as the lender's decoy sends it.
            let status = resp.status_code();
            let mut fixed = routes_gate::json_page(&serde_json::Value::Null);
            fixed.status = status;
            fixed.body = resp.text().await.unwrap_or_default();
            for c in set_cookies {
                fixed.headers.push(("set-cookie".into(), c));
            }
            floor(arrived).await;
            page(&fixed, false)
        }
        Back::Pass => {
            let mut back: Vec<(String, String)> = resp
                .headers()
                .entries()
                .filter(|(k, _)| !k.eq_ignore_ascii_case("set-cookie"))
                .collect();
            for c in resp.headers().get_all("set-cookie").unwrap_or_default() {
                back.push(("set-cookie".into(), c));
            }
            let h = Headers::new();
            for (k, v) in names::response_headers(&back, &p.origin, &p.host) {
                h.append(&k, &v)?;
            }
            Ok(match read_404 {
                Some(bytes) => Response::from_bytes(bytes)?.with_status(404),
                None => resp,
            }
            .with_headers(h))
        }
    }
}

/// Mail for a name under the zone: handed over to its lease's origin, signed; a copy forwarded
/// when the lease names one. Any other address is refused as one never given; a handover that
/// fails throws, so Email Routing answers a temporary failure and the sender retries.
async fn lent_mail(message: ForwardableEmailMessage, env: &Env, s: &Served) -> Result<()> {
    let to = message.to();
    let from = message.from();
    // A borrower with a zone that lends nothing has no lent name to take mail for.
    if !s.lends() {
        message.set_reject("5.1.1 address not found");
        return Ok(());
    }
    let table = serving(env, s).await;
    let now = now_ms();
    if let MailForwarding::Own { domain, .. } = table.table.forward_mail(&to, now) {
        return own_mail(message, env, s, &domain).await;
    }
    let Some(h) = names::mail(&table, &to, now) else {
        message.set_reject("5.1.1 address not found");
        return Ok(());
    };
    let key =
        lend_key(env).ok_or_else(|| worker::Error::RustError("lent mail: no LEND_KEY".into()))?;
    let raw = message.raw_bytes().await?;
    if let Err(why) = hand_over(&key, &h, &raw, &from, &to, now).await {
        worker::console_log!("lent mail: handover failed ({why}); temporary failure");
        return Err(worker::Error::RustError(format!(
            "lent mail: handover failed ({why})"
        )));
    }
    worker::console_log!("lent mail: handed over ({} bytes)", raw.len());
    lease_mail_seen(env, s, &h.host).await;
    let v = |name: &str| var(env, name);
    let first = mail::copy_to(h.forward_to.as_deref(), &v);
    let copies = names::copies(&table, first, std::slice::from_ref(&h.host), &v, now);
    if let Some(e) = send_copies(&message, Some(&key), &copies, &raw, &from, None, now).await {
        worker::console_log!("lent mail: the copy was not sent: {e}");
    }
    Ok(())
}

/// Hands `raw` over to `lease`'s origin, signed with the lending key, enveloped `from` → `to`.
async fn hand_over(
    key: &Lender,
    lease: &names::Handover,
    raw: &[u8],
    from: &str,
    to: &str,
    now: i64,
) -> std::result::Result<(), String> {
    let signed = Signed::mail(&lease.host, now, raw, from, to);
    let headers = Headers::new();
    let e = |e: worker::Error| e.to_string();
    headers.set("content-type", "message/rfc822").map_err(e)?;
    for (k, v) in key.headers(&signed) {
        headers.set(&k, &v).map_err(e)?;
    }
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_headers(headers)
        .with_redirect(RequestRedirect::Manual)
        .with_body(Some(worker::js_sys::Uint8Array::from(raw).into()));
    let status = Fetch::Request(Request::new_with_init(&lease.url, &init).map_err(e)?)
        .send()
        .await
        .map(|r| r.status_code())
        .map_err(e)?;
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(format!("HTTP {status}"))
    }
}

/// Sends a message's copies (`spaces.names::lend::copies`): handed over to this lender's own
/// lent names, since Email Routing refuses a forward back to this Worker, and forwarded out
/// with `headers`. Answers the first that failed, in words; the rest are still tried.
async fn send_copies(
    message: &ForwardableEmailMessage,
    key: Option<&Lender>,
    copies: &[names::Copy],
    raw: &[u8],
    from: &str,
    headers: Option<&Headers>,
    now: i64,
) -> Option<String> {
    let mut failed = None;
    for c in copies {
        let r = match c {
            names::Copy::HandOver { lease, to } => match key {
                Some(key) => hand_over(key, lease, raw, from, to, now)
                    .await
                    .map(|()| worker::console_log!("mail: the copy was handed to {}", lease.host)),
                None => Err("no LEND_KEY".to_owned()),
            },
            names::Copy::Forward(to) => {
                let sent = match headers {
                    Some(h) => message.forward_with_headers(to, &h.0).await,
                    None => message.forward(to).await,
                };
                sent.map(|_| ()).map_err(|e| format!("{e:?}"))
            }
        };
        if let Err(e) = r
            && failed.is_none()
        {
            failed = Some(e);
        }
    }
    failed
}

/// The message's bytes, streamed.
struct Raw(ByteStream);

impl mail::Source for Raw {
    async fn next(&mut self) -> std::result::Result<Option<Vec<u8>>, String> {
        match self.0.next().await {
            None => Ok(None),
            Some(Ok(c)) => Ok(Some(c)),
            Some(Err(e)) => Err(err(e)),
        }
    }
}

#[event(email)]
async fn email(message: ForwardableEmailMessage, env: Env, _ctx: Context) -> Result<()> {
    let Some(s) = space(&env) else {
        message.set_reject("4.3.0 not ready");
        return Ok(());
    };
    if !s.takes_mail_to(&message.to()) {
        // A borrower's lent name's mail arrives only by the lender's handover.
        message.set_reject("5.1.1 address not found");
        return Ok(());
    }
    if s.lent_recipient(&message.to()) {
        return lent_mail(message, &env, &s).await;
    }
    let settings = mail::settings(s.mail.as_ref());
    let cx = MailContext {
        space: s.id().to_owned(),
        primary_zone: Some(s.primary().to_owned()),
        verified: None,
    };
    let loop_marks = message
        .headers()
        .get(pigeon_email_receive::LOOP_HEADER)
        .ok()
        .flatten()
        .into_iter()
        .collect();
    let arrived = Incoming {
        from: message.from(),
        to: message.to(),
        size: message.raw_size() as u64,
        loop_marks,
        at_ms: now_ms(),
    };
    let (b, prefix) = mail_binding(&env, &s)?;
    let bucket = MailBucket(b, prefix);
    let mut raw = Raw(message.raw_byte_stream());
    match mail::receive(&bucket, settings.as_ref(), &cx, &arrived, &mut raw).await {
        Done::Rejected { code, reason } => {
            worker::console_log!(
                "{}",
                pigeon_email_receive::store::log_line("-", arrived.size, "-", &code)
            );
            message.set_reject(&reason);
        }
        Done::Stored {
            item_id,
            forward,
            looped,
            record,
            ..
        } => {
            deliver(
                &message,
                &env,
                &s,
                &bucket,
                &item_id,
                forward.as_ref(),
                looped,
                &record,
                &arrived.from,
            )
            .await?;
        }
    }
    Ok(())
}

/// A stored message's forward, then its delivery record: a copy to one of this lender's lent
/// names is handed over (the message read back from the bucket), anything else forwarded.
#[allow(clippy::too_many_arguments)]
async fn deliver(
    message: &ForwardableEmailMessage,
    env: &Env,
    s: &Served,
    bucket: &MailBucket,
    item_id: &str,
    forward: Option<&pigeon_email_receive::Forward>,
    looped: bool,
    record: &pigeon_email_receive::store::Record,
    from: &str,
) -> Result<()> {
    let mut refused = None;
    if let Some(f) = forward {
        let h = Headers::new();
        h.set(&f.header.name, &f.header.value)?;
        // A copy to one of this lender's lent names is handed over, so the message is
        // read back from the bucket; anything else is forwarded.
        let table = if s.lends() {
            serving(env, s).await
        } else {
            Rc::new(Leases::default())
        };
        let v = |name: &str| var(env, name);
        let copies = names::copies(&table, Some(f.to.clone()), &[], &v, now_ms());
        let handing = copies
            .iter()
            .any(|c| matches!(c, names::Copy::HandOver { .. }));
        let raw = match (&record.message_key, handing) {
            (Some(k), true) => mail::Bucket::read(bucket, k, 0, record.size).await.ok(),
            _ => None,
        };
        refused = if handing && raw.is_none() {
            Some("the message could not be read back to hand its copy over".to_owned())
        } else {
            send_copies(
                message,
                lend_key(env).as_ref(),
                &copies,
                raw.as_deref().unwrap_or_default(),
                from,
                Some(&h),
                now_ms(),
            )
            .await
        };
    }
    let to = forward.map(|f| f.to.as_str());
    let outcome = match (forward, &refused) {
        (Some(_), None) => "forwarded",
        (Some(_), Some(_)) => "forward_failed",
        (None, _) => "stored",
    };
    worker::console_log!(
        "{}",
        pigeon_email_receive::store::log_line(item_id, record.size, &record.mailbox, outcome)
    );
    if let Err(e) = mail::delivered(bucket, record, to, looped, refused.as_deref()).await {
        worker::console_log!("email {item_id} delivery not recorded: {e}");
    }
    Ok(())
}

/// Mail for the space's own lease (`mail@<id>.<zone>`, plan.md L4): kept in its own store as a
/// lender's handover is, then forwarded with the apex's forward, the loop header naming the
/// space ([`mail::own_lease`]). Refused with the crate's reason; a message not stored throws,
/// so Email Routing answers a temporary failure.
async fn own_mail(
    message: ForwardableEmailMessage,
    env: &Env,
    s: &Served,
    domain: &str,
) -> Result<()> {
    let settings = mail::settings(s.mail.as_ref());
    let cx = MailContext {
        space: s.id().to_owned(),
        primary_zone: Some(s.primary().to_owned()),
        verified: None,
    };
    let arrived = Arrived {
        from: message.from(),
        to: message.to(),
        domain: domain.to_owned(),
        at_ms: now_ms(),
    };
    let raw = message.raw_bytes().await?;
    let size = raw.len() as u64;
    let (b, prefix) = mail_binding(env, s)?;
    let bucket = MailBucket(b, prefix);
    match mail::own_lease(&bucket, settings.as_ref(), &cx, &arrived, raw).await {
        Done::Rejected { code, reason } => {
            worker::console_log!(
                "{}",
                pigeon_email_receive::store::log_line("-", size, "-", &code)
            );
            if code == pigeon_email_receive::codes::NOT_STORED.as_str() {
                return Err(worker::Error::RustError(format!(
                    "own lease mail: {reason}"
                )));
            }
            message.set_reject(&reason);
        }
        Done::Stored {
            item_id,
            forward,
            looped,
            record,
            ..
        } => {
            lease_mail_seen(env, s, domain).await;
            deliver(
                &message,
                env,
                s,
                &bucket,
                &item_id,
                forward.as_ref(),
                looped,
                &record,
                &arrived.from,
            )
            .await?;
        }
    }
    Ok(())
}

// The borrower.

fn reply(r: &Reply, head: bool) -> Result<Response> {
    let h = Headers::new();
    for (k, v) in r.headers() {
        h.set(&k, &v)?;
    }
    let resp = if head {
        Response::empty()?
    } else {
        Response::ok(r.body())?
    };
    Ok(resp.with_status(r.status()).with_headers(h))
}

/// A gate endpoint's answer: its JSON with the crate's headers, and a session's cookie.
fn gate_json(body: &serde_json::Value, set_cookie: Option<&str>) -> Result<Response> {
    let mut p = routes_gate::json_page(body);
    if let Some(c) = set_cookie {
        p.headers.push(("set-cookie".into(), c.into()));
    }
    page(&p, false)
}

/// A sign-in's or an enrolment's verdict: the session's cookie and where the sign-in page goes
/// next (the console's page, `next`), or the one refusal.
fn verdict(v: Verdict, next: &str) -> Result<Response> {
    match v {
        Verdict::Refused => page(&routes_gate::refused(), false),
        Verdict::SignedIn { set_cookie } => gate_json(
            &serde_json::json!({"ok": true, "next": next}),
            Some(&set_cookie),
        ),
    }
}

fn console_of<'a>(
    cfg: &'a console::Config,
    env: &Env,
    stores: &'a Stores,
) -> Console<'a, R2, FetchHttp> {
    Console {
        buckets: stores.named.iter().map(|(n, b)| (n.clone(), b)).collect(),
        audit: stores.audit.as_ref(),
        content: stores.content.as_ref(),
        imported: stores
            .imported
            .iter()
            .map(|(n, b)| (n.clone(), b))
            .collect(),
        mint_key: secret(env, crate::keys::MINT_SECRET),
        enrol: secret(env, crate::keys::ENROL_SECRET),
        trust_key: secret(env, pigeon_spaces::trust::SECRET),
        lend_key: secret(env, names::SECRET),
        ..Console::new(cfg, &stores.state, &stores.mail, &FetchHttp)
    }
}

/// The executor's object for this space, when the Worker is bound to one.
fn executor_stub(env: &Env, s: &Served) -> Option<worker::Stub> {
    let ns = env.durable_object(EXECUTOR).ok()?;
    let id = ns.id_from_name(s.id()).ok()?;
    id.get_stub().ok()
}

/// Asks the executor's object to `what` (`enqueue` an approved proposal's id, or `arm` its
/// alarm); a failure is logged: the object's next alarm finds every approved proposal anyway.
async fn tell_executor(env: &Env, s: &Served, what: &str, id: Option<&str>) {
    let Some(stub) = executor_stub(env, s) else {
        return;
    };
    let body = serde_json::json!({ "id": id }).to_string();
    let mut init = RequestInit::new();
    init.with_method(Method::Post).with_body(Some(body.into()));
    let sent = match Request::new_with_init(&format!("https://executor/{what}"), &init) {
        Ok(r) => stub.fetch_with_request(r).await,
        Err(e) => Err(e),
    };
    if let Err(e) = sent {
        worker::console_log!("the executor was not told to {what}: {e}");
    }
}

/// Asks the executor's object to arm its alarm after the answer has gone (`wait_until`): the
/// object sets one only when none is set.
fn arm_later(ctx: &Context, env: &Env, s: &Served) {
    let Some(stub) = executor_stub(env, s) else {
        return;
    };
    ctx.wait_until(async move {
        let mut init = RequestInit::new();
        init.with_method(Method::Post).with_body(Some("{}".into()));
        let sent = match Request::new_with_init("https://executor/arm", &init) {
            Ok(r) => stub.fetch_with_request(r).await,
            Err(e) => Err(e),
        };
        if let Err(e) = sent {
            worker::console_log!("the executor was not told to arm: {e}");
        }
    });
}

/// The importer's object for this space, when the Worker is bound to one.
fn importer_stub(env: &Env, s: &Served) -> Option<worker::Stub> {
    let ns = env.durable_object(IMPORTER).ok()?;
    let id = ns.id_from_name(s.id()).ok()?;
    id.get_stub().ok()
}

/// Gives the importer's object `order` (`/start` or `/stop` with `{"run": …}`); a failure is
/// logged: its alarm takes every run kept `queued` or `stopping` anyway.
async fn tell_importer(stub: &worker::Stub, order: &console::imports::Order) {
    let body = serde_json::json!({ "run": order.run() }).to_string();
    let mut init = RequestInit::new();
    init.with_method(Method::Post).with_body(Some(body.into()));
    let sent = match Request::new_with_init(&format!("https://importer{}", order.path()), &init) {
        Ok(r) => stub.fetch_with_request(r).await,
        Err(e) => Err(e),
    };
    match sent {
        // The watch found no alarm set (0.13.3): logged here too, beside the importer's own.
        Ok(mut r) if matches!(order, console::imports::Order::Wake { .. }) => {
            if r.text().await.is_ok_and(|t| t == "woken") {
                worker::console_log!(
                    "executor: the importer had no alarm set; woken for {}",
                    order.run()
                );
            }
        }
        Ok(_) => {}
        Err(e) => worker::console_log!("the importer was not told {}: {e}", order.path()),
    }
}

/// Sends the console's orders for the importer now (the executor's alarm, the cron).
async fn send_orders(env: &Env, s: &Served, orders: Vec<console::imports::Order>) {
    if orders.is_empty() {
        return;
    }
    let Some(stub) = importer_stub(env, s) else {
        worker::console_log!("no importer to tell: the Worker has no {IMPORTER} binding");
        return;
    };
    for o in &orders {
        tell_importer(&stub, o).await;
    }
}

/// Sends the console's orders for the importer after the answer has gone (`wait_until`).
fn orders_later(ctx: &Context, env: &Env, s: &Served, orders: Vec<console::imports::Order>) {
    if orders.is_empty() {
        return;
    }
    let Some(stub) = importer_stub(env, s) else {
        worker::console_log!("no importer to tell: the Worker has no {IMPORTER} binding");
        return;
    };
    ctx.wait_until(async move {
        for o in &orders {
            tell_importer(&stub, o).await;
        }
    });
}

/// Tells the owner's devices of the proposals this request filed, after the answer has gone
/// (`wait_until`): nothing here fails or delays the proposal. Only for a space whose app has
/// `push` on and whose APNs key is set.
fn pushes_later(
    ctx: &Context,
    env: &Env,
    s: &Served,
    cfg: &console::Config,
    cards: Vec<console::push::Waiting>,
) {
    if cards.is_empty() {
        return;
    }
    let Some((app, slot)) = console::push::pushes(cfg) else {
        return;
    };
    let Some(key) = secret(env, &slot) else {
        worker::console_log!("push: the secret {slot} is not set");
        return;
    };
    let Ok(state) = state_store(env, s) else {
        return;
    };
    ctx.wait_until(async move {
        for line in
            console::push::push_waiting(&state, &FetchApns, &app, &key, &cards, now_ms()).await
        {
            worker::console_log!("{line}");
        }
    });
}

/// What [`console_answer`] made of a request.
enum Answered {
    /// The console answered it.
    Yes(Response),
    /// Not the console's: the site's (or the gate's), for the owner or not.
    No { owner: bool },
    /// Refused: a federation call whose proof does not hold. The one refusal, which a
    /// lender's own name sends after the floor.
    Refused,
}

/// The console on `host` (its relying party's name), for a borrower's signed request or a
/// request to a lender's own name: the gate's endpoints, another platform's federation calls,
/// the owner's and the command line's routes. Shared by both, so a lender's console is a
/// borrower's. This is where a request's console name is decided (plan.md L4): the console
/// answers with `host`'s relying party ([`Console::on`]) when `host` is one of
/// `Space::console_names()`, so each name has its own passkeys, sign-in and sessions; any
/// path that reaches a console name (a lent name verified against its lender, the own lease
/// served in-process) calls this with that name.
#[allow(clippy::too_many_arguments)]
async fn console_answer<'c>(
    env: &Env,
    s: &Served,
    cfg: &'c console::Config,
    host: &str,
    console_page: Option<&'c str>,
    method: &str,
    path: &str,
    body: &[u8],
    header: &dyn Fn(&str) -> Option<String>,
    ctx: &Context,
) -> Result<Answered> {
    let stores = Stores::of(env, s)?;
    let mut console = console_of(cfg, env, &stores).on(host);
    console.page = console_page;
    console.clock = Some(clock_ms);
    console.start(clock_ms);
    let cookie = header("cookie");
    let authorization = header("authorization");
    let origin = header("origin");
    let kit = kit_env()?;
    let creq = Req {
        method,
        path,
        cookie: cookie.as_deref(),
        authorization: authorization.as_deref(),
        origin: origin.as_deref(),
        body,
    };
    // A headless console's passkeys are the decoy's: a fresh challenge, every verify and
    // enrolment refused (`Passkeys for Console`). Signed in, the page goes where the sign-in
    // page was asked to go (its `?next=`, checked), else to the console's.
    let next = routes_gate::next_param(path).unwrap_or_else(|| console_page.unwrap_or("/").into());
    let next = next.as_str();
    match s.gate.paths.endpoint(method, path) {
        Some("challenge") => {
            let options = console.challenge(&kit, host).await;
            return Ok(Answered::Yes(gate_json(&options, None)?));
        }
        Some("verify") => {
            return Ok(Answered::Yes(verdict(
                console.verify(&kit, host, body).await,
                next,
            )?));
        }
        Some("enrol_options") => {
            return Ok(Answered::Yes(
                match console.enrol_options(&kit, body).await {
                    Some(options) => gate_json(&options, None)?,
                    None => page(&routes_gate::refused(), false)?,
                },
            ));
        }
        Some("enrol") => {
            return Ok(Answered::Yes(verdict(
                console.enrol(&kit, body).await,
                next,
            )?));
        }
        _ => {}
    }
    // Another platform's token exchange and calls carry their own proof: no session.
    match console.federation(&creq, &kit).await {
        Some(crate::federation::Federated::Answer(r)) => {
            // A remote approval is the executor's to run, as a local one is.
            for id in console.take_queued() {
                tell_executor(env, s, "enqueue", Some(&id)).await;
            }
            orders_later(ctx, env, s, console.take_orders());
            // A headless console has no owner's page to arm the executor's alarm.
            if cfg.headless() && (200..300).contains(&r.status()) {
                arm_later(ctx, env, s);
            }
            return Ok(Answered::Yes(reply(&r, false)?));
        }
        Some(crate::federation::Federated::Refused(_)) => return Ok(Answered::Refused),
        None => {}
    }
    let who = console.who(&creq, kit.now_ms).await;
    console.mark("session");
    // A plan is made with the registry's delegations as they are now (plan.md L4): fetched
    // first when the last try is more than a minute old. Never tried (the apply that added
    // `[registry]` ran on the Worker before it, whose alarm then waits up to an hour), the
    // first signed-in or proposer request fetches them (runtime 0.13.1).
    if cfg.settings.registry.is_some() && !matches!(who, console::Who::Nobody) && {
        let kept = crate::delegations::read(&stores.state)
            .await
            .unwrap_or_default();
        kept.tried_ms.is_none()
            || (crate::delegations::plans(method, creq.bare()) && kept.due_for_plan(kit.now_ms))
    } {
        for line in console.fetch_delegations(&FetchWeb::of(env, s), &kit).await {
            worker::console_log!("{line}");
        }
    }
    let owner = matches!(who, console::Who::Owner(_));
    let on_page = owner && Some(creq.bare()) == cfg.page.as_deref();
    // A ticket for a site host's session (plan.md W2): the owner's session here is the proof.
    if let Some(r) = console
        .site_ticket(
            &who,
            &creq,
            &kit,
            &serve::site_hosts(&s.routes, &cfg.names()),
        )
        .await
    {
        return Ok(Answered::Yes(reply(&r, method == "HEAD")?));
    }
    // The trusted spaces are read for their view only, after the page.
    if owner && method == "GET" && creq.bare() == pigeon_web_console::host::PEERS {
        console.peers = console.peer_reads(&FetchWeb::of(env, s), &kit).await;
        console.mark("peers");
    }
    if !cfg.headless()
        && let Some(r) = console
            .remote_decision(&who, &creq, &FetchWeb::of(env, s), &kit)
            .await
    {
        return Ok(Answered::Yes(reply(&r, false)?));
    }
    // Approve all (0.21.1): the approvals of this space's are handed to the executor now.
    if !cfg.headless()
        && let Some(r) = console
            .approve_all(&who, &creq, &FetchWeb::of(env, s), &kit)
            .await
    {
        for id in console.take_queued() {
            tell_executor(env, s, "enqueue", Some(&id)).await;
        }
        return Ok(Answered::Yes(reply(&r, false)?));
    }
    if !cfg.headless()
        && let Some(r) = console
            .remote_secret(&who, &creq, &FetchWeb::of(env, s), &kit)
            .await
    {
        return Ok(Answered::Yes(reply(&r, false)?));
    }
    if !cfg.headless()
        && let Some(r) = console
            .remote_run(&who, &creq, &FetchWeb::of(env, s), &kit)
            .await
    {
        return Ok(Answered::Yes(reply(&r, false)?));
    }
    if let Some(r) = console.route(&who, &creq, &kit).await {
        // An approval is handed to the executor's object, which runs it now; the owner's
        // page arms its alarm, so the hourly sweep runs once there is an owner. A headless
        // console has no page: any proposer's request that is answered arms it.
        for id in console.take_queued() {
            tell_executor(env, s, "enqueue", Some(&id)).await;
        }
        // Zones asked for: the executor reads the account now, not at the next hour.
        if console.take_read_now() {
            tell_executor(env, s, "read", None).await;
        }
        // An import asked to stop, resume or be abandoned: done by the executor now.
        if console.take_wake_copies() {
            tell_executor(env, s, "wake", None).await;
        }
        // A run stopped (or started): the importer's object is told after the answer.
        orders_later(ctx, env, s, console.take_orders());
        // A proposal filed: the owner's devices are told after the answer.
        pushes_later(ctx, env, s, cfg, console.take_waiting());
        if on_page || (cfg.headless() && (200..300).contains(&r.status())) {
            arm_later(ctx, env, s);
        }
        let mut answer = reply(&r, method == "HEAD")?;
        // Nobody signed in is told no more than the answer (an app's sign-in).
        if !matches!(who, console::Who::Nobody) {
            answer
                .headers_mut()
                .set("server-timing", &console.server_timing())?;
        }
        return Ok(Answered::Yes(answer));
    }
    Ok(Answered::No {
        owner: console::auth::is_owner(&who),
    })
}

/// A release's job (docs/apps.md): proven first, by the builder's own token for the build this
/// Worker made, and only then is its body read. Anything else is the one refusal, after the
/// floor; why is logged.
async fn apps_job(
    mut req: Request,
    env: &Env,
    s: &Served,
    cfg: &console::Config,
    host: &str,
    path: &str,
    arrived: i64,
) -> Result<Response> {
    let headers = req.headers().clone();
    let header = |name: &str| headers.get(name).ok().flatten();
    let method = req.method().to_string().to_ascii_uppercase();
    let (authorization, release, sha256) = (
        header("authorization"),
        header("x-pigeon-release"),
        header("x-pigeon-sha256"),
    );
    let call = crate::apps::job::Call {
        method: &method,
        host,
        path,
        authorization: authorization.as_deref(),
        release: release.as_deref(),
        sha256: sha256.as_deref(),
        length: header("content-length").and_then(|n| n.parse().ok()),
    };
    let stores = Stores::of(env, s)?;
    let console = console_of(cfg, env, &stores);
    let io = crate::apps::host::Host(env);
    let answered = match console.prove(&call, &io, now_ms()).await {
        Ok(proven) => {
            let body = req.bytes().await.unwrap_or_default();
            let done = console.job(&proven, &call, body, &io, &kit_env()?).await;
            if console.take_wake_copies() {
                tell_executor(env, s, "wake", None).await;
            }
            done
        }
        Err(why) => Err(why),
    };
    match answered {
        Ok(v) => reply(&Reply::json(200, v), false),
        Err(why) => {
            worker::console_log!("app job refused: {why}");
            refuse(arrived).await
        }
    }
}

/// The console on a lender's own name: the sign-in page and its assets at `/_pigeon/gate/`, as
/// on every name; then what [`console_answer`] answers; everything else refused, after the
/// floor. A headless console answers only federation's and a proposer's paths; the rest,
/// `/console/` among them, is refused before the console is asked (`serve::own_name`).
/// `host` is the console name the request is for: its relying party answers.
#[allow(clippy::too_many_arguments)]
async fn lender_console(
    mut req: Request,
    env: &Env,
    s: &Served,
    cfg: &console::Config,
    host: &str,
    path: &str,
    ctx: &Context,
    arrived: i64,
) -> Result<Response> {
    if crate::apps::job::is_path(path) {
        return apps_job(req, env, s, cfg, host, path, arrived).await;
    }
    let headers = req.headers().clone();
    let header = |name: &str| headers.get(name).ok().flatten();
    let method = req.method().to_string().to_ascii_uppercase();
    let body = match method.as_str() {
        "GET" | "HEAD" => Vec::new(),
        _ => req.bytes().await.unwrap_or_default(),
    };
    match serve::own_name(&method, path, cfg.headless(), &s.gate.paths) {
        OwnName::Page(p) => return page(&p, method == "HEAD"),
        OwnName::Refused => return refuse(arrived).await,
        OwnName::Console => {}
    }
    let name = cfg.party(host).map_or(&cfg.rp, |p| p).id.clone();
    match console_answer(
        env,
        s,
        cfg,
        &name,
        cfg.page.as_deref(),
        &method,
        path,
        &body,
        &header,
        ctx,
    )
    .await?
    {
        Answered::Yes(r) => Ok(r),
        // `unsigned = "redirect"`: a console path asked for without a session goes to sign in.
        Answered::No { owner: false }
            if s.gate.redirect && !cfg.headless() && matches!(method.as_str(), "GET" | "HEAD") =>
        {
            redirect(s, &s.gate.paths.sign_in(path), 302, "no-store")
        }
        Answered::No { .. } | Answered::Refused => refuse(arrived).await,
    }
}

/// The space's own lease (plan.md L4): a name under its own zone lent to itself, served here
/// as a borrowed name is once its lender's signature holds, with no forward and no signature:
/// the console and the gate on `host` (its own relying party), the console's page at `/`
/// since no route serves a site there. Everything else is the one refusal, after the floor,
/// as for a name never given.
#[allow(clippy::too_many_arguments)]
async fn own_lease(
    mut req: Request,
    env: &Env,
    s: &Served,
    cfg: &console::Config,
    host: &str,
    path: &str,
    ctx: &Context,
    arrived: i64,
) -> Result<Response> {
    if crate::apps::job::is_path(path) {
        return apps_job(req, env, s, cfg, host, path, arrived).await;
    }
    let headers = req.headers().clone();
    let header = |name: &str| headers.get(name).ok().flatten();
    let method = req.method().to_string().to_ascii_uppercase();
    let body = match method.as_str() {
        "GET" | "HEAD" => Vec::new(),
        _ => req.bytes().await.unwrap_or_default(),
    };
    let name = cfg.party(host).map_or(&cfg.rp, |p| p).id.clone();
    let page_path =
        serve::own_lease_page(cfg.page.as_deref(), cfg.settings.console_path.as_deref());
    let session = match console_answer(
        env, s, cfg, &name, page_path, &method, path, &body, &header, ctx,
    )
    .await?
    {
        Answered::Yes(r) => return Ok(r),
        Answered::Refused => return refuse(arrived).await,
        Answered::No { owner } => owner,
    };
    let d = serve::decide_lent(&s.routes, &name, &method, path, session, &s.gate);
    if let Decision::SignIn { location } = &d {
        return redirect(s, location, 302, "no-store");
    }
    match serve::borrower_page(&d, &method, path, &s.gate.paths) {
        Some(p) if p == serve::refused() => refuse(arrived).await,
        Some(p) => page(&p, method == "HEAD"),
        // No site is served on the own lease's name.
        None => refuse(arrived).await,
    }
}

async fn borrower(mut req: Request, env: &Env, s: &Served, ctx: &Context) -> Result<Response> {
    let Some(cfg) = &s.console else {
        return refuse_now();
    };
    let headers = req.headers().clone();
    let header = |name: &str| headers.get(name).ok().flatten();
    // Each lent name is checked against its own lender's entry (plan.md L4): the one its
    // `x-pigeon-lent` names. A name no entry pins, or one whose key is not pinned yet, is
    // refused as a request signed wrong is.
    let Some(pin) = header(lend::H_LENT).and_then(|n| s.pin_for(&n)) else {
        return refuse_now();
    };
    if !pin.ready() || !lend::has_headers(&header) {
        return refuse_now();
    }
    let url = req.url()?;
    let path = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    };
    let method = req.method().to_string().to_ascii_uppercase();
    let body = req.bytes().await.unwrap_or_default();
    let Ok(signed) = lend::verify(pin, &method, &path, &body, &header, now_ms()) else {
        return refuse_now();
    };

    let host = signed.host.clone();
    if serve::decide_lent(&s.routes, &host, &method, &path, false, &s.gate) == Decision::Mail {
        return handover(env, s, &signed, body).await;
    }
    let session = match console_answer(
        env,
        s,
        cfg,
        &host,
        cfg.page.as_deref(),
        &method,
        &path,
        &body,
        &header,
        ctx,
    )
    .await?
    {
        Answered::Yes(r) => return Ok(r),
        Answered::Refused => return refuse_now(),
        Answered::No { owner } => owner,
    };
    // Without a session: the sign-in page at its one path, everything else the one refusal (or,
    // under `unsigned = "redirect"`, sent to sign in).
    let d = serve::decide_lent(&s.routes, &host, &method, &path, session, &s.gate);
    let v = serve::Visitor {
        session,
        console_host: true,
    };
    match serve::borrower_page(&d, &method, &path, &s.gate.paths) {
        Some(p) => page(&p, method == "HEAD"),
        None => site(s, &req, env, d, &v).await,
    }
}

/// A message the lender handed over: stored, then 202; refused with the crate's code.
async fn handover(env: &Env, s: &Served, signed: &Verified, raw: Vec<u8>) -> Result<Response> {
    let Some(envelope) = &signed.mail else {
        return page(&serve::not_found(), false);
    };
    let settings = mail::settings(s.mail.as_ref());
    let cx = MailContext {
        space: s.id().to_owned(),
        primary_zone: Some(s.primary().to_owned()),
        verified: None,
    };
    let arrived = Arrived {
        from: envelope.from.clone(),
        to: envelope.to.clone(),
        domain: signed.host.clone(),
        at_ms: now_ms(),
    };
    let size = raw.len() as u64;
    let (b, prefix) = mail_binding(env, s)?;
    let bucket = MailBucket(b, prefix);
    match mail::handover(&bucket, settings.as_ref(), &cx, &arrived, raw).await {
        Done::Rejected { code, reason } => {
            worker::console_log!(
                "{}",
                pigeon_email_receive::store::log_line("-", size, "-", &code)
            );
            let status = if code == pigeon_email_receive::codes::NOT_STORED.as_str() {
                503
            } else {
                422
            };
            json(status, &serde_json::json!({"code": code, "reason": reason}))
        }
        Done::Stored {
            item_id,
            duplicate,
            looped,
            record,
            ..
        } => {
            worker::console_log!(
                "{}",
                pigeon_email_receive::store::log_line(
                    &item_id,
                    record.size,
                    &record.mailbox,
                    "stored"
                )
            );
            if let Err(e) = mail::delivered(&bucket, &record, None, looped, None).await {
                worker::console_log!("email {item_id} delivery not recorded: {e}");
            }
            json(
                202,
                &serde_json::json!({"stored": item_id, "duplicate": duplicate}),
            )
        }
    }
}

/// The cron, for a space whose executor runs under the R2 lock (runtime 0.1's form): the
/// sweep, approved proposals not yet run, the snapshot, clearing what expired. A space with the
/// executor's object has no cron; one left from before only arms the object's alarm.
#[event(scheduled)]
async fn scheduled(_event: worker::ScheduledEvent, env: Env, _ctx: worker::ScheduleContext) {
    let Some(s) = space(&env) else {
        return;
    };
    let Some(cfg) = &s.console else {
        return;
    };
    if s.space.settings.executor_object() {
        tell_executor(&env, &s, "arm", None).await;
        return;
    }
    let Ok(stores) = Stores::of(&env, &s) else {
        return;
    };
    let console = console_of(cfg, &env, &stores);
    let Ok(kit) = kit_env() else {
        return;
    };
    for line in console.scheduled(&kit).await {
        worker::console_log!("cron: {line}");
    }
    for line in console
        .fetch_delegations(&FetchWeb::of(&env, &s), &kit)
        .await
    {
        worker::console_log!("cron: {line}");
    }
    send_orders(&env, &s, console.take_orders()).await;
}

/// The space's Queue of its repositories' push events (plan.md A4): each one audited, and a
/// move of canonical `main` no landing explains noticed. Every message is acknowledged, even
/// one that does not read: an event is never retried into a loop, and the tend's reconcile
/// reads `main` again.
#[event(queue)]
async fn queue(
    batch: worker::MessageBatch<serde_json::Value>,
    env: Env,
    _ctx: Context,
) -> Result<()> {
    let Some(s) = space(&env) else {
        batch.ack_all();
        return Ok(());
    };
    let Some(cfg) = &s.console else {
        batch.ack_all();
        return Ok(());
    };
    let stores = match Stores::of(&env, &s) {
        Ok(st) => st,
        Err(e) => {
            worker::console_log!("queue: the buckets: {e}");
            batch.retry_all();
            return Ok(());
        }
    };
    let console = console_of(cfg, &env, &stores);
    let kit = kit_env()?;
    match batch.messages() {
        Ok(ms) => {
            for m in ms {
                let line = console.push_event(m.body(), &kit).await;
                worker::console_log!("queue: {line}");
            }
        }
        Err(e) => worker::console_log!("queue: the batch does not read: {e}"),
    }
    batch.ack_all();
    Ok(())
}

/// The binding the executor's object is reached by.
const EXECUTOR: &str = pigeon_cloud_cloudflare::apply::EXECUTOR_BINDING;

/// How often the object's alarm tends the space when nothing is queued: the sweep (minted
/// tokens live minutes), the account read, clearing what expired.
const TEND_EVERY_MS: i64 = 60 * 60 * 1000;
/// How often the executor's alarm looks at the importer while a run is under way (0.13.2).
const IMPORT_WATCH_MS: i64 = 5 * 60 * 1000;
/// How soon after a read another asked for (`/read`) is made.
const READ_AGAIN_MS: i64 = 60 * 1000;

/// The executor's object, one per space (by the space's id): approved proposals queued in its
/// SQLite storage and run by its alarm, one alarm at a time, oldest first (plan.md, "R3").
#[worker::durable_object]
pub struct Executor {
    state: worker::State,
    env: Env,
}

#[derive(serde::Deserialize)]
struct Told {
    #[serde(default)]
    id: Option<String>,
}

#[derive(serde::Deserialize)]
struct Queued {
    id: String,
}

#[derive(serde::Deserialize)]
struct Tended {
    at_ms: i64,
}

impl Executor {
    fn sql(&self) -> worker::SqlStorage {
        self.state.storage().sql()
    }

    fn tables(&self) -> Result<()> {
        let sql = self.sql();
        sql.exec(
            "CREATE TABLE IF NOT EXISTS queue (id TEXT PRIMARY KEY, at_ms INTEGER NOT NULL)",
            None,
        )?;
        sql.exec(
            "CREATE TABLE IF NOT EXISTS tended (one INTEGER PRIMARY KEY CHECK (one = 1), at_ms INTEGER NOT NULL)",
            None,
        )?;
        Ok(())
    }

    /// Sets the alarm `in_ms` from now unless one is due sooner.
    async fn arm(&self, in_ms: i64) -> Result<()> {
        let storage = self.state.storage();
        let at = now_ms() + in_ms;
        match storage.get_alarm().await? {
            Some(t) if t <= at => Ok(()),
            _ => storage.set_alarm(in_ms).await,
        }
    }

    fn queued(&self) -> Result<Vec<String>> {
        let rows: Vec<Queued> = self
            .sql()
            .exec("SELECT id FROM queue ORDER BY at_ms, id", None)?
            .to_array()?;
        Ok(rows.into_iter().map(|q| q.id).collect())
    }

    fn last_tended(&self) -> Result<i64> {
        let rows: Vec<Tended> = self
            .sql()
            .exec("SELECT at_ms FROM tended WHERE one = 1", None)?
            .to_array()?;
        Ok(rows.first().map(|t| t.at_ms).unwrap_or(0))
    }
}

impl worker::DurableObject for Executor {
    fn new(state: worker::State, env: Env) -> Self {
        Executor { state, env }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        self.tables()?;
        let told: Told = req.json().await.unwrap_or(Told { id: None });
        match (req.path().as_str(), told.id) {
            ("/enqueue", Some(id)) => {
                self.sql().exec(
                    "INSERT OR IGNORE INTO queue (id, at_ms) VALUES (?, ?)",
                    vec![id.into(), now_ms().into()],
                )?;
                self.arm(0).await?;
                Response::ok("queued")
            }
            // Tend (and so read the account) now, or a minute after the last time it did.
            ("/read", _) => {
                let since = now_ms() - self.last_tended()?;
                self.sql().exec("DELETE FROM tended", None)?;
                self.arm((READ_AGAIN_MS - since).max(0)).await?;
                Response::ok("reading")
            }
            // An import was asked something (plan.md S4): its alarm now.
            ("/wake", _) => {
                self.arm(0).await?;
                Response::ok("woken")
            }
            // Only when no alarm is set: one that is set rearms itself when it runs.
            ("/arm", _) => {
                if self.state.storage().get_alarm().await?.is_none() {
                    let since = now_ms() - self.last_tended()?;
                    self.arm((TEND_EVERY_MS - since).max(0)).await?;
                }
                Response::ok("armed")
            }
            _ => Response::error("Not found", 404),
        }
    }

    async fn alarm(&self) -> Result<Response> {
        self.tables()?;
        let Some(s) = space(&self.env) else {
            return Response::ok("no space");
        };
        let Some(cfg) = &s.console else {
            return Response::ok("no console");
        };
        let stores = Stores::of(&self.env, &s)?;
        let console = console_of(cfg, &self.env, &stores);
        let kit = kit_env()?;
        let queue = self.queued()?;
        for line in console.alarm(&kit, &queue).await {
            worker::console_log!("executor: {line}");
        }
        // An approved import is the importer's to run: told now, its own alarm takes it.
        send_orders(&self.env, &s, console.take_orders()).await;
        for id in &queue {
            self.sql()
                .exec("DELETE FROM queue WHERE id = ?", vec![id.as_str().into()])?;
        }
        let now = now_ms();
        let mut last = self.last_tended()?;
        if now - last >= TEND_EVERY_MS {
            for line in console.tend(&kit).await {
                worker::console_log!("executor: {line}");
            }
            send_orders(&self.env, &s, console.take_orders()).await;
            last = now;
            self.sql().exec(
                "INSERT INTO tended (one, at_ms) VALUES (1, ?) ON CONFLICT (one) DO UPDATE SET at_ms = excluded.at_ms",
                vec![now.into()],
            )?;
        }
        // A zone lender's delegations (plan.md L4): fetched every ten minutes, so the alarm
        // wakes at least that often for a space with `[registry]`.
        let mut next = last + TEND_EVERY_MS;
        // The importer's watch (0.13.2): while a run is queued, running or stopping, the
        // importer is told to set its alarm if none is set, every `IMPORT_WATCH_MS`. An
        // alarm whose isolate is lost on each of its tries is not set again by Cloudflare, and
        // the run stood still until an order came (seen live, runtime 0.12.1 to 0.13.0).
        if self.env.durable_object(IMPORTER).is_ok() {
            match console.runs_under_way().await {
                Ok(runs) => {
                    // 0.21.3: woken on every pass, not only while a run is under way, so an
                    // idle importer's alarm (its sweep, its trees) is set again if lost.
                    let under_way = !runs.is_empty();
                    let run = runs.into_iter().next().unwrap_or_default();
                    send_orders(&self.env, &s, vec![console::imports::Order::Wake { run }]).await;
                    if under_way {
                        next = next.min(now_ms() + IMPORT_WATCH_MS);
                    }
                }
                Err(e) => worker::console_log!("executor: the runs were not read: {e}"),
            }
            // Approved trees: while any is under way the importer is told `/tree` at the
            // watch's pace, and steps every tree under way on it (0.21.2), whatever becomes of
            // its alarm; one unmoved ten minutes is logged (0.21.1).
            // Exports (`crate::export`): while one is under way the importer is told
            // `/export` at the watch's pace, so its alarm steps them whatever became of it;
            // 0.21.7: it then orders each machine's object of a run taken apart, which sets
            // that object's alarm again if it was lost.
            if console.exports_under_way().await {
                send_orders(
                    &self.env,
                    &s,
                    vec![console::imports::Order::Export { run: String::new() }],
                )
                .await;
                next = next.min(now_ms() + IMPORT_WATCH_MS);
            }
            // Transcodes (`crate::transcode`): the same watch, `/transcode`.
            if console.transcodes_under_way().await {
                send_orders(
                    &self.env,
                    &s,
                    vec![console::imports::Order::Transcode { run: String::new() }],
                )
                .await;
                next = next.min(now_ms() + IMPORT_WATCH_MS);
            }
            // Dehydrates (`crate::dehydrate`, 0.21.12): the same watch, `/dehydrate`.
            if console.dehydrates_under_way().await {
                send_orders(
                    &self.env,
                    &s,
                    vec![console::imports::Order::Dehydrate { run: String::new() }],
                )
                .await;
                next = next.min(now_ms() + IMPORT_WATCH_MS);
            }
            match console.trees_due(now_ms()).await {
                Ok((under_way, stale)) => {
                    if !stale.is_empty() {
                        worker::console_log!("executor: {} tree(s) unmoved", stale.len());
                    }
                    if let Some(run) = under_way.into_iter().next() {
                        send_orders(&self.env, &s, vec![console::imports::Order::Tree { run }])
                            .await;
                        next = next.min(now_ms() + IMPORT_WATCH_MS);
                    }
                }
                Err(e) => worker::console_log!("executor: the trees were not read: {e}"),
            }
        }
        // Bucket imports (plan.md S4): each run under way stepped when its time comes; the
        // alarm wakes for the soonest, and at least every `IMPORT_WATCH_MS` while one copies.
        let (keys, missing) = source_keys(&self.env, &s);
        let tick = console
            .copies(&kit, &SourceFetch, keys.as_ref(), &missing)
            .await;
        for line in &tick.said {
            worker::console_log!("executor: {line}");
        }
        if let Some(w) = tick.wake_ms {
            next = next.min(w.max(now_ms()));
        }
        if tick.under_way {
            next = next.min(now_ms() + IMPORT_WATCH_MS);
        }
        // The space's own app (`crate::apps`): its signing identity and its release, stepped
        // when their time comes. Making the key restarts this object: the run goes on from its
        // record.
        let tick = console
            .apps(&kit, &crate::apps::host::Host(&self.env))
            .await;
        for line in &tick.said {
            worker::console_log!("executor: {line}");
        }
        if let Some(w) = tick.wake_ms {
            next = next.min(w.max(now_ms()));
        }
        if s.space.settings.registry.is_some() {
            let kept = crate::delegations::read(&stores.state)
                .await
                .unwrap_or_default();
            if kept.due(now_ms()) {
                for line in console
                    .fetch_delegations(&FetchWeb::of(&self.env, &s), &kit)
                    .await
                {
                    worker::console_log!("executor: {line}");
                }
            }
            next = next.min(now_ms() + crate::delegations::EVERY_MS);
        }
        // Approved while this alarm ran: at once; else the next tending.
        if self.queued()?.is_empty() {
            self.arm((next - now_ms()).max(0)).await?;
        } else {
            self.arm(0).await?;
        }
        // A delegate's approval held: wake again when its hold ends (plan.md B7).
        if let Some(at) = console.next_wake(now_ms()).await {
            self.arm((at - now_ms()).max(0)).await?;
        }
        Response::ok("done")
    }
}

/// The binding the importer's object is reached by.
pub(crate) const IMPORTER: &str = pigeon_cloud_cloudflare::apply::IMPORTER_BINDING;

/// The importer's object, one per space (by the space's id), bound as `IMPORTER` for a space
/// that selects `buckets.hydrate` (plan.md, B1, B4): `/start` and `/stop` orders, and an alarm
/// that steps the runs in slices ([`crate::import`]). Its SQLite holds the runs, their
/// snapshots and the content index.
#[worker::durable_object]
pub struct Importer {
    state: worker::State,
    env: Env,
    /// The object each run holds between `stage` and `put`, while this isolate lives.
    scratch: crate::import::Scratch,
    /// One alarm at a time in this isolate (0.21.11, `import::watched`).
    guard: crate::import::AlarmGuard,
}

/// The object's alarm, for `import::watched` (0.21.11).
struct StorageAlarms(worker::Storage);

impl crate::import::ports::Alarms for StorageAlarms {
    async fn get(&self) -> std::result::Result<Option<i64>, String> {
        self.0.get_alarm().await.map_err(err)
    }

    async fn set(&self, at_ms: i64) -> std::result::Result<(), String> {
        self.0
            .set_alarm((at_ms - now_ms()).max(0))
            .await
            .map_err(err)
    }

    async fn delete(&self) -> std::result::Result<(), String> {
        self.0.delete_alarm().await.map_err(err)
    }
}

/// What the importer works with for one event, owned.
struct ImportParts {
    space: Rc<Served>,
    state: R2,
    content: ContentBucket,
    keys: Option<pigeon_buckets::Keys>,
    missing: String,
    /// The B2 copies a restore reads (0.23.5).
    restores: Vec<crate::import::Restore>,
    selected: Option<crate::import::Selected>,
    /// The space's imported buckets, by their bindings (plan.md S2, S5).
    imported: ImportedBuckets,
    /// The space's other importer objects (plan.md V3).
    objects: ImporterObjects,
}

/// How long past its time an Importer alarm may be set and not run before a wake sets it again
/// (0.21.3).
const ALARM_OVERDUE_MS: i64 = 15 * 60 * 1000;

#[derive(serde::Deserialize)]
struct Order {
    run: String,
    /// Given by the space's object to a shard's (plan.md V3), which steps that shard alone.
    #[serde(default)]
    shard: bool,
    /// `/export-shard` (0.21.7): the run whose machine `run` is.
    #[serde(default)]
    parent: Option<String>,
    /// `/export-shard`: the alarm set for now, not only when lost.
    #[serde(default)]
    now: bool,
}

impl Importer {
    fn db(&self) -> SqlDb {
        SqlDb(self.state.storage().sql())
    }

    /// The space, its buckets and the source's key, from the Worker's bindings and secrets.
    fn parts(&self) -> std::result::Result<ImportParts, String> {
        let s = space(&self.env).ok_or("the space does not read")?;
        let state = state_store(&self.env, &s).map_err(err)?;
        // `DATA`, unless the settings still name a content bucket of its own (B10).
        let role = s
            .space
            .settings
            .content_role()
            .ok_or("the space has no buckets by role to import into")?;
        let content = self
            .env
            .bucket(role.binding())
            .map(ContentBucket)
            .map_err(|_| format!("the Worker has no {} binding", role.binding()))?;
        let record = &s.space.record;
        let mut key_id = None;
        let mut secret_key = None;
        let mut missing = Vec::new();
        for (option, name) in pigeon_spaces_host::hydrate_secrets(record) {
            let value = secret(&self.env, &name);
            if value.is_none() {
                missing.push(format!("${{{name}}}"));
            }
            match option {
                "key_id" => key_id = value,
                _ => secret_key = value,
            }
        }
        if missing.is_empty() && (key_id.is_none() || secret_key.is_none()) {
            missing.push("the key_id and secret options".into());
        }
        let keys = key_id
            .zip(secret_key)
            .map(|(access_key_id, secret_access_key)| pigeon_buckets::Keys {
                access_key_id,
                secret_access_key,
            });
        // `IMPORTED_<n>`, in the order the settings name them (plan.md S5).
        let imported = ImportedBuckets {
            buckets: s
                .space
                .settings
                .buckets
                .iter()
                .flat_map(|b| b.imported.iter().enumerate())
                .filter_map(|(n, name)| {
                    let binding = pigeon_spaces::host::imported_binding(n);
                    self.env.bucket(&binding).ok().map(|b| (name.clone(), b))
                })
                .collect(),
            content: content.0.clone(),
        };
        let objects = ImporterObjects {
            env: self.env.clone(),
            space: s.id().to_owned(),
        };
        let selected =
            record
                .selection(pigeon_spaces_host::HYDRATE)
                .map(|sel| crate::import::Selected {
                    pin: sel
                        .pin
                        .as_deref()
                        .and_then(|p| pigeon_kit::Requirement::parse(p).ok()),
                    options: sel.options.clone(),
                });
        let restores = pigeon_runtime_transport::dehydrates::restore_sources(record)
            .into_iter()
            .map(|from| {
                let id = secret(&self.env, &from.key_id);
                let key = secret(&self.env, &from.secret);
                let missing = [(&id, &from.key_id), (&key, &from.secret)]
                    .iter()
                    .filter(|(v, _)| v.is_none())
                    .map(|(_, name)| format!("${{{name}}}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                crate::import::Restore {
                    from,
                    keys: id.zip(key).map(|(access_key_id, secret_access_key)| {
                        pigeon_buckets::Keys {
                            access_key_id,
                            secret_access_key,
                        }
                    }),
                    missing,
                }
            })
            .collect();
        Ok(ImportParts {
            space: s,
            state,
            content,
            keys,
            missing: missing.join(", "),
            restores,
            selected,
            imported,
            objects,
        })
    }

    /// The alarm before this one when it began and never ended: when, and the stage it
    /// reached (`import::ALARM_STAGE`).
    fn lost_alarm(&self) -> Option<(i64, Option<String>)> {
        let sql = self.state.storage().sql();
        let last: Vec<AlarmTimes> = sql
            .exec("SELECT began_ms, ended_ms FROM alarms WHERE one = 1", None)
            .and_then(|c| c.to_array())
            .ok()?;
        let at = last
            .first()
            .filter(|a| a.ended_ms.is_none_or(|e| e < a.began_ms))
            .map(|a| a.began_ms)?;
        let stage = crate::import::ports::Db::partial(
            &self.db(),
            crate::import::ALARM_STAGE,
            crate::import::ALARM_STAGE,
        )
        .ok()
        .flatten();
        Some((at, stage))
    }

    /// Notes on the space's object's health (0.21.2), as the console's status shows it; a
    /// shard's object notes nothing. A failure is only logged.
    async fn note(&self, f: impl FnOnce(&mut console::imports::Health)) {
        if crate::import::ports::Db::is_shard_object(&self.db()).unwrap_or(false) {
            return;
        }
        let Some(s) = space(&self.env) else {
            return;
        };
        let Ok(store) = state_store(&self.env, &s) else {
            return;
        };
        let key = console::imports::HEALTH_KEY;
        let mut h = crate::store::get_json::<_, console::imports::Health>(&store, key)
            .await
            .ok()
            .flatten()
            .map(|(h, _)| h)
            .unwrap_or_default();
        f(&mut h);
        if let Err(e) = crate::store::put_json(&store, key, &h).await {
            worker::console_log!("importer: its health was not noted: {e}");
        }
    }

    /// Sets the alarm for `at_ms` (Unix ms) unless one is due sooner.
    async fn arm_at(&self, at_ms: i64) -> Result<()> {
        let storage = self.state.storage();
        match storage.get_alarm().await? {
            Some(t) if t <= at_ms => Ok(()),
            _ => storage.set_alarm((at_ms - now_ms()).max(0)).await,
        }
    }
}

/// The importer's host over `parts`, with this Worker's clock and `fetch`.
macro_rules! import_host {
    ($self:ident, $db:ident, $p:ident) => {{
        let mut h = crate::import::Host::new(
            $p.space.id(),
            &$db,
            &$p.state,
            &$p.content,
            &SourceFetch,
            &WorkerClock,
            &$self.scratch,
        );
        h.selected = $p.selected.as_ref();
        h.content_bucket = $p.space.space.settings.content_bucket();
        h.keys = $p.keys.as_ref();
        h.missing = &$p.missing;
        h.restores = &$p.restores;
        h.with(Some(&$p.objects), Some(&$p.imported))
    }};
}

impl worker::DurableObject for Importer {
    fn new(state: worker::State, env: Env) -> Self {
        Importer {
            state,
            env,
            scratch: Default::default(),
            guard: Default::default(),
        }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        let db = self.db();
        db.tables()?;
        let path = req.path();
        // A shard's object asks the space's index (plan.md V3).
        if path == "/lookup" || path == "/index" {
            let Ok(body) = req.json::<serde_json::Value>().await else {
                return Response::error("Bad request", 400);
            };
            return match crate::import::answer_space(&db, &path, &body) {
                Ok(v) => Response::from_json(&v),
                Err(e) => Response::error(e, 500),
            };
        }
        // A dehydrate machine's object asks the space's index (0.21.12).
        if path == "/dehydrate-index" {
            let Ok(body) = req.json::<serde_json::Value>().await else {
                return Response::error("Bad request", 400);
            };
            return match crate::dehydrate::index::answer_index(&db, &body) {
                Ok(v) => Response::from_json(&v),
                Err(e) => Response::error(e, 500),
            };
        }
        // A transcode machine's object asks the space's index.
        if path == "/transcode-index" {
            let Ok(body) = req.json::<serde_json::Value>().await else {
                return Response::error("Bad request", 400);
            };
            return match crate::transcode::index::answer_index(&db, &body) {
                Ok(v) => Response::from_json(&v),
                Err(e) => Response::error(e, 500),
            };
        }
        let Ok(order) = req.json::<Order>().await else {
            return Response::error("Bad request", 400);
        };
        // A dehydrate approved, asked to stop, or under way (0.21.12): as an export's.
        if path == "/dehydrate" {
            self.arm_at(now_ms()).await?;
            let watched = self.dehydrate_watch().await;
            return Response::ok(format!(
                "dehydrates woken ({}); {watched} run(s) apart watched",
                order.run
            ));
        }
        if path == "/dehydrate-shard" {
            let Some(parent) = order.parent.as_deref() else {
                return Response::error("Bad request", 400);
            };
            if !crate::dehydrate::valid_run(&order.run) || !crate::dehydrate::valid_run(parent) {
                return Response::error("Bad request", 400);
            }
            if let Err(e) = crate::import::ports::Db::mark_shard_object(&db)
                .and_then(|()| db.put_dehydrate_shard(&order.run, parent))
            {
                return Response::error(e, 500);
            }
            let now = now_ms();
            let said = match self.state.storage().get_alarm().await? {
                _ if order.now => {
                    self.arm_at(now).await?;
                    "armed"
                }
                None => {
                    self.state.storage().set_alarm(0).await?;
                    "woken"
                }
                Some(t) if t < now - ALARM_OVERDUE_MS => {
                    self.state.storage().set_alarm(0).await?;
                    "overdue"
                }
                Some(_) => "awake",
            };
            if said != "awake" && !order.now {
                worker::console_log!("dehydrator {}: {said} by the watch", order.run);
            }
            return Response::ok(said);
        }
        // A transcode approved, asked to stop, under way, or with a machine that has ended.
        if path == "/transcode" {
            if let Some(at) = crate::transcoder::runs(&self.env).await {
                self.arm_at(at).await?;
            }
            return Response::ok(format!("transcodes stepped ({})", order.run));
        }
        // An export approved, asked to stop, or under way (`crate::export`): the alarm steps
        // the exports, set for now unless one is due sooner. 0.21.7: the runs taken apart are
        // summed here too, and each machine's object ordered again (the executor's watch).
        if path == "/export" {
            self.arm_at(now_ms()).await?;
            let watched = self.export_watch().await;
            return Response::ok(format!(
                "exports woken ({}); {watched} run(s) apart watched",
                order.run
            ));
        }
        // A machine of an export taken apart (0.21.7), this object's to step: its alarm set for
        // now, or as the watch sets it (only when none is set, or one long overdue).
        if path == "/export-shard" {
            let Some(parent) = order.parent.as_deref() else {
                return Response::error("Bad request", 400);
            };
            if !pigeon_buckets_export::valid_run(&order.run)
                || !pigeon_buckets_export::valid_run(parent)
            {
                return Response::error("Bad request", 400);
            }
            if let Err(e) = crate::import::ports::Db::mark_shard_object(&db)
                .and_then(|()| db.put_export_shard(&order.run, parent))
            {
                return Response::error(e, 500);
            }
            let now = now_ms();
            let said = match self.state.storage().get_alarm().await? {
                _ if order.now => {
                    self.arm_at(now).await?;
                    "armed"
                }
                None => {
                    self.state.storage().set_alarm(0).await?;
                    "woken"
                }
                Some(t) if t < now - ALARM_OVERDUE_MS => {
                    self.state.storage().set_alarm(0).await?;
                    "overdue"
                }
                Some(_) => "awake",
            };
            if said != "awake" && !order.now {
                worker::console_log!("exporter {}: {said} by the watch", order.run);
            }
            return Response::ok(said);
        }
        if order.shard
            && let Err(e) = crate::import::ports::Db::mark_shard_object(&db)
        {
            return Response::error(e, 500);
        }
        // The executor's watch while a run is under way (0.13.2): an alarm only when none is
        // set, the one lost after an isolate failed on each of its tries. One that is set
        // (a slice's next, a sleep's end) is left as it is. 0.21.11: `/poke`, the space's
        // object finding a shard's record still for `import::STALE_MS`, sets it for now
        // whatever is set.
        let poked = path == "/poke";
        let woken = if path == "/wake" || poked {
            // 0.21.3: an alarm set long past and never run is set again, and the wake noted.
            let now = now_ms();
            let said = match self.state.storage().get_alarm().await? {
                _ if poked => {
                    worker::console_log!("importer: poked, its record still ({})", order.run);
                    self.arm_at(now).await?;
                    "poked"
                }
                None => {
                    worker::console_log!("importer: woken, no alarm was set ({})", order.run);
                    self.state.storage().set_alarm(0).await?;
                    "woken"
                }
                Some(t) if t < now - ALARM_OVERDUE_MS => {
                    worker::console_log!("importer: its alarm was overdue; set again");
                    self.state.storage().set_alarm(0).await?;
                    "overdue"
                }
                Some(_) => "awake",
            };
            self.note(|h| {
                h.wake = Some(said.to_owned());
                h.wake_ms = Some(now);
            })
            .await;
            Some(said)
        } else {
            None
        };
        let p = match self.parts() {
            Ok(p) => p,
            Err(e) if woken.is_some() => {
                worker::console_log!("importer: {e}");
                return Response::ok(woken.unwrap_or_default());
            }
            Err(e) => {
                let (at, said) = (now_ms(), format!("{path} {}", order.run));
                self.note(|h| {
                    h.order = Some(said);
                    h.order_ms = Some(at);
                    h.order_said = Some(format!("not taken: {e}"));
                    h.error = Some(e.clone());
                    h.error_ms = Some(at);
                })
                .await;
                return Response::error(e, 503);
            }
        };
        let host = import_host!(self, db, p);
        // The space's object sums its split runs on the watch too (0.17.15): a run whose
        // shards all ended is kept so within a watch, whether or not its alarm comes.
        if let Some(said) = woken {
            if poked {
                return match host.poked(&order.run).await {
                    Ok(how) => Response::ok(format!("{said}: {how}")),
                    Err(e) => {
                        worker::console_log!("importer: {}: {e}", order.run);
                        Response::ok(said)
                    }
                };
            }
            return match host.watch_apart().await {
                Ok(0) => Response::ok(said),
                Ok(n) => Response::ok(format!("{said}; {n} split run(s) summed")),
                Err(e) => {
                    worker::console_log!("importer: the split runs were not summed: {e}");
                    Response::ok(said)
                }
            };
        }
        let said = match path.as_str() {
            "/start" => host.start(&order.run).await,
            "/stop" => host.stop(&order.run).await,
            "/halt" => host.halt(&order.run).await,
            // 0.21.2: the trees are stepped here too, not only from the alarm, so a tree is
            // written while the executor's watch orders it, whatever becomes of the alarm.
            "/tree" => match host.tree(&order.run).await {
                Ok(said) => match host.step_trees().await {
                    Ok(left) => Ok(format!(
                        "{said}; {}",
                        if left { "more to write" } else { "none left" }
                    )),
                    Err(e) => Err(format!("{said}; the trees were not written: {e}")),
                },
                Err(e) => Err(e),
            },
            _ => return Response::error("Not found", 404),
        };
        let (at, asked) = (now_ms(), format!("{path} {}", order.run));
        let kept = said.clone();
        self.note(|h| {
            h.order = Some(asked);
            h.order_ms = Some(at);
            match kept {
                Ok(s) => h.order_said = Some(s),
                Err(e) => {
                    h.order_said = Some(format!("refused: {e}"));
                    h.error = Some(e);
                    h.error_ms = Some(at);
                }
            }
        })
        .await;
        match said {
            Ok(said) => {
                worker::console_log!("importer: {said}");
                self.arm_at(now_ms()).await?;
                Response::ok(said)
            }
            Err(e) => Response::error(e, 404),
        }
    }

    async fn alarm(&self) -> Result<Response> {
        let db = self.db();
        db.tables()?;
        // An export machine's object (0.21.7) steps its machine and nothing else.
        let shards = db.export_shards().unwrap_or_else(|e| {
            worker::console_log!("exporter: its machines were not read: {e}");
            Vec::new()
        });
        if !shards.is_empty() {
            if let Some(at) = self.export_shards(&shards).await {
                self.state
                    .storage()
                    .set_alarm((at - now_ms()).max(0))
                    .await?;
            }
            return Response::ok("exported");
        }
        // A dehydrate machine's object (0.21.12) steps its machine and nothing else.
        let shards = db.dehydrate_shards().unwrap_or_else(|e| {
            worker::console_log!("dehydrator: its machines were not read: {e}");
            Vec::new()
        });
        if !shards.is_empty() {
            if let Some(at) = self.dehydrate_shards(&shards).await {
                self.state
                    .storage()
                    .set_alarm((at - now_ms()).max(0))
                    .await?;
            }
            return Response::ok("dehydrated");
        }
        let began = now_ms();
        // 0.21.11: the watchdog set before any work and replaced by the next wake at the
        // end (`import::watched`): an alarm whose isolate is lost leaves it, not no alarm.
        let said = std::cell::Cell::new("left to the alarm under way");
        let work = async {
            // 0.21.3: the alarm noted as begun before any work, with the one before it if its
            // isolate was lost (began, never ended) and the stage it reached.
            let lost = self.lost_alarm();
            self.note(|h| {
                h.alarm_began_ms = Some(began);
                h.alarm_ended_ms = None;
                h.next_ms = None;
                if let Some((at, stage)) = lost {
                    h.lost_began_ms = Some(at);
                    h.lost_stage = stage;
                }
            })
            .await;
            // The space's exports first, each slice of its own (`crate::export`).
            let exported = self.exports().await;
            // And the space's dehydrates (0.21.12), each slice of its own.
            let exported = soonest_of(exported, self.dehydrates().await);
            // The space's transcodes are summed; their machines step in objects of their own.
            let transcoded = match crate::import::ports::Db::is_shard_object(&db) {
                Ok(true) => None,
                _ => crate::transcoder::runs(&self.env).await,
            };
            let exported = soonest_of(exported, transcoded);
            let p = match self.parts() {
                Ok(p) => p,
                Err(e) => {
                    worker::console_log!("importer: {e}");
                    self.note(|h| {
                        h.alarm_began_ms = Some(began);
                        h.alarm_ended_ms = Some(now_ms());
                        h.next_ms = None;
                        h.error = Some(format!("the alarm: {e}"));
                        h.error_ms = Some(began);
                    })
                    .await;
                    said.set("nothing to import");
                    // As before 0.21.11: no alarm but the exports' (the watchdog deleted).
                    return exported;
                }
            };
            let host = import_host!(self, db, p);
            let (next, failed) = match host.alarm().await {
                Ok(at) => (at, None),
                Err(e) => {
                    worker::console_log!("importer: {e}");
                    (now_ms() + 60_000, Some(e))
                }
            };
            let next = exported.map_or(next, |at| next.min(at));
            self.note(|h| {
                h.alarm_began_ms = Some(began);
                h.alarm_ended_ms = Some(now_ms());
                h.next_ms = Some(next);
                if let Some(e) = failed {
                    h.error = Some(format!("the alarm: {e}"));
                    h.error_ms = Some(began);
                }
            })
            .await;
            said.set("stepped");
            Some(next)
        };
        let alarms = StorageAlarms(self.state.storage());
        crate::import::watched(&alarms, &self.guard, began, work)
            .await
            .map_err(worker::Error::RustError)?;
        Response::ok(said.get())
    }
}

/// The importer's SQLite: `runs` (a row as JSON beside its status, when it changed and its
/// stop flag), `snapshots` (each run's in pieces of at most `SNAPSHOT_CHUNK`: a SQLite value
/// holds at most 2 MB), `sightings` (the content index: a source object's ETag, size and
/// what the space holds of it) and `alarms` (when the last alarm began and ended: 0.13.3).
struct SqlDb(worker::SqlStorage);

#[derive(serde::Deserialize)]
struct RowText {
    row: String,
}

#[derive(serde::Deserialize)]
struct StopFlag {
    stop: i64,
}

#[derive(serde::Deserialize)]
struct Piece {
    part: String,
}

/// When the importer's last alarm began and ended (0.13.3).
#[derive(serde::Deserialize)]
struct AlarmTimes {
    began_ms: i64,
    ended_ms: Option<i64>,
}

#[derive(serde::Deserialize)]
struct Sighting {
    key: String,
    etag: Option<String>,
    size: i64,
    sha256: String,
    blake3: Option<String>,
    mime: String,
    kind: String,
    flags: String,
}

fn sql_err(e: worker::Error) -> String {
    format!("sqlite: {e}")
}

impl SqlDb {
    fn tables(&self) -> Result<()> {
        self.0.exec(
            "CREATE TABLE IF NOT EXISTS runs (run TEXT PRIMARY KEY, status TEXT NOT NULL, \
             updated_ms INTEGER NOT NULL, row TEXT NOT NULL, stop INTEGER NOT NULL DEFAULT 0)",
            None,
        )?;
        self.0.exec(
            "CREATE TABLE IF NOT EXISTS snapshots (run TEXT NOT NULL, seq INTEGER NOT NULL, \
             part TEXT NOT NULL, PRIMARY KEY (run, seq))",
            None,
        )?;
        self.0.exec(
            "CREATE TABLE IF NOT EXISTS sightings (account TEXT NOT NULL, bucket TEXT NOT NULL, \
             key TEXT NOT NULL, etag TEXT, size INTEGER NOT NULL, sha256 TEXT NOT NULL, \
             blake3 TEXT, mime TEXT NOT NULL, kind TEXT NOT NULL, flags TEXT NOT NULL, \
             PRIMARY KEY (account, bucket, key)) WITHOUT ROWID",
            None,
        )?;
        self.0.exec(
            "CREATE TABLE IF NOT EXISTS alarms (one INTEGER PRIMARY KEY CHECK (one = 1), \
             began_ms INTEGER NOT NULL, ended_ms INTEGER)",
            None,
        )?;
        // What large objects' stages and puts have done so far (plan.md V6), and their parts.
        self.0.exec(
            "CREATE TABLE IF NOT EXISTS partials (run TEXT NOT NULL, slot TEXT NOT NULL, \
             state TEXT NOT NULL, PRIMARY KEY (run, slot)) WITHOUT ROWID",
            None,
        )?;
        self.0.exec(
            "CREATE TABLE IF NOT EXISTS parts (run TEXT NOT NULL, slot TEXT NOT NULL, \
             number INTEGER NOT NULL, etag TEXT NOT NULL, PRIMARY KEY (run, slot, number)) \
             WITHOUT ROWID",
            None,
        )?;
        // Whether this object steps a shard apart (plan.md V3).
        self.0.exec(
            "CREATE TABLE IF NOT EXISTS role (one INTEGER PRIMARY KEY CHECK (one = 1), \
             shard INTEGER NOT NULL)",
            None,
        )?;
        // The export machines this object steps, each of a run taken apart (0.21.7).
        self.0.exec(
            "CREATE TABLE IF NOT EXISTS export_shards (machine TEXT PRIMARY KEY, \
             parent TEXT NOT NULL, ended INTEGER NOT NULL DEFAULT 0)",
            None,
        )?;
        // The dehydrate machines this object steps (0.21.12), as the exports'.
        self.0.exec(
            "CREATE TABLE IF NOT EXISTS dehydrate_shards (machine TEXT PRIMARY KEY, \
             parent TEXT NOT NULL, ended INTEGER NOT NULL DEFAULT 0)",
            None,
        )?;
        Ok(())
    }

    /// The dehydrate machines this object was ordered to step (0.21.12).
    fn dehydrate_shards(&self) -> std::result::Result<Vec<ExportShardRow>, String> {
        self.0
            .exec(
                "SELECT machine, parent, ended FROM dehydrate_shards ORDER BY machine",
                None,
            )
            .and_then(|c| c.to_array())
            .map_err(sql_err)
    }

    fn put_dehydrate_shard(&self, machine: &str, parent: &str) -> std::result::Result<(), String> {
        self.0
            .exec(
                "INSERT INTO dehydrate_shards (machine, parent, ended) VALUES (?, ?, 0) \
                 ON CONFLICT (machine) DO UPDATE SET parent = excluded.parent, ended = 0",
                vec![machine.into(), parent.into()],
            )
            .map_err(sql_err)?;
        Ok(())
    }

    fn dehydrate_shard_ended(&self, machine: &str) -> std::result::Result<(), String> {
        self.0
            .exec(
                "UPDATE dehydrate_shards SET ended = 1 WHERE machine = ?",
                vec![machine.into()],
            )
            .map_err(sql_err)?;
        Ok(())
    }

    /// The export machines this object was ordered to step (0.21.7): machine, run, ended.
    fn export_shards(&self) -> std::result::Result<Vec<ExportShardRow>, String> {
        self.0
            .exec(
                "SELECT machine, parent, ended FROM export_shards ORDER BY machine",
                None,
            )
            .and_then(|c| c.to_array())
            .map_err(sql_err)
    }

    /// Keeps machine `machine` of run `parent` to step, again if it had ended.
    fn put_export_shard(&self, machine: &str, parent: &str) -> std::result::Result<(), String> {
        self.0
            .exec(
                "INSERT INTO export_shards (machine, parent, ended) VALUES (?, ?, 0) \
                 ON CONFLICT (machine) DO UPDATE SET parent = excluded.parent, ended = 0",
                vec![machine.into(), parent.into()],
            )
            .map(|_| ())
            .map_err(sql_err)
    }

    fn export_shard_ended(&self, machine: &str) -> std::result::Result<(), String> {
        self.0
            .exec(
                "UPDATE export_shards SET ended = 1 WHERE machine = ?",
                vec![machine.into()],
            )
            .map(|_| ())
            .map_err(sql_err)
    }

    fn rows_of(
        &self,
        sql: &str,
        args: Vec<worker::SqlStorageValue>,
    ) -> std::result::Result<Vec<RunRow>, String> {
        let rows: Vec<RowText> = self
            .0
            .exec(sql, args)
            .and_then(|c| c.to_array())
            .map_err(sql_err)?;
        rows.iter()
            .map(|r| serde_json::from_str(&r.row).map_err(|e| e.to_string()))
            .collect()
    }
}

use crate::import::ports::RunRow;

impl crate::import::ports::Db for SqlDb {
    fn row(&self, run: &str) -> std::result::Result<Option<RunRow>, String> {
        Ok(self
            .rows_of("SELECT row FROM runs WHERE run = ?", vec![run.into()])?
            .into_iter()
            .next())
    }

    fn rows(&self) -> std::result::Result<Vec<RunRow>, String> {
        self.rows_of("SELECT row FROM runs ORDER BY updated_ms, run", Vec::new())
    }

    fn put_row(&self, row: &RunRow) -> std::result::Result<(), String> {
        let text = serde_json::to_string(row).map_err(|e| e.to_string())?;
        self.0
            .exec(
                "INSERT INTO runs (run, status, updated_ms, row) VALUES (?, ?, ?, ?) \
                 ON CONFLICT (run) DO UPDATE SET status = excluded.status, \
                 updated_ms = excluded.updated_ms, row = excluded.row",
                vec![
                    row.run.as_str().into(),
                    row.status.word().into(),
                    row.updated_ms.into(),
                    text.into(),
                ],
            )
            .map_err(sql_err)?;
        Ok(())
    }

    fn snapshot(&self, run: &str) -> std::result::Result<Option<String>, String> {
        let pieces: Vec<Piece> = self
            .0
            .exec(
                "SELECT part FROM snapshots WHERE run = ? ORDER BY seq",
                vec![run.into()],
            )
            .and_then(|c| c.to_array())
            .map_err(sql_err)?;
        if pieces.is_empty() {
            return Ok(None);
        }
        Ok(Some(pieces.into_iter().map(|p| p.part).collect()))
    }

    fn put_snapshot(&self, run: &str, snapshot: &str) -> std::result::Result<(), String> {
        self.0
            .exec("DELETE FROM snapshots WHERE run = ?", vec![run.into()])
            .map_err(sql_err)?;
        let mut rest = snapshot;
        let mut seq = 0i64;
        while !rest.is_empty() {
            let mut at = rest.len().min(crate::import::SNAPSHOT_CHUNK);
            while !rest.is_char_boundary(at) {
                at -= 1;
            }
            let (piece, after) = rest.split_at(at);
            self.0
                .exec(
                    "INSERT INTO snapshots (run, seq, part) VALUES (?, ?, ?)",
                    vec![run.into(), seq.into(), piece.into()],
                )
                .map_err(sql_err)?;
            rest = after;
            seq += 1;
        }
        Ok(())
    }

    fn ask_stop(&self, run: &str) -> std::result::Result<(), String> {
        self.0
            .exec("UPDATE runs SET stop = 1 WHERE run = ?", vec![run.into()])
            .map_err(sql_err)?;
        Ok(())
    }

    fn stop_asked(&self, run: &str) -> std::result::Result<bool, String> {
        let flags: Vec<StopFlag> = self
            .0
            .exec("SELECT stop FROM runs WHERE run = ?", vec![run.into()])
            .and_then(|c| c.to_array())
            .map_err(sql_err)?;
        Ok(flags.first().is_some_and(|f| f.stop != 0))
    }

    fn lookup(
        &self,
        account: &str,
        bucket: &str,
        keys: &[String],
    ) -> std::result::Result<std::collections::BTreeMap<String, pigeon_content::Known>, String>
    {
        let mut out = std::collections::BTreeMap::new();
        for batch in keys.chunks(crate::import::LOOKUP_BATCH) {
            let marks = vec!["?"; batch.len()].join(", ");
            let mut args: Vec<worker::SqlStorageValue> = vec![account.into(), bucket.into()];
            args.extend(batch.iter().map(|k| k.as_str().into()));
            let rows: Vec<Sighting> = self
                .0
                .exec(
                    &format!(
                        "SELECT key, etag, size, sha256, blake3, mime, kind, flags FROM sightings \
                         WHERE account = ? AND bucket = ? AND key IN ({marks})"
                    ),
                    args,
                )
                .and_then(|c| c.to_array())
                .map_err(sql_err)?;
            for r in rows {
                let kind = serde_json::from_value(serde_json::Value::String(r.kind))
                    .unwrap_or(pigeon_content::Kind::Other);
                out.insert(
                    r.key,
                    pigeon_content::Known {
                        etag: r.etag,
                        size: u64::try_from(r.size).unwrap_or(0),
                        sha256: r.sha256,
                        blake3: r.blake3,
                        mime: r.mime,
                        kind,
                        flags: r
                            .flags
                            .split(',')
                            .filter(|f| !f.is_empty())
                            .map(str::to_owned)
                            .collect(),
                    },
                );
            }
        }
        Ok(out)
    }

    fn index(
        &self,
        account: &str,
        bucket: &str,
        key: &str,
        known: &pigeon_content::Known,
    ) -> std::result::Result<(), String> {
        let kind = serde_json::to_value(known.kind)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "other".into());
        let null = || worker::SqlStorageValue::Null;
        self.0
            .exec(
                "INSERT INTO sightings (account, bucket, key, etag, size, sha256, blake3, mime, \
                 kind, flags) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT (account, bucket, key) DO UPDATE SET etag = excluded.etag, \
                 size = excluded.size, sha256 = excluded.sha256, blake3 = excluded.blake3, \
                 mime = excluded.mime, kind = excluded.kind, flags = excluded.flags",
                vec![
                    account.into(),
                    bucket.into(),
                    key.into(),
                    known.etag.as_deref().map_or_else(null, Into::into),
                    i64::try_from(known.size).unwrap_or(i64::MAX).into(),
                    known.sha256.as_str().into(),
                    known.blake3.as_deref().map_or_else(null, Into::into),
                    known.mime.as_str().into(),
                    kind.into(),
                    known.flags.join(",").into(),
                ],
            )
            .map_err(sql_err)?;
        Ok(())
    }

    fn alarm_began(&self, now_ms: i64) -> std::result::Result<Option<i64>, String> {
        let last: Vec<AlarmTimes> = self
            .0
            .exec("SELECT began_ms, ended_ms FROM alarms WHERE one = 1", None)
            .and_then(|c| c.to_array())
            .map_err(sql_err)?;
        let lost = last
            .first()
            .filter(|a| a.ended_ms.is_none_or(|e| e < a.began_ms))
            .map(|a| a.began_ms);
        self.0
            .exec(
                "INSERT INTO alarms (one, began_ms, ended_ms) VALUES (1, ?, NULL) \
                 ON CONFLICT (one) DO UPDATE SET began_ms = excluded.began_ms, ended_ms = NULL",
                vec![now_ms.into()],
            )
            .map_err(sql_err)?;
        Ok(lost)
    }

    fn alarm_ended(&self, now_ms: i64) -> std::result::Result<(), String> {
        self.0
            .exec(
                "UPDATE alarms SET ended_ms = ? WHERE one = 1",
                vec![now_ms.into()],
            )
            .map_err(sql_err)?;
        Ok(())
    }

    fn partial(&self, run: &str, slot: &str) -> std::result::Result<Option<String>, String> {
        let rows: Vec<PartialRow> = self
            .0
            .exec(
                "SELECT state FROM partials WHERE run = ? AND slot = ?",
                vec![run.into(), slot.into()],
            )
            .and_then(|c| c.to_array())
            .map_err(sql_err)?;
        Ok(rows.into_iter().next().map(|r| r.state))
    }

    fn put_partial(
        &self,
        run: &str,
        slot: &str,
        state: Option<&str>,
    ) -> std::result::Result<(), String> {
        match state {
            Some(text) => self.0.exec(
                "INSERT INTO partials (run, slot, state) VALUES (?, ?, ?) \
                 ON CONFLICT (run, slot) DO UPDATE SET state = excluded.state",
                vec![run.into(), slot.into(), text.into()],
            ),
            None => self
                .0
                .exec(
                    "DELETE FROM partials WHERE run = ? AND slot = ?",
                    vec![run.into(), slot.into()],
                )
                .and_then(|_| {
                    self.0.exec(
                        "DELETE FROM parts WHERE run = ? AND slot = ?",
                        vec![run.into(), slot.into()],
                    )
                }),
        }
        .map_err(sql_err)?;
        Ok(())
    }

    fn partials(&self, run: &str) -> std::result::Result<Vec<String>, String> {
        let rows: Vec<SlotRow> = self
            .0
            .exec("SELECT slot FROM partials WHERE run = ?", vec![run.into()])
            .and_then(|c| c.to_array())
            .map_err(sql_err)?;
        Ok(rows.into_iter().map(|r| r.slot).collect())
    }

    fn put_part(
        &self,
        run: &str,
        slot: &str,
        number: u16,
        etag: &str,
    ) -> std::result::Result<(), String> {
        self.0
            .exec(
                "INSERT INTO parts (run, slot, number, etag) VALUES (?, ?, ?, ?) \
                 ON CONFLICT (run, slot, number) DO UPDATE SET etag = excluded.etag",
                vec![
                    run.into(),
                    slot.into(),
                    i64::from(number).into(),
                    etag.into(),
                ],
            )
            .map_err(sql_err)?;
        Ok(())
    }

    fn parts(&self, run: &str, slot: &str) -> std::result::Result<Vec<(u16, String)>, String> {
        let rows: Vec<PartRow> = self
            .0
            .exec(
                "SELECT number, etag FROM parts WHERE run = ? AND slot = ? ORDER BY number",
                vec![run.into(), slot.into()],
            )
            .and_then(|c| c.to_array())
            .map_err(sql_err)?;
        Ok(rows
            .into_iter()
            .map(|r| (u16::try_from(r.number).unwrap_or(0), r.etag))
            .collect())
    }

    fn is_shard_object(&self) -> std::result::Result<bool, String> {
        let rows: Vec<RoleRow> = self
            .0
            .exec("SELECT shard FROM role WHERE one = 1", None)
            .and_then(|c| c.to_array())
            .map_err(sql_err)?;
        Ok(rows.first().is_some_and(|r| r.shard != 0))
    }

    fn mark_shard_object(&self) -> std::result::Result<(), String> {
        self.0
            .exec(
                "INSERT INTO role (one, shard) VALUES (1, 1) \
                 ON CONFLICT (one) DO UPDATE SET shard = 1",
                None,
            )
            .map_err(sql_err)?;
        Ok(())
    }
}

#[derive(serde::Deserialize)]
struct PartialRow {
    state: String,
}

#[derive(serde::Deserialize)]
struct SlotRow {
    slot: String,
}

#[derive(serde::Deserialize)]
struct PartRow {
    number: i64,
    etag: String,
}

#[derive(serde::Deserialize)]
struct RoleRow {
    shard: i64,
}

#[derive(serde::Deserialize)]
struct ExportShardRow {
    machine: String,
    parent: String,
    ended: i64,
}

/// The space's other importer objects (plan.md V3): a shard's, by the name `<space>/<run>`,
/// and the space's, by the space's id.
struct ImporterObjects {
    env: Env,
    space: String,
}

impl ImporterObjects {
    async fn ask(
        &self,
        name: &str,
        path: &str,
        body: String,
    ) -> std::result::Result<Response, String> {
        let ns = self.env.durable_object(IMPORTER).map_err(err)?;
        let stub = ns
            .id_from_name(name)
            .and_then(|id| id.get_stub())
            .map_err(err)?;
        let mut init = RequestInit::new();
        init.with_method(Method::Post).with_body(Some(body.into()));
        let r = Request::new_with_init(&format!("https://importer{path}"), &init).map_err(err)?;
        let mut resp = stub.fetch_with_request(r).await.map_err(err)?;
        if resp.status_code() >= 300 {
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("{path}: {} {text}", resp.status_code()));
        }
        Ok(resp)
    }
}

impl crate::export::ports::Objects for ImporterObjects {
    async fn shard(
        &self,
        machine: &str,
        parent: &str,
        now: bool,
    ) -> std::result::Result<String, String> {
        let body = serde_json::json!({ "run": machine, "parent": parent, "now": now }).to_string();
        let name = crate::export::shard_object(&self.space, machine);
        let mut resp = self.ask(&name, "/export-shard", body).await?;
        resp.text().await.map_err(err)
    }

    async fn space(&self) -> std::result::Result<String, String> {
        let body = serde_json::json!({ "run": "" }).to_string();
        let mut resp = self.ask(&self.space, "/export", body).await?;
        resp.text().await.map_err(err)
    }
}

impl crate::import::ports::Objects for ImporterObjects {
    async fn shard(&self, run: &str, path: &str) -> std::result::Result<String, String> {
        let body = serde_json::json!({ "run": run, "shard": true }).to_string();
        let mut resp = self
            .ask(&format!("{}/{run}", self.space), path, body)
            .await?;
        resp.text().await.map_err(err)
    }

    async fn space(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> std::result::Result<serde_json::Value, String> {
        let mut resp = self.ask(&self.space, path, body.to_string()).await?;
        resp.json().await.map_err(err)
    }
}

/// The space's imported buckets through their bindings (plan.md S2, S5), and the content
/// bucket their objects are piped into: a read's body (a `ReadableStream`) handed to the put
/// as it is, so the bytes never enter WebAssembly, with `sha256` set for R2 to check.
struct ImportedBuckets {
    buckets: Vec<(String, worker::Bucket)>,
    content: worker::Bucket,
}

impl ImportedBuckets {
    fn bucket(&self, name: &str) -> std::result::Result<&worker::Bucket, String> {
        self.buckets
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, b)| b)
            .ok_or_else(|| format!("the Worker does not bind the imported bucket {name}"))
    }

    /// `key` at `etag` (a range of it when given), refused when it is no longer that object.
    async fn body_of(
        &self,
        bucket: &str,
        key: &str,
        etag: &str,
        range: Option<(u64, u64)>,
    ) -> std::result::Result<worker::Data, String> {
        let mut get = self.bucket(bucket)?.get(key).only_if(Conditional {
            etag_matches: Some(etag.to_owned()),
            ..Default::default()
        });
        if let Some((offset, length)) = range {
            get = get.range(Range::OffsetWithLength { offset, length });
        }
        let o = get
            .execute()
            .await
            .map_err(err)?
            .ok_or_else(|| format!("{key} is gone from {bucket}"))?;
        let body = o
            .body()
            .ok_or_else(|| format!("{key} changed in {bucket} since it was read"))?;
        match body.response_body().map_err(err)? {
            worker::ResponseBody::Stream(s) => Ok(worker::Data::ReadableStream(s)),
            worker::ResponseBody::Body(b) => Ok(worker::Data::Bytes(b)),
            worker::ResponseBody::Empty => Ok(worker::Data::Empty),
        }
    }
}

impl crate::import::ports::Imported for ImportedBuckets {
    fn has(&self, bucket: &str) -> bool {
        self.buckets.iter().any(|(n, _)| n == bucket)
    }

    async fn list(
        &self,
        bucket: &str,
        prefix: &str,
        after: Option<&str>,
        cursor: Option<&str>,
        max: u32,
    ) -> std::result::Result<(Vec<pigeon_buckets::Object>, Option<String>), String> {
        let mut list = self
            .bucket(bucket)?
            .list()
            .prefix(prefix)
            .limit(max.clamp(1, 1000));
        match (cursor, after) {
            (Some(c), _) => list = list.cursor(c),
            (None, Some(a)) => list = list.start_after(a),
            (None, None) => {}
        }
        let page = list.execute().await.map_err(err)?;
        let objects = page
            .objects()
            .iter()
            .map(|o| pigeon_buckets::Object {
                key: o.key(),
                size: o.size(),
                etag: o.etag(),
                last_modified: pigeon_kit::env::format_time(o.uploaded().as_millis() as i64),
            })
            .collect();
        Ok((objects, page.truncated().then(|| page.cursor()).flatten()))
    }

    async fn read(
        &self,
        bucket: &str,
        key: &str,
        etag: Option<&str>,
        offset: u64,
        length: u64,
    ) -> std::result::Result<Option<(Vec<u8>, String)>, String> {
        let b = self.bucket(bucket)?;
        // At or past its end: none (R2 refuses such a range).
        if offset > 0
            && let Some(h) = b.head(key).await.map_err(err)?
            && offset >= h.size()
        {
            return Ok(None);
        }
        let mut get = b.get(key).range(Range::OffsetWithLength { offset, length });
        if let Some(e) = etag {
            get = get.only_if(Conditional {
                etag_matches: Some(e.to_owned()),
                ..Default::default()
            });
        }
        let Some(o) = get.execute().await.map_err(err)? else {
            return Err(format!("{key} is not in {bucket}"));
        };
        let tag = o.etag();
        let body = o
            .body()
            .ok_or_else(|| format!("{key} changed in {bucket} since it was read"))?;
        Ok(Some((body.bytes().await.map_err(err)?, tag)))
    }

    async fn copy(
        &self,
        bucket: &str,
        key: &str,
        etag: &str,
        to: &str,
        content_type: &str,
        sha256: &str,
        blake3: Option<&str>,
    ) -> std::result::Result<bool, String> {
        if self.content.head(to).await.map_err(err)?.is_some() {
            return Ok(false);
        }
        let body = self.body_of(bucket, key, etag, None).await?;
        let digest = hex::decode(sha256).map_err(|e| e.to_string())?;
        let put = self
            .content
            .put(to, body)
            .http_metadata(HttpMetadata {
                content_type: Some(content_type.to_owned()),
                ..Default::default()
            })
            .custom_metadata(sha_meta(Some(sha256), blake3))
            .only_if(Conditional {
                etag_does_not_match: Some("*".into()),
                ..Default::default()
            })
            // R2 refuses the put when the bytes piped do not hash to it.
            .sha256(digest);
        Ok(put.execute().await.map_err(err)?.is_some())
    }

    async fn copy_part(
        &self,
        bucket: &str,
        key: &str,
        etag: &str,
        offset: u64,
        length: u64,
        to: &str,
        upload: &str,
        number: u16,
    ) -> std::result::Result<String, String> {
        let body = self
            .body_of(bucket, key, etag, Some((offset, length)))
            .await?;
        let up = self
            .content
            .resume_multipart_upload(to, upload)
            .map_err(err)?;
        let part = up.upload_part(number, body).await.map_err(err)?;
        Ok(part.etag())
    }
}

/// The content bucket (`DATA`, or `CONTENT` when the settings name one: plan.md B10) through
/// workers-rs, for the importer: `sha256` (and `blake3`) as
/// custom metadata (`x-amz-meta-sha256` through the S3 API), the bytes checked against it on
/// a single put, create-only writes.
struct ContentBucket(worker::Bucket);

fn sha_meta(sha256: Option<&str>, blake3: Option<&str>) -> HashMap<String, String> {
    let sha = sha256.map(|s| (crate::import::SHA256_META.to_owned(), s.to_owned()));
    let b3 = blake3.map(|s| (crate::import::BLAKE3_META.to_owned(), s.to_owned()));
    sha.into_iter().chain(b3).collect()
}

impl crate::import::ports::Content for ContentBucket {
    async fn head(&self, key: &str) -> std::result::Result<Option<Head>, String> {
        let Some(o) = self.0.head(key).await.map_err(err)? else {
            return Ok(None);
        };
        let meta = o.custom_metadata().map_err(err)?;
        Ok(Some(Head {
            size: o.size(),
            sha256: meta.get(crate::import::SHA256_META).cloned(),
            blake3: meta.get(crate::import::BLAKE3_META).cloned(),
        }))
    }

    async fn get(&self, key: &str) -> std::result::Result<Option<Vec<u8>>, String> {
        let Some(o) = self.0.get(key).execute().await.map_err(err)? else {
            return Ok(None);
        };
        match o.body() {
            Some(b) => b.bytes().await.map(Some).map_err(err),
            None => Ok(Some(Vec::new())),
        }
    }

    async fn read(
        &self,
        key: &str,
        offset: u64,
        length: u64,
    ) -> std::result::Result<Vec<u8>, String> {
        let o = self
            .0
            .get(key)
            .range(Range::OffsetWithLength { offset, length })
            .execute()
            .await
            .map_err(err)?
            .ok_or("missing object")?;
        o.body().ok_or("no body")?.bytes().await.map_err(err)
    }

    /// Create-only twice over: nothing there at a `HEAD`, then a put conditional on no object
    /// (`onlyIf` `etagDoesNotMatch: "*"`), answered none when one is there.
    async fn create(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        sha256: Option<&str>,
        blake3: Option<&str>,
    ) -> std::result::Result<bool, String> {
        if self.0.head(key).await.map_err(err)?.is_some() {
            return Ok(false);
        }
        let mut put = self
            .0
            .put(key, bytes)
            .http_metadata(HttpMetadata {
                content_type: Some(content_type.to_owned()),
                ..Default::default()
            })
            .custom_metadata(sha_meta(sha256, blake3))
            .only_if(Conditional {
                etag_does_not_match: Some("*".into()),
                ..Default::default()
            });
        if let Some(digest) = sha256.and_then(|s| hex::decode(s).ok()) {
            // R2 refuses the put when the bytes do not hash to it.
            put = put.sha256(digest);
        }
        Ok(put.execute().await.map_err(err)?.is_some())
    }

    async fn put(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> std::result::Result<(), String> {
        self.0
            .put(key, bytes)
            .http_metadata(HttpMetadata {
                content_type: Some(content_type.to_owned()),
                cache_control: Some("no-store".into()),
                ..Default::default()
            })
            .execute()
            .await
            .map_err(err)?;
        Ok(())
    }

    async fn delete(&self, key: &str) -> std::result::Result<(), String> {
        self.0.delete(key).await.map_err(err)
    }

    async fn start_multipart(
        &self,
        key: &str,
        content_type: &str,
        sha256: Option<&str>,
        blake3: Option<&str>,
    ) -> std::result::Result<String, String> {
        let up = self
            .0
            .create_multipart_upload(key)
            .http_metadata(HttpMetadata {
                content_type: Some(content_type.to_owned()),
                ..Default::default()
            })
            .custom_metadata(sha_meta(sha256, blake3))
            .execute()
            .await
            .map_err(err)?;
        Ok(up.upload_id().await)
    }

    async fn upload_part(
        &self,
        key: &str,
        upload: &str,
        number: u16,
        bytes: Vec<u8>,
    ) -> std::result::Result<String, String> {
        let up = self.0.resume_multipart_upload(key, upload).map_err(err)?;
        let part = up.upload_part(number, bytes).await.map_err(err)?;
        Ok(part.etag())
    }

    async fn complete_multipart(
        &self,
        key: &str,
        upload: &str,
        parts: Vec<(u16, String)>,
    ) -> std::result::Result<(), String> {
        let up = self.0.resume_multipart_upload(key, upload).map_err(err)?;
        up.complete(parts.into_iter().map(|(n, e)| UploadedPart::new(n, e)))
            .await
            .map_err(err)?;
        Ok(())
    }

    async fn abort_multipart(&self, key: &str, upload: &str) -> std::result::Result<(), String> {
        let up = self.0.resume_multipart_upload(key, upload).map_err(err)?;
        up.abort().await.map_err(err)
    }
}

/// A request to a bucket provider's API (S3-signed, or B2's own), `cache: 'no-store'`: the
/// subrequest is never answered from Cloudflare's cache nor rewritten for it, which drops a
/// `Range` on objects of static file types (0.21.8). Workers take `no-store` from the
/// compatibility date 2024-11-11 (`cache_option_enabled`); before it the option makes the
/// request fail to build, and it is built without it, as it was before 0.21.8.
fn uncached(url: &str, init: &mut RequestInit) -> Result<Request> {
    init.with_cache(CacheMode::NoStore);
    match Request::new_with_init(url, init) {
        Ok(r) => Ok(r),
        Err(_) => {
            init.cache = None;
            Request::new_with_init(url, init)
        }
    }
}

/// The source's S3 API through the runtime's `fetch`: the signed request as it is, but for
/// `host`, which `fetch` sets from the URL; never cached ([`uncached`]).
struct SourceFetch;

impl crate::import::ports::Fetch for SourceFetch {
    async fn send(
        &self,
        req: &pigeon_buckets_s3::Request,
    ) -> std::result::Result<(u16, Vec<u8>), String> {
        let (status, body, _) = self.send_with_retry(req).await?;
        Ok((status, body))
    }

    /// The answer, with its `Retry-After` on a status that is not a success (a throttle's
    /// wait, 0.21.10).
    async fn send_with_retry(
        &self,
        req: &pigeon_buckets_s3::Request,
    ) -> std::result::Result<(u16, Vec<u8>, Option<String>), String> {
        // The URL names the source; never the headers, which carry the signature.
        let what = req.url.split('?').next().unwrap_or_default().to_owned();
        let e = |e: worker::Error| format!("{what}: {e}");
        let h = Headers::new();
        for (k, v) in req.headers.iter().filter(|(k, _)| k != "host") {
            h.set(k, v).map_err(e)?;
        }
        let mut init = RequestInit::new();
        init.with_method(match req.method.as_str() {
            "HEAD" => Method::Head,
            _ => Method::Get,
        })
        .with_headers(h)
        // Workers take only `follow` and `manual` (`error` makes the request itself fail to
        // build): a redirect is never followed, and its 3xx is answered as the source's, which
        // the importer refuses as any status it does not take.
        .with_redirect(RequestRedirect::Manual);
        let r = uncached(&req.url, &mut init).map_err(e)?;
        let mut resp = Fetch::Request(r).send().await.map_err(e)?;
        let status = resp.status_code();
        let retry = if (200..300).contains(&status) {
            None
        } else {
            resp.headers().get("retry-after").ok().flatten()
        };
        let body = resp.bytes().await.map_err(e)?;
        Ok((status, body, retry))
    }

    async fn pause(&self, ms: u64) {
        worker::Delay::from(std::time::Duration::from_millis(ms)).await;
    }
}

impl crate::copy::Fetch for SourceFetch {
    async fn send(
        &self,
        req: &pigeon_buckets_s3::Request,
    ) -> std::result::Result<(u16, Vec<u8>), String> {
        crate::import::ports::Fetch::send(self, req).await
    }
}

/// The source's keys a bucket import's listing and job take: the Worker secrets the
/// `buckets.import` selection names (`key_id`, `secret`), else the `buckets.hydrate`
/// selection's (`transport::copies::source_secrets`), and what is not set, named.
fn source_keys(env: &Env, s: &Served) -> (Option<pigeon_buckets::Keys>, String) {
    let names = match pigeon_runtime_transport::copies::source_secrets(&s.space.record) {
        Ok(names) => names,
        Err(e) => return (None, e),
    };
    let (mut key_id, mut secret_key, mut missing) = (None, None, Vec::new());
    for (option, name) in names {
        let value = secret(env, &name);
        if value.is_none() {
            missing.push(format!("${{{name}}}"));
        }
        match option {
            "key_id" => key_id = value,
            _ => secret_key = value,
        }
    }
    let keys = key_id
        .zip(secret_key)
        .map(|(access_key_id, secret_access_key)| pigeon_buckets::Keys {
            access_key_id,
            secret_access_key,
        });
    (keys, missing.join(", "))
}

/// The Worker's clock, and its randomness, for the importer's machines.
pub(crate) struct WorkerClock;

impl crate::import::ports::Clock for WorkerClock {
    fn now_ms(&self) -> i64 {
        now_ms()
    }

    fn env(&self) -> KitEnv {
        kit_env().unwrap_or(KitEnv {
            now_ms: now_ms(),
            entropy: [0; 32],
        })
    }
}

// Bindings.

pub(crate) fn err(e: worker::Error) -> String {
    format!("r2: {e}")
}

/// A bucket through workers-rs, for the console: conditional writes on the etag. Its keys are
/// under `prefix` (mail's `mail/` in the data bucket), which listing strips.
pub(crate) struct R2 {
    bucket: worker::Bucket,
    prefix: &'static str,
    /// How many operations it was asked for (`server-timing`).
    ops: std::cell::Cell<usize>,
}

impl R2 {
    fn new(bucket: worker::Bucket, prefix: &'static str) -> Self {
        R2 {
            bucket,
            prefix,
            ops: Default::default(),
        }
    }

    fn op(&self) {
        self.ops.set(self.ops.get() + 1);
    }

    fn at(&self, key: &str) -> String {
        format!("{}{key}", self.prefix)
    }

    /// An object listed or headed, as [`crate::store::Object`], its key without the prefix.
    fn object(&self, o: &Object) -> crate::store::Object {
        let key = o.key();
        crate::store::Object {
            key: key.strip_prefix(self.prefix).unwrap_or(&key).to_owned(),
            size: o.size(),
            etag: o.etag(),
            uploaded_ms: o.uploaded().as_millis() as i64,
            content_type: o.http_metadata().content_type,
        }
    }
}

impl Store for R2 {
    async fn get(&self, key: &str) -> std::result::Result<Option<Got>, String> {
        self.op();
        let Some(o) = self.bucket.get(self.at(key)).execute().await.map_err(err)? else {
            return Ok(None);
        };
        let etag = o.etag();
        let bytes = match o.body() {
            Some(b) => b.bytes().await.map_err(err)?,
            None => Vec::new(),
        };
        Ok(Some(Got { bytes, etag }))
    }

    async fn has(&self, key: &str) -> std::result::Result<bool, String> {
        self.op();
        Ok(self.bucket.head(self.at(key)).await.map_err(err)?.is_some())
    }

    async fn put(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        cache_control: Option<&str>,
    ) -> std::result::Result<(), String> {
        self.op();
        self.bucket
            .put(self.at(key), bytes)
            .http_metadata(HttpMetadata {
                content_type: Some(content_type.to_owned()),
                cache_control: cache_control.map(str::to_owned),
                ..Default::default()
            })
            .execute()
            .await
            .map_err(err)?;
        Ok(())
    }

    async fn put_if(
        &self,
        key: &str,
        bytes: Vec<u8>,
        etag: &str,
    ) -> std::result::Result<bool, String> {
        self.op();
        let r = self
            .bucket
            .put(self.at(key), bytes)
            .http_metadata(HttpMetadata {
                content_type: Some("application/json".into()),
                cache_control: Some("no-store".into()),
                ..Default::default()
            })
            .only_if(Conditional {
                etag_matches: Some(etag.to_owned()),
                ..Default::default()
            })
            .execute()
            .await
            .map_err(err)?;
        Ok(r.is_some())
    }

    async fn delete(&self, key: &str) -> std::result::Result<(), String> {
        self.op();
        self.bucket.delete(self.at(key)).await.map_err(err)
    }

    async fn sum(&self, key: &str) -> std::result::Result<Option<(u64, Option<String>)>, String> {
        self.op();
        let o = self.bucket.head(self.at(key)).await.map_err(err)?;
        Ok(o.map(|o| (o.size(), o.checksum().sha256.map(hex::encode))))
    }

    async fn count(&self, prefix: &str, cap: usize) -> std::result::Result<(usize, bool), String> {
        self.op();
        let page = self
            .bucket
            .list()
            .prefix(self.at(prefix))
            .limit(cap.clamp(1, 1000) as u32)
            .execute()
            .await
            .map_err(err)?;
        Ok((page.objects().len(), page.truncated()))
    }

    fn ops(&self) -> usize {
        self.ops.get()
    }

    async fn page(
        &self,
        prefix: &str,
        delimiter: Option<&str>,
        cursor: Option<&str>,
        limit: u32,
    ) -> std::result::Result<crate::store::Page, String> {
        self.op();
        let mut l = self
            .bucket
            .list()
            .prefix(self.at(prefix))
            .limit(limit.clamp(1, 1000))
            .include(vec![worker::Include::HttpMetadata]);
        if let Some(d) = delimiter.filter(|d| !d.is_empty()) {
            l = l.delimiter(d.to_owned());
        }
        if let Some(c) = cursor {
            l = l.cursor(c.to_owned());
        }
        let page = l.execute().await.map_err(err)?;
        let strip = |k: String| k.strip_prefix(self.prefix).unwrap_or(&k).to_owned();
        Ok(crate::store::Page {
            objects: page.objects().iter().map(|o| self.object(o)).collect(),
            prefixes: page.delimited_prefixes().into_iter().map(strip).collect(),
            cursor: if page.truncated() {
                page.cursor()
            } else {
                None
            },
        })
    }

    async fn head(&self, key: &str) -> std::result::Result<Option<crate::store::Object>, String> {
        self.op();
        Ok(self
            .bucket
            .head(self.at(key))
            .await
            .map_err(err)?
            .map(|o| self.object(&o)))
    }

    async fn range(
        &self,
        key: &str,
        offset: u64,
        length: u64,
    ) -> std::result::Result<Option<(Vec<u8>, u64)>, String> {
        self.op();
        if length == 0 {
            return Ok(self.head(key).await?.map(|o| (Vec::new(), o.size)));
        }
        let Some(o) = self
            .bucket
            .get(self.at(key))
            .range(Range::OffsetWithLength { offset, length })
            .execute()
            .await
            .map_err(err)?
        else {
            return Ok(None);
        };
        let size = o.size();
        let bytes = match o.body() {
            Some(b) => b.bytes().await.map_err(err)?,
            None => Vec::new(),
        };
        Ok(Some((bytes, size)))
    }

    async fn list(&self, prefix: &str) -> std::result::Result<Vec<Listed>, String> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..10 {
            let mut l = self.bucket.list().prefix(self.at(prefix));
            if let Some(c) = &cursor {
                l = l.cursor(c.clone());
            }
            self.op();
            let page = l.execute().await.map_err(err)?;
            for o in page.objects() {
                let key = o.key();
                out.push(Listed {
                    key: key.strip_prefix(self.prefix).unwrap_or(&key).to_owned(),
                    uploaded_ms: o.uploaded().as_millis() as i64,
                    etag: o.etag(),
                });
            }
            match (page.truncated(), page.cursor()) {
                (true, Some(c)) => cursor = Some(c),
                _ => break,
            }
        }
        Ok(out)
    }
}

/// Cloudflare's API through the runtime's `fetch`.
struct FetchHttp;

impl pigeon_runtime_transport::Http for FetchHttp {
    async fn send(
        &self,
        req: &cf::Request,
        token: &str,
    ) -> std::result::Result<cf::Response, String> {
        let what = req.what();
        let e = |e: worker::Error| format!("{what}: {e}");
        let h = Headers::new();
        h.set("authorization", &format!("Bearer {token}"))
            .map_err(e)?;
        let body: Option<Vec<u8>> = match &req.body {
            cf::Body::None => None,
            cf::Body::Json(v) => {
                h.set("content-type", "application/json").map_err(e)?;
                Some(serde_json::to_vec(v).map_err(|x| format!("{what}: {x}"))?)
            }
            cf::Body::Bytes { bytes, headers } => {
                for (k, v) in headers {
                    h.set(k, v).map_err(e)?;
                }
                Some(bytes.clone())
            }
            cf::Body::Multipart(parts) => {
                let (ct, bytes) = cf::multipart(parts).map_err(|p| format!("{what}: {p}"))?;
                h.set("content-type", &ct).map_err(e)?;
                Some(bytes)
            }
        };
        let mut init = RequestInit::new();
        init.with_method(match req.method {
            cf::Method::Get => Method::Get,
            cf::Method::Post => Method::Post,
            cf::Method::Put => Method::Put,
            cf::Method::Delete => Method::Delete,
        })
        .with_headers(h);
        if let Some(b) = body {
            init.with_body(Some(worker::js_sys::Uint8Array::from(b.as_slice()).into()));
        }
        let url = format!("{}{}", cf::BASE, req.path);
        let r = Request::new_with_init(&url, &init).map_err(e)?;
        let mut resp = Fetch::Request(r).send().await.map_err(e)?;
        let status = resp.status_code();
        let body = resp.bytes().await.map_err(e)?;
        Ok(cf::Response { status, body })
    }

    /// A git remote's smart HTTP (plan.md A5): refused past `max` bytes, by its length when
    /// it says one, else once read.
    async fn send_to(
        &self,
        method: cf::Method,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
        max: usize,
    ) -> std::result::Result<cf::Response, String> {
        let what = format!("{} {url}", method.as_str());
        let e = |e: worker::Error| format!("{what}: {e}");
        let h = Headers::new();
        for (k, v) in headers {
            h.set(k, v).map_err(e)?;
        }
        let mut init = RequestInit::new();
        init.with_method(match method {
            cf::Method::Get => Method::Get,
            cf::Method::Post => Method::Post,
            cf::Method::Put => Method::Put,
            cf::Method::Delete => Method::Delete,
        })
        .with_headers(h);
        if let Some(b) = body {
            init.with_body(Some(worker::js_sys::Uint8Array::from(b).into()));
        }
        let r = Request::new_with_init(url, &init).map_err(e)?;
        let mut resp = Fetch::Request(r).send().await.map_err(e)?;
        let status = resp.status_code();
        let said = resp
            .headers()
            .get("content-length")
            .ok()
            .flatten()
            .and_then(|l| l.parse::<usize>().ok());
        if said.is_some_and(|n| n > max) {
            return Err(format!("{what}: the answer is over {max} bytes"));
        }
        let body = resp.bytes().await.map_err(e)?;
        if body.len() > max {
            return Err(format!("{what}: the answer is over {max} bytes"));
        }
        Ok(cf::Response { status, body })
    }

    async fn pause(&self, ms: u64) {
        worker::Delay::from(std::time::Duration::from_millis(ms)).await;
    }
}

/// APNs through the runtime's `fetch`, which speaks HTTP/2 to it. An error is not passed on:
/// its words may hold the URL, and so the device token.
struct FetchApns;

impl FetchApns {
    async fn post(send: &pigeon_cloud_apns::waiting::Send, token: &str) -> Result<(u16, Vec<u8>)> {
        let h = Headers::new();
        h.set("authorization", &format!("bearer {token}"))?;
        h.set("content-type", "application/json")?;
        for (k, v) in &send.headers {
            h.set(k, v)?;
        }
        let mut init = RequestInit::new();
        init.with_method(Method::Post)
            .with_headers(h)
            .with_body(Some(send.payload.as_str().into()));
        let r = Request::new_with_init(&send.url, &init)?;
        let mut resp = Fetch::Request(r).send().await?;
        Ok((resp.status_code(), resp.bytes().await?))
    }
}

impl console::push::Apns for FetchApns {
    async fn send(
        &self,
        send: &pigeon_cloud_apns::waiting::Send,
        token: &str,
    ) -> std::result::Result<console::push::Answer, console::push::Unsent> {
        Self::post(send, token)
            .await
            .map(|(status, body)| console::push::Answer { status, body })
            .map_err(|_| console::push::Unsent)
    }

    async fn pause(&self, ms: u64) {
        worker::Delay::from(std::time::Duration::from_millis(ms)).await;
    }
}

/// Another platform's federation endpoints through the runtime's `fetch`.
/// The Worker's outbound federation calls. A call to a name this space lends under its own
/// zone is answered in-process, as the lease table answers any request to it ([`lent`]): a
/// Worker's `fetch()` to its own route on its own zone does not reach it (plan.md L, runtime
/// 0.13.1). Any other URL is fetched.
struct FetchWeb<'a> {
    env: &'a Env,
    s: &'a Served,
}

impl<'a> FetchWeb<'a> {
    fn of(env: &'a Env, s: &'a Served) -> Self {
        Self { env, s }
    }
}

impl crate::federation::Web for FetchWeb<'_> {
    async fn post_json(
        &self,
        url: &str,
        bearer: Option<&str>,
        body: &serde_json::Value,
    ) -> std::result::Result<(u16, serde_json::Value), String> {
        let e = |e: worker::Error| format!("{url}: {e}");
        let h = Headers::new();
        h.set("content-type", "application/json").map_err(e)?;
        h.set("accept", "application/json").map_err(e)?;
        if let Some(t) = bearer {
            h.set("authorization", &format!("Bearer {t}")).map_err(e)?;
        }
        let bytes = serde_json::to_vec(body).map_err(|x| format!("{url}: {x}"))?;
        let mut init = RequestInit::new();
        init.with_method(Method::Post)
            .with_headers(h)
            .with_body(Some(
                worker::js_sys::Uint8Array::from(bytes.as_slice()).into(),
            ));
        let r = Request::new_with_init(url, &init).map_err(e)?;
        let mut resp = match self.s.lent_url(url) {
            Some((host, path)) => {
                let table = serving(self.env, self.s).await;
                if table.table.is_own(&host, now_ms()) {
                    // The space's own lease is this Worker's console: nothing calls it from here.
                    return Err(format!("{url}: a call to the space's own name"));
                }
                lent(
                    r,
                    self.env,
                    &table,
                    &host,
                    &path,
                    now_ms(),
                    &self.s.gate.paths,
                )
                .await
                .map_err(e)?
            }
            None => Fetch::Request(r).send().await.map_err(e)?,
        };
        let status = resp.status_code();
        let text = resp.text().await.map_err(e)?;
        // A refusal is the one empty 404, not JSON: it reads as its status alone.
        let v = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
        Ok((status, v))
    }
}

/// The mail bucket through workers-rs: its keys under a prefix (`mail/` in the data bucket).
struct MailBucket(worker::Bucket, &'static str);

impl MailBucket {
    fn at(&self, key: &str) -> String {
        format!("{}{key}", self.1)
    }
}

impl mail::Bucket for MailBucket {
    async fn head(&self, key: &str) -> std::result::Result<Option<Head>, String> {
        let Some(o) = self.0.head(self.at(key)).await.map_err(err)? else {
            return Ok(None);
        };
        let sha256 = o.custom_metadata().map_err(err)?.get(SHA256_META).cloned();
        Ok(Some(Head {
            size: o.size(),
            sha256,
            blake3: None,
        }))
    }

    async fn put(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        sha256: &str,
    ) -> std::result::Result<(), String> {
        let meta = HashMap::from([(SHA256_META.to_owned(), sha256.to_owned())]);
        self.0
            .put(self.at(key), bytes)
            .http_metadata(HttpMetadata {
                content_type: Some(content_type.to_owned()),
                ..Default::default()
            })
            .custom_metadata(meta)
            .execute()
            .await
            .map_err(err)?;
        Ok(())
    }

    async fn read(
        &self,
        key: &str,
        offset: u64,
        length: u64,
    ) -> std::result::Result<Vec<u8>, String> {
        let o = self
            .0
            .get(self.at(key))
            .range(Range::OffsetWithLength { offset, length })
            .execute()
            .await
            .map_err(err)?
            .ok_or("missing object")?;
        o.body().ok_or("no body")?.bytes().await.map_err(err)
    }

    async fn delete(&self, key: &str) -> std::result::Result<(), String> {
        self.0.delete(self.at(key)).await.map_err(err)
    }

    async fn start_multipart(
        &self,
        key: &str,
        content_type: &str,
        sha256: &str,
    ) -> std::result::Result<String, String> {
        let meta = HashMap::from([(SHA256_META.to_owned(), sha256.to_owned())]);
        let up = self
            .0
            .create_multipart_upload(self.at(key))
            .http_metadata(HttpMetadata {
                content_type: Some(content_type.to_owned()),
                ..Default::default()
            })
            .custom_metadata(meta)
            .execute()
            .await
            .map_err(err)?;
        Ok(up.upload_id().await)
    }

    async fn upload_part(
        &self,
        key: &str,
        upload: &str,
        number: u16,
        bytes: Vec<u8>,
    ) -> std::result::Result<String, String> {
        let up = self
            .0
            .resume_multipart_upload(self.at(key), upload)
            .map_err(err)?;
        let part = up.upload_part(number, bytes).await.map_err(err)?;
        Ok(part.etag())
    }

    async fn complete_multipart(
        &self,
        key: &str,
        upload: &str,
        parts: Vec<(u16, String)>,
    ) -> std::result::Result<(), String> {
        let up = self
            .0
            .resume_multipart_upload(self.at(key), upload)
            .map_err(err)?;
        up.complete(parts.into_iter().map(|(n, e)| UploadedPart::new(n, e)))
            .await
            .map_err(err)?;
        Ok(())
    }
}

// Exports (`crate::export`): stepped by the space's `Importer` object.

/// Backblaze B2 over the Worker's `fetch`: a request sent as it is, never redirected, never
/// cached ([`uncached`]).
struct ExportWeb;

impl crate::export::ports::Web for ExportWeb {
    async fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Vec<u8>,
    ) -> std::result::Result<crate::export::ports::Sent, String> {
        // The URL names the request; never the headers, which carry the key or the token.
        let what = format!("{method} {}", url.split('?').next().unwrap_or_default());
        let e = |e: worker::Error| format!("{what}: {e}");
        let h = Headers::new();
        for (k, v) in headers.iter().filter(|(k, _)| k != "host") {
            h.set(k, v).map_err(e)?;
        }
        let mut init = RequestInit::new();
        init.with_method(match method {
            "HEAD" => Method::Head,
            "PUT" => Method::Put,
            "POST" => Method::Post,
            "DELETE" => Method::Delete,
            _ => Method::Get,
        })
        .with_headers(h)
        .with_redirect(RequestRedirect::Manual);
        if !body.is_empty() {
            init.with_body(Some(
                worker::js_sys::Uint8Array::from(body.as_slice()).into(),
            ));
        }
        let r = uncached(url, &mut init).map_err(e)?;
        let mut resp = Fetch::Request(r).send().await.map_err(e)?;
        let status = resp.status_code();
        let headers = resp
            .headers()
            .entries()
            .map(|(k, v)| (k.to_ascii_lowercase(), v))
            .collect();
        let body = if method == "HEAD" {
            Vec::new()
        } else {
            resp.bytes().await.map_err(e)?
        };
        Ok(crate::export::ports::Sent {
            status,
            headers,
            body,
        })
    }
}

/// The space's own bound buckets, by the names the account holds them under: the data
/// bucket (`DATA`), `[buckets] content` (`CONTENT`) and `[buckets] imported` (`IMPORTED_<n>`).
struct ExportBuckets {
    buckets: Vec<(String, worker::Bucket)>,
}

impl ExportBuckets {
    fn of(env: &Env, s: &Served) -> ExportBuckets {
        let mut buckets = Vec::new();
        if let Some(b) = &s.space.settings.buckets {
            let mut named = vec![(b.data.clone(), "DATA".to_owned())];
            if let Some(c) = &b.content {
                named.push((c.clone(), "CONTENT".to_owned()));
            }
            for (n, name) in b.imported.iter().enumerate() {
                named.push((name.clone(), pigeon_spaces::host::imported_binding(n)));
            }
            for (name, binding) in named {
                if let Ok(bucket) = env.bucket(&binding) {
                    buckets.push((name, bucket));
                }
            }
        }
        ExportBuckets { buckets }
    }

    fn bucket(&self, name: &str) -> std::result::Result<&worker::Bucket, String> {
        self.buckets
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, b)| b)
            .ok_or_else(|| format!("the Worker does not bind {name}"))
    }
}

impl crate::export::ports::Source for ExportBuckets {
    fn has(&self, bucket: &str) -> bool {
        self.buckets.iter().any(|(n, _)| n == bucket)
    }

    async fn list(
        &self,
        bucket: &str,
        prefix: &str,
        start_after: Option<&str>,
        cursor: Option<&str>,
        limit: u32,
    ) -> std::result::Result<(Vec<pigeon_buckets_export::Entry>, Option<String>), String> {
        let mut list = self
            .bucket(bucket)?
            .list()
            .prefix(prefix)
            .limit(limit.clamp(1, 1000));
        match (cursor, start_after) {
            (Some(c), _) => list = list.cursor(c),
            (None, Some(a)) => list = list.start_after(a),
            (None, None) => {}
        }
        let page = list.execute().await.map_err(err)?;
        let objects = page
            .objects()
            .iter()
            .map(|o| pigeon_buckets_export::Entry {
                key: o.key(),
                size: o.size(),
                etag: Some(o.etag()),
            })
            .collect();
        Ok((objects, page.truncated().then(|| page.cursor()).flatten()))
    }

    async fn get(
        &self,
        bucket: &str,
        key: &str,
        etag: Option<&str>,
        range: Option<(u64, u64)>,
    ) -> std::result::Result<crate::export::ports::Got, String> {
        use crate::export::ports::Got;
        let mut get = self.bucket(bucket)?.get(key);
        if let Some(e) = etag {
            get = get.only_if(Conditional {
                etag_matches: Some(e.to_owned()),
                ..Default::default()
            });
        }
        if let Some((offset, length)) = range {
            get = get.range(Range::OffsetWithLength { offset, length });
        }
        let Some(o) = get.execute().await.map_err(err)? else {
            return Ok(Got::Gone);
        };
        let size = o.size();
        match o.body() {
            // The precondition failed: another object is at the key.
            None => Ok(Got::Changed { size }),
            Some(b) => Ok(Got::Bytes(b.bytes().await.map_err(err)?)),
        }
    }
}

/// The destination's key a bucket export writes with: the Worker secrets the
/// `buckets.export` selection names (`key_id`, `secret`), and what is not set, named.
fn export_keys(env: &Env, s: &Served) -> (Option<pigeon_buckets::Keys>, String) {
    let names = match pigeon_runtime_transport::exports::export_secrets(&s.space.record) {
        Ok(names) => names,
        Err(e) => return (None, e),
    };
    let (mut key_id, mut secret_key, mut missing) = (None, None, Vec::new());
    for (option, name) in names {
        let value = secret(env, &name);
        if value.is_none() {
            missing.push(format!("${{{name}}}"));
        }
        match option {
            "key_id" => key_id = value,
            _ => secret_key = value,
        }
    }
    let keys = key_id
        .zip(secret_key)
        .map(|(access_key_id, secret_access_key)| pigeon_buckets::Keys {
            access_key_id,
            secret_access_key,
        });
    (keys, missing.join(", "))
}

/// What the exporter works with in one of the space's `Importer` objects, owned.
struct ExportParts {
    space: Rc<Served>,
    state: R2,
    keys: Option<pigeon_buckets::Keys>,
    missing: String,
    buckets: ExportBuckets,
    objects: ImporterObjects,
}

impl Importer {
    /// The space, its state bucket, the destination's key and the bound buckets; none for a
    /// space that selects no `buckets.export`.
    fn export_parts(&self) -> Option<ExportParts> {
        let s = space(&self.env)?;
        s.space.record.selection(pigeon_buckets_export::NAME)?;
        let state = match state_store(&self.env, &s) {
            Ok(st) => st,
            Err(e) => {
                worker::console_log!("exporter: the state bucket: {e}");
                return None;
            }
        };
        let (keys, missing) = export_keys(&self.env, &s);
        let buckets = ExportBuckets::of(&self.env, &s);
        let objects = ImporterObjects {
            env: self.env.clone(),
            space: s.id().to_owned(),
        };
        Some(ExportParts {
            space: s,
            state,
            keys,
            missing,
            buckets,
            objects,
        })
    }

    /// Steps the space's exports (`crate::export::host`) for one slice: when they should be
    /// stepped next. None for a shard's object, a space that selects no `buckets.export`, or
    /// nothing under way.
    async fn exports(&self) -> Option<i64> {
        if crate::import::ports::Db::is_shard_object(&self.db()).unwrap_or(false) {
            return None;
        }
        let p = self.export_parts()?;
        let x = crate::export::host::Exporter::new(
            &p.space.space.record,
            &p.space.space.settings,
            &p.state,
            &ExportWeb,
            &p.buckets,
            &WorkerClock,
            p.keys.clone(),
            p.missing.clone(),
        )
        .with_objects(&p.objects);
        let (said, next) = x.alarm().await;
        for line in said {
            worker::console_log!("exporter: {line}");
        }
        next
    }

    /// The space's object's watch on the runs taken apart (0.21.7, its `/export` order): how
    /// many it looked at.
    async fn export_watch(&self) -> usize {
        if crate::import::ports::Db::is_shard_object(&self.db()).unwrap_or(false) {
            return 0;
        }
        let Some(p) = self.export_parts() else {
            return 0;
        };
        let x = crate::export::host::Exporter::new(
            &p.space.space.record,
            &p.space.space.settings,
            &p.state,
            &ExportWeb,
            &p.buckets,
            &WorkerClock,
            p.keys.clone(),
            p.missing.clone(),
        )
        .with_objects(&p.objects);
        let said = x.watch().await;
        for line in &said {
            worker::console_log!("exporter: {line}");
        }
        said.len()
    }

    /// A machine's object's alarm (0.21.7): each machine it was ordered to step, for one
    /// slice of its own, the B2 token held in this object's memory for the slice. When it
    /// should be stepped next; a machine that ended, or whose run did, is not stepped again
    /// until ordered again.
    async fn export_shards(&self, rows: &[ExportShardRow]) -> Option<i64> {
        let live: Vec<&ExportShardRow> = rows.iter().filter(|r| r.ended == 0).collect();
        if live.is_empty() {
            return None;
        }
        let Some(p) = self.export_parts() else {
            worker::console_log!("exporter: the space selects no buckets.export here");
            return Some(now_ms() + 60_000);
        };
        let mut next: Option<i64> = None;
        for r in live {
            let x = crate::export::host::Exporter::new(
                &p.space.space.record,
                &p.space.space.settings,
                &p.state,
                &ExportWeb,
                &p.buckets,
                &WorkerClock,
                p.keys.clone(),
                p.missing.clone(),
            )
            .with_objects(&p.objects);
            let (line, at) = x.shard(&r.parent, &r.machine).await;
            worker::console_log!("exporter: {line}");
            match at {
                Some(at) => next = Some(next.map_or(at, |n| n.min(at))),
                None => {
                    if let Err(e) = self.db().export_shard_ended(&r.machine) {
                        worker::console_log!("exporter {}: {e}", r.machine);
                    }
                }
            }
        }
        next
    }
}

/// The sooner of two wakes.
fn soonest_of(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, y) => x.or(y),
    }
}

// Dehydrates (`crate::dehydrate`, 0.21.12): stepped by the space's `Importer` object and each
// machine by one of its own, as the exports are.

#[derive(serde::Deserialize)]
struct ShaRow {
    sha256: String,
}

#[derive(serde::Deserialize)]
struct DehydrateSighting {
    sha256: String,
    account: String,
    bucket: String,
    key: String,
    size: i64,
}

/// A record of a lighter copy, as the index names it.
#[derive(serde::Deserialize)]
struct MadeRow {
    source_sha256: String,
    recipe: String,
    version: u32,
}

#[derive(serde::Deserialize)]
struct JsonRow {
    sha256: String,
    text: String,
}

impl SqlDb {
    fn marks(n: usize) -> String {
        vec!["?"; n].join(", ")
    }
}

#[derive(serde::Deserialize)]
struct SourceRow {
    sha256: String,
    size: i64,
    mimes: Option<String>,
}

impl crate::transcode::index::RenditionsDb for SqlDb {
    fn rendition_tables(&self) -> std::result::Result<(), String> {
        for sql in [
            "CREATE TABLE IF NOT EXISTS renditions (id TEXT PRIMARY KEY, \
             source_sha256 TEXT NOT NULL, source_size INTEGER NOT NULL, recipe TEXT NOT NULL, \
             version INTEGER NOT NULL, output_sha256 TEXT, output_size INTEGER) WITHOUT ROWID",
            "CREATE INDEX IF NOT EXISTS renditions_source ON renditions (source_sha256)",
            "CREATE INDEX IF NOT EXISTS renditions_output ON renditions (output_sha256)",
            // The dehydrate's too: whichever asks first makes it.
            "CREATE INDEX IF NOT EXISTS sightings_sha256 ON sightings (sha256)",
        ] {
            self.0.exec(sql, None).map_err(sql_err)?;
        }
        Ok(())
    }

    fn sources(
        &self,
        after: &str,
        limit: u32,
    ) -> std::result::Result<Vec<crate::transcode::index::Grouped>, String> {
        let rows: Vec<SourceRow> = self
            .0
            .exec(
                "SELECT sha256, MAX(size) AS size, group_concat(DISTINCT mime) AS mimes \
                 FROM sightings WHERE sha256 > ? GROUP BY sha256 ORDER BY sha256 LIMIT ?",
                vec![after.into(), i64::from(limit).into()],
            )
            .and_then(|c| c.to_array())
            .map_err(sql_err)?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let size = u64::try_from(r.size).unwrap_or(0);
                (r.sha256, size, r.mimes.unwrap_or_default())
            })
            .collect())
    }

    fn put_rendition(&self, r: &pigeon_content_renditions::Row) -> std::result::Result<(), String> {
        let whole = |n: u64| worker::SqlStorageValue::from(i64::try_from(n).unwrap_or(i64::MAX));
        let null = worker::SqlStorageValue::Null;
        self.0
            .exec(
                "INSERT INTO renditions (id, source_sha256, source_size, recipe, version, \
                 output_sha256, output_size) VALUES (?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT (id) DO NOTHING",
                vec![
                    r.id.as_str().into(),
                    r.source_sha256.as_str().into(),
                    whole(r.source_size),
                    r.recipe.as_str().into(),
                    i64::from(r.version).into(),
                    r.output_sha256.as_deref().map_or(null.clone(), Into::into),
                    r.output_size.map_or(null, whole),
                ],
            )
            .map(drop)
            .map_err(sql_err)
    }
}

impl crate::dehydrate::index::DehydrateDb for SqlDb {
    fn dehydrate_tables(&self) -> std::result::Result<(), String> {
        for sql in [
            "CREATE TABLE IF NOT EXISTS dehydrate_marks (sha256 TEXT PRIMARY KEY, \
             mark TEXT NOT NULL, at_ms INTEGER NOT NULL) WITHOUT ROWID",
            "CREATE TABLE IF NOT EXISTS dehydrate_tombstones (sha256 TEXT NOT NULL, \
             approval TEXT NOT NULL, tombstone TEXT NOT NULL, PRIMARY KEY (sha256, approval)) \
             WITHOUT ROWID",
            "CREATE INDEX IF NOT EXISTS sightings_sha256 ON sightings (sha256)",
        ] {
            self.0.exec(sql, None).map_err(sql_err)?;
        }
        Ok(())
    }

    fn blob_shas(
        &self,
        from: &str,
        after: Option<&str>,
        below: Option<&str>,
        limit: u32,
        only: Option<&[String]>,
    ) -> std::result::Result<Vec<String>, String> {
        let mut sql = String::from("SELECT DISTINCT sha256 FROM sightings WHERE sha256 >= ?");
        let mut args: Vec<worker::SqlStorageValue> = vec![from.into()];
        if let Some(a) = after {
            sql.push_str(" AND sha256 > ?");
            args.push(a.into());
        }
        if let Some(b) = below {
            sql.push_str(" AND sha256 < ?");
            args.push(b.into());
        }
        if let Some(o) = only {
            if o.is_empty() {
                return Ok(Vec::new());
            }
            sql.push_str(&format!(" AND sha256 IN ({})", Self::marks(o.len())));
            args.extend(o.iter().map(|s| s.as_str().into()));
        }
        sql.push_str(" ORDER BY sha256 LIMIT ?");
        args.push(i64::from(limit).into());
        let rows: Vec<ShaRow> = self
            .0
            .exec(&sql, args)
            .and_then(|c| c.to_array())
            .map_err(sql_err)?;
        Ok(rows.into_iter().map(|r| r.sha256).collect())
    }

    fn sightings_of(
        &self,
        shas: &[String],
    ) -> std::result::Result<Vec<crate::dehydrate::index::Row>, String> {
        let mut out = Vec::new();
        for batch in shas.chunks(crate::import::LOOKUP_BATCH) {
            let rows: Vec<DehydrateSighting> = self
                .0
                .exec(
                    &format!(
                        "SELECT sha256, account, bucket, key, size FROM sightings \
                         WHERE sha256 IN ({})",
                        Self::marks(batch.len())
                    ),
                    batch
                        .iter()
                        .map(|s| worker::SqlStorageValue::from(s.as_str()))
                        .collect::<Vec<_>>(),
                )
                .and_then(|c| c.to_array())
                .map_err(sql_err)?;
            out.extend(rows.into_iter().map(|r| crate::dehydrate::index::Row {
                sha256: r.sha256,
                account: r.account,
                bucket: r.bucket,
                key: r.key,
                size: u64::try_from(r.size).unwrap_or(0),
            }));
        }
        Ok(out)
    }

    fn marks_of(&self, shas: &[String]) -> std::result::Result<Vec<(String, String)>, String> {
        self.json_of("SELECT sha256, mark AS text FROM dehydrate_marks", shas)
    }

    fn tombstones_of(&self, shas: &[String]) -> std::result::Result<Vec<(String, String)>, String> {
        self.json_of(
            "SELECT sha256, tombstone AS text FROM dehydrate_tombstones",
            shas,
        )
    }

    fn renditions_of(
        &self,
        shas: &[String],
    ) -> std::result::Result<Vec<(String, String, u32)>, String> {
        crate::transcode::index::RenditionsDb::rendition_tables(self)?;
        let mut out = Vec::new();
        for batch in shas.chunks(crate::import::LOOKUP_BATCH) {
            let rows: Vec<MadeRow> = self
                .0
                .exec(
                    &format!(
                        "SELECT source_sha256, recipe, version FROM renditions \
                         WHERE output_sha256 IS NOT NULL AND source_sha256 IN ({}) \
                         ORDER BY source_sha256, recipe, version DESC",
                        Self::marks(batch.len())
                    ),
                    batch
                        .iter()
                        .map(|s| worker::SqlStorageValue::from(s.as_str()))
                        .collect::<Vec<_>>(),
                )
                .and_then(|c| c.to_array())
                .map_err(sql_err)?;
            out.extend(
                rows.into_iter()
                    .map(|r| (r.source_sha256, r.recipe, r.version)),
            );
        }
        Ok(out)
    }

    fn put_mark(&self, sha256: &str, mark: &str, at_ms: i64) -> std::result::Result<(), String> {
        self.0
            .exec(
                "INSERT INTO dehydrate_marks (sha256, mark, at_ms) VALUES (?, ?, ?) \
                 ON CONFLICT (sha256) DO UPDATE SET mark = excluded.mark, at_ms = excluded.at_ms",
                vec![sha256.into(), mark.into(), at_ms.into()],
            )
            .map_err(sql_err)?;
        Ok(())
    }

    fn put_tombstone(
        &self,
        sha256: &str,
        approval: &str,
        tombstone: &str,
    ) -> std::result::Result<(), String> {
        self.0
            .exec(
                "INSERT INTO dehydrate_tombstones (sha256, approval, tombstone) VALUES (?, ?, ?) \
                 ON CONFLICT (sha256, approval) DO UPDATE SET tombstone = excluded.tombstone",
                vec![sha256.into(), approval.into(), tombstone.into()],
            )
            .map_err(sql_err)?;
        Ok(())
    }
}

impl SqlDb {
    fn json_of(
        &self,
        select: &str,
        shas: &[String],
    ) -> std::result::Result<Vec<(String, String)>, String> {
        let mut out = Vec::new();
        for batch in shas.chunks(crate::import::LOOKUP_BATCH) {
            let rows: Vec<JsonRow> = self
                .0
                .exec(
                    &format!("{select} WHERE sha256 IN ({})", Self::marks(batch.len())),
                    batch
                        .iter()
                        .map(|s| worker::SqlStorageValue::from(s.as_str()))
                        .collect::<Vec<_>>(),
                )
                .and_then(|c| c.to_array())
                .map_err(sql_err)?;
            out.extend(rows.into_iter().map(|r| (r.sha256, r.text)));
        }
        Ok(out)
    }
}

impl crate::dehydrate::ports::Objects for ImporterObjects {
    async fn shard(
        &self,
        machine: &str,
        parent: &str,
        now: bool,
    ) -> std::result::Result<String, String> {
        let body = serde_json::json!({ "run": machine, "parent": parent, "now": now }).to_string();
        let name = crate::dehydrate::shard_object(&self.space, machine);
        let mut resp = self.ask(&name, "/dehydrate-shard", body).await?;
        resp.text().await.map_err(err)
    }

    async fn space(&self) -> std::result::Result<String, String> {
        let body = serde_json::json!({ "run": "" }).to_string();
        let mut resp = self.ask(&self.space, "/dehydrate", body).await?;
        resp.text().await.map_err(err)
    }
}

/// The space's index asked of the space's object, from a machine's object.
struct SpaceIndex<'a>(&'a ImporterObjects);

impl crate::dehydrate::ports::Index for SpaceIndex<'_> {
    async fn ask(
        &self,
        body: &serde_json::Value,
    ) -> std::result::Result<serde_json::Value, String> {
        let mut resp = self
            .0
            .ask(&self.0.space, "/dehydrate-index", body.to_string())
            .await?;
        resp.json().await.map_err(err)
    }
}

/// What the dehydrator works with in one of the space's `Importer` objects, owned.
struct DehydrateParts {
    space: Rc<Served>,
    state: R2,
    content: R2,
    mail: R2,
    secrets: std::collections::BTreeMap<String, String>,
    objects: ImporterObjects,
}

impl Importer {
    /// The space, its state, content and mail, and the secrets its keys rows name; none for a
    /// space that selects no `buckets.dehydrate`.
    fn dehydrate_parts(&self) -> Option<DehydrateParts> {
        let s = space(&self.env)?;
        s.space.record.selection(pigeon_buckets_dehydrate::NAME)?;
        let made = || -> std::result::Result<DehydrateParts, String> {
            let state = state_store(&self.env, &s).map_err(err)?;
            let role = s
                .space
                .settings
                .content_role()
                .ok_or("the settings bind no content bucket")?;
            let content = R2::new(self.env.bucket(role.binding()).map_err(err)?, "");
            let (mail, prefix) = mail_binding(&self.env, &s).map_err(err)?;
            let mut secrets = std::collections::BTreeMap::new();
            for (_, _, name) in pigeon_runtime_transport::dehydrates::secret_names(&s.space.record)?
            {
                if let Some(v) = secret(&self.env, &name) {
                    secrets.insert(name, v);
                }
            }
            Ok(DehydrateParts {
                space: s.clone(),
                state,
                content,
                mail: R2::new(mail, prefix),
                secrets,
                objects: ImporterObjects {
                    env: self.env.clone(),
                    space: s.id().to_owned(),
                },
            })
        };
        match made() {
            Ok(p) => Some(p),
            Err(e) => {
                worker::console_log!("dehydrator: {e}");
                None
            }
        }
    }

    /// Steps the space's dehydrates for one slice: when they should be stepped next.
    async fn dehydrates(&self) -> Option<i64> {
        let db = self.db();
        if crate::import::ports::Db::is_shard_object(&db).unwrap_or(false) {
            return None;
        }
        let p = self.dehydrate_parts()?;
        let index = crate::dehydrate::ports::Local(&db);
        let x = crate::dehydrate::host::Dehydrator::new(
            &p.space.space.record,
            &p.space.space.settings,
            &p.state,
            &p.content,
            &p.mail,
            &ExportWeb,
            &WorkerClock,
            &index,
            &p.secrets,
        )
        .with_objects(&p.objects);
        let (said, next) = x.alarm().await;
        for line in said {
            worker::console_log!("dehydrator: {line}");
        }
        next
    }

    /// The space's object's watch on the runs taken apart (its `/dehydrate` order).
    async fn dehydrate_watch(&self) -> usize {
        let db = self.db();
        if crate::import::ports::Db::is_shard_object(&db).unwrap_or(false) {
            return 0;
        }
        let Some(p) = self.dehydrate_parts() else {
            return 0;
        };
        let index = crate::dehydrate::ports::Local(&db);
        let x = crate::dehydrate::host::Dehydrator::new(
            &p.space.space.record,
            &p.space.space.settings,
            &p.state,
            &p.content,
            &p.mail,
            &ExportWeb,
            &WorkerClock,
            &index,
            &p.secrets,
        )
        .with_objects(&p.objects);
        let said = x.watch().await;
        for line in &said {
            worker::console_log!("dehydrator: {line}");
        }
        said.len()
    }

    /// A machine's object's alarm: each machine it was ordered to step, for one slice.
    async fn dehydrate_shards(&self, rows: &[ExportShardRow]) -> Option<i64> {
        let live: Vec<&ExportShardRow> = rows.iter().filter(|r| r.ended == 0).collect();
        if live.is_empty() {
            return None;
        }
        let Some(p) = self.dehydrate_parts() else {
            worker::console_log!("dehydrator: the space selects no buckets.dehydrate here");
            return Some(now_ms() + 60_000);
        };
        let index = SpaceIndex(&p.objects);
        let mut next: Option<i64> = None;
        for r in live {
            let x = crate::dehydrate::host::Dehydrator::new(
                &p.space.space.record,
                &p.space.space.settings,
                &p.state,
                &p.content,
                &p.mail,
                &ExportWeb,
                &WorkerClock,
                &index,
                &p.secrets,
            )
            .with_objects(&p.objects);
            let (line, at) = x.shard(&r.parent, &r.machine).await;
            worker::console_log!("dehydrator: {line}");
            match at {
                Some(at) => next = soonest_of(next, Some(at)),
                None => {
                    if let Err(e) = self.db().dehydrate_shard_ended(&r.machine) {
                        worker::console_log!("dehydrator {}: {e}", r.machine);
                    }
                }
            }
        }
        next
    }
}
