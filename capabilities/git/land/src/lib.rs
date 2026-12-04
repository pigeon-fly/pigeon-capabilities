//! git.land: landings of agents' branches on main, described as `git.land` subjects.
//!
//! A landing is checked, tested, approved where the policy asks, merged and deployed. This
//! crate holds the pure parts: the workers map that classifies a landing's paths
//! ([`workers`]), the landing's states and the moves between them and the guarded paths
//! ([`state`]), the deploy lanes ([`lanes`]), and the subject a landing is approved as
//! ([`subject`]). The host reads refs and blobs, runs CI and moves main; it hands this crate
//! what it saw and does what it answers.
#![forbid(unsafe_code)]

pub mod lanes;
pub mod state;
pub mod workers;

use pigeon_kit::declare::{Effect, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Address, Declaration, Env, Placement, Problem, Problems, Pure, Subject, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use lanes::{Deploy, DeployState, Merged, Start};
pub use state::{GatedChange, Needs, Seen, State};
pub use workers::{Affected, Map, Overlap, Worker};

/// The problem codes `git.land` answers with.
pub mod codes {
    use pigeon_kit::Code;

    /// The workers map does not parse or breaks its rules.
    pub const MAP: Code = Code::new("git.land.map");
    /// The branch may not land: outside the agents' namespaces, or not a valid name.
    pub const BRANCH: Code = Code::new("git.land.branch");
    /// An input is not what a landing takes (a commit id, a state's name).
    pub const INVALID: Code = Code::new("git.land.invalid");
    /// The landing changes nothing.
    pub const EMPTY: Code = Code::new("git.land.empty");
}

fn invalid(message: impl Into<String>, at: &str) -> Problems {
    Problems::one(Problem::error(codes::INVALID, message).at_path(at.to_string()))
}

/// Whether `s` is a full commit id: 40 lowercase hex digits.
pub fn is_commit(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// What a `git.land` subject carries: the landing an approval is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// The branch's full ref (`refs/heads/claude/x`).
    pub branch: String,
    /// The commit that lands.
    pub commit: String,
    /// The commit on main the branch was laid onto.
    pub base: String,
    /// Every path the landing changes, sorted.
    pub changed: Vec<String>,
    /// The guarded paths among them ([`state::GUARDED`]).
    pub guarded: Vec<String>,
    /// The digest of the change to the guarded paths ([`state::gated_digest`]); `None` when it
    /// changes none. An approval holds across the Lander's rebase only while this is equal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gated_digest: Option<String>,
    /// What the guarded changes need by default; `policy`'s rules decide.
    pub needs: Needs,
}

/// What a host hands [`subject`]: a landing as it saw it.
#[derive(Debug, Clone, Deserialize)]
pub struct Landing {
    /// The space it lands in.
    pub space: String,
    /// The branch, as given (`claude/x`, `codex/x` or a full ref).
    pub branch: String,
    pub commit: String,
    pub base: String,
    /// Main's tip when the subject is made: the subject observes it.
    pub main: String,
    /// The paths it changes.
    pub changed: Vec<String>,
    /// Every guarded file it changes, before and after ([`GatedChange`]).
    #[serde(default)]
    pub gated: Vec<GatedChange>,
}

/// The `git.land` subject for a landing, observed on main's tip, and the lines that show it to
/// the person.
pub fn subject(l: &Landing) -> Result<(Subject, Vec<String>), Problems> {
    let branch = state::branch_ref(&l.branch)?;
    for (at, id) in [("commit", &l.commit), ("base", &l.base), ("main", &l.main)] {
        if !is_commit(id) {
            return Err(invalid(format!("`{at}` is not a full commit id"), at));
        }
    }
    let mut changed: Vec<String> = l.changed.clone();
    changed.sort();
    changed.dedup();
    if changed.is_empty() {
        return Err(Problems::one(
            Problem::error(codes::EMPTY, "the landing changes no path").at_path("changed"),
        ));
    }
    let paths: Vec<&str> = changed.iter().map(String::as_str).collect();
    let guarded = state::guarded_in(&paths);
    let needs = state::needs(&guarded);
    let gated_digest = (!guarded.is_empty()).then(|| state::gated_digest(&l.gated));
    let change = Change {
        branch,
        commit: l.commit.clone(),
        base: l.base.clone(),
        changed,
        guarded: guarded.iter().map(|g| (*g).to_string()).collect(),
        gated_digest,
        needs,
    };
    let lines = summary_lines(&change);
    let subject = Subject::typed(Address::new(&l.space, "git.land", "land"), &change)?
        .observed("branch.main", l.main.as_str());
    Ok((subject, lines))
}

/// The lines that show a landing to the person.
pub fn summary_lines(c: &Change) -> Vec<String> {
    let short = |id: &str| id.chars().take(12).collect::<String>();
    let name = c.branch.trim_start_matches("refs/heads/");
    let mut lines = vec![format!(
        "Land {name} at {} onto main ({} paths changed).",
        short(&c.commit),
        c.changed.len()
    )];
    if !c.needs.passkey.is_empty() {
        lines.push(format!(
            "Changes the policy, which waits for your passkey: {}.",
            c.needs.passkey.join(", ")
        ));
    }
    if !c.needs.delegate.is_empty() {
        lines.push(format!(
            "Changes the gate, which your delegate approves: {}.",
            c.needs.delegate.join(", ")
        ));
    }
    lines
}

/// What `git.land` is: its tools, writes, options and problems.
pub fn declaration() -> Declaration {
    Declaration::new(
        "git.land",
        "Landings of agents' branches on main: the workers map, states, deploy lanes and the subject a landing is approved as.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("map")
            .read()
            .shareable()
            .describe("Parse and check `ci/workers.toml`: the map, its scripts and its vocabulary for the privacy scanner.")
            .input(json!({
                "type": "object",
                "properties": {"text": {"type": "string"}},
                "required": ["text"]
            })),
    )
    .tool(
        tool("classify")
            .read()
            .shareable()
            .describe("Classify a landing's changed paths by main's map: Workers, deploy order, guarded paths and what they need; with `main_moved`, whether it is tested again.")
            .input(json!({
                "type": "object",
                "properties": {
                    "map": {"type": "string"},
                    "branch_map": {"type": "string"},
                    "changed": {"type": "array", "items": {"type": "string"}},
                    "main_moved": {"type": "array", "items": {"type": "string"}}
                },
                "required": ["map", "changed"]
            })),
    )
    .tool(
        tool("branch_ref")
            .read()
            .describe("The full ref of a branch that may land, or why it may not.")
            .input(json!({
                "type": "object",
                "properties": {"branch": {"type": "string"}},
                "required": ["branch"]
            })),
    )
    .tool(
        tool("next")
            .read()
            .describe("The state a landing moves to on what the gateway saw; null when nothing changes.")
            .input(json!({
                "type": "object",
                "properties": {
                    "state": {"type": "string"},
                    "needs_approval": {"type": "boolean"},
                    "seen": {"type": "object"}
                },
                "required": ["state", "seen"]
            })),
    )
    .tool(
        tool("lanes")
            .read()
            .describe("The deploys the lanes start next, and what each merged landing has come to.")
            .input(json!({
                "type": "object",
                "properties": {
                    "core": {"type": "string"},
                    "landings": {"type": "array"},
                    "deploys": {"type": "array"},
                    "held": {"type": "array", "items": {"type": "string"}}
                },
                "required": ["landings", "deploys"]
            })),
    )
    .tool(
        tool("subject")
            .read()
            .describe("The `git.land` subject a landing is approved as, observed on main's tip, with the lines that show it.")
            .input(json!({
                "type": "object",
                "properties": {
                    "space": {"type": "string"},
                    "branch": {"type": "string"},
                    "commit": {"type": "string"},
                    "base": {"type": "string"},
                    "main": {"type": "string"},
                    "changed": {"type": "array", "items": {"type": "string"}},
                    "gated": {"type": "array"}
                },
                "required": ["space", "branch", "commit", "base", "main", "changed"]
            })),
    )
    .tool(
        tool("land")
            .write()
            .describe("Land an approved branch: test, merge onto main by compare-and-swap, deploy its lanes.")
            .input(json!({"type": "object"})),
    )
    .write(
        write("land")
            .summary("Move main to a tested branch and deploy the Workers it affects.")
            .change(json!({
                "type": "object",
                "properties": {
                    "branch": {"type": "string"},
                    "commit": {"type": "string"},
                    "base": {"type": "string"},
                    "changed": {"type": "array", "items": {"type": "string"}},
                    "guarded": {"type": "array", "items": {"type": "string"}},
                    "gated_digest": {"type": "string"},
                    "needs": {"type": "object"}
                },
                "required": ["branch", "commit", "base", "changed", "guarded", "needs"]
            }))
            .effects(&[Effect::Update]),
    )
    .problem(code(codes::MAP).summary("the workers map does not parse or breaks its rules"))
    .problem(code(codes::BRANCH).summary("the branch may not land"))
    .problem(code(codes::INVALID).summary("an input is not what a landing takes"))
    .problem(code(codes::EMPTY).summary("the landing changes nothing"))
    .placement(Placement::Inline)
}

/// `git.land` as a pure capability.
pub struct Land;

#[derive(Deserialize)]
struct MapArgs {
    text: String,
}

#[derive(Deserialize)]
struct ClassifyArgs {
    map: String,
    #[serde(default)]
    branch_map: Option<String>,
    changed: Vec<String>,
    #[serde(default)]
    main_moved: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct BranchArgs {
    branch: String,
}

#[derive(Deserialize)]
struct NextArgs {
    state: String,
    #[serde(default)]
    needs_approval: bool,
    seen: Seen,
}

#[derive(Deserialize)]
struct LanesArgs {
    #[serde(default)]
    core: Option<String>,
    landings: Vec<Merged>,
    deploys: Vec<Deploy>,
    #[serde(default)]
    held: Vec<String>,
}

fn classify(a: &ClassifyArgs) -> Result<Value, Problems> {
    let main = workers::parse(&a.map)?;
    let (map, added) = match &a.branch_map {
        Some(text) => main.with_added(&workers::parse(text)?),
        None => (main, Vec::new()),
    };
    let changed: Vec<&str> = a.changed.iter().map(String::as_str).collect();
    let affected = map.classify(&changed);
    let order: Vec<&str> = map
        .deploy_order(&affected)
        .iter()
        .map(|w| w.name.as_str())
        .collect();
    let guarded = state::guarded_in(&changed);
    let needs = state::needs(&guarded);
    let overlap = a.main_moved.as_ref().map(|moved| {
        let moved: Vec<&str> = moved.iter().map(String::as_str).collect();
        map.overlap(&changed, &moved)
    });
    Ok(json!({
        "affected": affected,
        "deploy_order": order,
        "added_workers": added,
        "guarded": guarded,
        "needs": needs,
        "overlap": overlap,
    }))
}

impl Pure for Land {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "map" => {
                let a: MapArgs = args(input)?;
                let map = workers::parse(&a.text)?;
                let (ids, paths) = map.vocabulary();
                output(&json!({
                    "map": map,
                    "scripts": map.scripts(),
                    "vocabulary": {"ids": ids, "paths": paths},
                }))
            }
            "classify" => {
                let a: ClassifyArgs = args(input)?;
                output(&classify(&a)?)
            }
            "branch_ref" => {
                let a: BranchArgs = args(input)?;
                output(&json!({ "ref": state::branch_ref(&a.branch)? }))
            }
            "next" => {
                let a: NextArgs = args(input)?;
                let from = State::named(&a.state)
                    .ok_or_else(|| invalid(format!("no state `{}`", a.state), "state"))?;
                let to = state::next(from, a.needs_approval, &a.seen);
                output(&json!({ "state": to.map(State::name) }))
            }
            "lanes" => {
                let a: LanesArgs = args(input)?;
                let core = a.core.as_deref().unwrap_or(workers::CORE);
                let held: Vec<&str> = a.held.iter().map(String::as_str).collect();
                let starts = lanes::starts(core, &a.landings, &a.deploys, &held);
                let outcomes: serde_json::Map<String, Value> = a
                    .landings
                    .iter()
                    .map(|l| (l.id.clone(), json!(lanes::outcome(l, &a.deploys))))
                    .collect();
                output(&json!({ "starts": starts, "outcomes": outcomes }))
            }
            "subject" => {
                let l: Landing = args(input)?;
                let (subject, lines) = subject(&l)?;
                output(&json!({ "subject": subject, "lines": lines }))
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
