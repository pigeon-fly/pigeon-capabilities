//! The record's shape: what a space is, what it runs and whom it trusts (design.md,
//! "Selection: in the space", "`spaces/core`: grants are part of the record", "Zones",
//! "Routes", "Leases", "On or off, in the record"); `[[trust]]` is [`crate::trust`]'s.
//!
//! ```toml
//! id      = "tenant-a"
//! title   = "Tenant A"
//! account = { kind = "linked", account_id = "00000000000000000000000000000001" }
//! version = 3
//!
//! [capabilities."buckets.hydrate"]
//! pin       = "^2"
//! placement = "own_worker"
//! options   = { source = "backblaze", bucket = "example-source-bucket" }
//!
//! [[zone]]
//! name    = "example-b.test"
//! primary = true
//!
//! [[route]]
//! hosts = ["example-b.test"]
//! path  = "/"
//! site  = "main"
//!
//! [[share]]
//! peer   = "home-a"
//! person = "person-b"
//! app    = "*"
//! tools  = ["cloud.digitalocean.droplet_jobs"]
//! ```
//!
//! The record holds data only: what each part means for routing (`web.routes`), names
//! (`spaces.names`), calls (`spaces.federation`) and what runs (`spaces.catalogue`) is decided
//! there. [`crate::check`] holds the record's own rules.

use std::collections::BTreeMap;

use pigeon_kit::Placement;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The component a space turns its console on with (design.md, "The console, per space").
pub const CONSOLE: &str = "web.console";

/// What an `app` of `*` means in a share or an accept: every OAuth app the person registered,
/// now and later.
pub const ALL_APPS: &str = "*";

/// A space's record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    /// The space's id: `tenant-a`, `example/site`, or for the home space one of its zones.
    pub id: String,
    /// A short title for people.
    pub title: String,
    /// The account the space lives in.
    pub account: Account,
    /// The record's version: bumped by every approved change, and not part of its meaning.
    #[serde(default)]
    pub version: u64,
    /// The source repository, if there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<Repo>,
    /// The one Worker in the space's account that serves it: by default named after its primary
    /// zone (`check::worker_for`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// Whether `worker` may differ from the derived name. The person sees it in the diff.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worker_override: bool,
    /// Whether the space is a tenant of a shared account (`spaces.tenancy`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared_sites: bool,
    /// Where the platform itself is served: the home space alone names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<PlatformHost>,
    /// The capabilities the space turns on, by component name, each with its pin, placement
    /// and options, checked against the declarations by `spaces.catalogue::resolve`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub capabilities: BTreeMap<String, Selection>,
    /// The zones the space owns: `[[zone]]`.
    #[serde(rename = "zone", default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<Zone>,
    /// The sites it builds and serves: `[[site]]`.
    #[serde(rename = "site", default, skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<Site>,
    /// What answers at each host and path: `[[route]]`.
    #[serde(rename = "route", default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<Route>,
    /// Who may enter a path: `[[access]]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub access: Vec<AccessRule>,
    /// Tools this space lets a peer's callers read: `[[share]]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub share: Vec<Share>,
    /// Peers this space's callers may reach: `[[accept]]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accept: Vec<Accept>,
    /// Names of this space's zones lent to another space: `[[lend]]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lend: Vec<Lend>,
    /// Names this space serves that another space lent it: `[[borrow]]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub borrow: Vec<Borrow>,
    /// Other platforms this one trusts: `[[trust]]`, the home space's only (`crate::trust`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trust: Vec<crate::trust::Trust>,
}

impl Record {
    /// A record with nothing but its id, title and account.
    pub fn new(id: impl Into<String>, title: impl Into<String>, account: Account) -> Self {
        Record {
            id: id.into(),
            title: title.into(),
            account,
            version: 0,
            repo: None,
            worker: None,
            worker_override: false,
            shared_sites: false,
            platform: None,
            capabilities: BTreeMap::new(),
            zones: Vec::new(),
            sites: Vec::new(),
            routes: Vec::new(),
            access: Vec::new(),
            share: Vec::new(),
            accept: Vec::new(),
            lend: Vec::new(),
            borrow: Vec::new(),
            trust: Vec::new(),
        }
    }

    /// Whether it is the home space: the one in the platform's own account.
    pub fn is_home(&self) -> bool {
        self.account == Account::Home
    }

    /// The primary zone's name: the one marked primary, else the first.
    pub fn primary_zone(&self) -> Option<&str> {
        self.zones
            .iter()
            .find(|z| z.primary)
            .or_else(|| self.zones.first())
            .map(|z| z.name.as_str())
    }

    /// Whether `host` is one of its zones or under one, or a name it borrows.
    pub fn owns_host(&self, host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        self.zones.iter().any(|z| in_zone(&host, &z.name))
            || self
                .borrow
                .iter()
                .any(|b| b.name.eq_ignore_ascii_case(&host))
    }

    /// Whether `host` is a name it borrows.
    pub fn borrows(&self, host: &str) -> bool {
        self.borrow
            .iter()
            .any(|b| b.name.eq_ignore_ascii_case(host))
    }

    /// Whether the space receives mail at `zone`'s apex itself: `email.receive` is on and
    /// `zone` is one of its `domains` (plan.md M) or, without them, its `domain` (the primary
    /// zone when unset).
    pub fn mail_at_apex(&self, zone: &str) -> bool {
        let Some(sel) = self.capabilities.get(RECEIVE) else {
            return false;
        };
        if let Some(domains) = sel
            .options
            .get("domains")
            .and_then(Value::as_object)
            .filter(|d| !d.is_empty())
        {
            return domains
                .keys()
                .any(|d| d.trim_end_matches('.').eq_ignore_ascii_case(zone));
        }
        let domain = sel
            .options
            .get("domain")
            .and_then(Value::as_str)
            .or(self.primary_zone());
        domain.is_some_and(|d| d.trim_end_matches('.').eq_ignore_ascii_case(zone))
    }

    /// How many mail domains of `zone` its leases and its own mail use: one per name lent there
    /// for mail, and the apex when the space receives mail there.
    pub fn mail_domains(&self, zone: &str) -> usize {
        let primary = self.primary_zone();
        let lent = self
            .lend
            .iter()
            .filter(|l| l.uses.iter().any(|u| u == "mail"))
            .filter(|l| {
                l.zone
                    .as_deref()
                    .or(primary)
                    .is_some_and(|z| z.eq_ignore_ascii_case(zone))
            })
            .count();
        lent + usize::from(self.mail_at_apex(zone))
    }

    /// The borrowed name the space is named by, when its id is a lent name: the `[[borrow]]`
    /// whose first label is the id (`first-second` for `first-second.example.test`). Such a
    /// space keeps that id when it later adds zones of its own; a zone never becomes its id.
    pub fn lent_name(&self) -> Option<&Borrow> {
        self.borrow.iter().find(|b| {
            b.name
                .split_once('.')
                .is_some_and(|(label, _)| label.eq_ignore_ascii_case(&self.id))
        })
    }

    /// The full host a `[[lend]]` row lends: its name under its zone, else the primary zone;
    /// lowercase.
    pub fn lent_host(&self, lend: &Lend) -> Option<String> {
        let zone = lend.zone.as_deref().or(self.primary_zone())?;
        Some(format!("{}.{}", lend.name, zone).to_ascii_lowercase())
    }

    /// Fills `${NAME}` placeholders in capability options (string values, whole) from `var`.
    /// An option whose variable is unset or blank is removed and named in the answer
    /// (`capabilities.<name>.options.<key> (${NAME})`), so the host can say so: a secret such
    /// as a forward address is never in the record.
    pub fn substitute(&mut self, var: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
        let mut unset = Vec::new();
        for (name, selection) in &mut self.capabilities {
            let mut drop = Vec::new();
            for (key, value) in &mut selection.options {
                if let Some(v) = placeholder(value) {
                    match var(v).filter(|s| !s.trim().is_empty()) {
                        Some(s) => *value = serde_json::Value::String(s.trim().to_owned()),
                        None => {
                            unset.push(format!("capabilities.{name}.options.{key} (${{{v}}})"));
                            drop.push(key.clone());
                        }
                    }
                }
            }
            for key in drop {
                selection.options.remove(&key);
            }
        }
        unset
    }

    /// The site named `name`.
    pub fn site(&self, name: &str) -> Option<&Site> {
        self.sites.iter().find(|s| s.name == name)
    }

    /// The routes that serve site `name`.
    pub fn routes_of<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Route> + 'a {
        self.routes
            .iter()
            .filter(move |r| r.site.as_deref() == Some(name))
    }

    /// The selection of capability `name`, if the space turns it on.
    pub fn selection(&self, name: &str) -> Option<&Selection> {
        self.capabilities.get(name)
    }
}

/// Whether `host` is `zone` or a name under it.
pub fn in_zone(host: &str, zone: &str) -> bool {
    host.eq_ignore_ascii_case(zone)
        || host
            .to_ascii_lowercase()
            .ends_with(&format!(".{}", zone.to_ascii_lowercase()))
}

/// Which account a space lives in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Account {
    /// The account the platform itself runs in.
    Home,
    /// An account a person linked.
    Linked {
        /// The 32-hex account id, once it is known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_id: Option<String>,
    },
}

impl Account {
    /// `home` or `linked`.
    pub fn kind(&self) -> &'static str {
        match self {
            Account::Home => "home",
            Account::Linked { .. } => "linked",
        }
    }
}

/// Where a space's source lives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Repo {
    /// A repository kept in Artifacts.
    Artifacts { namespace: String, repo: String },
    /// A repository on GitHub, as `owner/name`.
    Github {
        full_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        installation: Option<u64>,
    },
}

/// Where the platform (console, MCP, OAuth) is served: a platform-owned host of the platform
/// zone. Only the home space names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformHost {
    pub host: String,
}

/// Where a capability runs, as a record may choose it. A remote placement is the host's, from a
/// Worker's manifest, never the record's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// In the space's own Worker.
    Inline,
    /// In a Worker of its own, beside the space's.
    OwnWorker,
}

impl Place {
    /// The same placement in `kit`'s words.
    pub fn placement(self) -> Placement {
        match self {
            Place::Inline => Placement::Inline,
            Place::OwnWorker => Placement::OwnWorker,
        }
    }

    /// `inline` or `own_worker`.
    pub fn as_str(self) -> &'static str {
        match self {
            Place::Inline => "inline",
            Place::OwnWorker => "own_worker",
        }
    }
}

/// One capability a space turns on: its pin, placement and settings, as data.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    /// The requirement its version is held to (`^2`); absent, the newest the host offers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    /// Where it runs; absent, its declaration's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Place>,
    /// Its settings, checked against its declaration's options.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub options: Map<String, Value>,
}

/// One zone the space owns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Zone {
    /// The zone's DNS name.
    pub name: String,
    /// Canonical links, feeds and the sitemap use it. One zone is primary.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub primary: bool,
    /// What its hosts show: the passkey gate (the default) until a visitor signs in, or the
    /// site, public (`web.routes`).
    #[serde(default, skip_serializing_if = "Face::is_gate")]
    pub face: Face,
}

/// What a zone or a borrowed name shows: the gate (the default) or the site.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Face {
    /// Every path answers the passkey gate until the visitor has signed in; for a borrowed
    /// name, it cannot be told from a name never given.
    #[default]
    Gate,
    /// The site, public: a borrowed name then shows that it exists.
    Site,
}

impl Face {
    pub fn is_gate(&self) -> bool {
        *self == Face::Gate
    }

    /// `gate` or `site`.
    pub fn word(&self) -> &'static str {
        match self {
            Face::Gate => "gate",
            Face::Site => "site",
        }
    }
}

/// One site the space builds and serves. Where it answers is its routes'.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    /// Its name, unique in the space.
    pub name: String,
    /// The bucket that holds its files: by default named after the space's Worker.
    pub bucket: String,
    /// Whether `bucket` may differ from the derived name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bucket_override: bool,
    /// The bucket's jurisdiction: `eu` or `fedramp`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jurisdiction: Option<String>,
    /// Where its build lives in the repository (`.pigeon/site.toml`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// The template it is built from, as `name@major` (`site@1`); absent, the repository says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// Whether it also publishes a preview.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub preview: bool,
}

/// One row of the route table: what answers at these hosts under `path`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    /// The hosts it answers on: in the space's zones, or names it borrows.
    pub hosts: Vec<String>,
    /// The path prefix it answers under, starting and ending with `/`.
    #[serde(default = "root")]
    pub path: String,
    /// The site that answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    /// Or a redirect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect: Option<Redirect>,
    /// Whether it is switched on: a route switched off stays in the table and answers nothing.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub enabled: bool,
}

fn root() -> String {
    "/".into()
}

fn yes() -> bool {
    true
}

fn is_yes(b: &bool) -> bool {
    *b
}

/// A redirect: everything under the route goes to `to`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Redirect {
    /// An absolute `https://` URL.
    pub to: String,
    /// Whether the request's path and query are appended.
    #[serde(default = "yes")]
    pub keep_path: bool,
    /// 301, 302, 307 or 308.
    #[serde(default = "moved")]
    pub status: u16,
}

fn moved() -> u16 {
    301
}

/// Who may enter a path, checked at the edge by a passkey session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessRule {
    pub hosts: Vec<String>,
    /// The path prefix it guards, starting and ending with `/`.
    #[serde(default = "root")]
    pub path: String,
    /// Who: `members`, `visitors` (every invited visitor of the host), `visitor:<id>`,
    /// `group:<name>`.
    pub allow: Vec<String>,
}

/// Who an `[[access]]` row admits, parsed.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Who {
    /// The space's members.
    Members,
    /// Every visitor invited to the host.
    Visitors,
    /// One invited visitor.
    Visitor(String),
    /// A named group.
    Group(String),
}

impl Who {
    /// Parses one `allow` entry.
    pub fn parse(s: &str) -> Option<Who> {
        match s {
            "members" => Some(Who::Members),
            "visitors" => Some(Who::Visitors),
            _ => {
                let (kind, id) = s.split_once(':')?;
                if !crate::check::opaque(id) {
                    return None;
                }
                match kind {
                    "visitor" => Some(Who::Visitor(id.into())),
                    "group" => Some(Who::Group(id.into())),
                    _ => None,
                }
            }
        }
    }
}

/// This space lets a peer's callers read these tools.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Share {
    /// The peer space whose callers may reach this one.
    pub peer: String,
    /// The person.
    pub person: String,
    /// One OAuth app's id, or `*` for every app the person registered.
    pub app: String,
    /// The tools, as `capability.tool`: each must be declared read and shareable.
    pub tools: Vec<String>,
}

/// This space's callers may reach the peer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accept {
    /// The peer space this space's callers may reach.
    pub peer: String,
    /// The person.
    pub person: String,
    /// One OAuth app's id, or `*` for every app the person registered.
    #[serde(default = "all_apps")]
    pub app: String,
    /// The tools this side accepts; absent, whatever the peer shares.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
}

fn all_apps() -> String {
    ALL_APPS.into()
}

/// A first-level name of one of this space's zones, lent to another space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lend {
    /// The label (`rough-pear`): generated by `spaces.names`.
    pub name: String,
    /// The zone it is under; absent, the primary zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    /// The borrowing space.
    pub to: String,
    /// What the borrower may serve there: `site`, `console`, `mail` (one address at the name,
    /// [`LENT_MAIL_LOCAL`]`@<name>.<zone>`, received by the lender's Email Routing and Worker and
    /// handed over).
    #[serde(rename = "for")]
    pub uses: Vec<String>,
    /// The UTC day the lease ends at the start of (`2027-06-01`); absent, it runs until it is
    /// ended or released (`spaces.names`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    /// What the name shows: the passkey gate (the default) or the site. The lease carries it;
    /// the borrower's `[[borrow]]` must say the same, or the lease is not in force.
    #[serde(default, skip_serializing_if = "Face::is_gate")]
    pub face: Face,
    /// A zone lender's row: the space that registered the label (the registry). Its
    /// delegation must cover this row (`spaces.names`). With it, `to` may be the space's own
    /// id when `name` is too: the space's own name on its own zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry: Option<String>,
    /// A registration's delegations: who else may lend this label, under which of its zones,
    /// for what. A row with `for = []` holds the label and serves nothing here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delegate: Vec<Delegate>,
}

impl Lend {
    /// Whether it is the space's own lease: its own id lent to itself under a registry.
    pub fn own_lease(&self, id: &str) -> bool {
        self.registry.is_some()
            && self.to.eq_ignore_ascii_case(id)
            && self.name.eq_ignore_ascii_case(id)
    }
}

/// One delegation on a registration: `lender` may lend the label under `zone` for `uses`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delegate {
    /// The zone lender's space id.
    pub lender: String,
    /// The zone it lends the label under.
    pub zone: String,
    /// What it may lend the label for: some of [`LEASE_USES`], at least one.
    #[serde(rename = "for")]
    pub uses: Vec<String>,
}

/// The uses a lease may grant.
pub const LEASE_USES: &[&str] = &["site", "console", "mail"];

/// The one local part a name lent for mail receives at: `mail@rough-pear.example.test` (and
/// its `+tag` forms).
pub const LENT_MAIL_LOCAL: &str = "mail";

/// The most mail domains one zone holds in Email Routing, its apex included.
pub const MAX_MAIL_DOMAINS: usize = 30;

/// The component that receives mail.
pub const RECEIVE: &str = "email.receive";

/// A name another space lent this one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Borrow {
    /// The full host name (`rough-pear.example.test`).
    pub name: String,
    /// The lending space.
    pub from: String,
    /// What the name shows: the gate (the default; the lender answers it exactly as for a name
    /// never given) or the site.
    #[serde(default, skip_serializing_if = "Face::is_gate")]
    pub face: Face,
}

/// How the console is mounted, read from `capabilities."web.console".options`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mount", rename_all = "snake_case", deny_unknown_fields)]
pub enum Mount {
    /// On a subdomain of one of the space's zones: its own origin.
    Subdomain {
        subdomain: String,
        /// The zone; absent, the primary zone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zone: Option<String>,
    },
    /// On a path of a host the space serves.
    Path {
        path: String,
        /// The host; absent, the primary zone's apex.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
    },
}

impl Mount {
    /// The host and path it answers on, given the record.
    pub fn place(&self, record: &Record) -> Option<(String, String)> {
        match self {
            Mount::Subdomain { subdomain, zone } => {
                let zone = zone.as_deref().or(record.primary_zone())?;
                Some((format!("{subdomain}.{zone}"), "/".into()))
            }
            Mount::Path { path, host } => {
                let host = host.as_deref().or(record.primary_zone())?;
                Some((host.to_owned(), path.clone()))
            }
        }
    }
}

/// The variable a capability option names, when it is exactly `${NAME}` (uppercase letters
/// and `_`).
pub fn placeholder(value: &serde_json::Value) -> Option<&str> {
    let s = value.as_str()?;
    let name = s.strip_prefix("${")?.strip_suffix('}')?;
    (!name.is_empty() && name.chars().all(|c| c.is_ascii_uppercase() || c == '_')).then_some(name)
}
