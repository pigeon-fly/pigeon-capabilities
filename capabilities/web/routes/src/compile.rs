//! The table, checked and compiled: one entry per host, so a request is answered by looking up
//! its host and walking a few paths (design.md, "Routes").

use std::collections::{BTreeMap, BTreeSet};

use pigeon_kit::{Problem, Problems, codes};
use serde::{Deserialize, Serialize};

use crate::codes as own;
use crate::names::{
    CONSOLE_API, RESERVED_LABELS, RESERVED_PATHS, Who, dir_path, dns_name, in_zone, label,
    redirect_target, under,
};
use crate::table::{ConsoleMount, Redirect, Table, Use, Zone};

/// What a mount serves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "name", rename_all = "snake_case")]
pub enum Target {
    Site(String),
    Console,
}

/// One mount on a served host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mount {
    /// A directory path: `/`, `/blog/`.
    pub path: String,
    pub target: Target,
}

/// One private path on a served host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Private {
    pub path: String,
    pub allow: Vec<Who>,
}

/// A redirect on part of a served host: requests at or under `path` go to `redirect.to`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathRedirect {
    /// A directory path as `dir_path` writes it: `/old/`, or `/feed.xml/` for the one file.
    pub path: String,
    pub redirect: Redirect,
}

/// What a host does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Host {
    /// Every request is redirected.
    Redirect(Redirect),
    /// Mounts, longest first; private paths, longest first; and the paths the Worker keeps.
    Served {
        mounts: Vec<Mount>,
        private: Vec<Private>,
        reserved: Vec<String>,
        /// Redirects on paths of the host, longest first; before the mounts.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        redirects: Vec<PathRedirect>,
    },
}

/// A lent name, as the lender's Worker forwards it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lent {
    pub name: String,
    pub to: String,
    pub uses: Vec<Use>,
    /// The UTC day the lease ends at the start of, if it ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
}

/// The table, checked: what the plan installs with the space's Worker.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Compiled {
    /// The primary zone.
    pub primary: String,
    /// Every zone, own and borrowed.
    pub zones: Vec<Zone>,
    /// By host.
    pub hosts: BTreeMap<String, Host>,
    /// Lent names, by full host (`rough-pear.example.test`).
    pub lent: BTreeMap<String, Lent>,
    /// Notes and warnings that refuse nothing (a zone that answers 404 everywhere).
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub notes: Problems,
}

impl Compiled {
    /// Its digest, taken as `web.routes.compiled`: what a plan's `upload_worker` names as
    /// `routes`, and what a Worker built with it carries.
    pub fn digest(&self) -> Result<String, Problems> {
        Ok(pigeon_kit::Digest::of_typed("web.routes.compiled", self)?.to_string())
    }

    /// The zone `host` is in: the most specific of the space's zones. A borrowed zone holds only
    /// its own name.
    pub fn zone_of(&self, host: &str) -> Option<&Zone> {
        zone_of(&self.zones, host)
    }
}

fn zone_of<'a>(zones: &'a [Zone], host: &str) -> Option<&'a Zone> {
    zones
        .iter()
        .filter(|z| {
            if z.borrowed() {
                host == z.name
            } else {
                in_zone(host, &z.name)
            }
        })
        .max_by_key(|z| z.name.len())
}

fn err(code: impl Into<pigeon_kit::Code>, at: String, message: String) -> Problem {
    Problem::error(code, message).at_path(at)
}

/// Checks `table` and compiles it, or answers every problem found, each at its dotted path
/// (`route.2.hosts.0`).
pub fn compile(table: &Table) -> Result<Compiled, Problems> {
    let mut out = Problems::new();
    let mut notes = Problems::new();

    // Zones: valid, once each, exactly one own zone primary. A space whose only zones are
    // borrowed names (its id a lent name, no zone of its own yet) has a borrowed primary: the
    // one marked, else the first; once it owns a zone, that zone is primary and the borrowed
    // name stays served as any other zone.
    let owns = table.zones.iter().any(|z| !z.borrowed());
    let mut seen = BTreeSet::new();
    for (i, z) in table.zones.iter().enumerate() {
        let at = format!("zone.{i}.name");
        if !dns_name(&z.name) {
            out.push(err(
                codes::routes::ZONE,
                at.clone(),
                format!("`{}` is not a lowercase DNS name", z.name),
            ));
        }
        if !seen.insert(z.name.as_str()) {
            out.push(err(
                codes::routes::ZONE,
                at,
                format!("the zone {} is listed twice", z.name),
            ));
        }
        if owns && z.primary && z.borrowed() {
            out.push(err(
                own::PRIMARY,
                format!("zone.{i}.primary"),
                format!(
                    "{} is a borrowed name; with a zone of its own, the primary zone is one the space owns",
                    z.name
                ),
            ));
        }
    }
    let primaries: Vec<&Zone> = table
        .zones
        .iter()
        .filter(|z| z.primary && (!owns || !z.borrowed()))
        .collect();
    let primary = match primaries.as_slice() {
        [one] => one.name.clone(),
        [] if !owns && !table.zones.is_empty() => table.zones[0].name.clone(),
        [] if table.zones.is_empty() && table.routes.is_empty() && table.console.is_none() => {
            String::new()
        }
        [] => {
            out.push(err(
                own::PRIMARY,
                "zone".into(),
                "no zone is primary: mark the one canonical links, feeds and the sitemap use"
                    .into(),
            ));
            String::new()
        }
        _ => {
            out.push(err(
                own::PRIMARY,
                "zone".into(),
                format!("{} zones are primary; mark exactly one", primaries.len()),
            ));
            String::new()
        }
    };

    let host_ok = |host: &str, at: String, out: &mut Problems| -> Option<Zone> {
        if !dns_name(host) {
            out.push(err(
                own::HOST,
                at,
                format!("`{host}` is not a lowercase DNS name"),
            ));
            return None;
        }
        match zone_of(&table.zones, host) {
            Some(z) => Some(z.clone()),
            None => {
                out.push(err(
                    codes::routes::ZONE,
                    at,
                    format!("{host} is not in the space's zones"),
                ));
                None
            }
        }
    };

    // Routes: one target each; a redirect takes a whole host.
    let mut redirects: BTreeMap<String, (usize, Redirect)> = BTreeMap::new();
    let mut mounts: BTreeMap<String, Vec<(usize, Mount)>> = BTreeMap::new();
    let mut on_paths: BTreeMap<String, Vec<(usize, PathRedirect)>> = BTreeMap::new();
    for (i, r) in table.routes.iter().enumerate() {
        let at = format!("route.{i}");
        if r.hosts.is_empty() {
            out.push(err(
                own::HOST,
                format!("{at}.hosts"),
                "a route names its hosts".into(),
            ));
        }
        let Some(path) = dir_path(&r.path) else {
            out.push(err(
                own::PATH,
                format!("{at}.path"),
                format!("`{}` is not a path such as / or /blog/", r.path),
            ));
            continue;
        };
        if let Some(reserved) = RESERVED_PATHS.iter().find(|p| under(&path, p)) {
            out.push(err(
                codes::routes::RESERVED,
                format!("{at}.path"),
                format!("{path} takes {reserved}, which the space's Worker keeps"),
            ));
        }
        match (&r.site, &r.redirect) {
            (Some(_), Some(_)) | (None, None) => {
                out.push(err(
                    own::TARGET,
                    at.clone(),
                    "a route has exactly one target: `site` or `redirect`".into(),
                ));
                continue;
            }
            (None, Some(red)) => {
                if let Err(why) = redirect_target(&red.to) {
                    out.push(err(
                        own::REDIRECT_TARGET,
                        format!("{at}.redirect.to"),
                        format!("`{}` {why}", red.to),
                    ));
                }
                if ![301, 302, 307, 308].contains(&red.status) {
                    out.push(err(
                        own::REDIRECT_STATUS,
                        format!("{at}.redirect.status"),
                        format!("{} is not 301, 302, 307 or 308", red.status),
                    ));
                }
                for (j, h) in r.hosts.iter().enumerate() {
                    let hat = format!("{at}.hosts.{j}");
                    if host_ok(h, hat.clone(), &mut out).is_none() {
                        continue;
                    }
                    if path != "/" {
                        if redirect_target(&red.to).is_ok_and(|to| to == *h)
                            && under(&target_path(&red.to), &path)
                        {
                            out.push(err(
                                own::REDIRECT_LOOP,
                                format!("{at}.redirect.to"),
                                format!("{} is under {h}{path}, which redirects", red.to),
                            ));
                        }
                        let list = on_paths.entry(h.clone()).or_default();
                        if let Some((other, _)) = list.iter().find(|(_, p)| p.path == path) {
                            out.push(err(
                                codes::routes::OVERLAP,
                                hat,
                                format!("{h}{path} is redirected by route.{other} too"),
                            ));
                        }
                        list.push((
                            i,
                            PathRedirect {
                                path: path.clone(),
                                redirect: red.clone(),
                            },
                        ));
                        continue;
                    }
                    if let Some((other, _)) = redirects.insert(h.clone(), (i, red.clone())) {
                        out.push(err(
                            codes::routes::OVERLAP,
                            hat,
                            format!("{h} is redirected by route.{other} too"),
                        ));
                    }
                }
            }
            (Some(site), None) => {
                if site.trim().is_empty() {
                    out.push(err(
                        own::TARGET,
                        format!("{at}.site"),
                        "the site has no name".into(),
                    ));
                }
                for (j, h) in r.hosts.iter().enumerate() {
                    let hat = format!("{at}.hosts.{j}");
                    let Some(zone) = host_ok(h, hat.clone(), &mut out) else {
                        continue;
                    };
                    if let Some(uses) = &zone.borrowed_for
                        && !uses.contains(&Use::Site)
                    {
                        out.push(err(
                            own::LEASE,
                            hat.clone(),
                            format!("{h} is borrowed, and its lease does not allow a site"),
                        ));
                    }
                    let list = mounts.entry(h.clone()).or_default();
                    if let Some((other, _)) = list.iter().find(|(_, m)| m.path == path) {
                        out.push(err(
                            codes::routes::OVERLAP,
                            hat,
                            format!("{h}{path} is served by route.{other} too"),
                        ));
                    }
                    list.push((
                        i,
                        Mount {
                            path: path.clone(),
                            target: Target::Site(site.clone()),
                        },
                    ));
                }
            }
        }
    }
    for (host, (i, _)) in &redirects {
        if let Some(list) = mounts.get(host)
            && let Some((j, _)) = list.first()
        {
            out.push(err(
                codes::routes::REDIRECT_AND_SERVE,
                format!("route.{i}"),
                format!("{host} is redirected by route.{i} and served by route.{j}; a host does one or the other"),
            ));
        }
    }
    // A redirect on a path is part of a served host; a host that only redirects does so whole.
    for (host, list) in &on_paths {
        for (i, p) in list {
            if redirects.contains_key(host) || !mounts.contains_key(host) {
                out.push(err(
                    own::REDIRECT_PATH,
                    format!("route.{i}.path"),
                    format!(
                        "{host}{} redirects a path of a host no site serves; to send the whole host, redirect /",
                        p.path
                    ),
                ));
            } else if mounts[host].iter().any(|(_, m)| m.path == p.path) {
                out.push(err(
                    codes::routes::OVERLAP,
                    format!("route.{i}.path"),
                    format!("{host}{} is served and redirected", p.path),
                ));
            }
        }
    }
    for (i, r) in table.routes.iter().enumerate() {
        if let Some(red) = &r.redirect
            && let Ok(to) = redirect_target(&red.to)
            && redirects.contains_key(&to)
        {
            out.push(err(
                own::REDIRECT_LOOP,
                format!("route.{i}.redirect.to"),
                format!("{} points at {to}, which redirects too", red.to),
            ));
        }
    }

    // The console.
    let mut console_host: Option<(String, String)> = None;
    if let Some(c) = &table.console {
        match c {
            ConsoleMount::Subdomain { subdomain, zone } => {
                let zone_name = zone.clone().unwrap_or_else(|| primary.clone());
                let owned = table.zones.iter().find(|z| z.name == zone_name);
                if !label(subdomain) {
                    out.push(err(
                        codes::console::ZONE,
                        "console.subdomain".into(),
                        format!("`{subdomain}` is not a DNS label"),
                    ));
                } else if owned.is_none_or(Zone::borrowed) {
                    out.push(err(
                        codes::console::ZONE,
                        "console.zone".into(),
                        format!(
                            "{zone_name} is not a zone the space owns; on a borrowed name the console mounts at a path"
                        ),
                    ));
                } else {
                    let host = format!("{subdomain}.{zone_name}");
                    if redirects.contains_key(&host) || mounts.contains_key(&host) {
                        out.push(err(
                            own::HOST_TAKEN,
                            "console.subdomain".into(),
                            format!("{host} already answers a route"),
                        ));
                    } else {
                        mounts.entry(host.clone()).or_default().push((
                            usize::MAX,
                            Mount {
                                path: "/".into(),
                                target: Target::Console,
                            },
                        ));
                        console_host = Some((host, "/".into()));
                    }
                }
            }
            ConsoleMount::Path { path, host } => {
                let host = host.clone().unwrap_or_else(|| primary.clone());
                let zone = host_ok(&host, "console.host".into(), &mut out);
                if let Some(z) = &zone
                    && let Some(uses) = &z.borrowed_for
                    && !uses.contains(&Use::Console)
                {
                    out.push(err(
                        own::LEASE,
                        "console.host".into(),
                        format!("{host} is borrowed, and its lease does not allow the console"),
                    ));
                }
                match dir_path(path).filter(|p| p != "/") {
                    None => out.push(err(
                        own::PATH,
                        "console.path".into(),
                        format!("`{path}` is not a path below / such as /console/"),
                    )),
                    Some(cpath) => {
                        if redirects.contains_key(&host) {
                            out.push(err(
                                codes::routes::REDIRECT_AND_SERVE,
                                "console.host".into(),
                                format!("{host} redirects, so the console cannot mount there"),
                            ));
                        }
                        let list = mounts.entry(host.clone()).or_default();
                        for (j, m) in list.iter() {
                            if m.path != "/"
                                && (under(&m.path, &cpath) || under(&m.path, CONSOLE_API))
                            {
                                out.push(err(
                                    codes::console::PATH_TAKEN,
                                    "console.path".into(),
                                    format!(
                                        "route.{j} serves {host}{}, which the console's {cpath} or {CONSOLE_API} takes",
                                        m.path
                                    ),
                                ));
                            }
                        }
                        if RESERVED_PATHS.iter().any(|p| under(&cpath, p)) {
                            out.push(err(
                                codes::routes::RESERVED,
                                "console.path".into(),
                                format!("{cpath} is the space's Worker's own"),
                            ));
                        }
                        list.push((
                            usize::MAX,
                            Mount {
                                path: cpath.clone(),
                                target: Target::Console,
                            },
                        ));
                        console_host = Some((host, cpath));
                    }
                }
            }
        }
    }

    // Private paths: on served hosts, never on a redirect, never the Worker's own paths.
    let mut private: BTreeMap<String, Vec<(usize, Private)>> = BTreeMap::new();
    for (i, a) in table.access.iter().enumerate() {
        let at = format!("access.{i}");
        let Some(path) = dir_path(&a.path) else {
            out.push(err(
                own::PATH,
                format!("{at}.path"),
                format!("`{}` is not a path such as /abc/", a.path),
            ));
            continue;
        };
        let mut allow = Vec::new();
        if a.allow.is_empty() {
            out.push(err(
                own::WHO,
                format!("{at}.allow"),
                "a private path admits someone: `members`, `visitor:<id>` or `group:<name>`".into(),
            ));
        }
        for (j, w) in a.allow.iter().enumerate() {
            match Who::parse_why(w) {
                Ok(w) => allow.push(w),
                Err(why) => out.push(err(own::WHO, format!("{at}.allow.{j}"), why)),
            }
        }
        allow.sort();
        allow.dedup();
        for (j, h) in a.hosts.iter().enumerate() {
            let hat = format!("{at}.hosts.{j}");
            if host_ok(h, hat.clone(), &mut out).is_none() {
                continue;
            }
            if redirects.contains_key(h) || !mounts.contains_key(h) {
                out.push(err(
                    own::ACCESS_HOST,
                    hat.clone(),
                    format!(
                        "{h} serves nothing; a private path sits on the canonical host that serves it, so a visitor's passkey belongs to one host"
                    ),
                ));
                continue;
            }
            let console_here = console_host
                .as_ref()
                .is_some_and(|(ch, cp)| ch == h && under(&path, cp));
            if RESERVED_PATHS.iter().any(|p| under(&path, p)) || console_here {
                out.push(err(
                    codes::routes::RESERVED,
                    format!("{at}.path"),
                    format!("{h}{path} is the Worker's or the console's own, with its own sign-in"),
                ));
                continue;
            }
            let list = private.entry(h.clone()).or_default();
            if let Some((other, _)) = list.iter().find(|(_, p)| p.path == path) {
                out.push(err(
                    codes::routes::OVERLAP,
                    hat,
                    format!("{h}{path} is private by access.{other} too"),
                ));
            }
            list.push((
                i,
                Private {
                    path: path.clone(),
                    allow: allow.clone(),
                },
            ));
        }
    }

    // Lent names: a first-level label of an own zone, not reserved, not routed.
    let mut lent = BTreeMap::new();
    for (i, l) in table.lends.iter().enumerate() {
        let at = format!("lend.{i}");
        let zone_name = l.zone.clone().unwrap_or_else(|| primary.clone());
        let owned = table
            .zones
            .iter()
            .any(|z| z.name == zone_name && !z.borrowed());
        if !owned {
            out.push(err(
                own::LEND,
                format!("{at}.zone"),
                format!("{zone_name} is not a zone the space owns, so it cannot lend a name of it"),
            ));
            continue;
        }
        if !label(&l.name) || RESERVED_LABELS.contains(&l.name.as_str()) {
            out.push(err(
                own::LEND,
                format!("{at}.name"),
                format!("`{}` is not a label that may be lent", l.name),
            ));
            continue;
        }
        let host = format!("{}.{zone_name}", l.name);
        if redirects.contains_key(&host) || mounts.contains_key(&host) {
            out.push(err(
                own::HOST_TAKEN,
                format!("{at}.name"),
                format!("{host} already answers a route of this space"),
            ));
            continue;
        }
        if lent
            .insert(
                host.clone(),
                Lent {
                    name: l.name.clone(),
                    to: l.to.clone(),
                    uses: l.uses.clone(),
                    until: l.until.clone(),
                },
            )
            .is_some()
        {
            out.push(err(
                own::LEND,
                format!("{at}.name"),
                format!("{host} is lent twice"),
            ));
        }
    }

    // A second zone answers 404 until a route says otherwise (open question 21): say so. Not a
    // borrowed name: with no route there the space's console is at its root (spaces.host's
    // `console_page`), and a redirect would hide it.
    for (i, z) in table
        .zones
        .iter()
        .enumerate()
        .filter(|(_, z)| !z.borrowed())
    {
        let routed = redirects
            .keys()
            .chain(mounts.keys())
            .any(|h| zone_of(&table.zones, h).is_some_and(|hz| hz.name == z.name));
        let web = z
            .borrowed_for
            .as_ref()
            .is_none_or(|u| u.contains(&Use::Site) || u.contains(&Use::Console));
        if z.name != primary && !routed && web {
            notes.push(
                Problem::note(
                    own::ZONE_UNROUTED,
                    format!(
                        "{} has no route, so it answers 404 everywhere; to send it to the primary zone, add a redirect route",
                        z.name
                    ),
                )
                .at_path(format!("zone.{i}")),
            );
        }
    }

    let mut hosts = BTreeMap::new();
    for (h, (_, r)) in &redirects {
        hosts.insert(h.clone(), Host::Redirect(r.clone()));
    }
    for (h, list) in mounts {
        if redirects.contains_key(&h) {
            continue;
        }
        let mut ms: Vec<Mount> = list.into_iter().map(|(_, m)| m).collect();
        ms.sort_by(|a, b| {
            b.path
                .len()
                .cmp(&a.path.len())
                .then_with(|| a.path.cmp(&b.path))
        });
        let mut ps: Vec<Private> = private
            .remove(&h)
            .unwrap_or_default()
            .into_iter()
            .map(|(_, p)| p)
            .collect();
        ps.sort_by(|a, b| {
            b.path
                .len()
                .cmp(&a.path.len())
                .then_with(|| a.path.cmp(&b.path))
        });
        let mut reserved: Vec<String> = RESERVED_PATHS.iter().map(|p| (*p).to_owned()).collect();
        if let Some((ch, cp)) = &console_host
            && *ch == h
            && cp != "/"
        {
            reserved.push(CONSOLE_API.into());
        }
        let mut rs: Vec<PathRedirect> = on_paths
            .remove(&h)
            .unwrap_or_default()
            .into_iter()
            .map(|(_, p)| p)
            .collect();
        rs.sort_by(|a, b| {
            b.path
                .len()
                .cmp(&a.path.len())
                .then_with(|| a.path.cmp(&b.path))
        });
        hosts.insert(
            h,
            Host::Served {
                mounts: ms,
                private: ps,
                reserved,
                redirects: rs,
            },
        );
    }
    out.into_result(Compiled {
        primary,
        zones: table.zones.clone(),
        hosts,
        lent,
        notes,
    })
}

/// The path of a redirect's `to`, as a directory path (`/` when it names none).
fn target_path(to: &str) -> String {
    let rest = to.strip_prefix("https://").unwrap_or(to);
    rest.find('/')
        .and_then(|i| dir_path(&rest[i..]))
        .unwrap_or_else(|| "/".into())
}
