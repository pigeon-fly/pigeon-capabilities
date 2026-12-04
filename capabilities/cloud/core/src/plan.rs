//! A change to a cloud provider, planned: what the person approves and what `apply` checks the
//! provider against again. A plan is data; the provider's reads and writes are the host's.

use pigeon_kit::{Address, Problems, Subject};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What a change does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Makes something new.
    Create,
    /// Removes something.
    Delete,
}

impl Action {
    /// Its name as the plan states it.
    pub fn name(self) -> &'static str {
        match self {
            Action::Create => "create",
            Action::Delete => "delete",
        }
    }
}

/// A change, planned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    /// The provider's name.
    pub provider: String,
    /// The kind of resource.
    pub kind: String,
    /// What the change does.
    pub action: Action,
    /// The normalised arguments.
    pub args: Value,
    /// The state read when planning; it must still hold when the plan is applied.
    pub before: Value,
    /// What the person reads before approving.
    #[serde(default)]
    pub lines: Vec<String>,
}

/// The part of a plan the approval holds: everything but the lines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanPayload {
    /// The provider's name.
    pub provider: String,
    /// The kind of resource.
    pub kind: String,
    /// What the change does.
    pub action: Action,
    /// The normalised arguments.
    pub args: Value,
    /// The state read when planning.
    pub before: Value,
}

impl Plan {
    /// The approval's payload.
    pub fn payload(&self) -> PlanPayload {
        PlanPayload {
            provider: self.provider.clone(),
            kind: self.kind.clone(),
            action: self.action,
            args: self.args.clone(),
            before: self.before.clone(),
        }
    }
}

impl PlanPayload {
    /// What the change is, in a line.
    pub fn line(&self) -> String {
        format!(
            "cloud:{}:{}:{}",
            self.provider,
            self.kind,
            self.action.name()
        )
    }

    /// The change as a subject at `space:cloud.apply`, which is what the person approves.
    pub fn subject(&self, space: &str) -> Result<Subject, Problems> {
        Subject::typed(Address::new(space, "cloud", "apply"), self)
    }
}

/// A value as a short line for a message.
fn shown(v: &Value) -> String {
    let text = v.to_string();
    if text.chars().count() > 80 {
        format!("{}…", text.chars().take(80).collect::<String>())
    } else {
        text
    }
}

/// How `actual` differs from `expected`, one line for each path that does: where it is, what
/// was expected, what is there.
pub fn differences(expected: &Value, actual: &Value) -> Vec<String> {
    let mut out = Vec::new();
    diff("", expected, actual, &mut out);
    out
}

fn diff(path: &str, expected: &Value, actual: &Value, out: &mut Vec<String>) {
    let name = if path.is_empty() { "the plan" } else { path };
    match (expected, actual) {
        (Value::Object(e), Value::Object(a)) => {
            let mut keys: Vec<&String> = e.keys().chain(a.keys()).collect();
            keys.sort();
            keys.dedup();
            for key in keys {
                let inner = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                diff(
                    &inner,
                    e.get(key).unwrap_or(&Value::Null),
                    a.get(key).unwrap_or(&Value::Null),
                    out,
                );
            }
        }
        (e, a) if e == a => {}
        (e, a) => out.push(format!("{name}: expected {}, found {}", shown(e), shown(a))),
    }
}
