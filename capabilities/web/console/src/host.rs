//! The console a host serves on its own name, before the runtime's (plan.md, "H: hosts as
//! data"; moved from the hosts' own console at H1): its paths and content policy, where its
//! objects are kept, the records it keeps (sessions, passkeys, proposer keys), who a request is
//! from, its replies, and its one page, script and style sheet. Reading and writing its objects
//! is the host's until the machines (H2).
//!
//! Before sign-in nothing here answers: the gate does (`web.routes::gate`). The page has no
//! inline script or style ([`CSP`]), and every value on it is escaped ([`esc`]).

pub mod approve_all;
pub mod apps;
pub mod copies;
pub mod dehydrate;
pub mod domains;
pub mod exports;
pub mod federation;
pub mod grants;
pub mod imports;
pub mod secrets;
pub mod timeline;
pub mod times;
pub mod transcodes;

pub use timeline::{PAST, PAST_PAGE};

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

/// What the page reads after its first load, each a `GET` the owner's session answers with
/// JSON (`{"html": …}`, rendered here, escaped): every path under this prefix.
pub const VIEW: &str = "/_pigeon/console/view/";
/// What the trusted spaces of other platforms hold: [`peers_view`].
pub const PEERS: &str = "/_pigeon/console/view/peers";
/// Settings, one section each: [`space_section`], [`passkeys_section`], [`tokens_section`]
/// (`?page=N`), [`proposers_section`].
pub const SETTINGS_SPACE: &str = "/_pigeon/console/view/space";
pub const SETTINGS_PASSKEYS: &str = "/_pigeon/console/view/passkeys";
pub const SETTINGS_TOKENS: &str = "/_pigeon/console/view/tokens";
pub const SETTINGS_PROPOSERS: &str = "/_pigeon/console/view/proposers";
/// Removing a passkey: the owner confirms with one they keep (`{"id"}`, then
/// `{"id", "assertion"}`). The last passkey is never removed.
pub const PASSKEY_REMOVE_BEGIN: &str = "/_pigeon/console/passkeys/remove/begin";
pub const PASSKEY_REMOVE_FINISH: &str = "/_pigeon/console/passkeys/remove/finish";

/// How many minted tokens a page of Settings shows, and how many are shown at most.
pub const TOKENS_PAGE: usize = 10;
pub const TOKENS_SHOWN: usize = 50;

/// The page a view path asks for (`?page=N`, from 1), from 0; the first when it names none.
pub fn page_number(path: &str) -> usize {
    path.split_once('?')
        .map(|(_, q)| q)
        .unwrap_or("")
        .split('&')
        .find_map(|kv| kv.strip_prefix("page="))
        .and_then(|n| n.parse::<usize>().ok())
        .map_or(0, |n| n.saturating_sub(1))
}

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
    /// What the page reads instead of every proposal (or token): each one's key, etag and
    /// order, checked against a listing on every read and mended where it differs.
    pub const PROPOSALS_INDEX: &str = "_pigeon/console/index/proposals.json";
    pub const TOKENS_INDEX: &str = "_pigeon/console/index/tokens.json";
    /// When the executor last read the account, apart from what it read.
    pub const READ_AT: &str = "_pigeon/console/read-at.json";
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
    /// Grants of a passkey on another console name, live for five minutes, each by its code's
    /// hash ([`domains`]); spent when used.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domain_grants: Vec<pigeon_identity_passkeys::DomainGrant>,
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
    /// A person's app, signed in with OAuth (docs/apps.md): one client per install. It reads
    /// the contract and answers cards with a fresh passkey. It never proposes or stages.
    App { person: String, client: String },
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
    /// An answer whose status and headers are its own, all of them ([`apps`]: a sign-in's
    /// pages and redirects, the association file).
    Page {
        status: u16,
        headers: Vec<(String, String)>,
        body: String,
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
            Reply::Json { status, .. } | Reply::Page { status, .. } => *status,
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
            Reply::Page { headers, .. } => return headers.clone(),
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
            Reply::Html { body, .. } | Reply::Page { body, .. } => body.clone(),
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

/// Whether `by`, who a proposal was filed by, is a proposer key's id: the first 12 hex
/// digits of its hash (as the console files a key's proposals), not `owner`, a grant's
/// delegate name or a remote person.
pub fn is_proposer_id(by: &str) -> bool {
    by.len() == 12
        && by
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Who proposed it, in words: a proposer key's label before its id when it has one
/// (`claude (dea7f4ebe1e6)`, plan.md I3), so an agent's proposals are told apart from the
/// owner's; else `by` as filed. The label is display only: what the policy and the audit
/// match is `by`.
pub fn proposer_words(by: &str, label: Option<&str>) -> String {
    match label.map(str::trim).filter(|l| !l.is_empty()) {
        Some(l) if is_proposer_id(by) => format!("{l} ({by})"),
        _ => by.to_owned(),
    }
}

/// A proposal, as the page shows it.
#[derive(Clone, Debug)]
pub struct ProposalView<'a> {
    pub id: &'a str,
    /// Where it is, in words (`cloud.tokens::proposal::Proposal::word`).
    pub status: &'a str,
    pub created_ms: i64,
    /// Who proposed it, in words ([`proposer_words`]).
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
    /// Approved for the person by a delegate and held: who, under which grant, until when;
    /// shown with Stop (plan.md B7).
    pub held: Option<grants::HeldView<'a>>,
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

/// One page of a list, newest first.
#[derive(Clone, Debug)]
pub struct Paged<T> {
    pub items: Vec<T>,
    /// Which page, from 0.
    pub page: usize,
    /// How many there are on every page.
    pub total: usize,
    /// How many a page holds.
    pub size: usize,
}

impl<T> Paged<T> {
    /// How many pages there are: at least one.
    pub fn pages(&self) -> usize {
        self.total.div_ceil(self.size.max(1)).max(1)
    }

    /// `6–10 of 37`, or none when the list is empty.
    pub fn range(&self) -> Option<String> {
        let from = self.page * self.size;
        (self.total > 0 && !self.items.is_empty()).then(|| {
            format!(
                "{}\u{2013}{} of {}",
                from + 1,
                from + self.items.len(),
                self.total
            )
        })
    }
}

/// What the page's first load shows: the top bar and Proposals, one timeline (the console
/// redesign, [`timeline`]): what waits here, what runs now, and the first page of Past
/// activity. The rest is read when it is opened ([`VIEW`]): older pages, the trusted spaces
/// (their cards, runs and past, merged in by the script), and Settings.
#[derive(Clone, Debug)]
pub struct View<'a> {
    /// The space whose console this is.
    pub space: &'a str,
    /// The name the console is served on, drawn as the wordmark (its part from the first `.`
    /// accented).
    pub name: &'a str,
    /// When the page is drawn: its times are said in words from it.
    pub now_ms: i64,
    /// This space's proposals that wait, newest first.
    pub waiting: Vec<ProposalView<'a>>,
    /// What moves now: proposals being applied, hydrations and imports under way.
    pub running: timeline::Running<'a>,
    /// The first page of Past activity: decided proposals and ended runs, newest first.
    pub past: Paged<timeline::PastItem<'a>>,
    /// Whether the space reads trusted spaces of other platforms (`[[accept]]`): the script
    /// then asks for them ([`PEERS`]).
    pub peers: bool,
    /// Whether the space's app may sign in (docs/apps.md): Settings then lists the apps.
    pub apps: bool,
    /// What New run offers for this space.
    pub new_run: timeline::NewRun<'a>,
}

/// Settings' This space.
#[derive(Clone, Debug)]
pub struct SpaceView<'a> {
    pub space: &'a str,
    /// Whether the parent key ([`MINT_SECRET`]) is set.
    pub mint_key: bool,
    /// When the executor last read the account.
    pub account_read_ms: Option<i64>,
    /// How many messages are stored, and whether there are more than that (counted to one
    /// page of a listing, never listed).
    pub mail: (usize, bool),
    /// The runtime's version, the console's mode, the site template's version.
    pub runtime: &'a str,
    pub console: &'a str,
    pub site: Option<&'a str>,
    /// When it is read: its times are said in words from it.
    pub now_ms: i64,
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

/// One of this space's proposals, as a card: who proposed it and when, then each step after
/// as a gap from the one before (`approved 2 minutes later with passkey … · ran 3 seconds
/// after that: Applied`); one that waits says when it expires.
fn proposal_card(space: &str, p: &ProposalView<'_>, now_ms: i64) -> String {
    let state = if p.open { "waiting" } else { "closed" };
    let mut h = format!(
        "<article class=\"card proposal {}\" data-space=\"{}\" data-kind=\"proposal\" data-state=\"{state}\">\n\
         <div class=\"head\"><span class=\"chip ok\">{}</span><h3>Proposal <code>{}</code></h3>\
         <span class=\"tag\">{}</span></div>\n",
        esc(p.status.split(',').next().unwrap_or("")),
        esc(space),
        esc(space),
        esc(p.id),
        esc(p.status)
    );
    h.push_str(&format!(
        "<p class=\"meta\">Proposed {} by {}",
        times::in_text(p.created_ms, now_ms),
        esc(p.by),
    ));
    if p.open {
        h.push_str(&format!(
            "; expires {}",
            times::until_in_text(p.expires_ms, now_ms)
        ));
    }
    let mut prev = p.created_ms;
    let mut later = "later";
    if let Some((at_ms, credential)) = p.approval {
        h.push_str(&format!(
            " \u{b7} approved {} {later} with passkey <code>{}</code>",
            esc(&times::gap(prev, at_ms)),
            esc(credential)
        ));
        prev = at_ms;
        later = "after that";
    }
    if let Some((at_ms, status, reason)) = &p.outcome {
        h.push_str(&format!(
            " \u{b7} ran {} {later}: {}{}",
            esc(&times::gap(prev, *at_ms)),
            esc(status),
            reason
                .map(|r| format!(" &mdash; {}", esc(r)))
                .unwrap_or_default()
        ));
    }
    h.push_str(".</p>\n");
    h.push_str(&lines_list(p.lines, p.kinds));
    if let Some(held) = &p.held {
        h.push_str(&grants::held_html(p.id, held, now_ms));
    }
    if p.open {
        h.push_str(&answers(
            p.digest,
            &format!(
                "data-id=\"{}\" data-digest=\"{}\"",
                esc(p.id),
                esc(p.digest)
            ),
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

/// ` by <who>` for a shared proposal that says who proposed it (escaped); nothing for one
/// from a space before web.console 0.8.0.
fn by_words(q: &federation::SharedProposal) -> String {
    q.by.as_deref()
        .map(|b| format!(" by {}", esc(b)))
        .unwrap_or_default()
}

/// A trusted space's proposal this space approves, waiting: a card answered here, sent there.
fn peer_card(p: &federation::PeerRead, q: &federation::SharedProposal, now_ms: i64) -> String {
    let data = format!(
        "data-platform=\"{}\" data-space=\"{}\" data-id=\"{}\" data-digest=\"{}\" \
         data-kind=\"{}\"",
        esc(&p.platform),
        esc(&p.space),
        esc(&q.id),
        esc(&q.digest),
        q.kind().word()
    );
    // A capability write's card says which write it is: its lines are its subject, job and
    // budget, as its own space's card shows them.
    let what = match &q.write {
        Some(w) => format!(" <span class=\"tag\">write <code>{}</code></span>", esc(w)),
        None => String::new(),
    };
    let mut h = format!(
        "<article class=\"card proposal waiting\" data-space=\"{}\" data-kind=\"proposal\" data-state=\"waiting\">\n\
         <div class=\"head\"><span class=\"chip accent\">{}</span><h3>Proposal <code>{}</code></h3>\
         <span class=\"tag\">on {}</span>{what}</div>\n\
         <p class=\"meta\">Proposed {}{}; expires {}.</p>\n",
        esc(&p.space),
        esc(&p.space),
        esc(&q.id),
        esc(&p.platform),
        times::in_text(q.created_ms, now_ms),
        by_words(q),
        times::until_in_text(q.expires_ms, now_ms)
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

/// Settings' Trusted spaces: for each, what it shares and when its account was last read
/// (and what went wrong reading it). Its proposals and runs are on the timeline, its proposer
/// keys under Proposer keys and its secrets under Secrets.
fn peers_section(peers: &[federation::PeerRead], now_ms: i64) -> String {
    let mut h = String::from(
        "<section class=\"card\"><p class=\"label\">Federation</p><h2>Trusted spaces</h2>",
    );
    if peers.is_empty() {
        h.push_str("<p class=\"empty\">No trusted space is read.</p>");
    }
    for p in peers {
        h.push_str(&format!(
            "<article class=\"peer\"><h3><code>{}</code> on {}</h3>",
            esc(&p.space),
            esc(&p.platform)
        ));
        if !p.tools.is_empty() {
            let tools: Vec<String> = p
                .tools
                .iter()
                .map(|t| format!("<code>{}</code>", esc(&federation::full(t))))
                .collect();
            h.push_str(&format!(
                "<p class=\"meta\">Shares {}</p>",
                tools.join(", ")
            ));
        }
        match p.account_read_ms() {
            Some(at) => h.push_str(&format!(
                "<p>Its account last read {}.</p>",
                times::in_text(at, now_ms)
            )),
            None => h.push_str("<p class=\"meta\">Its account read: not shared, or never.</p>"),
        }
        for e in &p.errors {
            h.push_str(&format!("<p class=\"error\">{}</p>", esc(e)));
        }
        h.push_str("</article>");
    }
    h.push_str("</section>\n");
    h
}

/// A trusted space's proposer keys, when it shares them, as rows of Proposer keys' one table
/// (its space beside each), each with Revoke. Revoking takes the owner's passkey here
/// ([`federation::REMOTE_PROPOSER_BEGIN`]); the space there decides whether they may.
fn peer_proposer_rows(p: &federation::PeerRead, now_ms: i64) -> String {
    let data = format!(
        "data-platform=\"{}\" data-space=\"{}\"",
        esc(&p.platform),
        esc(&p.space)
    );
    let mut h = String::new();
    for k in p.proposers.iter().flatten() {
        h.push_str(&format!(
            "<tr data-space=\"{space}\"><td><code>{space}</code></td><td><code>{id}</code></td><td>{label}</td>\
             <td>{until}</td><td>{act}</td></tr>",
            space = esc(&p.space),
            id = esc(&k.id),
            label = esc(&k.label),
            until = if k.revoked {
                "revoked".to_owned()
            } else {
                format!("expires {}", times::until_in_text(k.expires_ms, now_ms))
            },
            act = if k.revoked {
                String::new()
            } else {
                format!(
                    "<button type=\"button\" class=\"btn\" data-proposer-revoke {data} data-id=\"{}\">{KEY}Revoke</button>",
                    esc(&k.id)
                )
            },
        ));
    }
    h
}

/// Issuing a proposer key on a trusted space: the request the command line printed, pasted,
/// and the owner's passkey here.
fn peer_proposer_issue(p: &federation::PeerRead) -> String {
    let data = format!(
        "data-platform=\"{}\" data-space=\"{}\"",
        esc(&p.platform),
        esc(&p.space)
    );
    format!(
        "<p class=\"row peer-proposers\"><label for=\"proposer-request-{n}\">For <code>{space}</code></label>\
         <input id=\"proposer-request-{n}\" class=\"proposer-request\" placeholder=\"pigeon-proposer:v1:&hellip;\" autocomplete=\"off\" spellcheck=\"false\"> \
         <button type=\"button\" class=\"btn\" data-proposer-add {data}>{KEY}Issue proposer key</button></p>",
        n = esc(&format!("{}-{}", p.space, p.platform)),
        space = esc(&p.space),
    )
}

/// A trusted space's secrets for Settings' Secrets: its slots and what waits there, each
/// under its name.
fn peer_secrets_block(p: &federation::PeerRead, now_ms: i64) -> String {
    let keys = secrets::peer_secrets(p, now_ms);
    if keys.is_empty() {
        return String::new();
    }
    format!(
        "<div class=\"peer-block\" data-space=\"{}\"><h3><code>{}</code> on {}</h3>{keys}</div>",
        esc(&p.space),
        esc(&p.space),
        esc(&p.platform)
    )
}

/// The top bar: the wordmark, the signed-in dot, the space switcher (this space; the script
/// adds the trusted spaces once read), Proposals, Settings and Sign out.
fn top_bar(v: &View<'_>) -> String {
    let all = v.waiting.len();
    format!(
        "<nav class=\"top\" aria-label=\"Console\">\n<div class=\"bar\">\n<div class=\"brand\"><span class=\"wm\">{wm}</span>\
         <span class=\"signed\"><button type=\"button\" class=\"signed-dot\" aria-label=\"Signed in with passkey\" \
         aria-describedby=\"signed-tip\"></button><span id=\"signed-tip\" role=\"tooltip\" class=\"tip\">Signed in with passkey</span></span>\
         <span class=\"views\"><a id=\"view-proposals\" href=\"#\" aria-current=\"page\">Proposals</a>\
         <span class=\"sep\" aria-hidden=\"true\"></span><a id=\"view-settings\" href=\"#settings\" aria-current=\"false\">Settings</a></span></div>\n\
         <div class=\"right\">\n<details class=\"switcher\"><summary><span class=\"sw-dot\" aria-hidden=\"true\"></span>\
         <span class=\"sw-name\">All spaces</span><span class=\"sw-n\">{all}</span></summary>\n<ul>\
         <li><button type=\"button\" data-space=\"\" aria-pressed=\"true\"><span class=\"sw-dot\" aria-hidden=\"true\"></span>\
         <span class=\"sw-name\">All spaces</span><span class=\"sw-n\">{all}</span></button></li>\
         <li><button type=\"button\" data-space=\"{space}\" aria-pressed=\"false\"><span class=\"sw-dot ok\" aria-hidden=\"true\"></span>\
         <span class=\"sw-name\">{space}</span><span class=\"sw-n\">this console</span></button></li>\
         </ul></details>\n\
         <button id=\"signout\" class=\"btn btn-quiet\" type=\"button\">Sign out</button>\n</div>\n</div>\n</nav>\n",
        wm = wordmark(v.name),
        space = esc(v.space),
    )
}

/// The pager under a paged list: Newer, where it is, Older. `data` names the list for the
/// script (`data-tokens`, `data-runs`).
fn pager(label: &str, data: &str, page: usize, pages: usize, note: &str) -> String {
    format!(
        "<nav class=\"pager\" aria-label=\"{label}\"{hidden}><button type=\"button\" class=\"btn\" {data}=\"{newer}\"{first}>&larr; Newer</button>\
         <span class=\"meta where\">Page {n} of {pages}{note}</span>\
         <button type=\"button\" class=\"btn btn-primary\" {data}=\"{older}\"{last}>Older &rarr;</button></nav>",
        label = esc(label),
        hidden = if pages <= 1 { " hidden" } else { "" },
        newer = page.saturating_sub(1),
        older = page + 1,
        first = if page == 0 { " disabled" } else { "" },
        last = if page + 1 >= pages { " disabled" } else { "" },
        n = page + 1,
    )
}

/// The console's page, as the first load shows it: the top bar, then Proposals, one timeline
/// ([`timeline`]): the filters (the script's), **Waiting for you** (one card per proposal of
/// this space that waits, approved in place; the trusted spaces' are added by the script once
/// read), **Running now** (with New run) and **Past activity** (its first page, by day; older
/// pages read on "Show older"). Settings follows, empty until opened, each section read then.
/// Without the script every section reads as it is, its times in words in UTC.
pub fn page(v: &View<'_>) -> Reply {
    let now = v.now_ms;
    let mut h = head("Console");
    h.push_str(&format!("<body data-peers=\"{}\">\n", v.peers));
    h.push_str(&top_bar(v));
    let items = v.waiting.len() + v.running.len() + v.past.items.len();
    h.push_str("<main id=\"approvals\">\n");
    h.push_str(&timeline::filters(v.space, items));
    h.push_str(
        "<section id=\"run-focus\" class=\"focus\" hidden aria-live=\"polite\"></section>\n",
    );
    h.push_str(
        "<section class=\"approvals\" aria-labelledby=\"waiting\">\n<p class=\"label\">Approvals</p>\
         <h1 id=\"waiting\">Waiting for you</h1>\n",
    );
    // Approve all (0.21.1): every card that waits, in one passkey; the script shows it once a
    // card waits (the trusted spaces' are read after the page).
    h.push_str(&format!(
        "<p class=\"row\"><button type=\"button\" class=\"btn\" id=\"approve-all\"{}>{KEY}Approve all</button></p>\n\
         <div id=\"waiting-cards\" class=\"frame stack\">\n",
        if v.waiting.iter().any(|p| p.open) { "" } else { " hidden" }
    ));
    for p in &v.waiting {
        h.push_str(&proposal_card(v.space, p, now));
    }
    h.push_str("</div>\n");
    h.push_str(&format!(
        "<p id=\"nothing-waits\" class=\"empty card\"{}>Nothing waits for you.</p>\n",
        if v.waiting.is_empty() { "" } else { " hidden" }
    ));
    if v.peers {
        h.push_str(
            "<p id=\"peers-status\" class=\"meta\" role=\"status\">Reading the trusted spaces&hellip;</p>\n",
        );
    }
    h.push_str("<p class=\"empty card filtered\" hidden>Nothing here matches the filters.</p>\n</section>\n");

    // Running now: proposals being applied, runs that move; New run beside it.
    h.push_str(&format!(
        "<section id=\"running\" class=\"running\" aria-labelledby=\"running-title\">\
         <div class=\"title-row\"><h2 id=\"running-title\">Running now</h2></div>\n{}\n\
         <div id=\"running-items\" class=\"stack\">\n{}</div>\n\
         <p id=\"nothing-runs\" class=\"empty card\"{}>Nothing is running.</p>\n</section>\n",
        timeline::new_run(v.space, &v.new_run),
        v.running.html(v.space, now),
        if v.running.is_empty() { "" } else { " hidden" },
    ));

    // Past activity: decided proposals and ended runs, by day; older pages on request.
    let more = v.past.page + 1 < v.past.pages();
    h.push_str(&format!(
        "<section id=\"past\" class=\"past\" data-page=\"{}\" aria-labelledby=\"past-title\">\
         <div class=\"title-row\"><h2 id=\"past-title\">Past activity</h2></div>\n\
         <div id=\"past-days\">\n{}</div>\n\
         <p id=\"nothing-past\" class=\"empty card\"{}>Nothing has happened here yet.</p>\n\
         <p class=\"row\"><button type=\"button\" class=\"btn\" id=\"past-older\" data-past-older=\"{}\"{}>Show older</button></p>\n\
         </section>\n",
        v.past.page,
        timeline::past_html(v.space, &v.past, now),
        if v.past.items.is_empty() { "" } else { " hidden" },
        v.past.page + 1,
        if more { "" } else { " hidden" },
    ));
    h.push_str("</main>\n");

    // Settings: access to the space, every section on one page, in this order, each read when
    // Settings is first opened (a card naming it until then).
    h.push_str("<main id=\"settings\" hidden aria-label=\"Settings\">\n");
    let mut sections = vec![
        ("space", "This space"),
        ("passkeys", "Passkeys"),
        ("proposers", "Proposer keys"),
        ("secrets", "Secrets"),
        ("grants", "Grants"),
    ];
    if v.apps {
        sections.push(("apps", "Apps"));
    }
    if v.peers {
        sections.push(("peers", "Trusted spaces"));
    }
    for (id, label) in &sections {
        h.push_str(&format!(
            "<div class=\"panel\" id=\"{id}\" data-panel=\"{id}\"><section class=\"card\"><h2>{label}</h2>\
             <p class=\"meta\">Reading&hellip;</p></section></div>\n"
        ));
    }
    h.push_str("</main>\n");
    h.push_str("<p id=\"msg\" role=\"status\"></p>\n</body>\n</html>\n");
    Reply::Html {
        body: h,
        set_cookie: None,
    }
}

/// One section the script puts in place: its HTML and how many it lists (shown beside its
/// tab in Settings).
pub fn section(html: String, count: Option<usize>) -> Reply {
    Reply::json(200, json!({"ok": true, "html": html, "count": count}))
}

/// What the trusted spaces hold ([`PEERS`]), read once the page is up: the cards of their
/// proposals that wait for this space; each space and how many of its wait (for the switcher
/// and the filters); their items of the timeline (`running`, and `past`, each item with its
/// place, `data-at`, for the script to merge by time); their runs by id (`runs`, for a run's
/// old link); their forms for New run (`forms`); their proposer keys (`proposers`: rows of
/// the one table, and a form to issue one each) and secrets (`secrets`) for Settings; and
/// Settings' Trusted spaces (`html`). A trusted space's runs only where it shares
/// `web.console.imports` with this one, as it shares them.
pub fn peers_view(peers: &[federation::PeerRead], now_ms: i64) -> Reply {
    let mut waiting = String::new();
    let mut spaces = Vec::new();
    let mut running = String::new();
    let mut past: Vec<(i64, String)> = Vec::new();
    let mut runs = serde_json::Map::new();
    let mut rows = String::new();
    let mut issue = String::new();
    let mut keys = String::new();
    for p in peers {
        let mut n = 0;
        if p.approver {
            for q in p
                .proposals
                .iter()
                .flatten()
                .take(10)
                .filter(|q| q.status == "waiting")
            {
                waiting.push_str(&peer_card(p, q, now_ms));
                n += 1;
            }
        }
        spaces.push(json!({"space": p.space, "platform": p.platform, "waiting": n}));
        let (r, mut done) = timeline::peer_items(p, now_ms);
        running.push_str(&r);
        past.append(&mut done);
        if timeline::shares_runs(p) {
            let mine: serde_json::Map<String, Value> = p
                .imports
                .iter()
                .flat_map(|s| &s.runs)
                .filter_map(|r| {
                    imports::shared::peer_run(p, &r.run, now_ms).map(|h| (r.run.clone(), json!(h)))
                })
                .collect();
            runs.insert(p.space.clone(), Value::Object(mine));
        }
        rows.push_str(&peer_proposer_rows(p, now_ms));
        issue.push_str(&peer_proposer_issue(p));
        keys.push_str(&peer_secrets_block(p, now_ms));
    }
    past.sort_by_key(|p| std::cmp::Reverse(p.0));
    Reply::json(
        200,
        json!({
            "ok": true,
            "waiting": waiting,
            "spaces": spaces,
            "running": running,
            "past": past.into_iter().map(|(_, h)| h).collect::<String>(),
            "runs": runs,
            "forms": timeline::peer_forms(peers),
            "proposers": {"rows": rows, "issue": issue},
            "secrets": keys,
            "html": peers_section(peers, now_ms),
            "count": peers.len(),
        }),
    )
}

/// Settings' This space: the executor's key, when the account was read, the stored mail
/// (counted, not listed) and what runs.
pub fn space_section(v: &SpaceView<'_>) -> String {
    let mail = match v.mail {
        (n, true) => format!("{n}+ messages"),
        (1, false) => "1 message".to_owned(),
        (n, false) => format!("{n} messages"),
    };
    format!(
        "<section class=\"card\"><p class=\"label\">This space</p><h2><code>{space}</code></h2><dl>\
         <dt>Executor key</dt><dd>{key}</dd>\
         <dt>Account read</dt><dd>{read} <span class=\"meta\">by the executor</span></dd>\
         <dt>Stored mail</dt><dd>{mail} <span class=\"meta\">counted, not listed</span></dd></dl>\
         <p class=\"meta versions\"><span>runtime <code>{runtime}</code></span> <span>console <code>{console}</code></span>{site}</p></section>\n",
        space = esc(v.space),
        key = if v.mint_key {
            "MINT_KEY is set"
        } else {
            "no MINT_KEY yet: add it to the Worker in the dashboard"
        },
        read = v
            .account_read_ms
            .map_or_else(|| "never".to_owned(), |t| times::at(t, v.now_ms)),
        runtime = esc(v.runtime),
        console = esc(v.console),
        site = v
            .site
            .map(|s| format!(" <span>site template <code>{}</code></span>", esc(s)))
            .unwrap_or_default(),
    )
}

/// Settings' Passkeys: each with when and how it was added, Remove on every one but the
/// passkey this session signed in with (and none when there is only one), and Add.
pub fn passkeys_section(passkeys: &[Stored], signed_in_with: &str, now_ms: i64) -> String {
    passkeys_section_on(passkeys, signed_in_with, &[], now_ms)
}

/// Settings' Passkeys on a console with other names (`others`: the space's console names but
/// the one signed in on, [`domains`]): as [`passkeys_section`], with each passkey's name, and
/// "Add a passkey on <name>" for each other name, whose grant is shown once in
/// `#passkey-domain-code`. Without other names, exactly [`passkeys_section`].
pub fn passkeys_section_on(
    passkeys: &[Stored],
    signed_in_with: &str,
    others: &[String],
    now_ms: i64,
) -> String {
    let named = !others.is_empty();
    let mut h = String::from(
        "<section class=\"card\"><p class=\"label\">Sign-in</p><div class=\"title-row\"><h2>Passkeys</h2>\
         <button id=\"add-passkey\" class=\"btn\" type=\"button\">Add a passkey</button></div>",
    );
    if named {
        h.push_str("<p class=\"meta\">The console also answers on ");
        for (i, n) in others.iter().enumerate() {
            if i > 0 {
                h.push(' ');
            }
            h.push_str(&format!(
                "<button type=\"button\" class=\"btn\" data-passkey-domain=\"{n}\">{KEY}Add a passkey on {n}</button>",
                n = esc(n)
            ));
        }
        h.push_str("</p><p id=\"passkey-domain-code\" class=\"meta\" hidden></p>");
    }
    h.push_str(if named {
        "<div class=\"scroll\"><table><thead><tr><th>Id</th><th>Name</th><th>Added</th><th>How</th><th><span class=\"sr\">Actions</span></th></tr></thead><tbody>"
    } else {
        "<div class=\"scroll\"><table><thead><tr><th>Id</th><th>Added</th><th>How</th><th><span class=\"sr\">Actions</span></th></tr></thead><tbody>"
    });
    for k in passkeys {
        let act = if k.credential.id == signed_in_with {
            "<span class=\"meta\">this session</span>".to_owned()
        } else if passkeys.len() > 1 {
            format!(
                "<button type=\"button\" class=\"btn\" data-passkey-remove=\"{}\">{KEY}Remove</button>",
                esc(&k.credential.id)
            )
        } else {
            String::new()
        };
        let name = if named {
            format!("<td>{}</td>", esc(&k.credential.rp_id))
        } else {
            String::new()
        };
        h.push_str(&format!(
            "<tr><td><code>{}</code></td>{name}<td>{}</td><td>{}</td><td>{act}</td></tr>",
            esc(&short(&k.credential.id)),
            times::at(k.added_ms, now_ms),
            esc(&k.how),
        ));
    }
    h.push_str("</tbody></table></div></section>\n");
    h
}

/// The executor's minted tokens: one page, newest first ([`SETTINGS_TOKENS`]). Settings no
/// longer shows them (it is about access to the space); the view still answers.
pub fn tokens_section(p: &Paged<TokenView<'_>>, now_ms: i64) -> String {
    let mut h = String::from(
        "<section class=\"card\"><p class=\"label\">Executor</p><h2>Minted tokens</h2>",
    );
    if p.items.is_empty() {
        h.push_str("<p class=\"empty\">No token minted yet.</p></section>\n");
        return h;
    }
    h.push_str(
        "<div class=\"scroll\"><table><thead><tr><th>Id</th><th>For</th>\
         <th>Proposal</th><th>Minted</th><th>Expires</th><th>Revoked</th></tr></thead><tbody>",
    );
    for t in &p.items {
        h.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(t.id),
            esc(t.purpose),
            esc(t.proposal.unwrap_or("snapshot")),
            times::at(t.minted_ms, now_ms),
            esc(t.expires_on.unwrap_or("")),
            if t.revoked { "yes" } else { "not yet" }
        ));
    }
    h.push_str("</tbody></table></div>");
    h.push_str(&pager(
        "Minted token pages",
        "data-tokens",
        p.page,
        p.pages(),
        "",
    ));
    h.push_str(&format!(
        "<p class=\"meta\">The newest {TOKENS_SHOWN} are shown, {TOKENS_PAGE} to a page.</p></section>\n"
    ));
    h
}

/// Settings' Proposer keys: one table across spaces, this space's keys first, each with
/// Revoke, and New; the trusted spaces' rows (`#proposer-rows`) and a form to issue a key on
/// each (`#proposer-issue`) are added by the script once they are read ([`peers_view`]).
pub fn proposers_section(
    space: &str,
    proposers: &[(String, Proposer)],
    propose_command: &str,
    now_ms: i64,
) -> String {
    let mut h = format!(
        "<section class=\"card\"><p class=\"label\">Proposing</p><h2>Proposer keys</h2><p>For <code>{}</code>: a key \
         can stage and propose, never approve.</p><div class=\"scroll\"><table class=\"proposers\"><thead><tr>\
         <th>Space</th><th>Key</th><th>Label</th><th>Expires</th><th><span class=\"sr\">Actions</span></th></tr></thead>\
         <tbody id=\"proposer-rows\">",
        esc(propose_command)
    );
    for (id, p) in proposers {
        h.push_str(&format!(
            "<tr data-space=\"{space}\"><td><code>{space}</code></td><td><code>{id}</code></td><td>{label}</td><td>{until}</td><td>{act}</td></tr>",
            space = esc(space),
            id = esc(id),
            label = esc(&p.label),
            until = if p.revoked {
                "revoked".to_owned()
            } else {
                format!("expires {}", times::until_in_text(p.expires_ms, now_ms))
            },
            act = if p.revoked {
                String::new()
            } else {
                format!(
                    "<button type=\"button\" class=\"btn\" data-revoke-proposer=\"{}\">Revoke</button>",
                    esc(id)
                )
            },
        ));
    }
    h.push_str(&format!(
        "</tbody></table></div><p class=\"row\"><label for=\"proposer-label\">For <code>{}</code></label>\
         <input id=\"proposer-label\" maxlength=\"60\" placeholder=\"label\"> \
         <button id=\"new-proposer\" class=\"btn\" type=\"button\">New proposer key</button></p>\
         <p><output id=\"proposer-key\"></output></p><div id=\"proposer-issue\"></div></section>\n",
        esc(space)
    ));
    h
}

/// The console's one script: every action by delegation (cards and sections arrive after the
/// first load), the trusted spaces read once the page is up and merged into the timeline, its
/// filters, Past activity's older pages and days in the viewer's zone, every `<time>` said
/// again in the viewer's zone and once a minute ([`times`]), New run, and Settings.
pub const SCRIPT: &str = r##""use strict";
const b64 = s => Uint8Array.from(atob(s.replace(/-/g, "+").replace(/_/g, "/")), c => c.charCodeAt(0));
const enc = a => btoa(String.fromCharCode(...new Uint8Array(a))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const say = t => { const m = document.getElementById("msg"); if (m) { m.textContent = t; } };
const $ = s => document.querySelector(s);
const $$ = s => document.querySelectorAll(s);
async function answer(r) {
  const j = await r.json().catch(() => ({}));
  if (!r.ok) { throw new Error(j.error || ("HTTP " + r.status)); }
  return j;
}
async function post(path, body) {
  return answer(await fetch(path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body || {}) }));
}
async function read(path) {
  return answer(await fetch(path, { headers: { accept: "application/json" } }));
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
// Times in words, in the viewer's own zone: the server wrote them in UTC.
const MIN = 60000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;
const WD = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MO = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const two = n => String(n).padStart(2, "0");
const clock = d => two(d.getHours()) + ":" + two(d.getMinutes());
const dayNo = d => Math.floor((d.getTime() - d.getTimezoneOffset() * MIN) / DAY);
const shortDay = d => WD[d.getDay()].slice(0, 3) + " " + d.getDate() + " " + MO[d.getMonth()].slice(0, 3);
const plural = (n, w) => n === 1 ? "1 " + w : n + " " + w + "s";
function words(m, now) {
  const ahead = m - now;
  if (ahead <= 0) {
    if (-ahead < MIN) { return "just now"; }
    if (-ahead < HOUR) { return Math.floor(-ahead / MIN) + " min ago"; }
  } else {
    if (ahead < MIN) { return "in under a minute"; }
    if (ahead < HOUR) { return "in " + Math.ceil(ahead / MIN) + " min"; }
    if (ahead < DAY) { return "in " + plural(Math.floor(ahead / HOUR), "hour"); }
  }
  const d = new Date(m);
  const days = dayNo(d) - dayNo(new Date(now));
  if (days === 0) { return "Today at " + clock(d); }
  if (days === -1) { return "Yesterday at " + clock(d); }
  if (days === 1) { return "Tomorrow at " + clock(d); }
  if (days >= -6 && days <= -2) { return shortDay(d) + ", " + (-days) + " days ago"; }
  if (days >= 2 && days <= 6) { return shortDay(d) + ", in " + days + " days"; }
  return d.getDate() + " " + MO[d.getMonth()].slice(0, 3) + " " + d.getFullYear();
}
function untilWords(m, now) {
  const ahead = m - now;
  const w = words(m, now);
  if (ahead >= HOUR && ahead < DAY) {
    const d = new Date(m);
    return w + ", " + (dayNo(d) === dayNo(new Date(now)) ? "today" : "tomorrow") + " at " + clock(d);
  }
  return w;
}
function clockWords(m, now) {
  const d = new Date(m);
  return m >= now && dayNo(d) === dayNo(new Date(now)) ? "around " + clock(d) : words(m, now);
}
function dayOf(key) {
  const p = key.split("-").map(Number);
  return new Date(p[0], p[1] - 1, p[2]);
}
const dayKey = d => d.getFullYear() + "-" + two(d.getMonth() + 1) + "-" + two(d.getDate());
function dayWords(key, now) {
  const d = dayOf(key);
  const n = new Date(now);
  const days = dayNo(n) - dayNo(d);
  if (days === 0) { return "Today"; }
  if (days === 1) { return "Yesterday"; }
  const name = WD[d.getDay()] + " " + d.getDate() + " " + MO[d.getMonth()] + (d.getFullYear() === n.getFullYear() ? "" : " " + d.getFullYear());
  return days > 1 ? name + " · " + days + " days ago" : name;
}
const lower = w => w.replace(/^(Today|Yesterday|Tomorrow)/, x => x.toLowerCase());
function rewrite(root) {
  const now = Date.now();
  (root || document).querySelectorAll("time[datetime]").forEach(t => {
    const at = t.getAttribute("datetime");
    const how = t.dataset.w || "";
    if (how === "day") { t.textContent = dayWords(at, now); return; }
    const m = Date.parse(at);
    if (Number.isNaN(m)) { return; }
    const w = how === "until" ? untilWords(m, now) : how === "clock" ? clockWords(m, now) : words(m, now);
    t.textContent = t.hasAttribute("data-lc") ? lower(w) : w;
  });
}
const acts = [];
const on = (sel, f) => acts.push([sel, f]);
document.addEventListener("click", ev => {
  const t = ev.target instanceof Element ? ev.target : null;
  if (!t) { return; }
  for (const [sel, f] of acts) {
    const el = t.closest(sel);
    if (el) { f(el).catch(e => say(e.message)); return; }
  }
});
const card = el => el.closest("[data-state]");
const state = (el, s) => { const c = card(el); if (c) { c.dataset.state = s; } };
const done = (el, text) => {
  const c = card(el);
  if (c) { c.dataset.state = "done"; const r = c.querySelector(".result"); if (r) { r.textContent = text; } }
  say(text);
  setTimeout(() => location.reload(), 1500);
};
const later = (text, ms) => { say(text); setTimeout(() => location.reload(), ms || 1500); };
async function inPlace(el, f) {
  state(el, "signing");
  try { await f(); } catch (e) { state(el, "waiting"); throw e; }
}
// Past activity grouped by day in the viewer's zone, newest first.
function regroup() {
  const box = $("#past-days");
  if (!box) { return; }
  const items = Array.from(box.querySelectorAll(".past-item"));
  items.sort((a, b) => Number(b.dataset.at) - Number(a.dataset.at));
  box.textContent = "";
  let day = null;
  let list = null;
  items.forEach(it => {
    const key = dayKey(new Date(Number(it.dataset.at)));
    if (key !== day) {
      day = key;
      const sec = document.createElement("section");
      sec.className = "day";
      sec.dataset.day = key;
      const h = document.createElement("h3");
      const t = document.createElement("time");
      t.setAttribute("datetime", key);
      t.dataset.w = "day";
      h.append(t);
      list = document.createElement("div");
      list.className = "stack";
      sec.append(h, list);
      box.append(sec);
    }
    list.append(it);
  });
  const none = $("#nothing-past");
  if (none) { none.hidden = items.length > 0; }
  rewrite(box);
}
// The filters: by space and by kind, over every section of Proposals.
let chosen = "";
let kind = "";
// Each item once: a past item's card inside it is not another.
const items = () => $$("#waiting-cards > [data-kind], #running-items > [data-kind], #past-days .past-item");
function filter() {
  let waiting = 0;
  items().forEach(a => {
    const keep = (!chosen || a.dataset.space === chosen) && (!kind || a.dataset.kind === kind);
    a.hidden = !keep;
    if (keep && a.closest("#waiting-cards")) { waiting += 1; }
  });
  $$("#past-days .day").forEach(d => { d.hidden = !d.querySelector(".past-item:not([hidden])"); });
  const all = $$("#waiting-cards article").length;
  const ab = $("#approve-all");
  if (ab) { ab.hidden = waitingAll().length === 0; }
  const empty = $(".approvals .filtered");
  if (empty) { empty.hidden = (!chosen && !kind) || waiting > 0 || all === 0; }
  const none = $("#nothing-waits");
  if (none) { none.hidden = all > 0; }
  const runs = $("#nothing-runs");
  if (runs) { runs.hidden = !!$("#running-items > [data-kind]:not([hidden])"); }
  const past = $("#nothing-past");
  if (past) { past.hidden = !!$("#past-days .past-item:not([hidden])"); }
  const counts = new Map();
  let total = 0;
  items().forEach(a => {
    if (kind && a.dataset.kind !== kind) { return; }
    counts.set(a.dataset.space, (counts.get(a.dataset.space) || 0) + 1);
    total += 1;
  });
  $$("[data-filter-space]").forEach(b => {
    const s = b.dataset.filterSpace;
    b.setAttribute("aria-pressed", String(s === chosen));
    const n = b.querySelector(".n");
    if (n) { n.textContent = String(s ? (counts.get(s) || 0) : total); }
  });
  $$("[data-filter-kind]").forEach(b => b.setAttribute("aria-pressed", String(b.dataset.filterKind === kind)));
}
function summary() {
  const b = $(".switcher [aria-pressed=\"true\"]");
  const name = $(".switcher summary .sw-name");
  const n = $(".switcher summary .sw-n");
  if (b && name && n) { name.textContent = b.querySelector(".sw-name").textContent; n.textContent = b.querySelector(".sw-n").textContent; }
}
function pick(space) {
  chosen = space;
  $$(".switcher [data-space]").forEach(b => b.setAttribute("aria-pressed", String(b.dataset.space === space)));
  summary();
  filter();
  const d = $(".switcher");
  if (d) { d.open = false; }
}
function addSpace(s) {
  const ul = $(".switcher ul");
  if (ul) {
    const b = document.createElement("button");
    b.type = "button";
    b.dataset.space = s.space;
    b.setAttribute("aria-pressed", "false");
    const dot = document.createElement("span");
    dot.className = "sw-dot accent";
    dot.setAttribute("aria-hidden", "true");
    const name = document.createElement("span");
    name.className = "sw-name";
    name.textContent = s.space;
    const n = document.createElement("span");
    n.className = "sw-n";
    n.textContent = s.waiting + " waiting";
    b.append(dot, name, n);
    const li = document.createElement("li");
    li.append(b);
    ul.append(li);
  }
  const chips = $("#filters .chips");
  if (chips && !chips.querySelector("[data-filter-space=\"" + CSS.escape(s.space) + "\"]")) {
    const c = document.createElement("button");
    c.type = "button";
    c.className = "chip-btn";
    c.dataset.filterSpace = s.space;
    c.setAttribute("aria-pressed", "false");
    const n = document.createElement("span");
    n.className = "n";
    c.append(s.space + " ", n);
    chips.append(c);
  }
}
// New run: one form at a time, of the kind and space chosen.
function choose() {
  const k = $("#new-kind");
  const s = $("#new-space");
  if (!k || !s) { return; }
  let shown = 0;
  $$("#new-run-forms .new-form").forEach(f => {
    const keep = f.dataset.newKind === k.value && f.dataset.newSpace === s.value;
    f.hidden = !keep;
    if (keep) { shown += 1; }
  });
  const none = $("#new-run-none");
  if (none) {
    none.hidden = shown > 0;
    none.textContent = "Nothing of that kind can start in " + s.value + ".";
  }
}
function addForms(html) {
  const box = $("#new-run-forms");
  const s = $("#new-space");
  if (!box || !s || !html) { return; }
  box.insertAdjacentHTML("beforeend", html);
  box.querySelectorAll(".new-form").forEach(f => {
    const v = f.dataset.newSpace;
    if (!Array.from(s.options).some(o => o.value === v)) { const o = document.createElement("option"); o.value = v; o.textContent = v; s.append(o); }
  });
  choose();
}
document.addEventListener("change", ev => {
  if (ev.target instanceof Element && ev.target.closest("#new-kind, #new-space")) { choose(); }
});
let peers = null;
function readPeers() {
  if (!peers) {
    const status = $("#peers-status");
    peers = read("/_pigeon/console/view/peers").then(j => {
      const box = $("#waiting-cards");
      if (box && j.waiting) { box.insertAdjacentHTML("beforeend", j.waiting); }
      const running = $("#running-items");
      if (running && j.running) { running.insertAdjacentHTML("beforeend", j.running); }
      const past = $("#past-days");
      if (past && j.past) { past.insertAdjacentHTML("beforeend", j.past); regroup(); }
      addForms(j.forms);
      (j.spaces || []).forEach(addSpace);
      const all = String($$("#waiting-cards article").length);
      $$(".switcher [data-space=\"\"] .sw-n").forEach(n => { n.textContent = all; });
      summary();
      filter();
      rewrite();
      if (status) { status.hidden = true; }
      return j;
    });
    peers.catch(e => { if (status) { status.textContent = "The trusted spaces were not read: " + e.message; } });
  }
  return peers;
}
const peersRead = () => document.body.dataset.peers === "true" ? readPeers().catch(() => null) : Promise.resolve(null);
on("[data-past-older]", async el => {
  const n = Number(el.dataset.pastOlder);
  el.disabled = true;
  try {
    const j = await read("/_pigeon/console/view/past?page=" + (n + 1));
    $("#past-days").insertAdjacentHTML("beforeend", j.html);
    regroup();
    filter();
    el.dataset.pastOlder = String(n + 1);
    el.hidden = !j.more;
  } finally { el.disabled = false; }
});
on("[data-filter-space]", async el => pick(el.dataset.filterSpace));
on("[data-filter-kind]", async el => { kind = el.dataset.filterKind; filter(); });
// A run's whole view, read when its details are opened.
document.addEventListener("toggle", ev => {
  const d = ev.target;
  if (!(d instanceof HTMLDetailsElement) || !d.open || d.dataset.read) { return; }
  const run = d.dataset.runMore || d.dataset.copyMore;
  if (!run) { return; }
  d.dataset.read = "1";
  const path = d.dataset.runMore ? "/_pigeon/console/view/run?run=" : "/_pigeon/console/view/import?run=";
  const body = d.querySelector(".more-body");
  read(path + encodeURIComponent(run)).then(j => { body.innerHTML = j.html; rewrite(body); })
    .catch(e => { delete d.dataset.read; body.textContent = e.message; });
}, true);
const started = new Set();
async function section(tab, query) {
  const panel = $("[data-panel=\"" + tab + "\"]");
  if (!panel) { return; }
  const j = tab === "peers" ? await readPeers() : await read("/_pigeon/console/view/" + tab + (query || ""));
  panel.innerHTML = j.html;
  const h2 = panel.querySelector("h2");
  if (h2 && j.count !== null && j.count !== undefined) {
    const n = document.createElement("span");
    n.className = "n";
    n.textContent = String(j.count);
    h2.append(" ", n);
  }
  // The trusted spaces' keys and secrets join this space's, in one place each.
  if (tab === "proposers" || tab === "secrets") {
    const p = await peersRead();
    if (p && tab === "proposers") {
      const rows = panel.querySelector("#proposer-rows");
      if (rows && p.proposers) { rows.insertAdjacentHTML("beforeend", p.proposers.rows || ""); }
      const issue = panel.querySelector("#proposer-issue");
      if (issue && p.proposers) { issue.innerHTML = p.proposers.issue || ""; }
    }
    if (p && tab === "secrets" && p.secrets) { panel.querySelector("section").insertAdjacentHTML("beforeend", p.secrets); }
  }
  rewrite(panel);
  if (location.hash === "#settings/" + tab) { panel.scrollIntoView(); }
}
const dec = s => { try { return decodeURIComponent(s); } catch (e) { return s; } };
// An old link to a run (`#hydrations/<run>`, `#hydrations/@<space>/<run>`, `#imports/<run>`)
// opens Proposals and that run: on the timeline when it is there, else read on its own.
function runAt() {
  const h = location.hash;
  const imp = h.startsWith("#imports/");
  if (!imp && !h.startsWith("#hydrations/")) { return null; }
  const parts = h.split("/").slice(1).map(dec);
  if (parts[0] && parts[0].startsWith("@")) { return { space: parts[0].slice(1), run: parts[1] || "", copy: false }; }
  return { space: "", run: parts[0] || "", copy: imp };
}
// Exports (`#exports`, `#exports/<run>`): the runs, or one, read on their own into the run box.
async function exportsFocus(box) {
  const h = location.hash;
  if (h !== "#exports" && !h.startsWith("#exports/")) { return false; }
  const run = dec(h.slice("#exports/".length));
  const j = await read(run ? "/_pigeon/console/view/export?run=" + encodeURIComponent(run) : "/_pigeon/console/view/exports");
  if (location.hash !== h) { return true; }
  box.innerHTML = "<p><a href=\"#\">&larr; Close</a></p>" + j.html;
  box.hidden = false;
  rewrite(box);
  box.scrollIntoView();
  return true;
}
// Dehydrate (`#dehydrate`, `#dehydrate/<run>`): the runs, or one, read on their own into the run box.
async function dehydrateFocus(box) {
  const h = location.hash;
  if (h !== "#dehydrate" && !h.startsWith("#dehydrate/")) { return false; }
  const run = dec(h.slice("#dehydrate/".length));
  const j = await read(run ? "/_pigeon/console/view/dehydrate?run=" + encodeURIComponent(run) : "/_pigeon/console/view/dehydrates");
  if (location.hash !== h) { return true; }
  box.innerHTML = "<p><a href=\"#\">&larr; Close</a></p>" + j.html;
  box.hidden = false;
  rewrite(box);
  box.scrollIntoView();
  return true;
}
// Transcodes (`#transcodes`, `#transcodes/<run>`): the runs, or one, read on their own into the run box.
async function transcodesFocus(box) {
  const h = location.hash;
  if (h !== "#transcodes" && !h.startsWith("#transcodes/")) { return false; }
  const run = dec(h.slice("#transcodes/".length));
  const j = await read(run ? "/_pigeon/console/view/transcode?run=" + encodeURIComponent(run) : "/_pigeon/console/view/transcodes");
  if (location.hash !== h) { return true; }
  box.innerHTML = "<p><a href=\"#\">&larr; Close</a></p>" + j.html;
  box.hidden = false;
  rewrite(box);
  box.scrollIntoView();
  return true;
}
async function focus() {
  const at = runAt();
  const box = $("#run-focus");
  if (!box) { return; }
  if (await exportsFocus(box)) { return; }
  if (await dehydrateFocus(box)) { return; }
  if (await transcodesFocus(box)) { return; }
  if (!at || !at.run) { box.hidden = true; box.textContent = ""; return; }
  if (at.space) { await peersRead(); }
  const sel = "#approvals [data-run=\"" + CSS.escape(at.run) + "\"]" + (at.space ? "[data-space=\"" + CSS.escape(at.space) + "\"]" : "");
  const el = Array.from($$(sel)).find(x => !box.contains(x));
  if (el) {
    box.hidden = true;
    if (el instanceof HTMLDetailsElement) { el.open = true; }
    el.scrollIntoView();
    return;
  }
  const shown = location.hash;
  let html = "";
  if (at.space) {
    const j = await peersRead();
    const theirs = j && j.runs && j.runs[at.space];
    html = theirs && Object.prototype.hasOwnProperty.call(theirs, at.run) ? theirs[at.run] : "";
    if (!html) { html = "<section class=\"card\"><p class=\"empty\"></p></section>"; }
  } else {
    const j = await read((at.copy ? "/_pigeon/console/view/import?run=" : "/_pigeon/console/view/run?run=") + encodeURIComponent(at.run));
    html = j.html;
  }
  if (location.hash !== shown) { return; }
  box.innerHTML = "<p><a href=\"#\">&larr; Close</a></p>" + html;
  const empty = box.querySelector(".empty");
  if (empty) { empty.textContent = "Run " + at.run + " is not among the latest runs " + at.space + " shares."; }
  box.hidden = false;
  rewrite(box);
  box.scrollIntoView();
}
function route() {
  const h = location.hash;
  const open = h === "#settings" || h.startsWith("#settings/");
  const approvals = $("#approvals");
  const settings = $("#settings");
  if (!approvals || !settings) { return; }
  approvals.hidden = open;
  settings.hidden = !open;
  [["#view-proposals", !open], ["#view-settings", open]].forEach(([id, on]) => { const a = $(id); if (a) { a.setAttribute("aria-current", on ? "page" : "false"); } });
  if (!open) { focus().catch(e => say(e.message)); return; }
  $$("[data-panel]").forEach(p => {
    const tab = p.dataset.panel;
    if (started.has(tab)) { return; }
    started.add(tab);
    section(tab).catch(e => { started.delete(tab); const c = p.querySelector(".meta"); if (c) { c.textContent = e.message; } });
  });
  const want = $("[data-panel=\"" + (h.split("/")[1] || "") + "\"]");
  if (want) { want.scrollIntoView(); }
}
on("[data-approve]", el => inPlace(el, async () => {
  const id = el.dataset.approve;
  const o = await post("/_pigeon/console/approve/begin", { id });
  const c = await navigator.credentials.get(getOptions(o));
  const r = await post("/_pigeon/console/approve/finish", { id, assertion: assertion(c) });
  done(el, "Proposal " + id + ": " + ((r.run && r.run.status) || "approved") + (r.run && r.run.reason ? " - " + r.run.reason : ""));
}));
const remote = el => ({ platform: el.dataset.platform, space: el.dataset.space, id: el.dataset.id, digest: el.dataset.digest, kind: el.dataset.kind });
on("[data-remote-approve]", el => inPlace(el, async () => {
  const t = remote(el);
  const o = await post("/_pigeon/console/remote/begin", t);
  const c = await navigator.credentials.get(getOptions(o));
  const r = await post("/_pigeon/console/remote/finish", Object.assign({ assertion: assertion(c) }, t));
  done(el, "Proposal " + t.id + " on " + t.platform + ": " + (r.status || "sent"));
}));
// Approve all (0.21.1): the cards that wait, listed to confirm, then one passkey for exactly
// that list; each is approved as if alone, or skipped with why.
function waitingAll() {
  const out = [];
  $$("#waiting-cards article[data-state=\"waiting\"]").forEach(c => {
    const local = c.querySelector("[data-approve]");
    const theirs = c.querySelector("[data-remote-approve]");
    const item = local ? { space: c.dataset.space, id: local.dataset.approve, digest: local.dataset.digest || "" } : theirs ? remote(theirs) : null;
    if (!item) { return; }
    const meta = c.querySelector(".meta");
    const exp = meta ? (meta.textContent.match(/expires ([^.;]+)/) || [])[1] : "";
    const tag = c.querySelector(".head .tag:last-of-type");
    out.push({ card: c, item, words: item.space + (item.platform ? " on " + item.platform : "") + ": proposal " + item.id + (tag && item.kind === "write" ? " (" + tag.textContent + ")" : "") + ", " + item.digest.slice(0, 12) + (exp ? ", expires " + exp.trim() : "") });
  });
  return out;
}
on("#approve-all", async el => {
  const all = waitingAll();
  if (!all.length) { say("Nothing waits."); return; }
  const list = all.map(a => "- " + a.words).join("\n");
  if (!window.confirm("Approve these " + all.length + " proposal(s) with one passkey?\n\n" + list + "\n\nEach is checked again as it is approved: one that changed, expired or was decided meanwhile is skipped.")) { return; }
  el.disabled = true;
  all.forEach(a => { a.card.dataset.state = "signing"; });
  try {
    const o = await post("/_pigeon/console/approve-all/begin", { items: all.map(a => a.item) });
    const c = await navigator.credentials.get(getOptions(o.options));
    const r = await post("/_pigeon/console/approve-all/finish", { batch: o.batch, assertion: assertion(c) });
    const n = r.results.filter(x => x.outcome === "approved").length;
    const not = r.results.filter(x => x.outcome !== "approved").map(x => x.id + " " + x.outcome + (x.reason ? ": " + x.reason : ""));
    later("Approved " + n + " of " + r.results.length + (not.length ? ". " + not.join("; ") : "."), not.length ? 8000 : 2500);
  } catch (e) {
    all.forEach(a => { a.card.dataset.state = "waiting"; });
    el.disabled = false;
    throw e;
  }
});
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
  later("Proposer key " + (r.id || "") + " for " + el.dataset.space + " on " + el.dataset.platform + ": " + (r.status || "added"));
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
on("[data-passkey-domain]", async el => {
  const rp_id = el.dataset.passkeyDomain;
  const o = await post("/_pigeon/console/passkeys/domain/begin", { rp_id });
  say("Approve a passkey on " + rp_id + " with one you have here.");
  const a = await navigator.credentials.get(getOptions(o));
  const r = await post("/_pigeon/console/passkeys/domain/finish", { rp_id, assertion: assertion(a) });
  const p = $("#passkey-domain-code");
  p.textContent = "Within 5 minutes, open " + r.url + ", choose Have an enrolment code? and enter " + r.code + ". It is shown once.";
  p.hidden = false;
});
on("[data-passkey-remove]", async el => {
  const id = el.dataset.passkeyRemove;
  const o = await post("/_pigeon/console/passkeys/remove/begin", { id });
  say("Confirm with a passkey you keep.");
  const a = await navigator.credentials.get(getOptions(o));
  await post("/_pigeon/console/passkeys/remove/finish", { id, assertion: assertion(a) });
  location.reload();
});
on("#new-proposer", async () => {
  const label = document.getElementById("proposer-label").value;
  const r = await post("/_pigeon/console/proposers", { label });
  document.getElementById("proposer-key").textContent = "Shown once: " + r.key;
});
on("[data-revoke-proposer]", async el => { await post("/_pigeon/console/proposers/revoke", { id: el.dataset.revokeProposer }); location.reload(); });
const sha = async v => enc(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(v.trim())));
on("[data-secret-set]", async el => {
  const row = el.closest("[data-slot]");
  const input = row.querySelector("input");
  const value = input.value;
  if (!value.trim()) { throw new Error("Enter the value first."); }
  const t = { capability: row.dataset.capability, slot: row.dataset.slot };
  const o = await post("/_pigeon/console/secrets/begin", Object.assign({ hash: await sha(value) }, t));
  const c = await navigator.credentials.get(getOptions(o));
  const r = await post("/_pigeon/console/secrets/finish", Object.assign({ value, assertion: assertion(c) }, t));
  input.value = "";
  later(t.slot + ": " + (r.status || "set"));
});
on("[data-secret-approve]", async el => {
  const id = el.dataset.secretApprove;
  const o = await post("/_pigeon/console/secrets/approve/begin", { id });
  const c = await navigator.credentials.get(getOptions(o));
  await post("/_pigeon/console/secrets/approve/finish", { id, assertion: assertion(c) });
  later("Approved: the command line sends the value now.");
});
on("[data-secret-clear]", async el => {
  const row = el.closest("[data-slot]");
  await post("/_pigeon/console/secrets/clear", { capability: row.dataset.capability, slot: row.dataset.slot });
  location.reload();
});
const remoteSlot = el => ({ platform: el.dataset.platform, space: el.dataset.space, capability: el.dataset.capability, slot: el.dataset.slot });
on("[data-remote-secret-approve]", async el => {
  const t = Object.assign(remoteSlot(el), { id: el.dataset.id, hash: el.dataset.hash });
  const o = await post("/_pigeon/console/remote/secret/begin", t);
  const c = await navigator.credentials.get(getOptions(o));
  const r = await post("/_pigeon/console/remote/secret/finish", Object.assign({ assertion: assertion(c) }, t));
  later(t.slot + " on " + t.space + ": " + (r.status || "approved") + "; the command line sends the value now.");
});
on("[data-remote-secret-clear]", async el => { await post("/_pigeon/console/remote/secret/clear", remoteSlot(el)); location.reload(); });
let checked = null;
function startForm() {
  const f = $("#run-start");
  const v = n => f.querySelector("[name=\"" + n + "\"]");
  const num = n => { const x = v(n).value.trim(); return x === "" ? null : Number(x); };
  return { account: v("account").value.trim(), endpoint: v("endpoint").value.trim(), region: v("region").value.trim(),
    bucket: v("bucket").value.trim(), prefix: v("prefix").value, dry_run: v("dry_run").checked, max_minutes: num("max_minutes"),
    skip_over_mib: num("skip_over_mib"), max_depth: num("max_depth"), max_entries: num("max_entries"), reason: v("reason").value.trim(),
    ...(num("shards") === null ? {} : { shards: num("shards") }), ...(v("scan") && v("scan").checked ? { scan: true } : {}),
    ...(v("imported") && v("imported").value ? { imported: v("imported").value } : {}) };
}
document.addEventListener("input", ev => {
  if (ev.target instanceof Element && ev.target.closest("#run-start")) { checked = null; const b = $("#run-propose"); if (b) { b.disabled = true; } }
});
on("#run-check", async () => {
  const r = await post("/_pigeon/console/runs/check", startForm());
  $("#run-checked").innerHTML = r.html;
  rewrite($("#run-checked"));
  checked = r.subject;
  $("#run-propose").disabled = false;
});
on("#run-propose", async () => {
  if (!checked) { throw new Error("Check it first."); }
  const r = await post("/_pigeon/console/proposals/write", { subject: checked, reason: startForm().reason || "hydrate from a bucket" });
  checked = null;
  $("#run-propose").disabled = true;
  later("Proposal " + r.id + " waits for your passkey under Waiting for you.", 2500);
});
on("[data-run-stop]", async el => {
  const r = await post("/_pigeon/console/runs/stop", { run: el.dataset.runStop });
  later("Run " + r.run + ": " + r.status);
});
on("[data-run-halt]", async el => {
  const run = el.dataset.runHalt;
  if (el.hasAttribute("data-stop-first")) { await post("/_pigeon/console/runs/stop", { run }); }
  const r = await post("/_pigeon/console/runs/halt", { run });
  later("Run " + r.run + ": stopped now, without the objects in hand");
});
on("[data-run-abandon]", async el => {
  const r = await post("/_pigeon/console/runs/abandon", { run: el.dataset.runAbandon });
  later("Run " + r.run + ": " + r.status);
});
on("[data-run-retry]", async el => {
  const r = await post("/_pigeon/console/runs/retry", { run: el.dataset.runRetry });
  const all = (r.proposals || []).slice();
  for (let part = 2; part <= (r.parts || 1); part++) {
    const next = await post("/_pigeon/console/runs/retry", { run: el.dataset.runRetry, part });
    all.push(...(next.proposals || []));
  }
  const ids = all.map(p => p.id + " (" + p.run + ", " + p.keys + " keys)").join(", ");
  say("Proposed " + ids + (r.complete === false ? ": only the failures the run listed" : "") + ": approve with your passkey under Waiting for you.");
  setTimeout(() => { location.hash = "#"; location.reload(); }, 2500);
});
on("[data-run-restart]", async el => {
  const r = await post("/_pigeon/console/runs/restart", { run: el.dataset.runRestart });
  say("Proposal " + r.id + " continues run " + el.dataset.runRestart + " as " + r.run + ": approve it with your passkey under Waiting for you.");
  setTimeout(() => { location.hash = "#"; location.reload(); }, 1500);
});
const remoteRun = el => ({ platform: el.dataset.platform, space: el.dataset.space, run: el.dataset.run });
on("[data-remote-run-stop]", async el => {
  const r = await post("/_pigeon/console/remote/run/stop", remoteRun(el));
  later("Run " + el.dataset.run + " on " + el.dataset.space + ": " + (r.status || "stopping"));
});
on("[data-remote-run-halt]", async el => {
  if (el.hasAttribute("data-stop-first")) { await post("/_pigeon/console/remote/run/stop", remoteRun(el)); }
  await post("/_pigeon/console/remote/run/halt", remoteRun(el));
  later("Run " + el.dataset.run + " on " + el.dataset.space + ": stopped now, without the objects in hand");
});
on("[data-remote-run-abandon]", async el => {
  const r = await post("/_pigeon/console/remote/run/abandon", remoteRun(el));
  later("Run " + el.dataset.run + " on " + el.dataset.space + ": " + (r.status || "abandoned"));
});
on("[data-remote-run-restart]", async el => {
  const r = await post("/_pigeon/console/remote/run/restart", remoteRun(el));
  later("Proposal " + r.id + " on " + el.dataset.space + " continues run " + el.dataset.run + " as " + r.run + ": approve it with your passkey under Waiting for you.", 2500);
});
function remoteStart(el) {
  const box = el.closest("[data-space]");
  const v = n => box.querySelector("[name=\"" + n + "\"]");
  const num = n => { const x = v(n).value.trim(); return x === "" ? null : Number(x); };
  const form = { account: v("account").value.trim(), endpoint: v("endpoint").value.trim(), region: v("region").value.trim(),
    bucket: v("bucket").value.trim(), prefix: v("prefix").value, dry_run: v("dry_run").checked, max_minutes: num("max_minutes"),
    skip_over_mib: num("skip_over_mib"), max_depth: num("max_depth"), max_entries: num("max_entries"), reason: v("reason").value.trim(),
    ...(num("shards") === null ? {} : { shards: num("shards") }), ...(v("scan") && v("scan").checked ? { scan: true } : {}),
    ...(v("imported") && v("imported").value ? { imported: v("imported").value } : {}) };
  return { box, body: { platform: box.dataset.platform, space: box.dataset.space, form } };
}
document.addEventListener("input", ev => {
  const box = ev.target instanceof Element ? ev.target.closest(".peer-run-start") : null;
  if (box) { const b = box.querySelector("[data-remote-run-start]"); if (b) { b.disabled = true; } }
});
on("[data-remote-run-check]", async el => {
  const { box, body } = remoteStart(el);
  const r = await post("/_pigeon/console/remote/run/check", body);
  const out = box.querySelector("[data-remote-run-checked]");
  out.innerHTML = r.html;
  rewrite(out);
  box.querySelector("[data-remote-run-start]").disabled = false;
});
on("[data-remote-run-start]", async el => {
  const { box, body } = remoteStart(el);
  const r = await post("/_pigeon/console/remote/run/start", body);
  el.disabled = true;
  const p = document.createElement("p");
  p.textContent = "Proposal " + r.id + " on " + body.space + " waits for your passkey under Waiting for you.";
  box.querySelector("[data-remote-run-checked]").append(p);
  later(p.textContent, 2500);
});
let copyChecked = null;
function copyForm() {
  const f = $("#copy-start");
  const v = n => f.querySelector("[name=\"" + n + "\"]");
  const m = v("max_minutes").value.trim();
  return { prefix: v("prefix").value, max_minutes: m === "" ? null : Number(m), reason: v("reason").value.trim() };
}
document.addEventListener("input", ev => {
  if (ev.target instanceof Element && ev.target.closest("#copy-start")) { copyChecked = null; const b = $("#copy-propose"); if (b) { b.disabled = true; } }
});
on("#copy-check", async () => {
  const r = await post("/_pigeon/console/imports/check", copyForm());
  $("#copy-checked").innerHTML = r.html;
  copyChecked = r.subject;
  $("#copy-propose").disabled = false;
});
on("#copy-propose", async () => {
  if (!copyChecked) { throw new Error("Check it first."); }
  const r = await post("/_pigeon/console/proposals/write", { subject: copyChecked, reason: copyForm().reason || "copy a bucket into R2" });
  copyChecked = null;
  $("#copy-propose").disabled = true;
  later("Proposal " + r.id + " waits for your passkey under Waiting for you.", 2500);
});
on("[data-copy-retry]", async el => {
  const run = el.getAttribute("data-copy-retry");
  const r = await post("/_pigeon/console/imports/retry", { run });
  say("Proposal " + r.id + " retries run " + run + " into its bucket as " + r.run + ": approve it with your passkey under Waiting for you.");
  setTimeout(() => { location.hash = "#imports"; location.reload(); }, 1500);
});
for (const [what, path] of [["stop", "stop"], ["resume", "resume"], ["abandon", "abandon"], ["compare", "compare"]]) {
  on("[data-copy-" + what + "]", async el => {
    const r = await post("/_pigeon/console/imports/" + path, { run: el.getAttribute("data-copy-" + what) });
    later("Import " + r.run + ": " + what + " asked");
  });
}
on("[data-export-stop]", async el => {
  const r = await post("/_pigeon/console/exports/stop", { run: el.getAttribute("data-export-stop") });
  later("Export " + r.run + ": stop asked");
});
on("[data-export-resume]", async el => {
  const r = await post("/_pigeon/console/exports/resume", { run: el.getAttribute("data-export-resume") });
  later("Proposal " + r.id + " (run " + r.run + ") waits for your passkey under Waiting for you.", 2500);
});
on("[data-transcode-stop]", async el => {
  const r = await post("/_pigeon/console/transcodes/stop", { run: el.getAttribute("data-transcode-stop") });
  later("Transcode " + r.run + ": stop asked");
});
on("[data-transcode-resume]", async el => {
  const r = await post("/_pigeon/console/transcodes/resume", { run: el.getAttribute("data-transcode-resume") });
  later("Proposal " + r.id + " (run " + r.run + ") waits for your passkey under Waiting for you.", 2500);
});
on("[data-dehydrate-stop]", async el => {
  const r = await post("/_pigeon/console/dehydrate/stop", { run: el.getAttribute("data-dehydrate-stop") });
  later("Dehydrate " + r.run + ": stop asked");
});
on("[data-dehydrate-resume]", async el => {
  const r = await post("/_pigeon/console/dehydrate/resume", { run: el.getAttribute("data-dehydrate-resume") });
  later("Proposal " + r.id + " (run " + r.run + ") waits for your passkey under Waiting for you.", 2500);
});
on("[data-dehydrate-restore]", async el => {
  const r = await post("/_pigeon/console/dehydrate/restore", { run: el.getAttribute("data-dehydrate-restore") });
  later((r.proposals || []).length + " hydrate run(s) wait for your passkey under Waiting for you.", 2500);
});
on("[data-dehydrate-propose]", async el => {
  const f = el.closest("form");
  const n = name => f.querySelector("[name=\"" + name + "\"]");
  const num = name => { const v = n(name).value; return v ? Number(v) : null; };
  const r = await post("/_pigeon/console/dehydrate/start", { mode: n("mode").value, dry_run: n("dry_run").checked, shards: num("shards"), max_minutes: num("max_minutes") });
  later("Proposal " + r.id + " (run " + r.run + ") waits for your passkey under Waiting for you.", 2500);
});
on("[data-stop]", async el => { await post("/_pigeon/console/proposals/stop", { id: el.dataset.stop, reason: "stopped from the console" }); location.reload(); });
on("[data-read-revoke]", async el => { await post("/_pigeon/console/buckets/revoke", { grant: el.dataset.readRevoke }); location.reload(); });
on("[data-app-revoke]", async el => { await post("/_pigeon/console/apps/revoke", { id: el.dataset.appRevoke }); location.reload(); });
on("[data-grant-revoke]", async el => { await post("/_pigeon/console/grants/revoke", { id: el.dataset.grantRevoke }); location.reload(); });
let grantAsked = null;
on("#grant-review", async () => {
  const asked = JSON.parse(document.getElementById("grant-text").value);
  const o = await post("/_pigeon/console/grants/begin", asked);
  grantAsked = { grant: o.grant, keys: o.keys, options: o.options };
  const ul = document.getElementById("grant-lines");
  ul.textContent = "";
  (o.lines || []).forEach(l => { const li = document.createElement("li"); li.textContent = l; ul.appendChild(li); });
  document.getElementById("grant-card").hidden = false;
});
on("#grant-approve", async () => {
  if (!grantAsked) { throw new Error("Review the grant first."); }
  const c = await navigator.credentials.get(getOptions(grantAsked.options));
  const r = await post("/_pigeon/console/grants/finish", { grant: grantAsked.grant, keys: grantAsked.keys, assertion: assertion(c) });
  grantAsked = null;
  later("Grant " + (r.id || "") + ": kept");
});
on("#signout", async () => { const r = await post("/_pigeon/console/signout"); const g = r && r.gate; location.assign(typeof g === "string" && g.startsWith("/_pigeon/") ? g : "/_pigeon/gate/"); });
window.addEventListener("hashchange", route);
document.addEventListener("DOMContentLoaded", () => {
  const f = $("#filters");
  if (f) { f.hidden = false; }
  const c = $("#new-run .choose");
  if (c) { c.hidden = false; }
  choose();
  regroup();
  filter();
  rewrite();
  setInterval(() => rewrite(), MIN);
  route();
  if (document.body.dataset.peers === "true") { readPeers().catch(() => {}); }
});
"##;

/// The console's one style sheet: the platform's look (`web::look`), then the page's own rules.
pub const STYLE: &str = concat!(
    pigeon_web::look_css!(),
    r##":root{--page:1076px}
:root{--bad:#B3261E;--info:#2F63A8}
@media (prefers-color-scheme:dark){:root{--bad:#F2867B;--info:#7FA8E6}}
.top{border-bottom:1px solid var(--line);background:var(--raised)}
.bar{max-width:var(--page);margin-inline:auto;padding:12px 20px;display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:12px}
.wm{white-space:nowrap}
.views{display:flex;align-items:center;gap:4px;margin-left:12px}.views a{display:inline-flex;align-items:center;min-height:36px;padding:0 10px;border-radius:var(--radius);color:var(--fg-2);font-weight:500;text-decoration:none}
.views a:hover{background:var(--hover);color:var(--fg)}.views a[aria-current="page"]{background:var(--accent-soft);color:var(--accent);font-weight:600}.views .sep{width:1px;height:16px;background:var(--line-strong)}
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
main{max-width:var(--page);margin-inline:auto;padding:32px 20px 48px;display:grid;gap:48px}
#settings{gap:24px}
.panel{scroll-margin-top:16px}.panel h2 .n{font-size:12px;font-weight:400;color:var(--muted)}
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
.right>.btn{display:inline-flex;align-items:center;gap:8px;min-height:40px;text-decoration:none}.btn-quiet{border-color:transparent;background:transparent;color:var(--muted)}
.title-row{display:flex;flex-wrap:wrap;align-items:baseline;justify-content:space-between;gap:8px}.title-row .btn{align-self:center}
.pager{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:12px}.pager .btn:disabled{opacity:.45;cursor:default}
[hidden]{display:none!important}.frame:empty{display:none}
.skeleton{display:grid;gap:10px;padding:16px 20px;background:var(--raised)}.skeleton span{display:block;height:12px;width:40%;border-radius:3px;background:var(--hover)}.skeleton span+span{width:70%;height:10px}
.panel>.card{display:grid;gap:10px}.panel .card p,.panel .card h2{margin:0}
.panel ul{margin:0;padding-left:18px}
.panel ul:empty,.panel p:has(> output:empty){display:none}
.peer-block{display:grid;gap:6px;padding-top:10px;border-top:1px solid var(--line)}.peer-block h3{margin:0;font-size:13px}
.consent{max-width:520px;display:grid;gap:14px;margin-inline:auto}.consent p,.consent ul{margin:0}.consent li+li{margin-top:4px}
.drawn .label{margin:0}.drawn .block{min-width:0;overflow-x:auto}.drawn .list{list-style:none;padding:0;display:grid;gap:6px}.drawn .list-detail,.drawn .stat-label,.drawn .status-label{font-size:12px;color:var(--muted)}
.drawn .stat,.drawn .list li{display:grid;gap:2px}.drawn .stat-value{overflow-wrap:anywhere}
.state-ok{color:var(--green)}.state-warn{color:var(--orange)}.state-bad{color:var(--bad)}.state-info{color:var(--info)}.muted,.state-neutral{color:var(--muted)}
.filters{display:flex;flex-wrap:wrap;gap:8px 16px;align-items:center}.chips{display:flex;flex-wrap:wrap;gap:6px}
.chip-btn{display:inline-flex;align-items:center;gap:6px;min-height:32px;padding:0 12px;border-radius:999px;border:1px solid var(--line-strong);background:var(--card);color:var(--fg-2);font:inherit;cursor:pointer}
.chip-btn[aria-pressed="true"]{background:var(--accent-soft);border-color:var(--accent-line);color:var(--accent);font-weight:600}.chip-btn .n{font-size:11px;font-weight:400;color:var(--muted)}
.run{display:grid;gap:12px;min-width:0}.run .head{display:flex;flex-wrap:wrap;align-items:center;gap:8px}.run .head>.tag:last-child{margin-left:auto}
.figures{display:grid;grid-template-columns:repeat(auto-fit,minmax(180px,1fr));gap:10px}
.figure{display:grid;gap:2px;align-content:start;padding:12px;border:1px solid var(--line);border-radius:var(--radius);background:var(--raised)}.figure p{margin:0}
.figure .big{font:600 22px/1.2 var(--font);letter-spacing:-.01em}.figure.hot{border-color:var(--orange)}.figure.hot .big,.found .hot,.found .hot b{color:var(--orange)}
.run h4,.item-body h4{margin:0;font-size:12px;font-weight:600}
.found{margin:0;padding:0;list-style:none;display:flex;flex-wrap:wrap;gap:4px 16px;font-size:12px;color:var(--fg-2)}.found b{color:var(--fg);font-weight:600}
.shards summary,.more summary{cursor:pointer;color:var(--fg-2);font-size:12px}.more-body{display:grid;gap:12px;margin-top:8px}
.sheet{display:grid;gap:12px}.sheet>summary{list-style:none;justify-self:start;display:inline-flex;align-items:center;min-height:36px;cursor:pointer}.sheet>summary::-webkit-details-marker{display:none}
.sheet-body,.focus,.day{display:grid;gap:12px}.day{gap:8px}.day h3{margin:0;font-size:12px;font-weight:600;color:var(--fg-2)}
.item{border:1px solid var(--line);border-radius:var(--radius);background:var(--card);min-width:0}
.item>summary{display:flex;flex-wrap:wrap;align-items:center;gap:8px;padding:10px 14px;cursor:pointer;list-style:none}.item>summary::-webkit-details-marker{display:none}
.item .what{min-width:0;overflow-wrap:anywhere}.item .when{margin-left:auto}.item-body{display:grid;gap:12px;padding:0 14px 14px}
dl{display:grid;grid-template-columns:max-content 1fr;gap:6px 16px;margin:0}dt{color:var(--muted)}dd{margin:0}
.scroll{overflow-x:auto}
table{border-collapse:collapse;width:100%;font-size:12px}
th{font-size:11px;font-weight:500;letter-spacing:.06em;text-transform:uppercase;text-align:left;padding:0 10px 8px;color:var(--muted);border-bottom:1px solid var(--line)}
td{padding:8px 10px;border-bottom:1px solid var(--line)}tr:last-child td{border-bottom:0}
code{font-size:.92em;overflow-wrap:anywhere}
.row{display:flex;flex-wrap:wrap;gap:8px;align-items:center}
input{min-height:32px;padding:0 10px;border-radius:var(--radius);border:1px solid var(--line-strong);background:var(--sunk)}
.peer{display:grid;gap:6px;padding-top:10px;border-top:1px solid var(--line)}.peer p{margin:0}.error{color:var(--orange)}
.peer-proposers,.peer-secrets,.peer-imports{display:grid;gap:6px}.peer-proposers h4,.peer-secrets h4,.peer-imports h4{margin:0;font-size:12px;font-weight:600}.peer-proposers ul,.peer-secrets ul,.peer-imports ul{margin:0;padding-left:18px}.peer-run-start{display:grid;gap:8px}.proposer-request{flex:1 1 320px;font-family:var(--font-mono)}
.runs td{vertical-align:top}.counters{display:flex;flex-wrap:wrap;gap:4px 10px;margin-top:4px}.counters b{font-weight:600;color:var(--fg)}
.tag.run-running,.tag.run-done{color:var(--green)}.tag.run-failed,.tag.run-stopping{color:var(--orange)}.run-error td{padding-top:0}
.fields{display:grid;grid-template-columns:repeat(auto-fill,minmax(220px,1fr));gap:10px}.field{display:grid;gap:4px;font-size:12px;color:var(--fg-2)}.field.check{display:flex;align-items:center;gap:8px;grid-column:1/-1}
.checked{margin-top:4px}
.field input[readonly]{background:transparent;border-style:dashed;color:var(--fg-2)}
#msg{min-height:1.4em;margin:0;color:var(--fg-2)}
@media (max-width:640px){.bar{padding:12px 16px}main{padding:24px 16px 40px}.brand{flex:1 1 100%;flex-wrap:wrap;row-gap:6px}.views{margin-left:-10px;flex-basis:100%}.panel table{display:block;overflow-x:auto;white-space:nowrap}.right{flex:1 1 100%}.switcher{min-width:0;flex:1 1 auto}.lines li{grid-template-columns:64px minmax(0,1fr);gap:8px}}
"##
);

#[cfg(test)]
mod tests;
