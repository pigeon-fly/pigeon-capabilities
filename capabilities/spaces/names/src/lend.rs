//! The lending protocol, v1: what the lender's Worker does for a name it lends, and what the
//! borrower's origin checks. Moved from the hosts' own lend code (plan.md, "H: hosts as data",
//! H1).
//!
//! - [`Leases`]: the lease table the lender's Worker reads ([`LEASES_KEY`] in its site bucket):
//!   [`lender_plan`](crate::lender_plan)'s table and each lease's [`Origin`], made by
//!   [`leases`].
//! - [`answer`]: a request for a host under a lending zone, as
//!   [`LeaseTable::forward`](crate::LeaseTable::forward) decides it: the sign-in page, the
//!   gate's decoy endpoints, the one refusal, or a [`Proxy`] to the lease's origin; what comes
//!   back from the origin ([`Proxy::back`]); and the floor under every refusal's time
//!   ([`MIN_REFUSAL_MS`]). [`mail`]: where a message for a lent name is handed over.
//! - [`Signed`] and [`Lender`]: the request to the origin, signed with Ed25519 over
//!   [`message`]: `pigeon-lend-v1\n<METHOD>\n<lent host>\n<path>[?query]\n<time>\n<hex sha256
//!   of body>` (and, for a mail handover, `\n<mail from>\n<mail to>`), sent as
//!   [`H_LENT`], [`H_TIME`] and [`H_SIGNATURE`]. The lender's key is a secret of its Worker
//!   ([`SECRET`]: the 32-byte seed, base64url without padding); its public key is public
//!   ([`LEND_KEY_PUB`]).
//! - [`Pinned`] and [`verify`]: the borrower's check, against the name and key it pins.
//! - [`request_headers`] and [`response_headers`]: cookies kept apart both ways
//!   ([`request_cookies`], [`set_cookie_passes`]), every incoming `X-Pigeon-*` dropped.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use pigeon_kit::{Day, Problems};
use pigeon_spaces::Record;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::plan::{request_cookies, set_cookie_passes};
use crate::{Forwarding, LeaseTable, MailForwarding};

/// Where the lease table is kept in the lender's site bucket (the route table reserves
/// `/_pigeon/`).
pub const LEASES_KEY: &str = "_pigeon/leases.json";
/// Where the lending key's public half is kept in the lender's site bucket.
pub const LEND_KEY_PUB: &str = "_pigeon/lend-key.pub";
/// The lender's Worker secret holding the lending key's seed.
pub const SECRET: &str = "LEND_KEY";
/// The first line of every signed string.
pub const VERSION: &str = "pigeon-lend-v1";
/// Where mail is handed over on the origin.
pub const MAIL_PATH: &str = "/_pigeon/mail";
/// How far the signed time may be from the borrower's clock, either way.
pub const MAX_SKEW_MS: i64 = 60_000;
/// The value of a lease's `forward_to` that means the lender's Worker's `FORWARD_TO` binding.
pub const FORWARD_TO_BINDING: &str = "${FORWARD_TO}";

/// The least time, in milliseconds from the request's arrival, before the lender sends a
/// refusal or a gate endpoint's answer for a name under its zones, whether it answered itself
/// or its borrower did ([`refusal_wait_ms`]).
///
/// Why: a credential of the right shape (a session cookie, a proposer key), a `POST` under
/// federation's path and a gate endpoint are forwarded for a lease but answered at once for a
/// name never given, so without a floor the answer's time would tell a lent name from an
/// unknown one. The forwarded refusal costs one subrequest to the borrower's `workers.dev`
/// origin and one or two bucket reads there; measured from outside in December 2026 it added
/// about 90 to 130 ms over a local answer, with rare outliers past 400 ms. 250 ms is about
/// twice the typical cost: most forwarded refusals land under the floor and are sent at it,
/// as every local one is. A forward slower than the floor still shows (the tail), so the
/// floor bounds what one request tells rather than closing it; raise it if the origin gets
/// slower. It costs nothing for a visitor who is let through, and a sign-in waits it once.
pub const MIN_REFUSAL_MS: i64 = 250;

/// How long to wait before sending a refusal for a request that arrived at `arrived_ms`, at
/// `now_ms`: what is left of [`MIN_REFUSAL_MS`], never negative.
pub fn refusal_wait_ms(arrived_ms: i64, now_ms: i64) -> i64 {
    (MIN_REFUSAL_MS - now_ms.saturating_sub(arrived_ms).max(0)).clamp(0, MIN_REFUSAL_MS)
}

/// The prefixes of a proposer key (`pigeon-runtime-transport`'s `PROPOSER_PREFIXES`; the
/// Worker's tests check they agree). A key is one of them and [`KEY_BODY_LEN`] base64url
/// characters.
pub const KEY_PREFIXES: &[&str] = &["pgp_", "wbp_"];
/// The length of a proposer key after its prefix: 32 random bytes, base64url without padding.
pub const KEY_BODY_LEN: usize = 43;

/// The lent host the visitor asked for, lowercase.
pub const H_LENT: &str = "x-pigeon-lent";
/// Unix time in milliseconds, decimal.
pub const H_TIME: &str = "x-pigeon-time";
/// The Ed25519 signature over [`message`], base64url without padding.
pub const H_SIGNATURE: &str = "x-pigeon-signature";
/// A handover's envelope sender.
pub const H_MAIL_FROM: &str = "x-pigeon-mail-from";
/// A handover's envelope recipient.
pub const H_MAIL_TO: &str = "x-pigeon-mail-to";

/// Where one lease is forwarded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    /// The borrower's origin: `https://<script>.<sub>.workers.dev`, no path.
    pub origin: String,
    /// Where a copy of the name's mail is forwarded too (a destination verified in the
    /// lender's account); [`FORWARD_TO_BINDING`] means the Worker's `FORWARD_TO`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_to: Option<String>,
}

/// The lease table as the lender's Worker reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Leases {
    /// [`lender_plan`](crate::lender_plan)'s table: whole, unexpired leases by full host.
    #[serde(default)]
    pub table: LeaseTable,
    /// Each row's origin, by full host.
    #[serde(default)]
    pub origins: BTreeMap<String, Origin>,
}

impl Leases {
    /// Its digest, as the plan names what it writes.
    pub fn digest(&self) -> String {
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
    }

    pub fn is_empty(&self) -> bool {
        self.table.rows.is_empty() && self.origins.is_empty()
    }
}

/// The lease table `lender` writes on `today`: [`lender_plan`](crate::lender_plan)'s with
/// `borrowers`, and the origin `origin` gives each `[[lend]]` row (by its label and zone) that
/// the table holds. The lender's own lease has none: its Worker serves it. A record that lends
/// nothing writes an empty table.
pub fn leases(
    lender: &Record,
    borrowers: &[Record],
    today: Day,
    origin: &dyn Fn(&str, &str) -> Option<Origin>,
) -> Result<Leases, Problems> {
    if lender.lend.is_empty() {
        return Ok(Leases::default());
    }
    let plan = crate::lender_plan(lender, borrowers, &[], today)?;
    let mut origins = BTreeMap::new();
    let primary = lender.primary_zone();
    for l in &lender.lend {
        let Some(zone) = l.zone.as_deref().or(primary) else {
            continue;
        };
        if l.own_lease(&lender.id) {
            continue;
        }
        if let (Some(o), Some(name)) = (origin(&l.name, zone), lender.lent_host(l))
            && plan.table.rows.contains_key(&name)
        {
            origins.insert(
                name,
                Origin {
                    origin: o.origin.trim_end_matches('/').to_owned(),
                    forward_to: o.forward_to,
                },
            );
        }
    }
    Ok(Leases {
        table: plan.table,
        origins,
    })
}

/// The hex SHA-256 of `body`.
pub fn body_sha256(body: &[u8]) -> String {
    hex::encode(Sha256::digest(body))
}

/// A mail handover's envelope, as the lender signs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailEnvelope {
    pub from: String,
    pub to: String,
}

/// The string the lender signs: `method` uppercased, the rest as given.
pub fn message(
    method: &str,
    host: &str,
    path: &str,
    time: &str,
    body_sha256: &str,
    mail: Option<&MailEnvelope>,
) -> String {
    let mut s = format!(
        "{VERSION}\n{}\n{host}\n{path}\n{time}\n{body_sha256}",
        method.to_ascii_uppercase()
    );
    if let Some(m) = mail {
        s.push('\n');
        s.push_str(&m.from);
        s.push('\n');
        s.push_str(&m.to);
    }
    s
}

/// What is signed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signed {
    /// Uppercase.
    pub method: String,
    /// The lent host, lowercase.
    pub host: String,
    /// The path as requested, with `?query` only if there was one.
    pub path: String,
    pub time_ms: i64,
    /// The hex SHA-256 of the body (of the empty body for GET and HEAD).
    pub body_sha256: String,
    /// For a handover: the envelope.
    pub mail: Option<MailEnvelope>,
}

impl Signed {
    pub fn new(method: &str, host: &str, path: &str, time_ms: i64, body: &[u8]) -> Self {
        Signed {
            method: method.to_ascii_uppercase(),
            host: host.to_ascii_lowercase(),
            path: path.to_owned(),
            time_ms,
            body_sha256: body_sha256(body),
            mail: None,
        }
    }

    /// The handover of a raw message for `host`.
    pub fn mail(host: &str, time_ms: i64, raw: &[u8], from: &str, to: &str) -> Self {
        Signed {
            mail: Some(MailEnvelope {
                from: from.to_owned(),
                to: to.to_owned(),
            }),
            ..Signed::new("POST", host, MAIL_PATH, time_ms, raw)
        }
    }

    /// The string the signature is over ([`message`]).
    pub fn message(&self) -> String {
        message(
            &self.method,
            &self.host,
            &self.path,
            &self.time_ms.to_string(),
            &self.body_sha256,
            self.mail.as_ref(),
        )
    }
}

/// The lender's signing key. Never printed: `Debug` shows a placeholder.
pub struct Lender(SigningKey);

impl std::fmt::Debug for Lender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Lender(…)")
    }
}

impl Lender {
    pub fn from_seed(seed: [u8; 32]) -> Self {
        Lender(SigningKey::from_bytes(&seed))
    }

    /// From the [`SECRET`]: the seed, base64url without padding.
    pub fn from_secret(secret: &str) -> Option<Self> {
        let bytes = B64.decode(secret.trim()).ok()?;
        let seed: [u8; 32] = bytes.try_into().ok()?;
        Some(Lender::from_seed(seed))
    }

    /// The seed as the [`SECRET`] holds it. Only for the upload.
    pub fn secret(&self) -> String {
        B64.encode(self.0.to_bytes())
    }

    /// The key itself, for the registry's delegations ([`crate::delegation::sign_with`]).
    pub(crate) fn signing_key(&self) -> &SigningKey {
        &self.0
    }

    /// The public key, base64url without padding: what the borrower pins.
    pub fn public(&self) -> String {
        B64.encode(self.0.verifying_key().to_bytes())
    }

    /// The signature over `s`, base64url without padding.
    pub fn sign(&self, s: &Signed) -> String {
        B64.encode(self.0.sign(s.message().as_bytes()).to_bytes())
    }

    /// The headers the signed request carries.
    pub fn headers(&self, s: &Signed) -> Vec<(String, String)> {
        let mut h = vec![
            (H_LENT.to_owned(), s.host.clone()),
            (H_TIME.to_owned(), s.time_ms.to_string()),
            (H_SIGNATURE.to_owned(), self.sign(s)),
        ];
        if let Some(m) = &s.mail {
            h.push((H_MAIL_FROM.to_owned(), m.from.clone()));
            h.push((H_MAIL_TO.to_owned(), m.to.clone()));
        }
        h
    }
}

pub(crate) fn public_key(key: &str) -> Option<VerifyingKey> {
    B64.decode(key.trim())
        .ok()
        .and_then(|b| <[u8; 32]>::try_from(b).ok())
        .and_then(|b| VerifyingKey::from_bytes(&b).ok())
}

/// Whether a public key reads (32 bytes, base64url without padding).
pub fn public_key_reads(key: &str) -> bool {
    public_key(key).is_some()
}

/// What a borrower pins of its lender: the lent name and the lender's public key.
#[derive(Clone, Debug)]
pub struct Pinned {
    name: String,
    key: Option<VerifyingKey>,
}

impl Pinned {
    /// The lent name and the lender's key (base64url, no padding, 32 bytes). An empty or
    /// unreadable key pins nothing, and every request is refused.
    pub fn new(name: &str, key: &str) -> Pinned {
        Pinned {
            name: name.trim().trim_end_matches('.').to_ascii_lowercase(),
            key: public_key(key),
        }
    }

    /// Whether a key is pinned: until it is, the borrower refuses everything.
    pub fn ready(&self) -> bool {
        self.key.is_some()
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

/// A request that verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verified {
    /// The lent host (the pinned name).
    pub host: String,
    /// The envelope, for a handover.
    pub mail: Option<MailEnvelope>,
}

/// Why a request was refused. Never shown: the borrower answers every refusal alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No key is pinned yet.
    NoKey,
    /// A header the protocol requires is missing or empty.
    Missing,
    /// [`H_LENT`] is not the pinned name.
    Host,
    /// The time does not read, or is more than [`MAX_SKEW_MS`] away.
    Time,
    /// The signature does not read or does not verify.
    Signature,
}

/// Whether `(method, path)` is a mail handover, whose signed string carries the envelope.
pub fn is_handover(method: &str, path: &str) -> bool {
    method.eq_ignore_ascii_case("POST") && bare(path) == MAIL_PATH
}

/// The path without its query.
pub fn bare(path: &str) -> &str {
    path.split(['?', '#']).next().unwrap_or("")
}

/// Whether the request's headers name all three signature headers: checked before its body is
/// read, so an unsigned request costs nothing.
pub fn has_headers(header: &dyn Fn(&str) -> Option<String>) -> bool {
    [H_LENT, H_TIME, H_SIGNATURE]
        .iter()
        .all(|h| header(h).is_some_and(|v| !v.trim().is_empty()))
}

/// The borrower's check of one request: `method` (any case), `path` as requested (with
/// `?query` when it had one), its `body`, its headers through `header` (by lowercase name), at
/// `now_ms`. All of: the three headers there; [`H_LENT`] the pinned name; the time within
/// [`MAX_SKEW_MS`]; for a handover, its envelope; the signature good under the pinned key.
pub fn verify(
    pinned: &Pinned,
    method: &str,
    path: &str,
    body: &[u8],
    header: &dyn Fn(&str) -> Option<String>,
    now_ms: i64,
) -> Result<Verified, Refused> {
    let key = pinned.key.as_ref().ok_or(Refused::NoKey)?;
    let get = |name: &str| {
        header(name)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .ok_or(Refused::Missing)
    };
    let host = get(H_LENT)?;
    let time = get(H_TIME)?;
    let signature = get(H_SIGNATURE)?;
    if host != pinned.name {
        return Err(Refused::Host);
    }
    if !time.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Refused::Time);
    }
    let at: i64 = time.parse().map_err(|_| Refused::Time)?;
    if now_ms.abs_diff(at) > MAX_SKEW_MS.unsigned_abs() {
        return Err(Refused::Time);
    }
    let mail = if is_handover(method, path) {
        Some(MailEnvelope {
            from: get(H_MAIL_FROM)?,
            to: get(H_MAIL_TO)?,
        })
    } else {
        None
    };
    let signature = B64
        .decode(&signature)
        .ok()
        .and_then(|b| <[u8; 64]>::try_from(b).ok())
        .map(|b| Signature::from_bytes(&b))
        .ok_or(Refused::Signature)?;
    let signed = message(
        method,
        &host,
        path,
        &time,
        &body_sha256(body),
        mail.as_ref(),
    );
    key.verify_strict(signed.as_bytes(), &signature)
        .map_err(|_| Refused::Signature)?;
    Ok(Verified { host, mail })
}

/// A request forwarded to a lease's origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proxy {
    /// `<origin><path>[?query]`.
    pub url: String,
    pub origin: String,
    /// The lent host, lowercase.
    pub host: String,
    pub path: String,
    pub drop_cookies: Vec<String>,
    /// A `gate` lease: what comes back is read by [`Proxy::back`].
    pub gated: bool,
    /// One of the gate's endpoints (`challenge`, `verify`, `enrol_options`, `enrol`).
    pub endpoint: bool,
}

/// What the lender sends for the origin's answer to a [`Proxy`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Back {
    /// The origin's answer, its headers through [`response_headers`].
    Pass,
    /// The lender's own `web.routes::gate::refused_page()`, after [`MIN_REFUSAL_MS`]: what a
    /// name never given gets, so a borrower's refusal is not told from it by its headers.
    Refused,
    /// The lender's own `gate::refused()`, after the floor: a gate endpoint's failure.
    NotSignedIn,
    /// A gate endpoint's answer: the origin's body and status with the gate's fixed JSON
    /// headers (`gate::json_page`'s) and any `Set-Cookie` that passes, after the floor.
    Endpoint,
}

impl Proxy {
    /// What the lender sends when the origin answers `status` (`None`: it did not answer at
    /// all), `empty` when that answer has no body (the lender reads it for a `gate` lease's
    /// `404` only). A `gate` lease's empty `404`, the borrower's refusal, and its failure to
    /// answer are the lender's own refusal; an endpoint's `401` its own `gate::refused()`. A
    /// `404` with a body comes only to a visitor the borrower let through (the console's
    /// "no such proposal", a site's 404 page) and passes. A `site` lease's answer passes, and
    /// its failure is the lender's `502` (`None`).
    pub fn back(&self, status: Option<u16>, empty: bool) -> Option<Back> {
        match (self.gated, self.endpoint, status) {
            (false, _, Some(_)) => Some(Back::Pass),
            (false, _, None) => None,
            (true, true, Some(401)) => Some(Back::NotSignedIn),
            (true, true, Some(s)) if s < 500 => Some(Back::Endpoint),
            (true, false, Some(404)) if empty => Some(Back::Refused),
            (true, false, Some(_)) => Some(Back::Pass),
            (true, _, _) => Some(Back::Refused),
        }
    }
}

/// What the lender's Worker answers for a host under a lending zone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// `web.routes::gate::page_for(method, path)`, byte for byte: the sign-in page at
    /// `gate::PATH` (or the lender's `[gate] path`, [`answer_at`]), or one of its assets.
    Gate,
    /// A fresh `gate::challenge` for the host, as a borrower's would be.
    Challenge,
    /// `gate::refused()`: a verification or an enrolment on a name never given.
    NotSignedIn,
    /// `gate::refused_page()`: the one empty 404 for everything never given.
    Refused,
    Proxy(Proxy),
}

impl Answer {
    /// Whether the lender sends it only after [`MIN_REFUSAL_MS`]: every answer a lease would
    /// have forwarded (a refusal, a decoy endpoint's).
    pub fn waits(&self) -> bool {
        matches!(
            self,
            Answer::Challenge | Answer::NotSignedIn | Answer::Refused
        )
    }
}

fn origin_url(origin: &str, path: &str) -> String {
    format!("{}{path}", origin.trim_end_matches('/'))
}

/// What answers `method` on `host` at `path` (with its `?query`), with the request's `Cookie`
/// header, at `now_ms`: [`LeaseTable::forward`], and the lease's origin. A lease without an
/// origin answers as an unknown name.
pub fn answer(
    leases: &Leases,
    host: &str,
    method: &str,
    path: &str,
    cookie: &str,
    now_ms: i64,
) -> Answer {
    answer_for(leases, host, method, path, cookie, "", now_ms)
}

/// [`answer`], with the request's `Authorization` header too: a `Bearer` proposer key of the
/// right shape ([`is_proposer_key`]) counts as a session, so it is forwarded to a lease's
/// borrower, which refuses a key it does not know as the lender refuses any name it never
/// gave. A session cookie counts only with a session id's shape (`gate::has_session`): nothing
/// else is forwarded, so nothing else can time a lease against a name never given.
pub fn answer_for(
    leases: &Leases,
    host: &str,
    method: &str,
    path: &str,
    cookie: &str,
    authorization: &str,
    now_ms: i64,
) -> Answer {
    answer_at(
        &pigeon_web_routes::gate::Paths::default(),
        leases,
        host,
        method,
        path,
        cookie,
        authorization,
        now_ms,
    )
}

/// [`answer_for`] for a lender whose gate is at `paths` (`[gate] path`;
/// [`LeaseTable::forward_at`]).
#[allow(clippy::too_many_arguments)]
pub fn answer_at(
    paths: &pigeon_web_routes::gate::Paths,
    leases: &Leases,
    host: &str,
    method: &str,
    path: &str,
    cookie: &str,
    authorization: &str,
    now_ms: i64,
) -> Answer {
    let host = pigeon_web_routes::names::normal_host(host);
    let session = pigeon_web_routes::gate::has_session(cookie) || bearer(authorization);
    let decoy = |path: &str| match paths.endpoint(method, path) {
        Some("challenge") => Answer::Challenge,
        Some(_) => Answer::NotSignedIn,
        None => Answer::Refused,
    };
    let (path, drop_cookies, gated, endpoint) = match leases
        .table
        .forward_at(paths, &host, method, path, session, now_ms)
    {
        Forwarding::Gate => return Answer::Gate,
        Forwarding::GateDecoy { endpoint } => {
            return match endpoint.as_str() {
                "challenge" => Answer::Challenge,
                _ => Answer::NotSignedIn,
            };
        }
        // The own lease is the Worker's to serve in process ([`LeaseTable::is_own`]); one
        // that asks here anyway gets the one refusal, never a forward.
        Forwarding::Refused | Forwarding::Own => return Answer::Refused,
        Forwarding::Forward {
            path, drop_cookies, ..
        } => {
            let gated = leases
                .table
                .rows
                .get(&host)
                .is_some_and(|r| r.face.is_gate());
            (path, drop_cookies, gated, false)
        }
        Forwarding::GateEndpoint {
            path, drop_cookies, ..
        } => (path, drop_cookies, true, true),
    };
    match leases.origins.get(&host) {
        Some(o) => Answer::Proxy(Proxy {
            url: origin_url(&o.origin, &path),
            origin: o.origin.trim_end_matches('/').to_owned(),
            host,
            path,
            drop_cookies,
            gated,
            endpoint,
        }),
        None => decoy(&path),
    }
}

/// Whether `key` has a proposer key's shape: one of [`KEY_PREFIXES`], then [`KEY_BODY_LEN`]
/// base64url characters.
pub fn is_proposer_key(key: &str) -> bool {
    KEY_PREFIXES.iter().any(|p| {
        key.strip_prefix(p).is_some_and(|b| {
            b.len() == KEY_BODY_LEN
                && b.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        })
    })
}

/// Whether `authorization` holds a `Bearer` proposer key ([`is_proposer_key`]; whether it is
/// live is the borrower's to check).
fn bearer(authorization: &str) -> bool {
    authorization
        .trim()
        .split_once(' ')
        .is_some_and(|(kind, key)| {
            kind.eq_ignore_ascii_case("bearer") && is_proposer_key(key.trim())
        })
}

/// A message handed over to a lease's origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handover {
    /// `<origin>/_pigeon/mail`.
    pub url: String,
    /// The lent host, lowercase.
    pub host: String,
    /// The lease's copy, as configured ([`FORWARD_TO_BINDING`] unresolved).
    pub forward_to: Option<String>,
}

/// Where mail for `recipient` goes at `now_ms`: [`LeaseTable::forward_mail`], and the lease's
/// origin; `None` for anything else (an unknown address answers as one never given).
pub fn mail(leases: &Leases, recipient: &str, now_ms: i64) -> Option<Handover> {
    match leases.table.forward_mail(recipient, now_ms) {
        MailForwarding::Forward { domain, .. } => {
            let o = leases.origins.get(&domain)?;
            Some(Handover {
                url: origin_url(&o.origin, MAIL_PATH),
                host: domain,
                forward_to: o.forward_to.clone(),
            })
        }
        // The own lease's mail is the Worker's own (`LeaseTable::forward_mail` says so).
        MailForwarding::Own { .. } | MailForwarding::NotFound => None,
    }
}

/// Whether mail for `to` is for a name under the zone rather than the zone itself: everything
/// at `primary` is the lender's own (`email.receive`'s); anything else under its zone is for a
/// lent name, and goes by [`mail`].
pub fn lent_recipient(to: &str, primary: &str) -> bool {
    let to = to.trim().trim_matches(['<', '>']);
    match to.rsplit_once('@') {
        Some((_, domain)) => !domain
            .trim_end_matches('.')
            .eq_ignore_ascii_case(primary.trim_end_matches('.')),
        None => false,
    }
}

/// Where a lease's copy of its mail goes: its `forward_to`, [`FORWARD_TO_BINDING`] filled from
/// `var("FORWARD_TO")`; none when unset or empty.
pub fn copy_to(forward_to: Option<&str>, var: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let f = forward_to?.trim();
    let value = if f == FORWARD_TO_BINDING {
        var("FORWARD_TO")?
    } else {
        f.to_owned()
    };
    let value = value.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

/// One step of a message's copies: handed over to a lease of this lender, or forwarded out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Copy {
    /// To a lent name of this lender: handed over signed, as its own mail is, addressed `to`.
    /// Email Routing refuses to forward a message to the Worker that received it, and every
    /// lent name's mail is routed to that Worker.
    HandOver { lease: Handover, to: String },
    /// To an address outside: forwarded by Email Routing.
    Forward(String),
}

/// How many copies one message makes at most.
pub const MAX_COPIES: usize = 4;

/// Where the copies of one message go, in order, starting with `first` (the copy address a
/// lease or the space names): a lent name of this lender is handed over, and its own copy
/// followed in turn; the first address outside is forwarded and ends the chain. A lease already
/// reached (`reached`, the hosts the message was handed to) is not handed to again, so a
/// copy chain that comes back ends there.
pub fn copies(
    leases: &Leases,
    first: Option<String>,
    reached: &[String],
    var: &dyn Fn(&str) -> Option<String>,
    now_ms: i64,
) -> Vec<Copy> {
    let mut out = Vec::new();
    let mut reached: Vec<String> = reached.iter().map(|h| h.to_ascii_lowercase()).collect();
    let mut next = first;
    while let Some(to) = next.take() {
        if out.len() >= MAX_COPIES {
            break;
        }
        match mail(leases, &to, now_ms) {
            Some(lease) => {
                if reached.contains(&lease.host) {
                    break;
                }
                reached.push(lease.host.clone());
                next = copy_to(lease.forward_to.as_deref(), var);
                out.push(Copy::HandOver { lease, to });
            }
            None => out.push(Copy::Forward(to)),
        }
    }
    out
}

/// Headers never passed on to the origin: the visitor's `X-Pigeon-*` (the lender signs its
/// own), the host and length (set by the fetch), Cloudflare's own and the cookies (passed
/// filtered, once).
fn dropped(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("x-pigeon-")
        || n.starts_with("cf-")
        || matches!(
            n.as_str(),
            "host" | "content-length" | "cookie" | "connection"
        )
}

/// The headers sent to the origin: `incoming` without what [`dropped`] names, the cookies
/// without `drop_cookies`, then `signed` (the [`Lender::headers`]).
pub fn request_headers(
    incoming: &[(String, String)],
    drop_cookies: &[String],
    signed: Vec<(String, String)>,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = incoming
        .iter()
        .filter(|(k, _)| !dropped(k))
        .cloned()
        .collect();
    let cookies: Vec<&str> = incoming
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        .map(|(_, v)| v.as_str())
        .collect();
    let kept = request_cookies(&cookies.join("; "), drop_cookies);
    if !kept.is_empty() {
        out.push(("cookie".into(), kept));
    }
    out.extend(signed);
    out
}

/// The headers sent back to the visitor: every `Set-Cookie` with a `Domain` dropped, and a
/// `Location` on the origin moved to the lent host.
pub fn response_headers(
    incoming: &[(String, String)],
    origin: &str,
    host: &str,
) -> Vec<(String, String)> {
    let origin = origin.trim_end_matches('/');
    incoming
        .iter()
        .filter(|(k, v)| !k.eq_ignore_ascii_case("set-cookie") || set_cookie_passes(v))
        .map(|(k, v)| {
            if k.eq_ignore_ascii_case("location")
                && let Some(rest) = v.strip_prefix(origin)
                && (rest.is_empty() || rest.starts_with(['/', '?', '#']))
            {
                (k.clone(), format!("https://{host}{rest}"))
            } else {
                (k.clone(), v.clone())
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
