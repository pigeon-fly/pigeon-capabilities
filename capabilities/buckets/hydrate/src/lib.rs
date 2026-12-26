//! `buckets.hydrate`: hydrates the space from a bucket's objects (design.md, "Domains and roles"
//! and "Goal tree").
//!
//! - [`JobSpec`]: the run's job (`job.json`, never a secret), which objects it takes
//!   ([`JobSpec::takes`], shards by [`shard_of`]), and when it stops itself
//!   ([`JobSpec::stop_at_ms`]).
//! - [`Import`]: the engine, a [`pigeon_kit::machine::Machine`]. Its host does the I/O the
//!   effects ask for ([`Ask`]); the run snapshots between pages, resumes across versions
//!   (schema 3; schema 2 migrated), and ends with a [`pigeon_content_manifest::Report`].
//!   Where its time goes (plan.md T0): the host measures each effect it does
//!   ([`Import::timed`], by [`Ask::name`]) and the run keeps the sum in its snapshot, its
//!   `status.json` and its report (`content.manifest::Timings`), with the objects over one
//!   part it decided and its pace; progress is reported at each flush as at each page.
//! - The write `start` (effects `create` and `spend`): the job a person approves. A job with
//!   `shards` (plan.md T4) is approved whole and run as its shards ([`JobSpec::shards`]: each
//!   its own keys by [`shard_of`], its part of the approved bytes and writes by [`split`],
//!   the full minutes); the machine never runs it whole.
//! - The write `stop` (effect `update`; it only narrows): a run ends `stopped` after the object
//!   in hand ([`Import::stop_now`]).
//! - A scan (plan.md V0, `JobSpec::scan`): a start that lists the source and nothing else, and
//!   reports its count, bytes, sizes and top-level prefixes (`content.manifest::Scan`), so a
//!   real run can be sized and its time left estimated.
#![forbid(unsafe_code)]

pub mod codes;
pub mod job;
pub mod machine;

pub use job::{
    DestSpec, JobSpec, MAX_KEYS, MAX_PARENT_RUN, MAX_SEEN_IN, MAX_SHARDS, R2Source,
    ReopenKeptArchives, SeenIn, Shard, SourceSpec, shard_of, shard_run, split, valid_shards,
};
pub use machine::{
    ARCHIVE_SCRATCH, ATTEMPTS, Answer, Answered, Ask, BACKOFF_MS, Budget, Current, Decided, DirAt,
    Effect, End, File, Import, InHand, Inside, MEMBERS_MAX, MemberRef, Nested, Outcome,
    PACE_EASE_AFTER, PACE_FIRST_MS, PACE_MAX_MS, PAGE_KEYS, PROBE_KEYS, Pace, Paged, Phase, Proof,
    RangedRef, SEEN_MAX, SINGLE_MAX, SPILL_LINES, Slot, Spent, Spot, THROTTLE_BASE_MS,
    THROTTLE_CAP_MS, THROTTLE_HINT_MAX_MS, THROTTLE_MIN_MS, THROTTLE_TRIES, Walking, ZipRef,
    steady, throttle_wait,
};

use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::declare::{Effect as Does, MachineSpec, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "buckets.hydrate";

/// Its name before 0.5.0. A space's record that still selects it is refused with the
/// migration (`spaces.host`), and a run's snapshot written under it resumes as this one's
/// (`Machine::FORMERLY`). A later `buckets.import` is another capability: the importer by
/// Super Slurper (plan.md S4).
pub const FORMER_NAME: &str = "buckets.import";

/// The pin a space's record gives this version's selection, in place of the former name's.
pub const PIN: &str = "^0.5";

/// The fields of `start`'s job a delegation grant may bound (`approvals.grants`): where it
/// reads, which keys, live or dry, and its budget (time, bytes, writes). A grant that names
/// none of them bounds nothing, and a start spends, so a grant must set a maximum.
pub const DELEGABLE: &[&str] = &[
    "source.account",
    "source.endpoint",
    "source.region",
    "source.bucket",
    "source.prefix",
    "dest.bucket",
    "keys",
    "only_keys",
    "dry_run",
    "keep_archives",
    "max_minutes",
    "max_bytes",
    "max_writes",
];

/// How long a run's snapshot may idle before it waits for the person to restart or abandon
/// it: 30 days (design.md, open question 16).
pub const MAX_IDLE_MS: u64 = 30 * 24 * 3_600_000;

/// What `buckets.hydrate` is: its machine, tools, write and problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        NAME,
        "Hydrates the space from a bucket: list, look up, stage, decide, upload, verify and record its objects as blobs, manifests and the content index, resumable across versions.",
        pigeon_kit::version!(),
    )
    .depends("buckets", "^0.1")
    .depends("buckets.s3", "^0.1")
    .depends("content", "^0.1")
    .depends("content.archive", "^0.1")
    .depends("content.manifest", "^0.1")
    .depends("transfer", "^0.1")
    .machine(MachineSpec {
        effects: [
            "list",
            "lookup",
            "stage",
            "open",
            "head",
            "put",
            "write",
            "record",
            "checkpoint",
            "sleep",
            "progress",
        ]
        .map(str::to_owned)
        .to_vec(),
        max_idle_ms: Some(MAX_IDLE_MS),
    })
    .tool(
        tool("check")
            .read()
            .describe("Checks a job: what is wrong, where listing starts, when it stops.")
            .input(obj(&["job"])),
    )
    .tool(
        tool("takes")
            .read()
            .describe("Whether a job takes a listed object of this key and size.")
            .input(obj(&["job", "key", "size"])),
    )
    .tool(
        tool("shards")
            .read()
            .describe("The jobs of a run split into 1 to 32 shards (its budget split between them), and each key's shard.")
            .input(obj(&["job", "count"])),
    )
    .tool(
        tool("start")
            .write()
            .describe("Start hydrating the space from a bucket.")
            .input(obj(&["job"])),
    )
    .tool(
        tool("stop")
            .write()
            .describe("Stop a run after the object in hand, checkpointed to continue.")
            .input(obj(&["space", "run"])),
    )
    .tool(
        tool("tree")
            .write()
            .describe("Write a past run's tree, `trees/{run}/`, from its manifest parts.")
            .input(obj(&["space", "run"])),
    )
    .write(
        write("start")
            .summary("Hydrate the space from a bucket's objects, within the approved time")
            .effects(&[Does::Create, Does::Spend])
            .delegable(DELEGABLE),
    )
    .write(
        write("stop")
            .summary("Stop a run after the object in hand")
            .effects(&[Does::Update]),
    )
    .write(
        write("tree")
            .summary("Write a past run's tree beside its manifest, from its manifest parts")
            .effects(&[Does::Create]),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `buckets.hydrate`'s tools.
pub struct Tools;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobArgs {
    job: JobSpec,
    #[serde(default)]
    started_ms: Option<i64>,
}

/// Which run to stop: the subject of the write `stop`. On the wire: `{"space", "run"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopSpec {
    /// The space the run writes to.
    pub space: String,
    pub run: String,
}

impl StopSpec {
    /// What is wrong with it (`buckets.hydrate.job`).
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

/// Which run's tree to write: the subject of the write `tree`. On the wire, as
/// [`StopSpec`]: `{"space", "run"}`. The host reads the run's manifest parts and writes the
/// tree part beside each (`content.browse::tree_part`), never a blob or a manifest part.
pub type TreeSpec = StopSpec;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TakesArgs {
    job: JobSpec,
    key: String,
    size: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShardsArgs {
    job: JobSpec,
    count: u32,
    #[serde(default)]
    keys: Vec<String>,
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
                let mut out = json!({ "ok": true, "picks_up": a.job.picks_up() });
                if a.job.scan {
                    // A scan (plan.md V0) lists the source and reads nothing.
                    out["scan"] = json!(true);
                }
                if a.job.missing {
                    // A missing scan (0.5.6) lists, looks up and reads nothing.
                    out["missing"] = json!(true);
                }
                if let Some(after) = a.job.start_after() {
                    out["start_after"] = json!(after);
                }
                if let Some(stop) = a.job.stop_at_ms(started) {
                    out["stop_at_ms"] = json!(stop);
                }
                output(&out)
            }
            "takes" => {
                let a: TakesArgs = args(input)?;
                output(&json!({
                    "takes": a.job.takes(&a.key, a.size),
                    "past_last_key": a.job.past_last_key(&a.key),
                }))
            }
            "shards" => {
                let a: ShardsArgs = args(input)?;
                let jobs = a.job.shards(a.count)?;
                let of: Vec<Value> = a
                    .keys
                    .iter()
                    .map(|k| json!({ "key": k, "shard": shard_of(k, a.count) }))
                    .collect();
                output(&json!({ "jobs": jobs, "keys": of }))
            }
            "start" => {
                let a: JobArgs = args(input)?;
                a.job.check().into_result(())?;
                let subject = Subject::typed(Address::new(&a.job.space, NAME, "start"), &a.job)?;
                output(&json!({ "subjects": [subject] }))
            }
            "stop" | "tree" => {
                let a: StopSpec = args(input)?;
                a.check().into_result(())?;
                let subject = Subject::typed(Address::new(&a.space, NAME, name), &a)?;
                output(&json!({ "subjects": [subject] }))
            }
            _ => Err(unknown_tool(&declaration(), name)),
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

    #[test]
    fn start_creates_and_spends_and_destroys_nothing() {
        let d = super::declaration();
        let start = d.writes.iter().find(|w| w.name == "start").expect("start");
        assert!(start.effects.iter().all(|e| !e.is_destructive()));
    }

    #[test]
    fn tree_only_creates() {
        let d = super::declaration();
        let tree = d.writes.iter().find(|w| w.name == "tree").expect("tree");
        assert_eq!(tree.effects, [pigeon_kit::declare::Effect::Create]);
        assert!(!tree.destructive());
    }

    #[test]
    fn stop_only_narrows() {
        let d = super::declaration();
        let stop = d.writes.iter().find(|w| w.name == "stop").expect("stop");
        assert_eq!(stop.effects, [pigeon_kit::declare::Effect::Update]);
        assert!(!stop.destructive());
    }
}
