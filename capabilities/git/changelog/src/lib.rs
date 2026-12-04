//! git.changelog: the changelog of main, made after the fact from git history.
//!
//! Ported from the platform's `pigeon_core::changelog` and the pure parts of its `changelog`
//! capability: one entry per commit on main's first-parent line, grouped by UTC date, newest
//! first, with the landing id when a land note names the commit. The host fetches commits
//! (with `tree:0`) and the notes, and stores the state and the Markdown; [`plan`] says what to
//! fetch and [`advance`] makes the new state from what was fetched.
#![forbid(unsafe_code)]

pub mod changelog;

use std::collections::BTreeMap;

use pigeon_git::pack::{self, Objects};
use pigeon_kit::declare::{Effect, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use changelog::{
    Entry, State, VERSION, date_utc, landing_of, newest_days, render, subject, walk,
};

/// The ref the Lander's landing notes live under.
pub const NOTES_REF: &str = "refs/notes/land";

/// The problem codes of `git.changelog`.
pub mod codes {
    use pigeon_kit::Code;
    /// The history does not read as a changelog: no committer time, a loop, a stop not met.
    pub const HISTORY: Code = Code::new("git.changelog.history");
    /// A commit or tree it needs was not fetched.
    pub const MISSING: Code = Code::new("git.changelog.missing");
}

/// A `git.changelog.history` problem.
pub fn history_problem(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::HISTORY, message))
}

/// A `git.changelog.missing` problem.
pub fn missing(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::MISSING, message))
}

/// What to fetch to bring a stored changelog up to `tip`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "plan", rename_all = "snake_case")]
pub enum Plan {
    /// The stored state is at the tip already.
    UpToDate,
    /// Fetch the tip's commits the stored main does not have (`haves`).
    Since { have: String },
    /// Fetch all of main's commits: nothing is stored, it is of another version, or a full
    /// rebuild was asked.
    Full,
}

/// What to fetch, given the stored state (if any), main's tip and whether a full rebuild was
/// asked.
pub fn plan(stored: Option<&State>, tip: &str, full: bool) -> Plan {
    match stored.filter(|s| !full && s.version == VERSION) {
        Some(s) if s.main == tip => Plan::UpToDate,
        Some(s) => Plan::Since {
            have: s.main.clone(),
        },
        None => Plan::Full,
    }
}

/// A changelog brought up to a tip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Advanced {
    pub state: State,
    /// Entries added by this run.
    pub added: usize,
    /// Whether it was made from all of main's history.
    pub rebuilt: bool,
}

/// The new state from the stored one and the commits fetched per [`plan`]. When the stored
/// main is no longer on main's first-parent line (a force-push), this is a
/// `git.changelog.history` problem and the host fetches everything ([`Plan::Full`]) and calls
/// again with no stored state.
pub fn advance(stored: Option<State>, tip: &str, fetched: &Objects) -> Result<Advanced, Problems> {
    match stored.filter(|s| s.version == VERSION) {
        Some(s) if s.main == tip => Ok(Advanced {
            state: s,
            added: 0,
            rebuilt: false,
        }),
        Some(s) => {
            let mut new = walk(fetched, tip, Some(&s.main))?;
            let added = new.len();
            new.extend(s.entries);
            Ok(Advanced {
                state: State {
                    version: VERSION,
                    main: tip.to_owned(),
                    entries: new,
                },
                added,
                rebuilt: false,
            })
        }
        None => {
            let entries = walk(fetched, tip, None)?;
            Ok(Advanced {
                added: entries.len(),
                state: State {
                    version: VERSION,
                    main: tip.to_owned(),
                    entries,
                },
                rebuilt: true,
            })
        }
    }
}

/// Commit id to landing id.
pub type Landings = BTreeMap<String, String>;

/// Commit id to landing id, from the notes commit `notes` (at [`NOTES_REF`]): a flat tree whose
/// entries are named by commit id, each blob a land note.
pub fn landings(objects: &Objects, notes: &str) -> Result<Landings, Problems> {
    let body = match objects.by_id.get(notes) {
        Some((1, body)) => body,
        _ => return Err(missing(format!("notes commit {notes} was not fetched"))),
    };
    let tree = pack::commit_tree(body)?;
    let entries = match objects.by_id.get(&tree) {
        Some((2, data)) => pack::tree_entries(data)?,
        _ => return Err(missing(format!("notes tree {tree} was not fetched"))),
    };
    let mut map = BTreeMap::new();
    for e in entries {
        if let Some((3, blob)) = objects.by_id.get(&e.id)
            && let Some(id) = landing_of(&String::from_utf8_lossy(blob))
        {
            map.insert(e.name.to_ascii_lowercase(), id);
        }
    }
    Ok(map)
}

/// Whether `event`, an Artifacts push event, moved `refs/heads/<branch>` or the landing notes
/// of `repo`.
pub fn wants_event(repo: &str, branch: &str, event: &Value) -> bool {
    let p = event.get("payload").unwrap_or(event);
    let r#ref = p["ref"].as_str().unwrap_or_default();
    let ours = ["repoName", "repo_name", "repo", "repository"]
        .iter()
        .find_map(|k| {
            event["source"][*k]
                .as_str()
                .or_else(|| p[*k].as_str())
                .or_else(|| p[*k]["name"].as_str())
        })
        .is_none_or(|r| r == repo || r.ends_with(&format!("/{repo}")));
    ours && (r#ref == format!("refs/heads/{branch}") || r#ref == NOTES_REF)
}

/// What `git.changelog` is.
pub fn declaration() -> Declaration {
    Declaration::new(
        "git.changelog",
        "The changelog of main, made after the fact from git history.",
        pigeon_kit::version!(),
    )
    .depends("git", "^0.1")
    .tool(
        tool("render")
            .read()
            .shareable()
            .describe("Entries as the Markdown changelog, newest date first; `days` keeps the newest that many dates.")
            .input(json!({
                "type": "object",
                "properties": {
                    "entries": {"type": "array"},
                    "landings": {"type": "object"},
                    "days": {"type": "integer", "minimum": 1}
                },
                "required": ["entries"]
            })),
    )
    .tool(
        tool("plan")
            .read()
            .describe("What to fetch to bring a stored changelog up to main's tip.")
            .input(json!({
                "type": "object",
                "properties": {
                    "stored": {"type": "object"},
                    "tip": {"type": "string"},
                    "full": {"type": "boolean"}
                },
                "required": ["tip"]
            })),
    )
    .tool(
        tool("update")
            .write()
            .describe("Bring the stored changelog up to main now; `full` rebuilds it from all of main's history.")
            .input(json!({"type": "object", "properties": {"full": {"type": "boolean"}}})),
    )
    .write(
        write("update")
            .summary("Rewrite the stored changelog and its state from main's history.")
            .effects(&[Effect::Update]),
    )
    .problem(code(codes::HISTORY).summary("the history does not read as a changelog"))
    .problem(code(codes::MISSING).summary("a commit or tree was not fetched"))
    .event(json!({"ref": "refs/heads/main"}))
    .event(json!({"ref": NOTES_REF}))
    .placement(Placement::Inline)
}

/// The pure tools of `git.changelog`.
pub struct Changelog;

#[derive(Deserialize)]
struct RenderArgs {
    entries: Vec<Entry>,
    #[serde(default)]
    landings: BTreeMap<String, String>,
    #[serde(default)]
    days: Option<usize>,
}

#[derive(Deserialize)]
struct PlanArgs {
    #[serde(default)]
    stored: Option<State>,
    tip: String,
    #[serde(default)]
    full: bool,
}

impl Pure for Changelog {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "render" => {
                let a: RenderArgs = args(input)?;
                Ok(json!({ "markdown": render(&a.entries, &a.landings, a.days) }))
            }
            "plan" => {
                let a: PlanArgs = args(input)?;
                output(&plan(a.stored.as_ref(), &a.tip, a.full))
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
