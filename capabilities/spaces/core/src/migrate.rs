//! The one-time migration: the platform's stored instance records, in either layout they have
//! been stored in, to the new record (design.md, "The cost": "read both forms, write the new
//! one once, refuse a setting given in both").
//!
//! Today's records are stored as JSON in one of two layouts: the *flat* one (`capabilities` by
//! catalogue id, `publishing`, `source`, `redirects` at the top) and the *reshaped* one
//! (each capability at its catalogue field: `data`, `data.email`, `cloud.gateway`,
//! `instance.mcp-federation`; `site.publishing`, `site.passkeys`, `repo.source`,
//! `network.redirects`). [`migrate`] reads either, as the platform's `layout::unshape` did, then
//! writes the new form:
//!
//! | Today | New record |
//! |---|---|
//! | `zones = ["a", "b"]` | `[[zone]]` rows, the first primary |
//! | `pins` | each capability's `pin` |
//! | `capabilities.<id>` with `placement` and provider fields | `capabilities.<component>` with `placement` and `options` (renamed: [`RENAMES`]) |
//! | `publishing`, `source`, `ci`, `observability` profiles | capabilities of those names, when enabled |
//! | `sites[].targets` (zone, domain, path mount) | `[[route]]` rows serving the site |
//! | `sites[].targets` (platform subdomain) | a `[[borrow]]` from the home space, its route, and the home space's `[[lend]]` ([`migrate_all`]) |
//! | `sites[].auth = "passkey"`, `allow` | `[[access]]` rows (`site` → `visitors`, an id → `visitor:<id>`) |
//! | `redirects` | `[[route]]` rows with a `redirect` |
//! | `mcp-federation` grants | `[[accept]]` on the home space, `[[share]]` on a linked one |
//!
//! Every setting is accounted for: a field the old shapes do not know is refused, never dropped.
//! What is dropped on purpose (a disabled profile, a grant with no tools, a grant that could
//! never take effect) is reported as a `spaces.migrate.dropped` note.
//!
//! The migration is approved once for all spaces: [`proposal`] is one bundle with a subject per
//! space, bound to each record's digest before and after (design.md, open question 8).

use std::collections::BTreeMap;

use base64::Engine as _;
use pigeon_kit::change::Bundle;
use pigeon_kit::{Address, Digest, Problem, Problems, Severity, Subject};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

use crate::codes;
use crate::meaning;
use crate::record::{
    ALL_APPS, Accept, AccessRule, Account, Borrow, Face, Lend, Place, PlatformHost, Record,
    Redirect, Repo, Route, Selection, Share, Site, Zone,
};

/// Where each catalogue capability sat in the reshaped layout, deepest first so children are
/// taken out before the capability they sit in (the platform's catalogue `field`s).
pub const FIELDS: &[(&str, &str)] = &[
    ("data-email", "data.email"),
    ("data-ingest", "data.ingest"),
    ("data-ingest-email", "data.email_import"),
    ("cloud", "cloud.gateway"),
    ("digitalocean", "cloud.digitalocean"),
    ("mcp-federation", "instance.mcp-federation"),
    ("jobs", "jobs"),
    ("data", "data"),
];

/// The namespaces of the reshaped layout that are no setting of their own.
pub const NAMESPACES: &[&str] = &["site", "network", "cloud", "instance"];

/// Catalogue ids the flat layout used before a rename: `email` was `data-email`.
const RENAMED: &[(&str, &str)] = &[("email", "data-email")];

/// The platform's catalogue ids that are new components here (mapping.md). An id not listed
/// keeps its name: the platform still hosts it under that name.
pub const RENAMES: &[(&str, &str)] = &[
    ("data", "content"),
    ("data-ingest", "buckets.import"),
    ("data-ingest-email", "email.backfill"),
    ("data-email", "email.receive"),
    ("digitalocean", "cloud.digitalocean"),
];

/// The federation capability's id: its grants become `share` and `accept`.
pub const FEDERATION: &str = "mcp-federation";

/// The platform's federated read tools, and the tool each is now.
pub const READ_TOOLS: &[(&str, &str)] = &[
    (
        "digitalocean_droplet_status",
        "cloud.digitalocean.droplet_status",
    ),
    (
        "digitalocean_droplet_jobs",
        "cloud.digitalocean.droplet_jobs",
    ),
    ("digitalocean_droplet_job", "cloud.digitalocean.droplet_job"),
];

/// The settings a capability could hold in today's record (`CapabilitySettings`).
const SETTINGS: &[&str] = &[
    "placement",
    "connections",
    "source_generations",
    "backblaze",
    "team_id",
    "scaleway",
    "spaces",
    "droplet_health",
    "audit_bucket",
    "federation",
    "store",
    "store_override",
    "tier",
    "backup",
    "multipart_publisher",
    "multipart_mint",
    "read",
    "domain",
    "recipient_mailboxes",
    "addresses",
    "forward",
];

/// What the migration needs from the host: the platform's zone (where platform subdomains are)
/// and the home space's id (which lends them).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Context {
    pub platform_zone: String,
    pub home: String,
}

/// The name a catalogue id has here.
pub fn renamed(id: &str) -> &str {
    RENAMES
        .iter()
        .find(|(old, _)| *old == id)
        .map_or(id, |(_, new)| new)
}

/// The digest the platform bound approvals to: base64url SHA-256 of the stored JSON text.
pub fn legacy_digest(text: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(text.as_bytes()))
}

fn fail(code: pigeon_kit::Code, at: &str, message: impl Into<String>) -> Problems {
    let p = Problem::error(code, message);
    Problems::one(if at.is_empty() { p } else { p.at_path(at) })
}

fn note(at: &str, message: impl Into<String>) -> Problem {
    Problem::new(codes::MIGRATE_DROPPED, Severity::Note, message).at_path(at)
}

// ---------------------------------------------------------------------------------------------
// Reading both of today's layouts (the platform's `layout::unshape`).
// ---------------------------------------------------------------------------------------------

fn take(m: &mut Map<String, Value>, path: &[&str]) -> Option<Value> {
    let (last, parents) = path.split_last()?;
    let mut at = m;
    for p in parents {
        at = at.get_mut(*p)?.as_object_mut()?;
    }
    at.remove(*last)
}

fn set_flat(
    m: &mut Map<String, Value>,
    key: &str,
    value: Value,
    path: &str,
) -> Result<(), Problems> {
    if m.contains_key(key) {
        return Err(fail(
            codes::MIGRATE_BOTH,
            path,
            format!("the record sets both {path} and the old {key}: keep {path}"),
        ));
    }
    m.insert(key.into(), value);
    Ok(())
}

/// The record, in the reshaped layout or the flat one, in the flat form: capabilities by
/// catalogue id under `capabilities`.
pub fn unshape(value: Value) -> Result<Value, Problems> {
    let Value::Object(mut m) = value else {
        return Err(fail(
            codes::MIGRATE_INVALID,
            "",
            "a stored record is a JSON object",
        ));
    };
    let mut caps = match m.remove("capabilities") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(c)) => c,
        Some(_) => {
            return Err(fail(
                codes::MIGRATE_INVALID,
                "capabilities",
                "capabilities must be an object",
            ));
        }
    };
    for (old, new) in RENAMED {
        if let Some(v) = caps.remove(*old) {
            if caps.contains_key(*new) {
                return Err(fail(
                    codes::MIGRATE_BOTH,
                    &format!("capabilities.{old}"),
                    format!("the record sets both capabilities.{old} and {new}"),
                ));
            }
            caps.insert((*new).into(), v);
        }
    }
    for (name, path) in FIELDS {
        let parts: Vec<&str> = path.split('.').collect();
        let Some(v) = take(&mut m, &parts) else {
            continue;
        };
        if caps.contains_key(*name) {
            return Err(fail(
                codes::MIGRATE_BOTH,
                path,
                format!("the record sets both {path} and capabilities.{name}: keep {path}"),
            ));
        }
        caps.insert((*name).into(), v);
    }
    if let Some(mail) = caps.get("data-email")
        && mail["recipient_mailboxes"] == true
        && (mail.get("addresses").is_some() || mail["forward"].get("scope").is_some())
    {
        return Err(fail(
            codes::MIGRATE_OBSOLETE,
            "data.email",
            "with recipient mailboxes on, data.email holds no addresses and no forward scope",
        ));
    }
    let mut passkeys = Map::new();
    if let Some(site) = m.remove("site") {
        let Value::Object(mut site) = site else {
            return Err(fail(
                codes::MIGRATE_INVALID,
                "site",
                "site must be an object",
            ));
        };
        if let Some(p) = site.remove("publishing") {
            set_flat(&mut m, "publishing", p, "site.publishing")?;
        }
        match site.remove("passkeys") {
            None => {}
            Some(Value::Object(p)) => passkeys = p,
            Some(_) => {
                return Err(fail(
                    codes::MIGRATE_INVALID,
                    "site.passkeys",
                    "site.passkeys must be an object of site names",
                ));
            }
        }
        if let Some(k) = site.keys().next() {
            return Err(fail(
                codes::MIGRATE_UNKNOWN_FIELD,
                &format!("site.{k}"),
                format!("unknown field site.{k}"),
            ));
        }
    }
    if !passkeys.is_empty() {
        let Some(Value::Array(sites)) = m.get_mut("sites") else {
            return Err(fail(
                codes::MIGRATE_INVALID,
                "site.passkeys",
                "site.passkeys names sites, and the record has none",
            ));
        };
        for (name, entry) in passkeys {
            let at = format!("site.passkeys.{name}");
            let Value::Object(mut entry) = entry else {
                return Err(fail(
                    codes::MIGRATE_INVALID,
                    &at,
                    format!("{at} must be an object"),
                ));
            };
            let allow = entry.remove("allow").unwrap_or_else(|| json!([]));
            if let Some(k) = entry.keys().next() {
                return Err(fail(
                    codes::MIGRATE_UNKNOWN_FIELD,
                    &format!("{at}.{k}"),
                    format!("unknown field {at}.{k}"),
                ));
            }
            let Some(site) = sites
                .iter_mut()
                .filter_map(Value::as_object_mut)
                .find(|s| s.get("name").and_then(Value::as_str) == Some(name.as_str()))
            else {
                return Err(fail(
                    codes::MIGRATE_INVALID,
                    &at,
                    format!("{at} names no site of the record"),
                ));
            };
            if site.contains_key("auth") {
                return Err(fail(
                    codes::MIGRATE_BOTH,
                    &at,
                    format!("the record sets both {at} and the old sites[].auth: keep {at}"),
                ));
            }
            site.insert("auth".into(), json!("passkey"));
            site.insert("allow".into(), allow);
        }
    }
    if let Some(Value::Object(repo)) = m.get_mut("repo")
        && let Some(source) = repo.remove("source")
    {
        let none = repo.is_empty();
        set_flat(&mut m, "source", source, "repo.source")?;
        if none {
            m.insert("repo".into(), Value::Null);
        }
    }
    if let Some(network) = m.remove("network") {
        let Value::Object(mut network) = network else {
            return Err(fail(
                codes::MIGRATE_INVALID,
                "network",
                "network must be an object",
            ));
        };
        if let Some(r) = network.remove("redirects") {
            set_flat(&mut m, "redirects", r, "network.redirects")?;
        }
        if let Some(k) = network.keys().next() {
            return Err(fail(
                codes::MIGRATE_UNKNOWN_FIELD,
                &format!("network.{k}"),
                format!("unknown field network.{k}"),
            ));
        }
    }
    for ns in NAMESPACES {
        match m.remove(*ns) {
            None => {}
            Some(Value::Object(rest)) if rest.is_empty() => {}
            Some(Value::Object(rest)) => {
                let k = rest.keys().next().cloned().unwrap_or_default();
                return Err(fail(
                    codes::MIGRATE_UNKNOWN_FIELD,
                    &format!("{ns}.{k}"),
                    format!("unknown field {ns}.{k}"),
                ));
            }
            Some(_) => {
                return Err(fail(
                    codes::MIGRATE_INVALID,
                    ns,
                    format!("{ns} must be an object"),
                ));
            }
        }
    }
    if let Some(storage) = m.remove("storage") {
        let Some(Value::Object(data)) = caps.get_mut("data") else {
            return Err(fail(
                codes::MIGRATE_INVALID,
                "storage",
                "the old storage profile is read through the data store: enable data",
            ));
        };
        if data.contains_key("read") {
            return Err(fail(
                codes::MIGRATE_BOTH,
                "storage",
                "the record sets both data.read and the old storage: keep data.read",
            ));
        }
        data.insert("read".into(), storage);
    }
    if let Some(ingest) = m.remove("ingest")
        && ingest.get("state").and_then(Value::as_str) != Some("disabled")
    {
        return Err(fail(
            codes::MIGRATE_OBSOLETE,
            "ingest",
            "the old ingest profile is removed: data.ingest supersedes it",
        ));
    }
    if !caps.is_empty() {
        m.insert("capabilities".into(), Value::Object(caps));
    }
    Ok(Value::Object(m))
}

// ---------------------------------------------------------------------------------------------
// Today's flat form, field by field: every field is known, so none is lost.
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Old {
    id: String,
    title: String,
    account: Account,
    #[serde(default)]
    shared_sites: bool,
    #[serde(default)]
    zones: Vec<String>,
    #[serde(default)]
    repo: Option<Repo>,
    #[serde(default)]
    sites: Vec<OldSite>,
    #[serde(default)]
    worker: Option<String>,
    #[serde(default)]
    worker_override: bool,
    #[serde(default)]
    pins: BTreeMap<String, String>,
    #[serde(default)]
    publishing: Option<Profile>,
    #[serde(default)]
    source: Option<Profile>,
    #[serde(default)]
    ci: Option<Profile>,
    #[serde(default)]
    observability: Option<Profile>,
    #[serde(default)]
    redirects: Vec<OldRedirect>,
    #[serde(default)]
    platform: Option<PlatformHost>,
    #[serde(default)]
    capabilities: BTreeMap<String, Map<String, Value>>,
    #[serde(default)]
    version: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OldSite {
    name: String,
    bucket: String,
    #[serde(default)]
    bucket_override: bool,
    #[serde(default)]
    jurisdiction: Option<String>,
    #[serde(default)]
    build: Option<String>,
    #[serde(default)]
    targets: Vec<Target>,
    #[serde(default)]
    auth: Option<String>,
    #[serde(default)]
    allow: Vec<String>,
    #[serde(default)]
    template: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Target {
    Preview,
    Zone {
        hostname: String,
        route: String,
        #[serde(default)]
        enabled: bool,
    },
    Domain {
        hostname: String,
    },
    PathMount {
        hostname: String,
        segment: String,
    },
    Subdomain {
        label: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OldRedirect {
    host: String,
    to: String,
    #[serde(default)]
    status: Option<u16>,
    #[serde(default)]
    keep_path: Option<bool>,
}

/// A profile: `{"state": "enabled", ...settings}` or `{"state": "disabled"}`.
#[derive(Deserialize)]
struct Profile {
    state: String,
    #[serde(flatten)]
    settings: Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    peer: String,
    person: String,
    #[serde(default)]
    app: String,
    #[serde(default)]
    all_apps: bool,
    #[serde(default)]
    tools: Vec<String>,
}

/// One record migrated.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Migrated {
    /// The space.
    pub id: String,
    /// The digest the platform bound approvals to ([`legacy_digest`] of the stored text).
    pub before: String,
    /// The new record's digest.
    pub after: Digest,
    pub record: Record,
    /// What was dropped on purpose, as notes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Problem>,
}

/// A platform subdomain a linked space had: the home space lends it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Subdomain {
    label: String,
    to: String,
}

struct Converted {
    record: Record,
    notes: Vec<Problem>,
    subdomains: Vec<Subdomain>,
}

/// The path a Worker route pattern (`host/*`, `host/blog/*`) serves under.
fn pattern_path(route: &str, host: &str) -> String {
    let rest = route.strip_prefix(host).unwrap_or(route);
    let rest = rest.trim_end_matches('*');
    let mut p = if rest.starts_with('/') {
        rest.to_owned()
    } else {
        format!("/{rest}")
    };
    if !p.ends_with('/') {
        p.push('/');
    }
    p
}

fn who(allow: &str) -> String {
    if allow == "site" {
        "visitors".into()
    } else {
        format!("visitor:{allow}")
    }
}

fn select<'a>(
    caps: &'a mut BTreeMap<String, Selection>,
    name: &str,
    from: &str,
) -> Result<&'a mut Selection, Problems> {
    if caps.contains_key(name) {
        return Err(fail(
            codes::MIGRATE_BOTH,
            from,
            format!("{from} and another setting both become capabilities.{name}"),
        ));
    }
    Ok(caps.entry(name.to_owned()).or_default())
}

fn convert(value: Value, ctx: &Context) -> Result<Converted, Problems> {
    let flat = unshape(value)?;
    let old: Old = serde_json::from_value(flat).map_err(|e| {
        let msg = e.to_string();
        let code = if msg.contains("unknown field") {
            codes::MIGRATE_UNKNOWN_FIELD
        } else {
            codes::MIGRATE_INVALID
        };
        fail(code, "", format!("the stored record does not read: {msg}"))
    })?;
    let home = old.account == Account::Home;
    let mut notes = Vec::new();
    let mut subdomains = Vec::new();
    let mut r = Record::new(old.id.clone(), old.title, old.account);
    r.version = old.version;
    r.repo = old.repo;
    r.worker = old.worker;
    r.worker_override = old.worker_override;
    r.shared_sites = old.shared_sites;
    r.platform = old.platform;
    r.zones = old
        .zones
        .into_iter()
        .enumerate()
        .map(|(i, name)| Zone {
            name,
            primary: i == 0,
            // Today's sites are public: they keep their face.
            face: Face::Site,
        })
        .collect();

    // Capabilities: placement stays, everything else is its options.
    let mut caps: BTreeMap<String, Selection> = BTreeMap::new();
    let mut grants: Vec<Grant> = Vec::new();
    for (id, mut settings) in old.capabilities {
        let at = format!("capabilities.{id}");
        if let Some(k) = settings.keys().find(|k| !SETTINGS.contains(&k.as_str())) {
            return Err(fail(
                codes::MIGRATE_UNKNOWN_FIELD,
                &format!("{at}.{k}"),
                format!("{id} has no setting {k}"),
            ));
        }
        let placement = match settings.remove("placement") {
            None | Some(Value::Null) => None,
            Some(p) => Some(serde_json::from_value::<Place>(p).map_err(|_| {
                fail(
                    codes::MIGRATE_INVALID,
                    &format!("{at}.placement"),
                    "a placement is inline or own_worker",
                )
            })?),
        };
        let federation = settings.remove("federation");
        if id == FEDERATION {
            if let Some(f) = federation {
                grants = serde_json::from_value(f).map_err(|e| {
                    fail(
                        codes::MIGRATE_INVALID,
                        &format!("{at}.federation"),
                        format!("the grants do not read: {e}"),
                    )
                })?;
            }
            if placement.is_some() || !settings.is_empty() {
                notes.push(note(
                    &at,
                    "federation is no capability now: only its grants are kept, as share and accept",
                ));
            }
            continue;
        }
        if federation.is_some() {
            return Err(fail(
                codes::MIGRATE_INVALID,
                &format!("{at}.federation"),
                format!("{id} holds grants, which only {FEDERATION} may"),
            ));
        }
        let sel = select(&mut caps, renamed(&id), &at)?;
        sel.placement = placement;
        sel.options = settings;
    }
    for (name, profile, keep) in [
        ("publishing", old.publishing, &["site"][..]),
        ("source", old.source, &[][..]),
        ("ci", old.ci, &["jobs"][..]),
        ("observability", old.observability, &[][..]),
    ] {
        let Some(p) = profile else { continue };
        match p.state.as_str() {
            "enabled" => {}
            "disabled" if p.settings.is_empty() => {
                notes.push(note(
                    name,
                    format!("{name} was disabled, so it is left out"),
                ));
                continue;
            }
            _ => {
                return Err(fail(
                    codes::MIGRATE_INVALID,
                    name,
                    format!("{name} is {{state = enabled}} or {{state = disabled}}"),
                ));
            }
        }
        if let Some(k) = p.settings.keys().find(|k| !keep.contains(&k.as_str())) {
            return Err(fail(
                codes::MIGRATE_UNKNOWN_FIELD,
                &format!("{name}.{k}"),
                format!("{name} has no setting {k}"),
            ));
        }
        select(&mut caps, name, name)?.options = p.settings;
    }
    for (component, pin) in old.pins {
        caps.entry(renamed(&component).to_owned()).or_default().pin = Some(pin);
    }
    r.capabilities = caps;

    // Sites: where they answer becomes routes, who may enter becomes access.
    for s in old.sites {
        let mut site = Site {
            name: s.name.clone(),
            bucket: s.bucket,
            bucket_override: s.bucket_override,
            jurisdiction: s.jurisdiction,
            build: s.build,
            template: s.template,
            preview: false,
        };
        let mut places: Vec<(String, String)> = Vec::new();
        for t in s.targets {
            let (host, path, enabled) = match t {
                Target::Preview => {
                    site.preview = true;
                    continue;
                }
                Target::Zone {
                    hostname,
                    route,
                    enabled,
                } => {
                    let path = pattern_path(&route, &hostname);
                    (hostname, path, enabled)
                }
                Target::Domain { hostname } => (hostname, "/".into(), true),
                Target::PathMount { hostname, segment } => (hostname, format!("/{segment}/"), true),
                Target::Subdomain { label } => {
                    let host = format!("{label}.{}", ctx.platform_zone);
                    if !home {
                        if !r.borrow.iter().any(|b| b.name == host) {
                            r.borrow.push(Borrow {
                                name: host.clone(),
                                from: ctx.home.clone(),
                                face: Face::Site,
                            });
                        }
                        subdomains.push(Subdomain {
                            label,
                            to: r.id.clone(),
                        });
                    }
                    (host, "/".into(), true)
                }
            };
            r.routes.push(Route {
                hosts: vec![host.clone()],
                path: path.clone(),
                site: Some(s.name.clone()),
                redirect: None,
                enabled,
            });
            places.push((host, path));
        }
        match s.auth.as_deref() {
            None => {
                if !s.allow.is_empty() {
                    notes.push(note(
                        &format!("sites.{}.allow", s.name),
                        "allow without passkey sign-in admitted no one: left out",
                    ));
                }
            }
            Some("passkey") => {
                let mut by_path: BTreeMap<String, Vec<String>> = BTreeMap::new();
                for (host, path) in &places {
                    by_path.entry(path.clone()).or_default().push(host.clone());
                }
                for (path, hosts) in by_path {
                    r.access.push(AccessRule {
                        hosts,
                        path,
                        allow: s.allow.iter().map(|a| who(a)).collect(),
                    });
                }
            }
            Some(other) => {
                return Err(fail(
                    codes::MIGRATE_INVALID,
                    &format!("sites.{}.auth", s.name),
                    format!("`{other}` is no sign-in: the only one is passkey"),
                ));
            }
        }
        r.sites.push(site);
    }
    for red in old.redirects {
        r.routes.push(Route {
            hosts: vec![red.host],
            path: "/".into(),
            site: None,
            redirect: Some(Redirect {
                to: red.to,
                keep_path: red.keep_path.unwrap_or(true),
                status: red.status.unwrap_or(301),
            }),
            enabled: true,
        });
    }

    // Grants: the home space accepts, a linked space shares.
    for (i, g) in grants.into_iter().enumerate() {
        let at = format!("{FEDERATION}.federation.{i}");
        if g.tools.is_empty() {
            notes.push(note(&at, "a grant with no tools granted nothing: left out"));
            continue;
        }
        let mut tools = Vec::new();
        for t in &g.tools {
            let Some((_, new)) = READ_TOOLS.iter().find(|(old, _)| old == t) else {
                return Err(fail(
                    codes::MIGRATE_TOOL,
                    &format!("{at}.tools"),
                    format!("{t} is not one of the federated read tools"),
                ));
            };
            tools.push((*new).to_owned());
        }
        let app = if g.all_apps {
            ALL_APPS.to_owned()
        } else {
            g.app
        };
        if home {
            r.accept.push(Accept {
                peer: g.peer,
                person: g.person,
                app,
                tools: Some(tools),
            });
        } else if g.peer == ctx.home {
            r.share.push(Share {
                peer: g.peer,
                person: g.person,
                app,
                tools,
            });
        } else {
            notes.push(note(
                &at,
                format!(
                    "a grant to {}, which is not the home space, never took effect: left out",
                    g.peer
                ),
            ));
        }
    }
    // A Worker that already exists keeps its name: where the new form would derive another
    // (a space whose id is its platform subdomain derived the neutral lent-name Worker when
    // this migration was fixed), the record says so. Compared with that neutral name, not with
    // today's derivation, so what the migration writes and its digests do not move.
    if r.lent_name().is_some()
        && r.worker.is_some()
        && r.worker.as_deref() != Some(crate::check::LENT_WORKER)
    {
        r.worker_override = true;
    }
    Ok(Converted {
        record: r,
        notes,
        subdomains,
    })
}

/// Whether a stored value is already a record of the new form. Today's stored records always
/// carry `zones` and `sites` (the platform writes them even when empty), which the new form
/// does not know, so they never read as one.
pub fn is_new(value: &Value) -> bool {
    serde_json::from_value::<Record>(value.clone()).is_ok()
}

/// Migrates one stored record's text: `Ok(None)` when it needs nothing (already the new form,
/// or a rename's tombstone), `Err` when it cannot be read.
pub fn migrate(text: &str, ctx: &Context) -> Result<Option<Migrated>, Problems> {
    Ok(migrate_one(text, ctx)?.map(|(m, _)| m))
}

fn migrate_one(text: &str, ctx: &Context) -> Result<Option<(Migrated, Vec<Subdomain>)>, Problems> {
    let value: Value = serde_json::from_str(text).map_err(|e| {
        fail(
            codes::MIGRATE_INVALID,
            "",
            format!("the stored record is not JSON: {e}"),
        )
    })?;
    if value.get("renamed_to").is_some() || is_new(&value) {
        return Ok(None);
    }
    let c = convert(value, ctx)?;
    let after = meaning::digest(&c.record)?;
    Ok(Some((
        Migrated {
            id: c.record.id.clone(),
            before: legacy_digest(text),
            after,
            record: c.record,
            notes: c.notes,
        },
        c.subdomains,
    )))
}

/// A record that could not be migrated, and why: left as it is.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Failed {
    pub id: String,
    pub problems: Problems,
}

/// What migrating every stored record gives.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Migration {
    /// The records to write in the new form.
    pub done: Vec<Migrated>,
    /// The records that need nothing.
    pub unchanged: Vec<String>,
    /// The records that cannot be read: left as they are, and listed.
    pub failed: Vec<Failed>,
}

/// Migrates every stored record (`(id, text)`), and gives the home space a `[[lend]]` for each
/// platform subdomain a linked space served, so each lease has both its halves.
pub fn migrate_all(stored: &[(String, String)], ctx: &Context) -> Migration {
    let mut out = Migration::default();
    let mut lends: Vec<Subdomain> = Vec::new();
    let mut home_text: Option<&str> = None;
    for (id, text) in stored {
        if *id == ctx.home {
            home_text = Some(text);
        }
        match migrate_one(text, ctx) {
            Ok(Some((m, subs))) => {
                lends.extend(subs);
                out.done.push(m);
            }
            Ok(None) => out.unchanged.push(id.clone()),
            Err(p) => out.failed.push(Failed {
                id: id.clone(),
                problems: p,
            }),
        }
    }
    if lends.is_empty() {
        return out;
    }
    // The home space's record: migrated in this run, or already of the new form.
    let index = match out.done.iter().position(|m| m.id == ctx.home) {
        Some(i) => Some(i),
        None => home_text
            .and_then(|t| serde_json::from_str::<Record>(t).ok())
            .and_then(|record| {
                let text = home_text?;
                let after = meaning::digest(&record).ok()?;
                out.unchanged.retain(|u| *u != ctx.home);
                out.done.push(Migrated {
                    id: ctx.home.clone(),
                    before: legacy_digest(text),
                    after,
                    record,
                    notes: Vec::new(),
                });
                Some(out.done.len() - 1)
            }),
    };
    let Some(i) = index else {
        out.failed.push(Failed {
            id: ctx.home.clone(),
            problems: fail(
                codes::MIGRATE_NO_HOME,
                "",
                format!(
                    "{} platform subdomains are lent by the home space {}, whose record is not \
                     here to lend them",
                    lends.len(),
                    ctx.home
                ),
            ),
        });
        return out;
    };
    let home = &mut out.done[i];
    for s in lends {
        let row = Lend {
            name: s.label,
            zone: Some(ctx.platform_zone.clone()),
            to: s.to,
            uses: vec!["site".into()],
            until: None,
            face: Default::default(),
        };
        if !home.record.lend.contains(&row) {
            home.record.lend.push(row);
        }
    }
    if let Ok(d) = meaning::digest(&home.record) {
        home.after = d;
    }
    out
}

/// The migration as one approval: a bundle with a subject per migrated space
/// (`<space>:spaces.migrate`), each bound to its stored digest, approved once by the owner.
pub fn proposal(m: &Migration) -> Result<Bundle, Problems> {
    let mut subjects = Vec::new();
    for done in &m.done {
        let change = json!({
            "before": done.before,
            "after": done.after.to_string(),
            "record": meaning::meaning(&done.record)?,
        });
        subjects.push(
            Subject::new(Address::new(done.id.as_str(), "spaces", "migrate"), change)
                .observed("record", done.before.as_str()),
        );
    }
    Ok(Bundle(subjects))
}
