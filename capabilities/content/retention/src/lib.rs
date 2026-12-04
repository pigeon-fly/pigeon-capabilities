//! `content.retention`: deleting what a space no longer needs, safely (design.md, "Domains and
//! roles"; mapping.md, `archive_delete.rs` → `content/retention`).
//!
//! - A **delete** is a tombstone ([`pigeon_content::Tombstone`]): the blob is hidden and its
//!   bytes kept, undoable by a **restore**, and decided only on evidence ([`review`]): today,
//!   an archive a finished run extracted completely, every member held.
//! - A **purge** is a separate write, destructive, allowed only after the tombstone's grace:
//!   it removes the bytes and the index row for good.
//!
//! Each write's tool answers the subjects the person approves; the read tools `tombstones`,
//! `purged` and `restored` answer what the host stores once they have.
//!
//! Ported from the platform's `ingest/archive_delete.rs`, where a delete removed the object
//! at once; here the object stays until the purge.
#![forbid(unsafe_code)]

pub mod codes;
pub mod evidence;
pub mod plan;

pub use evidence::{
    ArchiveFacts, ArchiveLine, ArchiveRow, BlobFacts, Evidence, IndexedBlob, MAX_DEPTH, MAX_NESTED,
    MAX_SIGHTINGS, MemberRow, Members, PartRows, Refusal, RunEvidence, RunFacts, RunJob, ZIP,
    evidence_digest, judge, judge_run, member_class, part_rows,
};
pub use plan::{
    DeleteChange, Eligible, Item, MAX_GRACE_MS, MAX_ITEMS, MIN_GRACE_MS, PurgeChange, PurgeItem,
    Refused, RestoreChange, Review, delete_change, purge_change, purged, restored, review,
    tombstones, valid_items,
};

use pigeon_content::Tombstone;
use pigeon_content_manifest::ManifestLine;
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::declare::{Effect, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "content.retention";

/// What `content.retention` is: its tools, writes and problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        NAME,
        "Deletes as tombstones on proven evidence, a separate purge after a grace, and restore.",
        pigeon_kit::version!(),
    )
    .depends("content", "^0.1")
    .depends("content.archive", "^0.1")
    .depends("content.manifest", "^0.1")
    .tool(
        tool("rows")
            .read()
            .describe("The evidence rows a manifest part adds.")
            .input(obj(&["lines"])),
    )
    .tool(
        tool("review")
            .read()
            .describe("Which blobs of a finished run may be deleted, each with its evidence.")
            .input(obj(&["run", "blobs"])),
    )
    .tool(
        tool("tombstones")
            .read()
            .describe("The tombstones an approved delete writes, checked against a fresh review.")
            .input(obj(&["change", "approval"])),
    )
    .tool(
        tool("purged")
            .read()
            .describe("The tombstones once an approved purge has removed the bytes.")
            .input(obj(&["change", "tombstones"])),
    )
    .tool(
        tool("restored")
            .read()
            .describe("The tombstones once an approved restore has shown the blobs again.")
            .input(obj(&["change", "tombstones"])),
    );
    for (name, summary, effects) in [
        (
            "delete",
            "Hide blobs proven redundant, keeping their bytes until a purge",
            &[Effect::Delete][..],
        ),
        (
            "purge",
            "Remove deleted blobs' bytes for good, once their grace has passed",
            &[Effect::Purge][..],
        ),
        (
            "restore",
            "Show deleted blobs again, before they are purged",
            &[Effect::Update][..],
        ),
    ] {
        d = d
            .tool(tool(name).write().describe(summary))
            .write(write(name).summary(summary).effects(effects));
    }
    d = d.placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `content.retention`'s tools.
pub struct Retention;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RowsArgs {
    lines: Vec<ManifestLine>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewArgs {
    run: RunFacts,
    blobs: Vec<BlobFacts>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteArgs {
    space: String,
    run: RunFacts,
    blobs: Vec<BlobFacts>,
    #[serde(default)]
    grace_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TombstonesArgs {
    change: DeleteChange,
    approval: String,
    #[serde(default)]
    run: Option<RunFacts>,
    #[serde(default)]
    blobs: Vec<BlobFacts>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PurgeArgs {
    space: String,
    tombstones: Vec<Tombstone>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PurgedArgs {
    change: PurgeChange,
    tombstones: Vec<Tombstone>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreArgs {
    space: String,
    sha256s: Vec<String>,
    tombstones: Vec<Tombstone>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoredArgs {
    change: RestoreChange,
    tombstones: Vec<Tombstone>,
}

fn subject<T: serde::Serialize>(space: &str, write: &str, change: &T) -> Result<Subject, Problems> {
    Subject::typed(Address::new(space, NAME, write), change)
}

impl Pure for Retention {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "rows" => {
                let a: RowsArgs = args(input)?;
                output(&part_rows(&a.lines))
            }
            "review" => {
                let a: ReviewArgs = args(input)?;
                output(&review(&a.run, &a.blobs)?)
            }
            "delete" => {
                let a: DeleteArgs = args(input)?;
                let r = review(&a.run, &a.blobs)?;
                let change = delete_change(&r, a.grace_ms)?;
                let mut s = subject(&a.space, "delete", &change)?;
                for i in &change.items {
                    s = s.observed(format!("evidence.{}", i.sha256), i.evidence_digest.as_str());
                }
                output(&json!({ "subjects": [s], "refused": r.refused }))
            }
            "tombstones" => {
                let a: TombstonesArgs = args(input)?;
                let fresh = match &a.run {
                    Some(run) => Some(review(run, &a.blobs)?),
                    None => None,
                };
                output(&json!({
                    "tombstones": tombstones(env, &a.change, &a.approval, fresh.as_ref())?
                }))
            }
            "purge" => {
                let a: PurgeArgs = args(input)?;
                let change = purge_change(&a.tombstones, env.now_ms)?;
                let mut s = subject(&a.space, "purge", &change)?;
                for i in &change.items {
                    s = s.observed(format!("tombstone.{}", i.sha256), i.deleted_by.as_str());
                }
                output(&json!({ "subjects": [s] }))
            }
            "purged" => {
                let a: PurgedArgs = args(input)?;
                output(&json!({ "tombstones": purged(&a.change, &a.tombstones, env.now_ms)? }))
            }
            "restore" => {
                let a: RestoreArgs = args(input)?;
                let mut sha256s = a.sha256s;
                sha256s.sort();
                sha256s.dedup();
                let change = RestoreChange { sha256s };
                restored(&change, &a.tombstones, env.now_ms)?;
                output(&json!({ "subjects": [subject(&a.space, "restore", &change)?] }))
            }
            "restored" => {
                let a: RestoredArgs = args(input)?;
                output(&json!({ "tombstones": restored(&a.change, &a.tombstones, env.now_ms)? }))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use pigeon_kit::declare::Effect;

    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&super::declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn purge_is_destructive_and_restore_is_not() {
        let d = super::declaration();
        let effects = |n: &str| {
            d.writes
                .iter()
                .find(|w| w.name == n)
                .map(|w| (w.effects.clone(), w.destructive()))
        };
        assert_eq!(effects("purge"), Some((vec![Effect::Purge], true)));
        assert_eq!(effects("delete"), Some((vec![Effect::Delete], true)));
        assert_eq!(effects("restore"), Some((vec![Effect::Update], false)));
    }
}
