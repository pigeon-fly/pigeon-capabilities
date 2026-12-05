//! The Worker's events, bound to workers-rs: `fetch`, `email` and `scheduled`, for a lender
//! or a borrower as the space's settings say.
//!
//! Bindings (the upload's metadata): `SITE` (the site bucket), `MAIL` (the mail bucket),
//! `PIGEON_SPACE` (the record and settings) and `FORWARD_TO` (plain text; unset, mail is
//! stored, not forwarded). Secrets, kept by every upload: a lender's `LEND_KEY` (signs what it
//! forwards to a lent name); a borrower's `ENROL` (the enrolment code's hash) and `MINT_KEY`
//! (the executor's parent key, put there by the owner alone).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use futures_util::StreamExt;
use pigeon_cloud_cloudflare as cf;
use pigeon_content::Head;
use pigeon_email_receive::Context as MailContext;
use pigeon_kit::Env as KitEnv;
use pigeon_spaces_names::lend::{self as names, Answer, Leases, Lender, Signed};
use pigeon_web_routes::gate::{self as routes_gate, Page};
use worker::{
    ByteStream, Conditional, Context, Env, Fetch, ForwardableEmailMessage, Headers, HttpMetadata,
    Method, Object, Range, Request, RequestInit, RequestRedirect, Response, Result, UploadedPart,
    event,
};

use crate::console::{self, Console, Reply, Req};
use crate::gate::{Passkeys, Verdict};
use crate::lend::{self, Verified};
use crate::mail::{self, Arrived, Done, Incoming, SHA256_META};
use crate::serve::{self, Decision};
use crate::space::{Served, served};
use crate::store::{Got, Listed, Store};

/// The binding the space is read from.
const SPACE: &str = pigeon_cloud_cloudflare::machine::run::SPACE_BINDING;
/// The binding the forward destination is read from.
const FORWARD_TO: &str = pigeon_cloud_cloudflare::machine::run::FORWARD_TO;

fn now_ms() -> i64 {
    worker::Date::now().as_millis() as i64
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
fn space(env: &Env) -> Option<Rc<Served>> {
    match served(var(env, SPACE), var(env, FORWARD_TO)) {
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

/// A fixed answer with exactly its headers (a gate answer's own content policy among them;
/// nothing of the site's is added).
fn page(p: &Page, head: bool) -> Result<Response> {
    let h = Headers::new();
    for (k, v) in &p.headers {
        h.set(k, v)?;
    }
    let r = if head {
        Response::empty()?
    } else {
        Response::ok(p.body.clone())?
    };
    Ok(r.with_status(p.status).with_headers(h))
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

fn object_headers(s: &Served, obj: &Object, key: &str) -> Result<Headers> {
    let h = Headers::new();
    let meta = obj.http_metadata();
    h.set(
        "content-type",
        meta.content_type
            .as_deref()
            .unwrap_or_else(|| serve::content_type(key)),
    )?;
    if s.borrower() {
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

/// The object at `key` as a response, honouring `If-None-Match`; none when it is missing.
async fn object(
    s: &Served,
    req: &Request,
    env: &Env,
    key: &str,
    status: u16,
) -> Result<Option<Response>> {
    let bucket = env.bucket("SITE")?;
    let etag = req.headers().get("if-none-match")?;
    let mut get = bucket.get(key);
    if let (Some(tag), 200) = (&etag, status) {
        get = get.only_if(Conditional {
            etag_does_not_match: Some(tag.trim_matches('"').to_owned()),
            ..Default::default()
        });
    }
    let Some(obj) = get.execute().await? else {
        return Ok(None);
    };
    let headers = object_headers(s, &obj, key)?;
    let head = req.method() == Method::Head;
    match obj.body() {
        // An object without a body answered a condition: not modified.
        None => Ok(Some(
            Response::empty()?.with_status(304).with_headers(headers),
        )),
        Some(_) if head => Ok(Some(
            Response::empty()?.with_status(status).with_headers(headers),
        )),
        Some(body) => Ok(Some(
            Response::from_body(body.response_body()?)?
                .with_status(status)
                .with_headers(headers),
        )),
    }
}

/// The 404: a lent name's fixed one, or a lender's with the site's 404 page when `with_page`.
async fn not_found(s: &Served, req: &Request, env: &Env, with_page: bool) -> Result<Response> {
    if with_page && let Some(r) = object(s, req, env, serve::NOT_FOUND_PAGE, 404).await? {
        return Ok(r);
    }
    if s.borrower() {
        return page(&serve::not_found(), false);
    }
    let h = Headers::new();
    h.set("content-type", "text/plain; charset=utf-8")?;
    h.set("cache-control", "no-store")?;
    security(&h, s)?;
    Ok(Response::ok("Not found")?.with_status(404).with_headers(h))
}

/// What the site answers for a decision about it.
async fn site(s: &Served, req: &Request, env: &Env, d: Decision) -> Result<Response> {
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
        Decision::Version => Response::from_json(&serde_json::json!({
            "space": s.id(),
            "routes": s.routes_digest,
            "worker": env!("CARGO_PKG_VERSION"),
        })),
        Decision::NotFound { page } => not_found(s, req, env, page).await,
        Decision::Object { key, index } => {
            if let Some(r) = object(s, req, env, &key, 200).await? {
                return Ok(r);
            }
            if let Some(dir) = index
                && env.bucket("SITE")?.head(&dir.key).await?.is_some()
            {
                return redirect(s, &dir.location, 301, "public, max-age=3600");
            }
            not_found(s, req, env, true).await
        }
        // The gate's decisions are a borrower's, answered before the site.
        Decision::Gate
        | Decision::Challenge
        | Decision::Verify
        | Decision::EnrolOptions
        | Decision::Enrol
        | Decision::Mail => {
            let method = req.method().to_string();
            let path = req.path();
            page(&routes_gate::page_for(&method, &path), method == "HEAD")
        }
    }
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    let Some(s) = space(&env) else {
        return plain(404, "Not found");
    };
    if s.borrower() {
        borrower(req, &env, &s).await
    } else {
        lender(req, &env, &s).await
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
async fn leases(env: &Env) -> Rc<Leases> {
    let now = now_ms();
    let cached = LEASES.with(|c| c.borrow().clone());
    if let Some((at, l)) = &cached
        && now - at < LEASES_TTL_MS
    {
        return l.clone();
    }
    let read = async {
        let Some(obj) = env.bucket("SITE")?.get(names::LEASES_KEY).execute().await? else {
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

fn lend_key(env: &Env) -> Option<Lender> {
    env.secret(names::SECRET)
        .ok()
        .and_then(|s| Lender::from_secret(&s.to_string()))
}

async fn lender(req: Request, env: &Env, s: &Served) -> Result<Response> {
    let url = req.url()?;
    let host = url.host_str().unwrap_or_default().to_owned();
    let path = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    };
    if serve::lent(&s.routes, &host) {
        return lent(req, env, &host, &path).await;
    }
    let method = req.method().to_string();
    let d = serve::decide(&s.routes, s.primary(), &method, &host, &path);
    site(s, &req, env, d).await
}

/// A lent name, or one never given: the lease table answers.
async fn lent(mut req: Request, env: &Env, host: &str, path: &str) -> Result<Response> {
    let table = leases(env).await;
    let cookie = req.headers().get("cookie")?.unwrap_or_default();
    let authorization = req.headers().get("authorization")?.unwrap_or_default();
    let method = req.method();
    let now = now_ms();
    let p = match names::answer_for(
        &table,
        host,
        method.as_ref(),
        path,
        &cookie,
        &authorization,
        now,
    ) {
        Answer::Gate => return page(&routes_gate::page_for(method.as_ref(), path), false),
        Answer::Challenge => {
            let (options, _) = routes_gate::challenge(&kit_env()?, host);
            return page(&routes_gate::json_page(&options), false);
        }
        Answer::Refused => return page(&routes_gate::refused(), false),
        Answer::NotFound => return plain(404, "Not found"),
        Answer::Proxy(p) => p,
    };
    let Some(key) = lend_key(env) else {
        worker::console_log!("lent name: no LEND_KEY; answering the gate");
        return page(&routes_gate::page_for(method.as_ref(), path), false);
    };
    let body = match method {
        Method::Get | Method::Head => Vec::new(),
        _ => req.bytes().await?,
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
        Ok(r) => r,
        Err(e) => {
            worker::console_log!("lent name: the origin did not answer: {e}");
            return plain(502, "Bad gateway");
        }
    };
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
    Ok(resp.with_headers(h))
}

/// Mail for a name under the zone: handed over to its lease's origin, signed; a copy forwarded
/// when the lease names one. Any other address is refused as one never given; a handover that
/// fails throws, so Email Routing answers a temporary failure and the sender retries.
async fn lent_mail(message: ForwardableEmailMessage, env: &Env) -> Result<()> {
    let to = message.to();
    let from = message.from();
    let table = leases(env).await;
    let now = now_ms();
    let Some(h) = names::mail(&table, &to, now) else {
        message.set_reject("5.1.1 address not found");
        return Ok(());
    };
    let key =
        lend_key(env).ok_or_else(|| worker::Error::RustError("lent mail: no LEND_KEY".into()))?;
    let raw = message.raw_bytes().await?;
    let signed = Signed::mail(&h.host, now, &raw, &from, &to);
    let headers = Headers::new();
    headers.set("content-type", "message/rfc822")?;
    for (k, v) in key.headers(&signed) {
        headers.set(&k, &v)?;
    }
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_headers(headers)
        .with_redirect(RequestRedirect::Manual)
        .with_body(Some(
            worker::js_sys::Uint8Array::from(raw.as_slice()).into(),
        ));
    let status = Fetch::Request(Request::new_with_init(&h.url, &init)?)
        .send()
        .await
        .map(|r| r.status_code());
    match status {
        Ok(s) if (200..300).contains(&s) => {
            worker::console_log!("lent mail: handed over ({} bytes)", raw.len());
        }
        other => {
            let why = match other {
                Ok(s) => format!("HTTP {s}"),
                Err(e) => e.to_string(),
            };
            worker::console_log!("lent mail: handover failed ({why}); temporary failure");
            return Err(worker::Error::RustError(format!(
                "lent mail: handover failed ({why})"
            )));
        }
    }
    let v = |name: &str| var(env, name);
    if let Some(copy) = mail::copy_to(h.forward_to.as_deref(), &v)
        && let Err(e) = message.forward(&copy).await
    {
        worker::console_log!("lent mail: the copy was not forwarded: {e:?}");
    }
    Ok(())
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
    if s.borrower() {
        // A borrower's mail arrives only by the lender's handover.
        message.set_reject("5.1.1 address not found");
        return Ok(());
    }
    if mail::lent_recipient(&message.to(), s.primary()) {
        return lent_mail(message, &env).await;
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
    let bucket = MailBucket(env.bucket("MAIL")?);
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
            let mut refused = None;
            if let Some(f) = &forward {
                let h = Headers::new();
                h.set(&f.header.name, &f.header.value)?;
                if let Err(e) = message.forward_with_headers(&f.to, &h.0).await {
                    refused = Some(format!("{e:?}"));
                }
            }
            let to = forward.as_ref().map(|f| f.to.as_str());
            let outcome = match (&forward, &refused) {
                (Some(_), None) => "forwarded",
                (Some(_), Some(_)) => "forward_failed",
                (None, _) => "stored",
            };
            worker::console_log!(
                "{}",
                pigeon_email_receive::store::log_line(
                    &item_id,
                    record.size,
                    &record.mailbox,
                    outcome
                )
            );
            if let Err(e) = mail::delivered(&bucket, &record, to, looped, refused.as_deref()).await
            {
                worker::console_log!("email {item_id} delivery not recorded: {e}");
            }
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

/// A sign-in's or an enrolment's verdict: the session's cookie, or the one refusal.
fn verdict(v: Verdict) -> Result<Response> {
    match v {
        Verdict::Refused => page(&routes_gate::refused(), false),
        Verdict::SignedIn { set_cookie } => {
            gate_json(&serde_json::json!({"ok": true}), Some(&set_cookie))
        }
    }
}

fn console_of<'a>(
    cfg: &'a console::Config,
    env: &Env,
    site: &'a R2,
    mail: &'a R2,
) -> Console<'a, R2, FetchHttp> {
    Console {
        cfg,
        site,
        mail,
        http: &FetchHttp,
        mint_key: secret(env, crate::keys::MINT_SECRET),
        enrol: secret(env, crate::keys::ENROL_SECRET),
    }
}

async fn borrower(mut req: Request, env: &Env, s: &Served) -> Result<Response> {
    let (Some(pin), Some(cfg)) = (&s.pinned, &s.console) else {
        return page(&serve::not_found(), false);
    };
    if !pin.ready() {
        return page(&serve::not_found(), false);
    }
    let headers = req.headers().clone();
    let header = |name: &str| headers.get(name).ok().flatten();
    if !lend::has_headers(&header) {
        return page(&serve::not_found(), false);
    }
    let url = req.url()?;
    let path = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    };
    let method = req.method().to_string().to_ascii_uppercase();
    let body = req.bytes().await.unwrap_or_default();
    let Ok(signed) = lend::verify(pin, &method, &path, &body, &header, now_ms()) else {
        return page(&serve::not_found(), false);
    };

    let site_bucket = R2(env.bucket("SITE")?);
    let mail_bucket = R2(env.bucket("MAIL")?);
    let console = console_of(cfg, env, &site_bucket, &mail_bucket);
    let cookie = header("cookie");
    let authorization = header("authorization");
    let origin = header("origin");
    let kit = kit_env()?;
    let creq = Req {
        method: &method,
        path: &path,
        cookie: cookie.as_deref(),
        authorization: authorization.as_deref(),
        origin: origin.as_deref(),
        body: &body,
    };
    let host = signed.host.clone();
    match serve::decide_lent(&s.routes, &host, &method, &path, false) {
        Decision::Mail => return handover(env, s, &signed, body).await,
        Decision::Challenge => {
            let options = console.challenge(&kit, &host).await;
            return gate_json(&options, None);
        }
        Decision::Verify => return verdict(console.verify(&kit, &host, &body).await),
        Decision::EnrolOptions => {
            return match console.enrol_options(&kit, &body).await {
                Some(options) => gate_json(&options, None),
                None => page(&routes_gate::refused(), false),
            };
        }
        Decision::Enrol => return verdict(console.enrol(&kit, &body).await),
        _ => {}
    }
    let who = console.who(&creq, kit.now_ms).await;
    if let Some(r) = console.route(&who, &creq, &kit).await {
        return reply(&r, method == "HEAD");
    }
    let session = console::auth::is_owner(&who);
    match serve::decide_lent(&s.routes, &host, &method, &path, session) {
        Decision::Gate
        | Decision::Challenge
        | Decision::Verify
        | Decision::EnrolOptions
        | Decision::Enrol
        | Decision::Mail => page(&routes_gate::page_for(&method, &path), method == "HEAD"),
        d => site(s, &req, env, d).await,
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
    let bucket = MailBucket(env.bucket("MAIL")?);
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

/// Every ten minutes, for a space with a console: the sweep, approved proposals not yet run,
/// the snapshot, and clearing what expired.
#[event(scheduled)]
async fn scheduled(_event: worker::ScheduledEvent, env: Env, _ctx: worker::ScheduleContext) {
    let Some(s) = space(&env) else {
        return;
    };
    let Some(cfg) = &s.console else {
        return;
    };
    let (Ok(site), Ok(mail)) = (env.bucket("SITE"), env.bucket("MAIL")) else {
        return;
    };
    let (site, mail) = (R2(site), R2(mail));
    let console = console_of(cfg, &env, &site, &mail);
    let Ok(kit) = kit_env() else {
        return;
    };
    for line in console.scheduled(&kit).await {
        worker::console_log!("cron: {line}");
    }
}

// Bindings.

fn err(e: worker::Error) -> String {
    format!("r2: {e}")
}

/// A bucket through workers-rs, for the console: conditional writes on the etag.
struct R2(worker::Bucket);

impl Store for R2 {
    async fn get(&self, key: &str) -> std::result::Result<Option<Got>, String> {
        let Some(o) = self.0.get(key).execute().await.map_err(err)? else {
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
        Ok(self.0.head(key).await.map_err(err)?.is_some())
    }

    async fn put(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        cache_control: Option<&str>,
    ) -> std::result::Result<(), String> {
        self.0
            .put(key, bytes)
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
        let r = self
            .0
            .put(key, bytes)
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
        self.0.delete(key).await.map_err(err)
    }

    async fn list(&self, prefix: &str) -> std::result::Result<Vec<Listed>, String> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..10 {
            let mut l = self.0.list().prefix(prefix);
            if let Some(c) = &cursor {
                l = l.cursor(c.clone());
            }
            let page = l.execute().await.map_err(err)?;
            for o in page.objects() {
                out.push(Listed {
                    key: o.key(),
                    uploaded_ms: o.uploaded().as_millis() as i64,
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
}

/// The mail bucket through workers-rs.
struct MailBucket(worker::Bucket);

impl mail::Bucket for MailBucket {
    async fn head(&self, key: &str) -> std::result::Result<Option<Head>, String> {
        let Some(o) = self.0.head(key).await.map_err(err)? else {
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
            .put(key, bytes)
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
            .get(key)
            .range(Range::OffsetWithLength { offset, length })
            .execute()
            .await
            .map_err(err)?
            .ok_or("missing object")?;
        o.body().ok_or("no body")?.bytes().await.map_err(err)
    }

    async fn delete(&self, key: &str) -> std::result::Result<(), String> {
        self.0.delete(key).await.map_err(err)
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
            .create_multipart_upload(key)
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
}
