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
use pigeon_web_routes::{Use, Zone};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::lease::{Lease, leases_of};

/// The address a wildcard record points at: proxied, so only the Worker route answers.
pub const WILDCARD_CONTENT: &str = "100::";
/// The console's path on a borrowed name.
pub const CONSOLE_PATH: &str = "/console/";
/// The Worker's own paths, which a visitor's sign-in posts to.
pub const OWN_PATH: &str = "/_pigeon/";

/// One DNS record the plan adds, never deletes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsRecord {
    /// `*.example.test`.
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub content: String,
    pub proxied: bool,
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
    /// The day it ends at the start of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<pigeon_kit::Day>,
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

/// What the lender's Worker does with a request for a lent name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Forwarding {
    /// Forward to `to`'s protected origin with its origin key, the path and query unchanged;
    /// drop `drop_cookies` from the request and any `Set-Cookie` with a `Domain` from the
    /// answer.
    Forward {
        to: String,
        path: String,
        drop_cookies: Vec<String>,
        strip_domain_cookies: bool,
    },
    /// The same answer as a name never given: unknown, expired, or a method the lease does
    /// not carry.
    NotFound,
}

impl LeaseTable {
    /// What answers `method` on `host` at `path` at `now_ms`.
    pub fn forward(&self, host: &str, method: &str, path: &str, now_ms: i64) -> Forwarding {
        let host = normal_host(host);
        let Some(row) = self.rows.get(&host) else {
            return Forwarding::NotFound;
        };
        if row.until.is_some_and(|u| now_ms >= u.start_ms()) {
            return Forwarding::NotFound;
        }
        let path = if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("/{path}")
        };
        let bare = path.split(['?', '#']).next().unwrap_or("/");
        let method = method.to_ascii_uppercase();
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
            return Forwarding::NotFound;
        }
        Forwarding::Forward {
            to: row.to.clone(),
            path,
            drop_cookies: self.lender_cookies.clone(),
            strip_domain_cookies: true,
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

/// The lender's plan input.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LenderPlan {
    pub space: String,
    /// One per zone with a whole lease.
    pub wildcards: Vec<Wildcard>,
    pub table: LeaseTable,
    /// Halves (a lend the borrower does not hold), and expired leases left out.
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub notes: Problems,
}

/// The lender's plan input: for each zone it lends from, the wildcard record and route on its
/// Worker; the lease table of its whole, unexpired leases on `today`. `lender_cookies` are the
/// cookie names its zone sets for the whole zone.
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
    for (lease, whole) in leases_of(lender, borrowers) {
        let host = lease.host();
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
        if !zones.contains(&lease.zone) {
            zones.push(lease.zone.clone());
        }
        table.rows.insert(
            host,
            Row {
                to: lease.borrower.clone(),
                uses: lease.uses.clone(),
                until: lease.until,
            },
        );
    }
    zones.sort();
    let wildcards = zones
        .into_iter()
        .map(|zone| Wildcard {
            dns: DnsRecord {
                name: format!("*.{zone}"),
                kind: "AAAA".into(),
                content: WILDCARD_CONTENT.into(),
                proxied: true,
            },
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
    /// Mail: not yet; it needs MX records in the lender's zone.
    pub mail: bool,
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
            mail: false,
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
