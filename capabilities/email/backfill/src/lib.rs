//! `email.backfill`: imports mail into the space (design.md, "Domains and roles" and "Goal
//! tree"; mapping.md, the Data Worker's `mail_backfill*` and `pigeon-cli`'s `mail-sync`).
//!
//! - [`JobSpec`]: the run's job (`job.json`, never a secret): the account, the source (an
//!   IMAP preset with the person's choice of mailboxes, Bridge with its pinned certificate,
//!   or a Proton export), and its limits (largest message, time, batch).
//! - [`Backfill`]: the importer, a [`pigeon_kit::machine::Machine`]. Its host does the I/O the
//!   effects ask for ([`Ask`]: connect, an IMAP request, an export page or file, stage, head,
//!   put, write, record); each mailbox has a cursor ([`Folder`]) that a UIDVALIDITY change
//!   starts again. It resumes across versions: schema 2, and schema 1, today's platform run
//!   or CLI cursors ([`migrate`]). It ends with a [`Receipt`]: the content report and each
//!   mailbox's summary.
//! - The write `start` (effects `create` and `spend`): the job a person approves.
//! - Read tools for the console (`console.toml`): `runs` and `status`.
#![forbid(unsafe_code)]

pub mod codes;
pub mod folders;
pub mod job;
pub mod machine;
pub mod migrate;

pub use folders::{Counts, Folder, Summary, refresh, summaries};
pub use job::{BRIDGE, JobSpec, MAX_MESSAGE, MAX_MESSAGE_CEILING, SourceSpec};
pub use machine::{
    ATTEMPTS, Answer, Ask, BACKOFF_MS, Budget, Current, Effect, End, Backfill, Item, Message, Notice,
    Outcome, PAGE_FILES, Phase, Receipt, RunFile, SINGLE_MAX, Spent, page,
};

use pigeon_email::Mailbox;
use pigeon_email_protonmail::File;
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::declare::{Effect as Does, MachineSpec, code, secret, write};
use pigeon_kit::machine::{Machine, args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "email.backfill";

/// How long a run's snapshot may idle before it waits for the person to restart or abandon
/// it: 30 days, as `buckets.import` (design.md, open question 16).
pub const MAX_IDLE_MS: u64 = 30 * 24 * 3_600_000;

/// What `email.backfill` is: its machine, tools, write, secret and problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        NAME,
        "Imports a mailbox into the space: IMAP (gmail, fastmail, icloud, generic, Proton Mail Bridge) or a Proton Mail export, message by message, resumable across versions.",
        pigeon_kit::version!(),
    )
    .depends("content", "^0.1")
    .depends("content.archive", "^0.1")
    .depends("content.manifest", "^0.1")
    .depends("email", "^0.1")
    .depends("email.imap", "^0.1")
    .depends("email.protonmail", "^0.1")
    .depends("transfer", "^0.1")
    .secret(secret("password").purpose(
        "The mail account's password (an app password, or Bridge's). The host passes it to the IMAP login of a connect effect and nowhere else; it is in no job, effect or snapshot.",
    ))
    .machine(MachineSpec {
        effects: [
            "connect",
            "mail",
            "files",
            "read",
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
            .describe("Checks a job: what is wrong, the provider, where it connects and when it stops.")
            .input(obj(&["job"])),
    )
    .tool(
        tool("plan")
            .read()
            .describe("Which mailboxes a job reads from a listing, or which messages from an export's page of files.")
            .input(obj(&["job"])),
    )
    .tool(
        tool("runs")
            .read()
            .describe("Import runs, from their status records, as rows.")
            .input(obj(&["runs"])),
    )
    .tool(
        tool("status")
            .read()
            .describe("One run's state: where it is, its counts, each mailbox and the notices.")
            .input(obj(&["state"])),
    )
    .tool(
        tool("start")
            .write()
            .describe("Start importing mail into the space.")
            .input(obj(&["job"])),
    )
    .write(
        write("start")
            .summary("Import a mailbox's messages into the space, within the approved time")
            .effects(&[Does::Create, Does::Spend]),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `email.backfill`'s tools.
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
struct PlanArgs {
    job: JobSpec,
    #[serde(default)]
    mailboxes: Vec<Mailbox>,
    #[serde(default)]
    files: Vec<File>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunsArgs {
    runs: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusArgs {
    state: Value,
}

/// One run's row, from its status record (`content.manifest`'s `Status`).
fn row(status: &Value) -> Value {
    let c = &status["counters"];
    let n = |k: &str| c[k].as_u64().unwrap_or(0);
    json!({
        "run": status["run"],
        "state": status["state"],
        "dry_run": status["dry_run"].as_bool().unwrap_or(false),
        "messages": n("files"),
        "stored": n("uploaded") + n("would_upload"),
        "duplicates": n("duplicates"),
        "failed": n("failed"),
        "bytes_read": n("bytes_read"),
        "started_ms": status["started_ms"],
        "updated_ms": status["updated_ms"],
        "last_error": status["last_error"],
    })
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
                let mut out = json!({
                    "ok": true,
                    "provider": a.job.provider(),
                    "max_message": a.job.max_message(),
                });
                if let Some(e) = a.job.endpoint()? {
                    out["endpoint"] = json!(e);
                }
                if let Some(stop) = a.job.stop_at_ms(started) {
                    out["stop_at_ms"] = json!(stop);
                }
                output(&out)
            }
            "plan" => {
                let a: PlanArgs = args(input)?;
                a.job.check().into_result(())?;
                match &a.job.source {
                    SourceSpec::Imap {
                        preset, selection, ..
                    } => {
                        let p = if preset == BRIDGE {
                            pigeon_email_protonmail::bridge::preset()?
                        } else {
                            pigeon_email_imap::preset(preset)?
                        };
                        output(&p.plan(a.mailboxes, selection))
                    }
                    SourceSpec::Export { shape, .. } => {
                        let (items, after, left) = page(a.files, *shape, None, false);
                        output(&json!({ "items": items, "after": after, "left": left }))
                    }
                }
            }
            "runs" => {
                let a: RunsArgs = args(input)?;
                let rows: Vec<Value> = a.runs.iter().map(row).collect();
                output(&json!({ "runs": rows }))
            }
            "status" => {
                let a: StatusArgs = args(input)?;
                let i = Backfill::load(a.state)?;
                let r = i.tally.counters.clone();
                let state = i.ending.as_ref().map_or_else(
                    || {
                        if i.phase == Phase::Start {
                            "queued".to_owned()
                        } else {
                            "running".to_owned()
                        }
                    },
                    |e| json!(e.state).as_str().unwrap_or("done").to_owned(),
                );
                output(&json!({
                    "run": i.job.run,
                    "provider": i.job.provider(),
                    "account": i.job.account,
                    "state": state,
                    "phase": i.phase,
                    "dry_run": i.job.dry_run,
                    "messages": r.files,
                    "stored": r.uploaded + r.would_upload,
                    "duplicates": r.duplicates,
                    "failed": r.failed,
                    "bytes_read": r.bytes_read,
                    "folders": summaries(&i.folders)
                        .into_iter()
                        .map(|f| {
                            let mut v = json!(f);
                            v["left_out"] = json!(f.skip.map_or("", |s| s.word()));
                            v
                        })
                        .collect::<Vec<_>>(),
                    "notices": i.notices,
                }))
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
