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
/// How long a proposer key lives: the most another platform may issue one for, too.
pub const PROPOSER_TTL_MS: i64 = pigeon_identity_oauth::proposer::MAX_TTL_MS;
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
    /// The space whose console this is.
    pub space: &'a str,
    /// The name the console is served on, drawn as the wordmark (its part from the first `.`
    /// accented).
    pub name: &'a str,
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

/// The key drawn on "Approve with passkey" (no title, hidden from screen readers).
const KEY: &str = "<svg class=\"key\" width=\"14\" height=\"14\" viewBox=\"0 0 24 24\" fill=\"none\" \
stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" \
aria-hidden=\"true\"><circle cx=\"7.5\" cy=\"15.5\" r=\"4.5\"/><path d=\"M10.7 12.3 20 3\"/>\
<path d=\"m16 7 3 3\"/><path d=\"m18.5 4.5 2 2\"/></svg>";

/// The wordmark: the console's name, its part from the first `.` accented (`pigeon.fly`).
fn wordmark(name: &str) -> String {
    match name.split_once('.') {
        Some((a, b)) if !a.is_empty() => {
            format!("{}<em>.{}</em>", esc(a), esc(b))
        }
        _ => esc(name),
    }
}

/// A digest's short form, as a card's last row shows it (`v1:4be0…19c7`).
fn short(digest: &str) -> String {
    let n = digest.chars().count();
    if n <= 16 {
        return digest.to_owned();
    }
    let head: String = digest.chars().take(7).collect();
    let tail: String = digest.chars().skip(n - 4).collect();
    format!("{head}\u{2026}{tail}")
}

/// A proposal's lines with their kinds: what changes, in the plan's order, then the unchanged
/// lines as one, `unchanged  9 resources`, which opens to list them.
fn lines_list(lines: &[String], kinds: &[String]) -> String {
    let mut h = String::from("<ol class=\"lines\">");
    let mut same = Vec::new();
    for (line, kind) in lines.iter().zip(kinds.iter()) {
        if kind == "unchanged" {
            same.push(line);
            continue;
        }
        h.push_str(&format!(
            "<li class=\"{0}\"><span class=\"kind\">{0}</span> <span class=\"text\">{1}</span></li>",
            esc(kind),
            esc(line)
        ));
    }
    if !same.is_empty() {
        let n = same.len();
        let noun = if n == 1 { "resource" } else { "resources" };
        h.push_str(&format!(
            "<li class=\"unchanged\"><span class=\"kind\">unchanged</span> <details class=\"text\">\
             <summary>{n} {noun}</summary><ul>"
        ));
        for line in same {
            h.push_str(&format!("<li>{}</li>", esc(line)));
        }
        h.push_str("</ul></details></li>");
    }
    h.push_str("</ol>");
    h
}

/// A card's last rows: waiting (the digest and the two answers), signing (what the passkey
/// signs) and done (what came of it, filled by the script). `data` names the proposal on both
/// buttons; `approve` and `reject` are their attribute names.
fn answers(digest: &str, data: &str, approve: &str, reject: &str) -> String {
    format!(
        "<div class=\"foot when-waiting\"><code class=\"digest\" title=\"{d}\">{s}</code>\
         <span class=\"acts\"><button type=\"button\" class=\"btn\" {reject} {data}>Reject</button> \
         <button type=\"button\" class=\"btn btn-primary\" {approve} {data}>{KEY}Approve with passkey</button></span></div>\n\
         <div class=\"foot when-signing\" role=\"status\"><span class=\"pulse\" aria-hidden=\"true\"></span>\
         <span><b>Confirm with your passkey</b><span class=\"sub\">You sign <code>{d}</code></span></span></div>\n\
         <div class=\"foot when-done\" role=\"status\"><span class=\"chip ok\">Approved</span>\
         <span class=\"result\"></span><code class=\"digest\">{s}</code></div>\n",
        d = esc(digest),
        s = esc(&short(digest)),
    )
}

/// One of this space's proposals, as a card.
fn proposal_card(space: &str, p: &ProposalView<'_>) -> String {
    let state = if p.open { "waiting" } else { "closed" };
    let mut h = format!(
        "<article class=\"card proposal {}\" data-space=\"{}\" data-state=\"{state}\">\n\
         <div class=\"head\"><span class=\"chip ok\">{}</span><h3>Proposal <code>{}</code></h3>\
         <span class=\"tag\">{}</span></div>\n",
        esc(p.status.split(',').next().unwrap_or("")),
        esc(space),
        esc(space),
        esc(p.id),
        esc(p.status)
    );
    h.push_str(&format!(
        "<p class=\"meta\">Proposed {} by {}; waits until {}.</p>\n",
        esc(&time(p.created_ms)),
        esc(p.by),
        esc(&time(p.expires_ms))
    ));
    h.push_str(&lines_list(p.lines, p.kinds));
    if let Some((at_ms, credential)) = p.approval {
        h.push_str(&format!(
            "<p class=\"meta\">Approved {} with passkey <code>{}</code>.</p>",
            esc(&time(at_ms)),
            esc(credential)
        ));
    }
    if let Some((at_ms, status, reason)) = &p.outcome {
        h.push_str(&format!(
            "<p class=\"meta\">Run {}: {}{}</p>",
            esc(&time(*at_ms)),
            esc(status),
            reason
                .map(|r| format!(" &mdash; {}", esc(r)))
                .unwrap_or_default()
        ));
    }
    if p.open {
        h.push_str(&answers(
            p.digest,
            &format!("data-id=\"{}\"", esc(p.id)),
            &format!("data-approve=\"{}\"", esc(p.id)),
            &format!("data-reject=\"{}\"", esc(p.id)),
        ));
    } else {
        h.push_str(&format!(
            "<p class=\"meta\"><code class=\"digest\" title=\"{}\">{}</code></p>",
            esc(p.digest),
            esc(&short(p.digest))
        ));
    }
    h.push_str("</article>\n");
    h
}

/// A trusted space's proposal this space approves, waiting: a card answered here, sent there.
fn peer_card(p: &federation::PeerRead, q: &federation::SharedProposal) -> String {
    let data = format!(
        "data-platform=\"{}\" data-space=\"{}\" data-id=\"{}\" data-digest=\"{}\"",
        esc(&p.platform),
        esc(&p.space),
        esc(&q.id),
        esc(&q.digest)
    );
    let mut h = format!(
        "<article class=\"card proposal waiting\" data-space=\"{}\" data-state=\"waiting\">\n\
         <div class=\"head\"><span class=\"chip accent\">{}</span><h3>Proposal <code>{}</code></h3>\
         <span class=\"tag\">on {}</span></div>\n\
         <p class=\"meta\">Proposed {}; waits until {}.</p>\n",
        esc(&p.space),
        esc(&p.space),
        esc(&q.id),
        esc(&p.platform),
        esc(&time(q.created_ms)),
        esc(&time(q.expires_ms))
    );
    h.push_str(&lines_list(&q.lines, &q.kinds));
    h.push_str(&answers(
        &q.digest,
        &data,
        "data-remote-approve",
        "data-remote-reject",
    ));
    h.push_str("</article>\n");
    h
}

/// The section for the trusted spaces: what was read from each, read only (a waiting proposal
/// this space approves is also a card under "Waiting for you").
fn peers_section(peers: &[federation::PeerRead]) -> String {
    let mut h = String::from("<section class=\"card\"><h2>Trusted spaces</h2>");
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
                         &middot; proposed {}, waits until {}</p><p>Plan digest <code>{}</code></p>",
                        esc(q.status.split(',').next().unwrap_or("")),
                        esc(&q.id),
                        esc(&q.status),
                        esc(&time(q.created_ms)),
                        esc(&time(q.expires_ms)),
                        esc(&q.digest)
                    ));
                    h.push_str(&lines_list(&q.lines, &q.kinds));
                    if let Some(at) = q.approved_ms {
                        h.push_str(&format!("<p>Approved {}.</p>", esc(&time(at))));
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
        h.push_str(&peer_proposers(p));
        h.push_str("</article>");
    }
    h.push_str("</section>\n");
    h
}

/// A trusted space's proposer keys, when it shares them, each with Revoke; and a form to add
/// one from the request the command line printed. Both take the owner's passkey here
/// ([`federation::REMOTE_PROPOSER_BEGIN`]); the space there decides whether they may.
fn peer_proposers(p: &federation::PeerRead) -> String {
    let data = format!(
        "data-platform=\"{}\" data-space=\"{}\"",
        esc(&p.platform),
        esc(&p.space)
    );
    let mut h = String::from("<div class=\"peer-proposers\"><h4>Proposer keys</h4>");
    match &p.proposers {
        None => {}
        Some(ks) if ks.is_empty() => h.push_str("<p>No proposer keys.</p>"),
        Some(ks) => {
            h.push_str("<ul>");
            for k in ks {
                h.push_str(&format!(
                    "<li><code>{}</code> {} &middot; until {}{}</li>",
                    esc(&k.id),
                    esc(&k.label),
                    esc(&time(k.expires_ms)),
                    if k.revoked {
                        " &middot; revoked".to_owned()
                    } else {
                        format!(
                            " <button type=\"button\" class=\"btn\" data-proposer-revoke {data} data-id=\"{}\">{KEY}Revoke</button>",
                            esc(&k.id)
                        )
                    }
                ));
            }
            h.push_str("</ul>");
        }
    }
    h.push_str(&format!(
        "<p class=\"row\"><label class=\"sr\" for=\"proposer-request-{n}\">Request</label>\
         <input id=\"proposer-request-{n}\" class=\"proposer-request\" placeholder=\"pigeon-proposer:v1:&hellip;\" autocomplete=\"off\" spellcheck=\"false\"> \
         <button type=\"button\" class=\"btn\" data-proposer-add {data}>{KEY}Add proposer key</button></p></div>",
        n = esc(&format!("{}-{}", p.space, p.platform)),
    ));
    h
}

/// The top bar: the wordmark, the signed-in dot, the space switcher and Sign out.
fn top_bar(v: &View<'_>, waiting: &[(&str, usize)]) -> String {
    let all: usize = waiting.iter().map(|(_, n)| n).sum();
    let mut h = format!(
        "<nav class=\"top\" aria-label=\"Console\">\n<div class=\"brand\"><span class=\"wm\">{}</span>\
         <span class=\"signed\"><button type=\"button\" class=\"signed-dot\" aria-label=\"Signed in with passkey\" \
         aria-describedby=\"signed-tip\"></button><span id=\"signed-tip\" role=\"tooltip\" class=\"tip\">Signed in with passkey</span></span></div>\n\
         <div class=\"right\">\n<details class=\"switcher\"><summary><span class=\"sw-dot\" aria-hidden=\"true\"></span>\
         <span class=\"sw-name\">All spaces</span><span class=\"sw-n\">{all}</span></summary>\n<ul>\
         <li><button type=\"button\" data-space=\"\" aria-pressed=\"true\"><span class=\"sw-dot\" aria-hidden=\"true\"></span>\
         <span class=\"sw-name\">All spaces</span><span class=\"sw-n\">{all}</span></button></li>",
        wordmark(v.name)
    );
    for (i, (space, n)) in waiting.iter().enumerate() {
        h.push_str(&format!(
            "<li><button type=\"button\" data-space=\"{0}\" aria-pressed=\"false\"><span class=\"sw-dot {1}\" aria-hidden=\"true\"></span>\
             <span class=\"sw-name\">{0}</span><span class=\"sw-n\">{2}</span></button></li>",
            esc(space),
            if i == 0 { "ok" } else { "accent" },
            if i == 0 {
                "this console".to_owned()
            } else {
                format!("{n} waiting")
            }
        ));
    }
    h.push_str(
        "</ul></details>\n<button id=\"signout\" class=\"btn\" type=\"button\">Sign out</button>\n</div>\n</nav>\n",
    );
    h
}

/// The console's page: the top bar; Approvals, "Waiting for you", one card per proposal that
/// waits (this space's, and a trusted space's this space approves), each approved in place;
/// what was decided before; and the space's own settings.
pub fn page(v: &View<'_>) -> Reply {
    let shown: Vec<&ProposalView<'_>> = v.proposals.iter().take(30).collect();
    let mine_waiting: Vec<&&ProposalView<'_>> = shown.iter().filter(|p| p.open).collect();
    let peer_waiting: Vec<(&federation::PeerRead, &federation::SharedProposal)> = v
        .peers
        .iter()
        .filter(|p| p.approver)
        .flat_map(|p| {
            p.proposals
                .iter()
                .flatten()
                .take(10)
                .filter(|q| q.status == "waiting")
                .map(move |q| (p, q))
        })
        .collect();
    let mut waiting: Vec<(&str, usize)> = vec![(v.space, mine_waiting.len())];
    for p in v.peers {
        let n = peer_waiting
            .iter()
            .filter(|(r, _)| r.space == p.space && r.platform == p.platform)
            .count();
        waiting.push((&p.space, n));
    }

    let mut h = head("Console");
    h.push_str("<body>\n");
    h.push_str(&top_bar(v, &waiting));
    h.push_str("<main>\n<section class=\"approvals\" aria-labelledby=\"waiting\">\n<p class=\"label\">Approvals</p>\
                <h1 id=\"waiting\">Waiting for you</h1>\n");
    if mine_waiting.is_empty() && peer_waiting.is_empty() {
        h.push_str("<p class=\"empty card\">Nothing waits for you.</p>\n");
    } else {
        h.push_str("<div class=\"frame stack\">\n");
        for p in &mine_waiting {
            h.push_str(&proposal_card(v.space, p));
        }
        for (p, q) in &peer_waiting {
            h.push_str(&peer_card(p, q));
        }
        h.push_str("</div>\n");
    }
    h.push_str("<p class=\"empty card filtered\" hidden>Nothing waits for you in this space.</p>\n</section>\n");

    let decided: Vec<&&ProposalView<'_>> = shown.iter().filter(|p| !p.open).collect();
    if !decided.is_empty() {
        h.push_str("<section class=\"decided\"><p class=\"label\">Before</p><h2>Decided</h2>\n<div class=\"stack\">\n");
        for p in decided {
            h.push_str(&proposal_card(v.space, p));
        }
        h.push_str("</div></section>\n");
    }

    h.push_str(&format!(
        "<section class=\"settings\"><p class=\"label\">This space</p><h2><code>{}</code></h2>\n",
        esc(v.space)
    ));
    h.push_str("<section class=\"card\"><h2>State</h2><dl>");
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

    if !v.peers.is_empty() {
        h.push_str(&peers_section(v.peers));
    }

    h.push_str("<section class=\"card\"><h2>Passkeys</h2><ul>");
    for k in v.passkeys {
        h.push_str(&format!(
            "<li><code>{}</code> &middot; added {} ({})</li>",
            esc(&k.credential.id),
            esc(&time(k.added_ms)),
            esc(&k.how)
        ));
    }
    h.push_str(
        "</ul><p><button id=\"add-passkey\" class=\"btn\" type=\"button\">Add a passkey</button></p></section>\n",
    );

    h.push_str(
        "<section class=\"card\"><h2>Minted tokens</h2><div class=\"scroll\"><table><thead><tr><th>Id</th><th>For</th>\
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
    h.push_str("</tbody></table></div></section>\n");

    h.push_str(&format!(
        "<section class=\"card\"><h2>Proposer keys</h2><p>For <code>{}</code>: it can \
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
                    " <button type=\"button\" class=\"btn\" data-revoke-proposer=\"{}\">Revoke</button>",
                    esc(id)
                )
            }
        ));
    }
    h.push_str(
        "</ul><p class=\"row\"><label class=\"sr\" for=\"proposer-label\">Label</label>\
         <input id=\"proposer-label\" maxlength=\"60\" placeholder=\"label\"> \
         <button id=\"new-proposer\" class=\"btn\" type=\"button\">New proposer key</button></p>\
         <p><output id=\"proposer-key\"></output></p></section>\n</section>\n",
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
const card = el => el.closest("[data-state]");
const state = (el, s) => { const c = card(el); if (c) { c.dataset.state = s; } };
const done = (el, text) => {
  const c = card(el);
  if (c) { c.dataset.state = "done"; const r = c.querySelector(".result"); if (r) { r.textContent = text; } }
  say(text);
  setTimeout(() => location.reload(), 1500);
};
async function inPlace(el, f) {
  state(el, "signing");
  try { await f(); } catch (e) { state(el, "waiting"); throw e; }
}
function pick(space) {
  document.querySelectorAll(".switcher [data-space]").forEach(b => b.setAttribute("aria-pressed", String(b.dataset.space === space)));
  const chosen = document.querySelector(".switcher [data-space=\"" + CSS.escape(space) + "\"]");
  const name = document.querySelector(".switcher summary .sw-name");
  const n = document.querySelector(".switcher summary .sw-n");
  if (chosen && name && n) { name.textContent = chosen.querySelector(".sw-name").textContent; n.textContent = chosen.querySelector(".sw-n").textContent; }
  let shown = 0;
  document.querySelectorAll("main article.proposal[data-space]").forEach(a => {
    const keep = !space || a.dataset.space === space;
    a.hidden = !keep;
    if (keep && a.dataset.state !== "closed") { shown += 1; }
  });
  const empty = document.querySelector(".approvals .filtered");
  if (empty) { empty.hidden = !space || shown > 0; }
  const d = document.querySelector(".switcher");
  if (d) { d.open = false; }
}
document.addEventListener("DOMContentLoaded", () => {
  on("[data-approve]", el => inPlace(el, async () => {
    const id = el.dataset.approve;
    const o = await post("/_pigeon/console/approve/begin", { id });
    const c = await navigator.credentials.get(getOptions(o));
    const r = await post("/_pigeon/console/approve/finish", { id, assertion: assertion(c) });
    done(el, "Proposal " + id + ": " + ((r.run && r.run.status) || "approved") + (r.run && r.run.reason ? " - " + r.run.reason : ""));
  }));
  const remote = el => ({ platform: el.dataset.platform, space: el.dataset.space, id: el.dataset.id, digest: el.dataset.digest });
  on("[data-remote-approve]", el => inPlace(el, async () => {
    const t = remote(el);
    const o = await post("/_pigeon/console/remote/begin", t);
    const c = await navigator.credentials.get(getOptions(o));
    const r = await post("/_pigeon/console/remote/finish", Object.assign({ assertion: assertion(c) }, t));
    done(el, "Proposal " + t.id + " on " + t.platform + ": " + (r.status || "sent"));
  }));
  on("[data-remote-reject]", async el => { await post("/_pigeon/console/remote/reject", remote(el)); location.reload(); });
  const peer = el => ({ platform: el.dataset.platform, space: el.dataset.space });
  async function keyCeremony(t) {
    const o = await post("/_pigeon/console/remote/proposer/begin", t);
    const c = await navigator.credentials.get(getOptions(o.options));
    return post("/_pigeon/console/remote/proposer/finish", Object.assign({ expires_ms: o.expires_ms, assertion: assertion(c) }, t));
  }
  on("[data-proposer-add]", async el => {
    const input = el.closest(".peer-proposers").querySelector(".proposer-request");
    const r = await keyCeremony(Object.assign(peer(el), { request: input.value.trim() }));
    input.value = "";
    say("Proposer key " + (r.id || "") + " for " + el.dataset.space + " on " + el.dataset.platform + ": " + (r.status || "added"));
    setTimeout(() => location.reload(), 1500);
  });
  on("[data-proposer-revoke]", async el => {
    await keyCeremony(Object.assign(peer(el), { id: el.dataset.id }));
    location.reload();
  });
  on("[data-reject]", async el => { await post("/_pigeon/console/reject", { id: el.dataset.reject }); location.reload(); });
  on(".switcher [data-space]", async el => pick(el.dataset.space));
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

/// The console's one style sheet: the platform's look (`web::look`), then the page's own rules.
pub const STYLE: &str = concat!(
    pigeon_web::look_css!(),
    r##".top{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:12px;padding:12px 40px;border-bottom:1px solid var(--line);background:var(--raised)}
.brand,.right{display:flex;align-items:center;gap:12px}
.wm{font:600 18px/1 var(--font);letter-spacing:-.02em}.wm em{font-style:normal;color:var(--accent)}
.signed{position:relative;display:inline-flex;align-items:center}
.signed-dot{width:24px;height:24px;padding:0;border:0;border-radius:999px;background:transparent;cursor:default;display:inline-flex;align-items:center;justify-content:center}
.signed-dot::before{content:"";width:10px;height:10px;border-radius:50%;background:var(--green);box-shadow:0 0 0 3px color-mix(in srgb,var(--green) 18%,transparent)}
.tip{position:absolute;z-index:6;left:50%;top:100%;margin-top:6px;transform:translateX(-50%);white-space:nowrap;padding:5px 8px;border-radius:4px;background:var(--fg);color:var(--bg);font-size:11.5px;font-weight:500;pointer-events:none;opacity:0;transition:opacity .12s}
.signed:hover .tip,.signed:focus-within .tip{opacity:1}
.switcher{position:relative;min-width:220px}
.switcher summary{list-style:none;display:flex;align-items:center;gap:8px;min-height:40px;padding:0 10px;border-radius:var(--radius);background:var(--card);border:1px solid var(--line-strong);font-weight:600;cursor:pointer}
.switcher summary::-webkit-details-marker{display:none}
.switcher summary::after{content:"";width:7px;height:7px;margin:0 2px 3px 4px;border:solid var(--muted);border-width:0 1.8px 1.8px 0;transform:rotate(45deg)}
.switcher ul{position:absolute;z-index:5;top:100%;left:0;right:0;margin:4px 0 0;padding:4px;list-style:none;background:var(--card);border:1px solid var(--line-strong);border-radius:var(--radius);box-shadow:0 8px 24px rgba(20,20,24,.14);display:grid;gap:2px}
.switcher li button{width:100%;display:flex;align-items:center;gap:8px;min-height:36px;padding:0 8px;border:0;border-radius:4px;background:transparent;text-align:left;cursor:pointer}
.switcher li button[aria-pressed="true"]{background:var(--accent-soft);font-weight:600}
.sw-dot{width:6px;height:6px;border-radius:50%;flex:none;background:var(--fg-2)}.sw-dot.ok{background:var(--green)}.sw-dot.accent{background:var(--accent)}
.sw-n{margin-left:auto;font-weight:400;font-size:11px;color:var(--muted)}
main{max-width:1120px;padding:32px 40px 48px;display:grid;gap:48px}
section{display:grid;gap:14px}
h1,h2{margin:0;font:600 24px/1.2 var(--font);letter-spacing:-.015em}h1{font-size:28px}
.card h2{font-size:14px}.card h3,.proposal h3{margin:0;font-size:13px;font-weight:600}
.label+h1,.label+h2{margin-top:-8px}
.stack{display:grid;gap:8px}
.proposal{display:grid;gap:12px;min-width:0}
.proposal .head{display:flex;flex-wrap:wrap;align-items:center;gap:8px}.proposal .head .tag{margin-left:auto}
.proposal.applied .tag,.proposal.approved .tag{color:var(--green)}
.meta{margin:0;color:var(--fg-2);font-size:12px}
.lines{margin:0;padding:0;list-style:none;display:grid;gap:4px}
.lines li{display:grid;grid-template-columns:88px minmax(0,1fr);gap:10px}
.lines .text,.proposal p,.proposal code,.card dd,.card li{overflow-wrap:anywhere;min-width:0}
main>*,.stack>*,.frame>*{min-width:0}
.kind{font:400 11px/1.6 var(--font-mono);color:var(--muted)}
.lines details ul{margin:4px 0 0;padding:0 0 0 1rem;color:var(--muted)}.lines details li{display:list-item}.lines summary{cursor:pointer}
.lines li.change .kind{color:var(--orange)}.lines li.stop .kind,.lines li.delete .kind{color:var(--orange);font-weight:600}
.digest{font-size:11px;color:var(--muted)}
.foot{display:none;align-items:center;gap:10px;flex-wrap:wrap;padding-top:12px;border-top:1px solid var(--line)}
.foot .acts,.foot .result+.digest{margin-left:auto}.acts{display:flex;gap:8px}
[data-state="waiting"] .when-waiting,[data-state="done"] .when-done{display:flex}
[data-state="signing"] .when-signing{display:flex;padding:12px;border:1px solid var(--accent-line);border-radius:var(--radius);background:var(--accent-soft)}
.when-signing b{display:block;font-weight:600}.sub{display:block;font-size:12px;color:var(--fg-2)}.sub code{font-size:11px;overflow-wrap:anywhere}
.pulse{width:10px;height:10px;flex:none;border-radius:50%;background:var(--accent);box-shadow:0 0 0 4px color-mix(in srgb,var(--accent) 22%,transparent)}
.result{font-size:12px;color:var(--fg-2)}
.empty{margin:0;color:var(--muted)}
.settings>.card{display:grid;gap:10px}.settings>.card p,.settings>.card h2{margin:0}
.settings ul{margin:0;padding-left:18px}
.settings ul:empty,.settings p:has(> output:empty){display:none}
dl{display:grid;grid-template-columns:max-content 1fr;gap:6px 16px;margin:0}dt{color:var(--muted)}dd{margin:0}
.scroll{overflow-x:auto}
table{border-collapse:collapse;width:100%;font-size:12px}
th{font-size:11px;font-weight:500;letter-spacing:.06em;text-transform:uppercase;text-align:left;padding:0 10px 8px;color:var(--muted);border-bottom:1px solid var(--line)}
td{padding:8px 10px;border-bottom:1px solid var(--line)}tr:last-child td{border-bottom:0}
code{font-size:.92em;overflow-wrap:anywhere}
.row{display:flex;flex-wrap:wrap;gap:8px;align-items:center}
input{min-height:32px;padding:0 10px;border-radius:var(--radius);border:1px solid var(--line-strong);background:var(--sunk)}
.peer{display:grid;gap:6px;padding-top:10px;border-top:1px solid var(--line)}.peer p{margin:0}.error{color:var(--orange)}
.peer-proposers{display:grid;gap:6px}.peer-proposers h4{margin:0;font-size:12px;font-weight:600}.peer-proposers ul{margin:0;padding-left:18px}.proposer-request{flex:1 1 320px;font-family:var(--font-mono)}
#msg{min-height:1.4em;margin:0;color:var(--fg-2)}
@media (max-width:640px){.top{padding:12px 16px}main{padding:24px 16px 40px}.switcher{min-width:0;flex:1 1 auto}.lines li{grid-template-columns:64px minmax(0,1fr);gap:8px}}
"##
);

#[cfg(test)]
mod tests;
