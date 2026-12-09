//! Declarations: what a capability is, in the shape `kit` defines (design.md, "Declarations,
//! the catalogue and spaces").
//!
//! Each capability crate exposes `pub fn declaration() -> Declaration` at its root, built with
//! the constructors here; its tests run [`check`] on it. A host lists the crates it carries in
//! an [`Offer`] with [`catalogue!`]; a space selects among them (`spaces/catalogue`).
//!
//! ```
//! use pigeon_kit_declare::{Approvers, Effect, Declaration, Placement, check, code, tool, write};
//! use pigeon_kit_options::{OptionSpec, mib};
//! use pigeon_kit_problem::Problems;
//! use pigeon_kit_version::Version;
//!
//! fn declaration() -> Declaration {
//!     Declaration::new("email.backfill", "Import historical mail into a space", Version::new(1, 0, 0))
//!         .depends("email", "^1")
//!         .depends("transfer", "^1")
//!         .option(OptionSpec::enumeration("mailboxes", &["all", "inbox", "chosen"]).default("all"))
//!         .option(OptionSpec::bytes("max_message").default(mib(50)).max(mib(150)))
//!         .tool(tool("runs").read().shareable().describe("The imports, newest first."))
//!         .tool(tool("start").write().describe("Start an import."))
//!         .write(write("start").effects(&[Effect::Create]).delegable(&["bytes"]).approvers(Approvers::Person))
//!         .problem(code("email.backfill.uidvalidity_changed").retry())
//!         .placement(Placement::OwnWorker | Placement::Inline)
//! }
//! let d = declaration();
//! assert_eq!(check(&d), Problems::new());
//! assert!(!d.writes[0].destructive());
//! ```
#![forbid(unsafe_code)]

use std::collections::BTreeSet;

use pigeon_kit_address::{valid_component, valid_tool};
use pigeon_kit_options::{OptionSpec, check_specs};
use pigeon_kit_problem::{Code, Problem, Problems, codes, valid_code};
use pigeon_kit_version::{Entry, Kind, Requirement, Version};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub mod names;
mod placement;

pub use names::{Names, Role, dependency_problem, names_for_path};
pub use placement::{Offer, Offered, Placement, Placements};

/// What a capability is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Declaration {
    /// Its component name, derived from its crate's path (`email.backfill`): `xtask check` holds
    /// them equal.
    pub name: String,
    /// One line for people.
    pub summary: String,
    /// The crate's version (`version!()`), so it cannot drift from `Cargo.toml`.
    pub version: Version,
    #[serde(default)]
    pub kind: Kind,
    /// Every version this build can serve at once, newest first; empty means only `version`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub serves: Vec<Version>,
    /// The components it needs, with requirements.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends: Vec<Depend>,
    /// What a person may set for a space (`kit::options`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<OptionSpec>,
    /// Its tools: reads, writes and approvals.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolSpec>,
    /// What each write changes, for approvals and policy.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<WriteSpec>,
    /// Its own problem codes, under its name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<CodeSpec>,
    /// The secrets it needs filled (console secret slots name these).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<SecretSpec>,
    /// Event patterns it wants: objects whose every key equals the event's (the wire's
    /// `wants`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<Value>,
    /// Where it may run.
    #[serde(default)]
    pub placement: Placements,
    /// For a machine: the host effects it may ask for, and how long a snapshot may idle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineSpec>,
    /// Its footprint, as the architecture page reads it; null when none.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub architecture: Value,
    /// Its changelog, newest first (its `CHANGELOG.toml`), when the host shows it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changelog: Vec<Entry>,
}

impl Declaration {
    /// A capability named `name` at `version`, with nothing else declared.
    pub fn new(name: impl Into<String>, summary: impl Into<String>, version: Version) -> Self {
        Declaration {
            name: name.into(),
            summary: summary.into(),
            version,
            kind: Kind::Capability,
            serves: Vec::new(),
            depends: Vec::new(),
            options: Vec::new(),
            tools: Vec::new(),
            writes: Vec::new(),
            problems: Vec::new(),
            secrets: Vec::new(),
            events: Vec::new(),
            placement: Placements::default(),
            machine: None,
            architecture: Value::Null,
            changelog: Vec::new(),
        }
    }

    pub fn kind(mut self, kind: Kind) -> Self {
        self.kind = kind;
        self
    }

    /// Every version served at once, newest first.
    pub fn serves(mut self, versions: &[Version]) -> Self {
        self.serves = versions.to_vec();
        self
    }

    /// Needs component `name` at `requirement` (Cargo's grammar; [`check`] parses it).
    pub fn depends(mut self, name: impl Into<String>, requirement: impl Into<String>) -> Self {
        self.depends.push(Depend {
            name: name.into(),
            requirement: requirement.into(),
        });
        self
    }

    pub fn option(mut self, spec: OptionSpec) -> Self {
        self.options.push(spec);
        self
    }

    pub fn tool(mut self, tool: ToolSpec) -> Self {
        self.tools.push(tool);
        self
    }

    pub fn write(mut self, write: WriteSpec) -> Self {
        self.writes.push(write);
        self
    }

    pub fn problem(mut self, code: CodeSpec) -> Self {
        self.problems.push(code);
        self
    }

    pub fn secret(mut self, secret: SecretSpec) -> Self {
        self.secrets.push(secret);
        self
    }

    pub fn event(mut self, pattern: Value) -> Self {
        self.events.push(pattern);
        self
    }

    pub fn placement(mut self, placements: impl Into<Placements>) -> Self {
        self.placement = placements.into();
        self
    }

    pub fn machine(mut self, machine: MachineSpec) -> Self {
        self.machine = Some(machine);
        self
    }

    pub fn architecture(mut self, footprint: Value) -> Self {
        self.architecture = footprint;
        self
    }

    pub fn changelog(mut self, entries: Vec<Entry>) -> Self {
        self.changelog = entries;
        self
    }

    /// The tool named `name`.
    pub fn find_tool(&self, name: &str) -> Option<&ToolSpec> {
        self.tools.iter().find(|t| t.name == name)
    }

    /// The write named `name`.
    pub fn find_write(&self, name: &str) -> Option<&WriteSpec> {
        self.writes.iter().find(|w| w.name == name)
    }

    /// The tool a full name (`email.backfill.runs`) names, if it is one of this capability's.
    pub fn find_full_tool(&self, full: &str) -> Option<&ToolSpec> {
        full.strip_prefix(&self.name)
            .and_then(|rest| rest.strip_prefix('.'))
            .and_then(|t| self.find_tool(t))
    }

    /// Every version served, newest first.
    pub fn served(&self) -> Vec<Version> {
        if self.serves.is_empty() {
            vec![self.version]
        } else {
            let mut v = self.serves.clone();
            v.sort_by(|a, b| b.cmp(a));
            v.dedup();
            v
        }
    }
}

/// A component it needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Depend {
    pub name: String,
    /// Cargo's grammar, as text: `^1`, `~1.2`.
    pub requirement: String,
}

impl Depend {
    /// The requirement, parsed.
    pub fn parsed(&self) -> Result<Requirement, Problems> {
        Requirement::parse(&self.requirement)
    }
}

/// What a tool may do.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    /// Reads only. A read tool that writes when given extra arguments must be declared `write`.
    #[default]
    Read,
    /// Changes something: proposed as a subject, approved, run once by the host's executor.
    Write,
    /// Answers an approval.
    Approve,
}

/// A tool.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    /// Its name within the capability: lowercase letters, digits, `_`, `-`; no `.`.
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// The JSON Schema of its arguments.
    #[serde(default = "object_schema", rename = "inputSchema")]
    pub input_schema: Value,
    #[serde(default)]
    pub access: Access,
    /// A peer space's callers may be granted it (`share`). Only reads are shareable.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shareable: bool,
    /// It may be called with no caller (a check that carries the credential it asks about).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub callerless: bool,
}

fn object_schema() -> Value {
    json!({ "type": "object" })
}

/// A read tool named `name`, taking any object; set its access and schema with the methods.
pub fn tool(name: impl Into<String>) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: String::new(),
        input_schema: object_schema(),
        access: Access::Read,
        shareable: false,
        callerless: false,
    }
}

impl ToolSpec {
    pub fn read(mut self) -> Self {
        self.access = Access::Read;
        self
    }
    pub fn write(mut self) -> Self {
        self.access = Access::Write;
        self
    }
    pub fn approve(mut self) -> Self {
        self.access = Access::Approve;
        self
    }
    pub fn shareable(mut self) -> Self {
        self.shareable = true;
        self
    }
    pub fn callerless(mut self) -> Self {
        self.callerless = true;
        self
    }
    pub fn describe(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }
    /// The JSON Schema of its arguments.
    pub fn input(mut self, schema: Value) -> Self {
        self.input_schema = schema;
        self
    }
}

/// What a write does to what it touches. A plan is judged by its computed steps, not its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Makes something new.
    Create,
    /// Changes something; the previous value is kept, so it can be undone.
    Update,
    /// Replaces something without keeping it.
    Overwrite,
    /// Removes something (a tombstone may remain).
    Delete,
    /// Removes something for good, or shortens retention.
    Purge,
    /// Takes away access, keys or members.
    Revoke,
    /// Publishes, or shares with a peer.
    Expose,
    /// Costs money.
    Spend,
}

impl Effect {
    /// Every effect, in order.
    pub const ALL: [Effect; 8] = [
        Effect::Create,
        Effect::Update,
        Effect::Overwrite,
        Effect::Delete,
        Effect::Purge,
        Effect::Revoke,
        Effect::Expose,
        Effect::Spend,
    ];

    /// Whether it is destructive: `Overwrite`, `Delete`, `Purge`, `Revoke`. A delegate never
    /// approves these (the floor, in `approvals/core`).
    pub fn is_destructive(&self) -> bool {
        matches!(
            self,
            Effect::Overwrite | Effect::Delete | Effect::Purge | Effect::Revoke
        )
    }

    /// Whether what it does can be reversed by an ordinary proposal: `Create` and `Update`
    /// (the previous value is kept). `Spend` and `Expose` cannot be taken back.
    pub fn is_reversible(&self) -> bool {
        matches!(self, Effect::Create | Effect::Update)
    }

    /// Its name on the wire and in policy files: `create`, `delete`, …
    pub fn name(&self) -> &'static str {
        match self {
            Effect::Create => "create",
            Effect::Update => "update",
            Effect::Overwrite => "overwrite",
            Effect::Delete => "delete",
            Effect::Purge => "purge",
            Effect::Revoke => "revoke",
            Effect::Expose => "expose",
            Effect::Spend => "spend",
        }
    }

    /// The effect named `name` (see [`Effect::name`]).
    pub fn parse(name: &str) -> Option<Effect> {
        Effect::ALL.into_iter().find(|e| e.name() == name)
    }
}

/// Who must approve a write.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Approvers {
    /// The person (a delegate may stand in under a grant, above the floor).
    #[default]
    Person,
    /// The person and a delegate, both (a `ci/` landing).
    PersonAndDelegate,
    /// The owners of both spaces (federation's `share` and `accept`, a lease).
    BothSpaces,
}

/// What a write changes, for approvals and policy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WriteSpec {
    /// The write tool it describes (a tool of the same name with `write` access).
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    /// The JSON Schema of the change a subject carries.
    #[serde(default = "object_schema")]
    pub change_schema: Value,
    /// What it does. [`WriteSpec::destructive`] is derived from these.
    pub effects: Vec<Effect>,
    /// Dotted paths in the change that are secret: never shown, logged, put in a problem's data
    /// or in a snapshot, and never delegable.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sensitive: Vec<String>,
    /// Fields of the change a delegation grant may bound (`bytes`, `cost_usd`, `until`). Empty:
    /// not delegable.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delegable: Vec<String>,
    #[serde(default)]
    pub approvers: Approvers,
    /// It changes who may do what: the policy, delegation grants, identity, membership,
    /// passkeys, or trust between spaces. Never delegable, whatever its effects.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trust: bool,
    /// Its effects are an upper bound: each subject's change lists the effects of the steps it
    /// computed (`effects`, or each of `steps[].effects`), each among the declared, and is
    /// judged by those (a plan with no delete step is not destructive). Without it, a subject
    /// is judged by the declared effects.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub computed: bool,
}

/// A write named `name`, creating, approved by the person; set the rest with the methods.
pub fn write(name: impl Into<String>) -> WriteSpec {
    WriteSpec {
        name: name.into(),
        summary: String::new(),
        change_schema: object_schema(),
        effects: Vec::new(),
        sensitive: Vec::new(),
        delegable: Vec::new(),
        approvers: Approvers::Person,
        trust: false,
        computed: false,
    }
}

impl WriteSpec {
    pub fn summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = summary.into();
        self
    }
    /// The JSON Schema of the change.
    pub fn change(mut self, schema: Value) -> Self {
        self.change_schema = schema;
        self
    }
    pub fn effects(mut self, effects: &[Effect]) -> Self {
        self.effects = effects.to_vec();
        self
    }
    pub fn sensitive(mut self, paths: &[&str]) -> Self {
        self.sensitive = paths.iter().map(|p| (*p).to_owned()).collect();
        self
    }
    pub fn delegable(mut self, fields: &[&str]) -> Self {
        self.delegable = fields.iter().map(|p| (*p).to_owned()).collect();
        self
    }
    pub fn approvers(mut self, approvers: Approvers) -> Self {
        self.approvers = approvers;
        self
    }
    /// It changes who may do what (see [`WriteSpec::trust`]).
    pub fn trust(mut self) -> Self {
        self.trust = true;
        self
    }
    /// Its subjects list their computed effects (see [`WriteSpec::computed`]).
    pub fn computed(mut self) -> Self {
        self.computed = true;
        self
    }

    /// Whether any declared effect is destructive (for a computed write: whether it may be).
    pub fn destructive(&self) -> bool {
        self.effects.iter().any(Effect::is_destructive)
    }

    /// Whether a grant may approve any subject of it at all: some field delegable, nothing
    /// sensitive, not a trust change, the person the only approver, and not destructive
    /// (unless computed, when each subject is judged by its own steps). The floor in
    /// `approvals/core` decides each subject.
    pub fn delegable_at_all(&self) -> bool {
        !self.delegable.is_empty()
            && (self.computed || !self.destructive())
            && self.sensitive.is_empty()
            && !self.trust
            && self.approvers == Approvers::Person
    }
}

/// The kind of next step a problem code suggests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NextKind {
    Retry,
    Propose,
    Command,
    AskPerson,
}

/// A problem code a capability declares, under its own name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodeSpec {
    pub code: Code,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<NextKind>,
}

/// A problem code (`email.backfill.uidvalidity_changed`); set the rest with the methods.
pub fn code(code: impl Into<Code>) -> CodeSpec {
    CodeSpec {
        code: code.into(),
        summary: String::new(),
        next: None,
    }
}

impl CodeSpec {
    pub fn summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = summary.into();
        self
    }
    pub fn next(mut self, next: NextKind) -> Self {
        self.next = Some(next);
        self
    }
    pub fn retry(self) -> Self {
        self.next(NextKind::Retry)
    }
}

/// A secret a capability needs filled. Its value never crosses: the console shows its state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretSpec {
    pub name: String,
    /// What it is and where to get one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub purpose: String,
}

/// A secret named `name`.
pub fn secret(name: impl Into<String>) -> SecretSpec {
    SecretSpec {
        name: name.into(),
        purpose: String::new(),
    }
}

impl SecretSpec {
    pub fn purpose(mut self, purpose: impl Into<String>) -> Self {
        self.purpose = purpose.into();
        self
    }
}

/// What a machine asks of its host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineSpec {
    /// The kinds of effect it may ask for (`mail`, `upload`, `call`, `approve`, `checkpoint`,
    /// `sleep`, `progress`).
    #[serde(default)]
    pub effects: Vec<String>,
    /// How long a snapshot may idle before it waits for the person; none: forever.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_idle_ms: Option<u64>,
}

/// What is wrong with a declaration. `xtask check` and each capability's tests run it.
///
/// - the name is a component name, the summary is not empty, `serves` holds the version;
/// - each dependency names a component, once, not itself, with a requirement that parses;
/// - options are sound ([`check_specs`]);
/// - tools are named well and once; writes and approvals are never shareable;
/// - each write names a write tool, once, with at least one effect, each once; sensitive
///   fields are not delegable; a write no delegate ever approves (a trust change, destructive
///   and not computed, or approved by more than the person) declares no delegable fields;
///   each write tool has a write;
/// - problem codes are well formed, once, under the capability's name;
/// - secrets are named once.
pub fn check(d: &Declaration) -> Problems {
    let mut out = Problems::new();
    let err = |out: &mut Problems, code: Code, at: String, message: String| {
        out.push(Problem::error(code, message).at_path(at));
    };
    if !valid_component(&d.name) {
        err(
            &mut out,
            codes::declare::NAME,
            "name".into(),
            format!("`{}` is not a component name", d.name),
        );
    }
    if d.summary.trim().is_empty() {
        err(
            &mut out,
            codes::declare::EMPTY,
            "summary".into(),
            format!("{} has no summary", d.name),
        );
    }
    if !d.serves.is_empty() && !d.serves.contains(&d.version) {
        err(
            &mut out,
            codes::declare::SERVES,
            "serves".into(),
            format!("{} serves does not list its version {}", d.name, d.version),
        );
    }
    let mut names = BTreeSet::new();
    for (i, dep) in d.depends.iter().enumerate() {
        let at = format!("depends.{i}");
        if !valid_component(&dep.name) {
            err(
                &mut out,
                codes::declare::NAME,
                at.clone(),
                format!("`{}` is not a component name", dep.name),
            );
        }
        if dep.name == d.name {
            err(
                &mut out,
                codes::declare::DUPLICATE,
                at.clone(),
                format!("{} depends on itself", d.name),
            );
        }
        if !names.insert(dep.name.as_str()) {
            err(
                &mut out,
                codes::declare::DUPLICATE,
                at.clone(),
                format!("{} is a dependency twice", dep.name),
            );
        }
        if let Err(p) = dep.parsed() {
            out.extend(p.into_iter().map(|mut p| {
                p.code = codes::declare::REQUIREMENT;
                p.under(&format!("{at}.requirement"))
            }));
        }
    }
    out.extend(check_specs(&d.options));
    let mut tools = BTreeSet::new();
    for (i, t) in d.tools.iter().enumerate() {
        let at = format!("tools.{i}");
        if !valid_tool(&t.name) {
            err(
                &mut out,
                codes::declare::NAME,
                at.clone(),
                format!("`{}` is not a tool's name", t.name),
            );
        }
        if !tools.insert(t.name.as_str()) {
            err(
                &mut out,
                codes::declare::DUPLICATE,
                at.clone(),
                format!("the tool {} is declared twice", t.name),
            );
        }
        if t.shareable && t.access != Access::Read {
            err(
                &mut out,
                codes::declare::TOOL,
                at.clone(),
                format!(
                    "{} is shareable, but only reads are: a write in another space goes through that space's approvals",
                    t.name
                ),
            );
        }
        if !t.input_schema.is_object() {
            err(
                &mut out,
                codes::declare::TOOL,
                format!("{at}.inputSchema"),
                format!("{}'s input schema is not an object", t.name),
            );
        }
        if t.access == Access::Write && d.find_write(&t.name).is_none() {
            err(
                &mut out,
                codes::declare::WRITE,
                at.clone(),
                format!(
                    "{} is a write tool with no write declaring its effects",
                    t.name
                ),
            );
        }
    }
    let mut writes = BTreeSet::new();
    for (i, w) in d.writes.iter().enumerate() {
        let at = format!("writes.{i}");
        if !writes.insert(w.name.as_str()) {
            err(
                &mut out,
                codes::declare::DUPLICATE,
                at.clone(),
                format!("the write {} is declared twice", w.name),
            );
        }
        if d.find_tool(&w.name)
            .is_none_or(|t| t.access != Access::Write)
        {
            err(
                &mut out,
                codes::declare::WRITE,
                at.clone(),
                format!("{} names no write tool", w.name),
            );
        }
        if w.effects.is_empty() {
            err(
                &mut out,
                codes::declare::WRITE,
                format!("{at}.effects"),
                format!("{} declares no effects", w.name),
            );
        }
        let mut once = BTreeSet::new();
        if let Some(e) = w.effects.iter().find(|e| !once.insert(**e)) {
            err(
                &mut out,
                codes::declare::DUPLICATE,
                format!("{at}.effects"),
                format!("{} declares {} twice", w.name, e.name()),
            );
        }
        if !w.delegable.is_empty() && !w.computed {
            let never = if w.trust {
                Some("it changes who may do what")
            } else if w.destructive() {
                Some("it is destructive")
            } else if w.approvers != Approvers::Person {
                Some("more than the person approves it")
            } else {
                None
            };
            if let Some(why) = never {
                err(
                    &mut out,
                    codes::declare::WRITE,
                    format!("{at}.delegable"),
                    format!(
                        "{} declares delegable fields, but no delegate ever approves it: {why}",
                        w.name
                    ),
                );
            }
        }
        for f in &w.delegable {
            if w.sensitive.contains(f) {
                err(
                    &mut out,
                    codes::declare::WRITE,
                    format!("{at}.delegable"),
                    format!("{f} of {} is sensitive, so it cannot be delegable", w.name),
                );
            }
        }
    }
    let mut seen = BTreeSet::new();
    for (i, c) in d.problems.iter().enumerate() {
        let at = format!("problems.{i}");
        if !valid_code(c.code.as_str()) || !c.code.is_in(&d.name) {
            err(
                &mut out,
                codes::declare::CODE,
                at.clone(),
                format!("`{}` is not a code under {}", c.code, d.name),
            );
        }
        if !seen.insert(c.code.as_str()) {
            err(
                &mut out,
                codes::declare::DUPLICATE,
                at.clone(),
                format!("the code {} is declared twice", c.code),
            );
        }
    }
    let mut secrets = BTreeSet::new();
    for (i, s) in d.secrets.iter().enumerate() {
        if s.name.is_empty() || !secrets.insert(s.name.as_str()) {
            err(
                &mut out,
                codes::declare::DUPLICATE,
                format!("secrets.{i}"),
                format!("the secret `{}` is empty or declared twice", s.name),
            );
        }
    }
    if d.placement.allowed.is_empty() {
        err(
            &mut out,
            codes::declare::PLACEMENT,
            "placement".into(),
            format!("{} runs nowhere", d.name),
        );
    }
    out
}

/// [`check`], and that the name is the one the crate's path gives (`names_for_path`).
pub fn check_at_path(d: &Declaration, path: &str) -> Problems {
    let mut out = check(d);
    match names_for_path(path) {
        Ok(n) if n.component != d.name => out.push(
            Problem::error(
                codes::declare::NAME,
                format!(
                    "{} is declared as `{}`, but its path makes it `{}`",
                    n.crate_name, d.name, n.component
                ),
            )
            .at_path("name"),
        ),
        Ok(_) => {}
        Err(p) => out.extend(p),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good() -> Declaration {
        Declaration::new("buckets.import", "Import a bucket", Version::new(1, 2, 0))
            .serves(&[Version::new(1, 2, 0), Version::new(1, 1, 0)])
            .depends("buckets", "^1")
            .tool(tool("status").read().shareable())
            .tool(tool("start").write())
            .tool(tool("approve").approve())
            .write(
                write("start")
                    .effects(&[Effect::Create, Effect::Spend])
                    .sensitive(&["connection.key"])
                    .delegable(&["bytes", "cost_usd", "until"]),
            )
            .problem(code("buckets.import.listing_changed").retry())
            .secret(secret("application_key"))
            .placement(Placement::OwnWorker | Placement::Inline)
    }

    #[test]
    fn a_good_declaration() {
        let d = good();
        assert!(check(&d).is_empty(), "{}", check(&d));
        assert!(check_at_path(&d, "capabilities/buckets/import").is_empty());
        assert_eq!(
            check_at_path(&d, "capabilities/buckets/core").codes(),
            ["declare.name"]
        );
        assert_eq!(
            d.find_full_tool("buckets.import.status").unwrap().name,
            "status"
        );
        assert!(d.find_full_tool("buckets.importer.status").is_none());
        assert_eq!(d.served(), [Version::new(1, 2, 0), Version::new(1, 1, 0)]);
        assert!(
            !d.writes[0].delegable_at_all(),
            "a sensitive field keeps it with the person"
        );
    }

    #[test]
    fn effects_decide_destructive() {
        assert!(
            write("x")
                .effects(&[Effect::Update, Effect::Delete])
                .destructive()
        );
        assert!(
            !write("x")
                .effects(&[Effect::Create, Effect::Expose, Effect::Spend])
                .destructive()
        );
        assert!(
            write("x")
                .effects(&[Effect::Create])
                .delegable(&["bytes"])
                .delegable_at_all()
        );
        assert!(
            !write("x")
                .effects(&[Effect::Revoke])
                .delegable(&["bytes"])
                .delegable_at_all()
        );
    }

    #[test]
    fn trust_and_computed_writes() {
        assert!(
            !write("grant")
                .effects(&[Effect::Create])
                .delegable(&["x"])
                .trust()
                .delegable_at_all()
        );
        let plan = write("plan")
            .effects(&[Effect::Create, Effect::Delete])
            .computed()
            .delegable(&["steps"]);
        assert!(plan.destructive() && plan.delegable_at_all());
        let d = Declaration::new("spaces.plan", "Plans", Version::new(1, 0, 0))
            .tool(tool("plan").write())
            .tool(tool("grant").write())
            .write(plan)
            .write(
                write("grant")
                    .effects(&[Effect::Create, Effect::Create])
                    .trust()
                    .delegable(&["x"]),
            );
        let p = check(&d);
        let mut codes = p.codes();
        codes.sort_unstable();
        assert_eq!(codes, ["declare.duplicate", "declare.write"], "{p}");
        let wire = serde_json::to_value(write("w").effects(&[Effect::Update])).unwrap();
        assert!(wire.get("trust").is_none() && wire.get("computed").is_none());
        for e in Effect::ALL {
            assert_eq!(Effect::parse(e.name()), Some(e));
            assert_eq!(serde_json::to_value(e).unwrap(), e.name());
        }
        assert!(Effect::Update.is_reversible() && !Effect::Spend.is_reversible());
    }

    #[test]
    fn every_rule_refuses() {
        let d = Declaration::new("Bad Name", " ", Version::new(1, 0, 0))
            .serves(&[Version::new(0, 9, 0)])
            .depends("Bad Name", "^1")
            .depends("email", "latest")
            .depends("email", "^1")
            .tool(tool("w").write().shareable())
            .tool(tool("w"))
            .tool(tool("orphan").write())
            .write(write("ghost"))
            .write(
                write("w")
                    .sensitive(&["k"])
                    .delegable(&["k"])
                    .effects(&[Effect::Update]),
            )
            .problem(code("other.code"))
            .problem(code("other.code"))
            .secret(secret("s"))
            .secret(secret("s"))
            .option(OptionSpec::string("Bad"));
        let p = check(&d);
        let mut codes = p.codes();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(
            codes,
            [
                "declare.code",
                "declare.duplicate",
                "declare.empty",
                "declare.name",
                "declare.requirement",
                "declare.serves",
                "declare.tool",
                "declare.write",
                "options.spec",
            ],
            "{p}"
        );
    }

    #[test]
    fn wire_form_round_trips() {
        let d = good();
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(v["version"], "1.2.0");
        assert_eq!(v["tools"][0]["inputSchema"], json!({"type": "object"}));
        assert_eq!(v["writes"][0]["effects"], json!(["create", "spend"]));
        assert_eq!(v["placement"]["allowed"], json!(["own_worker", "inline"]));
        let back: Declaration = serde_json::from_value(v).unwrap();
        assert_eq!(back, d);
        let min: Declaration = serde_json::from_value(
            json!({"name": "x", "summary": "s", "version": "1.0.0", "later": 1}),
        )
        .unwrap();
        assert_eq!(min.placement, Placements::default());
    }

    mod pigeon_example_a {
        use super::*;
        pub fn declaration() -> Declaration {
            Declaration::new("example.a", "A", Version::new(1, 0, 0))
        }
    }
    mod pigeon_example_a_v2 {
        use super::*;
        pub fn declaration() -> Declaration {
            Declaration::new("example.a", "A", Version::new(2, 0, 0))
                .placement(Placement::OwnWorker)
        }
    }

    #[test]
    fn the_offer() {
        let offer = catalogue![
            tests::pigeon_example_a => Placement::Inline,
            tests::pigeon_example_a_v2 => Placement::OwnWorker,
        ];
        assert!(offer.check().is_empty(), "{}", offer.check());
        assert_eq!(
            offer.find("example.a")[0].declaration.version,
            Version::new(2, 0, 0)
        );
        let twice = catalogue![
            tests::pigeon_example_a => Placement::Inline,
            tests::pigeon_example_a => Placement::Inline | Placement::OwnWorker,
        ];
        let found = twice.check();
        let mut codes = found.codes();
        codes.sort_unstable();
        assert_eq!(codes, ["declare.offer", "declare.placement"]);
        let remote = Offer::default().with_remote(
            "example-worker",
            &["/sites/"],
            vec![pigeon_example_a::declaration()],
        );
        assert!(remote.check().is_empty());
        assert_eq!(remote.entries[0].placements.allowed[0].kind(), "remote");
    }
}
