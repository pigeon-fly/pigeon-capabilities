//! The record's own rules: every problem with a record, as [`Problems`] with codes and the path of the field.
//!
//! What a record's parts mean is checked where they are used: the route table's overlaps and
//! reserved paths by `web.routes`, capabilities' pins, placements and options by
//! `spaces.catalogue::resolve`, a lent name's words by `spaces.names`. Here: the shape, and the
//! claims a record makes against the other spaces'.

use std::collections::BTreeSet;

use pigeon_kit::address::{SpaceRef, ToolRef};
use pigeon_kit::address::{valid_component, valid_space_id};
use pigeon_kit::{Problem, Problems, Requirement, codes as kit};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::record::{
    ALL_APPS, Account, CONSOLE, LEASE_USES, MAX_MAIL_DOMAINS, Mount, Record, Repo, Route, Who,
    in_zone,
};

/// The most routes one record may hold.
pub const MAX_ROUTES: usize = 64;
/// The most `[[access]]` rows.
pub const MAX_ACCESS: usize = 64;
/// The most `[[share]]` or `[[accept]]` rows.
pub const MAX_GRANTS: usize = 16;
/// The statuses a redirect may answer with.
pub const REDIRECT_STATUSES: [u16; 4] = [301, 302, 307, 308];

/// What a record is checked against: the platform's own names, from the host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rules {
    /// The zone that belongs to the platform.
    pub platform_zone: String,
    /// Labels of the platform zone that nobody may take.
    pub reserved_labels: Vec<String>,
    /// Worker names nobody may take.
    pub reserved_workers: Vec<String>,
    /// The Worker the platform runs as: only the home space may name it as its own.
    pub platform_worker: String,
}

impl Rules {
    /// The hosts the platform owns in its zone: the apex and each reserved label under it.
    pub fn platform_hosts(&self) -> Vec<String> {
        let zone = self.platform_zone.to_ascii_lowercase();
        if zone.is_empty() {
            return Vec::new();
        }
        let mut out = vec![zone.clone()];
        out.extend(
            self.reserved_labels
                .iter()
                .map(|l| format!("{}.{zone}", l.to_ascii_lowercase())),
        );
        out.sort();
        out.dedup();
        out
    }
}

/// Whether `s` is a DNS label of 1 to 63 lowercase letters, digits and dashes.
pub fn label(s: &str) -> bool {
    (1..=63).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

/// Whether `s` is a lowercase DNS name of at least two labels.
pub fn dns_name(s: &str) -> bool {
    (1..=253).contains(&s.len()) && s.split('.').count() >= 2 && s.split('.').all(label)
}

/// An opaque id (a person, an app, a visitor): 1 to 128 letters, digits, `-` and `_`.
pub fn opaque(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn repo_part(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn build_path(s: &str) -> bool {
    (1..=200).contains(&s.len())
        && !s.starts_with('/')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
        && s.split('/').all(|seg| !seg.is_empty() && seg != "..")
}

/// A route or access path: starts and ends with `/`, segments of letters, digits, `-`, `_`,
/// `.`, no empty or dot-only segment.
/// A redirect's path: a route's (`/old/`), or one file (`/feed.xml`), which takes that path and
/// what is under it (web.routes 0.3.1).
pub fn redirect_path(s: &str) -> bool {
    route_path(s) || (!s.ends_with('/') && route_path(&format!("{s}/")))
}

pub fn route_path(s: &str) -> bool {
    if s == "/" {
        return true;
    }
    s.len() <= 200
        && s.starts_with('/')
        && s.ends_with('/')
        && s[1..s.len() - 1].split('/').all(|seg| {
            !seg.is_empty()
                && seg != "."
                && seg != ".."
                && seg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
}

fn problem(code: pigeon_kit::Code, at: impl Into<String>, message: impl Into<String>) -> Problem {
    Problem::error(code, message).at_path(at)
}

/// The name of a space's Worker, from what it serves: a space whose id is a lent name
/// ([`Record::lent_name`]) gets its id, so the account says which space it holds (decided
/// 2026-12-05: its workers.dev address then shows the name, and still answers only the
/// lender's signed requests), and adding a zone later moves neither its Worker nor its bucket;
/// the neutral [`LENT_WORKER`] the first lent spaces took is still accepted; else its primary zone without the TLD (`example-b.test` gives `example-b`), else the
/// label of the first name it borrows (today's platform subdomains followed the space's id;
/// lent names are generated, so a zone wins). `None` when it serves nothing yet.
pub fn worker_for(record: &Record) -> Option<String> {
    if record.lent_name().is_some() {
        return Some(record.id.clone());
    }
    record
        .primary_zone()
        .and_then(|z| {
            z.rsplit_once('.')
                .map(|(rest, _tld)| rest.replace('.', "-"))
        })
        .or_else(|| {
            record
                .borrow
                .first()
                .and_then(|b| b.name.split('.').next())
                .map(str::to_owned)
        })
}

/// The neutral Worker the first spaces named by a lent name took, before their Worker was
/// named after them: still accepted without `worker_override`.
pub const LENT_WORKER: &str = "space";

/// The bucket a space's sites live in by default: its Worker's name and `-site`.
pub fn bucket_for(record: &Record) -> Option<String> {
    let name = match &record.worker {
        Some(w) => Some(w.clone()),
        None => worker_for(record),
    };
    name.map(|n| format!("{n}-site"))
}

/// Whether site `name` is mounted on a path only (every route of it below `/`): on a linked
/// space it then needs a bucket of its own.
fn path_mounted(record: &Record, name: &str) -> bool {
    let mut routes = record.routes_of(name).peekable();
    routes.peek().is_some() && routes.all(|r| r.path != "/")
}

/// Every host a record answers on: its route rows' and access rows'.
pub fn hosts(record: &Record) -> BTreeSet<String> {
    record
        .routes
        .iter()
        .flat_map(|r| r.hosts.iter())
        .map(|h| h.to_ascii_lowercase())
        .collect()
}

/// Every problem with `record` alone and against `others` (the other spaces' stored records;
/// its own stored version among them is skipped). Empty means valid.
pub fn validate(record: &Record, others: &[Record], rules: &Rules) -> Problems {
    let others: Vec<&Record> = others.iter().filter(|o| o.id != record.id).collect();
    let mut out = Problems::new();
    check_id(record, &others, &mut out);
    check_title(record, &mut out);
    check_account(record, &others, &mut out);
    check_zones(record, rules, &mut out);
    check_repo(record, &mut out);
    check_platform(record, rules, &mut out);
    check_worker(record, &others, rules, &mut out);
    check_capabilities(record, &mut out);
    check_sites(record, &others, &mut out);
    check_routes(record, &others, rules, &mut out);
    check_access(record, &mut out);
    check_grants(record, &mut out);
    check_leases(record, &others, rules, &mut out);
    check_console(record, &mut out);
    crate::trust::check(record, &mut out);
    out
}

fn check_id(r: &Record, others: &[&Record], out: &mut Problems) {
    let id = &r.id;
    // An id may be a lent name (`first-second`): then it is the first label of a name this
    // record borrows, never of a name another space borrows.
    if r.lent_name().is_none() {
        let label_of = |b: &crate::record::Borrow| {
            b.name
                .split_once('.')
                .is_some_and(|(label, _)| label.eq_ignore_ascii_case(id))
        };
        if others.iter().any(|o| o.borrow.iter().any(label_of)) {
            out.push(problem(
                codes::ID,
                "id",
                format!("the id `{id}` is a name lent to another space"),
            ));
        }
    }
    if id.contains('.') && !id.contains('/') {
        // Only the home space may be named for one of its zones.
        if !r.is_home() {
            out.push(problem(
                codes::ID,
                "id",
                format!("the id `{id}` holds a dot, which only the home space's may, as one of its zones"),
            ));
        } else if !dns_name(id) || !r.zones.iter().any(|z| z.name == *id) {
            out.push(problem(
                codes::ID,
                "id",
                format!("the id `{id}` holds a dot, so it must be one of the home space's zones"),
            ));
        }
        return;
    }
    if !valid_space_id(id) {
        out.push(problem(
            codes::ID,
            "id",
            format!(
                "the id `{id}` must be one or two parts split by a slash, each of lowercase \
                 letters, digits and dashes, 1 to 64 long in all"
            ),
        ));
    }
}

fn check_title(r: &Record, out: &mut Problems) {
    let len = r.title.chars().count();
    if !(1..=80).contains(&len) || r.title.chars().any(char::is_control) {
        out.push(problem(
            codes::TITLE,
            "title",
            format!("the title must be 1 to 80 characters with no control characters; it is {len}"),
        ));
    }
}

fn check_account(r: &Record, others: &[&Record], out: &mut Problems) {
    if let Account::Linked {
        account_id: Some(a),
    } = &r.account
    {
        let ok = a.len() == 32 && a.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !ok {
            out.push(problem(
                codes::ACCOUNT,
                "account.account_id",
                "the account id must be 32 lowercase hex characters",
            ));
        }
    }
    if r.is_home() {
        for o in others.iter().filter(|o| o.is_home()) {
            out.push(
                problem(
                    codes::HOME_TWICE,
                    "account",
                    format!(
                        "space {} already runs in the platform's own account, and there is one home space",
                        o.id
                    ),
                )
                .with("space", o.id.as_str()),
            );
        }
    }
}

fn check_zones(r: &Record, rules: &Rules, out: &mut Problems) {
    let mut seen = BTreeSet::new();
    for (i, z) in r.zones.iter().enumerate() {
        let at = format!("zone.{i}.name");
        if !dns_name(&z.name) {
            out.push(problem(
                codes::ZONE,
                at.clone(),
                format!("`{}` is not a lowercase DNS name", z.name),
            ));
        }
        if !seen.insert(z.name.as_str()) {
            out.push(problem(
                codes::ZONE,
                at.clone(),
                format!("the zone {} is listed twice", z.name),
            ));
        }
        if !r.is_home() && !rules.platform_zone.is_empty() && z.name == rules.platform_zone {
            out.push(problem(
                codes::ZONE,
                at,
                format!(
                    "{} is the platform's zone, which only the home space may list",
                    z.name
                ),
            ));
        }
    }
    let primaries = r.zones.iter().filter(|z| z.primary).count();
    if !r.zones.is_empty() && primaries != 1 {
        out.push(problem(
            codes::ZONE,
            "zone",
            format!("exactly one zone is primary; {primaries} are"),
        ));
    }
}

fn check_repo(r: &Record, out: &mut Problems) {
    match &r.repo {
        None => {}
        Some(Repo::Artifacts { namespace, repo }) => {
            if !label(namespace) || !label(repo) {
                out.push(problem(
                    codes::REPO,
                    "repo",
                    "an Artifacts namespace and repository are DNS labels",
                ));
            }
            // A space's repository is its own namespace's repository of its own name: the
            // namespace holds the canonical repository and its work fork (`<id>-work`), and
            // nothing of another space's (plan.md A1).
            if namespace != &r.id || repo != &r.id {
                out.push(problem(
                    codes::REPO,
                    "repo",
                    format!(
                        "a space's Artifacts repository is `{id}` in namespace `{id}`, not \
                         `{repo}` in `{namespace}`",
                        id = r.id
                    ),
                ));
            }
        }
        Some(Repo::Github { full_name, .. }) => match full_name.split_once('/') {
            Some((owner, name)) if repo_part(owner) && repo_part(name) => {}
            _ => out.push(problem(
                codes::REPO,
                "repo.full_name",
                format!("`{full_name}` must look like owner/name"),
            )),
        },
    }
}

fn check_platform(r: &Record, rules: &Rules, out: &mut Problems) {
    let Some(p) = &r.platform else { return };
    if !r.is_home() {
        out.push(problem(
            codes::PLATFORM,
            "platform",
            "only the home space names the platform's host",
        ));
        return;
    }
    let host = p.host.to_ascii_lowercase();
    if !dns_name(&host)
        || host == rules.platform_zone.to_ascii_lowercase()
        || !rules.platform_hosts().contains(&host)
    {
        out.push(problem(
            codes::PLATFORM,
            "platform.host",
            format!(
                "`{}` must be one of the platform's own hosts under {}, not the apex",
                p.host, rules.platform_zone
            ),
        ));
    }
}

/// Whether the home space names the platform's own Worker: a Worker plans never touch.
pub fn platform_worker(r: &Record, rules: &Rules) -> bool {
    r.is_home()
        && !rules.platform_worker.is_empty()
        && r.worker.as_deref() == Some(&rules.platform_worker)
}

fn check_worker(r: &Record, others: &[&Record], rules: &Rules, out: &mut Problems) {
    let derived = worker_for(r);
    let Some(name) = &r.worker else {
        if !r.sites.is_empty() || !r.routes.is_empty() {
            match derived {
                Some(n) => out.push(
                    problem(
                        codes::WORKER,
                        "worker",
                        format!("the worker is missing: it should be `{n}`, one Worker for the whole space"),
                    )
                    .with("expected", n),
                ),
                None => out.push(problem(
                    codes::WORKER,
                    "worker",
                    "the worker is missing, and the space has no zone or borrowed name to name it after",
                )),
            }
        }
        return;
    };
    if !label(name) {
        out.push(problem(
            codes::WORKER,
            "worker",
            format!("`{name}` must be a DNS label"),
        ));
    }
    let own = platform_worker(r, rules);
    if !own && (*name == rules.platform_worker || rules.reserved_workers.contains(name)) {
        out.push(problem(
            codes::WORKER,
            "worker",
            format!("the worker `{name}` is the platform's own"),
        ));
    }
    for o in others {
        if o.worker.as_deref() == Some(name.as_str()) {
            out.push(
                problem(
                    codes::TAKEN,
                    "worker",
                    format!("the worker `{name}` is already space {}'s", o.id),
                )
                .with("space", o.id.as_str()),
            );
        }
    }
    if !r.worker_override && !own {
        match derived {
            Some(n) if n != *name && !(r.lent_name().is_some() && name == LENT_WORKER) => out.push(
                problem(
                    codes::WORKER,
                    "worker",
                    format!(
                        "the worker `{name}` should be `{n}`, named after the space; set \
                         worker_override to keep another name"
                    ),
                )
                .with("expected", n),
            ),
            _ => {}
        }
    }
}

fn check_capabilities(r: &Record, out: &mut Problems) {
    for (name, sel) in &r.capabilities {
        let at = format!("capabilities.{name}");
        if !valid_component(name) {
            out.push(problem(
                codes::CAPABILITY,
                at.clone(),
                format!("`{name}` is not a component name"),
            ));
        }
        if let Some(pin) = &sel.pin
            && let Err(p) = Requirement::parse(pin)
        {
            out.extend(p.under(&format!("{at}.pin")));
        }
    }
}

fn check_sites(r: &Record, others: &[&Record], out: &mut Problems) {
    let mut names = BTreeSet::new();
    let base = bucket_for(r);
    for (i, s) in r.sites.iter().enumerate() {
        let at = format!("site.{i}");
        if !label(&s.name) {
            out.push(problem(
                codes::SITE,
                format!("{at}.name"),
                format!("`{}` must be a DNS label", s.name),
            ));
        }
        if !names.insert(s.name.as_str()) {
            out.push(problem(
                codes::SITE,
                format!("{at}.name"),
                format!("the site name {} is used twice", s.name),
            ));
        }
        if let Some(j) = &s.jurisdiction
            && j != "eu"
            && j != "fedramp"
        {
            out.push(problem(
                codes::SITE,
                format!("{at}.jurisdiction"),
                format!("`{j}` must be eu or fedramp"),
            ));
        }
        if let Some(b) = &s.build
            && !build_path(b)
        {
            out.push(problem(
                codes::SITE,
                format!("{at}.build"),
                format!("`{b}` must be a relative path with no empty or `..` parts"),
            ));
        }
        if let Some(t) = &s.template {
            let ok = t.split_once('@').is_some_and(|(n, m)| {
                valid_component(n) && !m.is_empty() && m.bytes().all(|b| b.is_ascii_digit())
            });
            if !ok {
                out.push(problem(
                    codes::SITE,
                    format!("{at}.template"),
                    format!("`{t}` must name a template and its major, such as site@1"),
                ));
            }
        }
        // The bucket.
        let bat = format!("{at}.bucket");
        let name = &s.bucket;
        if !(3..=63).contains(&name.len()) || !label(name) {
            out.push(problem(
                codes::BUCKET,
                bat,
                format!("`{name}` must be 3 to 63 lowercase letters, digits and dashes"),
            ));
            continue;
        }
        for o in others {
            if o.sites.iter().any(|x| x.bucket == *name) {
                out.push(
                    problem(
                        codes::TAKEN,
                        bat.clone(),
                        format!("the bucket {name} is already space {}'s", o.id),
                    )
                    .with("space", o.id.as_str()),
                );
            }
        }
        let mounted = !r.is_home() && path_mounted(r, &s.name);
        if mounted
            && r.sites
                .iter()
                .enumerate()
                .any(|(j, other)| j != i && other.bucket == *name)
        {
            out.push(problem(
                codes::BUCKET,
                bat.clone(),
                format!(
                    "site {} is mounted on a path and needs a bucket of its own",
                    s.name
                ),
            ));
        }
        if s.bucket_override {
            continue;
        }
        let expected = base.as_ref().map(|b| {
            if mounted {
                format!("{b}-{}", s.name)
            } else {
                b.clone()
            }
        });
        match expected {
            Some(e) if e != *name => out.push(
                problem(
                    codes::BUCKET,
                    bat,
                    format!(
                        "the bucket {name} should be {e}, named after the space like its Worker; \
                         set bucket_override to keep another name"
                    ),
                )
                .with("expected", e),
            ),
            None => out.push(problem(
                codes::BUCKET,
                bat,
                "the bucket is named after the space, which has no zone or borrowed name yet",
            )),
            _ => {}
        }
    }
}

/// A redirect's `to` split into its host and the rest, or why it is not an absolute `https://`
/// URL with a host and no user, query or fragment.
fn redirect_target(to: &str) -> Result<(String, String), String> {
    let rest = to
        .strip_prefix("https://")
        .ok_or_else(|| "must start with https://".to_string())?;
    if to.len() > 2048 {
        return Err("must be at most 2048 characters long".into());
    }
    if to
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>' | '\\'))
    {
        return Err("must not contain spaces, quotes, angle brackets or backslashes".into());
    }
    if to.contains(['?', '#']) {
        return Err("must not have a query or a fragment".into());
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    if authority.contains('@') {
        return Err("must not name a user".into());
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    let host = host.to_ascii_lowercase();
    if !dns_name(&host) {
        return Err(format!("names `{host}`, which is not a DNS name"));
    }
    if let Some(p) = port
        && (p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("has a port that is not a number".into());
    }
    if path.split('/').any(|seg| seg == "..") {
        return Err("must not have `..` in its path".into());
    }
    Ok((host, path.to_string()))
}

fn check_hosts(r: &Record, hosts: &[String], at: &str, out: &mut Problems) {
    if hosts.is_empty() {
        out.push(problem(codes::ROUTE, at, "a row names at least one host"));
    }
    let mut seen = BTreeSet::new();
    for (j, h) in hosts.iter().enumerate() {
        let hat = format!("{at}.{j}");
        if !dns_name(h) {
            out.push(problem(
                codes::ROUTE,
                hat,
                format!("`{h}` is not a lowercase DNS name"),
            ));
        } else if !r.owns_host(h) {
            out.push(
                problem(
                    kit::routes::ZONE,
                    hat,
                    format!("{h} is in none of the space's zones and is no name it borrows"),
                )
                .with("host", h.as_str()),
            );
        } else if !seen.insert(h.as_str()) {
            out.push(problem(codes::ROUTE, hat, format!("{h} is listed twice")));
        }
    }
}

fn check_routes(r: &Record, others: &[&Record], rules: &Rules, out: &mut Problems) {
    if r.routes.len() > MAX_ROUTES {
        out.push(problem(
            codes::ROUTE,
            "route",
            format!("{} routes; at most {MAX_ROUTES}", r.routes.len()),
        ));
    }
    let redirect_hosts: Vec<String> = r
        .routes
        .iter()
        // A redirect on a path is part of a served host; only one at / takes the whole host.
        .filter(|x| x.redirect.is_some() && x.path == "/")
        .flat_map(|x| x.hosts.iter().map(|h| h.to_ascii_lowercase()))
        .collect();
    let owned = if r.is_home() {
        rules.platform_hosts()
    } else {
        Vec::new()
    };
    for (i, route) in r.routes.iter().enumerate() {
        let at = format!("route.{i}");
        check_hosts(r, &route.hosts, &format!("{at}.hosts"), out);
        if route.redirect.is_some() {
            if !redirect_path(&route.path) {
                out.push(problem(
                    codes::ROUTE,
                    format!("{at}.path"),
                    format!(
                        "`{}` must start with / and name a path or a file",
                        route.path
                    ),
                ));
            }
        } else if !route_path(&route.path) {
            out.push(problem(
                codes::ROUTE,
                format!("{at}.path"),
                format!("`{}` must start and end with /", route.path),
            ));
        }
        check_answer(r, route, &at, &redirect_hosts, out);
        for h in &route.hosts {
            let host = h.to_ascii_lowercase();
            if owned.contains(&host) && route.redirect.is_some() {
                out.push(problem(
                    codes::ROUTE,
                    format!("{at}.hosts"),
                    format!("{host} is the platform's own, and the home space may not redirect it"),
                ));
            }
            for o in others {
                if hosts(o).contains(&host) {
                    out.push(
                        problem(
                            codes::TAKEN,
                            format!("{at}.hosts"),
                            format!("{host} is already routed by space {}", o.id),
                        )
                        .with("space", o.id.as_str()),
                    );
                }
            }
        }
    }
}

fn check_answer(
    r: &Record,
    route: &Route,
    at: &str,
    redirect_hosts: &[String],
    out: &mut Problems,
) {
    match (&route.site, &route.redirect) {
        (Some(_), Some(_)) | (None, None) => out.push(problem(
            codes::ROUTE,
            at,
            "a route either serves a site or redirects: name one of site and redirect",
        )),
        (Some(site), None) => {
            if r.site(site).is_none() {
                out.push(problem(
                    codes::ROUTE,
                    format!("{at}.site"),
                    format!("the route names site {site}, which the space does not have"),
                ));
            }
        }
        (None, Some(redirect)) => {
            match redirect_target(&redirect.to) {
                Err(why) => out.push(problem(
                    codes::ROUTE,
                    format!("{at}.redirect.to"),
                    format!("`{}` {why}", redirect.to),
                )),
                Ok((host, _)) if redirect_hosts.contains(&host) => out.push(problem(
                    codes::ROUTE,
                    format!("{at}.redirect.to"),
                    format!("`{}` points back at {host}, a redirect host of this space, which would loop", redirect.to),
                )),
                Ok(_) => {}
            }
            if !REDIRECT_STATUSES.contains(&redirect.status) {
                out.push(problem(
                    codes::ROUTE,
                    format!("{at}.redirect.status"),
                    format!("{} must be 301, 302, 307 or 308", redirect.status),
                ));
            }
        }
    }
}

fn check_access(r: &Record, out: &mut Problems) {
    if r.access.len() > MAX_ACCESS {
        out.push(problem(
            codes::ACCESS,
            "access",
            format!("{} access rows; at most {MAX_ACCESS}", r.access.len()),
        ));
    }
    for (i, a) in r.access.iter().enumerate() {
        let at = format!("access.{i}");
        check_hosts(r, &a.hosts, &format!("{at}.hosts"), out);
        if !route_path(&a.path) {
            out.push(problem(
                codes::ACCESS,
                format!("{at}.path"),
                format!("`{}` must start and end with /", a.path),
            ));
        }
        if a.allow.is_empty() {
            out.push(problem(
                codes::ACCESS,
                format!("{at}.allow"),
                "allow names who may enter: members, visitors, visitor:<id> or group:<name>",
            ));
        }
        for (j, w) in a.allow.iter().enumerate() {
            if Who::parse(w).is_none() {
                out.push(problem(
                    codes::ACCESS,
                    format!("{at}.allow.{j}"),
                    format!("`{w}` is not members, visitors, visitor:<id> or group:<name>"),
                ));
            }
        }
    }
}

/// A peer is a space here (`tenant-a`) or on a platform the home space trusts
/// (`tenant-b@platform-b.example.test`); whether that trust exists is decided per call
/// (`spaces.federation`), since only the home space's record holds it.
fn check_peer(r: &Record, peer: &str, at: &str, code: pigeon_kit::Code, out: &mut Problems) {
    if peer.eq_ignore_ascii_case(&r.id) {
        out.push(problem(code, at, "a space does not grant itself"));
    } else if !valid_space_id(peer) && SpaceRef::parse(peer).is_err() {
        out.push(problem(
            code,
            at,
            format!("`{peer}` is not a space id, or `id@platform`"),
        ));
    }
}

fn check_app(app: &str, person: &str, at: &str, code: pigeon_kit::Code, out: &mut Problems) {
    if app != ALL_APPS && (!opaque(app) || app == person) {
        out.push(problem(
            code,
            at,
            format!("`{app}` must be an OAuth app's id, or * for every app the person registered"),
        ));
    }
}

fn check_tools(tools: &[String], at: &str, code: pigeon_kit::Code, out: &mut Problems) {
    if tools.is_empty() {
        out.push(problem(code.clone(), at, "pick at least one tool"));
    }
    for (j, t) in tools.iter().enumerate() {
        if ToolRef::parse(t).is_err() {
            out.push(problem(
                code.clone(),
                format!("{at}.{j}"),
                format!("`{t}` is not a tool: write capability.tool"),
            ));
        } else if tools[..j].contains(t) {
            out.push(problem(
                code.clone(),
                format!("{at}.{j}"),
                format!("{t} is listed twice"),
            ));
        }
    }
}

fn check_grants(r: &Record, out: &mut Problems) {
    for (rows, len, code) in [
        ("share", r.share.len(), codes::SHARE),
        ("accept", r.accept.len(), codes::ACCEPT),
    ] {
        if len > MAX_GRANTS {
            out.push(problem(
                code,
                rows,
                format!("{len} {rows} rows; at most {MAX_GRANTS}"),
            ));
        }
    }
    let mut seen = BTreeSet::new();
    for (i, s) in r.share.iter().enumerate() {
        let at = format!("share.{i}");
        check_peer(r, &s.peer, &format!("{at}.peer"), codes::SHARE, out);
        if !opaque(&s.person) {
            out.push(problem(
                codes::SHARE,
                format!("{at}.person"),
                "the person is an id",
            ));
        }
        check_app(&s.app, &s.person, &format!("{at}.app"), codes::SHARE, out);
        check_tools(&s.tools, &format!("{at}.tools"), codes::SHARE, out);
        if !seen.insert((&s.peer, &s.person, &s.app)) {
            out.push(problem(
                codes::SHARE,
                at,
                "a peer, person and app are shared with once: list every tool in one row",
            ));
        }
    }
    let mut seen = BTreeSet::new();
    for (i, a) in r.accept.iter().enumerate() {
        let at = format!("accept.{i}");
        check_peer(r, &a.peer, &format!("{at}.peer"), codes::ACCEPT, out);
        if !opaque(&a.person) {
            out.push(problem(
                codes::ACCEPT,
                format!("{at}.person"),
                "the person is an id",
            ));
        }
        check_app(&a.app, &a.person, &format!("{at}.app"), codes::ACCEPT, out);
        if let Some(tools) = &a.tools {
            check_tools(tools, &format!("{at}.tools"), codes::ACCEPT, out);
        }
        if !seen.insert((&a.peer, &a.person, &a.app)) {
            out.push(problem(
                codes::ACCEPT,
                at,
                "a peer, person and app are accepted once",
            ));
        }
    }
}

fn check_leases(r: &Record, others: &[&Record], rules: &Rules, out: &mut Problems) {
    let mut names = BTreeSet::new();
    for (i, l) in r.lend.iter().enumerate() {
        let at = format!("lend.{i}");
        if !label(&l.name) {
            out.push(problem(
                codes::LEND,
                format!("{at}.name"),
                format!(
                    "`{}` must be one DNS label: a lent name is first level only",
                    l.name
                ),
            ));
        }
        let zone = l.zone.as_deref().or(r.primary_zone());
        match zone {
            None => out.push(problem(
                codes::LEND,
                at.clone(),
                "the space has no zone to lend a name of",
            )),
            Some(z) if !r.zones.iter().any(|x| x.name == z) => out.push(problem(
                codes::LEND,
                format!("{at}.zone"),
                format!("{z} is not one of the space's zones"),
            )),
            Some(z) => {
                let host = format!("{}.{z}", l.name);
                if !names.insert(host.clone()) {
                    out.push(problem(
                        codes::LEND,
                        at.clone(),
                        format!("{host} is lent twice"),
                    ));
                }
                if hosts(r).contains(&host) {
                    out.push(problem(
                        codes::LEND,
                        at.clone(),
                        format!("{host} is lent, so this space may not route it itself"),
                    ));
                }
            }
        }
        // The own lease: the space's own id on its own zone, under a registry. Every other
        // lease to itself is refused.
        if l.to.eq_ignore_ascii_case(&r.id) && !l.own_lease(&r.id) {
            out.push(problem(
                codes::LEND,
                format!("{at}.to"),
                "a space lends itself only its own id, under a registry: `name` is the \
                 space's id and `registry` is set",
            ));
        } else if !l.own_lease(&r.id) {
            check_peer(r, &l.to, &format!("{at}.to"), codes::LEND, out);
        }
        // `for = []` is a registration only: the label is held and serves nothing here.
        check_uses(&l.uses, &format!("{at}.for"), out);
        if let Some(reg) = &l.registry {
            check_peer(r, reg, &format!("{at}.registry"), codes::LEND, out);
            if !l.delegate.is_empty() {
                out.push(problem(
                    codes::LEND,
                    format!("{at}.delegate"),
                    "a zone lender's row (with `registry`) delegates nothing: only the \
                     registration does",
                ));
            }
        }
        let mut delegated = BTreeSet::new();
        for (j, d) in l.delegate.iter().enumerate() {
            let dat = format!("{at}.delegate.{j}");
            if d.lender.eq_ignore_ascii_case(&r.id) {
                out.push(problem(
                    codes::LEND,
                    format!("{dat}.lender"),
                    "a space does not delegate to itself: its own `for` says what it serves",
                ));
            } else if !valid_space_id(&d.lender) {
                out.push(problem(
                    codes::LEND,
                    format!("{dat}.lender"),
                    format!("`{}` is not a space id", d.lender),
                ));
            }
            if !dns_name(&d.zone) {
                out.push(problem(
                    codes::LEND,
                    format!("{dat}.zone"),
                    format!("`{}` is not a lowercase DNS name", d.zone),
                ));
            }
            if d.uses.is_empty() {
                out.push(problem(
                    codes::LEND,
                    format!("{dat}.for"),
                    "a delegation says what it hands over: site, console, mail",
                ));
            }
            check_uses(&d.uses, &format!("{dat}.for"), out);
            if !delegated.insert((d.lender.to_ascii_lowercase(), d.zone.to_ascii_lowercase())) {
                out.push(problem(
                    codes::LEND,
                    dat,
                    format!(
                        "{} is delegated under {} twice: one row per lender and zone",
                        d.lender, d.zone
                    ),
                ));
            }
        }
        if let Some(until) = &l.until
            && pigeon_kit::env::parse_date(until).is_err()
        {
            out.push(problem(
                codes::LEND,
                format!("{at}.until"),
                format!("`{until}` is not a day: write YYYY-MM-DD"),
            ));
        }
    }
    for z in &r.zones {
        let n = r.mail_domains(&z.name);
        if n > MAX_MAIL_DOMAINS {
            out.push(problem(
                codes::LEND,
                "lend",
                format!(
                    "{} would hold {n} mail domains, its apex included; a zone holds at most {MAX_MAIL_DOMAINS}",
                    z.name
                ),
            ));
        }
    }
    let mut seen = BTreeSet::new();
    for (i, b) in r.borrow.iter().enumerate() {
        let at = format!("borrow.{i}");
        if !dns_name(&b.name) {
            out.push(problem(
                codes::BORROW,
                format!("{at}.name"),
                format!("`{}` is not a lowercase DNS name", b.name),
            ));
        }
        if !seen.insert(b.name.as_str()) {
            out.push(problem(
                codes::BORROW,
                at.clone(),
                format!("{} is borrowed twice", b.name),
            ));
        }
        check_peer(r, &b.from, &format!("{at}.from"), codes::BORROW, out);
        if r.zones.iter().any(|z| in_zone(&b.name, &z.name)) {
            out.push(problem(
                codes::BORROW,
                format!("{at}.name"),
                format!("{} is in one of this space's own zones", b.name),
            ));
        }
        if let Some(label) = b.name.strip_suffix(&format!(".{}", rules.platform_zone))
            && !rules.platform_zone.is_empty()
            && rules.reserved_labels.iter().any(|l| l == label)
        {
            out.push(problem(
                codes::BORROW,
                format!("{at}.name"),
                format!("{label} is a reserved label of the platform's zone"),
            ));
        }
        for o in others {
            if o.borrows(&b.name) {
                out.push(
                    problem(
                        codes::TAKEN,
                        format!("{at}.name"),
                        format!("{} is already borrowed by space {}", b.name, o.id),
                    )
                    .with("space", o.id.as_str()),
                );
            }
        }
    }
}

/// Each of a lease's or a delegation's uses is one of [`LEASE_USES`], once.
fn check_uses(uses: &[String], at: &str, out: &mut Problems) {
    for (j, u) in uses.iter().enumerate() {
        if !LEASE_USES.contains(&u.as_str()) || uses[..j].contains(u) {
            out.push(problem(
                codes::LEND,
                format!("{at}.{j}"),
                format!("`{u}` is not site, console or mail, or is listed twice"),
            ));
        }
    }
}

/// How the console is mounted: `None` when the space has it off, `Err` when its options do not
/// say a mount.
pub fn console(record: &Record) -> Result<Option<Mount>, Problems> {
    let Some(sel) = record.selection(CONSOLE) else {
        return Ok(None);
    };
    let opts = serde_json::Value::Object(sel.options.clone());
    serde_json::from_value::<Mount>(opts)
        .map(Some)
        .map_err(|e| {
            Problems::one(problem(
                kit::options::TYPE,
                format!("capabilities.{CONSOLE}.options"),
                format!(
                    "the console's options say mount = \"subdomain\" with a subdomain, or mount = \
                 \"path\" with a path: {e}"
                ),
            ))
        })
}

fn check_console(r: &Record, out: &mut Problems) {
    let at = format!("capabilities.{CONSOLE}.options");
    let mount = match console(r) {
        Ok(Some(m)) => m,
        Ok(None) => return,
        Err(p) => {
            out.extend(p);
            return;
        }
    };
    match &mount {
        Mount::Subdomain { subdomain, zone } => {
            let z = zone.as_deref().or(r.primary_zone());
            let ok_zone = z.is_some_and(|z| r.zones.iter().any(|x| x.name == z));
            if !label(subdomain) || !ok_zone {
                out.push(problem(
                    kit::console::ZONE,
                    format!("{at}.subdomain"),
                    format!("`{subdomain}` must be a DNS label in one of the space's own zones"),
                ));
            }
            if zone.as_deref().is_some_and(|z| r.borrows(z)) {
                out.push(problem(
                    kit::console::ZONE,
                    format!("{at}.zone"),
                    "on a borrowed name only a path mount is possible",
                ));
            }
        }
        Mount::Path { path, host } => {
            if !route_path(path) || path == "/" {
                out.push(problem(
                    kit::console::PATH_TAKEN,
                    format!("{at}.path"),
                    format!("`{path}` must be a path below / that starts and ends with /"),
                ));
                return;
            }
            let h = host.as_deref().or(r.primary_zone());
            match h {
                Some(h) if r.owns_host(h) => {
                    if r.routes.iter().any(|x| {
                        x.hosts.iter().any(|y| y.eq_ignore_ascii_case(h))
                            && (x.path == *path || x.path.starts_with(path.as_str()))
                    }) {
                        out.push(problem(
                            kit::console::PATH_TAKEN,
                            format!("{at}.path"),
                            format!("{h}{path} is already a route of the space"),
                        ));
                    }
                }
                _ => out.push(problem(
                    kit::console::ZONE,
                    format!("{at}.host"),
                    "the console's host is in none of the space's zones",
                )),
            }
        }
    }
}

/// What approving `next` would break against its stored version `current`: its id never
/// changes (a space named by a lent name keeps it when it adds zones, and a zone never becomes
/// its id), and its account kind (home or linked) never changes once stored. The other spaces'
/// claims are [`validate`]'s.
pub fn change_problems(current: Option<&Record>, next: &Record) -> Problems {
    let mut out = Problems::new();
    if let Some(c) = current
        && c.id != next.id
    {
        out.push(problem(
            codes::ID,
            "id",
            format!(
                "space {} keeps its id: a change may not rename it {}",
                c.id, next.id
            ),
        ));
    }
    if let Some(c) = current
        && c.account.kind() != next.account.kind()
    {
        out.push(problem(
            codes::ACCOUNT,
            "account.kind",
            format!(
                "space {} lives in a {} account, and a change may not make it {}",
                next.id,
                c.account.kind(),
                next.account.kind()
            ),
        ));
    }
    out
}
