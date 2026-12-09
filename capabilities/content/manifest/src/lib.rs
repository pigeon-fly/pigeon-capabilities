//! `content.manifest`: what a run that brings content into a space writes back (design.md,
//! "Domains and roles"; mapping.md, "ingest"): one line per file or member, immutable parts of
//! them, the checkpoint it resumes from, its status and its report, under
//! `ingest/runs/{run}/`. `buckets.import` writes them; `email.backfill` will too.
//!
//! - [`ManifestLine`], [`Origin`] (with [`MailOrigin`]), [`Member`], [`line_id`],
//!   [`bound_line`], and [`complete`], the proof that an archive was opened completely.
//! - [`Counters`], [`Checkpoint`], [`Resume`], [`Status`], [`Report`], the keys and
//!   [`run_id`].
//! - [`Tally`]: counting lines as they are recorded, and the report at the end.
//! - [`cut`]: open lines as parts and the checkpoints between them.
//!
//! Ported from the platform's `ingest/manifest.rs` and the recording parts of
//! `ingest/engine.rs`; wire names are kept, so an older run's records read.
#![forbid(unsafe_code)]

pub mod codes;
pub mod line;
pub mod parts;
pub mod run;
pub mod tally;

pub use line::{
    Extracted, FIELD_BYTES, Hint, LINE_BYTES, Link, MailLocation, MailOrigin, ManifestLine, Member,
    Origin, Strength, bound_line, complete, line_id, strength,
};
pub use parts::{Part, cut, parse};
pub use run::{
    Activity, Checkpoint, Counters, FENCE, LIST_CAP, PART_BYTES, PART_LINES, Report, Resume,
    RunState, Status, TOP_DUPLICATES, checkpoint_key, fenced, is_fenced, job_key, manifest_part,
    part_key, rate, report_key, run_id, run_prefix, status_key, valid_run,
};
pub use tally::{DUP_CAP, Ending, Tally};

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// What `content.manifest` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        "content.manifest",
        "Run manifests: lines, ids, parts, checkpoints, counters, status and reports.",
        pigeon_kit::version!(),
    )
    .depends("content", "^0.1")
    .depends("content.archive", "^0.1")
    .tool(
        tool("keys")
            .read()
            .describe("The keys of a run's records, and a new run's id.")
            .input(json!({
                "type": "object",
                "properties": {
                    "run": { "type": "string" },
                    "seq": { "type": "integer", "minimum": 0 },
                    "account": { "type": "string" },
                    "bucket": { "type": "string" }
                }
            })),
    )
    .tool(
        tool("line_id")
            .read()
            .describe("A manifest line's stable id, from its origin and member chain.")
            .input(obj(&["origin"])),
    )
    .tool(
        tool("complete")
            .read()
            .describe("Whether an archive was opened completely, every member held: the proof.")
            .input(obj(&["lines"])),
    )
    .tool(
        tool("cut")
            .read()
            .describe("A run's open lines as manifest parts, each with the checkpoint after it.")
            .input(obj(&["run", "lines", "settled"])),
    )
    .tool(
        tool("report")
            .read()
            .describe("The report of lines recorded, as a run ending would write it.")
            .input(obj(&["lines", "ending"])),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// A new run's id for `account` and `bucket`: today's UTC day and a nonce, from `env`.
pub fn new_run(env: &Env, account: &str, bucket: &str) -> String {
    let day = env.day_utc().to_string().replace('-', "");
    let nonce = env.below("content.manifest.run", 1 << 24) as u32;
    run_id(&day, account, bucket, nonce)
}

/// `content.manifest`'s tools.
pub struct Manifest;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeysArgs {
    #[serde(default)]
    run: Option<String>,
    #[serde(default)]
    seq: Option<u64>,
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    bucket: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LineIdArgs {
    origin: Origin,
    #[serde(default)]
    chain: Vec<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompleteArgs {
    lines: Vec<ManifestLine>,
    #[serde(default)]
    chain_len: usize,
    #[serde(default)]
    reopened: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CutArgs {
    run: String,
    lines: Vec<ManifestLine>,
    #[serde(default)]
    settled_lines: Option<usize>,
    settled: Checkpoint,
    #[serde(default)]
    now: Option<Checkpoint>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recorded {
    line: ManifestLine,
    #[serde(default)]
    not_opened: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportArgs {
    #[serde(default)]
    counters: Counters,
    lines: Vec<Recorded>,
    #[serde(default)]
    links: bool,
    ending: Ending,
}

fn run_problem(why: impl Into<String>, at: &str) -> Problems {
    Problems::one(Problem::error(codes::RUN, why).at_path(at))
}

fn check_run(run: &str) -> Result<(), Problems> {
    if valid_run(run) {
        Ok(())
    } else {
        Err(run_problem(
            "a run id is 1 to 96 characters of `a-z0-9-`",
            "run",
        ))
    }
}

impl Pure for Manifest {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "keys" => {
                let a: KeysArgs = args(input)?;
                let mut out = serde_json::Map::new();
                if let (Some(account), Some(bucket)) = (&a.account, &a.bucket) {
                    out.insert("new_run".into(), json!(new_run(env, account, bucket)));
                }
                if let Some(run) = &a.run {
                    check_run(run)?;
                    out.insert("prefix".into(), json!(run_prefix(run)));
                    out.insert("job".into(), json!(job_key(run)));
                    out.insert("checkpoint".into(), json!(checkpoint_key(run)));
                    out.insert("status".into(), json!(status_key(run)));
                    out.insert("report".into(), json!(report_key(run)));
                    out.insert("part".into(), json!(part_key(run, a.seq.unwrap_or(0))));
                }
                Ok(Value::Object(out))
            }
            "line_id" => {
                let a: LineIdArgs = args(input)?;
                Ok(json!({ "id": line_id(&a.origin, &a.chain) }))
            }
            "complete" => {
                let a: CompleteArgs = args(input)?;
                Ok(match complete(&a.lines, a.chain_len, a.reopened) {
                    Some(proof) => json!({ "complete": true, "extracted": proof }),
                    None => json!({ "complete": false }),
                })
            }
            "cut" => {
                let a: CutArgs = args(input)?;
                check_run(&a.run)?;
                let settled_lines = a.settled_lines.unwrap_or(a.lines.len());
                if settled_lines > a.lines.len() {
                    return Err(Problems::one(
                        Problem::error(codes::LINE, "more settled lines than lines")
                            .at_path("settled_lines"),
                    ));
                }
                let parts = cut(&a.run, &a.lines, settled_lines, &a.settled, a.now.as_ref());
                Ok(json!({ "parts": parts }))
            }
            "report" => {
                let a: ReportArgs = args(input)?;
                check_run(&a.ending.run).map_err(|p| {
                    p.into_iter()
                        .map(|x| x.under("ending"))
                        .collect::<Problems>()
                })?;
                let mut tally = Tally::resume(a.counters, DUP_CAP);
                for r in &a.lines {
                    tally.record(&r.line, r.not_opened, a.links);
                }
                Ok(json!({ "report": tally.report(&a.ending) }))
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
