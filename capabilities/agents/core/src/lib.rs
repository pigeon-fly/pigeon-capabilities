//! agents: an AI agent run as a machine. A run's states and its next action ([`run`]), the
//! model turns it sends and how its transcript is kept, cut and compacted ([`transcript`]), and
//! the `branch_restack` and `branch_combine` tools' checks, scripts and readings ([`branches`]).
//! The run's object, its sandbox and the model gateway are the host's.
#![forbid(unsafe_code)]

pub mod branches;
pub mod run;
pub mod transcript;

use pigeon_kit::declare::{Effect, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use run::{Action, Call, Job, Recovery, State, View, Wait};

/// The problem codes of `agents`.
pub mod codes {
    use pigeon_kit::Code;

    /// An input is not what the tool takes.
    pub const INVALID: Code = Code::new("agents.invalid");
    /// The run may not do this: a branch it does not own, a dirty checkout, commits it would drop.
    pub const REFUSED: Code = Code::new("agents.refused");
}

pub(crate) fn invalid(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::INVALID, message))
}

pub(crate) fn refused(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::REFUSED, message))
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
}

/// An [`Action`] as JSON: `{"action": ..}` and its fields.
pub fn action_json(a: &Action) -> Value {
    match a {
        Action::Idle => json!({"action": "idle"}),
        Action::Prepare => json!({"action": "prepare"}),
        Action::Turn => json!({"action": "turn"}),
        Action::Poll { after_ms } => json!({"action": "poll", "after_ms": after_ms}),
        Action::Read => json!({"action": "read"}),
        Action::Retry => json!({"action": "retry"}),
        Action::Call { index } => json!({"action": "call", "index": index}),
        Action::Interrupted { index } => json!({"action": "interrupted", "index": index}),
        Action::Nudge => json!({"action": "nudge"}),
        Action::Check { after_ms } => json!({"action": "check", "after_ms": after_ms}),
        Action::End(s) => json!({"action": "end", "state": s}),
    }
}

/// What `agents` is: its tools, writes and problems.
pub fn declaration() -> Declaration {
    let messages = json!({"type": "array", "items": {"type": "object"}});
    Declaration::new(
        "agents",
        "AI agent runs as a machine: states, next actions, model turns, transcripts and branches.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("next")
            .read()
            .describe("A run's next action from what its object knows.")
            .input(json!({
                "type": "object",
                "properties": {
                    "state": {"type": "string"},
                    "stop_asked": {"type": "boolean"},
                    "paused": {"type": "boolean"},
                    "job": {"type": "object"},
                    "calls": {"type": "array"},
                    "turns": {"type": "integer"},
                    "stop_reason": {"type": "string"},
                    "reported": {"type": "string"},
                    "nudges": {"type": "integer"},
                    "user_last": {"type": "boolean"},
                    "last_turn": {"type": "boolean"},
                    "waiting": {"type": "object"}
                },
                "required": ["state"]
            })),
    )
    .tool(
        tool("transition")
            .read()
            .shareable()
            .describe("Whether a run may move from one state to another.")
            .input(json!({
                "type": "object",
                "properties": {"from": {"type": "string"}, "to": {"type": "string"}},
                "required": ["from", "to"]
            })),
    )
    .tool(
        tool("on_failure")
            .read()
            .describe("What a run does after its turn's model job ended without an answer.")
            .input(json!({
                "type": "object",
                "properties": {
                    "state": {"type": "string"},
                    "error": {"type": "string"},
                    "failures": {"type": "integer"},
                    "index": {"type": "integer"},
                    "models": {"type": "array", "items": {"type": "string"}}
                },
                "required": ["state", "failures", "models"]
            })),
    )
    .tool(
        tool("request")
            .read()
            .describe("The Messages request body of a run's next turn, or of its last turn.")
            .input(json!({
                "type": "object",
                "properties": {
                    "role": {"type": "string"},
                    "model": {"type": "string"},
                    "system": {"type": "string"},
                    "tools": {"type": "array"},
                    "repo_map": {"type": "string"},
                    "messages": messages,
                    "last_turn": {"type": "boolean"}
                },
                "required": ["role", "model", "system", "messages"]
            })),
    )
    .tool(
        tool("compaction")
            .read()
            .describe(
                "Whether a transcript needs compacting, where to cut it and the summary request.",
            )
            .input(json!({
                "type": "object",
                "properties": {
                    "model": {"type": "string"},
                    "usage": {"type": "object"},
                    "messages": messages,
                    "keep_last": {"type": "integer"}
                },
                "required": ["model", "usage", "messages"]
            })),
    )
    .tool(
        tool("compacted")
            .read()
            .describe("The messages after compaction: the summary, then the kept tail.")
            .input(json!({
                "type": "object",
                "properties": {"summary": {"type": "string"}, "kept": messages},
                "required": ["summary", "kept"]
            })),
    )
    .tool(
        tool("repair")
            .read()
            .describe(
                "A transcript with trailing thinking repaired, or every thinking block stripped.",
            )
            .input(json!({
                "type": "object",
                "properties": {"messages": messages, "strip_thinking": {"type": "boolean"}},
                "required": ["messages"]
            })),
    )
    .tool(
        tool("results")
            .read()
            .describe("A turn's tool calls, and the user message that answers them, cut to size.")
            .input(json!({
                "type": "object",
                "properties": {
                    "content": {"type": "array"},
                    "results": {"type": "array"}
                }
            })),
    )
    .tool(
        tool("notes")
            .read()
            .describe("Where queued notes and events go before a turn.")
            .input(json!({
                "type": "object",
                "properties": {
                    "last": {"type": "object"},
                    "notes": {"type": "array", "items": {"type": "string"}}
                },
                "required": ["notes"]
            })),
    )
    .tool(
        tool("branch_restack")
            .read()
            .describe(
                "Check a `branch_restack` input and answer the script that rebases onto main.",
            )
            .input(json!({"type": "object", "properties": {"input": {"type": "object"}}})),
    )
    .tool(
        tool("branch_combine")
            .read()
            .describe(
                "Check a `branch_combine` input and ownership; answer the listing script, or \
                 with the listing's output the cherry-pick plan and its script.",
            )
            .input(json!({
                "type": "object",
                "properties": {
                    "input": {"type": "object"},
                    "own": {"type": "string"},
                    "children": {"type": "array"},
                    "listing": {"type": "string"}
                },
                "required": ["input", "own"]
            })),
    )
    .tool(
        tool("branch_outcome")
            .read()
            .describe("Read a branch script's answer: its exit code and any conflict.")
            .input(json!({
                "type": "object",
                "properties": {"tool": {"type": "string"}, "answer": {"type": "string"}},
                "required": ["tool", "answer"]
            })),
    )
    .tool(
        tool("start")
            .write()
            .describe("Start an AI agent run on a brief, spending model tokens.")
            .input(json!({"type": "object"})),
    )
    .tool(
        tool("stop")
            .write()
            .describe("Stop a run that has not ended.")
            .input(json!({
                "type": "object",
                "properties": {"run": {"type": "string"}},
                "required": ["run"]
            })),
    )
    .tool(
        tool("push")
            .write()
            .describe("Push a run's checkout to its own branch, forced after a restack or combine.")
            .input(json!({
                "type": "object",
                "properties": {"run": {"type": "string"}, "force": {"type": "boolean"}},
                "required": ["run"]
            })),
    )
    .write(
        write("start")
            .summary("Start a run of a role on a brief, within a cost budget.")
            .change(json!({
                "type": "object",
                "properties": {
                    "role": {"type": "string"},
                    "brief": {"type": "string"},
                    "budget_micros": {"type": "integer"},
                    "parent": {"type": "string"}
                },
                "required": ["role", "brief", "budget_micros"]
            }))
            .effects(&[Effect::Create, Effect::Spend])
            .delegable(&["role", "budget_micros"]),
    )
    .write(
        write("stop")
            .summary("End a run as stopped.")
            .effects(&[Effect::Update])
            .delegable(&["run"]),
    )
    .write(
        write("push")
            .summary("Move a run's own branch to its checkout's head.")
            .effects(&[Effect::Update])
            .delegable(&["run"]),
    )
    .problem(code(codes::INVALID).summary("an input is not what the tool takes"))
    .problem(code(codes::REFUSED).summary("the run may not do this to these branches"))
    .placement(Placement::Inline)
}

/// The pure tools of `agents`.
pub struct Agents;

#[derive(Deserialize)]
struct JobArgs {
    state: Job,
    #[serde(default)]
    elapsed_ms: i64,
}

#[derive(Deserialize)]
struct NextArgs {
    state: State,
    #[serde(default)]
    stop_asked: bool,
    #[serde(default)]
    paused: bool,
    #[serde(default)]
    job: Option<JobArgs>,
    #[serde(default)]
    calls: Vec<Call>,
    #[serde(default)]
    turns: u32,
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default)]
    reported: Option<State>,
    #[serde(default)]
    nudges: u32,
    #[serde(default)]
    user_last: bool,
    #[serde(default)]
    last_turn: bool,
    #[serde(default)]
    waiting: Option<Wait>,
}

#[derive(Deserialize)]
struct TransitionArgs {
    from: State,
    to: State,
}

#[derive(Deserialize)]
struct FailureArgs {
    state: String,
    #[serde(default)]
    error: String,
    failures: u32,
    #[serde(default)]
    index: usize,
    models: Vec<String>,
}

#[derive(Deserialize)]
struct RequestArgs {
    role: Role,
    model: String,
    system: String,
    #[serde(default)]
    tools: Vec<Value>,
    #[serde(default)]
    repo_map: String,
    messages: Vec<Value>,
    #[serde(default)]
    last_turn: bool,
}

#[derive(Deserialize)]
struct CompactionArgs {
    model: String,
    usage: Value,
    messages: Vec<Value>,
    #[serde(default = "keep_tail")]
    keep_last: usize,
}

fn keep_tail() -> usize {
    transcript::KEEP_TAIL
}

#[derive(Deserialize)]
struct CompactedArgs {
    summary: String,
    kept: Vec<Value>,
}

#[derive(Deserialize)]
struct RepairArgs {
    messages: Vec<Value>,
    #[serde(default)]
    strip_thinking: bool,
}

#[derive(Deserialize)]
struct ResultArgs {
    id: String,
    text: String,
    #[serde(default)]
    error: bool,
    #[serde(default)]
    saved_at: Option<String>,
}

#[derive(Deserialize)]
struct ResultsArgs {
    #[serde(default)]
    content: Value,
    #[serde(default)]
    results: Vec<ResultArgs>,
}

#[derive(Deserialize)]
struct NotesArgs {
    #[serde(default)]
    last: Option<Value>,
    notes: Vec<String>,
}

#[derive(Deserialize)]
struct RestackArgs {
    #[serde(default = "empty_object")]
    input: Value,
}

fn empty_object() -> Value {
    json!({})
}

#[derive(Deserialize)]
struct CombineArgs {
    input: Value,
    own: String,
    #[serde(default)]
    children: Value,
    #[serde(default)]
    listing: Option<String>,
}

#[derive(Deserialize)]
struct OutcomeArgs {
    tool: String,
    answer: String,
}

impl Pure for Agents {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "next" => {
                let a: NextArgs = args(input)?;
                let view = View {
                    state: a.state,
                    stop_asked: a.stop_asked,
                    paused: a.paused,
                    job: a.job.map(|j| (j.state, j.elapsed_ms)),
                    calls: &a.calls,
                    turns: a.turns,
                    stop_reason: a.stop_reason.as_deref(),
                    reported: a.reported,
                    nudges: a.nudges,
                    user_last: a.user_last,
                    last_turn: a.last_turn,
                    waiting: a.waiting.as_ref(),
                };
                output(&action_json(&run::next(&view)))
            }
            "transition" => {
                let a: TransitionArgs = args(input)?;
                output(&json!({"allowed": run::allowed(a.from, a.to)}))
            }
            "on_failure" => {
                let a: FailureArgs = args(input)?;
                if a.index >= a.models.len() {
                    return Err(invalid("`index` is not a place in `models`"));
                }
                let models: Vec<&str> = a.models.iter().map(String::as_str).collect();
                let r = run::on_failure(&a.state, &a.error, a.failures, a.index, &models);
                output(&r)
            }
            "request" => {
                let a: RequestArgs = args(input)?;
                let spec = transcript::Spec {
                    role: a.role,
                    model: &a.model,
                    system: &a.system,
                    tools: &a.tools,
                    repo_map: &a.repo_map,
                };
                let body = if a.last_turn {
                    transcript::last_turn_request(&spec, &a.messages)
                } else {
                    transcript::request(&spec, &a.messages)
                };
                output(&body)
            }
            "compaction" => {
                let a: CompactionArgs = args(input)?;
                let needs = transcript::needs_compaction(&a.usage);
                let cut = needs
                    .then(|| transcript::cut_point(&a.messages, a.keep_last))
                    .flatten();
                let request = cut.map(|i| transcript::summary_request(&a.model, &a.messages[..i]));
                output(&json!({
                    "input_tokens": transcript::input_tokens(&a.usage),
                    "needs": needs,
                    "cut": cut,
                    "request": request,
                }))
            }
            "compacted" => {
                let a: CompactedArgs = args(input)?;
                output(&json!({"messages": transcript::compacted(&a.summary, &a.kept)}))
            }
            "repair" => {
                let a: RepairArgs = args(input)?;
                let messages = if a.strip_thinking {
                    transcript::strip_thinking(&a.messages)
                } else {
                    transcript::repair_transcript(&a.messages)
                };
                output(&json!({"messages": messages}))
            }
            "results" => {
                let a: ResultsArgs = args(input)?;
                let calls: Vec<Value> = transcript::tool_uses(&a.content)
                    .into_iter()
                    .map(|(id, name, input)| json!({"id": id, "name": name, "input": input}))
                    .collect();
                let results: Vec<(String, String, bool)> = a
                    .results
                    .iter()
                    .map(|r| {
                        let text = transcript::cut(&r.text, r.saved_at.as_deref());
                        (r.id.clone(), text, r.error)
                    })
                    .collect();
                let message = (!results.is_empty()).then(|| transcript::results_message(&results));
                output(&json!({"calls": calls, "message": message}))
            }
            "notes" => {
                let a: NotesArgs = args(input)?;
                let (message, replaces) = transcript::with_notes(a.last.as_ref(), &a.notes);
                output(&json!({"message": message, "replaces": replaces}))
            }
            "branch_restack" => {
                let a: RestackArgs = args(input)?;
                branches::check_restack(&a.input)?;
                output(&json!({"script": branches::restack_script()}))
            }
            "branch_combine" => {
                let a: CombineArgs = args(input)?;
                let names = branches::parse_combine(&a.input)?;
                branches::check_ownership(&a.own, &a.children, &names)?;
                match a.listing {
                    None => output(&json!({
                        "branches": names,
                        "script": branches::list_script(&a.own, &names),
                    })),
                    Some(text) => {
                        let listing = branches::parse_listing(&text, &names);
                        let plan = branches::plan(&a.own, &names, &listing)?;
                        let script = branches::combine_script(&plan);
                        let plan: Vec<Value> = plan
                            .into_iter()
                            .map(|(b, c)| json!({"branch": b, "commits": c}))
                            .collect();
                        output(&json!({"plan": plan, "script": script}))
                    }
                }
            }
            "branch_outcome" => {
                let a: OutcomeArgs = args(input)?;
                let exit = branches::parse_exit(&a.answer);
                let conflict = branches::parse_conflicts(&a.answer);
                let text = conflict
                    .as_ref()
                    .map(|c| branches::conflict_text(&a.tool, c));
                output(&json!({
                    "exit": exit,
                    "done": a.answer.contains(branches::DONE_MARK),
                    "conflict": conflict.map(|c| json!({"branch": c.branch, "paths": c.paths})),
                    "text": text,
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
}
