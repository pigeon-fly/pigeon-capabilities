//! A space's host settings: `.pigeon/host.toml`, what the record does not name and the runtime
//! needs to plan, apply and serve it (design.md, "The runtime: hosts as data").
//!
//! One type for every host: where the host keeps its own objects (the ledger, the site's last
//! manifest, what it uploaded), the mail bucket, the Worker's compatibility date, a borrower's
//! lenders ([`LenderPin`]) or a lender's lease table, lending key and origins ([`LeaseHost`]),
//! and the runtime's pin (`runtime`, `bundle`).

use std::collections::BTreeMap;

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

/// Where the settings live in a space's repository.
pub const PATH: &str = ".pigeon/host.toml";

/// Where the hosts kept them before the runtime.
pub const OLD_PATH: &str = "host/host.toml";

/// An object in a bucket: where a host keeps its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub bucket: String,
    pub key: String,
}

/// A space's host settings (`.pigeon/host.toml`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostSettings {
    /// The runtime version the space runs (`pigeon-runtime-worker`'s); empty before the
    /// runtime (a host with code of its own).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub runtime: String,
    /// The runtime's Worker bundle by its modules' digest (`sha256:…`): what the plan uploads.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bundle: String,
    /// What the plan's digest is taken as (`<host>.host.plan`); empty: the record's id.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// The Cloudflare account the space runs in (32 lowercase hex), for a record whose account
    /// is `home` and so names none. Empty: the record's linked account, or the environment's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account: String,
    /// The space's buckets by what may be read from them ([`Buckets`]). With them, the mail
    /// bucket, the ledger, the manifest and the uploads follow from `data`, and are not written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buckets: Option<Buckets>,
    /// The audit bucket's lock; with `[buckets]` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit: Option<Audit>,
    /// How the hosts answer a request that needs a session before sign-in ([`Gate`]); unset:
    /// the gate at [`GATE_PATH`], refusing, the site's 404 page linking to sign-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<Gate>,
    /// The R2 bucket received mail is stored in.
    #[serde(default)]
    pub mail_bucket: String,
    /// Where pigeon's ledger of this space is kept.
    #[serde(default)]
    pub ledger: Location,
    /// Where the manifest of the site's last publish is kept.
    #[serde(default)]
    pub manifest: Location,
    /// The host's own record of what it uploaded (the Worker bundle's digest).
    #[serde(default)]
    pub uploads: Location,
    /// The Worker's compatibility date.
    pub compatibility_date: String,
    /// `Cache-Control` for files under `static/` (the template's own files carry theirs).
    #[serde(default = "static_cache")]
    pub static_cache: String,
    /// The site's `Content-Security-Policy`; empty: the runtime's strict one (its own styles
    /// and images, no script, no frames, no forms).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub csp: String,
    /// The console and its executor run in the space's Worker: `true`, `false`, or
    /// `"headless"`, the executor and the proposal queue without the owner's page
    /// ([`ConsoleMode`]).
    #[serde(default, skip_serializing_if = "ConsoleMode::is_off")]
    pub console: ConsoleMode,
    /// The name the console is on, and the federation identity (`https://<console_name>`): one
    /// of the space's names, a borrowed one, its own lease's or the apex of one of its zones.
    /// Unset: a borrower's first
    /// lent name, else the primary zone's apex (`spaces.host`'s `Space::console_name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console_name: Option<String>,
    /// The console page's path: `/_pigeon/`, or a path outside `/_pigeon/` (`spaces.host`
    /// checks it). Unset: `/console/`, or `/` on a lent name that serves no site
    /// (`spaces.host`'s `Space::console_page`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console_path: Option<String>,
    /// Outside script origins (`https://` and a host) a site served on one of the console's
    /// names may load: its `csp` lists no other in `script-src` or `connect-src`, since a
    /// script there shares the console's origin (`spaces.host` checks it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub console_host_scripts: Vec<String>,
    /// The space federates across platforms (plan.md, "Owned through federation"): its Worker
    /// holds the trust key it signs assertions with (the secret `TRUST_KEY`, ES256), whose
    /// public half is kept at [`TRUST_KEY_PUB`] ([`HostSettings::trust_key`]) for the other
    /// platform's `[[trust]]` row. The first apply makes the key.
    #[serde(default, skip_serializing_if = "is_false")]
    pub federation: bool,
    /// Who else approves this space's proposals, for a federating host: the owners of spaces on
    /// other platforms, as `owner:<space>@<platform>`, each approving on their own platform
    /// with their passkey there (plan.md, "A remote approver"). The platform must be one the
    /// record trusts, and the space its home. The host's own owner still approves as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvers: Vec<String>,
    /// A borrower: the spaces that lend it its names, one entry per borrowed name. One
    /// `[lender]` table is read as a list of one, and a list of one is written as that table.
    #[serde(
        default,
        deserialize_with = "one_or_many",
        serialize_with = "table_or_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub lender: Vec<LenderPin>,
    /// A lender: where the lease table the Worker forwards lent names by is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leases: Option<Location>,
    /// A lender: where the lending key's public half is kept (its seed is the Worker secret
    /// `LEND_KEY`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lend_key: Option<Location>,
    /// A zone lender: the registry its `[[lend]]` rows are delegated by, and its key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry: Option<RegistryPin>,
    /// A lender: per name the record lends, where it is forwarded. Keyed by the label
    /// (`[[lend]] name`), or by the full host (`<label>.<zone>`) where two zones lend one
    /// label; [`HostSettings::lease_host`] reads the full host first.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lend: BTreeMap<String, LeaseHost>,
    /// The container the space's media tools run in ([`Media`]); unset: it runs none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<Media>,
    /// Names the space keeps that answer `301` to where they moved (`[[moved]]`), before
    /// anything else the Worker serves; `spaces.host` checks each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moved: Vec<Moved>,
}

/// `[media]`: the container image `media.transcode` runs its tools in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Media {
    /// The image by its digest, `sha256:<64 hex>`, as the account's registry holds it. A run
    /// uses exactly this one, and every record of what it made names it.
    pub image: String,
}

/// `[[moved]]`: a name of the space that now redirects, path and query kept, to another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Moved {
    /// The host that moved: the space's own lease's, or a host in one of its own zones.
    pub from: String,
    /// Where it moved: `https://` and a host, the console's name or one of the space's zones.
    pub to: String,
}

impl Moved {
    /// The host `to` names, lowercase; none when `to` is not `https://` and a host alone.
    pub fn to_host(&self) -> Option<String> {
        let rest = self.to.strip_prefix("https://")?;
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        let ok = !rest.is_empty()
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
        ok.then(|| rest.to_ascii_lowercase())
    }

    /// The origin requests go to: `https://` and [`Moved::to_host`].
    pub fn to_origin(&self) -> Option<String> {
        self.to_host().map(|h| format!("https://{h}"))
    }
}

/// `[lender]`, one table, or `[[lender]]`, a list of them.
fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<LenderPin>, D::Error> {
    struct OneOrMany;
    impl<'de> serde::de::Visitor<'de> for OneOrMany {
        type Value = Vec<LenderPin>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a [lender] table or a list of [[lender]] tables")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, m: A) -> Result<Self::Value, A::Error> {
            LenderPin::deserialize(serde::de::value::MapAccessDeserializer::new(m)).map(|l| vec![l])
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, s: A) -> Result<Self::Value, A::Error> {
            Vec::<LenderPin>::deserialize(serde::de::value::SeqAccessDeserializer::new(s))
        }
    }
    d.deserialize_any(OneOrMany)
}

/// One lender as the table it always was; more as a list.
fn table_or_list<S: serde::Serializer>(v: &[LenderPin], s: S) -> Result<S::Ok, S::Error> {
    match v {
        [one] => one.serialize(s),
        _ => v.serialize(s),
    }
}

fn static_cache() -> String {
    "public, max-age=3600".into()
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// What of the console runs in the space's Worker (`console` in the settings).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ConsoleMode {
    /// `false`: none of it.
    #[default]
    Off,
    /// `true`: the owner's page, local passkey approvals, the proposal queue, the executor and
    /// the federation endpoints.
    On,
    /// `"headless"`: no page of its own and no local approval; proposals are approved by the
    /// remote `approvers`, from their own consoles, and the executor applies them (design.md,
    /// "The console, per space").
    Headless,
}

impl ConsoleMode {
    /// The word `console` takes for a headless space.
    pub const HEADLESS: &'static str = "headless";

    pub fn is_off(&self) -> bool {
        *self == ConsoleMode::Off
    }
}

impl From<bool> for ConsoleMode {
    fn from(on: bool) -> Self {
        if on {
            ConsoleMode::On
        } else {
            ConsoleMode::Off
        }
    }
}

impl Serialize for ConsoleMode {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            ConsoleMode::Off => s.serialize_bool(false),
            ConsoleMode::On => s.serialize_bool(true),
            ConsoleMode::Headless => s.serialize_str(ConsoleMode::HEADLESS),
        }
    }
}

impl<'de> Deserialize<'de> for ConsoleMode {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Mode;
        impl serde::de::Visitor<'_> for Mode {
            type Value = ConsoleMode;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("true, false or \"headless\"")
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<ConsoleMode, E> {
                Ok(v.into())
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<ConsoleMode, E> {
                if v == ConsoleMode::HEADLESS {
                    Ok(ConsoleMode::Headless)
                } else {
                    Err(E::custom(format!(
                        "`console` is true, false or \"headless\", not \"{v}\""
                    )))
                }
            }
        }
        d.deserialize_any(Mode)
    }
}

/// A space's buckets by what may be read from them; the Worker binds each under its role's
/// name, so a path that may not read a bucket holds no handle on it (plan.md, "R3").
///
/// Runtime 0.14 keeps a site in one bucket (plan.md W1): `site`, in place of the `public` and
/// `gated` pair. What is private is told by its key (`_private/`), not by its bucket. Settings
/// that still name the pair, without `site`, are read as `site` = `public` (runtime 0.17.1),
/// so a space steps onto this runtime with settings its old Worker plans, then moves to `site`
/// ([`Buckets::former`] says so, and the plan notes it). `site` beside either is refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, try_from = "BucketsText")]
pub struct Buckets {
    /// `SITE`: the site's build, public files at their path and private ones under
    /// `_private/`, and nothing else; the only bucket the serving path reads.
    pub site: String,
    /// `DATA`: mail under [`MAIL_PREFIX`], the host's own objects under [`HOST_PREFIX`]: the
    /// ledger, manifests, uploads, the console's records and the stage. Never served.
    pub data: String,
    /// `AUDIT`: `approvals.audit` records, under a bucket lock. Never served.
    pub audit: String,
    /// `CONTENT`: a bucket of its own for what `buckets.hydrate` copies into the space
    /// (`blobs/`, `quarantine/`, `ingest/`). Never served. Optional, and no longer needed
    /// (plan.md, B10): without it the imports go into the data bucket, beside mail (whose own
    /// files are already blobs under `blobs/sha256/`) and the host's `_pigeon/` objects, and
    /// the settings read and plan as before. Kept for settings that name one; naming the data
    /// bucket here is refused (one bucket, one role): leave `content` out instead.
    /// [`HostSettings::content_bucket`] answers the bucket the imports use either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    /// Buckets the space imports from (plan.md S5): the account's already, each bound to the
    /// Worker as `IMPORTED_<n>` in this order ([`imported_binding`]) and never served;
    /// `buckets.hydrate`'s `imported` option names one. A plan never makes one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub imported: Vec<String>,
    /// Imported buckets being removed (plan.md S5), in two proposals: one that keeps a bucket
    /// in `imported` and names it here gives it a lifecycle rule that expires every object
    /// after a day; one that then takes it out of `imported` (still named here) unbinds it and,
    /// once the rule is seen, deletes the bucket. Named here and gone from the account, it is
    /// done, and may be left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expiring: Vec<String>,
    /// Buckets the space made and no longer binds, being deleted (plan.md W, rollout 5), in two
    /// proposals: the first gives each a lifecycle rule that expires every object after a day;
    /// the second, once the rule is seen, deletes the bucket (R2 deletes only an empty one).
    /// Only a bucket the space's ledger holds is deleted. Named here and gone from the
    /// account, it is done, and may be left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retiring: Vec<String>,
    /// Read from the old pair (`public`, and `gated` if named): `site` is `public`'s bucket,
    /// and `gated`'s is no longer bound. Never written back.
    #[serde(skip)]
    pub former: Option<FormerBuckets>,
}

/// The old pair, as settings read for the step onto runtime 0.17.1 named it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormerBuckets {
    pub public: String,
    pub gated: Option<String>,
}

/// The binding of the `n`th imported bucket (plan.md S5).
pub fn imported_binding(n: usize) -> String {
    format!("IMPORTED_{n}")
}

/// `[buckets]` as written, before it is read as [`Buckets`]: the old pair is recognised so its
/// refusal can say what to write instead.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BucketsText {
    #[serde(default)]
    site: Option<String>,
    #[serde(default)]
    public: Option<String>,
    #[serde(default)]
    gated: Option<String>,
    data: String,
    audit: String,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    imported: Vec<String>,
    #[serde(default)]
    expiring: Vec<String>,
    #[serde(default)]
    retiring: Vec<String>,
}

/// What [`Buckets`] says to settings that name `site` beside `public` or `gated`, or `gated`
/// alone; and, as a note, to settings read from the old pair.
pub const OLD_BUCKETS: &str = "[buckets] `public` and `gated` are one bucket since runtime \
     0.15: write `site = \"<space>-site\"` in their place, and the same bucket as the \
     record's [[site]] `bucket`. What is private is kept under `_private/` in it. The old \
     buckets are left as they are; deleting them is a proposal of its own";

impl TryFrom<BucketsText> for Buckets {
    type Error = String;
    fn try_from(t: BucketsText) -> Result<Self, String> {
        let (site, former) = match (t.site, t.public, t.gated) {
            (Some(site), None, None) => (site, None),
            // The step onto this runtime: settings its old Worker plans (runtime 0.17.1).
            (None, Some(public), gated) => (public.clone(), Some(FormerBuckets { public, gated })),
            (None, None, None) => {
                return Err(
                    "[buckets] needs `site`: the bucket the site is kept and served from".into(),
                );
            }
            _ => return Err(OLD_BUCKETS.to_owned()),
        };
        Ok(Buckets {
            site,
            data: t.data,
            audit: t.audit,
            content: t.content,
            former,
            imported: t.imported,
            expiring: t.expiring,
            retiring: t.retiring,
        })
    }
}

/// Where mail is kept in the data bucket.
pub const MAIL_PREFIX: &str = "mail/";
/// Where the host keeps its own objects in the data bucket (as in a site bucket before).
pub const HOST_PREFIX: &str = "_pigeon/";

/// Where a federating host keeps its trust key's public half in the data bucket.
pub const TRUST_KEY_PUB: &str = "_pigeon/trust-key.pub";

/// What a bucket is bound as in the Worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    Site,
    Data,
    Audit,
    Content,
}

impl Role {
    /// The key in `[buckets]`.
    pub fn word(self) -> &'static str {
        match self {
            Role::Site => "site",
            Role::Data => "data",
            Role::Audit => "audit",
            Role::Content => "content",
        }
    }

    /// The binding's name.
    pub fn binding(self) -> &'static str {
        match self {
            Role::Site => "SITE",
            Role::Data => "DATA",
            Role::Audit => "AUDIT",
            Role::Content => "CONTENT",
        }
    }
}

impl Buckets {
    /// Each bucket with its role, in binding order: the three every host keeps, then the
    /// content bucket when it is named.
    pub fn all(&self) -> Vec<(Role, &str)> {
        let mut v = vec![
            (Role::Site, self.site.as_str()),
            (Role::Data, self.data.as_str()),
            (Role::Audit, self.audit.as_str()),
        ];
        if let Some(c) = &self.content {
            v.push((Role::Content, c.as_str()));
        }
        v
    }

    /// The role of bucket `name`, if it is one of these.
    pub fn role(&self, name: &str) -> Option<Role> {
        self.all()
            .into_iter()
            .find(|(_, b)| *b == name)
            .map(|(r, _)| r)
    }

    fn at(&self, key: &str) -> Location {
        Location {
            bucket: self.data.clone(),
            key: format!("{HOST_PREFIX}{key}"),
        }
    }
}

/// The audit bucket's lock: no record in it overwritten or deleted before `retention_days`,
/// or, without it, ever.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Audit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_days: Option<u32>,
}

/// Where the gate's sign-in page lives when `[gate] path` does not say (`web.routes`'
/// `gate::PATH`).
pub const GATE_PATH: &str = "/_pigeon/gate/";

/// `[gate]`: how the space's hosts answer a request that needs a session before the visitor
/// has one (plan.md W2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gate {
    /// The sign-in page's prefix, under `/_pigeon/` ([`GATE_PATH`] by default). A borrower's
    /// is its lenders': the lender answers the page at its own.
    #[serde(default = "gate_path")]
    pub path: String,
    /// What a request that needs a session gets without one ([`Unsigned`]).
    #[serde(default)]
    pub unsigned: Unsigned,
    /// With `unsigned = "refuse"`: the site's 404 page links to sign-in. Default true.
    #[serde(default = "yes")]
    pub site_link: bool,
}

impl Default for Gate {
    fn default() -> Self {
        Gate {
            path: gate_path(),
            unsigned: Unsigned::Refuse,
            site_link: true,
        }
    }
}

fn gate_path() -> String {
    GATE_PATH.to_owned()
}

fn yes() -> bool {
    true
}

/// What a request that needs a session (a console path, a private site path, a path of a host
/// whose face is the gate) gets without one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unsigned {
    /// The one empty 404, as for a name never given; a private site path the site's 404 page
    /// (with a sign-in link when `site_link`). The default: nothing says a session would help.
    #[default]
    Refuse,
    /// `302` to the gate's page with `next` the path and query asked for.
    Redirect,
}

/// The lender, as a borrower pins it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LenderPin {
    /// The lending space's id.
    pub space: String,
    /// The lent name, in full (`<name>.<zone>`): the only host the Worker answers for.
    pub name: String,
    /// What the lease grants (`site`, `console`, `mail`), as the lender's `[[lend]]` writes it.
    #[serde(rename = "for")]
    pub uses: Vec<String>,
    /// The lender's Ed25519 public key, base64url without padding; empty until the lender has
    /// made it (then the Worker refuses every request).
    #[serde(default)]
    pub key: String,
    /// The lender's gate path, when it is not [`GATE_PATH`]: the lender answers the sign-in
    /// page at its own path for the lent name, so the borrower's `[gate] path` must be the
    /// same (`spaces.host` checks it). Unset: the lender's is the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<String>,
}

impl LenderPin {
    /// The name's label and the zone it is under.
    pub fn split(&self) -> Option<(&str, &str)> {
        self.name
            .split_once('.')
            .filter(|(l, z)| !l.is_empty() && z.contains('.'))
    }
}

/// The registry, as a zone lender pins it: the space whose registrations delegate its
/// `[[lend]]` rows, and the key its delegations are signed with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryPin {
    /// The registering space's id.
    pub space: String,
    /// Its lending key's Ed25519 public half, base64url without padding; empty until known
    /// (then no delegation verifies).
    #[serde(default)]
    pub key: String,
}

/// What a lender's `[[lend]]` row does not name: the borrower's origin and where a copy of the
/// name's mail goes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseHost {
    /// `https://<script>.<sub>.workers.dev`: the borrower's protected origin.
    pub origin: String,
    /// A copy of the name's mail, to a destination verified in this account; `${FORWARD_TO}`
    /// is the Worker's `FORWARD_TO`. Unset: handed over only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_to: Option<String>,
}

fn one(code: pigeon_kit::Code, message: String) -> Problems {
    Problems::one(Problem::error(code, message))
}

impl HostSettings {
    /// Reads settings from their text; `file` names it in problems.
    pub fn parse(file: &str, text: &str) -> Result<Self, Problems> {
        let mut s: HostSettings =
            toml::from_str(text).map_err(|e| one(crate::codes::HOST, format!("{file}: {e}")))?;
        s.derive();
        let problems = s.check();
        if problems.has_errors() {
            return Err(problems);
        }
        Ok(s)
    }

    /// With `[buckets]`, fills in what follows from them: the mail bucket, the ledger, the
    /// manifest and the uploads, in the data bucket. Fields already set are left for
    /// [`check`](Self::check) to compare.
    pub fn derive(&mut self) {
        let Some(b) = &self.buckets else { return };
        if self.mail_bucket.is_empty() {
            self.mail_bucket = b.data.clone();
        }
        for (loc, key) in [
            (&mut self.ledger, "ledger.json"),
            (&mut self.manifest, "site-manifest.json"),
            (&mut self.uploads, "uploads.json"),
        ] {
            if *loc == Location::default() {
                *loc = b.at(key);
            }
        }
    }

    /// The key prefix mail is kept under in the mail bucket: `mail/` in a data bucket, none in
    /// a mail bucket of its own.
    pub fn mail_prefix(&self) -> &'static str {
        if self.buckets.is_some() {
            MAIL_PREFIX
        } else {
            ""
        }
    }

    /// The gate as the settings say, or its defaults ([`Gate`]).
    pub fn gate(&self) -> Gate {
        self.gate.clone().unwrap_or_default()
    }

    /// The bucket a site is kept and served from, with `[buckets]`.
    pub fn site_bucket(&self) -> Option<&str> {
        self.buckets.as_ref().map(|b| b.site.as_str())
    }

    /// The buckets the host keeps beside its record's sites: the mail bucket, or each of
    /// `[buckets]` that no site in `sites` holds (a site bucket no site uses yet is made empty,
    /// so a site can move in without a new binding).
    pub fn host_buckets<'a>(&self, sites: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let sites: Vec<&str> = sites.into_iter().collect();
        match &self.buckets {
            None => vec![self.mail_bucket.clone()],
            Some(b) => b
                .all()
                .into_iter()
                .map(|(_, n)| n)
                .filter(|n| !sites.contains(n))
                .map(str::to_owned)
                .collect(),
        }
    }

    /// The bucket `buckets.hydrate` writes to (plan.md, B10): `[buckets] content` when named,
    /// else the data bucket. None only before `[buckets]`, where a host has no data bucket.
    pub fn content_bucket(&self) -> Option<&str> {
        self.content_location().map(|(_, b)| b)
    }

    /// The role the content bucket is bound under: [`Role::Content`] (`CONTENT`) when
    /// `[buckets] content` names one, else [`Role::Data`] (`DATA`). None before `[buckets]`.
    pub fn content_role(&self) -> Option<Role> {
        self.content_location().map(|(r, _)| r)
    }

    fn content_location(&self) -> Option<(Role, &str)> {
        let b = self.buckets.as_ref()?;
        Some(match &b.content {
            Some(c) => (Role::Content, c.as_str()),
            None => (Role::Data, b.data.as_str()),
        })
    }

    /// The audit bucket and its retention, when the host keeps one.
    pub fn audit_lock(&self) -> Option<(&str, Option<u32>)> {
        let b = self.buckets.as_ref()?;
        Some((
            b.audit.as_str(),
            self.audit.as_ref().and_then(|a| a.retention_days),
        ))
    }

    /// Where the trust key's public half is kept, for a federating host: in the data bucket,
    /// or before `[buckets]` in the ledger's bucket, beside the host's other `_pigeon/` objects.
    pub fn trust_key(&self) -> Option<Location> {
        if !self.federation {
            return None;
        }
        let bucket = match &self.buckets {
            Some(b) => b.data.clone(),
            None if !self.ledger.bucket.is_empty() => self.ledger.bucket.clone(),
            None => return None,
        };
        Some(Location {
            bucket,
            key: TRUST_KEY_PUB.to_owned(),
        })
    }

    /// Whether the owner of `space` on `platform` is one of [`HostSettings::approvers`].
    pub fn approves(&self, space: &str, platform: &str) -> bool {
        self.federation
            && self
                .approvers
                .iter()
                .filter_map(|a| remote_owner(a))
                .any(|(s, p)| s == space && p.eq_ignore_ascii_case(platform))
    }

    /// Whether the Worker runs the executor and takes proposals: a console, headless or not.
    pub fn runs_executor(&self) -> bool {
        !self.console.is_off()
    }

    /// Whether the Worker serves the owner's console page, and approves with a passkey here.
    pub fn serves_console_page(&self) -> bool {
        self.console == ConsoleMode::On
    }

    /// Whether the console is headless: its proposals approved only from other platforms.
    pub fn headless(&self) -> bool {
        self.console == ConsoleMode::Headless
    }

    /// Whether the Worker's executor runs in a Durable Object: a console on runtime 0.2 or
    /// later (plan.md, "R3"). Before it, the executor ran under an R2 lock object.
    pub fn executor_object(&self) -> bool {
        self.runs_executor() && runtime_at_least(&self.runtime, (0, 2))
    }

    /// Whether the settings hold alone: a borrower on the runtime runs a console; a headless console federates and has approvers; a lender's leases and key are
    /// kept somewhere, the pin is whole.
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        let mut err = |m: String| out.push(Problem::error(crate::codes::HOST, m));
        if self.headless() && !self.federation {
            err(
                "`console = \"headless\"` is approved from other platforms: the settings need \
                 `federation = true`"
                    .into(),
            );
        }
        if self.headless() && self.approvers.is_empty() {
            err(
                "`console = \"headless\"` has no page to approve on: `approvers` names who \
                 approves, or nobody can"
                    .into(),
            );
        }
        // A host with code of its own (no `runtime`) ran its console itself.
        if self.is_borrower() && self.console.is_off() && !self.runtime.is_empty() {
            err(
                "a borrower ([lender]) with no console serves nothing, not even its site or its \
                 lender's mail: `console = true` or `console = \"headless\"`"
                    .into(),
            );
        }
        if !self.approvers.is_empty() && !self.federation {
            err(
                "`approvers` approve from other platforms: the settings need `federation = true`"
                    .into(),
            );
        }
        for a in &self.approvers {
            if remote_owner(a).is_none() {
                err(format!(
                    "`approvers` holds `{a}`, not `owner:<space>@<platform>`"
                ));
            }
        }
        match &self.buckets {
            None => {
                if self.mail_bucket.is_empty() {
                    err("`mail_bucket` is missing (or name the buckets in [buckets])".into());
                }
                for (what, loc) in [
                    ("ledger", &self.ledger),
                    ("manifest", &self.manifest),
                    ("uploads", &self.uploads),
                ] {
                    if loc.bucket.is_empty() || loc.key.is_empty() {
                        err(format!(
                            "[{what}] is missing (or name the buckets in [buckets])"
                        ));
                    }
                }
                if self.audit.is_some() {
                    err("[audit] locks the audit bucket: name it in [buckets]".into());
                }
            }
            Some(b) => {
                let names = b.all();
                for (i, (role, name)) in names.iter().enumerate() {
                    if !is_bucket_name(name) {
                        err(format!(
                            "[buckets] {} `{name}` is not an R2 bucket name",
                            role.word()
                        ));
                    }
                    if *role == Role::Content && *name == b.data {
                        err(format!(
                            "[buckets] content names the data bucket `{name}`: one bucket, one \
                             role. Leave `content` out: without it the imports go into the data \
                             bucket"
                        ));
                    } else if names[..i].iter().any(|(_, n)| n == name) {
                        err(format!(
                            "[buckets] names `{name}` twice: one bucket, one role"
                        ));
                    }
                }
                for (what, list) in [
                    ("imported", &b.imported),
                    ("expiring", &b.expiring),
                    ("retiring", &b.retiring),
                ] {
                    for (i, name) in list.iter().enumerate() {
                        if !is_bucket_name(name) {
                            err(format!(
                                "[buckets] {what} `{name}` is not an R2 bucket name"
                            ));
                        } else if let Some(role) = b.role(name) {
                            err(format!(
                                "[buckets] {what} names the {} bucket `{name}`: one bucket, one \
                                 role",
                                role.word()
                            ));
                        } else if list[..i].contains(name) {
                            err(format!("[buckets] {what} names `{name}` twice"));
                        } else if what == "retiring"
                            && (b.imported.contains(name) || b.expiring.contains(name))
                        {
                            err(format!(
                                "[buckets] retiring names the imported bucket `{name}`: an \
                                 imported bucket is removed through `expiring`"
                            ));
                        }
                    }
                }
                if self.mail_bucket != b.data {
                    err("with [buckets], mail is kept in the data bucket: no `mail_bucket`".into());
                }
                for (what, loc, key) in [
                    ("ledger", &self.ledger, "ledger.json"),
                    ("manifest", &self.manifest, "site-manifest.json"),
                    ("uploads", &self.uploads, "uploads.json"),
                ] {
                    if *loc != b.at(key) {
                        err(format!(
                            "with [buckets], the {what} is kept in the data bucket: no [{what}]"
                        ));
                    }
                }
                for (what, loc) in [("leases", &self.leases), ("lend_key", &self.lend_key)] {
                    if let Some(l) = loc
                        && l.bucket != b.data
                    {
                        err(format!(
                            "with [buckets], [{what}] is kept in the data bucket"
                        ));
                    }
                }
            }
        }
        // Whether a borrower may also lend depends on its record (a zone of its own):
        // `spaces.host` decides it.
        if !self.lend.is_empty() && (self.leases.is_none() || self.lend_key.is_none()) {
            err("[lend] needs [leases] and [lend_key]: where the Worker reads them".into());
        }
        for (i, l) in self.lender.iter().enumerate() {
            if l.split().is_none() {
                err(format!("[lender] name `{}` is not <name>.<zone>", l.name));
            } else if self.lender[..i]
                .iter()
                .any(|o| o.name.eq_ignore_ascii_case(&l.name))
            {
                err(format!(
                    "[lender] name `{}` is pinned twice: one entry per borrowed name",
                    l.name
                ));
            }
        }
        if let Some(r) = &self.registry {
            if !pigeon_kit::address::valid_space_id(&r.space) {
                err(format!("[registry] space `{}` is not a space id", r.space));
            }
            if !r.key.is_empty() && !ed25519_public(&r.key) {
                err(
                    "[registry] key is an Ed25519 public key, base64url without padding (or \
                     empty until it is known)"
                        .into(),
                );
            }
        }
        if let Some(n) = &self.console_name
            && !crate::check::dns_name(n)
        {
            err(format!("`console_name` `{n}` is not a lowercase DNS name"));
        }
        if let Some(g) = &self.gate
            && !(g.path.starts_with("/_pigeon/") && g.path.ends_with('/') && g.path.len() > 9)
        {
            err(format!(
                "[gate] path `{}` is a prefix under /_pigeon/, ending with /",
                g.path
            ));
        }
        for l in &self.lender {
            if let Some(p) = &l.gate
                && !(p.starts_with("/_pigeon/") && p.ends_with('/') && p.len() > 9)
            {
                err(format!(
                    "[lender] {} gate `{p}` is a prefix under /_pigeon/, ending with /",
                    l.name
                ));
            }
        }
        if !self.bundle.is_empty() && self.runtime.is_empty() {
            err("`bundle` pins a runtime's bundle: `runtime` names its version".into());
        }
        if !self.bundle.is_empty() && !is_digest(&self.bundle) {
            err(format!("`bundle` `{}` is not sha256:<64 hex>", self.bundle));
        }
        if let Some(m) = &self.media
            && (!is_digest(&m.image) || m.image.bytes().any(|b| b.is_ascii_uppercase()))
        {
            err(format!(
                "[media] image `{}` is not sha256:<64 lowercase hex>",
                m.image
            ));
        }
        if self.csp.contains(['\r', '\n']) {
            err("`csp` is one line".into());
        }
        if !self.account.is_empty() && !is_account(&self.account) {
            err(format!(
                "`account` `{}` is not 32 lowercase hex",
                self.account
            ));
        }
        out
    }

    /// The lenders it borrows its names from, one per borrowed name; empty for a host that
    /// borrows none.
    pub fn lenders(&self) -> &[LenderPin] {
        &self.lender
    }

    /// The lender of the borrowed name `host`, if it is one.
    pub fn lender_for(&self, host: &str) -> Option<&LenderPin> {
        self.lender
            .iter()
            .find(|l| l.name.eq_ignore_ascii_case(host))
    }

    /// Whether it borrows a name: at least one `[lender]`.
    pub fn is_borrower(&self) -> bool {
        !self.lender.is_empty()
    }

    /// Where the lease of `label` under `zone` is forwarded: `[lend."<label>.<zone>"]` first,
    /// then `[lend."<label>"]`.
    pub fn lease_host(&self, label: &str, zone: &str) -> Option<&LeaseHost> {
        let full = format!("{label}.{zone}").to_ascii_lowercase();
        self.lend
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&full))
            .map(|(_, h)| h)
            .or_else(|| self.lend.get(label))
    }

    /// What the plan's digest is taken as: `host`, else the record's id.
    pub fn host_name<'a>(&'a self, record_id: &'a str) -> &'a str {
        if self.host.is_empty() {
            record_id
        } else {
            &self.host
        }
    }

    /// The text as `.pigeon/host.toml` keeps it.
    pub fn to_toml(&self) -> Result<String, Problems> {
        toml::to_string(self).map_err(|e| one(crate::codes::HOST, e.to_string()))
    }
}

/// An approver's space and platform: `owner:<space>@<platform>`, or none when it is not one.
pub fn remote_owner(approver: &str) -> Option<(&str, &str)> {
    let (space, platform) = approver.strip_prefix("owner:")?.split_once('@')?;
    let ok = pigeon_kit::address::valid_space_id(space)
        && !platform.is_empty()
        && platform
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
    ok.then_some((space, platform))
}

/// Whether version `v` (`MAJOR.MINOR.PATCH`) is at least `major.minor`; an empty or unreadable
/// version is not.
fn runtime_at_least(v: &str, (major, minor): (u64, u64)) -> bool {
    let mut parts = v.split('.').map(|p| p.parse::<u64>());
    match (parts.next(), parts.next()) {
        (Some(Ok(a)), Some(Ok(b))) => (a, b) >= (major, minor),
        _ => false,
    }
}

/// Whether `s` is an Ed25519 public key: 32 bytes, base64url without padding.
fn ed25519_public(s: &str) -> bool {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .is_ok_and(|b| b.len() == 32)
}

fn is_digest(s: &str) -> bool {
    s.strip_prefix("sha256:")
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// An R2 bucket name: 3 to 63 of lowercase letters, digits and hyphens, not starting or ending
/// with a hyphen.
fn is_bucket_name(s: &str) -> bool {
    (3..=63).contains(&s.len())
        && s.bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
        && !s.starts_with('-')
        && !s.ends_with('-')
}

fn is_account(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests;
