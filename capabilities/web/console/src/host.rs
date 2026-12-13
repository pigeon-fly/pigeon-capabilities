//! The console a host serves on its own name, before the runtime's (plan.md, "H: hosts as
//! data"; moved from the hosts' own console at H1): its paths and content policy, where its
//! objects are kept, the records it keeps (sessions, passkeys, proposer keys), who a request is
//! from, its replies, and its one page, script and style sheet. Reading and writing its objects
//! is the host's until the machines (H2).
//!
//! Before sign-in nothing here answers: the gate does (`web.routes::gate`). The page has no
//! inline script or style ([`CSP`]), and every value on it is escaped ([`esc`]).

pub mod copies;
pub mod domains;
pub mod federation;
pub mod grants;
pub mod imports;
pub mod secrets;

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
/// A page of what was decided (`?page=N`, from 1): [`decided_view`].
pub const DECIDED: &str = "/_pigeon/console/view/decided";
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

/// How many decided proposals a page shows.
pub const DECIDED_PAGE: usize = 5;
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

/// What the page's first load shows: the top bar, what waits here and the first page of what
/// was decided. The rest is read when it is opened ([`VIEW`]): older pages, the trusted
/// spaces (and what waits there), and Settings.
#[derive(Clone, Debug)]
pub struct View<'a> {
    /// The space whose console this is.
    pub space: &'a str,
    /// The name the console is served on, drawn as the wordmark (its part from the first `.`
    /// accented).
    pub name: &'a str,
    /// This space's proposals that wait, newest first.
    pub waiting: Vec<ProposalView<'a>>,
    /// The first page of the ones decided, newest first.
    pub decided: Paged<ProposalView<'a>>,
    /// Whether the space reads trusted spaces of other platforms (`[[accept]]`): the script
    /// then asks for them ([`PEERS`]).
    pub peers: bool,
    /// Whether this space selects `buckets.hydrate`: its Hydrations view then has a tab of its
    /// own, **This space**, opened by `#hydrations` (plan.md I1).
    pub imports: bool,
    /// Whether this space selects `buckets.import`: the top bar then has its Imports view
    /// (`#imports`, plan.md S4).
    pub copies: bool,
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
    if let Some(held) = &p.held {
        h.push_str(&grants::held_html(p.id, held));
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

/// ` by <who>` for a shared proposal that says who proposed it (escaped); nothing for one
/// from a space before web.console 0.8.0.
fn by_words(q: &federation::SharedProposal) -> String {
    q.by.as_deref()
        .map(|b| format!(" by {}", esc(b)))
        .unwrap_or_default()
}

/// A trusted space's proposal this space approves, waiting: a card answered here, sent there.
fn peer_card(p: &federation::PeerRead, q: &federation::SharedProposal) -> String {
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
        "<article class=\"card proposal waiting\" data-space=\"{}\" data-state=\"waiting\">\n\
         <div class=\"head\"><span class=\"chip accent\">{}</span><h3>Proposal <code>{}</code></h3>\
         <span class=\"tag\">on {}</span>{what}</div>\n\
         <p class=\"meta\">Proposed {}{}; waits until {}.</p>\n",
        esc(&p.space),
        esc(&p.space),
        esc(&q.id),
        esc(&p.platform),
        esc(&time(q.created_ms)),
        by_words(q),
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

/// Settings' Trusted spaces: for each, what it shares, when its account was read, its recent
/// proposals (read only: a waiting one this space approves is also a card under "Waiting for
/// you"), its proposer keys with Revoke and Issue, and a link to its tab of Hydrations, where its
/// runs and keys are (else its keys here).
fn peers_section(peers: &[federation::PeerRead]) -> String {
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
                h.push_str(&format!(
                    "<details class=\"peer-proposals\"><summary>Its latest proposals ({})</summary>",
                    ps.len().min(10)
                ));
                for q in ps.iter().take(10) {
                    h.push_str(&format!(
                        "<div class=\"proposal {}\"><p>Proposal <code>{}</code> &middot; {} \
                         &middot; proposed {}{}, waits until {}</p><p>Plan digest <code>{}</code></p>",
                        esc(q.status.split(',').next().unwrap_or("")),
                        esc(&q.id),
                        esc(&q.status),
                        esc(&time(q.created_ms)),
                        by_words(q),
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
                h.push_str("</details>");
            }
        }
        h.push_str(&peer_proposers(p));
        // Its imports and keys are its tab of Hydrations (plan.md I1): a waiting key is approved
        // there only. A space without one (it shares no imports, or has nothing to import)
        // keeps its keys here.
        if imports::shared::has_tab(p) {
            h.push_str(&format!(
                "<p><a href=\"#hydrations/@{}\">Its hydrations and keys</a> are under Hydrations.</p>",
                esc(&p.space)
            ));
        } else {
            h.push_str(&secrets::peer_secrets(p));
        }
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
         <button type=\"button\" class=\"btn\" data-proposer-add {data}>{KEY}Issue proposer key</button></p></div>",
        n = esc(&format!("{}-{}", p.space, p.platform)),
    ));
    h
}

/// The top bar: the wordmark, the signed-in dot, the space switcher (this space; the script
/// adds the trusted spaces once read), Settings and Sign out.
fn top_bar(v: &View<'_>) -> String {
    let all = v.waiting.len();
    format!(
        "<nav class=\"top\" aria-label=\"Console\">\n<div class=\"bar\">\n<div class=\"brand\"><span class=\"wm\">{wm}</span>\
         <span class=\"signed\"><button type=\"button\" class=\"signed-dot\" aria-label=\"Signed in with passkey\" \
         aria-describedby=\"signed-tip\"></button><span id=\"signed-tip\" role=\"tooltip\" class=\"tip\">Signed in with passkey</span></span>\
         <span class=\"views\"><a id=\"view-proposals\" href=\"#\" aria-current=\"page\">Proposals</a>\
         <span class=\"sep\" aria-hidden=\"true\"></span><a id=\"view-hydrations\" href=\"#hydrations\" aria-current=\"false\">Hydrations</a>{copies}\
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
        copies = if v.copies {
            "<span class=\"sep\" aria-hidden=\"true\"></span><a id=\"view-imports\" href=\"#imports\" aria-current=\"false\">Imports</a>"
        } else {
            ""
        },
    )
}

/// The pager under a paged list: Newer, where it is, Older. `data` names the list for the
/// script (`data-decided`, `data-tokens`).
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

/// The decided cards of one page.
fn decided_cards(space: &str, p: &Paged<ProposalView<'_>>) -> String {
    p.items.iter().map(|c| proposal_card(space, c)).collect()
}

/// The note the Decided pager carries.
const OLDER_ON_OPEN: &str = " &middot; older pages load when you open them";

/// The console's page, as the first load shows it: the top bar; Approvals, "Waiting for you",
/// one card per proposal of this space that waits, approved in place (the trusted spaces'
/// are added by the script once read); the first page of Decided, older pages read when
/// opened; and Settings, empty until opened, each section read then.
pub fn page(v: &View<'_>) -> Reply {
    let mut h = head("Console");
    h.push_str(&format!(
        "<body data-peers=\"{}\" data-imports=\"{}\">\n",
        v.peers, v.imports
    ));
    h.push_str(&top_bar(v));
    h.push_str(
        "<main id=\"approvals\">\n<section class=\"approvals\" aria-labelledby=\"waiting\">\n<p class=\"label\">Approvals</p>\
         <h1 id=\"waiting\">Waiting for you</h1>\n<div id=\"waiting-cards\" class=\"frame stack\">\n",
    );
    for p in &v.waiting {
        h.push_str(&proposal_card(v.space, p));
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
    h.push_str("<p class=\"empty card filtered\" hidden>Nothing waits for you in this space.</p>\n</section>\n");

    let d = &v.decided;
    if d.total > 0 {
        h.push_str(&format!(
            "<section id=\"decided\" class=\"decided\" data-page=\"{}\" data-pages=\"{}\" aria-labelledby=\"decided-title\">\
             <p class=\"label\">Before</p><div class=\"title-row\"><h2 id=\"decided-title\">Decided</h2>\
             <span class=\"meta range\">{}</span></div>\n<div id=\"decided-cards\" class=\"stack\">\n{}</div>\n{}</section>\n",
            d.page,
            d.pages(),
            esc(&d.range().map(|r| format!("{r} decided")).unwrap_or_default()),
            decided_cards(v.space, d),
            pager("Decided pages", "data-decided", d.page, d.pages(), OLDER_ON_OPEN),
        ));
    }
    h.push_str("</main>\n");

    // Hydrations: the runs, read when opened (`#hydrations`, one run at `#hydrations/<run>`).
    h.push_str(
        "<main id=\"hydrations\" hidden aria-label=\"Hydrations\">\n<div id=\"hydrations-body\" class=\"panel\">\
         <section class=\"card\"><h2>Runs</h2><p class=\"meta\">Reading&hellip;</p></section></div>\n</main>\n",
    );

    // Imports (plan.md S4): the `buckets.import` runs, read when opened (`#imports`, one run at
    // `#imports/<run>`).
    if v.copies {
        h.push_str(
            "<main id=\"imports\" hidden aria-label=\"Imports\">\n<div id=\"imports-body\" class=\"panel\">\
             <section class=\"card\"><h2>Runs</h2><p class=\"meta\">Reading&hellip;</p></section></div>\n</main>\n",
        );
    }

    // Settings: every section on one page, in this order, each read when Settings is first
    // opened (a card naming it until then).
    h.push_str("<main id=\"settings\" hidden aria-label=\"Settings\">\n");
    let mut sections = vec![
        ("space", "This space"),
        ("passkeys", "Passkeys"),
        ("proposers", "Proposer keys"),
        ("tokens", "Minted tokens"),
        ("secrets", "Secrets"),
        ("grants", "Grants"),
    ];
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

/// A page of what was decided ([`DECIDED`]): its cards, where it is and how many pages.
pub fn decided_view(space: &str, p: &Paged<ProposalView<'_>>) -> Reply {
    Reply::json(
        200,
        json!({
            "ok": true,
            "html": decided_cards(space, p),
            "page": p.page,
            "pages": p.pages(),
            "total": p.total,
            "range": p.range().map(|r| format!("{r} decided")),
        }),
    )
}

/// What the trusted spaces hold ([`PEERS`]): the cards of their proposals that wait for this
/// space, each space and how many of its wait (for the switcher), Settings' Trusted spaces,
/// and the Hydrations view's tabs (plan.md I1): `tabs`, the tab bar (`this`: whether this space
/// has a tab of its own), and `imports`, each trusted space's tab with its runs' views.
pub fn peers_view(peers: &[federation::PeerRead], this: bool) -> Reply {
    let mut waiting = String::new();
    let mut spaces = Vec::new();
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
                waiting.push_str(&peer_card(p, q));
                n += 1;
            }
        }
        spaces.push(json!({"space": p.space, "platform": p.platform, "waiting": n}));
    }
    Reply::json(
        200,
        json!({
            "ok": true,
            "waiting": waiting,
            "spaces": spaces,
            "html": peers_section(peers),
            "count": peers.len(),
            "tabs": imports::shared::tabs(this, peers),
            "imports": peers
                .iter()
                .filter(|p| imports::shared::has_tab(p))
                .map(|p| {
                    let runs: serde_json::Map<String, Value> = p
                        .imports
                        .iter()
                        .flat_map(|s| &s.runs)
                        .filter_map(|r| {
                            imports::shared::peer_run(p, &r.run).map(|h| (r.run.clone(), json!(h)))
                        })
                        .collect();
                    json!({
                        "space": p.space,
                        "platform": p.platform,
                        "html": imports::shared::peer_tab(p),
                        "runs": runs,
                    })
                })
                .collect::<Vec<_>>(),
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
            .map_or_else(|| "never".to_owned(), |t| esc(&time(t))),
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
pub fn passkeys_section(passkeys: &[Stored], signed_in_with: &str) -> String {
    passkeys_section_on(passkeys, signed_in_with, &[])
}

/// Settings' Passkeys on a console with other names (`others`: the space's console names but
/// the one signed in on, [`domains`]): as [`passkeys_section`], with each passkey's name, and
/// "Add a passkey on <name>" for each other name, whose grant is shown once in
/// `#passkey-domain-code`. Without other names, exactly [`passkeys_section`].
pub fn passkeys_section_on(passkeys: &[Stored], signed_in_with: &str, others: &[String]) -> String {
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
            esc(&time(k.added_ms)),
            esc(&k.how),
        ));
    }
    h.push_str("</tbody></table></div></section>\n");
    h
}

/// Settings' Minted tokens: one page, newest first, paged as Decided is.
pub fn tokens_section(p: &Paged<TokenView<'_>>) -> String {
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
            esc(&time(t.minted_ms)),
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

/// Settings' Proposer keys: each with Revoke, and New.
pub fn proposers_section(proposers: &[(String, Proposer)], propose_command: &str) -> String {
    let mut h = format!(
        "<section class=\"card\"><p class=\"label\">Proposing</p><h2>Proposer keys</h2><p>For <code>{}</code>: it can \
         stage and propose, never approve.</p><ul>",
        esc(propose_command)
    );
    for (id, p) in proposers {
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
         <p><output id=\"proposer-key\"></output></p>\
         <p class=\"meta\">A trusted space's keys are issued under Trusted spaces.</p></section>\n",
    );
    h
}

/// The console's one script: every action by delegation (cards and sections arrive after the
/// first load), the trusted spaces read once the page is up, Decided paged, and Settings.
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
async function inPlace(el, f) {
  state(el, "signing");
  try { await f(); } catch (e) { state(el, "waiting"); throw e; }
}
let chosen = "";
function filter() {
  let shown = 0;
  $$("article.proposal[data-space]").forEach(a => {
    const keep = !chosen || a.dataset.space === chosen;
    a.hidden = !keep;
    if (keep && a.closest("#waiting-cards")) { shown += 1; }
  });
  const empty = $(".approvals .filtered");
  const all = $$("#waiting-cards article").length;
  if (empty) { empty.hidden = !chosen || shown > 0 || all === 0; }
  const none = $("#nothing-waits");
  if (none) { none.hidden = all > 0; }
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
  if (!ul) { return; }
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
let peers = null;
function readPeers() {
  if (!peers) {
    const status = $("#peers-status");
    peers = read("/_pigeon/console/view/peers").then(j => {
      const box = $("#waiting-cards");
      if (box && j.waiting) { box.insertAdjacentHTML("beforeend", j.waiting); }
      (j.spaces || []).forEach(addSpace);
      const all = String($$("#waiting-cards article").length);
      $$(".switcher [data-space=\"\"] .sw-n").forEach(n => { n.textContent = all; });
      summary();
      filter();
      if (status) { status.hidden = true; }
      return j;
    });
    peers.catch(e => { if (status) { status.textContent = "The trusted spaces were not read: " + e.message; } });
  }
  return peers;
}
const skeleton = n => "<div class=\"card skeleton\" aria-hidden=\"true\"><span></span><span></span></div>".repeat(n);
const decided = new Map();
async function decidedPage(n) {
  const sec = $("#decided");
  const box = $("#decided-cards");
  if (!sec || !box) { return; }
  const now = Number(sec.dataset.page);
  if (n < 0 || n >= Number(sec.dataset.pages) || n === now) { return; }
  if (!decided.has(now)) { decided.set(now, { html: box.innerHTML, page: now, pages: Number(sec.dataset.pages), range: sec.querySelector(".range").textContent }); }
  let p = decided.get(n);
  if (!p) {
    box.setAttribute("aria-busy", "true");
    box.innerHTML = skeleton(Math.max(box.children.length, 1));
    try {
      p = await read("/_pigeon/console/view/decided?page=" + (n + 1));
    } catch (e) {
      box.innerHTML = decided.get(now).html;
      box.removeAttribute("aria-busy");
      throw e;
    }
    decided.set(n, p);
  }
  box.innerHTML = p.html;
  box.removeAttribute("aria-busy");
  sec.dataset.page = String(p.page);
  sec.dataset.pages = String(p.pages);
  sec.querySelector(".range").textContent = p.range || "";
  sec.querySelector(".where").textContent = "Page " + (p.page + 1) + " of " + p.pages + " · older pages load when you open them";
  const newer = sec.querySelector(".pager .btn:first-child");
  const older = sec.querySelector(".pager .btn:last-child");
  newer.dataset.decided = String(p.page - 1);
  older.dataset.decided = String(p.page + 1);
  newer.disabled = p.page === 0;
  older.disabled = p.page + 1 >= p.pages;
  filter();
}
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
  if (location.hash === "#settings/" + tab) { panel.scrollIntoView(); }
}
function route() {
  const h = location.hash;
  const open = h === "#settings" || h.startsWith("#settings/");
  const imp = h === "#hydrations" || h.startsWith("#hydrations/");
  const cop = h === "#imports" || h.startsWith("#imports/");
  const approvals = $("#approvals");
  const settings = $("#settings");
  if (!approvals || !settings) { return; }
  approvals.hidden = open || imp || cop;
  settings.hidden = !open;
  const imports = $("#hydrations");
  if (imports) { imports.hidden = !imp; }
  const copiesMain = $("#imports");
  if (copiesMain) { copiesMain.hidden = !cop; }
  const views = [["#view-proposals", !open && !imp && !cop], ["#view-hydrations", imp], ["#view-imports", cop], ["#view-settings", open]];
  views.forEach(([id, on]) => { const a = $(id); if (a) { a.setAttribute("aria-current", on ? "page" : "false"); } });
  if (imp) { runs().catch(e => say(e.message)); return; }
  if (cop) { copies().catch(e => say(e.message)); return; }
  if (!open) { return; }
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
on("[data-decided]", async el => decidedPage(Number(el.dataset.decided)));
on("[data-tokens]", async el => section("tokens", "?page=" + (Number(el.dataset.tokens) + 1)));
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
  say(t.slot + ": " + (r.status || "set"));
  setTimeout(() => location.reload(), 1500);
});
on("[data-secret-approve]", async el => {
  const id = el.dataset.secretApprove;
  const o = await post("/_pigeon/console/secrets/approve/begin", { id });
  const c = await navigator.credentials.get(getOptions(o));
  await post("/_pigeon/console/secrets/approve/finish", { id, assertion: assertion(c) });
  say("Approved: the command line sends the value now.");
  setTimeout(() => location.reload(), 1500);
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
  say(t.slot + " on " + t.space + ": " + (r.status || "approved") + "; the command line sends the value now.");
  setTimeout(() => location.reload(), 1500);
});
on("[data-remote-secret-clear]", async el => { await post("/_pigeon/console/remote/secret/clear", remoteSlot(el)); location.reload(); });
let runsPage = 0;
let checked = null;
const dec = s => { try { return decodeURIComponent(s); } catch (e) { return s; } };
function importsAt() {
  const parts = location.hash.split("/").slice(1).map(dec);
  if (parts[0] && parts[0].startsWith("@")) { return { space: parts[0].slice(1), run: parts[1] || "" }; }
  return { space: "", run: parts[0] || "" };
}
function tab(space) {
  $$("#hydrations-body .tabs a").forEach(a => a.setAttribute("aria-current", a.dataset.tab === space ? "page" : "false"));
}
function note(box, text) {
  const s = document.createElement("section");
  s.className = "card";
  const p = document.createElement("p");
  p.className = "empty";
  p.textContent = text;
  s.append(p);
  box.append(s);
}
async function runs() {
  const box = $("#hydrations-body");
  if (!box) { return; }
  const shown = location.hash;
  const at = importsAt();
  const here = document.body.dataset.imports === "true";
  const theirs = document.body.dataset.peers === "true" ? readPeers().catch(() => null) : Promise.resolve(null);
  checked = null;
  if (at.space || !here) {
    const j = await theirs;
    const tabs = (j && j.imports) || [];
    const t = at.space ? tabs.find(x => x.space === at.space) : tabs[0];
    if (location.hash !== shown) { return; }
    if (t) {
      box.innerHTML = j.tabs || "";
      if (!at.run) { box.insertAdjacentHTML("beforeend", t.html); }
      else if (Object.prototype.hasOwnProperty.call(t.runs, at.run)) { box.insertAdjacentHTML("beforeend", t.runs[at.run]); }
      else { note(box, "Run " + at.run + " is not among the latest runs " + t.space + " shares."); }
      tab(t.space);
      return;
    }
    if (at.space) {
      box.innerHTML = (j && j.tabs) || "";
      note(box, "This console reads no hydrations of " + at.space + ".");
      return;
    }
  }
  const j = await read(at.run ? "/_pigeon/console/view/run?run=" + encodeURIComponent(at.run) : "/_pigeon/console/view/runs?page=" + (runsPage + 1));
  if (location.hash !== shown) { return; }
  box.innerHTML = j.html;
  theirs.then(p => {
    if (p && p.tabs && location.hash === shown && !box.querySelector(".tabs")) { box.insertAdjacentHTML("afterbegin", p.tabs); tab(""); }
  });
}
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
on("[data-runs]", async el => { runsPage = Math.max(0, Number(el.dataset.runs)); await runs(); });
on("#run-check", async () => {
  const r = await post("/_pigeon/console/runs/check", startForm());
  $("#run-checked").innerHTML = r.html;
  checked = r.subject;
  $("#run-propose").disabled = false;
});
on("#run-propose", async () => {
  if (!checked) { throw new Error("Check it first."); }
  const r = await post("/_pigeon/console/proposals/write", { subject: checked, reason: startForm().reason || "hydrate from a bucket" });
  checked = null;
  $("#run-propose").disabled = true;
  const p = document.createElement("p");
  const a = document.createElement("a");
  a.href = "#";
  a.textContent = "Proposal " + r.id;
  p.append(a, " waits for your passkey.");
  $("#run-checked").append(p);
  say("Proposal " + r.id + " waits for your passkey under Proposals.");
});
on("[data-run-stop]", async el => {
  const r = await post("/_pigeon/console/runs/stop", { run: el.dataset.runStop });
  say("Run " + r.run + ": " + r.status);
  await runs();
});
on("[data-run-halt]", async el => {
  const r = await post("/_pigeon/console/runs/halt", { run: el.dataset.runHalt });
  say("Run " + r.run + ": stopped now, without the objects in hand");
  await runs();
});
on("[data-run-abandon]", async el => {
  const r = await post("/_pigeon/console/runs/abandon", { run: el.dataset.runAbandon });
  say("Run " + r.run + ": " + r.status);
  await runs();
});
on("[data-run-restart]", async el => {
  const r = await post("/_pigeon/console/runs/restart", { run: el.dataset.runRestart });
  say("Proposal " + r.id + " continues run " + el.dataset.runRestart + " as " + r.run + ": approve it with your passkey under Proposals.");
  setTimeout(() => { location.hash = "#"; location.reload(); }, 1500);
});
const remoteRun = el => ({ platform: el.dataset.platform, space: el.dataset.space, run: el.dataset.run });
on("[data-remote-run-stop]", async el => {
  const r = await post("/_pigeon/console/remote/run/stop", remoteRun(el));
  say("Run " + el.dataset.run + " on " + el.dataset.space + ": " + (r.status || "stopping"));
  setTimeout(() => location.reload(), 1500);
});
on("[data-remote-run-halt]", async el => {
  await post("/_pigeon/console/remote/run/halt", remoteRun(el));
  say("Run " + el.dataset.run + " on " + el.dataset.space + ": stopped now, without the objects in hand");
  setTimeout(() => location.reload(), 1500);
});
on("[data-remote-run-abandon]", async el => {
  const r = await post("/_pigeon/console/remote/run/abandon", remoteRun(el));
  say("Run " + el.dataset.run + " on " + el.dataset.space + ": " + (r.status || "abandoned"));
  setTimeout(() => location.reload(), 1500);
});
on("[data-remote-run-restart]", async el => {
  const r = await post("/_pigeon/console/remote/run/restart", remoteRun(el));
  say("Proposal " + r.id + " on " + el.dataset.space + " continues run " + el.dataset.run + " as " + r.run + ": approve it with your passkey under Waiting for you.");
  setTimeout(() => location.reload(), 2500);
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
  box.querySelector("[data-remote-run-checked]").innerHTML = r.html;
  box.querySelector("[data-remote-run-start]").disabled = false;
});
on("[data-remote-run-start]", async el => {
  const { box, body } = remoteStart(el);
  const r = await post("/_pigeon/console/remote/run/start", body);
  el.disabled = true;
  const p = document.createElement("p");
  p.textContent = "Proposal " + r.id + " on " + body.space + " waits for your passkey under Waiting for you.";
  box.querySelector("[data-remote-run-checked]").append(p);
  say(p.textContent);
  setTimeout(() => location.reload(), 2500);
});
let copyChecked = null;
async function copies() {
  const box = $("#imports-body");
  if (!box) { return; }
  const shown = location.hash;
  const run = dec(location.hash.split("/")[1] || "");
  copyChecked = null;
  const j = await read(run ? "/_pigeon/console/view/import?run=" + encodeURIComponent(run) : "/_pigeon/console/view/imports");
  if (location.hash === shown) { box.innerHTML = j.html; }
}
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
  say("Proposal " + r.id + " waits for your passkey under Proposals.");
});
for (const [what, path] of [["stop", "stop"], ["resume", "resume"], ["abandon", "abandon"], ["compare", "compare"]]) {
  on("[data-copy-" + what + "]", async el => {
    const r = await post("/_pigeon/console/imports/" + path, { run: el.getAttribute("data-copy-" + what) });
    say("Import " + r.run + ": " + what + " asked");
    await copies();
  });
}
on("[data-stop]", async el => { await post("/_pigeon/console/proposals/stop", { id: el.dataset.stop, reason: "stopped from the console" }); location.reload(); });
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
  say("Grant " + (r.id || "") + ": kept");
  setTimeout(() => location.reload(), 1500);
});
on("#signout", async () => { const r = await post("/_pigeon/console/signout"); const g = r && r.gate; location.assign(typeof g === "string" && g.startsWith("/_pigeon/") ? g : "/_pigeon/gate/"); });
window.addEventListener("hashchange", route);
document.addEventListener("DOMContentLoaded", () => {
  route();
  if (document.body.dataset.peers === "true") { readPeers().catch(() => {}); }
});
"##;

/// The console's one style sheet: the platform's look (`web::look`), then the page's own rules.
pub const STYLE: &str = concat!(
    pigeon_web::look_css!(),
    r##":root{--page:1076px}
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
.peer-proposals summary{cursor:pointer;color:var(--fg-2);font-size:12px}.peer-proposals>div{margin-top:8px}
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
.views.tabs{margin:0;flex-wrap:wrap}.field input[readonly]{background:transparent;border-style:dashed;color:var(--fg-2)}
#msg{min-height:1.4em;margin:0;color:var(--fg-2)}
@media (max-width:640px){.bar{padding:12px 16px}main{padding:24px 16px 40px}.brand{flex:1 1 100%;flex-wrap:wrap;row-gap:6px}.views{margin-left:-10px;flex-basis:100%}.panel table{display:block;overflow-x:auto;white-space:nowrap}.right{flex:1 1 100%}.switcher{min-width:0;flex:1 1 auto}.lines li{grid-template-columns:64px minmax(0,1fr);gap:8px}}
"##
);

#[cfg(test)]
mod tests;
