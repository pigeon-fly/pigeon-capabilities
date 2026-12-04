//! `buckets.import`: copies a bucket's objects into the space (design.md, "Domains and roles"
//! and "Goal tree"; mapping.md, `ingest/engine.rs` and the job half of `ingest/manifest.rs`).
//!
//! - [`JobSpec`]: the run's job (`job.json`, never a secret), which objects it takes
//!   ([`JobSpec::takes`], shards by [`shard_of`]), and when it stops itself
//!   ([`JobSpec::stop_at_ms`]).
//! - [`Import`]: the engine, a [`pigeon_kit::machine::Machine`]. Its host does the I/O the
//!   effects ask for ([`Ask`]); the run snapshots between pages, resumes across versions
//!   (schema 2, and schema 1: a run the platform stopped, from its `checkpoint.json`), and
//!   ends with a [`pigeon_content_manifest::Report`].
//! - The write `start` (effects `create` and `spend`): the job a person approves.
#![forbid(unsafe_code)]

pub mod codes;
pub mod job;
pub mod machine;

pub use job::{
    DestSpec, JobSpec, MAX_PARENT_RUN, MAX_SHARDS, ReopenKeptArchives, Shard, SourceSpec, shard_of,
    shard_run, valid_shards,
};
pub use machine::{
    ATTEMPTS, Answer, Ask, BACKOFF_MS, Budget, Current, Effect, End, File, Import, Outcome,
    PAGE_KEYS, Phase, SINGLE_MAX, Spent,
};

use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::declare::{Effect as Does, MachineSpec, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "buckets.import";

/// How long a run's snapshot may idle before it waits for the person to restart or abandon
/// it: 30 days (design.md, open question 16).
pub const MAX_IDLE_MS: u64 = 30 * 24 * 3_600_000;

/// What `buckets.import` is: its machine, tools, write and problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        NAME,
        "Copies a bucket's objects into the space: list, look up, stage, decide, upload, verify and record, resumable across versions.",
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
            .describe("The jobs of a run split into 1 to 8 shards, and each key's shard.")
            .input(obj(&["job", "count"])),
    )
    .tool(
        tool("start")
            .write()
            .describe("Start an import of a bucket into the space.")
            .input(obj(&["job"])),
    )
    .write(
        write("start")
            .summary("Copy a bucket's objects into the space, within the approved time")
            .effects(&[Does::Create, Does::Spend]),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `buckets.import`'s tools.
pub struct Tools;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobArgs {
    job: JobSpec,
    #[serde(default)]
    started_ms: Option<i64>,
}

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
}
