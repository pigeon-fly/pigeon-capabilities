//! A space's record: what it runs, where, and whom it trusts (design.md, "Declarations, the
//! catalogue and spaces", "Federation: every call names a space", "Zones and routes", "Names",
//! "The console, per space"; mapping.md, `instances`: the record).
//!
//! - [`record`]: the shape. Generic `capabilities` (each with its `pin`, `placement` and
//!   `options`), `[[zone]]`, `[[site]]`, `[[route]]`, `[[access]]`, `[[share]]` and
//!   `[[accept]]`, `[[lend]]` and `[[borrow]]`; the console is `capabilities."web.console"`.
//! - [`trust`]: `[[trust]]`, the other platforms the home space trusts.
//! - [`parse`] and [`to_toml`]: the record as a person writes it.
//! - [`check`]: every problem with a record, alone and against the other spaces'.
//! - [`meaning`]: its digest over meaning, and its diff.
//! - [`migrate`]: today's stored instance records to this form, once, approved as one bundle.
//!
//! ```
//! let record = pigeon_spaces::parse(r#"
//! id = "tenant-a"
//! title = "Tenant A"
//! account = { kind = "linked" }
//!
//! [[zone]]
//! name = "example-b.test"
//! primary = true
//! "#).unwrap();
//! assert_eq!(record.primary_zone(), Some("example-b.test"));
//! assert!(pigeon_spaces::digest(&record).unwrap().to_string().starts_with("v1:"));
//! ```
#![forbid(unsafe_code)]

pub mod check;
pub mod host;
pub mod meaning;
pub mod migrate;
pub mod record;
pub mod trust;

use pigeon_kit::declare::{Approvers, Effect, code};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Address, Declaration, Env, Problem, Problems, Pure, Subject, tool, write};
use serde::Deserialize;
use serde_json::{Value, json};

pub use check::{Rules, change_problems, console, validate};
pub use meaning::{Change, diff, digest, federation_changed, leases_changed};
pub use migrate::{Context, Migration, migrate, migrate_all, proposal};
pub use record::{
    Accept, AccessRule, Account, Borrow, Face, Lend, Mount, Place, Record, Redirect, Repo, Route,
    Selection, Share, Site, Who, Zone, placeholder,
};
pub use trust::{Trust, TrustKey, trust_changed, trust_peers};

/// The component's name.
pub const NAME: &str = "spaces";

/// This crate's problem codes.
pub mod codes {
    use pigeon_kit::Code;

    /// The record does not parse.
    pub const PARSE: Code = Code::new("spaces.parse");
    /// The id is not a space id.
    pub const ID: Code = Code::new("spaces.id");
    /// The title is empty, too long or holds control characters.
    pub const TITLE: Code = Code::new("spaces.title");
    /// The account is not well formed, or its kind would change.
    pub const ACCOUNT: Code = Code::new("spaces.account");
    /// A second space would run in the platform's own account.
    pub const HOME_TWICE: Code = Code::new("spaces.home_twice");
    /// A zone is not a DNS name, is listed twice, is the platform's, or the primary is not one.
    pub const ZONE: Code = Code::new("spaces.zone");
    /// The repository is not well formed.
    pub const REPO: Code = Code::new("spaces.repo");
    /// The platform's host is named where it may not be.
    pub const PLATFORM: Code = Code::new("spaces.platform");
    /// The Worker is missing, misnamed or the platform's.
    pub const WORKER: Code = Code::new("spaces.worker");
    /// A Worker, bucket, host or name is already another space's.
    pub const TAKEN: Code = Code::new("spaces.taken");
    /// A capability's name or pin is not well formed.
    pub const CAPABILITY: Code = Code::new("spaces.capability");
    /// A site is not well formed.
    pub const SITE: Code = Code::new("spaces.site");
    /// A site's bucket is misnamed or shared where it may not be.
    pub const BUCKET: Code = Code::new("spaces.bucket");
    /// A route row is not well formed.
    pub const ROUTE: Code = Code::new("spaces.route");
    /// An access row is not well formed.
    pub const ACCESS: Code = Code::new("spaces.access");
    /// A share row is not well formed.
    pub const SHARE: Code = Code::new("spaces.share");
    /// An accept row is not well formed.
    pub const ACCEPT: Code = Code::new("spaces.accept");
    /// A lend row is not well formed.
    pub const LEND: Code = Code::new("spaces.lend");
    /// A borrow row is not well formed.
    pub const BORROW: Code = Code::new("spaces.borrow");
    /// A trust row is not well formed, or not the home space's.
    pub const TRUST: Code = Code::new("spaces.trust");
    /// A setting is given in both of today's layouts.
    pub const MIGRATE_BOTH: Code = Code::new("spaces.migrate.both");
    /// A stored record holds a field neither of today's layouts knows.
    pub const MIGRATE_UNKNOWN_FIELD: Code = Code::new("spaces.migrate.unknown_field");
    /// A stored record does not read.
    pub const MIGRATE_INVALID: Code = Code::new("spaces.migrate.invalid");
    /// A federation grant names a tool that was never shared.
    pub const MIGRATE_TOOL: Code = Code::new("spaces.migrate.tool");
    /// A stored record holds a setting the platform removed.
    pub const MIGRATE_OBSOLETE: Code = Code::new("spaces.migrate.obsolete");
    /// A note: something that meant nothing was left out.
    pub const MIGRATE_DROPPED: Code = Code::new("spaces.migrate.dropped");
    /// Platform subdomains need the home space's record to lend them.
    pub const MIGRATE_NO_HOME: Code = Code::new("spaces.migrate.no_home");
    /// The host settings (`.pigeon/host.toml`) do not read or do not hold.
    pub const HOST: Code = Code::new("spaces.host");

    /// Every code, with what it means.
    pub const ALL: &[(Code, &str)] = &[
        (PARSE, "The record does not parse."),
        (
            HOST,
            "The host settings (`.pigeon/host.toml`) do not read or do not hold.",
        ),
        (ID, "The id is not a space id."),
        (TITLE, "The title is not 1 to 80 printable characters."),
        (
            ACCOUNT,
            "The account is not well formed, or its kind would change.",
        ),
        (HOME_TWICE, "There is one home space."),
        (
            ZONE,
            "A zone is not well formed, or not exactly one is primary.",
        ),
        (REPO, "The repository is not well formed."),
        (PLATFORM, "Only the home space names the platform's host."),
        (WORKER, "The Worker is missing, misnamed or the platform's."),
        (TAKEN, "Already another space's."),
        (CAPABILITY, "A capability's name or pin is not well formed."),
        (SITE, "A site is not well formed."),
        (BUCKET, "A site's bucket is misnamed or shared."),
        (ROUTE, "A route row is not well formed."),
        (ACCESS, "An access row is not well formed."),
        (SHARE, "A share row is not well formed."),
        (ACCEPT, "An accept row is not well formed."),
        (LEND, "A lend row is not well formed."),
        (BORROW, "A borrow row is not well formed."),
        (
            TRUST,
            "A trust row is not well formed, or not the home space's.",
        ),
        (MIGRATE_BOTH, "A setting is given in both layouts."),
        (
            MIGRATE_UNKNOWN_FIELD,
            "A stored field neither layout knows.",
        ),
        (MIGRATE_INVALID, "A stored record does not read."),
        (MIGRATE_TOOL, "A grant names a tool never shared."),
        (MIGRATE_OBSOLETE, "A setting the platform removed."),
        (MIGRATE_DROPPED, "Left out: it meant nothing."),
        (
            MIGRATE_NO_HOME,
            "The home space's record is needed to lend its subdomains.",
        ),
    ];
}

/// Reads a record from TOML, as a person writes it. Problems are `spaces.parse`, at the line.
pub fn parse(text: &str) -> Result<Record, Problems> {
    parse_file("record.toml", text)
}

/// [`parse`], naming the file in problems.
pub fn parse_file(file: &str, text: &str) -> Result<Record, Problems> {
    toml::from_str(text).map_err(|e| {
        let (line, col) = e.span().map(|s| line_col(text, s.start)).unwrap_or((0, 0));
        Problems::one(
            Problem::error(
                codes::PARSE,
                format!("{file} is not a space's record: {}", e.message()),
            )
            .at_file(file, line, col),
        )
    })
}

fn line_col(text: &str, offset: usize) -> (u32, u32) {
    let before = text.get(..offset).unwrap_or(text);
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (
        u32::try_from(line).unwrap_or(u32::MAX),
        u32::try_from(col).unwrap_or(u32::MAX),
    )
}

/// Writes a record as TOML. A null in a capability's options has no TOML form: `spaces.parse`.
pub fn to_toml(record: &Record) -> Result<String, Problems> {
    toml::to_string(record).map_err(|e| {
        Problems::one(Problem::error(
            codes::PARSE,
            format!("the record has no TOML form: {e}"),
        ))
    })
}

/// The write a change from `current` to `next` is: `share` when it changes what the space
/// shares or accepts, `lease` when it changes what it lends or borrows, `trust` when it
/// changes which platforms it trusts (all three are two-party), else `set`. A change of both is proposed as both.
pub fn writes_for(current: Option<&Record>, next: &Record) -> Vec<&'static str> {
    let mut out = Vec::new();
    if federation_changed(current, next) {
        out.push("share");
    }
    if leases_changed(current, next) {
        out.push("lease");
    }
    if trust_changed(current, next) {
        out.push("trust");
    }
    if out.is_empty() {
        out.push("set");
    }
    out
}

/// The subjects that propose `next` in place of `current`: one per write ([`writes_for`]),
/// addressed to `<space>:spaces.<write>`, bound to the current record's digest.
pub fn propose(current: Option<&Record>, next: &Record) -> Result<Vec<Subject>, Problems> {
    let basis = match current {
        Some(c) => digest(c)?.to_string(),
        None => "none".to_owned(),
    };
    let record = meaning::meaning(next)?;
    let after = digest(next)?.to_string();
    let changes = diff(current, next)?;
    Ok(writes_for(current, next)
        .into_iter()
        .map(|w| {
            let mut change = json!({ "record": record, "after": after, "changes": changes });
            // A share and a lease are approved by both spaces' owners: the subject names the
            // other space as `peer`, as the policy reads it, when the change concerns one peer.
            // A change concerning several names none, and the policy refuses it.
            let peers = match w {
                "share" => share_peers(current, next),
                "lease" => lease_peers(current, next),
                _ => Vec::new(),
            };
            if let [peer] = peers.as_slice() {
                change["peer"] = json!(peer);
            }
            // Trusting a platform is approved by both platforms' owners: its `peer` is the
            // other platform's home space, when the change concerns one platform.
            if w == "trust"
                && let [peer] = trust_peers(current, next).as_slice()
            {
                change["peer"] = json!(peer);
            }
            Subject::new(Address::new(next.id.as_str(), NAME, w), change)
                .observed("record", basis.as_str())
        })
        .collect())
}

/// The spaces whose `[[share]]` or `[[accept]]` rows differ between `current` and `next`.
pub fn share_peers(current: Option<&Record>, next: &Record) -> Vec<String> {
    let empty = Record::new(next.id.as_str(), "", Account::Home);
    let current = current.unwrap_or(&empty);
    let mut out = std::collections::BTreeSet::new();
    for s in current.share.iter().filter(|s| !next.share.contains(s)) {
        out.insert(s.peer.clone());
    }
    for s in next.share.iter().filter(|s| !current.share.contains(s)) {
        out.insert(s.peer.clone());
    }
    for a in current.accept.iter().filter(|a| !next.accept.contains(a)) {
        out.insert(a.peer.clone());
    }
    for a in next.accept.iter().filter(|a| !current.accept.contains(a)) {
        out.insert(a.peer.clone());
    }
    out.into_iter().collect()
}

/// The spaces whose `[[lend]]` or `[[borrow]]` rows differ between `current` and `next`.
pub fn lease_peers(current: Option<&Record>, next: &Record) -> Vec<String> {
    let empty = Record::new(next.id.as_str(), "", Account::Home);
    let current = current.unwrap_or(&empty);
    let mut out = std::collections::BTreeSet::new();
    for l in current.lend.iter().filter(|l| !next.lend.contains(l)) {
        out.insert(l.to.clone());
    }
    for l in next.lend.iter().filter(|l| !current.lend.contains(l)) {
        out.insert(l.to.clone());
    }
    for b in current.borrow.iter().filter(|b| !next.borrow.contains(b)) {
        out.insert(b.from.clone());
    }
    for b in next.borrow.iter().filter(|b| !current.borrow.contains(b)) {
        out.insert(b.from.clone());
    }
    out.into_iter().collect()
}

/// What `spaces` is: its tools, writes and problems.
pub fn declaration() -> Declaration {
    let record = json!({"type": "object"});
    let mut d = Declaration::new(
        NAME,
        "A space's record: what it runs, where, and whom it trusts",
        pigeon_kit::version!(),
    )
    .tool(
        tool("parse")
            .read()
            .describe("Read a record from TOML; answers it as JSON with its digest.")
            .input(json!({"type": "object", "required": ["toml"], "properties": {"toml": {"type": "string"}}})),
    )
    .tool(
        tool("validate")
            .read()
            .describe("Every problem with a record, alone and against the other spaces' records.")
            .input(json!({"type": "object", "required": ["record"], "properties": {
                "record": record, "current": record, "others": {"type": "array"}, "rules": {"type": "object"}
            }})),
    )
    .tool(
        tool("digest")
            .read()
            .describe("A record's digest, over its meaning.")
            .input(json!({"type": "object", "required": ["record"], "properties": {"record": record}})),
    )
    .tool(
        tool("diff")
            .read()
            .describe("What changes between two records, value by value.")
            .input(json!({"type": "object", "required": ["to"], "properties": {"from": record, "to": record}})),
    )
    .tool(
        tool("migration")
            .read()
            .describe("Today's stored instance records in the new form, and what could not move.")
            .input(json!({"type": "object", "required": ["stored", "context"], "properties": {
                "stored": {"type": "array"}, "context": {"type": "object"}
            }})),
    );
    for (name, summary, effects, approvers) in [
        (
            "set",
            "Change a space's record",
            &[Effect::Update][..],
            Approvers::Person,
        ),
        (
            "share",
            "Change what a space shares with or accepts from a peer",
            &[Effect::Update, Effect::Expose][..],
            Approvers::BothSpaces,
        ),
        (
            "lease",
            "Lend a name to a space, or borrow one",
            &[Effect::Update, Effect::Expose][..],
            Approvers::BothSpaces,
        ),
        (
            "trust",
            "Trust another platform, change how, or stop",
            &[Effect::Update, Effect::Expose][..],
            Approvers::BothSpaces,
        ),
        (
            "migrate",
            "Write today's stored records in the new form, once",
            &[Effect::Update][..],
            Approvers::Person,
        ),
    ] {
        let mut w = write(name)
            .summary(summary)
            .effects(effects)
            .approvers(approvers);
        // Trusting another platform changes who may call in: never delegable.
        if name == "trust" {
            w = w.trust();
        }
        d = d.tool(tool(name).write().describe(summary)).write(w);
    }
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `spaces` as a pure capability: its reads answer, and its writes answer the subjects a host
/// proposes for approval.
pub struct Spaces;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ValidateArgs {
    record: Record,
    #[serde(default)]
    current: Option<Record>,
    #[serde(default)]
    others: Vec<Record>,
    #[serde(default)]
    rules: Rules,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiffArgs {
    #[serde(default)]
    from: Option<Record>,
    to: Record,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    id: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MigrationArgs {
    stored: Vec<Stored>,
    context: Context,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetArgs {
    #[serde(default)]
    current: Option<Record>,
    next: Record,
    #[serde(default)]
    others: Vec<Record>,
    #[serde(default)]
    rules: Rules,
}

fn checked(
    record: &Record,
    current: Option<&Record>,
    others: &[Record],
    rules: &Rules,
) -> Problems {
    let mut out = validate(record, others, rules);
    out.extend(change_problems(current, record));
    out
}

fn migration(input: &Value) -> Result<Migration, Problems> {
    let a: MigrationArgs = args(input)?;
    let stored: Vec<(String, String)> = a.stored.into_iter().map(|s| (s.id, s.text)).collect();
    Ok(migrate_all(&stored, &a.context))
}

impl Pure for Spaces {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "parse" => {
                let text: String = args(&input["toml"])?;
                let record = parse(&text)?;
                output(&json!({"record": record, "digest": digest(&record)?}))
            }
            "validate" => {
                let a: ValidateArgs = args(input)?;
                let found = checked(&a.record, a.current.as_ref(), &a.others, &a.rules);
                if found.has_errors() {
                    return Err(found);
                }
                output(&json!({"valid": true, "digest": digest(&a.record)?, "problems": found}))
            }
            "digest" => {
                let record: Record = args(&input["record"])?;
                output(&json!({"digest": digest(&record)?}))
            }
            "diff" => {
                let a: DiffArgs = args(input)?;
                output(&json!({"changes": diff(a.from.as_ref(), &a.to)?}))
            }
            "migration" => {
                let m = migration(input)?;
                let bundle = proposal(&m)?;
                output(&json!({
                    "done": m.done,
                    "unchanged": m.unchanged,
                    "failed": m.failed,
                    "bundle": bundle.digest(),
                }))
            }
            "set" | "share" | "lease" | "trust" => {
                let a: SetArgs = args(input)?;
                checked(&a.next, a.current.as_ref(), &a.others, &a.rules).check()?;
                let subjects = propose(a.current.as_ref(), &a.next)?;
                output(&json!({"subjects": subjects}))
            }
            "migrate" => {
                let m = migration(input)?;
                if m.done.is_empty() && !m.failed.is_empty() {
                    let mut p = Problems::new();
                    for f in m.failed {
                        p.extend(f.problems.under(&f.id));
                    }
                    return Err(p);
                }
                let bundle = proposal(&m)?;
                output(&json!({
                    "subjects": bundle.0,
                    "bundle": bundle.digest(),
                    "unchanged": m.unchanged,
                    "failed": m.failed,
                }))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&super::declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn a_share_names_its_one_peer_and_never_one_of_two() {
        let current =
            super::parse("id = \"home-a\"\ntitle = \"Home A\"\naccount = { kind = \"home\" }\n")
                .unwrap();
        let mut one = current.clone();
        one.accept.push(super::Accept {
            peer: "tenant-a".into(),
            person: "person-b".into(),
            app: "*".into(),
            tools: None,
        });
        let s = super::propose(Some(&current), &one).unwrap();
        assert_eq!(s[0].to.tool, "share");
        assert_eq!(s[0].change["peer"], "tenant-a");

        let mut two = one.clone();
        two.accept.push(super::Accept {
            peer: "tenant-b".into(),
            person: "person-b".into(),
            app: "*".into(),
            tools: None,
        });
        assert_eq!(
            super::share_peers(Some(&current), &two),
            ["tenant-a", "tenant-b"]
        );
        let s = super::propose(Some(&current), &two).unwrap();
        assert!(s[0].change.get("peer").is_none());
    }
}
