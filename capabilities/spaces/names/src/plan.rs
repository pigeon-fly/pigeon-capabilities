//! The lender's and the borrower's plan inputs, as data `spaces.plan` and the Workers consume
//! (design.md, "How a lent name is served").
//!
//! - **The lender**: per zone with a lease, one wildcard DNS record and one wildcard Worker
//!   route, so no lent name appears in DNS or certificate transparency logs; and the lease
//!   table its Worker looks a host up in ([`LeaseTable::forward`]).
//! - **The borrower**: each borrowed name as a zone of its route table, with what its lease
//!   allows (`web.routes`' `borrowed_for`), and the [`Limits`] of a borrowed zone, checked
//!   against its record ([`check_borrower`]).
//!
//! Forwarded traffic (open question 19, decided): the lender's Worker forwards to the
//! borrower's protected origin, as platform subdomains are today. TLS ends at the lender's
//! zone, so the lender can see what it forwards; the lease card says so and both owners
//! approve it. The Worker keeps what it forwards apart: GET and HEAD everywhere, other methods
//! only to the Worker's own paths and, when the console is lent, its API; the lender's own
//! zone-wide cookies are dropped from requests and a borrower's `Set-Cookie` with a `Domain`
//! is dropped from answers.

use std::collections::BTreeMap;

use pigeon_kit::{Problem, Problems};
use pigeon_spaces::{Mount, Record};
use pigeon_web_routes::names::{CONSOLE_API, in_zone, normal_host, under};
use pigeon_web_routes::{Face, Use, Zone, gate};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::lease::{Lease, leases_of, rows_of};
use pigeon_spaces::record::LENT_MAIL_LOCAL;

/// The address a wildcard record points at: proxied, so only the Worker route answers.
pub const WILDCARD_CONTENT: &str = "100::";
/// The console's path on a borrowed name.
pub const CONSOLE_PATH: &str = "/console/";
/// The Worker's own paths, which a visitor's sign-in posts to.
pub const OWN_PATH: &str = "/_pigeon/";
/// Federation's endpoints on a borrowed name (another platform's token exchange and calls):
/// a `POST` here carries its own proof, so a lease forwards it without a gate session, and the
/// borrower refuses it (`web.routes::gate::refused_page`) when the proof does not hold.
pub const FEDERATION_PATH: &str = "/_pigeon/federation/";

/// The MX hosts Email Routing writes for a mail domain, with their priorities.
pub const MAIL_MX: [(&str, u16); 3] = [
    ("route1.mx.cloudflare.net", 51),
    ("route2.mx.cloudflare.net", 96),
    ("route3.mx.cloudflare.net", 29),
];
/// The SPF record Email Routing writes for a mail domain.
pub const MAIL_SPF: &str = "v=spf1 include:_spf.mx.cloudflare.net ~all";

/// One DNS record the plan adds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsRecord {
    /// `*.example.test`.
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub content: String,
    pub proxied: bool,
    /// An MX's priority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<u16>,
}

impl DnsRecord {
    fn aaaa(name: String) -> Self {
        DnsRecord {
            name,
            kind: "AAAA".into(),
            content: WILDCARD_CONTENT.into(),
            proxied: true,
            priority: None,
        }
    }

    /// The MX and SPF records Email Routing writes for mail at `name`.
    pub fn mail(name: &str) -> Vec<Self> {
        let mut out: Vec<DnsRecord> = MAIL_MX
            .iter()
            .map(|(host, priority)| DnsRecord {
                name: name.to_owned(),
                kind: "MX".into(),
                content: (*host).to_owned(),
                proxied: false,
                priority: Some(*priority),
            })
            .collect();
        out.push(DnsRecord {
            name: name.to_owned(),
            kind: "TXT".into(),
            content: MAIL_SPF.into(),
            proxied: false,
            priority: None,
        });
        out
    }
}

/// One Worker route.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerRoute {
    /// `*.example.test/*`.
    pub pattern: String,
    pub worker: String,
}

/// A zone the lender lends from: its wildcard record and route.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wildcard {
    pub zone: String,
    pub dns: DnsRecord,
    pub route: WorkerRoute,
}

/// One row of the lease table: where the lender's Worker forwards a lent name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    /// The borrowing space: the host maps it to its protected origin and origin key.
    pub to: String,
    #[serde(rename = "for")]
    pub uses: Vec<Use>,
    /// What the name shows: the gate (the default) or the site (the borrower's `[[borrow]]`).
    #[serde(default, skip_serializing_if = "Face::is_gate")]
    pub face: Face,
    /// The day it ends at the start of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<pigeon_kit::Day>,
    /// The lender's own lease (its own id on its own zone): served by its own Worker in
    /// process, never forwarded ([`Forwarding::Own`], [`MailForwarding::Own`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own: bool,
    /// A zone lender's row: the registry whose delegation must cover it
    /// ([`LeaseTable::delegated`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry: Option<String>,
}

impl Row {
    /// Whether it serves the web: a site or the console.
    pub fn web(&self) -> bool {
        self.uses.contains(&Use::Site) || self.uses.contains(&Use::Console)
    }
}

/// What the lender's Worker does with a message Email Routing hands it for a lent name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum MailForwarding {
    /// Hand the raw message, over HTTPS with the origin key, to `to`'s protected origin as mail
    /// for `address` (`mail@<name>.<zone>`, its `+tag` dropped) at `domain` (the lent name).
    Forward {
        to: String,
        domain: String,
        address: String,
        recipient: String,
    },
    /// The lender's own lease (`mail@<own id>.<zone>`): the lender's Worker keeps the message
    /// itself, as mail at its own apex, and forwards it with the space's own `email.receive`
    /// forward. No handover, no signature.
    Own {
        domain: String,
        address: String,
        recipient: String,
    },
    /// The same answer as for an address never given: not a lent name with mail, another
    /// local part, or expired.
    NotFound,
}

/// The local part `local` names, without its `+tag`: `None` unless it is an address's form
/// (`a` or `a+tag`).
fn base_local(local: &str) -> Option<&str> {
    let (base, tag) = match local.split_once('+') {
        Some((b, t)) => (b, Some(t)),
        None => (local, None),
    };
    let tag_ok = tag.is_none_or(|t| {
        !t.is_empty()
            && t.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-+".contains(&b))
    });
    (tag_ok && !base.is_empty()).then_some(base)
}

/// The lender's lease table, by full host. Only whole leases (both records hold their half).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseTable {
    #[serde(default)]
    pub rows: BTreeMap<String, Row>,
    /// Cookie names the lender's zone sets for the whole zone: dropped from forwarded
    /// requests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lender_cookies: Vec<String>,
}

/// What the lender's Worker does with a request for a name under its lending zones.
///
/// No enumeration: a name lent with face `gate` (the default) answers exactly as an unknown,
/// expired or never-given one. Everything is refused with the one empty 404
/// ([`Forwarding::Refused`], `web.routes::gate::refused_page`) but the sign-in page at
/// `web.routes::gate::PATH` and its assets, which the lender answers itself for every name
/// ([`Forwarding::Gate`]), and the gate's endpoints, of the same shape whoever answers them
/// (forwarded to the borrower for a lease, [`Forwarding::GateEndpoint`]; answered by the lender
/// itself otherwise, [`Forwarding::GateDecoy`]). Only a name lent with face `site` shows that
/// it exists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Forwarding {
    /// Forward to `to`'s protected origin with its origin key, the path and query unchanged;
    /// drop `drop_cookies` from the request and any `Set-Cookie` with a `Domain` from the
    /// answer. For a `gate` lease, only with a gate session cookie of a session id's shape (or
    /// a proposer key, `lend::answer_for`), or for a `POST` under [`FEDERATION_PATH`]; the
    /// borrower checks it and refuses when it does not hold.
    Forward {
        to: String,
        path: String,
        drop_cookies: Vec<String>,
        strip_domain_cookies: bool,
    },
    /// A `gate` lease's endpoint (`POST` [`gate::CHALLENGE`], [`gate::VERIFY`],
    /// [`gate::ENROL_OPTIONS`] or [`gate::ENROL`]): forwarded as [`Forwarding::Forward`] is.
    GateEndpoint {
        to: String,
        path: String,
        drop_cookies: Vec<String>,
        strip_domain_cookies: bool,
    },
    /// The lender answers the sign-in page itself: `web.routes::gate::page_for(method, path)`,
    /// byte for byte, for `GET` or `HEAD` of [`gate::PATH`], [`gate::JS`] or [`gate::CSS`]; on
    /// every name under the zone, a lease's included, whatever its session or face.
    Gate,
    /// The lender answers a gate endpoint itself, of the same shape as a borrower's: a fresh
    /// challenge (`gate::challenge`) for `challenge`, `gate::refused()` for `verify`,
    /// `enrol_options` and `enrol` (as a borrower answers a wrong, expired or used code).
    GateDecoy { endpoint: String },
    /// The one refusal, `web.routes::gate::refused_page()`: a name never given, unknown or
    /// expired; a `gate` lease without a session; a method a lease does not carry.
    Refused,
    /// The lender's own lease: its Worker serves the name in process, as it serves a name it
    /// borrows (console, gate and site); nothing is forwarded or signed.
    Own,
}

impl LeaseTable {
    /// What answers `method` on `host` at `path` at `now_ms`; `session` is whether the
    /// request carries a gate session cookie of a session id's shape
    /// (`web.routes::gate::has_session`).
    pub fn forward(
        &self,
        host: &str,
        method: &str,
        path: &str,
        session: bool,
        now_ms: i64,
    ) -> Forwarding {
        self.forward_at(&gate::Paths::default(), host, method, path, session, now_ms)
    }

    /// [`LeaseTable::forward`] for a lender whose gate is at `paths` (`[gate] path`): the
    /// sign-in page and its endpoints are recognised there, on every name under the zone. A
    /// name never given, or not leased, is answered as `refuse` whatever the lender's own hosts
    /// do; a lease is forwarded and its borrower's `[gate]` decides, its gate at the same path.
    pub fn forward_at(
        &self,
        paths: &gate::Paths,
        host: &str,
        method: &str,
        path: &str,
        session: bool,
        now_ms: i64,
    ) -> Forwarding {
        let host = normal_host(host);
        let path = if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("/{path}")
        };
        let bare = path.split(['?', '#']).next().unwrap_or("/");
        let method = method.to_ascii_uppercase();
        if paths.is_page(&method, bare) {
            return Forwarding::Gate;
        }
        let endpoint = paths.endpoint(&method, bare);
        let row = self
            .rows
            .get(&host)
            .filter(|r| r.web() && r.until.is_none_or(|u| now_ms < u.start_ms()));
        if row.is_some_and(|r| r.own) {
            return Forwarding::Own;
        }
        let Some(row) = row else {
            return match endpoint {
                Some(e) => Forwarding::GateDecoy {
                    endpoint: e.to_owned(),
                },
                None => Forwarding::Refused,
            };
        };
        let gated = row.face.is_gate();
        if gated && endpoint.is_some() {
            return Forwarding::GateEndpoint {
                to: row.to.clone(),
                path,
                drop_cookies: self.lender_cookies.clone(),
                strip_domain_cookies: true,
            };
        }
        let federation = method == "POST" && under(bare, FEDERATION_PATH);
        if gated && !session && !federation {
            return Forwarding::Refused;
        }
        let allowed = match method.as_str() {
            "GET" | "HEAD" => true,
            "POST" if under(bare, OWN_PATH) => true,
            "POST" | "PUT" | "PATCH" | "DELETE" => {
                row.uses.contains(&Use::Console)
                    && (under(bare, CONSOLE_API) || under(bare, CONSOLE_PATH))
            }
            _ => false,
        };
        if !allowed {
            return Forwarding::Refused;
        }
        Forwarding::Forward {
            to: row.to.clone(),
            path,
            drop_cookies: self.lender_cookies.clone(),
            strip_domain_cookies: true,
        }
    }
}

impl LeaseTable {
    /// What answers mail for `recipient` at `now_ms`: the borrower only for
    /// `mail@<name>.<zone>` (or `mail+tag@`) of a name lent for mail and unexpired; anything
    /// else, the same [`MailForwarding::NotFound`] as a name never given.
    pub fn forward_mail(&self, recipient: &str, now_ms: i64) -> MailForwarding {
        let r = recipient
            .trim()
            .trim_matches(['<', '>'])
            .to_ascii_lowercase();
        let Some((local, domain)) = r.rsplit_once('@') else {
            return MailForwarding::NotFound;
        };
        let domain = domain.trim_end_matches('.');
        let Some(row) = self.rows.get(domain) else {
            return MailForwarding::NotFound;
        };
        if !row.uses.contains(&Use::Mail) || row.until.is_some_and(|u| now_ms >= u.start_ms()) {
            return MailForwarding::NotFound;
        }
        match base_local(local) {
            Some(base) if base == LENT_MAIL_LOCAL && row.own => MailForwarding::Own {
                domain: domain.to_owned(),
                address: format!("{base}@{domain}"),
                recipient: format!("{local}@{domain}"),
            },
            Some(base) if base == LENT_MAIL_LOCAL => MailForwarding::Forward {
                to: row.to.clone(),
                domain: domain.to_owned(),
                address: format!("{base}@{domain}"),
                recipient: format!("{local}@{domain}"),
            },
            _ => MailForwarding::NotFound,
        }
    }
}

impl LeaseTable {
    /// Whether `host` is the lender's own lease, unexpired at `now_ms`: its Worker serves it
    /// in process.
    pub fn is_own(&self, host: &str, now_ms: i64) -> bool {
        self.rows
            .get(&normal_host(host))
            .is_some_and(|r| r.own && r.until.is_none_or(|u| now_ms < u.start_ms()))
    }

    /// The table as `lender` may serve it under its registry's `statements`: every row that
    /// names a registry kept only while a statement covers it
    /// ([`check_covered`](crate::delegation::check_covered): its label, `to`, this lender, its
    /// zone and its uses within). A row whose statement is gone or narrower is dropped, so it
    /// answers and refuses mail exactly as a name never given. Rows without a registry are
    /// kept as they are.
    pub fn delegated(&self, lender: &str, statements: &[crate::delegation::Delegation]) -> Self {
        let rows = self
            .rows
            .iter()
            .filter(|(host, row)| {
                row.registry.is_none() || {
                    let (label, zone) = host.split_once('.').unwrap_or((host.as_str(), ""));
                    let uses: Vec<String> = row
                        .uses
                        .iter()
                        .map(|u| crate::lease::use_word(*u).to_owned())
                        .collect();
                    crate::delegation::check_covered(
                        label, zone, &row.to, &uses, lender, statements,
                    )
                    .is_ok()
                }
            })
            .map(|(h, r)| (h.clone(), r.clone()))
            .collect();
        LeaseTable {
            rows,
            lender_cookies: self.lender_cookies.clone(),
        }
    }
}

/// A request's `Cookie` header without the cookies named in `drop`.
pub fn request_cookies(header: &str, drop: &[String]) -> String {
    header
        .split(';')
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .filter(|c| {
            let name = c.split('=').next().unwrap_or_default().trim();
            !drop.iter().any(|d| d == name)
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Whether a borrower's `Set-Cookie` may pass to the visitor: never with a `Domain`, which
/// would reach the lender's zone and its other names.
pub fn set_cookie_passes(header: &str) -> bool {
    !header.split(';').skip(1).any(|attr| {
        attr.trim()
            .split('=')
            .next()
            .is_some_and(|k| k.trim().eq_ignore_ascii_case("domain"))
    })
}

/// A name lent for mail, as the lender's account receives it: Email Routing on for the name
/// (a mail domain of the zone, with the MX and SPF records the provider writes at it, and its
/// DKIM key), an explicit proxied `AAAA 100::` at the name (an explicit record there stops the
/// wildcard covering it, so the web would stop answering without it), and one literal rule per
/// address's rule (`mail@<name>.<zone>`) to the lender's Worker, which hands the message over.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailName {
    /// `rough-pear.example.test`: the mail domain.
    pub host: String,
    pub zone: String,
    /// The borrower.
    pub to: String,
    /// The AAAA record at the name.
    pub dns: DnsRecord,
    /// The records Email Routing writes at the name: its three MX and SPF (no DKIM key on a
    /// subdomain).
    pub routing: Vec<DnsRecord>,
    /// `*.<name>.<zone>`: the zone's wildcard mirrored under the name (`AAAA 100::` proxied,
    /// the MX and SPF), so a child of a lent name answers as a child of a guess does.
    pub children: Vec<DnsRecord>,
    /// The one rule's matcher: `mail@rough-pear.example.test`.
    pub rule: String,
    /// The Worker each rule sends to: the lender's.
    pub worker: String,
}

/// Per zone with a name lent for mail: `*.<zone>` MX and SPF records equal to a lent name's, so
/// a guessed name's MX and SPF answers are a lent one's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailMirror {
    pub zone: String,
    pub records: Vec<DnsRecord>,
}

/// The lender's plan input.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LenderPlan {
    pub space: String,
    /// One per zone with a whole lease for a site or the console.
    pub wildcards: Vec<Wildcard>,
    pub table: LeaseTable,
    /// Each name lent for mail.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mail: Vec<MailName>,
    /// Each zone with a name lent for mail.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrors: Vec<MailMirror>,
    /// Halves (a lend the borrower does not hold), and expired leases left out.
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub notes: Problems,
}

/// The lender's plan input: for each zone it lends from, the wildcard record and route on its
/// Worker; the lease table of its whole, unexpired leases on `today`. `lender_cookies` are the
/// cookie names its zone sets for the whole zone. A row with `for = []` (a registration) plans
/// nothing; the space's own lease (`Lend::own_lease`) is whole without a borrower's row, its
/// mail ruled to the space's own Worker as any lease's.
pub fn lender_plan(
    lender: &Record,
    borrowers: &[Record],
    lender_cookies: &[String],
    today: pigeon_kit::Day,
) -> Result<LenderPlan, Problems> {
    let worker = lender
        .worker
        .clone()
        .or_else(|| pigeon_spaces::check::worker_for(lender))
        .ok_or_else(|| {
            Problems::one(Problem::error(
                codes::ZONE,
                format!("{} has no Worker to serve its lent names", lender.id),
            ))
        })?;
    let mut notes = Problems::new();
    let mut table = LeaseTable {
        rows: BTreeMap::new(),
        lender_cookies: lender_cookies.to_vec(),
    };
    let mut zones = Vec::new();
    let mut mail = Vec::new();
    let mut mail_zones: Vec<String> = Vec::new();
    for (lease, whole, row) in rows_of(lender, borrowers) {
        let host = lease.host();
        // A registration that serves nothing (`for = []`): no row, no note, nothing planned.
        if lease.uses.is_empty() {
            continue;
        }
        if !whole {
            notes.push(
                Problem::note(
                    codes::HALF,
                    format!(
                        "{host} is lent, but {} does not hold it yet: not forwarded",
                        lease.borrower
                    ),
                )
                .with("host", host.as_str()),
            );
            continue;
        }
        if lease.expired(today) {
            notes.push(
                Problem::note(codes::UNTIL, format!("{host} has expired: not forwarded"))
                    .with("host", host.as_str()),
            );
            continue;
        }
        let web = lease.uses.contains(&Use::Site) || lease.uses.contains(&Use::Console);
        if web && !zones.contains(&lease.zone) {
            zones.push(lease.zone.clone());
        }
        if lease.mail() {
            if !mail_zones.contains(&lease.zone) {
                mail_zones.push(lease.zone.clone());
            }
            mail.push(MailName {
                dns: DnsRecord::aaaa(host.clone()),
                routing: DnsRecord::mail(&host),
                children: {
                    let child = format!("*.{host}");
                    let mut c = vec![DnsRecord::aaaa(child.clone())];
                    c.extend(DnsRecord::mail(&child));
                    c
                },
                rule: lease.mail_address().unwrap_or_default(),
                worker: worker.clone(),
                host: host.clone(),
                zone: lease.zone.clone(),
                to: lease.borrower.clone(),
            });
        }
        table.rows.insert(
            host,
            Row {
                to: lease.borrower.clone(),
                uses: lease.uses.clone(),
                face: lease.face,
                until: lease.until,
                own: row.own_lease(&lender.id),
                registry: row.registry.clone(),
            },
        );
    }
    zones.sort();
    mail_zones.sort();
    mail.sort_by(|a, b| a.host.cmp(&b.host));
    let mirrors = mail_zones
        .into_iter()
        .map(|zone| MailMirror {
            records: DnsRecord::mail(&format!("*.{zone}")),
            zone,
        })
        .collect();
    let wildcards = zones
        .into_iter()
        .map(|zone| Wildcard {
            dns: DnsRecord::aaaa(format!("*.{zone}")),
            route: WorkerRoute {
                pattern: format!("*.{zone}/*"),
                worker: worker.clone(),
            },
            zone,
        })
        .collect();
    Ok(LenderPlan {
        space: lender.id.clone(),
        wildcards,
        table,
        mail,
        mirrors,
        notes,
    })
}

/// What a borrowed name may and may not serve.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub host: String,
    pub lender: String,
    #[serde(rename = "for")]
    pub uses: Vec<Use>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<pigeon_kit::Day>,
    /// A site at the name, when `for` has `site`.
    pub site: bool,
    /// The console, at a path only (`/console/`), when `for` has `console`.
    pub console_path: bool,
    /// Names under it (`a.rough-pear.example.test`): never; a wildcard certificate covers
    /// one level.
    pub subdomains: bool,
    /// Mail at the name, when `for` has `mail`: received by the lender's Email Routing and
    /// handed over by its Worker.
    pub mail: bool,
    /// The one address mail is received at: `mail@rough-pear.example.test`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// Lending it onward: never.
    pub lend: bool,
    /// Cookies with a `Domain`: never; they are dropped on the way out.
    pub domain_cookies: bool,
    /// TLS ends at the lender's zone: the lender can see the traffic it forwards.
    pub seen_by_lender: bool,
}

impl Limits {
    pub fn of(lease: &Lease) -> Self {
        Limits {
            host: lease.host(),
            lender: lease.lender.clone(),
            uses: lease.uses.clone(),
            until: lease.until,
            site: lease.uses.contains(&Use::Site),
            console_path: lease.uses.contains(&Use::Console),
            subdomains: false,
            mail: lease.mail(),
            address: lease.mail_address(),
            lend: false,
            domain_cookies: false,
            seen_by_lender: true,
        }
    }
}

/// The borrower's plan input.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BorrowerPlan {
    pub space: String,
    /// Each borrowed name as a zone of its route table.
    pub zones: Vec<Zone>,
    pub limits: Vec<Limits>,
    /// Borrowed names no lender's record lends it, left out.
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub notes: Problems,
}

/// The borrower's plan input on `today`: its whole, unexpired leases among `lenders`' records,
/// as zones and limits. Its record must keep within them ([`check_borrower`]).
pub fn borrower_plan(
    borrower: &Record,
    lenders: &[Record],
    today: pigeon_kit::Day,
) -> BorrowerPlan {
    let me = std::slice::from_ref(borrower);
    let leases: Vec<Lease> = lenders
        .iter()
        .flat_map(|l| leases_of(l, me))
        .filter(|(l, whole)| *whole && l.borrower == borrower.id && !l.expired(today))
        .map(|(l, _)| l)
        .collect();
    let mut notes = Problems::new();
    for b in &borrower.borrow {
        if !leases
            .iter()
            .any(|l| l.host().eq_ignore_ascii_case(&b.name))
        {
            notes.push(
                Problem::note(
                    codes::HALF,
                    format!("{} is not lent to this space now: not served", b.name),
                )
                .with("host", b.name.as_str()),
            );
        }
    }
    BorrowerPlan {
        space: borrower.id.clone(),
        zones: leases
            .iter()
            .map(|l| Zone {
                name: l.host(),
                primary: false,
                borrowed_for: Some(l.uses.clone()),
                face: l.face,
            })
            .collect(),
        limits: leases.iter().map(Limits::of).collect(),
        notes,
    }
}

fn limit(at: String, message: String) -> Problem {
    Problem::error(codes::LIMIT, message).at_path(at)
}

/// Every way `borrower`'s record goes beyond its borrowed names' `limits`: a host under a
/// borrowed name, a site where the lease has none, the console on a borrowed name other than
/// at a path or without the lease's leave, and a borrowed name lent onward.
pub fn check_borrower(borrower: &Record, limits: &[Limits]) -> Problems {
    let mut out = Problems::new();
    let find = |host: &str| -> Option<(&Limits, bool)> {
        let host = host.to_ascii_lowercase();
        limits.iter().find_map(|l| {
            if host == l.host {
                Some((l, true))
            } else if in_zone(&host, &l.host) {
                Some((l, false))
            } else {
                None
            }
        })
    };
    for (i, r) in borrower.routes.iter().enumerate() {
        for (j, h) in r.hosts.iter().enumerate() {
            match find(h) {
                Some((l, false)) => out.push(limit(
                    format!("route.{i}.hosts.{j}"),
                    format!("{h} is under {}, which serves at its own name only", l.host),
                )),
                Some((l, true)) if r.site.is_some() && !l.site => out.push(limit(
                    format!("route.{i}.site"),
                    format!("{} is not lent for a site", l.host),
                )),
                _ => {}
            }
        }
    }
    for (i, a) in borrower.access.iter().enumerate() {
        for (j, h) in a.hosts.iter().enumerate() {
            if let Some((l, false)) = find(h) {
                out.push(limit(
                    format!("access.{i}.hosts.{j}"),
                    format!("{h} is under {}, which serves at its own name only", l.host),
                ));
            }
        }
    }
    match pigeon_spaces::console(borrower) {
        Ok(Some(Mount::Subdomain { subdomain, zone })) => {
            if let Some(z) = zone.as_deref()
                && let Some((l, _)) = find(z)
            {
                out.push(limit(
                    format!("capabilities.{}.options", pigeon_spaces::record::CONSOLE),
                    format!("{subdomain}.{z} is under {}: on a borrowed name the console mounts at a path", l.host),
                ));
            }
        }
        Ok(Some(Mount::Path { host: Some(h), .. })) => match find(&h) {
            Some((l, true)) if !l.console_path => out.push(limit(
                format!("capabilities.{}.options", pigeon_spaces::record::CONSOLE),
                format!("{} is not lent for the console", l.host),
            )),
            Some((l, false)) => out.push(limit(
                format!("capabilities.{}.options", pigeon_spaces::record::CONSOLE),
                format!("{h} is under {}, which serves at its own name only", l.host),
            )),
            _ => {}
        },
        _ => {}
    }
    if let Some(domain) = mail_domain(borrower, limits)
        && let Some((l, own)) = find(&domain)
    {
        let at = format!("capabilities.{}.options", pigeon_spaces::record::RECEIVE);
        if !own {
            out.push(limit(
                at,
                format!(
                    "{domain} is under {}, which receives mail at its own name only",
                    l.host
                ),
            ));
        } else if !l.mail {
            out.push(limit(at, format!("{} is not lent for mail", l.host)));
        } else {
            let listed: Vec<String> = mail_options(borrower)
                .and_then(|o| o.get("addresses"))
                .and_then(|a| a.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str())
                        .map(str::to_ascii_lowercase)
                        .collect()
                })
                .unwrap_or_default();
            for a in listed {
                if a != LENT_MAIL_LOCAL {
                    out.push(limit(
                        at.clone(),
                        format!(
                            "{a}@{}: a lent name receives mail at {LENT_MAIL_LOCAL}@ only",
                            l.host
                        ),
                    ));
                }
            }
        }
    }
    for (i, l) in borrower.lend.iter().enumerate() {
        let lent_under = l.zone.as_deref().and_then(find).is_some();
        if lent_under {
            out.push(
                Problem::error(
                    codes::ONWARD,
                    format!(
                        "`{}` would be lent under a borrowed name: never lent onward",
                        l.name
                    ),
                )
                .at_path(format!("lend.{i}.zone")),
            );
        }
    }
    out
}

fn mail_options(record: &Record) -> Option<&serde_json::Map<String, serde_json::Value>> {
    record
        .capabilities
        .get(pigeon_spaces::record::RECEIVE)
        .map(|s| &s.options)
}

/// The domain a space receives mail on, when it turns `email.receive` on: its `domain` option,
/// else its primary zone, else (no zone of its own) the first name lent to it for mail.
pub fn mail_domain(record: &Record, limits: &[Limits]) -> Option<String> {
    let options = mail_options(record)?;
    options
        .get("domain")
        .and_then(|d| d.as_str())
        .map(str::to_owned)
        .or_else(|| record.primary_zone().map(str::to_owned))
        .or_else(|| limits.iter().find(|l| l.mail).map(|l| l.host.clone()))
        .map(|d| d.trim_end_matches('.').to_ascii_lowercase())
}
