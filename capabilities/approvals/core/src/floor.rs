//! The fixed floor (design.md, "The floor"): what a delegate never approves, as code.
//!
//! No grant and no policy lowers it; a policy's `[[floor]]` entries only add to it. A delegate
//! never approves:
//!
//! - an `Overwrite`, `Delete`, `Purge` (which covers shortening retention) or `Revoke`;
//! - a write with a declared `sensitive` field (secrets, keys);
//! - a change to who may do what: the policy, grants and delegations (no widening its own
//!   power), identity, membership, passkeys, trust between spaces (`share`, `accept`, leases),
//!   or a landing that touches the policy or what the gate runs: a write declared `trust`, or
//!   one of the fixed addresses and paths below, whatever it declares;
//! - a subject where another party is required (anything but the person alone);
//! - an `Expose` a grant does not name ([`Bar::waivable`]: the only bar a grant can lift).
//!
//! A write's subjects are judged by the effects it declares; a `computed` write's (a plan's)
//! by the effects its change lists for the steps it computed, each among those declared. A
//! change that shows an effect its write does not declare is refused outright
//! (`approvals.effects`), delegated or not.

use pigeon_kit::change::Subject;
use pigeon_kit::declare::{Approvers, Effect, WriteSpec};
use pigeon_kit::problem::{Problem, Problems, codes};
use pigeon_policy::{ApproverSet, Kept, Party, PathPattern};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Capabilities whose writes change who may do what, by component (a component covers those
/// below it: `identity` covers `identity.passkeys`).
pub const TRUST_CAPABILITIES: &[&str] = &[
    "policy",
    "approvals",
    "identity",
    "spaces.federation",
    "spaces.names",
];

/// Writes that change trust between spaces, as `capability.tool`.
pub const TRUST_TOOLS: &[&str] = &["spaces.share", "spaces.lease", "spaces.accept"];

/// Repository paths a landing (a change listing `paths`) may not touch under a grant: the
/// policy, the agent settings, and what the gate runs.
pub const TRUST_PATHS: &[&str] = &[
    ".pigeon/**",
    ".claude/settings.json",
    "ci/**",
    "rust-toolchain.toml",
];

/// Why a subject stays with the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// It overwrites, deletes, purges or revokes.
    Destructive,
    /// Its write declares a secret.
    Sensitive,
    /// It changes who may do what.
    Trust,
    /// Another party must approve it too.
    Parties,
    /// It publishes or shares, and no grant names that.
    Expose,
    /// The policy's `[[floor]]` keeps it.
    Policy,
}

/// One reason a subject of an approval stays with the person.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bar {
    /// The subject's index in the bundle.
    pub index: usize,
    pub why: Why,
    /// The effect that bars it, for `destructive` and `expose`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<Effect>,
    /// The policy's `[[floor]]` entry, for `policy`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    /// In words.
    pub message: String,
}

impl Bar {
    /// Whether a grant may lift it: only an `Expose` the grant names (open question 23).
    pub fn waivable(&self) -> bool {
        self.why == Why::Expose
    }

    /// Whether `waives` (what a grant names) lifts it.
    pub fn waived_by(&self, waives: &[Effect]) -> bool {
        self.waivable() && self.effect.is_some_and(|e| waives.contains(&e))
    }
}

/// What a delegate never approves, in words: the card for a grant lists it apart.
pub const NEVER: &[&str] = &[
    "anything that overwrites, deletes, purges or shortens retention, or revokes access, keys or members",
    "anything that carries a secret",
    "a change to the policy, to grants or delegations, to identity, membership or passkeys, or to trust between spaces",
    "a landing that touches the policy, the agent settings or what the gate runs",
    "anything another party must approve too",
    "publishing or sharing, unless the grant names it",
];

fn under(component: &str, prefix: &str) -> bool {
    component == prefix
        || component
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.'))
}

/// Whether `subject` changes who may do what: its write says so, or its address or the paths
/// it lists are on the fixed lists.
pub fn is_trust(subject: &Subject, write: &WriteSpec) -> bool {
    let cap = subject.to.capability.as_str();
    let tool = format!("{cap}.{}", subject.to.tool);
    write.trust
        || TRUST_CAPABILITIES.iter().any(|p| under(cap, p))
        || TRUST_TOOLS.contains(&tool.as_str())
        || pigeon_policy::request::paths_of(&subject.change)
            .iter()
            .any(|path| {
                TRUST_PATHS.iter().any(|p| {
                    PathPattern::parse(p)
                        .map(|p| p.matches(path))
                        .unwrap_or(true)
                })
            })
}

/// The effects a change lists: `effects` at its top, and each of `steps[].effects`. `None`
/// when it lists none.
pub fn listed_effects(change: &Value) -> Result<Option<Vec<Effect>>, Vec<String>> {
    let mut lists: Vec<&Value> = Vec::new();
    if let Some(v) = change.get("effects") {
        lists.push(v);
    }
    if let Some(steps) = change.get("steps").and_then(Value::as_array) {
        lists.extend(steps.iter().filter_map(|s| s.get("effects")));
    }
    if lists.is_empty() {
        return Ok(None);
    }
    let mut out: Vec<Effect> = Vec::new();
    let mut unknown = Vec::new();
    for list in lists {
        let items: Vec<&Value> = match list {
            Value::Array(a) => a.iter().collect(),
            other => vec![other],
        };
        for item in items {
            match item.as_str().and_then(Effect::parse) {
                Some(e) if !out.contains(&e) => out.push(e),
                Some(_) => {}
                None => unknown.push(item.to_string()),
            }
        }
    }
    if unknown.is_empty() {
        Ok(Some(out))
    } else {
        Err(unknown)
    }
}

/// The effects `subject` is judged by: for a computed write, those its change lists (each
/// declared); otherwise the declared ones. `approvals.effects` when the change lists an effect
/// the write does not declare, or one that is not an effect.
pub fn effects_of(subject: &Subject, write: &WriteSpec) -> Result<Vec<Effect>, Problems> {
    let refuse = |message: String, data: Value| {
        Problems::one(
            Problem::error(crate::codes::EFFECTS, message)
                .at(subject.to.location())
                .with("declared", json!(write.effects))
                .with("shown", data),
        )
    };
    match listed_effects(&subject.change) {
        Err(unknown) => Err(refuse(
            format!(
                "{} lists what are not effects: {}",
                subject.to.tool_ref(),
                unknown.join(", ")
            ),
            json!(unknown),
        )),
        Ok(Some(listed)) => {
            let undeclared: Vec<Effect> = listed
                .iter()
                .copied()
                .filter(|e| !write.effects.contains(e))
                .collect();
            if !undeclared.is_empty() {
                let names: Vec<&str> = undeclared.iter().map(Effect::name).collect();
                return Err(refuse(
                    format!(
                        "{} shows {} that its write does not declare",
                        subject.to.tool_ref(),
                        names.join(", ")
                    ),
                    json!(undeclared),
                ));
            }
            Ok(if write.computed {
                listed
            } else {
                write.effects.clone()
            })
        }
        Ok(None) => Ok(write.effects.clone()),
    }
}

/// Why subject `index` stays with the person, by itself (the approver set and the policy
/// aside); `approvals.effects` when its change shows undeclared effects.
pub fn subject_bars(
    index: usize,
    subject: &Subject,
    write: &WriteSpec,
) -> Result<Vec<Bar>, Problems> {
    let effects = effects_of(subject, write)?;
    let what = subject.to.tool_ref().to_string();
    let mut out = Vec::new();
    for e in effects.iter().filter(|e| e.is_destructive()) {
        out.push(Bar {
            index,
            why: Why::Destructive,
            effect: Some(*e),
            rule: None,
            message: format!("{what} {}s: that is never delegated", e.name()),
        });
    }
    if !write.sensitive.is_empty() {
        out.push(Bar {
            index,
            why: Why::Sensitive,
            effect: None,
            rule: None,
            message: format!("{what} carries a secret"),
        });
    }
    if is_trust(subject, write) {
        out.push(Bar {
            index,
            why: Why::Trust,
            effect: None,
            rule: None,
            message: format!("{what} changes who may do what"),
        });
    }
    if write.approvers != Approvers::Person {
        out.push(Bar {
            index,
            why: Why::Parties,
            effect: None,
            rule: None,
            message: format!("{what} needs another party too"),
        });
    }
    if effects.contains(&Effect::Expose) {
        out.push(Bar {
            index,
            why: Why::Expose,
            effect: Some(Effect::Expose),
            rule: None,
            message: format!("{what} publishes or shares, and only a grant that names it may"),
        });
    }
    Ok(out)
}

/// Every bar of a bundle: each subject's, a set asking for more than the person alone, and
/// what the policy's `[[floor]]` keeps (`kept`).
pub fn bars(
    subjects: &[Subject],
    writes: &[&WriteSpec],
    approvers: &ApproverSet,
    kept: &[Kept],
) -> Result<Vec<Bar>, Problems> {
    let mut out = Vec::new();
    let mut problems = Problems::new();
    for (i, (s, w)) in subjects.iter().zip(writes).enumerate() {
        match subject_bars(i, s, w) {
            Ok(b) => out.extend(b),
            Err(p) => problems.extend(p.under(&format!("subjects.{i}"))),
        }
    }
    problems.check()?;
    let alone = matches!(approvers.parties(), [] | [Party::Owner(_)]);
    if !alone && !out.iter().any(|b| b.why == Why::Parties) {
        out.push(Bar {
            index: 0,
            why: Why::Parties,
            effect: None,
            rule: None,
            message: format!("it needs {}", approvers.words()),
        });
    }
    for k in kept {
        out.push(Bar {
            index: k.index,
            why: Why::Policy,
            effect: None,
            rule: Some(k.rule.clone()),
            message: format!("the policy keeps it from delegates: {}", k.reason),
        });
    }
    out.sort_by_key(|b| b.index);
    Ok(out)
}

/// `approval.floor` for every bar `waives` does not lift; `Ok` when none is left.
pub fn refuse(id: &str, bars: &[Bar], waives: &[Effect]) -> Result<(), Problems> {
    let left: Vec<&Bar> = bars.iter().filter(|b| !b.waived_by(waives)).collect();
    if left.is_empty() {
        return Ok(());
    }
    let mut out = Problems::new();
    for b in left {
        out.push(
            Problem::error(
                codes::approval::FLOOR,
                format!("{} stays with the person: {}", id, b.message),
            )
            .at_path(format!("bundle.{}", b.index))
            .with("why", json!(b.why))
            .with("id", id),
        );
    }
    Err(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_kit::{Address, write};

    fn s(cap: &str, tool: &str, change: Value) -> Subject {
        Subject::new(Address::new("home-a", cap, tool), change)
    }

    #[test]
    fn the_fixed_lists() {
        let w = write("x").effects(&[Effect::Update]);
        assert!(is_trust(&s("identity.passkeys", "remove", json!({})), &w));
        assert!(is_trust(&s("approvals.grants", "grant", json!({})), &w));
        assert!(is_trust(&s("spaces", "share", json!({})), &w));
        assert!(!is_trust(&s("spaces", "set", json!({})), &w));
        assert!(!is_trust(&s("identityx", "set", json!({})), &w));
        assert!(is_trust(
            &s(
                "git.land",
                "start",
                json!({"paths": ["src/a.rs", "ci/runner/test.sh"]})
            ),
            &w
        ));
        assert!(!is_trust(
            &s("git.land", "start", json!({"paths": ["src/a.rs"]})),
            &w
        ));
        assert!(is_trust(&s("buckets", "x", json!({})), &w.clone().trust()));
    }

    #[test]
    fn computed_effects() {
        let plan = write("plan")
            .effects(&[Effect::Create, Effect::Delete])
            .computed()
            .delegable(&["steps"]);
        let creates = s(
            "spaces.plan",
            "plan",
            json!({"steps": [{"effects": ["create"]}, {"effects": "create"}]}),
        );
        assert!(subject_bars(0, &creates, &plan).unwrap().is_empty());
        let deletes = s(
            "spaces.plan",
            "plan",
            json!({"steps": [{"effects": ["create"]}, {"effects": ["delete"]}]}),
        );
        assert_eq!(
            subject_bars(0, &deletes, &plan).unwrap()[0].why,
            Why::Destructive
        );
        let silent = s("spaces.plan", "plan", json!({"steps": []}));
        assert_eq!(
            subject_bars(0, &silent, &plan).unwrap().len(),
            1,
            "listing nothing: judged by what it declares"
        );
        let purge = s("spaces.plan", "plan", json!({"effects": ["purge"]}));
        assert_eq!(
            subject_bars(0, &purge, &plan).unwrap_err().codes(),
            ["approvals.effects"]
        );
        let melt = s("spaces.plan", "plan", json!({"effects": ["melt"]}));
        assert!(subject_bars(0, &melt, &plan).is_err());
        let plain = write("start").effects(&[Effect::Create]);
        let lies = s("buckets.hydrate", "start", json!({"effects": ["delete"]}));
        assert!(subject_bars(0, &lies, &plain).is_err());
    }

    #[test]
    fn only_expose_is_waived() {
        let w = write("publish").effects(&[Effect::Update, Effect::Expose]);
        let b = subject_bars(0, &s("web", "publish", json!({})), &w).unwrap();
        assert_eq!(b.len(), 1);
        assert!(refuse("apr-1", &b, &[]).is_err());
        assert!(refuse("apr-1", &b, &[Effect::Expose]).is_ok());
        let d = write("delete").effects(&[Effect::Delete]);
        let b = subject_bars(0, &s("content", "delete", json!({})), &d).unwrap();
        assert!(
            refuse("apr-1", &b, &Effect::ALL).is_err(),
            "nothing waives a delete"
        );
    }
}
