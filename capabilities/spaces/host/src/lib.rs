//! A space's host as data (design.md, "The runtime: hosts as data"): the record
//! (`.pigeon/space.toml`) and the host settings (`.pigeon/host.toml`,
//! `spaces.core::host::HostSettings`) read and checked together, what the runtime carries
//! ([`offer`]), the route table its Worker compiles, a lender's lease table, and the host's
//! plan against what was read of the account ([`Space::plan`]).
//!
//! Merged from the two first hosts' own `space` crates (plan.md, "H: hosts as data", H3): a
//! borrower (settings with `[lender]`: a lent name, no zone) and a lender (zones of its own,
//! `[[lend]]` rows with their origins in `[lend]`) are the same code, told apart by data. A
//! borrower with a zone of its own may lend names of that zone too (plan.md, L1).
#![forbid(unsafe_code)]

use pigeon_kit::declare::Offer;
use pigeon_kit::options::OptionSpec;
use pigeon_kit::{Day, Declaration, Problem, Problems};
use pigeon_spaces::Record;
use pigeon_spaces::host::{HostSettings, LenderPin};
use pigeon_spaces_catalogue::Resolved;
use pigeon_spaces_names::BorrowerPlan;
use pigeon_spaces_names::lend::Leases;
use pigeon_spaces_plan::host::{
    self as plan_host, Carries, HostPlan, Lending, Stage, Trusting, Uploads,
};
use pigeon_spaces_plan::{Ledger, account::Account};
use pigeon_web::publish::Manifest;
use pigeon_web_routes::Compiled;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub use pigeon_spaces::host::{Location, OLD_PATH, PATH};

/// The component that receives mail.
pub const RECEIVE: &str = pigeon_email_receive::NAME;
/// The site template's component.
pub const SITE: &str = "site";
/// The component that hydrates the space from a bucket's objects (plan.md, B1, S3).
pub const HYDRATE: &str = "buckets.hydrate";
/// The component that copies one of the space's buckets into Backblaze B2: its runs step in
/// the importer's object beside the hydrations (0.8.3).
pub const EXPORT: &str = "buckets.export";
/// The component that removes file blobs from the space's bucket once their bytes are proven in
/// a locked Backblaze B2 copy (0.8.4): its runs step in the importer's object over the content
/// index the hydrations keep, so it is selected beside `buckets.hydrate`.
pub const DEHYDRATE: &str = "buckets.dehydrate";
/// The component that releases the space's own iOS app (0.8.5).
pub const APPS: &str = "apps.publish";

/// The component that makes the lighter copies of the space's media: its runs step in the
/// importer's object, and its tools run in the container the transcoder's object starts.
pub const TRANSCODE: &str = "media.transcode";

/// Capabilities renamed: a record that still selects one under its former name, at a pin
/// that allows a version from before the rename, is refused with the migration
/// ([`renamed_problems`]). Each is (the former name, the versions it had under it, the name
/// now, the pin to give it).
pub const RENAMED: &[(&str, &[&str], &str, &str)] = &[(
    "buckets.import",
    &[
        "0.2.0", "0.3.0", "0.3.1", "0.3.2", "0.3.3", "0.4.0", "0.4.1", "0.4.2", "0.4.3", "0.4.4",
        "0.4.5",
    ],
    HYDRATE,
    "^0.5",
)];

/// Components the runtime links into the Worker for every space, without a selection in the
/// record: a capability's dependency on one of them is met by the runtime itself.
pub const LINKED_PARTS: &[&str] = &[
    "web",
    "web.blocks",
    "web.charts",
    "web.routes",
    "content",
    "content.archive",
    "content.manifest",
    "email",
    "transfer",
    "buckets",
    "buckets.s3",
    "content.dehydrate",
    "content.renditions",
    "media",
    "media.ffmpeg",
    "media.images",
    "apps",
    "apps.apple",
];

/// `site` depends on `web.console` for its `console` variant. The runtime builds only the
/// `public` variant, so the dependency is dropped from the offer.
pub const NOT_SERVED: &[&str] = &["web.console"];

/// The day a borrower's lease is read on. The lease as the settings pin it has no end, so
/// every day reads it alike; a lease with an end is the lender's to finish.
pub const LEASE_DAY: Day = Day(0);

/// Problem codes.
pub mod codes {
    use pigeon_kit::Code;

    /// The record and the host settings do not hold together.
    pub const SPACE: Code = Code::new("spaces.host.space");
    /// A borrower's lender, as the settings pin it, does not hold.
    pub const LENDER: Code = Code::new("spaces.host.lender");
    /// A lender's `[[lend]]` rows and the settings' `[lend]` do not agree.
    pub const LEND: Code = Code::new("spaces.host.lend");
    /// A site is kept in a bucket other than the site bucket.
    pub const BUCKET: Code = Code::new("spaces.host.bucket");
    /// The record's federation rows and the settings' `federation` do not agree.
    pub const FEDERATION: Code = Code::new("spaces.host.federation");
    /// A selection of `buckets.hydrate` lacks what its runs need of the host.
    pub const HYDRATE: Code = Code::new("spaces.host.hydrate");
    /// A selection of `buckets.export` lacks what its runs need of the host.
    pub const EXPORT: Code = Code::new("spaces.host.export");
    /// A selection of `buckets.dehydrate` lacks what its runs need of the host.
    pub const DEHYDRATE: Code = Code::new("spaces.host.dehydrate");
    /// The record selects a capability under the name it had before a rename.
    pub const RENAMED: Code = Code::new("spaces.host.renamed");
    /// A zone lender's `[registry]` and its `[[lend]]` rows' `registry` do not agree.
    pub const REGISTRY: Code = Code::new("spaces.host.registry");
    /// The settings' `console_name` is not one of the space's names.
    pub const CONSOLE_NAME: Code = Code::new("spaces.host.console_name");
    /// `[gate]` does not hold: its path, or a borrower's gate elsewhere than its lender's.
    pub const GATE: Code = Code::new("spaces.host.gate");
    /// `console_path` does not hold, or a site route takes a path the Worker or the console
    /// answers on one of the console's names.
    pub const CONSOLE_PATH: Code = Code::new("spaces.host.console_path");
    /// On a name the console shares with the site, the `csp` lets in a script origin
    /// `console_host_scripts` does not name.
    pub const CONSOLE_HOST: Code = Code::new("spaces.host.console_host");
    /// A `[[moved]]` row does not hold.
    pub const MOVED: Code = Code::new("spaces.host.moved");
    /// A selection of `apps.publish` lacks what its releases need of the host.
    pub const APPS: Code = Code::new("spaces.host.apps");
    /// A selection of `media.transcode` lacks what its runs need of the host.
    pub const TRANSCODE: Code = Code::new("spaces.host.transcode");

    pub const ALL: &[(Code, &str)] = &[
        (
            SPACE,
            "The record and the host settings do not hold together.",
        ),
        (
            LENDER,
            "A borrower's lender, as the settings pin it, does not hold.",
        ),
        (
            LEND,
            "A lender's `[[lend]]` rows and the settings' `[lend]` do not agree.",
        ),
        (
            BUCKET,
            "A site is kept in a bucket other than the site bucket.",
        ),
        (
            FEDERATION,
            "The record's federation rows and the settings' `federation` do not agree.",
        ),
        (
            HYDRATE,
            "A selection of `buckets.hydrate` lacks what its runs need of the host.",
        ),
        (
            EXPORT,
            "A selection of `buckets.export` lacks what its runs need of the host.",
        ),
        (
            DEHYDRATE,
            "A selection of `buckets.dehydrate` lacks what its runs need of the host.",
        ),
        (
            RENAMED,
            "The record selects a capability under the name it had before a rename.",
        ),
        (
            REGISTRY,
            "A zone lender's `[registry]` and its `[[lend]]` rows' `registry` do not agree.",
        ),
        (
            CONSOLE_NAME,
            "The settings' `console_name` is not one of the space's names.",
        ),
        (
            GATE,
            "`[gate]` does not hold: its path, or a borrower's gate elsewhere than its lender's.",
        ),
        (
            CONSOLE_PATH,
            "`console_path` does not hold, or a site route takes a path the Worker or the \
             console answers on one of the console's names.",
        ),
        (
            CONSOLE_HOST,
            "On a name the console shares with the site, the `csp` lets in a script origin \
             `console_host_scripts` does not name.",
        ),
        (MOVED, "A `[[moved]]` row does not hold."),
        (
            APPS,
            "A selection of `apps.publish` lacks what its releases need of the host.",
        ),
        (
            TRANSCODE,
            "A selection of `media.transcode` lacks what its runs need of the host.",
        ),
    ];
}

fn one(code: pigeon_kit::Code, message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(code, message))
}

/// The Durable Object class the runtime's executor runs in (`EXECUTOR`).
pub const EXECUTOR_CLASS: &str = "Executor";

/// The Durable Object class `buckets.hydrate`'s runs step in (`IMPORTER`; plan.md, B1).
pub const IMPORTER_CLASS: &str = "Importer";

/// The Durable Object class that starts the media container (`TRANSCODER`).
pub const TRANSCODER_CLASS: &str = "Transcoder";

/// The media image's repository in the account's own registry: `[media] image` names the digest
/// (`containers/media/push.sh` pushes it there).
pub const MEDIA_REPOSITORY: &str = "pigeon-media";

/// The options of a `buckets.hydrate` selection that name a Worker secret, as `${NAME}`: the
/// source's access key id and secret. They are never filled from the host's variables: the
/// Worker reads the secret of that name when a run lists the source, and the value is in
/// neither the record, the plan nor a job.
pub const HYDRATE_SECRETS: &[&str] = &["key_id", "secret"];

/// Names a source key's secret may not take: the Worker's own secrets, variables and bindings.
pub const RESERVED_SECRETS: &[&str] = &[
    "ENROL",
    "MINT_KEY",
    "TRUST_KEY",
    "LEND_KEY",
    "FORWARD_TO",
    "SITE",
    "GATED",
    "DATA",
    "AUDIT",
    "CONTENT",
    "MAIL",
    "EXECUTOR",
    "IMPORTER",
    "TRANSCODER",
    "APPLE_DIST_KEY",
];

/// A secret's name as an option holds it: `${NAME}`, `NAME` of `A-Z` and `_` (as `spaces.core`'s
/// `placeholder` reads one).
pub const SECRET_PATTERN: &str = r"\$\{[A-Z][A-Z_]{0,63}\}";

/// The options a hosted `buckets.hydrate` selection takes: which bucket it copies from
/// (`source`, `endpoint`, `region`, `bucket`, `prefix`, as `buckets.s3`'s `Source`) and the
/// names of the Worker secrets holding its access key ([`HYDRATE_SECRETS`]); or, since 0.6.1,
/// `imported`, one of the space's `[buckets] imported` (plan.md S2, S5), read through its
/// binding with no key, and `prefix`. One or the other: [`hydrate_problems`] says which is
/// missing. The destination is the space's data bucket, not an option.
pub fn hydrate_options() -> Vec<OptionSpec> {
    let secret = |name: &str, label: &str, what: &str, example: &str| {
        OptionSpec::string(name)
            .label(label)
            .hint(format!(
                "The name of the Worker secret holding the source's {what}, as ${{{example}}}: \
                 never the value."
            ))
            .pattern(SECRET_PATTERN)
            .max_len(67)
            .mono()
            .sensitive()
    };
    vec![
        OptionSpec::string("source")
            .label("Source")
            .hint("The source's storage account, as its lines record it, such as backblaze:home-a.")
            .pattern(r"[a-z][a-z0-9-]{0,31}:[A-Za-z0-9._-]{1,128}")
            .mono()
            .optional(),
        OptionSpec::string("endpoint")
            .label("Endpoint")
            .hint("The source's S3 endpoint, https:// and a host, such as https://s3.example.test.")
            .pattern(r"https://[A-Za-z0-9.-]+(:[0-9]{1,5})?")
            .max_len(253)
            .mono()
            .optional(),
        OptionSpec::string("region")
            .label("Region")
            .hint("The region requests are signed for, such as us-west-004 or auto.")
            .pattern(r"[a-z0-9-]{1,64}")
            .mono()
            .optional(),
        OptionSpec::string("bucket")
            .label("Bucket")
            .hint("The bucket copied from: 3 to 63 of a-z, 0-9, '.' and '-'.")
            .pattern(r"[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]")
            .mono()
            .optional(),
        OptionSpec::string("imported")
            .label("Imported bucket")
            .hint(
                "Instead of an S3 source: one of the space's [buckets] imported, read through \
                 its binding with no key.",
            )
            .pattern(r"[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]")
            .mono()
            .optional(),
        OptionSpec::string("prefix")
            .label("Prefix")
            .hint("Only keys under this prefix; all of the bucket when unset.")
            .max_len(1024)
            .mono()
            .optional(),
        secret("key_id", "Access key id", "access key id", "SOURCE_KEY_ID").optional(),
        secret(
            "secret",
            "Secret access key",
            "secret access key",
            "SOURCE_SECRET",
        )
        .optional(),
    ]
}

/// What `spaces.host` is.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "spaces.host",
        "A space's host as data: its record and settings checked together, the runtime's \
         offer, the route table, the lease table and the host's plan",
        pigeon_kit::version!(),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(pigeon_kit::declare::code(c.clone()).summary(*summary));
    }
    d
}

/// What the runtime carries, from the declarations of what it links inline (`site` and
/// `email.receive`: the runtime gives them, a template being its own domain's alone).
///
/// `buckets.hydrate`, when given, is carried with the host's options ([`hydrate_options`]) where
/// its declaration names none of its own of that name: what a hosted run copies from.
pub fn offer(inline: Vec<Declaration>) -> Offer {
    let met: Vec<&str> = LINKED_PARTS.iter().chain(NOT_SERVED).copied().collect();
    let inline = inline
        .into_iter()
        .map(|mut d| {
            if d.name == HYDRATE {
                for spec in hydrate_options() {
                    if !d.options.iter().any(|o| o.name == spec.name) {
                        d = d.option(spec);
                    }
                }
            }
            d
        })
        .collect();
    pigeon_spaces_catalogue::inline(inline, &met)
}

/// `offer` as a release carries it (`spaces.plan`'s `Release`, plan.md D1): each capability
/// it runs inline at the version `inline` names, in place of the build's own. A version that
/// does not read is refused; a name the offer leaves out keeps the build's version. A name the
/// offer does not carry inline is passed over: a newer release may carry a capability this
/// build does not know, and a Worker plans its own upgrade to it. The offer still lacks it, so
/// a space that selects it is refused when resolved ([`Space::resolve`]) as before; one that
/// does not plans as it would. Only the versions change: the declarations are still this build's.
pub fn offer_as(
    offer: &Offer,
    inline: &std::collections::BTreeMap<String, String>,
) -> Result<Offer, Problems> {
    let mut out = offer.clone();
    for (name, version) in inline {
        let v = pigeon_kit::Version::parse(version).map_err(|p| {
            let mut out = one(
                codes::SPACE,
                format!("the release names {name}@{version}, not a version"),
            );
            out.extend(p);
            out
        })?;
        for e in out.entries.iter_mut().filter(|e| {
            e.declaration.name == *name
                && e.placements
                    .allowed
                    .contains(&pigeon_kit::declare::Placement::Inline)
        }) {
            e.declaration.version = v;
            e.declaration.serves.clear();
        }
    }
    Ok(out)
}

/// Reads the record.
pub fn parse_record(text: &str) -> Result<Record, Problems> {
    pigeon_spaces::parse_file(".pigeon/space.toml", text)
}

/// The lender's record as a borrower sees it: its id, the zone the name is under, and its one
/// `[[lend]]` row for this space.
pub fn lender(record: &Record, pin: &LenderPin) -> Result<Record, Problems> {
    if pin.split().is_none() {
        return Err(one(
            codes::LENDER,
            format!("[lender] name `{}` is not <name>.<zone>", pin.name),
        ));
    }
    pigeon_spaces_names::stand_in::lender(record, &pin.space, &pin.name, &pin.uses)
}

/// A record and its host settings, read and checked together.
#[derive(Clone, Debug, PartialEq)]
pub struct Space {
    /// The record, its `${NAME}` placeholders filled.
    pub record: Record,
    /// What the runtime carries ([`offer`]).
    pub offer: Offer,
    pub settings: HostSettings,
    /// The records of the spaces it lends to or borrows from, as far as this space sees them.
    pub peers: Vec<Record>,
    /// Notes that refuse nothing.
    pub notes: Vec<String>,
    /// Where the leases copy their mail: each `[lend."<name>"]`'s `forward_to`, `${FORWARD_TO}`
    /// filled (an unset one is left out). Forward destinations the plan keeps.
    pub copies: Vec<String>,
}

impl Space {
    /// Reads and checks the record and the settings; `var` fills `${NAME}` placeholders in
    /// capability options (an unset one is left out, and noted).
    pub fn load(
        record: &str,
        settings: &str,
        offer: &Offer,
        var: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Space, Problems> {
        let mut record = parse_record(record)?;
        let settings = HostSettings::parse(PATH, settings)?;
        // A source key's secret is named, never filled: kept out of the substitution.
        let secrets = take_secrets(&mut record);
        let unset = record.substitute(var);
        put_secrets(&mut record, secrets);
        let mut notes: Vec<String> = unset
            .into_iter()
            .map(|u| format!("{u} is unset: left out (mail is stored, not forwarded)"))
            .collect();
        let problems = validate(&record, &settings);
        if problems.has_errors() {
            return Err(problems);
        }
        notes.extend(problems.iter().map(|p| p.to_string()));
        if let Some(f) = settings.buckets.as_ref().and_then(|b| b.former.as_ref()) {
            notes.push(format!(
                "[buckets] names the old pair: the site is kept and served from `public` ({}){}; \
                 {}",
                f.public,
                f.gated
                    .as_ref()
                    .map(|g| format!(", and `gated` ({g}) is no longer bound"))
                    .unwrap_or_default(),
                pigeon_spaces::host::OLD_BUCKETS
            ));
        }
        for l in settings.lenders() {
            if l.key.trim().is_empty() {
                notes.push(if settings.lenders().len() == 1 {
                    "the settings' [lender] has no key: the Worker refuses every request until \
                     it is set"
                        .into()
                } else {
                    format!(
                        "the settings' [lender] for {} has no key: the Worker refuses every \
                         request to it until it is set",
                        l.name
                    )
                });
            }
        }
        let peers = peers(&record, &settings)?;
        let mut copies = Vec::new();
        for (name, h) in &settings.lend {
            match pigeon_spaces_names::lend::copy_to(h.forward_to.as_deref(), var) {
                Some(c) => copies.push(c),
                None if h.forward_to.is_some() => notes.push(format!(
                    "lend.{name}.forward_to is unset: its mail is handed over, not copied"
                )),
                None => {}
            }
        }
        Ok(Space {
            record,
            offer: offer.clone(),
            settings,
            peers,
            notes,
            copies,
        })
    }

    /// What the record runs on the runtime.
    pub fn resolve(&self) -> Result<Resolved, Problems> {
        pigeon_spaces_catalogue::resolve(&self.offer, &self.record)
    }

    /// What the host carries: a borrower (a lent name, `[lender]`), one that also owns a zone,
    /// or a lender.
    pub fn carries(&self) -> Carries {
        carries(&self.record, &self.settings)
    }

    /// The Worker the space runs in.
    pub fn worker(&self) -> Option<String> {
        self.record
            .worker
            .clone()
            .or_else(|| pigeon_spaces::check::worker_for(&self.record))
    }

    /// The account the space runs in: the settings' (for a `home` record), else the record's
    /// linked account, else `fallback` (the environment's).
    pub fn account_id(&self, fallback: Option<&str>) -> Result<String, Problems> {
        if self.settings.account.is_empty()
            && let Some(f) = fallback.filter(|f| !f.is_empty())
            && !matches!(
                self.record.account,
                pigeon_spaces::Account::Linked {
                    account_id: Some(_)
                }
            )
        {
            return Ok(f.to_owned());
        }
        pigeon_spaces_plan::host::proposal::account_id(&self.record, &self.settings.account)
    }

    /// The names it borrows, as the planner serves them.
    pub fn borrowed(&self) -> BorrowerPlan {
        pigeon_spaces_names::borrower_plan(&self.record, &self.peers, LEASE_DAY)
    }

    /// The route table the Worker serves, compiled.
    pub fn routes(&self) -> Result<Compiled, Problems> {
        let zones = match self.carries() {
            Carries::Borrower | Carries::BorrowerWithZone => self.borrowed().zones,
            Carries::Lender => vec![],
        };
        let table = pigeon_spaces_plan::table(&self.record, &zones, None)?;
        pigeon_web_routes::compile(&table)
    }

    /// The lease table a lender's Worker reads on `today`: whole, unexpired leases with each
    /// row's origin from the settings. None for a space that lends nothing.
    pub fn leases(&self, today: Day) -> Result<Option<Leases>, Problems> {
        if self.settings.leases.is_none() {
            return Ok(None);
        }
        let s = &self.settings;
        pigeon_spaces_names::lend::leases(&self.record, &self.peers, today, &|label, zone| {
            s.lease_host(label, zone)
                .map(|h| pigeon_spaces_names::lend::Origin {
                    origin: h.origin.clone(),
                    forward_to: h.forward_to.clone(),
                })
        })
        .map(Some)
    }

    /// `email.receive`'s options as the record gives them, if mail is on.
    pub fn mail_options(&self) -> Option<Map<String, Value>> {
        self.record.selection(RECEIVE).map(|s| s.options.clone())
    }

    /// The path of the console's page (plan.md E3): the settings' `console_path` when set;
    /// else `/` on a borrower's lent name when no route serves a site there (the name is then
    /// the console's alone, as when the space's site is on a zone of its own); `/console/`
    /// otherwise. Served only when the settings serve the page (`serves_console_page`): a
    /// headless console has none.
    pub fn console_page(&self) -> &str {
        if let Some(p) = &self.settings.console_path {
            return p;
        }
        match self.settings.lenders().first() {
            Some(l)
                if !self
                    .record
                    .routes
                    .iter()
                    .any(|r| r.hosts.iter().any(|h| h.eq_ignore_ascii_case(&l.name))) =>
            {
                ROOT_PAGE
            }
            _ => CONSOLE_PAGE,
        }
    }

    /// The name the console is on, and the federation identity: the settings' `console_name`,
    /// else a borrower's first lent name, else the primary zone's apex; lowercase. None for a
    /// space with no name yet.
    pub fn console_name(&self) -> Option<String> {
        console_name(&self.record, &self.settings)
    }

    /// Every name the console answers on, each its own passkey RP ID: [`Space::console_name`]
    /// first (a borrowed name, its own lease's host, or the apex of one of its zones), then
    /// the other names the space borrows and its own lease's host.
    pub fn console_names(&self) -> Vec<String> {
        console_names(&self.record, &self.settings)
    }

    /// The console's names that also serve the site ([`console_hosts`]).
    pub fn console_hosts(&self) -> Vec<String> {
        console_hosts(&self.record, &self.settings)
    }

    /// The site the record serves, if it has one: the runtime serves one.
    pub fn site(&self) -> Option<&pigeon_spaces::record::Site> {
        self.record.sites.first()
    }

    /// How far a plan goes: every stage (`mail`) for a host with a zone of its own; none for
    /// a borrower without one.
    pub fn stage(&self) -> Option<Stage> {
        match self.carries() {
            Carries::Lender | Carries::BorrowerWithZone => Some(Stage::Mail),
            Carries::Borrower => None,
        }
    }

    /// The host's plan against `read` on `today`: the site's build and the Worker bundle's
    /// digest, when given.
    pub fn plan(
        &self,
        read: &Read,
        site: Option<&Manifest>,
        bundle: Option<String>,
        today: Day,
        notes: Vec<String>,
    ) -> Result<HostPlan, Problems> {
        let resolved = self.resolve().map_err(|p| {
            let mut out = one(codes::SPACE, "the catalogue does not resolve");
            out.extend(p);
            out
        })?;
        let mut all = self.notes.clone();
        all.extend(notes);
        if let Some(note) = site.and_then(|s| made_public_note(read.manifest.as_ref(), s)) {
            all.push(note);
        }
        let lending = match (&self.settings.leases, &self.settings.lend_key) {
            (Some(at), Some(key)) => {
                let leases = self.leases(today)?.unwrap_or_default();
                let current = read.leases.as_ref();
                Some(Lending {
                    bucket: at.bucket.clone(),
                    key: at.key.clone(),
                    digest: leases.digest(),
                    hosts: leases.table.rows.keys().cloned().collect(),
                    current: current.map(Leases::digest),
                    current_empty: current.is_none_or(Leases::is_empty),
                    key_bucket: key.bucket.clone(),
                    key_key: key.key.clone(),
                    public: read.lend_key.clone(),
                })
            }
            _ => None,
        };
        let trusting = self.settings.trust_key().map(|at| Trusting {
            bucket: at.bucket,
            key: at.key,
            public: read.trust_key.clone(),
        });
        plan_host::make(&plan_host::Made {
            host: self.settings.host_name(&self.record.id),
            carries: self.carries(),
            record: &self.record,
            resolved: &resolved,
            peers: self.peers.clone(),
            account: &read.account,
            ledger: &read.ledger,
            uploads: &read.uploads.bundles,
            published: read.manifest.as_ref(),
            buckets: self
                .settings
                .host_buckets(self.record.sites.iter().map(|s| s.bucket.as_str())),
            lock: self.settings.audit_lock().map(|(bucket, retention_days)| {
                plan_host::BucketLock {
                    bucket: bucket.to_owned(),
                    retention_days,
                }
            }),
            executor: self
                .settings
                .executor_object()
                .then(|| EXECUTOR_CLASS.to_owned()),
            // A hydration's runs and, since 0.8.3, an export's step in the importer's object;
            // a transcode's too.
            importer: [HYDRATE, EXPORT, TRANSCODE]
                .iter()
                .any(|c| self.record.selection(c).is_some())
                .then(|| IMPORTER_CLASS.to_owned()),
            transcoder: self
                .record
                .selection(TRANSCODE)
                .and(self.settings.media.as_ref())
                .map(|m| plan_host::Starts {
                    class: TRANSCODER_CLASS.to_owned(),
                    image: format!("{MEDIA_REPOSITORY}@{}", m.image),
                }),
            tidy: self
                .record
                .selection(HYDRATE)
                .and(self.settings.content_bucket())
                .map(str::to_owned),
            imports: self
                .settings
                .buckets
                .as_ref()
                .map(|b| plan_host::Imports {
                    bound: b.imported.clone(),
                    expiring: b.expiring.clone(),
                    retiring: b.retiring.clone(),
                })
                .unwrap_or_default(),
            site,
            bundle,
            lending,
            trusting,
            stage: self.stage(),
            today,
            notes: all,
            copies: self.copies.clone(),
        })
    }
}

/// The most paths a made-public note names before it counts the rest.
pub const MADE_PUBLIC_SHOWN: usize = 20;

/// The note a plan carries when publishing `site` over `published` makes paths public that
/// only a signed-in reader could read before: the console's card shows it above the approval.
/// `None` when no path goes from private to public.
pub fn made_public_note(published: Option<&Manifest>, site: &Manifest) -> Option<String> {
    let changes = pigeon_web::publish::audience_changes(published, site);
    let made = &changes.made_public;
    if made.is_empty() {
        return None;
    }
    let shown: Vec<&str> = made
        .iter()
        .take(MADE_PUBLIC_SHOWN)
        .map(String::as_str)
        .collect();
    let rest = made.len() - shown.len();
    let tail = if rest > 0 {
        format!(", and {rest} more")
    } else {
        String::new()
    };
    Some(format!(
        "{} {} now {}: {}{tail}",
        made.len(),
        if made.len() == 1 {
            "path that is private"
        } else {
            "paths that are private"
        },
        if made.len() == 1 {
            "becomes public"
        } else {
            "become public"
        },
        shown.join(", ")
    ))
}

/// The console's page on a name that also serves a site.
pub const CONSOLE_PAGE: &str = "/console/";
/// The console's page on a lent name that serves no site.
pub const ROOT_PAGE: &str = "/";

/// What a host of `record` with `settings` carries: a lender without `[lender]`; with it, a
/// borrower, or a borrower with a zone when the record names a zone of its own.
pub fn carries(record: &Record, settings: &HostSettings) -> Carries {
    match (settings.is_borrower(), record.zones.is_empty()) {
        (false, _) => Carries::Lender,
        (true, true) => Carries::Borrower,
        (true, false) => Carries::BorrowerWithZone,
    }
}

/// The records of the spaces `record` lends to or borrows from: a borrower's lenders as its
/// settings pin them; a lender's borrowers, each lease the record grants and the settings give
/// an origin taken as held (a borrower with a zone of its own may be both). The space's own
/// lease has no borrower but itself, and no stand-in.
pub fn peers(record: &Record, settings: &HostSettings) -> Result<Vec<Record>, Problems> {
    let mut out = lenders(record, settings)?;
    if !settings.is_borrower() || (owns_zone(record) && !record.lend.is_empty()) {
        out.extend(pigeon_spaces_names::stand_in::borrowers(
            record,
            &|label, zone| {
                !label.eq_ignore_ascii_case(&record.id)
                    && settings.lease_host(label, zone).is_some()
            },
        )?);
    }
    Ok(out)
}

/// The stand-in of each lender the settings pin, in their order.
fn lenders(record: &Record, settings: &HostSettings) -> Result<Vec<Record>, Problems> {
    settings
        .lenders()
        .iter()
        .map(|pin| lender(record, pin))
        .collect()
}

/// Whether the record names a zone of its own (a `[[zone]]`; a borrowed name is never one).
fn owns_zone(record: &Record) -> bool {
    !record.zones.is_empty()
}

/// The names a space answers on besides its zones: each name it borrows, and its own lease's
/// host; lowercase, in the record's order.
fn names_of(record: &Record) -> Vec<String> {
    let mut out: Vec<String> = record
        .borrow
        .iter()
        .map(|b| b.name.to_ascii_lowercase())
        .collect();
    out.extend(
        record
            .lend
            .iter()
            .filter(|l| l.own_lease(&record.id))
            .filter_map(|l| record.lent_host(l)),
    );
    out
}

/// [`Space::console_names`] for a record and its settings.
pub fn console_names(record: &Record, settings: &HostSettings) -> Vec<String> {
    let mut out: Vec<String> = console_name(record, settings).into_iter().collect();
    for n in names_of(record) {
        if !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// The console hosts: the console's names (a console runs) that a route switched on serves
/// the site on, lowercase. There the console's session is the site's, and what the site loads
/// runs on the console's origin.
pub fn console_hosts(record: &Record, settings: &HostSettings) -> Vec<String> {
    // A headless console has no page, no sign-in and no session: nothing of it shares the
    // site's origin.
    if !settings.serves_console_page() {
        return Vec::new();
    }
    console_names(record, settings)
        .into_iter()
        .filter(|n| site_routes(record).any(|r| r.hosts.iter().any(|h| h.eq_ignore_ascii_case(n))))
        .collect()
}

/// The routes switched on that serve a site.
fn site_routes(record: &Record) -> impl Iterator<Item = &pigeon_spaces::record::Route> {
    record
        .routes
        .iter()
        .filter(|r| r.enabled && r.site.is_some())
}

/// [`Space::console_name`] for a record and its settings.
pub fn console_name(record: &Record, settings: &HostSettings) -> Option<String> {
    if let Some(n) = &settings.console_name {
        return Some(n.to_ascii_lowercase());
    }
    match settings.lenders().first() {
        Some(l) => Some(l.name.to_ascii_lowercase()),
        None => record.primary_zone().map(str::to_ascii_lowercase),
    }
}

/// The record's problems with its settings. A borrower's: `spaces::check::validate` against
/// the lenders' side of each lease, the leases' limits, and each name the settings pin
/// labelled with the record's id; with a zone of its own it may lend as a lender does. A
/// lender's: the record alone, and its `[[lend]]` rows each with an origin. Either: the
/// registry its rows name, and the console's name.
pub fn validate(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    if settings.is_borrower() {
        let lenders = match lenders(record, settings) {
            Ok(l) => l,
            Err(p) => return p,
        };
        out.extend(pigeon_spaces::validate(
            record,
            &lenders,
            &pigeon_spaces::Rules::default(),
        ));
        let plan = pigeon_spaces_names::borrower_plan(record, &lenders, LEASE_DAY);
        out.extend(pigeon_spaces_names::check_borrower(record, &plan.limits));
        out.extend(plan.notes.iter().cloned());
        out.extend(borrowed_names(record, settings));
        let lends = settings.leases.is_some()
            || settings.lend_key.is_some()
            || !settings.lend.is_empty()
            || !record.lend.is_empty();
        if lends && !owns_zone(record) {
            out.push(Problem::error(
                codes::LEND,
                "a borrower ([lender]) lends nothing: no [leases], [lend_key] or [lend]",
            ));
        } else if lends {
            out.extend(lend_problems(record, settings));
        }
    } else {
        out.extend(pigeon_spaces::validate(
            record,
            &[],
            &pigeon_spaces::Rules::default(),
        ));
        out.extend(lend_problems(record, settings));
    }
    out.extend(registry_problems(record, settings));
    out.extend(console_name_problems(record, settings));
    out.extend(console_path_problems(record, settings));
    out.extend(console_host_problems(record, settings));
    out.extend(moved_problems(record, settings));
    out.extend(site_buckets(record, settings));
    out.extend(gate_problems(record, settings));
    out.extend(federation_problems(record, settings));
    out.extend(headless_problems(record, settings));
    out.extend(hydrate_problems(record, settings));
    out.extend(export_problems(record, settings));
    out.extend(dehydrate_problems(record, settings));
    out.extend(apps_problems(record, settings));
    out.extend(transcode_problems(record, settings));
    out.extend(renamed_problems(record));
    out
}

/// A selection under a capability's former name ([`RENAMED`]), unpinned or at a pin that
/// allows a version it had under that name: refused, naming the migration. A pin that allows
/// none of them selects whatever now carries the name.
pub fn renamed_problems(record: &Record) -> Problems {
    let mut out = Problems::new();
    for (former, versions, now, pin) in RENAMED {
        let Some(sel) = record.selection(former) else {
            continue;
        };
        let old = match sel.pin.as_deref().map(pigeon_kit::Requirement::parse) {
            None => true,
            Some(Ok(r)) => versions
                .iter()
                .filter_map(|v| pigeon_kit::Version::parse(v).ok())
                .any(|v| r.matches(&v)),
            Some(Err(_)) => false,
        };
        if old {
            out.push(
                Problem::error(
                    codes::RENAMED,
                    format!(
                        "{former} is now {now}: rename [capabilities.\"{former}\"] (and its \
                         options) to [capabilities.\"{now}\"] with pin = \"{pin}\", in one \
                         proposal with the runtime that carries {now}"
                    ),
                )
                .at_path(format!("capabilities.{former}")),
            );
        }
    }
    out
}

/// The selections whose `key_id` and `secret` options name a bucket key's Worker secrets:
/// `buckets.hydrate`'s, since 0.7.2 the new `buckets.import`'s (plan.md S4), and since 0.8.2
/// `buckets.export`'s (its Backblaze B2 write key), named, never filled.
pub const SECRET_SELECTIONS: &[&str] = &[HYDRATE, "buckets.import", "buckets.export"];

/// The options of an `apps.publish` selection that name a Worker secret (0.8.5): App Store
/// Connect's key, the builder's token and the push key. Named, never filled.
pub const APPS_SECRETS: &[&str] = &["asc_key", "buildkite_token", "apns_key"];

/// The options of those selections that name secrets, taken out of the record.
fn take_secrets(record: &mut Record) -> Vec<(String, String, Value)> {
    let mut out = Vec::new();
    let named = SECRET_SELECTIONS
        .iter()
        .map(|n| (n, HYDRATE_SECRETS))
        .chain([(&APPS, APPS_SECRETS)]);
    for (name, options) in named {
        let Some(sel) = record.capabilities.get_mut(*name) else {
            continue;
        };
        for k in options {
            if let Some(v) = sel.options.remove(*k) {
                out.push(((*name).to_owned(), (*k).to_owned(), v));
            }
        }
    }
    out
}

fn put_secrets(record: &mut Record, secrets: Vec<(String, String, Value)>) {
    for (name, k, v) in secrets {
        if let Some(sel) = record.capabilities.get_mut(&name) {
            sel.options.insert(k, v);
        }
    }
}

/// The names of the Worker secrets a `buckets.hydrate` selection reads its source's key from
/// ([`HYDRATE_SECRETS`]), by option, when the record selects it and names them as `${NAME}`.
pub fn hydrate_secrets(record: &Record) -> Vec<(&'static str, String)> {
    let Some(sel) = record.selection(HYDRATE) else {
        return Vec::new();
    };
    HYDRATE_SECRETS
        .iter()
        .filter_map(|k| {
            let v = sel.options.get(*k)?;
            pigeon_spaces::record::placeholder(v).map(|n| (*k, n.to_owned()))
        })
        .collect()
}

/// What a selection of `buckets.hydrate` needs of its host (plan.md, B1, B10): buckets by role,
/// since it copies into the data bucket (or `[buckets] content`, when the settings still name
/// one: `HostSettings::content_bucket`), a console whose executor runs approved starts (on runtime
/// 0.2 or later: the importer's object rides beside the executor's), and source key secrets
/// with names of their own: two, and none the Worker's own. The options themselves are checked
/// against the offer by `spaces.catalogue::resolve`.
pub fn hydrate_problems(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    if record.selection(HYDRATE).is_none() {
        return out;
    }
    let at = format!("capabilities.{HYDRATE}");
    let mut err = |m: String| out.push(Problem::error(codes::HYDRATE, m).at_path(at.clone()));
    if settings.content_bucket().is_none() {
        err(format!(
            "{HYDRATE} copies into the space's data bucket: the settings need [buckets] \
             (`data = \"{}-data\"` and the others by role)",
            record.id
        ));
    }
    if !settings.executor_object() {
        err(format!(
            "{HYDRATE} runs what the executor approves: the settings need a console (`console = \
             true` or `\"headless\"`) on runtime 0.2 or later"
        ));
    }
    // An imported bucket (plan.md S2, S5), or an S3 source and its key: one or the other.
    let options = record
        .selection(HYDRATE)
        .map(|s| s.options.clone())
        .unwrap_or_default();
    let has = |k: &str| options.contains_key(k);
    let s3 = ["source", "endpoint", "region", "bucket", "key_id", "secret"];
    match options.get("imported").and_then(Value::as_str) {
        Some(name) => {
            let bound = settings
                .buckets
                .as_ref()
                .is_some_and(|b| b.imported.iter().any(|i| i == name));
            if !bound {
                err(format!(
                    "{HYDRATE} reads the imported bucket {name}: the settings need it in \
                     [buckets] imported"
                ));
            }
            if let Some(k) = s3.iter().find(|k| has(k)) {
                err(format!(
                    "{HYDRATE} reads an imported bucket or an S3 source, not both: leave {k} out"
                ));
            }
        }
        None => {
            if let Some(k) = s3.iter().find(|k| !has(k)) {
                err(format!(
                    "{HYDRATE} needs {k}: an S3 source (source, endpoint, region, bucket and \
                     the key's secrets) or `imported`, one of [buckets] imported"
                ));
            }
        }
    }
    let names = hydrate_secrets(record);
    if let [(_, a), (_, b)] = names.as_slice()
        && a == b
    {
        err(format!(
            "{HYDRATE}'s key_id and secret both name ${{{a}}}: each is a secret of its own"
        ));
    }
    for (option, name) in &names {
        if RESERVED_SECRETS.contains(&name.as_str())
            || name.starts_with("PIGEON_")
            || name.starts_with("IMPORTED_")
        {
            err(format!(
                "{HYDRATE}'s {option} names ${{{name}}}, which the Worker holds for itself: name \
                 another secret, such as ${{SOURCE_KEY_ID}}"
            ));
        }
    }
    out
}

/// What a selection of `buckets.export` needs of its host (0.8.3): buckets by role, since it
/// reads one of the space's bound buckets, and a console whose executor runs approved starts
/// (its runs step in the importer's object beside the executor's). Its key's secrets are
/// named and checked as the run takes them (`runtime.transport::exports::export_secrets`).
pub fn export_problems(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    if record.selection(EXPORT).is_none() {
        return out;
    }
    let at = format!("capabilities.{EXPORT}");
    if settings.buckets.is_none() {
        out.push(
            Problem::error(
                codes::EXPORT,
                format!(
                    "{EXPORT} reads one of the space's bound buckets: the settings need [buckets]"
                ),
            )
            .at_path(at.clone()),
        );
    }
    if !settings.executor_object() {
        out.push(
            Problem::error(
                codes::EXPORT,
                format!(
                    "{EXPORT} runs what the executor approves: the settings need a console \
                     (`console = true` or `\"headless\"`)"
                ),
            )
            .at_path(at),
        );
    }
    out
}

/// What a selection of `media.transcode` needs of its host: the space's data bucket, a console
/// whose executor runs approved starts, and the container image its tools run in.
pub fn transcode_problems(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    if record.selection(TRANSCODE).is_none() {
        return out;
    }
    let mut lacks = |m: String| {
        out.push(Problem::error(codes::TRANSCODE, m).at_path(format!("capabilities.{TRANSCODE}")));
    };
    if settings.buckets.is_none() {
        lacks(format!(
            "{TRANSCODE} reads and writes the space's data bucket: the settings need [buckets]"
        ));
    }
    if !settings.executor_object() {
        lacks(format!(
            "{TRANSCODE} runs what the executor approves: the settings need a console \
             (`console = true` or `\"headless\"`)"
        ));
    }
    if settings.media.is_none() {
        lacks(format!(
            "{TRANSCODE} runs its tools in a container: the settings need [media] with \
             `image = \"sha256:…\"`, the digest containers/media/push.sh prints"
        ));
    }
    out
}

/// What a selection of `apps.publish` needs of its host (0.8.5): a console whose executor runs
/// approved releases, and secrets with names of their own, none the Worker's. What each option
/// is for is the capability's to check (`apps.publish::Settings`).
pub fn apps_problems(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    let Some(sel) = record.selection(APPS) else {
        return out;
    };
    let mut err = |m: String| {
        out.push(Problem::error(codes::APPS, m).at_path(format!("capabilities.{APPS}")));
    };
    if !settings.executor_object() {
        err(format!(
            "{APPS} runs what the executor approves: the settings need a console (`console = \
             true` or `\"headless\"`)"
        ));
    }
    let names: Vec<(&str, &str)> = APPS_SECRETS
        .iter()
        .filter_map(|k| {
            Some((
                *k,
                pigeon_spaces::record::placeholder(sel.options.get(*k)?)?,
            ))
        })
        .collect();
    for (i, (option, name)) in names.iter().enumerate() {
        if RESERVED_SECRETS.contains(name)
            || name.starts_with("PIGEON_")
            || name.starts_with("IMPORTED_")
        {
            err(format!(
                "{APPS}'s {option} names ${{{name}}}, which the Worker holds for itself: name \
                 another secret"
            ));
        }
        if let Some((other, _)) = names[..i].iter().find(|(_, n)| n == name) {
            err(format!(
                "{APPS}'s {other} and {option} both name ${{{name}}}: each is a secret of its own"
            ));
        }
    }
    out
}

/// What a selection of `buckets.dehydrate` needs of its host (0.8.4): buckets by role, a
/// console whose executor runs approved starts, and `buckets.hydrate` selected beside it (its
/// runs walk the content index the hydrations keep, step in the importer's object those bind,
/// and a restore reads purged blobs back with a hydrate). The secrets its `keys` rows name are
/// Worker secrets of their own: none the Worker's. Its options' shape is the catalogue's to
/// check against its declaration; their sense (a key for each B2 account, one region each) is
/// checked as a run starts (`runtime.transport::dehydrates`).
pub fn dehydrate_problems(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    let Some(sel) = record.selection(DEHYDRATE) else {
        return out;
    };
    let at = format!("capabilities.{DEHYDRATE}");
    let mut err = |m: String| out.push(Problem::error(codes::DEHYDRATE, m).at_path(at.clone()));
    if settings.content_bucket().is_none() {
        err(format!(
            "{DEHYDRATE} removes blobs from the space's data bucket: the settings need [buckets]"
        ));
    }
    if !settings.executor_object() {
        err(format!(
            "{DEHYDRATE} runs what the executor approves: the settings need a console \
             (`console = true` or `\"headless\"`)"
        ));
    }
    if record.selection(HYDRATE).is_none() {
        err(format!(
            "{DEHYDRATE} walks the content index {HYDRATE} keeps, and a restore reads purged \
             blobs back with it: select {HYDRATE} too"
        ));
    }
    let rows: Vec<&Value> = match sel.options.get("keys") {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(Value::Object(o)) => o.values().collect(),
        _ => Vec::new(),
    };
    for row in rows {
        for option in ["read_key_id", "read_secret", "lock_key_id", "lock_secret"] {
            let Some(name) = row.get(option).and_then(pigeon_spaces::record::placeholder) else {
                continue;
            };
            if RESERVED_SECRETS.contains(&name)
                || name.starts_with("PIGEON_")
                || name.starts_with("IMPORTED_")
            {
                err(format!(
                    "{DEHYDRATE}'s {option} names ${{{name}}}, which the Worker holds for \
                     itself: name another secret, such as ${{DEHYDRATE_READ_KEY_ID}}"
                ));
            }
        }
    }
    out
}

/// What a headless console (`console = "headless"`) needs of its record: each approver shares
/// `web.console.proposals` with this space (`[[share]]`, person `owner`, app `console`), so
/// their console reads what they approve; and no site served behind the gate, which only a
/// session here opens and a headless console signs nobody in. The approvers' `[[trust]]` rows
/// are [`federation_problems`]'.
pub fn headless_problems(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    if !settings.headless() {
        return out;
    }
    for a in &settings.approvers {
        let Some((space, platform)) = pigeon_spaces::host::remote_owner(a) else {
            continue;
        };
        let shared = record.share.iter().any(|s| {
            s.peer
                .split_once('@')
                .is_some_and(|(sp, p)| sp == space && p.eq_ignore_ascii_case(platform))
                && s.person == "owner"
                && s.app == "console"
                && s.tools.iter().any(|t| t == PROPOSALS_TOOL)
        });
        if !shared {
            out.push(Problem::error(
                codes::FEDERATION,
                format!(
                    "the console is headless and `approvers` names {a}: the record needs a \
                     [[share]] with peer = \"{space}@{platform}\", person = \"owner\", app = \
                     \"console\" and tools holding \"{PROPOSALS_TOOL}\", or they never see what \
                     they approve"
                ),
            ));
        }
    }
    for site in &record.sites {
        let behind = record
            .routes
            .iter()
            .filter(|r| r.site.as_deref() == Some(site.name.as_str()))
            .any(|r| {
                r.hosts
                    .iter()
                    .any(|h| served(record, h, &r.path) != Served::Public)
            });
        if behind {
            out.push(Problem::error(
                codes::SPACE,
                format!(
                    "the console is headless: site {} is served behind the gate, which only a \
                     session on this console opens, and a headless console signs nobody in; \
                     serve it to anyone (face = \"site\", no [[access]] row) or turn the \
                     console on",
                    site.name
                ),
            ));
        }
    }
    out
}

/// The read a headless console's approvers need shared: `web.console`'s `proposals`.
pub const PROPOSALS_TOOL: &str = "web.console.proposals";

/// What is wrong between the record's federation rows and the settings: `[[trust]]` rows on a
/// host that holds no trust key, a federating host that is not the home space, and (as notes)
/// a `[[share]]` or `[[accept]]` naming a platform no row trusts, which no call can cross.
pub fn federation_problems(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    if !record.trust.is_empty() && !settings.federation {
        out.push(Problem::error(
            codes::FEDERATION,
            "the record trusts other platforms: the settings need `federation = true`, so the \
             Worker holds a trust key to sign with",
        ));
    }
    if settings.federation && !record.is_home() {
        out.push(Problem::error(
            codes::FEDERATION,
            "only the home space federates across platforms: its record's account is `home`",
        ));
    }
    for a in &settings.approvers {
        let Some((space, platform)) = pigeon_spaces::host::remote_owner(a) else {
            continue;
        };
        match record.trusts(platform) {
            None => out.push(Problem::error(
                codes::FEDERATION,
                format!(
                    "`approvers` names {a}, and no [[trust]] row trusts {platform}: its approval \
                     could not be checked"
                ),
            )),
            Some(t) if t.owner != space => out.push(Problem::error(
                codes::FEDERATION,
                format!(
                    "`approvers` names {a}, but {platform}'s home space is {}: only its owner \
                     approves from there",
                    t.owner
                ),
            )),
            Some(_) => {}
        }
    }
    let peers = record
        .share
        .iter()
        .map(|s| ("share", s.peer.as_str()))
        .chain(record.accept.iter().map(|a| ("accept", a.peer.as_str())));
    for (what, peer) in peers {
        if let Some((_, platform)) = peer.split_once('@')
            && record.trusts(platform).is_none()
        {
            out.push(Problem::note(
                codes::FEDERATION,
                format!(
                    "[[{what}]] names {peer}, and no [[trust]] row trusts {platform}: no call \
                     crosses until one does"
                ),
            ));
        }
    }
    out
}

/// How a route serves a site on one of its hosts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Served {
    /// To anyone.
    Public,
    /// Only after a session check: the host's face is the gate, or an `[[access]]` row
    /// covers the whole route.
    Gated,
    /// Partly each: an `[[access]]` row covers part of the route.
    Mixed,
}

fn under(path: &str, prefix: &str) -> bool {
    path.starts_with(prefix)
}

fn served(record: &Record, host: &str, path: &str) -> Served {
    let host = host.to_ascii_lowercase();
    let face = record
        .borrow
        .iter()
        .find(|b| b.name.eq_ignore_ascii_case(&host))
        .map(|b| b.face)
        .or_else(|| {
            record
                .zones
                .iter()
                .filter(|z| host == z.name || host.ends_with(&format!(".{}", z.name)))
                .max_by_key(|z| z.name.len())
                .map(|z| z.face)
        });
    if face == Some(pigeon_spaces::record::Face::Gate) {
        return Served::Gated;
    }
    let rows = record
        .access
        .iter()
        .filter(|a| a.hosts.iter().any(|h| h.eq_ignore_ascii_case(&host)));
    let mut mixed = false;
    for a in rows {
        if under(path, &a.path) {
            return Served::Gated;
        }
        if under(&a.path, path) {
            mixed = true;
        }
    }
    if mixed { Served::Mixed } else { Served::Public }
}

/// With `[buckets]`: a site lives in the site bucket, `[buckets] site` (runtime 0.14, plan.md
/// W1), whatever its routes' access: what is private is kept under `_private/` and served only
/// with a session, so a bucket says nothing of who may read it. One site per bucket, so one
/// site with `[buckets]`.
pub fn site_buckets(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    let Some(b) = &settings.buckets else {
        return out;
    };
    let mut err = |m: String| out.push(Problem::error(codes::BUCKET, m));
    let mut taken: Vec<&str> = Vec::new();
    for site in &record.sites {
        if site.bucket != b.site {
            err(format!(
                "site {} is kept in `{}`: with [buckets] a site lives in the site bucket (`{}`)",
                site.name, site.bucket, b.site
            ));
            continue;
        }
        if taken.contains(&site.bucket.as_str()) {
            err(format!(
                "site {} shares `{}` with another site: one site per bucket",
                site.name, site.bucket
            ));
        }
        taken.push(&site.bucket);
    }
    out
}

/// What is wrong with `[gate]`: its path under one of the Worker's own (`web.routes`'
/// `gate::prefix_problem`); a borrower's gate elsewhere than its lenders', where each lender
/// answers the sign-in page for the lent name (a lender's path is its `[lender] gate`, or the
/// default when the pin does not say: the borrower's settings know no more of it).
pub fn gate_problems(_record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    let gate = settings.gate();
    if let Some(why) = pigeon_web_routes::gate::prefix_problem(&gate.path) {
        out.push(Problem::error(codes::GATE, why));
    }
    for l in settings.lenders() {
        let theirs = l.gate.as_deref().unwrap_or(pigeon_spaces::host::GATE_PATH);
        if theirs != gate.path {
            out.push(Problem::error(
                codes::GATE,
                format!(
                    "[gate] path is `{}`, and {} answers the sign-in page for {} at `{theirs}`: \
                     a borrower's gate is its lender's",
                    gate.path, l.space, l.name
                ),
            ));
        }
    }
    if settings.headless() && gate.unsigned == pigeon_spaces::host::Unsigned::Redirect {
        out.push(Problem::note(
            codes::GATE,
            "`unsigned = \"redirect\"` on a headless console: nobody signs in here, so a \
             redirect leads only to a page that refuses",
        ));
    }
    out
}

/// Each name the settings pin is a `[[borrow]]` of the record from that lender, labelled with
/// the record's id, and each `[[borrow]]` has its `[lender]` entry.
fn borrowed_names(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    let labelled = |name: &str| {
        name.split_once('.')
            .is_some_and(|(label, _)| label.eq_ignore_ascii_case(&record.id))
    };
    for pin in settings.lenders() {
        let held = record.borrow.iter().any(|b| {
            b.name.eq_ignore_ascii_case(&pin.name) && b.from == pin.space && labelled(&b.name)
        });
        if !held {
            out.push(Problem::error(
                codes::LENDER,
                format!(
                    "the record's id must be the label of the name it borrows from {} ({}), as \
                     the settings' [lender] pins it",
                    pin.space, pin.name
                ),
            ));
        }
    }
    for (i, b) in record.borrow.iter().enumerate() {
        if settings
            .lender_for(&b.name)
            .is_none_or(|pin| pin.space != b.from)
        {
            out.push(
                Problem::error(
                    codes::LENDER,
                    format!(
                        "{} is borrowed from {}, and the settings pin no [lender] for it",
                        b.name, b.from
                    ),
                )
                .at_path(format!("borrow.{i}")),
            );
        }
    }
    out
}

/// A zone lender's registry: `[registry]` with at least one `[[lend]]` row, every row naming
/// it as its `registry`; a row's `registry` needs `[registry]`.
pub fn registry_problems(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    let named: Vec<(usize, &str)> = record
        .lend
        .iter()
        .enumerate()
        .filter_map(|(i, l)| l.registry.as_deref().map(|r| (i, r)))
        .collect();
    match &settings.registry {
        None => {
            for (i, r) in named {
                out.push(
                    Problem::error(
                        codes::REGISTRY,
                        format!(
                            "the row names the registry {r}, and the settings pin none: \
                             [registry] space and key"
                        ),
                    )
                    .at_path(format!("lend.{i}.registry")),
                );
            }
        }
        Some(pin) => {
            if named.is_empty() {
                out.push(Problem::error(
                    codes::REGISTRY,
                    format!(
                        "[registry] pins {}, and no [[lend]] row names it as its registry",
                        pin.space
                    ),
                ));
            }
            // Under a registry the space lends only what the registry delegates to it.
            for (i, _) in record
                .lend
                .iter()
                .enumerate()
                .filter(|(_, l)| l.registry.is_none())
            {
                out.push(
                    Problem::error(
                        codes::REGISTRY,
                        format!(
                            "under [registry] every [[lend]] row is delegated by {}: the row \
                             names it as its `registry`",
                            pin.space
                        ),
                    )
                    .at_path(format!("lend.{i}.registry")),
                );
            }
            for (i, r) in named.into_iter().filter(|(_, r)| *r != pin.space) {
                out.push(
                    Problem::error(
                        codes::REGISTRY,
                        format!(
                            "the row names the registry {r}, and the settings' [registry] is {}",
                            pin.space
                        ),
                    )
                    .at_path(format!("lend.{i}.registry")),
                );
            }
        }
    }
    out
}

/// The settings' `console_name`: a console runs, and it is one of the space's names (a name
/// it borrows, its own lease's host, or the apex of one of its `[[zone]]` rows).
pub fn console_name_problems(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    let Some(name) = &settings.console_name else {
        return out;
    };
    if !settings.runs_executor() {
        out.push(Problem::error(
            codes::CONSOLE_NAME,
            "`console_name` names the console's name: the settings run no console",
        ));
    }
    let apex = record
        .zones
        .iter()
        .any(|z| z.name.eq_ignore_ascii_case(name));
    if !apex
        && !names_of(record)
            .iter()
            .any(|n| n.eq_ignore_ascii_case(name))
    {
        out.push(Problem::error(
            codes::CONSOLE_NAME,
            format!(
                "`console_name` `{name}` is not one of the space's names: a name it borrows, \
                 its own lease's, or the apex of one of its zones"
            ),
        ));
    }
    out
}

/// The Worker's own paths on every name: the gate, federation, the console's API and
/// `/_pigeon/version`. A console page here is this path exactly.
pub const WORKER_PATH: &str = "/_pigeon/";

/// What is wrong with `console_path` as a path, if anything: it starts and ends with `/`;
/// holds no query, fragment, `..`, `//` or whitespace; and is [`WORKER_PATH`] exactly or a
/// path outside it, whose every deeper path is the Worker's.
pub fn console_path_syntax(path: &str) -> Option<String> {
    if !path.starts_with('/') || !path.ends_with('/') {
        return Some(format!(
            "`console_path` `{path}` starts and ends with `/`, as /_pigeon/ or /console/"
        ));
    }
    if path.contains(['?', '#']) || path.contains("//") || path.chars().any(char::is_whitespace) {
        return Some(format!(
            "`console_path` `{path}` is a path alone: no query, fragment, `//` or whitespace"
        ));
    }
    if path.split('/').any(|seg| seg == ".." || seg == ".") {
        return Some(format!("`console_path` `{path}` holds no `.` or `..`"));
    }
    if path != WORKER_PATH && path.starts_with(WORKER_PATH) {
        return Some(format!(
            "`console_path` `{path}` is inside /_pigeon/, which is the Worker's (the gate, \
             federation, the console's API): /_pigeon/ itself, or a path outside it"
        ));
    }
    None
}

/// What is wrong with `console_path` (its syntax, [`console_path_syntax`]; a page to serve;
/// `/` only where no console name serves the site), and with a site route on a console host
/// ([`console_hosts`]) that publishes under the Worker's `/_pigeon/`, or at a `console_path`
/// outside it.
pub fn console_path_problems(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    let hosts = console_hosts(record, settings);
    let page = settings.console_path.as_deref();
    let mut err = |m: String| out.push(Problem::error(codes::CONSOLE_PATH, m));
    for (i, r) in record.routes.iter().enumerate() {
        if !r.enabled || r.site.is_none() {
            continue;
        }
        let Some(h) = r.hosts.iter().find(|h| {
            hosts
                .iter()
                .any(|c| c.eq_ignore_ascii_case(h.trim_end_matches('.')))
        }) else {
            continue;
        };
        let bare = r.path.trim_end_matches('/');
        if r.path.starts_with(WORKER_PATH) || bare == WORKER_PATH.trim_end_matches('/') {
            err(format!(
                "route {i} publishes the site at {h}{}: on the console's name everything under \
                 /_pigeon/ is the Worker's",
                r.path
            ));
        } else if let Some(p) = page.filter(|p| *p != WORKER_PATH && *p != "/")
            && (r.path.starts_with(p) || bare == p.trim_end_matches('/'))
        {
            err(format!(
                "route {i} publishes the site at {h}{}: on the console's name `console_path` \
                 `{p}` is the console's page",
                r.path
            ));
        }
    }
    let Some(p) = page else {
        return out;
    };
    if !settings.serves_console_page() {
        err("`console_path` names the console's page: the settings serve none (`console =              true`)"
            .into());
    }
    if let Some(why) = console_path_syntax(p) {
        err(why);
    }
    if p == "/" && !hosts.is_empty() {
        err(format!(
            "`console_path` is `/` and {} serves the site: `/` only on a name that serves \
             none; /_pigeon/ keeps the console beside the site",
            hosts.join(", ")
        ));
    }
    out
}

/// Script origins whose scripts report to another origin: a `connect-src` on a console host
/// may list the second when `console_host_scripts` names the first (and lists nothing else
/// beside them).
pub const SCRIPT_CONNECTS: &[(&str, &str)] = &[(
    "https://static.cloudflareinsights.com",
    "https://cloudflareinsights.com",
)];

/// Whether `s` is `https://` and a host alone.
fn is_origin(s: &str) -> bool {
    s.strip_prefix("https://").is_some_and(|h| {
        !h.is_empty()
            && h.contains('.')
            && h.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
    })
}

/// The `csp`'s directives, by lowercase name, each with its sources.
fn csp_directives(csp: &str) -> Vec<(String, Vec<&str>)> {
    csp.split(';')
        .filter_map(|d| {
            let mut words = d.split_whitespace();
            let name = words.next()?.to_ascii_lowercase();
            Some((name, words.collect()))
        })
        .collect()
}

/// What is wrong on a console host ([`console_hosts`]), where a script the site loads runs on
/// the console's origin, with its session: the settings' `csp` may list in `script-src` (and
/// `script-src-elem`, `script-src-attr`, and `default-src` where it stands for them) only
/// `'self'`, `'none'` and the origins `console_host_scripts` names, and in `connect-src` the
/// same and each named script's reporting origin ([`SCRIPT_CONNECTS`]). Each named origin is
/// noted. `console_host_scripts` holds `https://` and a host alone.
pub fn console_host_problems(record: &Record, settings: &HostSettings) -> Problems {
    console_host_csp_problems(record, settings, &[])
}

/// [`console_host_problems`], with the outside origins the site itself loads (`site_origins`,
/// as its build config names them): on a console host each must be one `console_host_scripts`
/// names, or a named script's reporting origin ([`SCRIPT_CONNECTS`]).
pub fn console_host_csp_problems(
    record: &Record,
    settings: &HostSettings,
    site_origins: &[&str],
) -> Problems {
    let mut out = Problems::new();
    let scripts = &settings.console_host_scripts;
    for o in scripts {
        if !is_origin(o) {
            out.push(Problem::error(
                codes::CONSOLE_HOST,
                format!("`console_host_scripts` names `{o}`: https:// and a lowercase host only"),
            ));
        }
    }
    let hosts = console_hosts(record, settings);
    if hosts.is_empty() {
        if !scripts.is_empty() {
            out.push(Problem::note(
                codes::CONSOLE_HOST,
                "`console_host_scripts` names script origins, and no console name serves the \
                 site: they are not needed",
            ));
        }
        return out;
    }
    let on = hosts.join(", ");
    for o in scripts {
        out.push(Problem::note(
            codes::CONSOLE_HOST,
            format!(
                "{o} shares the console's origin on {on}: a script it serves runs with the \
                 owner's session there"
            ),
        ));
    }
    let script_ok = |src: &str| scripts.iter().any(|o| o == src);
    let connect_ok = |src: &str| {
        script_ok(src)
            || SCRIPT_CONNECTS
                .iter()
                .any(|(s, c)| *c == src && script_ok(s))
    };
    for o in site_origins {
        let o = o.trim_end_matches('/');
        if !connect_ok(o) {
            out.push(Problem::error(
                codes::CONSOLE_HOST,
                format!(
                    "the site loads {o}, and shares the console's origin on {on}: \
                     `console_host_scripts` names it, or the console moves to a name of its own"
                ),
            ));
        }
    }
    let directives = csp_directives(&settings.csp);
    let has = |n: &str| directives.iter().any(|(d, _)| d == n);
    for (name, sources) in &directives {
        let connect = match name.as_str() {
            "script-src" | "script-src-elem" | "script-src-attr" => false,
            "connect-src" => true,
            "default-src" if !has("script-src") => false,
            "default-src" if !has("connect-src") => true,
            _ => continue,
        };
        // `default-src` standing for both answers to the stricter, the scripts'.
        for src in sources {
            let src = src.trim_end_matches('/');
            let ok = matches!(src, "'self'" | "'none'")
                || if connect {
                    connect_ok(src)
                } else {
                    script_ok(src)
                };
            if !ok {
                out.push(Problem::error(
                    codes::CONSOLE_HOST,
                    format!(
                        "`csp` {name} lists {src}, and the site shares the console's origin on \
                         {on}: only 'self' and the origins `console_host_scripts` names (or \
                         serve the console on a name of its own)"
                    ),
                ));
            }
        }
    }
    out
}

/// What is wrong with `[[moved]]`: `from` is the space's own lease's host or a host in one of
/// its own zones (never a name it borrows, one it lends to another space, or the console's
/// name), each once; `to` is `https://` and a host alone, the console's name or one of the
/// record's `[[zone]]` names, and not `from`.
pub fn moved_problems(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    let console = console_name(record, settings);
    let in_zones = |h: &str| {
        record
            .zones
            .iter()
            .any(|z| pigeon_spaces::record::in_zone(h, &z.name))
    };
    let own_lease: Vec<String> = record
        .lend
        .iter()
        .filter(|l| l.own_lease(&record.id))
        .filter_map(|l| record.lent_host(l))
        .collect();
    let lent: Vec<String> = record
        .lend
        .iter()
        .filter(|l| !l.own_lease(&record.id))
        .filter_map(|l| record.lent_host(l))
        .collect();
    let mut seen: Vec<String> = Vec::new();
    for (i, m) in settings.moved.iter().enumerate() {
        let mut err = |m: String| {
            out.push(Problem::error(codes::MOVED, m).at_path(format!("moved.{i}")));
        };
        let from = m.from.trim_end_matches('.').to_ascii_lowercase();
        if record
            .borrow
            .iter()
            .any(|b| b.name.eq_ignore_ascii_case(&from))
        {
            err(format!(
                "`from` {from} is a name the space borrows: its lender answers it"
            ));
        } else if lent.contains(&from) {
            err(format!("`from` {from} is lent to another space"));
        } else if !own_lease.contains(&from) && !in_zones(&from) {
            err(format!(
                "`from` {from} is not one of the space's names: its own lease's, or a host in \
                 one of its zones"
            ));
        }
        if console.as_deref() == Some(from.as_str()) {
            err(format!(
                "`from` {from} is the console's name: it cannot move away from itself"
            ));
        }
        if seen.contains(&from) {
            err(format!("`from` {from} is moved twice"));
        }
        seen.push(from.clone());
        match m.to_host() {
            None => err(format!(
                "`to` `{}` is https:// and a host only: the path and query asked for are kept",
                m.to
            )),
            Some(to) if to == from => err(format!("{from} moves to itself")),
            Some(to)
                if console.as_deref() != Some(to.as_str())
                    && !record
                        .zones
                        .iter()
                        .any(|z| z.name.eq_ignore_ascii_case(&to)) =>
            {
                err(format!(
                    "`to` {to} is neither the console's name nor one of the space's zones"
                ))
            }
            Some(_) => {}
        }
    }
    out
}

/// What is wrong between the record's `[[lend]]` rows and the settings' `[lend]`: a lent name
/// without an origin, an origin that is not `https://` and a host alone, an entry for no lent
/// name (a note), and a copy of a lease's mail to the lease's own name (it would come back to
/// the lease, copied again each time).
pub fn lend_problems(record: &Record, settings: &HostSettings) -> Problems {
    let mut out = Problems::new();
    if !record.lend.is_empty() && (settings.leases.is_none() || settings.lend_key.is_none()) {
        out.push(Problem::error(
            codes::LEND,
            "the record lends names: the settings need [leases] and [lend_key]",
        ));
    }
    // The space's own lease is served in its own Worker: no origin to forward to.
    for (i, l) in record.lend.iter().enumerate() {
        if l.own_lease(&record.id) {
            continue;
        }
        let zone = l
            .zone
            .as_deref()
            .or(record.primary_zone())
            .unwrap_or_default();
        match settings.lease_host(&l.name, zone) {
            None => out.push(
                Problem::error(
                    codes::LEND,
                    format!(
                        "`{}` is lent, and the settings have no [lend.\"{}\"] origin",
                        l.name, l.name
                    ),
                )
                .at_path(format!("lend.{i}")),
            ),
            Some(h) => {
                let rest = h.origin.strip_prefix("https://").unwrap_or_default();
                let rest = rest.trim_end_matches('/');
                if rest.is_empty() || rest.contains(['/', '?', '#', '@']) {
                    out.push(Problem::error(
                        codes::LEND,
                        format!(
                            "[lend.\"{}\"] origin must be https:// and a host only",
                            l.name
                        ),
                    ));
                }
                let copy_domain = h
                    .forward_to
                    .as_deref()
                    .and_then(|f| f.trim().rsplit_once('@'))
                    .map(|(_, d)| d.trim_end_matches('.').to_ascii_lowercase());
                if let (Some(d), Some(host)) = (copy_domain, record.lent_host(l))
                    && (d == host || d.ends_with(&format!(".{host}")))
                {
                    out.push(Problem::error(
                        codes::LEND,
                        format!(
                            "[lend.\"{}\"] forward_to is an address of {host}, the lease's own \
                             name: its copy would come back to it",
                            l.name
                        ),
                    ));
                }
            }
        }
    }
    for name in settings.lend.keys() {
        let lent = |l: &pigeon_spaces::Lend| {
            l.name == *name
                || record
                    .lent_host(l)
                    .is_some_and(|h| h.eq_ignore_ascii_case(name))
        };
        if !record.lend.iter().any(lent) {
            out.push(Problem::note(
                codes::LEND,
                format!(
                    "[lend.\"{name}\"] in the settings lends nothing: the record has no such \
                     [[lend]]"
                ),
            ));
        }
    }
    out
}

/// What was read before a plan: the account in `spaces.plan`'s shape and the host's own
/// objects. The executor keeps its last read as the snapshot a proposal is planned against.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Read {
    pub account: Account,
    #[serde(default)]
    pub ledger: Ledger,
    #[serde(default)]
    pub manifest: Option<Manifest>,
    #[serde(default)]
    pub uploads: Uploads,
    /// A lender's lease table as the Worker reads it now, if one was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leases: Option<Leases>,
    /// A lender's lending key's public half, if it was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lend_key: Option<String>,
    /// A federating host's trust key's public half, if it was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_key: Option<String>,
}

impl Read {
    /// Whether the bucket of `loc` exists now.
    pub fn has_bucket(&self, loc: &Location) -> bool {
        self.account.buckets.contains(&loc.bucket)
    }
}

#[cfg(test)]
mod tests;
