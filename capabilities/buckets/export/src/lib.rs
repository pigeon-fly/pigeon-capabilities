//! `buckets.export`: copies objects from one of the space's bound R2 buckets into a Backblaze
//! B2 bucket (its S3-compatible API), key for key, adding only, then compares the two. The
//! way back of `buckets.import`: R2 → B2.
//!
//! - [`JobSpec`]: the job a person approves (`start`): the source bucket and prefix, the
//!   destination ([`DestSpec`]: B2 bucket, prefix, and whose key), dry run, the approved time,
//!   bytes and writes, shards, and whether a default retention is accepted.
//! - [`Export`]: the run, a [`pigeon_kit::machine::Machine`]: check the key
//!   (`buckets.backblaze::check_write_authorization`, never `deleteFiles`) and the Object Lock
//!   (`parse_lock`), walk the source, HEAD each key at the destination, copy what is absent
//!   (one PUT up to [`SINGLE_MAX`], else a multipart upload that resumes mid-object), verify
//!   each copy, then compare the two ([`Merge`]); it ends with a [`Report`].
//! - The write `stop` (effect `update`): the run stops, checkpointed, to be continued.
//!
//! Never deletes, never overwrites: a key already there is `same` (of the same size) or a
//! `conflict` (of another), and left as it is.
#![forbid(unsafe_code)]

pub mod codes;
pub mod job;
pub mod machine;

#[cfg(test)]
mod run_tests;

pub use job::{
    ACCOUNT_PREFIX, DestSpec, JobSpec, MAX_MINUTES, MAX_PARENT_RUN, MAX_SHARDS, Resume, Shard,
    SourceSpec, new_run, shard_of, shard_run, split, valid_run,
};
pub use machine::{
    ATTEMPTS, Answer, Ask, BACKOFF_MS, Conflict, Counts, Effect, Ending, Entry, Export, Failure,
    Found, HEAD_FAILS_MAX, HEAD_KEYS, Headed, Line, META_SHA256, NOTES_MAX, Outcome, PAGE_KEYS,
    PartDone, Pending, Phase, Report, SINGLE_MAX, Stage, StopWhy, THROTTLE_TRIES, Upload, Work,
    part_size,
};
pub use pigeon_buckets::{Comparison, KEYS_MAX, Listed, Merge, Side, compare};

use std::collections::BTreeMap;

use pigeon_kit::OptionSpec;
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::declare::{Effect as Does, MachineSpec, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "buckets.export";

/// The fields of `start`'s job a delegation grant may bound: what it reads, where it writes,
/// with whose key, and its time, bytes and writes. A start spends, so a grant must set a
/// maximum.
pub const DELEGABLE: &[&str] = &[
    "source.bucket",
    "source.prefix",
    "dest.account",
    "dest.name",
    "dest.region",
    "dest.bucket",
    "dest.prefix",
    "max_minutes",
    "max_bytes",
    "max_writes",
];

/// How long a run may idle before the host gives up on it: 30 days.
pub const MAX_IDLE_MS: u64 = 30 * 24 * 3_600_000;

/// The approved minutes of a start whose selection sets none: 2 days.
pub const DEFAULT_MINUTES: u64 = 2 * 24 * 60;

/// The options a space's selection may set (`[capabilities."buckets.export".options]`): the
/// destination a start writes to, the Worker secrets holding its key, and for how long.
pub fn options() -> Vec<OptionSpec> {
    vec![
        OptionSpec::string("account")
            .label("Destination account")
            .hint("Whose key writes, such as backblaze:home-a.")
            .pattern(r"backblaze:[A-Za-z0-9._-]{1,128}")
            .mono()
            .optional(),
        OptionSpec::string("region")
            .label("Region")
            .hint("The B2 bucket's region, such as us-west-004.")
            .pattern(r"[a-z0-9-]{1,64}")
            .mono()
            .optional(),
        OptionSpec::string("bucket")
            .label("Bucket")
            .hint("The B2 bucket copied into.")
            .pattern(r"[A-Za-z0-9-]{6,50}")
            .mono()
            .optional(),
        OptionSpec::string("prefix")
            .label("Prefix")
            .hint("Where the copied keys go in the B2 bucket. Unset: at its root.")
            .max_len(1024)
            .mono()
            .optional(),
        OptionSpec::string("key_id")
            .label("Key id secret")
            .hint("The Worker secret holding the B2 key's id, as ${EXPORT_KEY_ID}.")
            .pattern(r"\$\{[A-Z_]{1,64}\}")
            .mono()
            .optional(),
        OptionSpec::string("secret")
            .label("Secret key secret")
            .hint("The Worker secret holding the B2 key's secret, as ${EXPORT_SECRET}.")
            .pattern(r"\$\{[A-Z_]{1,64}\}")
            .mono()
            .optional(),
        OptionSpec::list("include")
            .label("Only under")
            .hint(
                "Only the keys that start with one of these, such as blobs/; every other key \
                 stays out of every start. Unset: every key.",
            )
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

/// What `buckets.export` is: its machine, tools, writes, options and problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        NAME,
        "Copies objects from one of the space's R2 buckets into a Backblaze B2 bucket, key for key, adding only, then compares the two.",
        pigeon_kit::version!(),
    )
    .depends("buckets", "^0.1")
    .depends("buckets.s3", "^0.1")
    .depends("transfer", "^0.1")
    .machine(MachineSpec {
        effects: [
            "check_key",
            "lock",
            "list_source",
            "list_dest",
            "head",
            "put",
            "create_multipart",
            "put_part",
            "complete",
            "abort",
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
            .describe("Checks a job: what is wrong, what it would do, and when its approved time ends.")
            .input(obj(&["job"])),
    )
    .tool(
        tool("keys")
            .read()
            .describe("The destination key of each source key, for a job.")
            .input(obj(&["job", "keys"])),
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
            .describe("Start an export of one of the space's buckets into a Backblaze B2 bucket.")
            .input(obj(&["job"])),
    )
    .tool(
        tool("stop")
            .write()
            .describe("Stop a run, checkpointed, to continue it later.")
            .input(obj(&["space", "run"])),
    )
    .write(
        write("start")
            .summary("Copy a bucket's objects into a Backblaze B2 bucket, adding only, within the approved time and budget")
            .effects(&[Does::Create, Does::Spend])
            .delegable(DELEGABLE),
    )
    .write(
        write("stop")
            .summary("Stop a run, checkpointed")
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
    /// What is wrong with it (`buckets.export.job`).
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

/// What a job would do, in a line.
pub fn says(job: &JobSpec) -> String {
    let src = &job.source;
    let d = &job.dest;
    let mut s = format!(
        "{} {}/{} into the B2 bucket {}/{} with {}'s key, adding only",
        if job.dry_run {
            "Would copy (dry run)"
        } else {
            "Copies"
        },
        src.bucket,
        src.prefix,
        d.bucket,
        d.prefix,
        d.account
    );
    if !job.include.is_empty() {
        s.push_str(&format!(", only keys under {}", job.include.join(", ")));
    }
    if let Some(n) = job.shards.filter(|n| *n > 1) {
        s.push_str(&format!(", in {n} shards"));
    }
    if let Some(b) = job.max_bytes {
        s.push_str(&format!(", at most {b} bytes"));
    }
    if let Some(w) = job.max_writes {
        s.push_str(&format!(", at most {w} objects"));
    }
    s.push_str(&format!(", within {} minutes", job.max_minutes));
    if job.resume.is_some() || job.resumes.is_some() {
        s.push_str(", continuing a stopped run");
    }
    s
}

/// `buckets.export`'s tools.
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
struct KeysArgs {
    job: JobSpec,
    keys: Vec<String>,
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
            "keys" => {
                let a: KeysArgs = args(input)?;
                a.job.check().into_result(())?;
                let keys: Vec<Value> = a
                    .keys
                    .iter()
                    .map(|k| json!({ "key": k, "dest_key": a.job.dest_key(k) }))
                    .collect();
                output(&json!({ "keys": keys }))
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
    use pigeon_transfer::ChainDigest;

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
        let k = || "k".to_owned();
        let asks = [
            Ask::CheckKey,
            Ask::Lock,
            Ask::ListSource {
                prefix: String::new(),
                start_after: None,
                cursor: None,
                limit: 1,
            },
            Ask::ListDest {
                prefix: String::new(),
                token: None,
                limit: 1,
            },
            Ask::Head { keys: vec![k()] },
            Ask::Put {
                source_key: k(),
                dest_key: k(),
                size: 1,
                etag: None,
                if_none_match: false,
            },
            Ask::CreateMultipart {
                dest_key: k(),
                if_none_match: false,
            },
            Ask::PutPart {
                source_key: k(),
                etag: None,
                dest_key: k(),
                upload_id: "u".into(),
                part: 1,
                offset: 0,
                length: 1,
                last: true,
                sha_state: ChainDigest::default(),
            },
            Ask::Complete {
                dest_key: k(),
                upload_id: "u".into(),
                parts: Vec::new(),
            },
            Ask::Abort {
                dest_key: k(),
                upload_id: "u".into(),
            },
        ];
        for a in &asks {
            assert!(declared.iter().any(|e| e == a.name()), "{}", a.name());
            let v = serde_json::to_value(a).expect("json");
            assert_eq!(v["effect"], a.name());
        }
        assert_eq!(declared.len(), asks.len() + 3);
    }

    #[test]
    fn delegable_fields_are_the_jobs() {
        let v = serde_json::to_value(crate::job::tests::job()).expect("json");
        for f in super::DELEGABLE {
            let mut at = &v;
            for part in f.split('.') {
                at = &at[part];
            }
            let optional = ["max_bytes", "max_writes"].contains(f);
            assert!(optional || !at.is_null(), "{f}");
        }
    }
}
