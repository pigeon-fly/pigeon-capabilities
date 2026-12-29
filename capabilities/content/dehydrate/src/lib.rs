//! `content.dehydrate`: removing file blobs from the space's bucket once their bytes are proven
//! in a locked Backblaze B2 copy the space can read back, keeping the space whole for mail.
//!
//! - [`SourceMap`]: where a sighting's bytes are in B2 ([`Location`]).
//! - [`judge`]: the rules on one blob ([`Verdict`]): never a blob a mail line references,
//!   never without a copy of its size and SHA-256 ([`Evidence`], [`Level::Hashed`] by
//!   default) locked for [`Policy::min_lock_days`] (90 by default).
//! - A dehydrate is a tombstone ([`pigeon_content::Tombstone`], reason [`DEHYDRATED`], with the
//!   evidence digest): the bytes stay until a separate **purge**, after the grace and on fresh
//!   evidence equal to the tombstone's, removes them from the space's bucket only. The index
//!   row, its sightings, the catalogue, mail and everything outside `blobs/sha256/` stay.
//! - A **restore** reopens a tombstone not purged; a purged blob is read back by
//!   `buckets.hydrate` from its B2 location ([`Restore::hydrate`]).
//!
//! Each write's tool answers the subjects the person approves; `buckets.dehydrate` runs the
//! same rules over a whole space ([`run_subject`] for its runs' writes).
#![forbid(unsafe_code)]

pub mod codes;
pub mod judge;
pub mod map;
pub mod mark;
pub mod plan;

pub use judge::{
    Blob, DAY_MS, DEHYDRATED, Evidence, LOCK_SLACK_DAYS, Level, MIN_TOMBSTONE_GRACE_DAYS, MemberOf,
    NO_RENDITION, Policy, Reason, Rendition, Sighting, Target, Verdict, evidence_digest, judge,
    member_proven, target,
};
pub use map::{
    ACCOUNT_PREFIX, Location, MAX_PREFIX, MAX_RULES, MEMBER_MARK, Rule, SourceMap, To, split_member,
};
pub use mark::{Mark, MarkState};
pub use plan::{
    Dehydrated, Eligible, HydrateKeys, Item, KEPT_MAX, Kept, MAX_ITEMS, NO_GRACE, PurgeChange,
    PurgeItem, Restore, RestoreChange, Review, Row, TombstoneChange, hydrate_keys, purge_change,
    purged, restore, review, tombstone_change, tombstones, valid_items,
};

use std::collections::BTreeSet;

use pigeon_content::Tombstone;
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::declare::{Effect, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "content.dehydrate";

/// The writes, their summaries and effects. `verify` spends B2 reads; `lock` sets a
/// retention in B2 (never shortens one); `tombstone` hides blobs as dehydrated; `purge`
/// removes their bytes for good; `restore` undoes a dehydrate.
pub const WRITES: &[(&str, &str, Effect)] = &[
    (
        "verify",
        "Read blobs' copies back from B2 and hash them, spending B2 reads",
        Effect::Spend,
    ),
    (
        "lock",
        "Lock blobs' B2 copies (Object Lock, governance) long enough, never shortening a lock",
        Effect::Update,
    ),
    (
        "tombstone",
        "Hide blobs proven in a locked B2 copy as dehydrated, keeping their bytes until a purge",
        Effect::Delete,
    ),
    (
        "purge",
        "Remove dehydrated blobs' bytes from the space's bucket for good, once their grace has passed",
        Effect::Purge,
    ),
    (
        "restore",
        "Undo a dehydrate: show the blobs again, reading purged ones back from B2",
        Effect::Update,
    ),
    (
        "shorten",
        "Shorten the grace of dehydrated blobs' tombstones to the policy's, so a purge may remove their bytes sooner",
        Effect::Purge,
    ),
];

/// What `content.dehydrate` is: its tools, writes and problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        NAME,
        "Removes file blobs from the space's bucket once their bytes are proven in a locked Backblaze B2 copy: the rules, tombstones, purge and restore.",
        pigeon_kit::version!(),
    )
    .depends("content", "^0.1")
    .depends("content.manifest", "^0.1")
    .tool(
        tool("map")
            .read()
            .describe("Where each sighting's bytes are in B2, by the source map.")
            .input(obj(&["sources", "sightings"])),
    )
    .tool(
        tool("judge")
            .read()
            .describe("Whether one blob may be dehydrated, or why it is kept.")
            .input(obj(&["blob", "sources"])),
    )
    .tool(
        tool("review")
            .read()
            .describe("Which blobs may be dehydrated, each with its evidence, and why the rest are kept.")
            .input(obj(&["rows", "sources"])),
    )
    .tool(
        tool("tombstones")
            .read()
            .describe("The tombstones an approved tombstone write makes, checked against a fresh review.")
            .input(obj(&["change", "approval"])),
    );
    for (name, summary, effect) in WRITES {
        d = d
            .tool(tool(*name).write().describe(*summary))
            .write(write(*name).summary(*summary).effects(&[*effect]));
    }
    d = d.placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// What a run of `buckets.dehydrate` asks approval for beyond its start: the write its mode
/// does, over the blobs it takes. On the wire: `{"run", "mode", "sources", "policy", "only"?}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunChange {
    pub run: String,
    /// `verify`, `lock`, `tombstone`, `purge`, `restore` or `shorten` (0.1.1).
    pub mode: String,
    pub sources: SourceMap,
    pub policy: Policy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Vec<String>>,
}

/// The subject of a run's write `mode` (one of [`WRITES`]), addressed to this capability:
/// `content.dehydrate.items` for another name.
pub fn run_subject(space: &str, change: &RunChange) -> Result<Subject, Problems> {
    if !WRITES.iter().any(|(n, _, _)| *n == change.mode) {
        return Err(Problems::one(
            Problem::error(
                codes::ITEMS,
                format!("{} is not a write of {NAME}", change.mode),
            )
            .at_path("mode"),
        ));
    }
    let mut p = change.sources.check().under("sources");
    p.extend(change.policy.check().under("policy"));
    p.into_result(())?;
    Subject::typed(Address::new(space, NAME, &change.mode), change)
}

/// `content.dehydrate`'s tools.
pub struct Dehydrate;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spot {
    account: String,
    bucket: String,
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MapArgs {
    sources: SourceMap,
    sightings: Vec<Spot>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JudgeArgs {
    blob: Blob,
    sources: SourceMap,
    #[serde(default)]
    mail_refs: BTreeSet<String>,
    #[serde(default)]
    facts: Option<Evidence>,
    #[serde(default)]
    policy: Policy,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewArgs {
    rows: Vec<Row>,
    sources: SourceMap,
    #[serde(default)]
    mail_refs: BTreeSet<String>,
    #[serde(default)]
    policy: Policy,
}

impl ReviewArgs {
    fn review(&self, now_ms: i64) -> Result<Review, Problems> {
        review(
            &self.rows,
            &self.sources,
            &self.mail_refs,
            &self.policy,
            now_ms,
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TombstonesArgs {
    change: TombstoneChange,
    approval: String,
    #[serde(default)]
    fresh: Option<ReviewArgs>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunArgs {
    space: String,
    change: RunChange,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TombstoneArgs {
    space: String,
    rows: Vec<Row>,
    sources: SourceMap,
    #[serde(default)]
    mail_refs: BTreeSet<String>,
    #[serde(default)]
    policy: Policy,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PurgeArgs {
    space: String,
    tombstones: Vec<Tombstone>,
    fresh: ReviewArgs,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreArgs {
    space: String,
    sha256s: Vec<String>,
    dehydrated: Vec<Dehydrated>,
}

fn subject<T: Serialize>(space: &str, write: &str, change: &T) -> Result<Subject, Problems> {
    Subject::typed(Address::new(space, NAME, write), change)
}

impl Pure for Dehydrate {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "map" => {
                let a: MapArgs = args(input)?;
                a.sources.check().under("sources").into_result(())?;
                let found: Vec<Value> = a
                    .sightings
                    .iter()
                    .map(|s| match a.sources.locate(&s.account, &s.bucket, &s.key) {
                        Some((rule, location)) => json!({
                            "key": s.key, "rule": rule, "location": location
                        }),
                        None => json!({ "key": s.key }),
                    })
                    .collect();
                output(&json!({ "sightings": found }))
            }
            "judge" => {
                let a: JudgeArgs = args(input)?;
                let mut p = a.sources.check().under("sources");
                p.extend(a.policy.check().under("policy"));
                p.into_result(())?;
                output(&judge(
                    &a.blob,
                    &a.sources,
                    &a.mail_refs,
                    a.facts.as_ref(),
                    &a.policy,
                    env.now_ms,
                ))
            }
            "review" => {
                let a: ReviewArgs = args(input)?;
                output(&a.review(env.now_ms)?)
            }
            "tombstones" => {
                let a: TombstonesArgs = args(input)?;
                let fresh = match &a.fresh {
                    Some(f) => Some(f.review(env.now_ms)?),
                    None => None,
                };
                output(&json!({
                    "tombstones": tombstones(env, &a.change, &a.approval, fresh.as_ref())?
                }))
            }
            "verify" | "lock" | "shorten" => {
                let a: RunArgs = args(input)?;
                if a.change.mode != tool {
                    return Err(Problems::one(
                        Problem::error(
                            codes::ITEMS,
                            format!("a {tool}'s change is of mode {tool}"),
                        )
                        .at_path("change.mode"),
                    ));
                }
                output(&json!({ "subjects": [run_subject(&a.space, &a.change)?] }))
            }
            "tombstone" => {
                let a: TombstoneArgs = args(input)?;
                let r = review(&a.rows, &a.sources, &a.mail_refs, &a.policy, env.now_ms)?;
                let change = tombstone_change(&r, &a.policy)?;
                let mut s = subject(&a.space, "tombstone", &change)?;
                for i in &change.items {
                    s = s.observed(format!("evidence.{}", i.sha256), i.evidence_digest.as_str());
                }
                output(&json!({ "subjects": [s], "kept": r.kept, "counts": r.counts }))
            }
            "purge" => {
                let a: PurgeArgs = args(input)?;
                let fresh = a.fresh.review(env.now_ms)?;
                let change = purge_change(&a.tombstones, &fresh, env.now_ms)?;
                let mut s = subject(&a.space, "purge", &change)?;
                for i in &change.items {
                    s = s.observed(format!("tombstone.{}", i.sha256), i.deleted_by.as_str());
                }
                output(&json!({ "subjects": [s] }))
            }
            "restore" => {
                let a: RestoreArgs = args(input)?;
                let mut sha256s = a.sha256s;
                sha256s.sort();
                sha256s.dedup();
                let change = RestoreChange { sha256s };
                let plan = restore(&change, &a.dehydrated, env.now_ms)?;
                output(&json!({
                    "subjects": [subject(&a.space, "restore", &change)?],
                    "restored": plan.restored,
                    "hydrate": plan.hydrate,
                }))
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
    fn the_writes_effects() {
        let d = super::declaration();
        let effects = |n: &str| {
            d.writes
                .iter()
                .find(|w| w.name == n)
                .map(|w| (w.effects.clone(), w.destructive()))
        };
        assert_eq!(effects("verify"), Some((vec![Effect::Spend], false)));
        assert_eq!(effects("lock"), Some((vec![Effect::Update], false)));
        assert_eq!(effects("tombstone"), Some((vec![Effect::Delete], true)));
        assert_eq!(effects("purge"), Some((vec![Effect::Purge], true)));
        assert_eq!(effects("restore"), Some((vec![Effect::Update], false)));
        // Shortening a grace brings a purge sooner: destructive, never a delegate's.
        assert_eq!(effects("shorten"), Some((vec![Effect::Purge], true)));
    }
}
