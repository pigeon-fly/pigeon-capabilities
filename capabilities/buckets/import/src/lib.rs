//! `buckets.import` (plan.md S4): copies a source bucket 1-to-1 into a temporary R2 bucket of
//! the space with Cloudflare's Super Slurper, then compares the two. Same keys, same bytes: it
//! is not the data bucket; `buckets.hydrate` reads it afterwards.
//!
//! A new capability reusing the name: the former `buckets.import` (0.4 and before, which
//! turned a bucket's objects into the space's blobs) is `buckets.hydrate` since 0.5.0
//! (plan.md S3). A space's record that pins `^0.4` or before is refused with that migration
//! (`spaces.host::RENAMED`); a pin of `^0.1` names this one.
//!
//! - [`temp_bucket`]: the temporary bucket's name, `<space>-temp-<source>-<YYYY-MM-DD>`.
//! - [`JobSpec`]: the job a person approves (`start`): the source, the temporary bucket, the
//!   approved time.
//! - [`slurper`]: Super Slurper's API as data: paths, the create body (`overwrite: false`),
//!   the job, its progress and logs.
//! - A retry ([`JobSpec::retry`], `retry_of`): a new run into an earlier run's temporary
//!   bucket, checked instead of created; Super Slurper copies only what is missing.
//! - [`Import`]: the run, a [`pigeon_kit::machine::Machine`]: create the bucket, mint the
//!   job's credentials (a `cloud.tokens` bucket token), start the job, follow it, revoke, and
//!   compare ([`compare()`], [`Merge`]); it ends with a [`Report`].
//! - The write `stop` (effect `update`): the job is paused, to be resumed or abandoned.
#![forbid(unsafe_code)]

pub mod codes;
pub mod compare;
pub mod job;
pub mod machine;
pub mod name;
pub mod slurper;

#[cfg(test)]
mod run_tests;

pub use compare::{Comparison, KEYS_MAX, Listed, Merge, Side, SizeDiffers, compare};
pub use job::{JobSpec, MAX_MINUTES, SourceSpec, valid_run};
pub use machine::{
    ATTEMPTS, Answer, Ask, BACKOFF_MS, BUSY_MS, Counts, Effect, Ending, Import, LOG_PAGE,
    MINTS_MAX, NOTED_MAX, Noted, Outcome, PAGE_KEYS, POLL_FAILURES_MAX, POLL_MS, Phase, Report,
    Token,
};
pub use name::{sanitize, temp_bucket, temp_prefix, valid_bucket};

use std::collections::BTreeMap;

use pigeon_kit::OptionSpec;
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::declare::{Effect as Does, MachineSpec, code, write};
use pigeon_kit::env::parse_date;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "buckets.import";

/// The fields of `start`'s job a delegation grant may bound: where it reads, the bucket it
/// fills, and its time. A start spends, so a grant must set a maximum.
pub const DELEGABLE: &[&str] = &[
    "source.account",
    "source.endpoint",
    "source.region",
    "source.bucket",
    "source.prefix",
    "bucket",
    "max_minutes",
];

/// How long a run may idle (paused) before it waits for the person to restart or abandon it:
/// 30 days.
pub const MAX_IDLE_MS: u64 = 30 * 24 * 3_600_000;

/// The options a space's selection may set (`[capabilities."buckets.import".options]`): where
/// a start copies from and for how long. Each source option it leaves unset is the
/// `buckets.hydrate` selection's of the same name, and the source's keys are always that
/// selection's `key_id` and `secret` slots: the source is the one the space hydrates from.
pub fn options() -> Vec<OptionSpec> {
    vec![
        OptionSpec::string("source")
            .label("Source")
            .hint(
                "The source's storage account, such as backblaze:home-a. Unset: buckets.hydrate's.",
            )
            .pattern(r"[a-z][a-z0-9-]{0,31}:[A-Za-z0-9._-]{1,128}")
            .mono()
            .optional(),
        OptionSpec::string("endpoint")
            .label("Endpoint")
            .hint("The source's S3 endpoint, https:// and a host. Unset: buckets.hydrate's.")
            .pattern(r"https://[A-Za-z0-9.-]+(:[0-9]{1,5})?")
            .max_len(253)
            .mono()
            .optional(),
        OptionSpec::string("region")
            .label("Region")
            .hint("The source's region, such as eu-central-003. Unset: buckets.hydrate's.")
            .pattern(r"[a-z0-9-]{1,64}")
            .mono()
            .optional(),
        OptionSpec::string("bucket")
            .label("Bucket")
            .hint("The bucket copied from. Unset: buckets.hydrate's.")
            .pattern(r"[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]")
            .mono()
            .optional(),
        OptionSpec::string("prefix")
            .label("Prefix")
            .hint("Only keys under this prefix. Unset: buckets.hydrate's, else the whole bucket.")
            .max_len(1024)
            .mono()
            .optional(),
        OptionSpec::string("key_id")
            .label("Key id secret")
            .hint(
                "The Worker secret holding the source's access key id, as ${IMPORT_KEY_ID}. \
                 Unset: buckets.hydrate's key_id.",
            )
            .pattern(r"\$\{[A-Z_]{1,64}\}")
            .mono()
            .optional(),
        OptionSpec::string("secret")
            .label("Secret key secret")
            .hint(
                "The Worker secret holding the source's secret key, as ${IMPORT_SECRET}. \
                 Unset: buckets.hydrate's secret.",
            )
            .pattern(r"\$\{[A-Z_]{1,64}\}")
            .mono()
            .optional(),
        OptionSpec::count("max_minutes")
            .label("Approved minutes")
            .hint("How long a start is approved for, at most 7 days (10080). Unset: 2 days.")
            .min(1)
            .max(MAX_MINUTES)
            .optional(),
    ]
}

/// The approved minutes of a start whose selection sets none: 2 days.
pub const DEFAULT_MINUTES: u64 = 2 * 24 * 60;

/// What `buckets.import` is: its machine, tools, writes, options and problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        NAME,
        "Copies a source bucket 1-to-1 into a temporary R2 bucket of the space with Cloudflare's Super Slurper, then compares the two.",
        pigeon_kit::version!(),
    )
    .machine(MachineSpec {
        effects: [
            "create_bucket",
            "check_bucket",
            "mint",
            "start_job",
            "poll",
            "logs",
            "pause",
            "resume",
            "abort",
            "revoke",
            "list",
            "sleep",
            "progress",
        ]
        .map(str::to_owned)
        .to_vec(),
        max_idle_ms: Some(MAX_IDLE_MS),
    })
    .tool(
        tool("temp_bucket")
            .read()
            .describe("The temporary bucket's name for a source, on a day, given the account's bucket names.")
            .input(obj(&["space", "source", "day"])),
    )
    .tool(
        tool("check")
            .read()
            .describe("Checks a job: what is wrong, and when its approved time ends.")
            .input(obj(&["job"])),
    )
    .tool(
        tool("compare")
            .read()
            .describe("Two listings, key to size, compared: missing, extra and of another size.")
            .input(obj(&["source", "target"])),
    )
    .tool(
        tool("start")
            .write()
            .describe("Start an import of a bucket into a temporary bucket of the space, or a retry into an earlier run's (retry_of).")
            .input(obj(&["job"])),
    )
    .tool(
        tool("stop")
            .write()
            .describe("Pause a run's job, to resume or abandon it.")
            .input(obj(&["space", "run"])),
    )
    .write(
        write("start")
            .summary("Copy a bucket into a new temporary bucket of the space (or, retrying, into an earlier run's), within the approved time")
            .effects(&[Does::Create, Does::Spend])
            .delegable(DELEGABLE),
    )
    .write(
        write("stop")
            .summary("Pause a run's job")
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

/// Which run to stop: the subject of the write `stop`. On the wire: `{"space", "run"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopSpec {
    pub space: String,
    pub run: String,
}

impl StopSpec {
    /// What is wrong with it (`buckets.import.job`).
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        if self.space.is_empty() {
            out.push(Problem::error(codes::JOB, "the space is named").at_path("space"));
        }
        if !valid_run(&self.run) {
            out.push(
                Problem::error(codes::JOB, "a run id is 1 to 96 of a-z, 0-9 and -").at_path("run"),
            );
        }
        out
    }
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
struct TempArgs {
    space: String,
    source: String,
    day: String,
    #[serde(default)]
    existing: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompareArgs {
    source: BTreeMap<String, u64>,
    target: BTreeMap<String, u64>,
}

impl Pure for Tools {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "temp_bucket" => {
                let a: TempArgs = args(input)?;
                let day = parse_date(&a.day).map_err(|p| p.under("day"))?;
                let bucket = temp_bucket(&a.space, &a.source, day, &a.existing)?;
                output(&json!({ "bucket": bucket }))
            }
            "check" => {
                let a: JobArgs = args(input)?;
                a.job.check().into_result(())?;
                let started = a.started_ms.unwrap_or(env.now_ms);
                output(&json!({
                    "ok": true,
                    "ends_ms": started.saturating_add(a.job.max_ms()),
                }))
            }
            "compare" => {
                let a: CompareArgs = args(input)?;
                let c = compare(&a.source, &a.target);
                output(&json!({ "same": c.same(), "comparison": c }))
            }
            "start" => {
                let a: JobArgs = args(input)?;
                a.job.check().into_result(())?;
                let subject = Subject::typed(Address::new(&a.job.space, NAME, "start"), &a.job)?;
                output(&json!({ "subjects": [subject] }))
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
    fn stop_only_narrows() {
        let d = super::declaration();
        let stop = d.writes.iter().find(|w| w.name == "stop").expect("stop");
        assert_eq!(stop.effects, [pigeon_kit::declare::Effect::Update]);
        assert!(!stop.destructive());
    }

    #[test]
    fn every_effect_is_declared() {
        use super::machine::Ask;
        let d = super::declaration();
        let declared = d.machine.expect("a machine").effects;
        let job = crate::job::tests::job();
        let asks = [
            Ask::CreateBucket { bucket: "b".into() },
            Ask::CheckBucket {
                bucket: "b".into(),
                run: "r".into(),
            },
            Ask::Mint {
                bucket: "b".into(),
                ttl_ms: 1,
            },
            Ask::StartJob {
                source: job.source,
                bucket: "b".into(),
                token: "t".into(),
            },
            Ask::Poll { job: "j".into() },
            Ask::Logs {
                job: "j".into(),
                offset: 0,
                limit: 1,
            },
            Ask::Pause { job: "j".into() },
            Ask::Resume { job: "j".into() },
            Ask::Abort { job: "j".into() },
            Ask::Revoke { token: "t".into() },
            Ask::List {
                side: super::Side::Source,
                bucket: "b".into(),
                prefix: None,
                token: None,
                max_keys: 1,
            },
        ];
        for a in &asks {
            assert!(declared.iter().any(|e| e == a.name()), "{}", a.name());
            let v = serde_json::to_value(a).expect("json");
            assert_eq!(v["effect"], a.name());
        }
        assert_eq!(declared.len(), asks.len() + 2);
    }
}
