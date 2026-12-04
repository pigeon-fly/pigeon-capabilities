//! git.history: a repository's whole history rewritten to take strings out of it, and the plan
//! the owner approves before it is applied.
//!
//! Ported from the platform's `pigeon_core::history` and the pure parts of its
//! `history_rewrite` capability (mapping.md: `mirror`'s plans). Every commit's text files, file
//! names and message are rewritten with a replacement map; authors, committers, dates and the
//! commit graph are kept. The plan is a `git.history.rewrite` subject naming commits, counts
//! and digests only, never a string of the map. Applying it overwrites main (destructive), so
//! only the person approves it.
#![forbid(unsafe_code)]

pub mod history;

use std::collections::BTreeMap;

use base64::Engine as _;
use pigeon_kit::declare::{Effect, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Address, Declaration, Env, Placement, Problem, Problems, Pure, Subject, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Digest as _;

pub use history::{
    BINARY_PROBE, CACHE_BYTES, MAX_PAIRS, Outcome, PackWriter, Residue, Rules, Store, bundle,
    is_binary, rewrite,
};

/// Where the plan's pack and the backups are kept, in the host's private bucket.
pub const PREFIX: &str = "history-rewrite/";
/// How long a backup of the old history is kept.
pub const MAX_AGE_SECS: u64 = 30 * 24 * 3600;
/// Branches deleted after a rewrite: they hold the old history.
pub const STALE: [&str; 2] = ["refs/heads/claude/", "refs/heads/codex/"];
/// The all-zero id: a ref update that deletes.
pub const ZERO: &str = "0000000000000000000000000000000000000000";

/// The problem codes of `git.history`.
pub mod codes {
    use pigeon_kit::Code;
    /// The history's pack or the map cannot be used.
    pub const INVALID: Code = Code::new("git.history.invalid");
    /// Denied strings would remain in the rewritten history.
    pub const RESIDUE: Code = Code::new("git.history.residue");
    /// Main's current tree still holds strings the map replaces: scrub and land it first.
    pub const TREE_NOT_CLEAN: Code = Code::new("git.history.tree_not_clean");
    /// Nothing in the history changes.
    pub const NOTHING: Code = Code::new("git.history.nothing");
    /// Main moved since the plan.
    pub const MOVED: Code = Code::new("git.history.moved");
    /// A remote refused a ref update.
    pub const REFUSED: Code = Code::new("git.history.refused");
}

/// A `git.history.invalid` problem.
pub fn invalid(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::INVALID, message))
}

/// A map as `[[real, placeholder], ...]`.
pub fn parse_map(value: &Value) -> Result<Vec<(String, String)>, Problems> {
    let pairs = value
        .as_array()
        .ok_or_else(|| invalid("the replacement map is not a list"))?;
    pairs
        .iter()
        .enumerate()
        .map(|(i, p)| match p.as_array().map(Vec::as_slice) {
            Some([Value::String(f), Value::String(t)]) => Ok((f.clone(), t.clone())),
            _ => Err(Problems::one(
                Problem::error(
                    codes::INVALID,
                    format!("pair {i} of the replacement map is not [real, placeholder]"),
                )
                .at_path(format!("map.{i}")),
            )),
        })
        .collect()
}

/// Why a plan of `o` must not be proposed, if it must not.
pub fn refusal(o: &Outcome) -> Problems {
    if o.residue.total() > 0 {
        return Problems::one(
            Problem::error(
                codes::RESIDUE,
                format!(
                    "denied strings would remain in the rewritten history ({} in text files, {} \
                     in binary files, {} in file names, {} in commit messages): extend the \
                     replacement map (case counts) and plan again",
                    o.residue.files, o.residue.binary_files, o.residue.names, o.residue.messages
                ),
            )
            .with("files", o.residue.files)
            .with("binary_files", o.residue.binary_files)
            .with("names", o.residue.names)
            .with("messages", o.residue.messages),
        );
    }
    if o.old_tree != o.new_tree {
        return Problems::one(Problem::error(
            codes::TREE_NOT_CLEAN,
            "main's current tree still holds strings the map replaces: the tree must be \
             scrubbed (and landed) first, then plan again",
        ));
    }
    if o.old_tip == o.new_tip {
        return Problems::one(Problem::error(
            codes::NOTHING,
            "nothing in the history changes: there is nothing to rewrite",
        ));
    }
    Problems::new()
}

/// What the owner approves: commits, counts and digests. Never a string of the map.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub repo: String,
    pub branch: String,
    pub old_tip: String,
    pub new_tip: String,
    pub map_digest: String,
    pub pack_key: String,
    pub pack_sha256: String,
    pub pack_bytes: usize,
    pub commits: usize,
    pub commits_rewritten: usize,
}

/// The key of the plan's pack.
pub fn pack_key(old: &str, new: &str) -> String {
    format!("{PREFIX}plans/{old}-{new}.pack")
}

/// The key of the old history's backup.
pub fn backup_key(old: &str) -> String {
    format!("{PREFIX}backups/{old}.bundle")
}

fn sha256_hex(data: &[u8]) -> String {
    hex_of(&sha2::Sha256::digest(data))
}

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The plan of `o` for `repo`'s `branch` in `space` as a subject on main's tip, or why it must
/// not be proposed ([`refusal`]).
pub fn plan(
    space: &str,
    repo: &str,
    branch: &str,
    o: &Outcome,
    map: &[(String, String)],
) -> Result<(Subject, Vec<String>), Problems> {
    refusal(o).check()?;
    let change = Change {
        repo: repo.to_owned(),
        branch: branch.to_owned(),
        old_tip: o.old_tip.clone(),
        new_tip: o.new_tip.clone(),
        map_digest: Rules::digest(map),
        pack_key: pack_key(&o.old_tip, &o.new_tip),
        pack_sha256: sha256_hex(&o.pack),
        pack_bytes: o.pack.len(),
        commits: o.commits,
        commits_rewritten: o.commits_rewritten,
    };
    let lines = summary_lines(&change);
    let subject = Subject::typed(Address::new(space, "git.history", "rewrite"), &change)?
        .observed(format!("branch.{branch}"), o.old_tip.as_str());
    Ok((subject, lines))
}

/// What the owner reads on the card: commits and counts, never a string.
pub fn summary_lines(c: &Change) -> Vec<String> {
    vec![
        format!(
            "Rewrite the whole history of {} {}: {} of {} commits change (file contents, file \
             names and messages; authors, committers and dates kept).",
            c.repo, c.branch, c.commits_rewritten, c.commits
        ),
        format!("Old tip {}, new tip {}.", c.old_tip, c.new_tip),
        format!(
            "Replacement map sha256 {}. No denied string is left in any rewritten commit, and \
             the new tip's tree is the current tree.",
            c.map_digest
        ),
        "Apply pauses landings, keeps a private backup of the old history for 30 days, moves \
         main only if it is still the old tip, force-pushes the public mirror and deletes the \
         claude/ and codex/ branches."
            .into(),
        "The mirror's host keeps old commits reachable by id, in forks, pull request refs and \
         caches until its support purges them: file that request after apply."
            .into(),
    ]
}

/// Where main is against a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Main {
    /// Still the old tip: apply moves it.
    Old,
    /// Already the new tip: a run that stopped part way resumes past it.
    New,
    /// Anything else: main moved since the plan.
    Moved,
}

/// Where `main` is against a plan from `old` to `new`.
pub fn main_against(main: Option<&str>, old: &str, new: &str) -> Main {
    match main {
        Some(m) if m == old => Main::Old,
        Some(m) if m == new => Main::New,
        _ => Main::Moved,
    }
}

/// One ref update: `old` to `new` (the zero id deletes).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Update {
    pub name: String,
    pub old: String,
    pub new: String,
}

/// The compare-and-swap update of `branch` from `old` to `new`.
pub fn cas(branch: &str, old: &str, new: &str) -> Update {
    Update {
        name: format!("refs/heads/{branch}"),
        old: old.into(),
        new: new.into(),
    }
}

/// The deletes of every branch under [`STALE`] in `refs`.
pub fn stale_deletes(refs: &BTreeMap<String, String>) -> Vec<Update> {
    refs.iter()
        .filter(|(name, _)| STALE.iter().any(|p| name.starts_with(p)))
        .map(|(name, sha)| Update {
            name: name.clone(),
            old: sha.clone(),
            new: ZERO.into(),
        })
        .collect()
}

/// Whether `status` (report-status lines) says `name` was updated; else the remote's reason.
pub fn updated(status: &[String], name: &str) -> Result<(), Problems> {
    if status.iter().any(|l| l == &format!("ok {name}")) {
        return Ok(());
    }
    let why = status
        .iter()
        .find_map(|l| l.strip_prefix(&format!("ng {name} ")).map(str::to_string))
        .unwrap_or_else(|| "no status for the ref".into());
    Err(Problems::one(
        Problem::error(codes::REFUSED, format!("{name} was not updated: {why}"))
            .with("ref", name)
            .with("reason", why),
    ))
}

/// The steps of applying an approved plan, in order, given where main is now. Applying is the
/// host's (pushes, storage); this says what to do and refuses a plan main has moved past.
pub fn apply_steps(change: &Change, main: Option<&str>) -> Result<Vec<Step>, Problems> {
    let at = main_against(main, &change.old_tip, &change.new_tip);
    if at == Main::Moved {
        return Err(Problems::one(
            Problem::error(codes::MOVED, "main moved since the plan: plan again")
                .with("expected", change.old_tip.as_str())
                .with("observed", main.map_or(Value::Null, |m| json!(m))),
        ));
    }
    let mut steps = vec![
        Step::PauseLandings,
        Step::Backup {
            key: backup_key(&change.old_tip),
        },
    ];
    if at == Main::Old {
        steps.push(Step::Push(cas(
            &change.branch,
            &change.old_tip,
            &change.new_tip,
        )));
    }
    steps.extend([
        Step::Mirror {
            branch: change.branch.clone(),
            tip: change.new_tip.clone(),
        },
        Step::DeleteStale,
        Step::ResumeLandings,
    ]);
    Ok(steps)
}

/// One step of applying a rewrite.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Step {
    PauseLandings,
    /// Keep the old history as a bundle for [`MAX_AGE_SECS`].
    Backup {
        key: String,
    },
    /// Move main, only if it is still the old tip.
    Push(Update),
    /// Force-push the public mirror's branch.
    Mirror {
        branch: String,
        tip: String,
    },
    /// Delete the branches under [`STALE`] ([`stale_deletes`]).
    DeleteStale,
    ResumeLandings,
}

/// What `git.history` is.
pub fn declaration() -> Declaration {
    Declaration::new(
        "git.history",
        "A whole history rewritten to take strings out of it, as a plan the owner approves.",
        pigeon_kit::version!(),
    )
    .depends("git", "^0.1")
    .depends("policy.privacy", "^0.1")
    .tool(
        tool("plan")
            .read()
            .describe("Rewrite the history in a whole pack (base64) with a replacement map and answer the plan: commits, counts, residue and the subject to approve. Never shows the map.")
            .input(json!({
                "type": "object",
                "properties": {
                    "space": {"type": "string"},
                    "repo": {"type": "string"},
                    "branch": {"type": "string"},
                    "pack": {"type": "string"},
                    "tip": {"type": "string"},
                    "map": {"type": "array"},
                    "deny": {"type": "array"}
                },
                "required": ["space", "repo", "branch", "pack", "tip", "map"]
            })),
    )
    .tool(
        tool("rewrite")
            .write()
            .describe("Apply an approved rewrite: back up, move main if still the old tip, force-push the mirror, delete stale branches.")
            .input(json!({"type": "object"})),
    )
    .write(
        write("rewrite")
            .summary("Replace main's whole history with the rewritten one.")
            .effects(&[Effect::Overwrite, Effect::Delete]),
    )
    .problem(code(codes::INVALID).summary("the pack or the map cannot be used"))
    .problem(code(codes::RESIDUE).summary("denied strings would remain"))
    .problem(code(codes::TREE_NOT_CLEAN).summary("main's tree must be scrubbed first"))
    .problem(code(codes::NOTHING).summary("nothing in the history changes"))
    .problem(code(codes::MOVED).summary("main moved since the plan"))
    .problem(code(codes::REFUSED).summary("a remote refused a ref update"))
    .placement(Placement::Inline)
}

/// The pure tools of `git.history`.
pub struct History;

#[derive(Deserialize)]
struct PlanArgs {
    space: String,
    repo: String,
    branch: String,
    pack: String,
    tip: String,
    map: Value,
    #[serde(default)]
    deny: Vec<String>,
}

impl Pure for History {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "plan" => {
                let a: PlanArgs = args(input)?;
                let map = parse_map(&a.map)?;
                let rules = Rules::new(&map, &a.deny)?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(a.pack.as_bytes())
                    .map_err(|_| invalid("`pack` is not base64"))?;
                let mut store = Store::open(&bytes, CACHE_BYTES)?;
                let o = rewrite(&mut store, &a.tip, &rules)?;
                let counts = json!({
                    "old_tip": o.old_tip,
                    "new_tip": o.new_tip,
                    "commits": o.commits,
                    "commits_rewritten": o.commits_rewritten,
                    "trees_rewritten": o.trees_rewritten,
                    "files_rewritten": o.files_rewritten,
                    "residue": o.residue,
                    "pack_objects": o.pack_objects,
                });
                let (subject, lines) = plan(&a.space, &a.repo, &a.branch, &o, &map)?;
                output(&json!({ "outcome": counts, "subject": subject, "lines": lines }))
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
