//! `buckets.dehydrate`: removes file blobs from a space's bucket once their bytes are proven
//! in a locked Backblaze B2 copy the space can read back, keeping the space whole for mail.
//! `content.dehydrate` holds the rules; this is the run over a whole space.
//!
//! - [`JobSpec`]: the job a person approves (`start`): the space, the [`Mode`] (`inventory`,
//!   `verify`, `lock`, `tombstone`, `purge`, `restore`), the source map, the policy, dry run,
//!   the approved time, reads and bytes, shards by SHA-256, and the blobs (`only`).
//! - [`Dehydrate`]: the run, a [`pigeon_kit::machine::Machine`]: the mail references once,
//!   then the content index a page at a time; each blob HEADed, read back, locked,
//!   tombstoned, purged or restored as its mode says; it ends with a [`Report`].
//! - The write `start` (effects create, spend) carries the job; a mode that changes anything
//!   also needs `content.dehydrate`'s write of the same name approved (its subject is the
//!   second one `start` answers): `verify` (spend), `lock` (update), `tombstone` (delete),
//!   `purge` (purge, destructive), `restore` (update). `stop` (update) stops a run,
//!   checkpointed.
//!
//! Only `blobs/sha256/` keys are ever deleted, and only by a purge, after the grace, on fresh
//! evidence equal to the tombstone's, with no mail line referencing the blob. Everything else
//! of the space stays: the catalogue (`ingest/runs/…`, `trees/…`), the ledger, `_pigeon/`, the
//! content index and its sightings, `quarantine/`, `derived/` and every blob mail references.
#![forbid(unsafe_code)]

pub mod codes;
pub mod job;
pub mod machine;
pub mod options;

#[cfg(test)]
mod run_tests;

pub use job::{
    JobSpec, MAX_MINUTES, MAX_ONLY, MAX_PARENT_RUN, MAX_SHARDS, Mode, Resume, Shard, new_run,
    range, shard_run, split,
};
pub use machine::{
    ATTEMPTS, Answer, Ask, BACKOFF_MS, Counts, Dehydrate, Effect, Ending, FAILS_MAX, Failure,
    Found, Indexed, KEYS_MAX, KeptLine, LIST_MAX, NOTES_MAX, Outcome, PACE_EASE_AFTER,
    PACE_FIRST_MS, PACE_MAX_MS, PAGE_BLOBS, Pace, Phase, Report, RuleTotals, Stage, StopWhy,
    THROTTLE_TRIES, Tally, Work,
};
pub use options::{AccountKeys, DEFAULT_MINUTES, Selected, options, selected};

use pigeon_content_dehydrate::RunChange;
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::declare::{Effect as Does, MachineSpec, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "buckets.dehydrate";

/// How long a run may idle before the host gives up on it: 30 days.
pub const MAX_IDLE_MS: u64 = 30 * 24 * 3_600_000;

/// The effects a run asks for, as declared.
pub const EFFECTS: &[&str] = &[
    "mail_refs",
    "page",
    "rendition",
    "head",
    "export_record",
    "read",
    "lock",
    "mark",
    "tombstone",
    "delete",
    "checkpoint",
    "sleep",
    "progress",
];

/// What `buckets.dehydrate` is: its machine, tools, writes and problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        NAME,
        "Walks a space's content index and removes file blobs from its bucket once their bytes are proven in a locked Backblaze B2 copy: inventory, verify, lock, tombstone, purge and restore, resumable and sharded.",
        pigeon_kit::version!(),
    )
    .depends("buckets.s3", "^0.1")
    .depends("content", "^0.1")
    .depends("content.dehydrate", "^0.1")
    .depends("content.manifest", "^0.1")
    .machine(MachineSpec {
        effects: EFFECTS.iter().map(|s| (*s).to_owned()).collect(),
        max_idle_ms: Some(MAX_IDLE_MS),
    })
    .tool(
        tool("check")
            .read()
            .describe("Checks a job: what is wrong, what it would do, its shards and when its approved time ends.")
            .input(obj(&["job"])),
    )
    .tool(
        tool("shards")
            .read()
            .describe("The jobs of a job's shards: each one's run id and part of the SHA-256 space.")
            .input(obj(&["job"])),
    )
    .tool(
        tool("start")
            .write()
            .describe("Start a dehydrate run of the space: the job, and the write its mode needs.")
            .input(obj(&["job"])),
    )
    .tool(
        tool("stop")
            .write()
            .describe("Stop a dehydrate run, checkpointed, to continue later.")
            .input(obj(&["space", "run"])),
    )
    .write(
        write("start")
            .summary("Run a dehydrate of the space's blobs, within the approved time, reads and bytes")
            .effects(&[Does::Create, Does::Spend]),
    )
    .write(
        write("stop")
            .summary("Stop a dehydrate run, checkpointed")
            .effects(&[Does::Update]),
    );
    for spec in options() {
        d = d.option(spec);
    }
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// Which run to stop. On the wire: `{"space", "run"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopSpec {
    pub space: String,
    pub run: String,
}

impl StopSpec {
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        if self.space.is_empty() {
            out.push(Problem::error(codes::JOB, "the space is named").at_path("space"));
        }
        if !pigeon_content_manifest::valid_run(&self.run) {
            out.push(
                Problem::error(codes::JOB, "a run id is 1 to 96 of a-z, 0-9 and -").at_path("run"),
            );
        }
        out
    }
}

/// What a job would do, in a line.
pub fn says(job: &JobSpec) -> String {
    let what = match job.mode {
        Mode::Inventory => "Inventories",
        Mode::Verify => "Verifies (reads back from B2)",
        Mode::Lock => "Locks the B2 copies of",
        Mode::Tombstone => "Tombstones as dehydrated",
        Mode::Purge => "Purges from the space's bucket",
        Mode::Restore => "Restores",
        Mode::Shorten => "Shortens the grace of the dehydrate tombstones of",
    };
    let blobs = match &job.only {
        Some(o) => format!("{} named blobs", o.len()),
        None => "the space's blobs".into(),
    };
    let mut s = format!(
        "{}{what} {blobs} of {} by {}, keeping every blob mail references",
        if job.dry_run { "(dry run) " } else { "" },
        job.space,
        match &job.sources.exported {
            Some(to) => format!("their exported copies in {}/{}", to.bucket, to.prefix),
            None => format!("{} rules", job.sources.rules.len()),
        }
    );
    if matches!(job.mode, Mode::Lock | Mode::Tombstone | Mode::Purge) {
        s.push_str(&format!(
            ", requiring a {} copy locked {} days",
            match job.policy.require {
                pigeon_content_dehydrate::Level::Hashed => "hashed",
                pigeon_content_dehydrate::Level::Sized => "sized",
            },
            job.policy.min_lock_days
        ));
    }
    if job.policy.require_rendition && !matches!(job.mode, Mode::Restore | Mode::Shorten) {
        s.push_str(", only those whose checked lighter copy the space holds");
    }
    if job.mode == Mode::Tombstone {
        s.push_str(&format!(", purgeable after {} days", job.policy.grace_days));
    }
    if job.mode == Mode::Shorten {
        s.push_str(&format!(
            ", each purgeable {} days after it was written (never later than it was)",
            job.policy.grace_days
        ));
    }
    if let Some(n) = job.shards.filter(|n| *n > 1) {
        s.push_str(&format!(", in {n} shards"));
    }
    if let Some(r) = job.max_reads {
        s.push_str(&format!(", at most {r} reads"));
    }
    if let Some(b) = job.max_bytes {
        s.push_str(&format!(", at most {b} bytes read"));
    }
    s.push_str(&format!(", within {} minutes", job.max_minutes));
    if job.resume.is_some() || job.resumes.is_some() {
        s.push_str(", continuing a stopped run");
    }
    s
}

/// The subjects a start files: the job, and for every mode but `inventory` the
/// `content.dehydrate` write of the mode's name ([`RunChange`]).
pub fn subjects(job: &JobSpec) -> Result<Vec<Subject>, Problems> {
    job.check().into_result(())?;
    let mut out = vec![Subject::typed(
        Address::new(&job.space, NAME, "start"),
        job,
    )?];
    if job.mode != Mode::Inventory {
        out.push(pigeon_content_dehydrate::run_subject(
            &job.space,
            &RunChange {
                run: job.run.clone(),
                mode: job.mode.name().into(),
                sources: job.sources.clone(),
                policy: job.policy.clone(),
                only: job.only.clone(),
            },
        )?);
    }
    Ok(out)
}

/// `buckets.dehydrate`'s tools.
pub struct Tools;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobArgs {
    job: JobSpec,
    #[serde(default)]
    started_ms: Option<i64>,
}

impl Pure for Tools {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "check" => {
                let a: JobArgs = args(input)?;
                a.job.check().into_result(())?;
                let started = a.started_ms.unwrap_or(env.now_ms);
                output(&json!({
                    "ok": true,
                    "says": says(&a.job),
                    "shards": a.job.shard_count(),
                    "ends_ms": a.job.deadline_ms(started),
                }))
            }
            "shards" => {
                let a: JobArgs = args(input)?;
                a.job.check().into_result(())?;
                let shards: Vec<Value> = a
                    .job
                    .shards(a.job.shard_count())?
                    .iter()
                    .map(|s| {
                        let (from, below) = s.range();
                        json!({ "run": s.run, "from": from, "below": below, "job": s })
                    })
                    .collect();
                output(&json!({ "shards": shards }))
            }
            "start" => {
                let a: JobArgs = args(input)?;
                output(&json!({ "subjects": subjects(&a.job)? }))
            }
            "stop" => {
                let a: StopSpec = args(input)?;
                a.check().into_result(())?;
                let subject = Subject::typed(Address::new(&a.space, NAME, "stop"), &a)?;
                output(&json!({ "subjects": [subject] }))
            }
            _ => Err(unknown_tool(&declaration(), name)),
        }
    }
}

#[cfg(test)]
mod tests {
    use pigeon_content_dehydrate::Location;

    use super::machine::Ask;

    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&super::declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn start_destroys_nothing_itself_and_stop_only_narrows() {
        let d = super::declaration();
        let start = d.writes.iter().find(|w| w.name == "start").expect("start");
        assert!(start.effects.iter().all(|e| !e.is_destructive()));
        let stop = d.writes.iter().find(|w| w.name == "stop").expect("stop");
        assert_eq!(stop.effects, [pigeon_kit::declare::Effect::Update]);
    }

    #[test]
    fn every_effect_is_declared() {
        let d = super::declaration();
        let declared = d.machine.expect("a machine").effects;
        let l = || Location {
            account: "backblaze:home-a".into(),
            bucket: "photos-copy-a".into(),
            key: "k".into(),
        };
        let asks = [
            Ask::MailRefs {
                from: "00000000".into(),
                below: None,
            },
            Ask::Page {
                from: "00000000".into(),
                after: None,
                below: None,
                limit: 1,
                only: None,
            },
            Ask::Rendition {
                sha256: "a".repeat(64),
                records: Vec::new(),
            },
            Ask::Head { location: l() },
            Ask::ExportRecord { location: l() },
            Ask::Read {
                location: l(),
                size: 1,
            },
            Ask::Lock {
                location: l(),
                until_ms: 1,
            },
            Ask::Delete { key: "k".into() },
        ];
        for a in &asks {
            assert!(declared.iter().any(|e| e == a.name()), "{}", a.name());
            let v = serde_json::to_value(a).expect("json");
            assert_eq!(v["effect"], a.name());
        }
        for n in ["mark", "tombstone", "checkpoint", "sleep", "progress"] {
            assert!(declared.iter().any(|e| e == n), "{n}");
        }
        assert_eq!(declared.len(), asks.len() + 5);
    }

    #[test]
    fn a_start_files_the_mode_write_beside_the_job() {
        let mut j = crate::job::tests::job();
        let s = super::subjects(&j).expect("subjects");
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].to.capability, "content.dehydrate");
        assert_eq!(s[1].to.tool, "verify");
        j.mode = crate::Mode::Inventory;
        assert_eq!(super::subjects(&j).expect("subjects").len(), 1);
        j.mode = crate::Mode::Purge;
        assert_eq!(super::subjects(&j).expect("subjects")[1].to.tool, "purge");
    }
}
