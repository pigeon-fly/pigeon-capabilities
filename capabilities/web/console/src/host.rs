//! The console a host serves on its own name, before the runtime's (plan.md, "H: hosts as
//! data"; moved from the hosts' own console at H1): its paths and content policy, where its
//! objects are kept, the records it keeps (sessions, passkeys, proposer keys), who a request is
//! from, its replies, and its one page, script and style sheet. Reading and writing its objects
//! is the host's until the machines (H2).
//!
//! Before sign-in nothing here answers: the gate does (`web.routes::gate`). The page has no
//! inline script or style ([`CSP`]), and every value on it is escaped ([`esc`]).

pub mod federation;

use pigeon_identity_passkeys::Credential;
use pigeon_web_routes::gate;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

/// The one person of a space whose console this is.
pub const OWNER: &str = "owner";
/// How long a session lasts.
pub const SESSION_TTL_MS: i64 = 12 * 60 * 60 * 1000;
/// How long a proposer key lives.
pub const PROPOSER_TTL_MS: i64 = 90 * 24 * 60 * 60 * 1000;
/// The largest artifact staged.
pub const STAGE_MAX: usize = 32 * 1024 * 1024;

/// The console's page.
pub const PAGE: &str = "/console/";
/// Its script and style: the only ones, served from here.
pub const JS: &str = "/_pigeon/console/console.js";
pub const CSS: &str = "/_pigeon/console/console.css";

/// The console's content policy: its own script and style, nothing inline.
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// The purpose of a sign-in's challenge.
pub const SIGN_IN: &str = "gate:sign-in";
/// The purpose of a new passkey's creation challenge.
pub const CREATE: &str = "console:passkey:create";

/// Every console object lives under this prefix of the site bucket: reserved by the route
/// table, never served, never part of a publish.
pub const PREFIX: &str = "_pigeon/console/";
/// The console's one state object (the enrolment codes used): made by the bootstrap, then only
/// replaced conditionally.
pub const STATE: &str = "_pigeon/console/state.json";
/// The executor's lock: made by the bootstrap, then only replaced conditionally.
pub const LOCK: &str = "_pigeon/console/lock.json";
/// The executor's last read of the account.
pub const SNAPSHOT: &str = "_pigeon/console/account.json";
/// Staged artifacts, by SHA-256.
pub const STAGE: &str = "_pigeon/stage/";
/// The state object as the bootstrap first writes it.
pub const STATE_EMPTY: &str = r#"{"enrol_used":[]}"#;

/// The Worker secret holding the enrolment code's hash and expiry, `<sha256 hex>:<ms>`
/// (`identity.passkeys::enrol`).
pub const ENROL_SECRET: &str = "ENROL";
/// The Worker secret holding the parent key, put there by the owner alone.
pub const MINT_SECRET: &str = "MINT_KEY";
/// The cron the executor's sweep runs on.
pub const CRON: &str = "*/10 * * * *";
/// The gate cookie's value the command line sends, so a lender forwards it (any value does);
/// it is never a session. The proposer key goes in `Authorization`.
pub const CLI_COOKIE: &str = "cli";

/// Where things are, under [`PREFIX`].
pub mod at {
    pub fn challenge(hash: &str) -> String {
        format!("_pigeon/console/challenges/{hash}.json")
    }
    pub const CHALLENGES: &str = "_pigeon/console/challenges/";
    pub fn session(hash: &str) -> String {
        format!("_pigeon/console/sessions/{hash}.json")
    }
    pub const SESSIONS: &str = "_pigeon/console/sessions/";
    pub fn passkey(hash: &str) -> String {
        format!("_pigeon/console/passkeys/{hash}.json")
    }
    pub const PASSKEYS: &str = "_pigeon/console/passkeys/";
    pub fn proposer(hash: &str) -> String {
        format!("_pigeon/console/proposers/{hash}.json")
    }
    pub const PROPOSERS: &str = "_pigeon/console/proposers/";
    pub fn proposal(id: &str) -> String {
        format!("_pigeon/console/proposals/{id}.json")
    }
    pub const PROPOSALS: &str = "_pigeon/console/proposals/";
    pub fn token(id: &str) -> String {
        format!("_pigeon/console/tokens/{id}.json")
    }
    pub const TOKENS: &str = "_pigeon/console/tokens/";
    pub fn stage(sha256: &str) -> String {
        format!("{}{sha256}", super::STAGE)
    }
}

/// Hex SHA-256 of a string: how secrets (session ids, proposer keys, codes) are kept.
pub fn hash(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

/// The bearer token of an `Authorization` header.
pub fn bearer(header: Option<&str>) -> Option<&str> {
    let h = header?.trim();
    let (scheme, v) = h.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then_some(v.trim())
        .filter(|v| !v.is_empty())
}

/// The proposer key of a request, for logs: never the key.
pub fn proposer_hint(authorization: Option<&str>) -> Option<String> {
    bearer(authorization).map(|k| hash(k)[..12].to_owned())
}

/// A session as kept, by the hash of its id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub person: String,
    pub credential: String,
    pub created_ms: i64,
    pub expires_ms: i64,
    /// The hash of its id (the key it is kept under).
    #[serde(default)]
    pub id_hash: String,
}

/// The `Set-Cookie` of a session: [`gate::session_cookie`] for [`SESSION_TTL_MS`].
pub fn session_cookie(id: &str) -> String {
    gate::session_cookie(id, SESSION_TTL_MS / 1000)
}

/// A passkey as kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    pub credential: Credential,
    pub added_ms: i64,
    /// How it was added: `enrolment` or `approved by <credential>`.
    pub how: String,
}

/// A proposer key as kept, by the hash of the key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposer {
    pub label: String,
    pub created_ms: i64,
    pub expires_ms: i64,
    #[serde(default)]
    pub revoked: bool,
}

/// The console's state object ([`STATE`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// Hashes of enrolment codes already used.
    #[serde(default)]
    pub enrol_used: Vec<String>,
}

/// Who a request comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Who {
    /// Nobody: the gate.
    Nobody,
    /// The owner, signed in with a passkey.
    Owner(SessionRecord),
    /// The command line, with a proposer key: it may stage, propose and read the snapshot.
    Proposer { id: String },
}

impl Who {
    /// Whether it is the owner.
    pub fn is_owner(&self) -> bool {
        matches!(self, Who::Owner(_))
    }
}

/// One request, as the console sees it.
#[derive(Clone, Copy, Debug)]
pub struct Req<'a> {
    pub method: &'a str,
    /// The path, with its `?query`.
    pub path: &'a str,
    pub cookie: Option<&'a str>,
    pub authorization: Option<&'a str>,
    /// The `Origin` header.
    pub origin: Option<&'a str>,
    pub body: &'a [u8],
}

impl Req<'_> {
    /// The path without its query.
    pub fn bare(&self) -> &str {
        self.path.split(['?', '#']).next().unwrap_or("/")
    }
}

/// What the console answers.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Json {
        status: u16,
        body: Value,
        set_cookie: Option<String>,
    },
    /// The console's page.
    Html {
        body: String,
        set_cookie: Option<String>,
    },
    Asset {
        content_type: &'static str,
        body: &'static str,
    },
    Redirect {
        location: String,
    },
}

impl Reply {
    pub fn json(status: u16, body: Value) -> Reply {
        Reply::Json {
            status,
            body,
            set_cookie: None,
        }
    }

    pub fn error(status: u16, why: impl Into<String>) -> Reply {
        Reply::json(status, json!({"ok": false, "error": why.into()}))
    }

    /// A body that does not read, as a reply.
    pub fn parse<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, Reply> {
        serde_json::from_slice(body)
            .map_err(|e| Reply::error(400, format!("the body does not read: {e}")))
    }

    /// One of the console's own errors.
    pub fn internal(e: impl std::fmt::Display) -> Reply {
        Reply::error(500, e.to_string())
    }

    pub fn status(&self) -> u16 {
        match self {
            Reply::Json { status, .. } => *status,
            Reply::Html { .. } | Reply::Asset { .. } => 200,
            Reply::Redirect { .. } => 303,
        }
    }

    pub fn set_cookie(&self) -> Option<&str> {
        match self {
            Reply::Json { set_cookie, .. } | Reply::Html { set_cookie, .. } => {
                set_cookie.as_deref()
            }
            _ => None,
        }
    }

    /// Its headers: never cached, never framed, the console's content policy.
    pub fn headers(&self) -> Vec<(String, String)> {
        let ct = match self {
            Reply::Json { .. } => "application/json",
            Reply::Html { .. } => "text/html; charset=utf-8",
            Reply::Asset { content_type, .. } => content_type,
            Reply::Redirect { .. } => "text/plain; charset=utf-8",
        };
        let mut h: Vec<(String, String)> = vec![
            ("content-type".into(), ct.into()),
            ("cache-control".into(), "no-store".into()),
            ("content-security-policy".into(), CSP.into()),
            ("x-content-type-options".into(), "nosniff".into()),
            ("referrer-policy".into(), "no-referrer".into()),
            ("x-frame-options".into(), "DENY".into()),
            (
                "strict-transport-security".into(),
                "max-age=31536000".into(),
            ),
        ];
        if let Reply::Redirect { location } = self {
            h.push(("location".into(), location.clone()));
        }
        if let Some(c) = self.set_cookie() {
            h.push(("set-cookie".into(), c.into()));
        }
        h
    }

    pub fn body(&self) -> String {
        match self {
            Reply::Json { body, .. } => body.to_string(),
            Reply::Html { body, .. } => body.clone(),
            Reply::Asset { body, .. } => (*body).to_owned(),
            Reply::Redirect { .. } => String::new(),
        }
    }
}

/// HTML-escapes `s`.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn time(ms: i64) -> String {
    pigeon_kit::env::format_time(ms)
}

fn head(title: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"robots\" content=\"noindex\">\n<title>{}</title>\n\
         <link rel=\"stylesheet\" href=\"{CSS}\">\n<script src=\"{JS}\" defer></script>\n</head>\n",
        esc(title)
    )
}

/// The console's script, as served at [`JS`].
pub fn js() -> Reply {
    Reply::Asset {
        content_type: "text/javascript; charset=utf-8",
        body: SCRIPT,
    }
}

/// The console's style sheet, as served at [`CSS`].
pub fn css() -> Reply {
    Reply::Asset {
        content_type: "text/css; charset=utf-8",
        body: STYLE,
    }
}

/// A proposal, as the page shows it.
#[derive(Clone, Debug)]
pub struct ProposalView<'a> {
    pub id: &'a str,
    /// Where it is, in words (`cloud.tokens::proposal::Proposal::word`).
    pub status: &'a str,
    pub created_ms: i64,
    pub by: &'a str,
    pub expires_ms: i64,
    pub digest: &'a str,
    pub lines: &'a [String],
    pub kinds: &'a [String],
    /// When it was approved, and with which passkey.
    pub approval: Option<(i64, &'a str)>,
    /// When it ran, how it ended (in words) and why.
    pub outcome: Option<(i64, String, Option<&'a str>)>,
    /// Whether it still waits: then it can be approved or rejected.
    pub open: bool,
}

/// A token the executor minted, as the page shows it.
#[derive(Clone, Debug)]
pub struct TokenView<'a> {
    pub id: &'a str,
    pub purpose: &'a str,
    pub proposal: Option<&'a str>,
    pub minted_ms: i64,
    pub expires_on: Option<&'a str>,
    pub revoked: bool,
}

/// What the page shows.
#[derive(Clone, Debug)]
pub struct View<'a> {
    /// Whether the parent key ([`MINT_SECRET`]) is set.
    pub mint_key: bool,
    /// When the executor last read the account.
    pub account_read_ms: Option<i64>,
    /// How many messages are stored.
    pub mail: usize,
    /// Newest first; the first 30 are shown.
    pub proposals: Vec<ProposalView<'a>>,
    pub passkeys: &'a [Stored],
    /// The first 50 are shown.
    pub tokens: Vec<TokenView<'a>>,
    /// By id.
    pub proposers: &'a [(String, Proposer)],
    /// The command a proposer key is for (`<host> propose`).
    pub propose_command: &'a str,
    /// What was read from the spaces of other platforms this one accepts (`[[accept]]`); none
    /// when the space does not federate.
    pub peers: &'a [federation::PeerRead],
}

/// The section for the trusted spaces' proposals: read only, approved over there.
fn peers_section(peers: &[federation::PeerRead]) -> String {
    let mut h = String::from("<section><h2>Trusted spaces</h2>");
    for p in peers {
        h.push_str(&format!(
            "<article class=\"peer\"><h3><code>{}</code> on {}</h3>",
            esc(&p.space),
            esc(&p.platform)
        ));
        if let Some(at) = p.account_read_ms() {
            h.push_str(&format!("<p>Its account read {}.</p>", esc(&time(at))));
        }
        for e in &p.errors {
            h.push_str(&format!("<p class=\"error\">{}</p>", esc(e)));
        }
        match &p.proposals {
            None => {}
            Some(ps) if ps.is_empty() => h.push_str("<p>No proposals.</p>"),
            Some(ps) => {
                for q in ps.iter().take(10) {
                    h.push_str(&format!(
                        "<div class=\"proposal {}\"><p>Proposal <code>{}</code> &middot; {} \
                         &middot; proposed {}, waits until {}</p><p>Plan digest <code>{}</code></p><ol>",
                        esc(q.status.split(',').next().unwrap_or("")),
                        esc(&q.id),
                        esc(&q.status),
                        esc(&time(q.created_ms)),
                        esc(&time(q.expires_ms)),
                        esc(&q.digest)
                    ));
                    for (line, kind) in q.lines.iter().zip(q.kinds.iter()) {
                        h.push_str(&format!(
                            "<li class=\"{0}\"><span class=\"kind\">{0}</span> {1}</li>",
                            esc(kind),
                            esc(line)
                        ));
                    }
                    h.push_str("</ol>");
                    if let Some(at) = q.approved_ms {
                        h.push_str(&format!("<p>Approved {}.</p>", esc(&time(at))));
                    }
                    if p.approver && q.status == "waiting" {
                        let data = format!(
                            "data-platform=\"{}\" data-space=\"{}\" data-id=\"{}\" data-digest=\"{}\"",
                            esc(&p.platform),
                            esc(&p.space),
                            esc(&q.id),
                            esc(&q.digest)
                        );
                        h.push_str(&format!(
                            "<p><button type=\"button\" data-remote-approve {data}>Approve with a passkey</button> \
                             <button type=\"button\" data-remote-reject {data}>Reject</button></p>"
                        ));
                    }
                    if let Some(o) = &q.outcome {
                        h.push_str(&format!(
                            "<p>Run {}: {}{}</p>",
                            esc(&time(o.at_ms)),
                            esc(&o.status),
                            o.reason
                                .as_deref()
                                .map(|r| format!(" &mdash; {}", esc(r)))
                                .unwrap_or_default()
                        ));
                    }
                    h.push_str("</div>");
                }
            }
        }
        h.push_str("</article>");
    }
    h.push_str("</section>\n");
    h
}

/// The console's page.
pub fn page(v: &View<'_>) -> Reply {
    let mut h = head("Console");
    h.push_str("<body>\n<header><h1>Console</h1>");
    h.push_str("<button id=\"signout\" type=\"button\">Sign out</button></header>\n<main>\n");

    h.push_str("<section><h2>State</h2><dl>");
    h.push_str(&format!(
        "<dt>Executor key</dt><dd>{}</dd>",
        if v.mint_key {
            "MINT_KEY is set"
        } else {
            "no MINT_KEY yet: add it to the Worker in the dashboard"
        }
    ));
    h.push_str(&format!(
        "<dt>Account read</dt><dd>{}</dd>",
        v.account_read_ms
            .map_or_else(|| "never".to_owned(), |t| esc(&time(t)))
    ));
    h.push_str(&format!(
        "<dt>Stored mail</dt><dd>{} message(s)</dd></dl></section>\n",
        v.mail
    ));

    h.push_str("<section><h2>Proposals</h2>");
    if v.proposals.is_empty() {
        h.push_str("<p>None.</p>");
    }
    for p in v.proposals.iter().take(30) {
        h.push_str(&format!(
            "<article class=\"proposal {}\"><h3>Proposal <code>{}</code> &middot; {}</h3>",
            esc(p.status.split(',').next().unwrap_or("")),
            esc(p.id),
            esc(p.status)
        ));
        h.push_str(&format!(
            "<p>Proposed {} by {}; waits until {}.</p><p>Plan digest <code>{}</code></p><ol>",
            esc(&time(p.created_ms)),
            esc(p.by),
            esc(&time(p.expires_ms)),
            esc(p.digest)
        ));
        for (line, kind) in p.lines.iter().zip(p.kinds.iter()) {
            h.push_str(&format!(
                "<li class=\"{}\"><span class=\"kind\">{}</span> {}</li>",
                esc(kind),
                esc(kind),
                esc(line)
            ));
        }
        h.push_str("</ol>");
        if let Some((at_ms, credential)) = p.approval {
            h.push_str(&format!(
                "<p>Approved {} with passkey <code>{}</code>.</p>",
                esc(&time(at_ms)),
                esc(credential)
            ));
        }
        if let Some((at_ms, status, reason)) = &p.outcome {
            h.push_str(&format!(
                "<p>Run {}: {}{}</p>",
                esc(&time(*at_ms)),
                status,
                reason
                    .map(|r| format!(" &mdash; {}", esc(r)))
                    .unwrap_or_default()
            ));
        }
        if p.open {
            h.push_str(&format!(
                "<p><button type=\"button\" data-approve=\"{0}\">Approve with a passkey</button> \
                 <button type=\"button\" data-reject=\"{0}\">Reject</button></p>",
                esc(p.id)
            ));
        }
        h.push_str("</article>");
    }
    h.push_str("</section>\n");

    if !v.peers.is_empty() {
        h.push_str(&peers_section(v.peers));
    }

    h.push_str("<section><h2>Passkeys</h2><ul>");
    for k in v.passkeys {
        h.push_str(&format!(
            "<li><code>{}</code> &middot; added {} ({})</li>",
            esc(&k.credential.id),
            esc(&time(k.added_ms)),
            esc(&k.how)
        ));
    }
    h.push_str(
        "</ul><button id=\"add-passkey\" type=\"button\">Add a passkey</button></section>\n",
    );

    h.push_str(
        "<section><h2>Minted tokens</h2><table><thead><tr><th>Id</th><th>For</th>\
         <th>Proposal</th><th>Minted</th><th>Expires</th><th>Revoked</th></tr></thead><tbody>",
    );
    for t in v.tokens.iter().take(50) {
        h.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(t.id),
            esc(t.purpose),
            esc(t.proposal.unwrap_or("snapshot")),
            esc(&time(t.minted_ms)),
            esc(t.expires_on.unwrap_or("")),
            if t.revoked { "yes" } else { "not yet" }
        ));
    }
    h.push_str("</tbody></table></section>\n");

    h.push_str(&format!(
        "<section><h2>Proposer keys</h2><p>For <code>{}</code>: it can \
         stage and propose, never approve.</p><ul>",
        esc(v.propose_command)
    ));
    for (id, p) in v.proposers {
        h.push_str(&format!(
            "<li><code>{}</code> {} &middot; until {}{}</li>",
            esc(id),
            esc(&p.label),
            esc(&time(p.expires_ms)),
            if p.revoked {
                " &middot; revoked".to_owned()
            } else {
                format!(
                    " <button type=\"button\" data-revoke-proposer=\"{}\">Revoke</button>",
                    esc(id)
                )
            }
        ));
    }
    h.push_str(
        "</ul><p><input id=\"proposer-label\" maxlength=\"60\" placeholder=\"label\"> \
         <button id=\"new-proposer\" type=\"button\">New proposer key</button></p>\
         <p><output id=\"proposer-key\"></output></p></section>\n",
    );
    h.push_str("<p id=\"msg\" role=\"status\"></p>\n</main>\n</body>\n</html>\n");
    Reply::Html {
        body: h,
        set_cookie: None,
    }
}

/// The console's one script.
pub const SCRIPT: &str = r##""use strict";
const b64 = s => Uint8Array.from(atob(s.replace(/-/g, "+").replace(/_/g, "/")), c => c.charCodeAt(0));
const enc = a => btoa(String.fromCharCode(...new Uint8Array(a))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const say = t => { const m = document.getElementById("msg"); if (m) { m.textContent = t; } };
async function post(path, body) {
  const r = await fetch(path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body || {}) });
  const j = await r.json().catch(() => ({}));
  if (!r.ok) { throw new Error(j.error || ("HTTP " + r.status)); }
  return j;
}
function getOptions(o) {
  o.challenge = b64(o.challenge);
  (o.allowCredentials || []).forEach(c => { c.id = b64(c.id); });
  return { publicKey: o };
}
function createOptions(o) {
  o.challenge = b64(o.challenge);
  o.user.id = b64(o.user.id);
  (o.excludeCredentials || []).forEach(c => { c.id = b64(c.id); });
  return { publicKey: o };
}
function assertion(c) {
  const r = c.response;
  return { id: c.id, clientDataJSON: enc(r.clientDataJSON), authenticatorData: enc(r.authenticatorData), signature: enc(r.signature) };
}
function registration(c) {
  const r = c.response;
  return { id: c.id, clientDataJSON: enc(r.clientDataJSON), authenticatorData: enc(r.getAuthenticatorData()),
    publicKey: enc(r.getPublicKey()), publicKeyAlgorithm: r.getPublicKeyAlgorithm() };
}
const on = (sel, f) => document.querySelectorAll(sel).forEach(el => el.addEventListener("click", () => f(el).catch(e => say(e.message))));
document.addEventListener("DOMContentLoaded", () => {
  on("[data-approve]", async el => {
    const id = el.dataset.approve;
    say("Approving " + id + "...");
    const o = await post("/_pigeon/console/approve/begin", { id });
    const c = await navigator.credentials.get(getOptions(o));
    const r = await post("/_pigeon/console/approve/finish", { id, assertion: assertion(c) });
    say("Proposal " + id + ": " + (r.run && r.run.status) + (r.run && r.run.reason ? " - " + r.run.reason : ""));
    setTimeout(() => location.reload(), 1500);
  });
  const remote = el => ({ platform: el.dataset.platform, space: el.dataset.space, id: el.dataset.id, digest: el.dataset.digest });
  on("[data-remote-approve]", async el => {
    const t = remote(el);
    say("Approving " + t.id + " on " + t.platform + "...");
    const o = await post("/_pigeon/console/remote/begin", t);
    const c = await navigator.credentials.get(getOptions(o));
    const r = await post("/_pigeon/console/remote/finish", Object.assign({ assertion: assertion(c) }, t));
    say("Proposal " + t.id + " on " + t.platform + ": " + (r.status || "sent"));
    setTimeout(() => location.reload(), 1500);
  });
  on("[data-remote-reject]", async el => { await post("/_pigeon/console/remote/reject", remote(el)); location.reload(); });
  on("[data-reject]", async el => { await post("/_pigeon/console/reject", { id: el.dataset.reject }); location.reload(); });
  on("#add-passkey", async () => {
    const o = await post("/_pigeon/console/passkeys/begin");
    say("First, a passkey you have.");
    const a = await navigator.credentials.get(getOptions(o.get));
    say("Now the new passkey.");
    const c = await navigator.credentials.create(createOptions(o.create));
    await post("/_pigeon/console/passkeys/finish", { assertion: assertion(a), registration: registration(c) });
    location.reload();
  });
  on("#new-proposer", async () => {
    const label = document.getElementById("proposer-label").value;
    const r = await post("/_pigeon/console/proposers", { label });
    document.getElementById("proposer-key").textContent = "Shown once: " + r.key;
  });
  on("[data-revoke-proposer]", async el => { await post("/_pigeon/console/proposers/revoke", { id: el.dataset.revokeProposer }); location.reload(); });
  on("#signout", async () => { await post("/_pigeon/console/signout"); location.assign("/"); });
});
"##;

/// The console's one style sheet.
pub const STYLE: &str = r##"body{font:15px/1.45 system-ui,sans-serif;margin:0;color:#1d1d1f;background:#fafafa}
header{display:flex;justify-content:space-between;align-items:center;padding:.8em 1.5em;border-bottom:1px solid #ddd;background:#fff}
h1{font-size:1.2em;margin:0}main{max-width:60em;margin:0 auto;padding:1em 1.5em}
section{margin:1.5em 0}h2{font-size:1.05em;border-bottom:1px solid #e5e5e5;padding-bottom:.3em}
article.proposal{background:#fff;border:1px solid #ddd;border-radius:6px;padding:.6em 1em;margin:.8em 0}
h3{font-size:1em;margin:.3em 0}code{font-size:.9em;word-break:break-all}
li .kind{display:inline-block;min-width:6em;color:#666;font-size:.85em}
li.change .kind{color:#a15c00}li.stop .kind{color:#b00020}
table{border-collapse:collapse;width:100%;font-size:.9em}th,td{text-align:left;padding:.25em .5em;border-bottom:1px solid #eee}
button{font:inherit;padding:.35em .9em;cursor:pointer}dl{display:grid;grid-template-columns:max-content 1fr;gap:.2em 1em}dd{margin:0}
#msg{min-height:1.4em;color:#333}
"##;

#[cfg(test)]
mod tests;
