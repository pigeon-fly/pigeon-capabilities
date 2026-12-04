//! ci: the CI domain's pure core. A repository's `.pigeon/ci.toml` names its jobs
//! ([`config`]); a job's needs map to a runner class and a connector's offers cover it or not
//! ([`class`]); routing picks the connector ([`route`]); a job's states move on reports,
//! deadlines and cancels ([`state`]). The host runs the gateway, the scheduler and the
//! connectors' I/O.
#![forbid(unsafe_code)]

pub mod class;
pub mod config;
pub mod route;
pub mod state;

use pigeon_kit::declare::{Effect, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Address, Declaration, Env, Placement, Problem, Problems, Pure, Subject, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use class::{Class, Offered, Size};
pub use config::{Config, Job, Needs};
pub use route::{Availability, Pick, Routed};
pub use state::{Next, Report, State};

/// The problem codes `ci` answers with.
pub mod codes {
    use pigeon_kit::Code;

    /// `.pigeon/ci.toml` or a job's needs break the rules.
    pub const CONFIG: Code = Code::new("ci.config");
    /// No class or offer covers the job.
    pub const UNCOVERED: Code = Code::new("ci.uncovered");
    /// No connector can run the job: each one's reason is in the problem's data.
    pub const REFUSED: Code = Code::new("ci.refused");
    /// An input is not what a tool takes (a state's name, a commit id).
    pub const INVALID: Code = Code::new("ci.invalid");
}

pub(crate) fn bad_config(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::CONFIG, message))
}

pub(crate) fn uncovered(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::UNCOVERED, message))
}

fn invalid(message: impl Into<String>, at: &str) -> Problems {
    Problems::one(Problem::error(codes::INVALID, message).at_path(at.to_string()))
}

/// The messages of `p`, joined: a reason in a list of reasons.
pub fn message(p: &Problems) -> String {
    p.iter()
        .map(|p| p.message.as_str())
        .collect::<Vec<_>>()
        .join("; ")
}

/// What a `ci.submit` subject carries: one job of a repository at one commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Submit {
    pub repo: String,
    pub commit: String,
    /// The job's name in `.pigeon/ci.toml`.
    pub job: String,
    /// The class it asks for, such as `linux-amd64-small`.
    pub class: String,
    pub timeout_min: u32,
    /// Whether its script gets its job token.
    pub token: bool,
}

/// The `ci.submit` subject for job `name` of `config` at `commit`: what an approval to spend
/// runner minutes on it is for.
pub fn submit_subject(
    space: &str,
    repo: &str,
    commit: &str,
    config: &Config,
    name: &str,
) -> Result<Subject, Problems> {
    if commit.len() != 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("`commit` is not a full commit id", "commit"));
    }
    let job = config
        .jobs
        .get(name)
        .ok_or_else(|| invalid(format!("no job `{name}` in {}", config::PATH), "job"))?;
    let change = Submit {
        repo: repo.to_string(),
        commit: commit.to_string(),
        job: name.to_string(),
        class: class::class_for(&job.needs)?.name(),
        timeout_min: job.timeout_min,
        token: job.token,
    };
    Subject::typed(Address::new(space, "ci", "submit"), &change)
}

/// What `ci` is: its tools, writes and problems.
pub fn declaration() -> Declaration {
    Declaration::new(
        "ci",
        "CI jobs: a repository's job file, runner classes, routing to connectors and a job's states.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("config")
            .read()
            .shareable()
            .describe("Read and check `.pigeon/ci.toml`: its jobs, each with its class.")
            .input(json!({
                "type": "object",
                "properties": {"text": {"type": "string"}},
                "required": ["text"]
            })),
    )
    .tool(
        tool("route")
            .read()
            .describe("Rank the connectors that can run a job, and pick one now if any has room.")
            .input(json!({
                "type": "object",
                "properties": {
                    "needs": {"type": "object"},
                    "timeout_min": {"type": "integer"},
                    "pin": {"type": "string"},
                    "retry_on": {"type": "string"},
                    "exclude": {"type": "array", "items": {"type": "string"}},
                    "fallback": {"type": "boolean"},
                    "candidates": {"type": "array"}
                },
                "required": ["candidates"]
            })),
    )
    .tool(
        tool("job_next")
            .read()
            .describe("What a report, a passed deadline or a cancel does to a job in a state.")
            .input(json!({
                "type": "object",
                "properties": {
                    "state": {"type": "string"},
                    "attempt": {"type": "integer"},
                    "report": {"type": "object"},
                    "deadline": {"type": "boolean"},
                    "cancel": {"type": "boolean"}
                },
                "required": ["state"]
            })),
    )
    .tool(
        tool("submit_plan")
            .read()
            .describe("The `ci.submit` subject for one job of a repository at a commit.")
            .input(json!({
                "type": "object",
                "properties": {
                    "space": {"type": "string"},
                    "repo": {"type": "string"},
                    "commit": {"type": "string"},
                    "config": {"type": "string"},
                    "job": {"type": "string"}
                },
                "required": ["space", "repo", "commit", "config", "job"]
            })),
    )
    .tool(
        tool("submit")
            .write()
            .describe("Queue an approved job: route it and run it on a connector.")
            .input(json!({"type": "object"})),
    )
    .tool(
        tool("cancel")
            .write()
            .describe("Cancel a job that has not finished.")
            .input(json!({
                "type": "object",
                "properties": {"job_id": {"type": "string"}},
                "required": ["job_id"]
            })),
    )
    .write(
        write("submit")
            .summary("Run one job of a repository at a commit, spending runner minutes.")
            .change(json!({
                "type": "object",
                "properties": {
                    "repo": {"type": "string"},
                    "commit": {"type": "string"},
                    "job": {"type": "string"},
                    "class": {"type": "string"},
                    "timeout_min": {"type": "integer"},
                    "token": {"type": "boolean"}
                },
                "required": ["repo", "commit", "job", "class", "timeout_min", "token"]
            }))
            .effects(&[Effect::Create, Effect::Spend])
            .delegable(&["job", "class"]),
    )
    .write(
        write("cancel")
            .summary("Stop a job before it finishes.")
            .effects(&[Effect::Update])
            .delegable(&["job_id"]),
    )
    .problem(code(codes::CONFIG).summary("the job file or a job's needs break the rules"))
    .problem(code(codes::UNCOVERED).summary("no class or offer covers the job"))
    .problem(code(codes::REFUSED).summary("no connector can run the job"))
    .problem(code(codes::INVALID).summary("an input is not what the tool takes"))
    .placement(Placement::Inline)
}

/// `ci` as a pure capability.
pub struct Ci;

#[derive(Deserialize)]
struct ConfigArgs {
    text: String,
}

#[derive(Deserialize)]
struct CandidateArgs {
    name: String,
    #[serde(default)]
    rank: u32,
    offers: Vec<Offered>,
    #[serde(default)]
    availability: Availability,
}

#[derive(Deserialize)]
struct RouteArgs {
    #[serde(default)]
    needs: Option<Needs>,
    #[serde(default)]
    timeout_min: Option<u32>,
    #[serde(default)]
    pin: Option<String>,
    #[serde(default)]
    retry_on: Option<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    fallback: bool,
    candidates: Vec<CandidateArgs>,
}

#[derive(Deserialize)]
struct NextArgs {
    state: String,
    #[serde(default = "one")]
    attempt: u32,
    #[serde(default)]
    report: Option<Report>,
    #[serde(default)]
    deadline: bool,
    #[serde(default)]
    cancel: bool,
}

fn one() -> u32 {
    1
}

#[derive(Deserialize)]
struct SubmitArgs {
    space: String,
    repo: String,
    commit: String,
    config: String,
    job: String,
}

fn route_tool(a: RouteArgs) -> Result<Value, Problems> {
    let needs = a.needs.unwrap_or_default();
    config::check_needs(&needs)?;
    let ask = route::Ask {
        needs: &needs,
        timeout_min: a.timeout_min.unwrap_or(config::DEFAULT_TIMEOUT_MIN),
        pin: a.pin.as_deref(),
        exclude: &a.exclude,
        retry_on: a.retry_on.as_deref(),
    };
    let candidates: Vec<route::Candidate<'_>> = a
        .candidates
        .iter()
        .map(|c| route::Candidate {
            name: &c.name,
            rank: c.rank,
            offers: &c.offers,
            availability: c.availability,
        })
        .collect();
    match route::route(&ask, &candidates) {
        Ok(routed) => {
            let chosen = route::choose(&routed, a.fallback).map(|p| p.connector.clone());
            Ok(json!({ "routed": routed, "chosen": chosen }))
        }
        Err(ruled_out) => {
            let reasons: serde_json::Map<String, Value> = ruled_out
                .into_iter()
                .map(|(name, why)| (name, Value::String(why)))
                .collect();
            Err(Problems::one(
                Problem::error(codes::REFUSED, "no connector can run the job")
                    .with("ruled_out", Value::Object(reasons)),
            ))
        }
    }
}

impl Pure for Ci {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "config" => {
                let a: ConfigArgs = args(input)?;
                let c = config::parse(&a.text)?;
                let classes: serde_json::Map<String, Value> = c
                    .jobs
                    .iter()
                    .map(|(n, j)| {
                        let class = class::class_for(&j.needs).map(|c| c.name()).ok();
                        (n.clone(), json!(class))
                    })
                    .collect();
                output(&json!({ "jobs": c.jobs, "classes": classes }))
            }
            "route" => route_tool(args(input)?),
            "job_next" => {
                let a: NextArgs = args(input)?;
                let s = State::parse(&a.state)
                    .ok_or_else(|| invalid(format!("no state `{}`", a.state), "state"))?;
                let next = match (&a.report, a.deadline, a.cancel) {
                    (_, _, true) => state::on_cancel(s),
                    (last, true, false) => state::on_deadline(s, last.as_ref()),
                    (Some(r), false, false) => state::on_report(s, a.attempt, r),
                    (None, false, false) => {
                        return Err(invalid("give a report, `deadline` or `cancel`", "report"));
                    }
                };
                output(&next)
            }
            "submit_plan" => {
                let a: SubmitArgs = args(input)?;
                let c = config::parse(&a.config)?;
                let subject = submit_subject(&a.space, &a.repo, &a.commit, &c, &a.job)?;
                output(&json!({ "subject": subject }))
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
