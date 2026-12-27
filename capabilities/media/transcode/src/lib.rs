//! `media.transcode`: makes a lighter copy of each video, sound and picture the space holds,
//! checks it, and records what it was made from.
//!
//! - [`JobSpec`]: the job a person approves (`start`).
//! - [`Transcode`]: the run, a [`pigeon_kit::machine::Machine`]. It ends with a [`Report`].
//! - [`Ask`] and [`Answer`]: what its host does. The README has the host's contract.
//!
//! It never changes or deletes a source.
#![forbid(unsafe_code)]

pub mod ask;
pub mod codes;
pub mod job;
pub mod machine;
pub mod work;

#[cfg(test)]
mod run_tests;

pub use ask::{
    Answer, Ask, Effect, Entry, File, Kept, Outcome, Ran, SOURCE_HOST, Seen, Text, WORK,
};
pub use job::{JobSpec, MAX_MINUTES, MAX_SHARDS, Resume, Shard, new_run, shard_of, valid_run};
pub use machine::{Counts, Ending, Failure, Line, Phase, Report, Transcode};
pub use work::{PIECES, TOLD};

use pigeon_kit::OptionSpec;
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::declare::{Effect as Does, MachineSpec, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "media.transcode";

/// The fields of `start`'s job a delegation grant may bound.
pub const DELEGABLE: &[&str] = &["image", "max_minutes", "max_files", "max_bytes", "shards"];

/// How long a run may idle before the host gives up on it: 30 days.
pub const MAX_IDLE_MS: u64 = 30 * 24 * 3_600_000;

/// Every effect the run asks for.
const EFFECTS: [&str; 14] = [
    "list_sources",
    "look",
    "begin",
    "fetch",
    "run",
    "list_work",
    "store",
    "load",
    "tell",
    "record",
    "drop",
    "checkpoint",
    "sleep",
    "progress",
];

/// What `media.transcode` is: its machine, tools, writes, options and problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        NAME,
        "Makes a lighter copy of each video, sound and picture the space holds, checks it, and records what it was made from.",
        pigeon_kit::version!(),
    )
    .depends("content", "^0.1")
    .depends("content.renditions", "^0.1")
    .depends("media", "^0.1")
    .depends("media.ffmpeg", "^0.1")
    .depends("media.images", "^0.1")
    .machine(MachineSpec {
        effects: EFFECTS.map(str::to_owned).to_vec(),
        max_idle_ms: Some(MAX_IDLE_MS),
    })
    .tool(
        tool("check")
            .read()
            .describe("Checks a job: what is wrong, what it would do, and when its time ends.")
            .input(obj(&["job"])),
    )
    .tool(
        tool("start")
            .write()
            .describe("Start making lighter copies of the space's media.")
            .input(obj(&["job"])),
    )
    .tool(
        tool("stop")
            .write()
            .describe("Stop a run, to continue it later.")
            .input(obj(&["space", "run"])),
    )
    .write(
        write("start")
            .summary("Make and store lighter copies of the space's media, within the approved time and budget")
            .effects(&[Does::Create, Does::Spend])
            .delegable(DELEGABLE),
    )
    .write(
        write("stop")
            .summary("Stop a run, to continue it later")
            .effects(&[Does::Update]),
    )
    .option(
        OptionSpec::count("max_minutes")
            .label("Approved minutes")
            .hint("How long a start is approved for, at most 7 days (10080). Unset: 1 day.")
            .min(1)
            .max(MAX_MINUTES)
            .optional(),
    )
    .option(
        OptionSpec::count("shards")
            .label("Containers at once")
            .hint("How many run side by side, at most 16. Unset: 1.")
            .min(1)
            .max(u64::from(MAX_SHARDS))
            .optional(),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// Which run to stop: the subject of the write `stop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopSpec {
    pub space: String,
    pub run: String,
}

impl StopSpec {
    /// What is wrong with it (`media.transcode.job`).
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
    let kinds: Vec<&str> = [
        (pigeon_content::Kind::Video, "video"),
        (pigeon_content::Kind::Audio, "audio"),
        (pigeon_content::Kind::Image, "image"),
    ]
    .iter()
    .filter(|(k, _)| job.kinds.contains(k))
    .map(|(_, s)| *s)
    .collect();
    let mut s = format!(
        "{} lighter copies of {} files, leaving every source as it is",
        if job.dry_run {
            "Would make (dry run)"
        } else {
            "Makes"
        },
        kinds.join(", "),
    );
    if let Some(n) = job.max_files {
        s.push_str(&format!(", at most {n} files"));
    }
    if let Some(n) = job.max_bytes {
        s.push_str(&format!(", at most {n} bytes read"));
    }
    if let Some(n) = job.max_size {
        s.push_str(&format!(", none over {n} bytes"));
    }
    s.push_str(&format!(", within {} minutes", job.max_minutes));
    if !job.dry_run {
        let n = job.shard_count();
        let hours = (job.max_minutes * u64::from(n)).div_ceil(60);
        s.push_str(&format!(
            " in {n} container(s), {hours} container-hours at most"
        ));
    }
    if job.resume.is_some() || job.resumes.is_some() {
        s.push_str(", continuing a stopped run");
    }
    s
}

/// `media.transcode`'s tools.
pub struct Tools;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobArgs {
    job: JobSpec,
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
                output(&json!({
                    "ok": true,
                    "says": says(&a.job),
                    "shards": a.job.shard_count(),
                    "ends_ms": a.job.deadline_ms(env.now_ms),
                }))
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
    fn neither_write_destroys() {
        for w in super::declaration().writes {
            assert!(!w.destructive(), "{}", w.name);
        }
    }
}
