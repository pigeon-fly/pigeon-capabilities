//! agents.budget: what an AI agent run may spend and how it is checked. A run's budget asked
//! and extended, each next step checked against what it spent ([`budget`]), a cost estimate
//! from past runs ([`estimate`]), the live-run limits ([`limits`]), the models a run may use
//! ([`models`]) and the paths a brief names, checked before a run starts ([`preflight`]).
//! Pure: the host keeps the runs and their spend.
#![forbid(unsafe_code)]

pub mod budget;
pub mod estimate;
pub mod limits;
pub mod models;
pub mod preflight;

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The problem codes `agents.budget` answers with.
pub mod codes {
    use pigeon_kit::Code;

    /// An input is not what the tool takes.
    pub const INVALID: Code = Code::new("agents.budget.invalid");
}

pub(crate) fn invalid(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::INVALID, message))
}

/// What an AI agent run is for.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Plans a piece of work, spawns executors and reviews what they push.
    Planner,
    /// Builds a well-specified piece of code in its sandbox and pushes it.
    Executor,
    /// An executor for mechanical changes (moves, renames, docs), on a cheaper model.
    Mechanical,
}

impl Role {
    /// Its name, as kept and shown.
    pub fn name(self) -> &'static str {
        match self {
            Role::Planner => "planner",
            Role::Executor => "executor",
            Role::Mechanical => "mechanical",
        }
    }

    /// The built-in Anthropic models of this role, first choice first.
    pub fn models(self) -> &'static [&'static str] {
        match self {
            Role::Planner => &["claude-opus-5-5", "claude-sonnet-5-5"],
            Role::Executor => &["claude-sonnet-5-5", "claude-opus-5-5"],
            Role::Mechanical => &["claude-haiku-5-5", "claude-sonnet-5-5"],
        }
    }
}

/// What `agents.budget` is: its tools and problems.
pub fn declaration() -> Declaration {
    Declaration::new(
        "agents.budget",
        "What an AI agent run may spend: budgets asked and extended, steps checked, estimates, limits and preflight.",
        pigeon_kit::version!(),
    )
    .depends("models.billing", "^0.1")
    .tool(
        tool("budget")
            .read()
            .describe("The budget a run of a role gets from what it asked: the role's default with each field given applied.")
            .input(json!({
                "type": "object",
                "properties": {
                    "role": {"type": "string", "enum": ["planner", "executor", "mechanical"]},
                    "asked": {"type": "object"},
                    "within": {"type": "object"}
                },
                "required": ["role"]
            })),
    )
    .tool(
        tool("extend")
            .read()
            .describe("A run's budget with more added, within the hard ceiling.")
            .input(json!({
                "type": "object",
                "properties": {
                    "role": {"type": "string"},
                    "current": {"type": "object"},
                    "add": {"type": "object"}
                },
                "required": ["role", "current", "add"]
            })),
    )
    .tool(
        tool("check")
            .read()
            .describe("Whether a run's next step (a turn, a tool, a sandbox run, a spawn) may go ahead, and which limit stops it; with what is left and whether to warn.")
            .input(json!({
                "type": "object",
                "properties": {
                    "budget": {"type": "object"},
                    "spent": {"type": "object"},
                    "started_at": {"type": "integer"},
                    "next": {"type": "object"}
                },
                "required": ["budget", "spent", "started_at", "next"]
            })),
    )
    .tool(
        tool("estimate")
            .read()
            .shareable()
            .describe("A run's cost estimated from past runs of its kind, with a suggested budget.")
            .input(json!({
                "type": "object",
                "properties": {
                    "role": {"type": "string"},
                    "brief": {"type": "string"},
                    "kind": {"type": "string"},
                    "past": {"type": "array"}
                },
                "required": ["role", "brief"]
            })),
    )
    .tool(
        tool("queue")
            .read()
            .describe("Why a queued run waits, or that it may start, under the live-run limits.")
            .input(json!({
                "type": "object",
                "properties": {
                    "role": {"type": "string"},
                    "live": {"type": "integer"},
                    "own_executors": {"type": "integer"},
                    "limits": {"type": "object"},
                    "paused": {"type": "boolean"},
                    "oldest": {"type": "boolean"},
                    "tokens": {"type": "array"}
                },
                "required": ["role", "live"]
            })),
    )
    .tool(
        tool("preflight")
            .read()
            .shareable()
            .describe("The repository paths a brief names, and the command that checks them in the sandbox.")
            .input(json!({
                "type": "object",
                "properties": {"brief": {"type": "string"}},
                "required": ["brief"]
            })),
    )
    .problem(code(codes::INVALID).summary("an input is not what the tool takes"))
    .placement(Placement::Inline)
}

/// `agents.budget` as a pure capability.
pub struct AgentsBudget;

#[derive(Deserialize)]
struct BudgetArgs {
    role: Role,
    #[serde(default)]
    asked: Value,
    #[serde(default)]
    within: Option<budget::Budget>,
}

#[derive(Deserialize)]
struct ExtendArgs {
    role: Role,
    current: budget::Budget,
    add: Value,
}

#[derive(Deserialize)]
struct CheckArgs {
    budget: budget::Budget,
    spent: budget::Spent,
    started_at: i64,
    next: budget::Next,
}

#[derive(Deserialize)]
struct EstimateArgs {
    role: Role,
    brief: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    past: Vec<Value>,
}

#[derive(Deserialize)]
struct QueueArgs {
    role: Role,
    live: u32,
    #[serde(default)]
    own_executors: u32,
    #[serde(default)]
    limits: limits::StoredLimits,
    #[serde(default)]
    paused: bool,
    #[serde(default = "yes")]
    oldest: bool,
    #[serde(default)]
    tokens: Option<(u32, u32)>,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct BriefArgs {
    brief: String,
}

impl Pure for AgentsBudget {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "budget" => {
                let a: BudgetArgs = args(input)?;
                let b = budget::Budget::asked(a.role, &a.asked)?;
                if let Some(parent) = &a.within {
                    b.within(parent)?;
                }
                output(&b)
            }
            "extend" => {
                let a: ExtendArgs = args(input)?;
                let (b, added) = budget::extend(a.role, &a.current, &a.add)?;
                output(&json!({ "budget": b, "added": added }))
            }
            "check" => {
                let a: CheckArgs = args(input)?;
                let now = env.now_ms;
                let left = budget::Spent::left(&a.budget, &a.spent, a.started_at, now);
                let warn = budget::warn_due(&a.budget, &a.spent);
                match budget::check(&a.budget, &a.spent, a.started_at, now, a.next) {
                    Ok(()) => output(&json!({ "ok": true, "left": left, "warn": warn })),
                    Err(over) => output(&json!({
                        "ok": false,
                        "over": over,
                        "why": over.why(&a.budget),
                        "left": left,
                    })),
                }
            }
            "estimate" => {
                let a: EstimateArgs = args(input)?;
                let past = estimate::actual_costs(&a.past);
                output(&estimate::estimate(
                    a.role,
                    &a.brief,
                    a.kind.as_deref(),
                    &past,
                ))
            }
            "queue" => {
                let a: QueueArgs = args(input)?;
                let lim = a.limits.limits();
                let reason = limits::queue_reason(
                    a.role,
                    a.live,
                    a.own_executors,
                    &lim,
                    a.paused,
                    a.oldest,
                    a.tokens,
                );
                output(&json!({ "start": reason.is_none(), "reason": reason, "limits": lim }))
            }
            "preflight" => {
                let a: BriefArgs = args(input)?;
                let paths = preflight::paths_in(&a.brief);
                let command = (!paths.is_empty()).then(|| preflight::command(&paths));
                output(&json!({ "paths": paths, "command": command }))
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
}
