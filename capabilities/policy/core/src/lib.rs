//! The policy: rules over declared attributes that allow, deny or ask for approver sets
//! (design.md, "Policy by declared attributes", "Approver sets").
//!
//! The tool-call gate, `ACTIONS`' policy field and the Lander's path rules become one rule set
//! here. A [`Request`] describes a call or a subject by what its tool and write *declare*
//! (access, effects, sensitive fields, approvers), its address, its actor and the paths it
//! touches; [`Policy::decide`] answers [`Verdict::Allow`], [`Verdict::Deny`] or
//! [`Verdict::Approve`] with the [`ApproverSet`] that must approve first. The executor asks
//! again before it runs ([`Policy::check_again`]): nothing runs without the policy checked
//! when it runs.
//!
//! ```
//! use pigeon_policy::{Policy, Request, Verdict};
//! use pigeon_kit::{Address, Subject, write};
//! use pigeon_kit::declare::Effect;
//! use serde_json::json;
//!
//! let policy = Policy::default_policy();
//! let to = Address::new("home-a", "content.retention", "delete");
//! let subject = Subject::new(to, json!({"before": "2020-01-01"}));
//! let spec = write("delete").effects(&[Effect::Delete]);
//! let d = policy.decide(&Request::subject("ai-agent:planner", &subject, &spec));
//! assert_eq!(d.verdict, Verdict::Approve);
//! assert_eq!(d.approvers.parties()[0].to_string(), "owner:home-a");
//! ```
#![forbid(unsafe_code)]

pub mod file;
pub mod party;
pub mod pattern;
pub mod request;

use pigeon_kit::declare::Approvers;
use pigeon_kit::machine::{Pure, args, output, unknown_tool};
use pigeon_kit::problem::{Location, Problem, Problems, codes};
use pigeon_kit::{Declaration, Env, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use file::{Exclusion, NO_MATCH, Rule, RuleDecision, VERSION, When};
pub use party::{ApproverSet, Need, Party};
pub use pattern::{AddressPattern, NamePattern, PathPattern, glob};
pub use request::Request;

/// The policy a space starts with: reads run, answers to approvals go to the approvals
/// capability, every write waits for the person, landings that touch the policy wait for the
/// person and those that touch what the gate runs for a delegate.
pub const DEFAULT: &str = include_str!("default.toml");

/// A checked policy: its rules in file order, and what it adds to the fixed floor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Policy {
    pub version: u32,
    pub rules: Vec<Rule>,
    /// `[[floor]]`: what a delegate never approves, beyond the fixed floor in
    /// `approvals/core`. It only adds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub floor: Vec<Exclusion>,
}

/// A subject the policy keeps from delegates: its index in the bundle and the entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub index: usize,
    /// The `[[floor]]` entry's id.
    pub rule: String,
    pub reason: String,
}

/// What the policy answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// It may run now.
    Allow,
    /// It may not run.
    Deny,
    /// It runs once the approver set has approved it.
    Approve,
}

/// The policy's answer to one request, or to a bundle.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub verdict: Verdict,
    /// Who must approve first; empty unless [`Verdict::Approve`].
    #[serde(default, skip_serializing_if = "ApproverSet::is_empty")]
    pub approvers: ApproverSet,
    /// The rule that decided; none when no rule matched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    pub reason: String,
}

impl Decision {
    fn deny(rule: Option<String>, reason: impl Into<String>) -> Self {
        Decision {
            verdict: Verdict::Deny,
            approvers: ApproverSet::none(),
            rule,
            reason: reason.into(),
        }
    }

    /// As problems at `at`: `policy.denied`, `policy.needs_approval` (with the approvers in
    /// `data`), or none for an allow.
    pub fn problems(&self, at: Location) -> Problems {
        let base = |code, message: String| {
            Problem::error(code, message)
                .at(at.clone())
                .with("rule", self.rule.clone().map_or(Value::Null, Value::String))
                .with("reason", self.reason.as_str())
        };
        match self.verdict {
            Verdict::Allow => Problems::new(),
            Verdict::Deny => Problems::one(base(
                codes::policy::DENIED,
                format!("the policy refuses it: {}", self.reason),
            )),
            Verdict::Approve => Problems::one(
                base(
                    codes::policy::NEEDS_APPROVAL,
                    format!("it needs {} first: {}", self.approvers.words(), self.reason),
                )
                .with("approvers", json!(self.approvers)),
            ),
        }
    }
}

impl Policy {
    /// Parses and checks `.pigeon/policy.toml`'s text. Every problem is `policy.invalid`; any
    /// refuses the whole file.
    pub fn parse(text: &str) -> Result<Policy, Problems> {
        let (rules, floor) = file::parse_file(text)?;
        Ok(Policy {
            version: VERSION,
            rules,
            floor,
        })
    }

    /// The `[[floor]]` entry that keeps `r` from a delegate, if any does. The fixed floor
    /// (`approvals/core`) applies whatever this answers.
    pub fn undelegable(&self, r: &Request) -> Option<&Exclusion> {
        self.floor.iter().find(|e| e.matches(r))
    }

    /// Each request of a bundle the policy keeps from delegates.
    pub fn kept_from_delegates(&self, requests: &[Request]) -> Vec<Kept> {
        requests
            .iter()
            .enumerate()
            .filter_map(|(index, r)| {
                self.undelegable(r).map(|e| Kept {
                    index,
                    rule: e.id.clone(),
                    reason: e.reason.clone(),
                })
            })
            .collect()
    }

    /// [`DEFAULT`], parsed.
    pub fn default_policy() -> Policy {
        // DEFAULT is checked by this crate's tests; were it not to parse, no rule would
        // match and everything would be denied.
        Policy::parse(DEFAULT).unwrap_or(Policy {
            version: VERSION,
            rules: Vec::new(),
            floor: Vec::new(),
        })
    }

    /// The rule with id `id`.
    pub fn rule(&self, id: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| r.id == id)
    }

    /// The first matching rule decides; none matching is deny, "not in policy". A write whose
    /// declaration asks for more than the person (a delegate too, or both spaces) always
    /// waits for those approvers, whatever an allow rule says.
    pub fn decide(&self, r: &Request) -> Decision {
        let Some(rule) = self.rules.iter().find(|rule| rule.matches(r)) else {
            return Decision::deny(None, NO_MATCH);
        };
        let id = Some(rule.id.clone());
        if rule.decision == RuleDecision::Deny {
            return Decision::deny(id, rule.reason.clone());
        }
        let mut set = ApproverSet::none();
        if let Some(need) = rule.need {
            match need.resolve(&r.to.space, r.peer.as_ref()) {
                Some(s) => set = s,
                None => {
                    return Decision::deny(
                        id,
                        format!(
                            "{}; it needs both spaces and names no other space",
                            rule.reason
                        ),
                    );
                }
            }
        }
        if r.approvers != Approvers::Person {
            match ApproverSet::declared(r.approvers, &r.to.space, r.peer.as_ref()) {
                Some(declared) => set = set.union(&declared),
                None => {
                    return Decision::deny(
                        id,
                        "its write needs both spaces and the change names no other `peer`",
                    );
                }
            }
        }
        Decision {
            verdict: if set.is_empty() {
                Verdict::Allow
            } else {
                Verdict::Approve
            },
            approvers: set,
            rule: id,
            reason: rule.reason.clone(),
        }
    }

    /// A bundle's decision: deny if any subject is denied (naming the first), else the union
    /// of every subject's approvers, else allow. No subjects: deny.
    pub fn decide_all(&self, requests: &[Request]) -> Decision {
        if requests.is_empty() {
            return Decision::deny(None, "there is nothing to decide");
        }
        let each: Vec<Decision> = requests.iter().map(|r| self.decide(r)).collect();
        if let Some((i, d)) = each
            .iter()
            .enumerate()
            .find(|(_, d)| d.verdict == Verdict::Deny)
        {
            let reason = if requests.len() > 1 {
                format!("change {} of {}: {}", i + 1, requests.len(), d.reason)
            } else {
                d.reason.clone()
            };
            return Decision::deny(d.rule.clone(), reason);
        }
        let set = each
            .iter()
            .fold(ApproverSet::none(), |acc, d| acc.union(&d.approvers));
        let lead = each
            .iter()
            .find(|d| d.verdict == Verdict::Approve)
            .or(each.first());
        Decision {
            verdict: if set.is_empty() {
                Verdict::Allow
            } else {
                Verdict::Approve
            },
            approvers: set,
            rule: lead.and_then(|d| d.rule.clone()),
            reason: lead.map_or_else(|| NO_MATCH.to_owned(), |d| d.reason.clone()),
        }
    }

    /// Checked again when it runs: allowed, or approved by `filled` (the parties whose
    /// approvals it carries) for everything the policy asks for *now*. `policy.denied` or
    /// `policy.needs_approval` (naming what is missing) otherwise.
    pub fn check_again(&self, requests: &[Request], filled: &[Party]) -> Result<(), Problems> {
        let d = self.decide_all(requests);
        let at = requests
            .first()
            .map_or(Location::Path(String::new()), |r| r.to.location());
        match d.verdict {
            Verdict::Allow => Ok(()),
            Verdict::Deny => Err(d.problems(at)),
            Verdict::Approve => {
                let missing = d.approvers.missing(filled);
                if missing.is_empty() {
                    return Ok(());
                }
                Err(Problems::one(
                    Problem::error(
                        codes::policy::NEEDS_APPROVAL,
                        format!(
                            "the policy now asks for {} too: {}",
                            ApproverSet::of(missing.clone()).words(),
                            d.reason
                        ),
                    )
                    .at(at)
                    .with("missing", json!(missing))
                    .with("rule", d.rule.map_or(Value::Null, Value::String)),
                ))
            }
        }
    }
}

/// The policy as a pure capability: `parse`, `decide`, `check_again`.
pub struct PolicyCapability;

/// What `policy` is: its tools. Its problems are kit's `policy.*` family.
pub fn declaration() -> Declaration {
    Declaration::new(
        "policy",
        "The policy: rules over declared attributes that allow, deny or ask for approver sets.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("parse")
            .read()
            .describe("Checks a policy file's text: its rule ids, or every problem with it.")
            .input(json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]})),
    )
    .tool(
        tool("decide")
            .read()
            .describe(
                "Decides a request, or a bundle's requests, by a policy (the default when none \
                 is given): allow, deny, or the approvers it needs first.",
            )
            .input(json!({"type": "object", "properties": {
                "policy": {"type": "string"}, "request": {"type": "object"},
                "requests": {"type": "array"}}})),
    )
    .tool(
        tool("undelegable")
            .read()
            .describe("The subjects of a bundle the policy's [[floor]] keeps from delegates, beyond the fixed floor.")
            .input(json!({"type": "object", "properties": {
                "policy": {"type": "string"}, "request": {"type": "object"},
                "requests": {"type": "array"}}})),
    )
    .tool(
        tool("check_again")
            .read()
            .describe("Checks requests again before they run, with the parties that approved them.")
            .input(json!({"type": "object", "properties": {
                "policy": {"type": "string"}, "request": {"type": "object"},
                "requests": {"type": "array"}, "filled": {"type": "array"}}})),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParseArgs {
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecideArgs {
    #[serde(default)]
    policy: Option<String>,
    #[serde(default)]
    request: Option<Request>,
    #[serde(default)]
    requests: Vec<Request>,
    #[serde(default)]
    filled: Vec<Party>,
}

impl DecideArgs {
    fn policy(&self) -> Result<Policy, Problems> {
        match &self.policy {
            Some(text) => Policy::parse(text).map_err(|p| p.under("policy")),
            None => Ok(Policy::default_policy()),
        }
    }

    fn requests(&self) -> Vec<Request> {
        self.request
            .iter()
            .chain(self.requests.iter())
            .cloned()
            .collect()
    }
}

impl Pure for PolicyCapability {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "parse" => {
                let a: ParseArgs = args(input)?;
                let p = Policy::parse(&a.text)?;
                let ids: Vec<&str> = p.rules.iter().map(|r| r.id.as_str()).collect();
                let floor: Vec<&str> = p.floor.iter().map(|e| e.id.as_str()).collect();
                output(&json!({"version": p.version, "rules": ids, "floor": floor}))
            }
            "decide" => {
                let a: DecideArgs = args(input)?;
                output(&a.policy()?.decide_all(&a.requests()))
            }
            "undelegable" => {
                let a: DecideArgs = args(input)?;
                output(&a.policy()?.kept_from_delegates(&a.requests()))
            }
            "check_again" => {
                let a: DecideArgs = args(input)?;
                a.policy()?.check_again(&a.requests(), &a.filled)?;
                output(&json!({"ok": true}))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_kit::declare::{Access, Effect};
    use pigeon_kit::{Address, Subject, write};

    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn the_default_policy_parses() {
        let p = Policy::parse(DEFAULT).unwrap();
        assert!(p.rule("writes").is_some());
        assert_eq!(p, Policy::default_policy());
    }

    fn land(paths: &[&str]) -> Request {
        let s = Subject::new(
            Address::new("home-a", "git.land", "start"),
            json!({"branch": "claude/x", "paths": paths}),
        );
        Request::subject(
            "ai-agent:planner",
            &s,
            &write("start").effects(&[Effect::Update]),
        )
    }

    #[test]
    fn landings_by_path() {
        let p = Policy::default_policy();
        let d = p.decide(&land(&["src/lib.rs"]));
        assert_eq!(d.verdict, Verdict::Allow, "{d:?}");
        let d = p.decide(&land(&["src/lib.rs", ".pigeon/policy.toml"]));
        assert_eq!(d.verdict, Verdict::Approve);
        assert_eq!(d.rule.as_deref(), Some("landing-policy"));
        let d = p.decide(&land(&["ci/runner/test.sh"]));
        assert_eq!(d.approvers.parties()[0].to_string(), "delegate:home-a");
        assert!(p.check_again(&[land(&["ci/x"])], &[]).is_err());
        assert!(
            p.check_again(&[land(&["ci/x"])], &[Party::parse("owner:home-a").unwrap()])
                .is_ok()
        );
    }

    #[test]
    fn declared_approvers_always_count() {
        let p = Policy::default_policy();
        let s = Subject::new(
            Address::new("home-a", "spaces.core", "share"),
            json!({"peer": "tenant-a", "tools": ["buckets.list"]}),
        );
        let spec = write("share")
            .effects(&[Effect::Expose])
            .approvers(Approvers::BothSpaces);
        let d = p.decide(&Request::subject("person:b", &s, &spec));
        assert_eq!(d.verdict, Verdict::Approve);
        assert_eq!(
            d.approvers.words(),
            "the owner of home-a and the owner of tenant-a"
        );
        let lone = Subject::new(s.to.clone(), json!({"tools": []}));
        assert_eq!(
            p.decide(&Request::subject("person:b", &lone, &spec))
                .verdict,
            Verdict::Deny
        );
    }

    #[test]
    fn first_match_and_no_match() {
        let p = Policy::parse(
            r#"
version = 2
[[rule]]
id = "agents-no-delete"
when = { actor = "ai-agent:*", effects = ["delete", "purge"] }
decision = "deny"
reason = "agents never delete"
[[rule]]
id = "reads"
when = { access = "read" }
except = { address = "secrets.*" }
reason = "reads run"
"#,
        )
        .unwrap();
        let read = Request::read("ai-agent:x", Address::new("home-a", "buckets", "list"));
        assert_eq!(p.decide(&read).verdict, Verdict::Allow);
        let secret = Request::read("ai-agent:x", Address::new("home-a", "secrets", "list"));
        let d = p.decide(&secret);
        assert_eq!((d.verdict, d.reason.as_str()), (Verdict::Deny, NO_MATCH));
        let mut del = Request::read("ai-agent:x", Address::new("home-a", "content", "delete"));
        del.access = Access::Write;
        del.effects = vec![Effect::Delete];
        assert_eq!(p.decide(&del).rule.as_deref(), Some("agents-no-delete"));
        let problems = p.decide(&del).problems(del.to.location());
        assert_eq!(problems.codes(), ["policy.denied"]);
    }

    #[test]
    fn trust_writes_and_the_floor_entries() {
        let p = Policy::default_policy();
        let s = Subject::new(
            Address::new("home-a", "identity.membership", "set"),
            json!({"member": "person-c"}),
        );
        let spec = write("set").effects(&[Effect::Update]).trust();
        let d = p.decide(&Request::subject("ai-agent:planner", &s, &spec));
        assert_eq!(d.rule.as_deref(), Some("trust-writes"));
        assert!(
            p.floor.is_empty(),
            "the default adds nothing to the fixed floor"
        );
        let mine = Policy::parse(
            "version = 2\n[[rule]]\nid = \"w\"\nreason = \"r\"\n\
             [[floor]]\nid = \"all\"\nreason = \"no delegation here\"\n",
        )
        .unwrap();
        let r = Request::subject("ai-agent:planner", &s, &spec);
        assert_eq!(mine.undelegable(&r).map(|e| e.id.as_str()), Some("all"));
        assert_eq!(mine.kept_from_delegates(&[r.clone(), r])[1].index, 1);
    }

    #[test]
    fn refuses_bad_files() {
        let bad = Policy::parse(
            r#"
version = 2
[[rule]]
id = "Bad Id"
when = { access = "sometimes", address = "A.b", effects = ["melt"], paths = "/abs" }
decision = "deny"
need = "everyone"
reason = ""
[[rule]]
id = "Bad Id"
reason = "x"
"#,
        )
        .unwrap_err();
        assert!(bad.len() >= 7, "{bad}");
        assert!(bad.iter().all(|p| p.code == codes::policy::INVALID));
        let syntax = Policy::parse("version = 2\n[[rule]\n").unwrap_err();
        assert!(matches!(
            syntax.iter().next().unwrap().at,
            Some(Location::File { line: 2, .. })
        ));
        assert!(Policy::parse("version = 1\n[[rule]]\nid=\"a\"\nreason=\"r\"\n").is_err());
        assert!(Policy::parse("version = 2\nunknown = 1\n").is_err());
    }

    #[test]
    fn fixtures() {
        pigeon_kit_testing::check_tools!(PolicyCapability, "fixtures/tools");
    }
}
