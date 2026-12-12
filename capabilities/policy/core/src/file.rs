//! The policy file, `.pigeon/policy.toml`, version 2: rules over declared attributes.
//!
//! ```toml
//! version = 2
//!
//! [[rule]]
//! id = "destructive-writes"
//! when = { access = "write", destructive = true }
//! need = "person"
//! reason = "a write that deletes, overwrites or revokes waits for the person's passkey"
//!
//! [[rule]]
//! id = "gate"
//! when = { address = "git.land.*", paths = ["ci/**"] }
//! need = "delegate"
//! reason = "what the gate runs changes with the approval of the person's delegate"
//! ```
//!
//! ```toml
//! # Adds to the fixed floor: a delegate never approves what these match.
//! [[floor]]
//! id = "models-are-mine"
//! when = { address = "models.*" }
//! reason = "I decide what models run"
//! ```
//!
//! A rule has an `id` (lowercase letters, digits, `-`; unique), a `when` and optionally an
//! `except` (each a [`When`]: every key given must hold), a `decision` (`allow`, the default,
//! or `deny`), for an allow an optional `need` (`person`, `delegate`, `person+delegate`,
//! `both-spaces`), and a `reason`. The first rule whose `when` holds and whose `except` does
//! not decides; when none does, the answer is deny, "not in policy". Anything unknown refuses
//! the whole file.
//!
//! A `[[floor]]` entry (`id`, `when`, `except`, `reason`) adds to the fixed floor in
//! `approvals/core`: a delegate never approves a subject any entry matches. Entries only add;
//! nothing in the file removes the fixed floor. Ids are unique across rules and entries.

use pigeon_kit::declare::{Access, Approvers, Effect};
use pigeon_kit::problem::{Problem, Problems, codes};
use serde::{Deserialize, Serialize};

use crate::party::Need;
use crate::pattern::{AddressPattern, NamePattern, PathPattern, messages};
use crate::request::Request;

/// The file format this build reads.
pub const VERSION: u32 = 2;

/// Where problems in the file are reported.
pub const FILE: &str = ".pigeon/policy.toml";

/// The reason given when no rule matches.
pub const NO_MATCH: &str = "not in policy";

/// One value or a list of them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OneOrMany<T> {
    One(T),
    Many(Vec<T>),
}

impl<T> Default for OneOrMany<T> {
    fn default() -> Self {
        OneOrMany::Many(Vec::new())
    }
}

impl<T> OneOrMany<T> {
    pub fn into_vec(self) -> Vec<T> {
        match self {
            OneOrMany::One(t) => vec![t],
            OneOrMany::Many(v) => v,
        }
    }
}

/// What a rule matches: every key given must hold; a list holds when any of it does.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct When {
    /// `read`, `write` or `approve`: what the tool declares.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<Access>,
    /// Whether its write declares a destructive effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destructive: Option<bool>,
    /// Whether its write declares sensitive fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensitive: Option<bool>,
    /// Whether its write declares it changes who may do what.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust: Option<bool>,
    /// Any of these declared effects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    /// Who its write declares must approve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approvers: Option<Approvers>,
    /// Any of these address patterns (`buckets.hydrate.*`, `home-a:spaces.*`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub address: Vec<AddressPattern>,
    /// Any of these actor patterns (`ai-agent:*`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actor: Vec<NamePattern>,
    /// Any touched path matching any of these (`ci/**`). A request touching no path does not
    /// match.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<PathPattern>,
}

impl When {
    /// Whether every key given holds for `r`.
    pub fn holds(&self, r: &Request) -> bool {
        self.access.is_none_or(|a| a == r.access)
            && self.destructive.is_none_or(|d| d == r.destructive())
            && self.sensitive.is_none_or(|s| s == r.sensitive)
            && self.trust.is_none_or(|t| t == r.trust)
            && (self.effects.is_empty() || self.effects.iter().any(|e| r.effects.contains(e)))
            && self.approvers.is_none_or(|a| a == r.approvers)
            && (self.address.is_empty() || self.address.iter().any(|p| p.matches(&r.to)))
            && (self.actor.is_empty() || self.actor.iter().any(|p| p.matches(&r.actor)))
            && (self.paths.is_empty()
                || r.paths
                    .iter()
                    .any(|path| self.paths.iter().any(|p| p.matches(path))))
    }
}

/// What a matching rule decides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleDecision {
    #[default]
    Allow,
    Deny,
}

/// One rule, checked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    pub when: When,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub except: Option<When>,
    #[serde(default)]
    pub decision: RuleDecision,
    /// For an allow: the approvers it asks for first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need: Option<Need>,
    pub reason: String,
}

impl Rule {
    /// Whether it decides `r`.
    pub fn matches(&self, r: &Request) -> bool {
        self.when.holds(r) && !self.except.as_ref().is_some_and(|e| e.holds(r))
    }
}

/// A `[[floor]]` entry: what a delegate never approves, beyond the fixed floor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Exclusion {
    pub id: String,
    pub when: When,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub except: Option<When>,
    pub reason: String,
}

impl Exclusion {
    /// Whether it keeps `r` from a delegate.
    pub fn matches(&self, r: &Request) -> bool {
        self.when.holds(r) && !self.except.as_ref().is_some_and(|e| e.holds(r))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicy {
    #[serde(default)]
    version: Option<i64>,
    #[serde(default)]
    rule: Vec<RawRule>,
    #[serde(default)]
    floor: Vec<RawExclusion>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExclusion {
    id: String,
    #[serde(default)]
    when: RawWhen,
    #[serde(default)]
    except: Option<RawWhen>,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    id: String,
    #[serde(default)]
    when: RawWhen,
    #[serde(default)]
    except: Option<RawWhen>,
    #[serde(default)]
    decision: Option<String>,
    #[serde(default)]
    need: Option<String>,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawWhen {
    #[serde(default)]
    access: Option<String>,
    #[serde(default)]
    destructive: Option<bool>,
    #[serde(default)]
    sensitive: Option<bool>,
    #[serde(default)]
    trust: Option<bool>,
    #[serde(default)]
    effects: OneOrMany<String>,
    #[serde(default)]
    approvers: Option<String>,
    #[serde(default)]
    address: OneOrMany<String>,
    #[serde(default)]
    actor: OneOrMany<String>,
    #[serde(default)]
    paths: OneOrMany<String>,
}

fn invalid(at: String, message: String) -> Problem {
    Problem::error(codes::policy::INVALID, message).at_path(at)
}

fn named<T: for<'de> Deserialize<'de>>(word: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(word.to_owned())).ok()
}

fn when_of(raw: RawWhen, at: &str, id: &str, out: &mut Problems) -> When {
    let mut w = When {
        destructive: raw.destructive,
        sensitive: raw.sensitive,
        trust: raw.trust,
        ..When::default()
    };
    if let Some(a) = raw.access {
        match named::<Access>(&a) {
            Some(a) => w.access = Some(a),
            None => out.push(invalid(
                format!("{at}.access"),
                format!("rule `{id}`: access `{a}` is not read, write or approve"),
            )),
        }
    }
    for e in raw.effects.into_vec() {
        match named::<Effect>(&e) {
            Some(e) => w.effects.push(e),
            None => out.push(invalid(
                format!("{at}.effects"),
                format!(
                    "rule `{id}`: `{e}` is not an effect (create, update, overwrite, delete, purge, revoke, expose, spend)"
                ),
            )),
        }
    }
    if let Some(a) = raw.approvers {
        match named::<Approvers>(&a) {
            Some(a) => w.approvers = Some(a),
            None => out.push(invalid(
                format!("{at}.approvers"),
                format!(
                    "rule `{id}`: approvers `{a}` is not person, person_and_delegate or both_spaces"
                ),
            )),
        }
    }
    for p in raw.address.into_vec() {
        match AddressPattern::parse(&p) {
            Ok(p) => w.address.push(p),
            Err(e) => out.push(invalid(
                format!("{at}.address"),
                format!("rule `{id}`: {}", messages(&e)),
            )),
        }
    }
    for p in raw.actor.into_vec() {
        match NamePattern::parse(&p) {
            Ok(p) => w.actor.push(p),
            Err(e) => out.push(invalid(
                format!("{at}.actor"),
                format!("rule `{id}`: {}", messages(&e)),
            )),
        }
    }
    for p in raw.paths.into_vec() {
        match PathPattern::parse(&p) {
            Ok(p) => w.paths.push(p),
            Err(e) => out.push(invalid(
                format!("{at}.paths"),
                format!("rule `{id}`: {}", messages(&e)),
            )),
        }
    }
    w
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

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Parses and checks the file's text: every problem found, each `policy.invalid`.
pub fn parse_rules(text: &str) -> Result<Vec<Rule>, Problems> {
    parse_file(text).map(|(rules, _)| rules)
}

/// Parses and checks the file's text: its rules and its `[[floor]]` entries, or every problem
/// found, each `policy.invalid`.
pub fn parse_file(text: &str) -> Result<(Vec<Rule>, Vec<Exclusion>), Problems> {
    let raw: RawPolicy = toml::from_str(text).map_err(|e| {
        let (line, col) = e.span().map(|s| line_col(text, s.start)).unwrap_or((0, 0));
        Problems::one(
            Problem::error(
                codes::policy::INVALID,
                format!("the policy does not parse: {}", e.message()),
            )
            .at_file(FILE, line, col),
        )
    })?;
    let mut out = Problems::new();
    match raw.version {
        Some(v) if v == i64::from(VERSION) => {}
        Some(v) => out.push(invalid(
            "version".into(),
            format!("`version` is {v}; this build reads version {VERSION}"),
        )),
        None => out.push(invalid(
            "version".into(),
            format!("`version` is missing; it must be {VERSION}"),
        )),
    }
    if raw.rule.is_empty() {
        out.push(invalid(
            "rule".into(),
            "there are no [[rule]] entries".into(),
        ));
    }
    let mut rules: Vec<Rule> = Vec::new();
    for (i, r) in raw.rule.into_iter().enumerate() {
        let at = format!("rule.{i}");
        let id = r.id;
        if !valid_id(&id) {
            out.push(invalid(
                format!("{at}.id"),
                format!("rule id `{id}` must be lowercase letters, digits and `-`"),
            ));
        }
        if rules.iter().any(|x| x.id == id) {
            out.push(invalid(
                format!("{at}.id"),
                format!("rule id `{id}` is used more than once"),
            ));
        }
        let decision = match r.decision.as_deref() {
            None | Some("allow") => RuleDecision::Allow,
            Some("deny") => RuleDecision::Deny,
            Some(other) => {
                out.push(invalid(
                    format!("{at}.decision"),
                    format!("rule `{id}`: decision `{other}` is not allow or deny"),
                ));
                RuleDecision::Deny
            }
        };
        let need = r.need.as_deref().and_then(|n| match named::<Need>(n) {
            Some(n) => Some(n),
            None => {
                out.push(invalid(
                    format!("{at}.need"),
                    format!(
                        "rule `{id}`: need `{n}` is not person, delegate, person+delegate or both-spaces"
                    ),
                ));
                None
            }
        });
        if need.is_some() && decision == RuleDecision::Deny {
            out.push(invalid(
                format!("{at}.need"),
                format!("rule `{id}` asks for approvers on a deny"),
            ));
        }
        if r.reason.trim().is_empty() {
            out.push(invalid(
                format!("{at}.reason"),
                format!("rule `{id}` has no reason"),
            ));
        }
        let when = when_of(r.when, &format!("{at}.when"), &id, &mut out);
        let except = r
            .except
            .map(|e| when_of(e, &format!("{at}.except"), &id, &mut out));
        rules.push(Rule {
            id,
            when,
            except,
            decision,
            need,
            reason: r.reason,
        });
    }
    let mut floor: Vec<Exclusion> = Vec::new();
    for (i, f) in raw.floor.into_iter().enumerate() {
        let at = format!("floor.{i}");
        let id = f.id;
        if !valid_id(&id) {
            out.push(invalid(
                format!("{at}.id"),
                format!("floor id `{id}` must be lowercase letters, digits and `-`"),
            ));
        }
        if rules.iter().any(|x| x.id == id) || floor.iter().any(|x| x.id == id) {
            out.push(invalid(
                format!("{at}.id"),
                format!("id `{id}` is used more than once"),
            ));
        }
        if f.reason.trim().is_empty() {
            out.push(invalid(
                format!("{at}.reason"),
                format!("floor entry `{id}` has no reason"),
            ));
        }
        let when = when_of(f.when, &format!("{at}.when"), &id, &mut out);
        let except = f
            .except
            .map(|e| when_of(e, &format!("{at}.except"), &id, &mut out));
        floor.push(Exclusion {
            id,
            when,
            except,
            reason: f.reason,
        });
    }
    out.into_result((rules, floor))
}
