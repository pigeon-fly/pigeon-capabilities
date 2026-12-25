//! `pigeon import` (plan.md S4): a bucket copied into a temporary R2 bucket of the space by
//! Cloudflare's Super Slurper, run by the space's executor once its approver approves the start
//! with the passkey. Everything here goes through the console with the proposer key:
//!
//! - `start [--prefix P] [--minutes N] [--reason R] [--yes]`: the job made from the record's
//!   options (`runtime.transport::copies`, as the console's card makes it), printed, then
//!   `buckets.import.start` proposed.
//! - `status [<run>]`: the newest runs, or one with its report.
//! - `stop <run>`, `resume <run>`, `abandon <run>`: asked of the run, done by the executor
//!   at once (stop pauses the job; resume goes on within the approved time; abandon aborts it
//!   and revokes its tokens, keeping the temporary bucket).
//! - `compare <run>`: a run that ended after its job completed lists and compares the two
//!   buckets again, copying nothing (a comparison that failed, or a bucket changed since).
//! - `retry <run> [--minutes N] [--reason R] [--yes]`: an ended run's job (read at
//!   `COPY_STATUS`) again under a new run id, into the same temporary bucket, `retry_of` naming
//!   the run (`runtime.transport::copies::check_retry`), printed, then `buckets.import.start`
//!   proposed as `start` proposes. Super Slurper never overwrites: only what is missing is
//!   copied (objects that failed, say), and the two buckets are compared whole again.
//!
//! `import` was `buckets.import`'s former engine, now `pigeon hydrate`: a folder, an
//! `s3://` path or that command's flags after `import` are answered with that hint ([`hint`]).

use std::path::Path;

use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use pigeon_buckets_import::JobSpec;
use pigeon_kit::Env;
use pigeon_runtime_transport::console::{
    FEATURE_IMPORT, FEATURE_IMPORT_COMPARE, FEATURE_IMPORT_RETRY, WRITE_PATH, WriteSubmission,
};
use pigeon_web_console::host::copies::{
    COPY_ABANDON, COPY_COMPARE, COPY_RESUME, COPY_STATUS, COPY_STOP, CopyAsk, CopyForm,
    CopyStatusAsk,
};
use serde_json::Value;

use crate::{
    confirm_proposal, console_at, load, now_ms, os_seed, settings, waits_for, worker_with,
    write_proposed_text,
};

/// The subcommands `pigeon import` takes.
pub const SUBCOMMANDS: &[&str] = &[
    "start", "status", "stop", "resume", "abandon", "compare", "retry", "help",
];

#[derive(Subcommand, Clone, Debug)]
pub enum CopyCommand {
    /// Propose a copy of the source bucket (the record's options) into a new temporary R2
    /// bucket, for the approver's passkey.
    Start {
        /// Only keys under this prefix (the options' by default; empty for the whole bucket).
        #[arg(long)]
        prefix: Option<String>,
        /// The approved minutes, from the run's start (the options' by default; at most 10080).
        #[arg(long)]
        minutes: Option<u64>,
        /// Why, as the proposal's card says.
        #[arg(long, default_value = "")]
        reason: String,
        /// Propose without asking.
        #[arg(long)]
        yes: bool,
        /// Where the console answers (default: https://<the console name>).
        #[arg(long)]
        origin: Option<String>,
    },
    /// The newest runs, or run <RUN> with its report.
    Status {
        run: Option<String>,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Pause run <RUN>'s job, to resume or abandon later.
    Stop {
        run: String,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Resume run <RUN>'s paused job, within its approved time.
    Resume {
        run: String,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Abort run <RUN>'s job and revoke its tokens; the temporary bucket is kept.
    Abandon {
        run: String,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Compare ended run <RUN>'s two buckets again (its job completed); copies nothing.
    Compare {
        run: String,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Propose a new run copying into ended run <RUN>'s temporary bucket what is not there
    /// yet (Super Slurper never overwrites), for the approver's passkey.
    Retry {
        run: String,
        /// The approved minutes, from the retry's start (the run's by default; at most 10080).
        #[arg(long)]
        minutes: Option<u64>,
        /// Why, as the proposal's card says.
        #[arg(long, default_value = "")]
        reason: String,
        /// Propose without asking.
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        origin: Option<String>,
    },
}

/// What `pigeon import <args>` answers when `args` are the former import's (`pigeon hydrate`'s):
/// a folder, an `s3://` path, or a flag first. None when they are this command's.
pub fn hint(args: &[String]) -> Option<String> {
    // The command: the first word that is neither a flag nor `--root`'s value.
    let mut at = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--root" => i += 2,
            a if a.starts_with('-') => i += 1,
            _ => {
                at = Some(i);
                break;
            }
        }
    }
    let at = at.filter(|&i| args[i] == "import")?;
    let first = args.get(at + 1)?;
    if SUBCOMMANDS.contains(&first.as_str()) || first == "-h" || first == "--help" {
        return None;
    }
    let rest = args[at + 1..].join(" ");
    Some(format!(
        "`pigeon import` copies a bucket into R2 with Super Slurper: start | status | stop | \
         resume | abandon | compare | retry.\nA folder, an s3:// path or a run here is `pigeon hydrate`'s now: did \
         you mean `pigeon hydrate {rest}`?"
    ))
}

/// What `start` and `retry` print of the job before it is proposed.
pub fn job_text(job: &JobSpec) -> String {
    let s = &job.source;
    let into = match &job.retry_of {
        Some(of) => format!(
            "into run {of}'s bucket {}, only what is not there yet",
            job.bucket
        ),
        None => format!("into the new bucket {}", job.bucket),
    };
    format!(
        "run {}\n  copies {} {}/{} ({})\n  {into}\n  approved for {} minutes from its start\n",
        job.run,
        s.account,
        s.bucket,
        s.prefix.as_deref().unwrap_or(""),
        s.endpoint,
        job.max_minutes
    )
}

fn count(v: &Value, k: &str) -> u64 {
    v["figures"][k].as_u64().unwrap_or(0)
}

/// One run's line, as `status` lists it.
pub fn run_line(v: &Value) -> String {
    let s = |k: &str| v[k].as_str().unwrap_or("?").to_owned();
    let asked = v["asked"]["want"]
        .as_str()
        .map(|w| format!(" ({w} asked)"))
        .unwrap_or_default();
    let mut line = format!(
        "{} {}{asked} into {}: {} of {} copied, {} skipped, {} failed",
        s("run"),
        s("status"),
        v["job"]["bucket"].as_str().unwrap_or("?"),
        count(v, "transferred"),
        count(v, "objects"),
        count(v, "skipped"),
        count(v, "failed"),
    );
    if let Some(e) = v["error"].as_str() {
        line.push_str(&format!("\n    {e}"));
    }
    line
}

/// What `status <run>` prints of a run's report.
pub fn report_text(report: &Value) -> String {
    if report.is_null() {
        return "  no report yet: it has not ended\n".into();
    }
    let mut out = String::new();
    if let Some(of) = report["retry_of"].as_str() {
        out.push_str(&format!("  a retry of run {of}, into its bucket\n"));
    }
    if let Some(c) = report.get("comparison").filter(|c| !c.is_null()) {
        out.push_str(&format!(
            "  compared: {} in the source, {} in the bucket; {} missing, {} extra, {} of \
             another size\n",
            c["source_objects"], c["target_objects"], c["missing"], c["extra"], c["size_differs"]
        ));
        for (field, said) in [
            ("repeated", "keys listed again while held, read once"),
            (
                "reordered",
                "keys listed after a later key, compared in their place",
            ),
            (
                "unplaced",
                "keys listed after a later key that could not be placed",
            ),
        ] {
            if let Some(n) = c[field].as_u64().filter(|n| *n > 0) {
                out.push_str(&format!("  {field}: {n} {said}\n"));
            }
        }
        for k in c["unplaced_keys"].as_array().into_iter().flatten().take(20) {
            out.push_str(&format!(
                "  unplaced: {}\n",
                k["key"].as_str().unwrap_or("?")
            ));
        }
    }
    for (what, k) in [("failed", "failed_keys"), ("skipped", "skipped_keys")] {
        for n in report[k].as_array().into_iter().flatten().take(20) {
            out.push_str(&format!(
                "  {what}: {} {}\n",
                n["key"].as_str().unwrap_or("?"),
                n["message"].as_str().unwrap_or("")
            ));
        }
    }
    for t in report["tokens"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "  token {} {}\n",
            t["id"].as_str().unwrap_or("?"),
            if t["revoked"] == true {
                "revoked"
            } else {
                "not revoked"
            }
        ));
    }
    for p in report["problems"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "  problem: {}\n",
            p["message"].as_str().unwrap_or("?")
        ));
    }
    // Objects not copied: a retry into the same bucket copies only those.
    let missing = report["comparison"]["missing"].as_u64().unwrap_or(0);
    if (report["failed"].as_u64().unwrap_or(0) > 0 || missing > 0)
        && report["ending"] != "aborted"
        && let Some(run) = report["run"].as_str()
    {
        out.push_str(&format!(
            "  retry: pigeon import retry {run} copies into the same bucket only what is not \
             there yet\n"
        ));
    }
    // What follows a copy (plan.md S5): bind the temporary bucket, then hydrate from it.
    if report["ending"] == "done"
        && let Some(b) = report["bucket"].as_str()
    {
        out.push_str(&format!(
            "  next: add {b} to [buckets] imported in .pigeon/host.toml and approve the plan; \
             then set imported = \"{b}\" in [capabilities.\"buckets.hydrate\".options] and \
             run pigeon hydrate start\n"
        ));
    }
    out
}

fn refused(status: u16, answer: &Value) -> Result<()> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    bail!(
        "the console refused it (HTTP {status}): {}",
        answer["error"].as_str().unwrap_or("no reason given")
    )
}

/// Runs `pigeon import <cmd>` for the repository at `root`.
pub async fn run(root: &Path, cmd: CopyCommand) -> Result<()> {
    let r = load(root)?;
    if !settings(&r).runs_executor() {
        bail!(
            "{} names no console: an import is proposed to a space's console",
            pigeon_spaces::host::PATH
        );
    }
    let origin = match &cmd {
        CopyCommand::Start { origin, .. }
        | CopyCommand::Status { origin, .. }
        | CopyCommand::Stop { origin, .. }
        | CopyCommand::Resume { origin, .. }
        | CopyCommand::Abandon { origin, .. }
        | CopyCommand::Compare { origin, .. }
        | CopyCommand::Retry { origin, .. } => origin.clone(),
    };
    let c = console_at(&r, origin.as_deref())?;
    if matches!(cmd, CopyCommand::Compare { .. }) {
        worker_with(&c, FEATURE_IMPORT_COMPARE, "an import compared again").await?;
    } else if matches!(cmd, CopyCommand::Retry { .. }) {
        worker_with(
            &c,
            FEATURE_IMPORT_RETRY,
            "an import retried into its bucket",
        )
        .await?;
    } else {
        worker_with(&c, FEATURE_IMPORT, "bucket imports").await?;
    }
    match cmd {
        CopyCommand::Start {
            prefix,
            minutes,
            reason,
            yes,
            ..
        } => {
            let (status, kept) = c.post_any(COPY_STATUS, &CopyStatusAsk::default()).await?;
            refused(status, &kept)?;
            let existing: Vec<String> = kept["runs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|k| k["job"]["bucket"].as_str().map(str::to_owned))
                .collect();
            let form = CopyForm {
                prefix,
                max_minutes: minutes,
                reason: reason.clone(),
            };
            let env = Env::new(now_ms(), os_seed().map_err(|e| anyhow!(e))?);
            let (job, subject) = pigeon_runtime_transport::copies::check_start(
                &r.space.record,
                &form,
                &existing,
                &env,
            )
            .map_err(|e| anyhow!("the start does not hold: {e}"))?;
            print!("{}", job_text(&job));
            confirm_proposal(yes, &format!("propose run {} for its approval?", job.run))?;
            let reason = if reason.trim().is_empty() {
                "copy a bucket into R2".to_owned()
            } else {
                reason
            };
            let (status, answer) = c
                .post_any(
                    WRITE_PATH,
                    &WriteSubmission {
                        subject,
                        reason,
                        also: Vec::new(),
                    },
                )
                .await?;
            refused(status, &answer)?;
            print!("{}", write_proposed_text(&answer, &waits_for(&r, &c)));
        }
        CopyCommand::Status { run, .. } => {
            let (status, answer) = c
                .post_any(COPY_STATUS, &CopyStatusAsk { run: run.clone() })
                .await?;
            refused(status, &answer)?;
            if run.is_some() {
                println!("{}", run_line(&answer["run"]));
                print!("{}", report_text(&answer["report"]));
            } else {
                let runs = answer["runs"].as_array().cloned().unwrap_or_default();
                if runs.is_empty() {
                    println!("no import has run here");
                }
                for v in &runs {
                    println!("{}", run_line(v));
                }
            }
        }
        CopyCommand::Stop { run, .. } => ask(&c, COPY_STOP, run).await?,
        CopyCommand::Resume { run, .. } => ask(&c, COPY_RESUME, run).await?,
        CopyCommand::Abandon { run, .. } => ask(&c, COPY_ABANDON, run).await?,
        CopyCommand::Compare { run, .. } => ask(&c, COPY_COMPARE, run).await?,
        CopyCommand::Retry {
            run,
            minutes,
            reason,
            yes,
            ..
        } => {
            let (status, answer) = c
                .post_any(
                    COPY_STATUS,
                    &CopyStatusAsk {
                        run: Some(run.clone()),
                    },
                )
                .await?;
            refused(status, &answer)?;
            let env = Env::new(now_ms(), os_seed().map_err(|e| anyhow!(e))?);
            let (job, subject) = retry_of(&answer["run"], minutes, &env)?;
            print!("{}", job_text(&job));
            confirm_proposal(
                yes,
                &format!("propose run {} retrying {run} for its approval?", job.run),
            )?;
            let reason = if reason.trim().is_empty() {
                format!("retry import {run} into {}", job.bucket)
            } else {
                reason
            };
            let (status, answer) = c
                .post_any(
                    WRITE_PATH,
                    &WriteSubmission {
                        subject,
                        reason,
                        also: Vec::new(),
                    },
                )
                .await?;
            refused(status, &answer)?;
            print!("{}", write_proposed_text(&answer, &waits_for(&r, &c)));
        }
    }
    Ok(())
}

/// The retry of the run `kept` (as `status <run>` answers it: its `job` and `status`), for
/// `minutes` (the run's when none): refused unless it has ended.
pub fn retry_of(
    kept: &Value,
    minutes: Option<u64>,
    env: &Env,
) -> Result<(JobSpec, pigeon_kit::change::Subject)> {
    let job: JobSpec = serde_json::from_value(kept["job"].clone())
        .map_err(|e| anyhow!("the run's job does not read: {e}"))?;
    let status = kept["status"].as_str().unwrap_or("?");
    pigeon_runtime_transport::copies::check_retry(&job, status, minutes, env)
        .map_err(|e| anyhow!("the retry does not hold: {e}"))
}

async fn ask(c: &crate::http::Console, path: &str, run: String) -> Result<()> {
    let (status, answer) = c.post_any(path, &CopyAsk { run }).await?;
    refused(status, &answer)?;
    println!(
        "import {}: {} asked (it was {}); the executor does it now",
        answer["run"].as_str().unwrap_or("?"),
        answer["asked"].as_str().unwrap_or("?"),
        answer["status"].as_str().unwrap_or("?"),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_former_import_s_arguments_are_pointed_at_hydrate() {
        for old in [
            &["pigeon", "import", "./photos"][..],
            &["pigeon", "import", "s3://photos-a/2024/"],
            &["pigeon", "import", "--resume", "20261211-run"],
        ] {
            let h = hint(&args(old)).unwrap();
            assert!(h.contains("did you mean `pigeon hydrate"), "{h}");
            assert!(h.contains(old[2]), "{h}");
        }
        for new in [
            &["pigeon", "import", "start"][..],
            &["pigeon", "import", "status", "r1"],
            &["pigeon", "import", "--help"],
            &["pigeon", "import"],
            &["pigeon", "hydrate", "./photos"],
        ] {
            assert_eq!(hint(&args(new)), None, "{new:?}");
        }
    }

    #[test]
    fn retry_parses_and_is_made_from_an_ended_run_s_job() {
        use clap::Parser as _;
        #[derive(clap::Parser)]
        struct Cli {
            #[command(subcommand)]
            cmd: CopyCommand,
        }
        let c = Cli::try_parse_from([
            "import",
            "retry",
            "20261213-import-photos-a-0a1b2c",
            "--minutes",
            "600",
            "--reason",
            "fill in the failed objects",
            "--yes",
        ])
        .unwrap();
        let CopyCommand::Retry {
            run,
            minutes,
            reason,
            yes,
            origin,
        } = c.cmd
        else {
            panic!("not a retry");
        };
        assert_eq!(run, "20261213-import-photos-a-0a1b2c");
        assert_eq!(
            (minutes, reason.as_str(), yes, origin),
            (Some(600), "fill in the failed objects", true, None)
        );
        assert!(
            Cli::try_parse_from(["import", "retry"]).is_err(),
            "a run is named"
        );
        assert_eq!(hint(&args(&["pigeon", "import", "retry", "r1"])), None);

        let job = json!({
            "space": "home-a", "run": "20261213-import-photos-a-0a1b2c",
            "source": {"account": "backblaze:home-a", "endpoint": "https://s3.example.test",
                "bucket": "photos-a"},
            "bucket": "home-a-temp-photos-a-2026-12-13", "max_minutes": 2880,
        });
        let env = Env::test();
        let ended = json!({"run": "20261213-import-photos-a-0a1b2c", "status": "done", "job": job});
        let (j, subject) = retry_of(&ended, None, &env).unwrap();
        assert_eq!(
            j.retry_of.as_deref(),
            Some("20261213-import-photos-a-0a1b2c")
        );
        assert_eq!(j.bucket, "home-a-temp-photos-a-2026-12-13");
        assert_ne!(j.run, "20261213-import-photos-a-0a1b2c");
        assert_eq!(j.max_minutes, 2880);
        assert_eq!(subject.to.to_string(), "home-a:buckets.import.start");
        assert_eq!(
            subject.change["retry_of"],
            "20261213-import-photos-a-0a1b2c"
        );
        assert_eq!(retry_of(&ended, Some(60), &env).unwrap().0.max_minutes, 60);
        let t = job_text(&j);
        assert!(
            t.contains("into run 20261213-import-photos-a-0a1b2c's bucket home-a-temp-photos-a-2026-12-13, only what is not there yet"),
            "{t}"
        );
        let copying = json!({"status": "copying", "job": job});
        let e = retry_of(&copying, None, &env).unwrap_err().to_string();
        assert!(e.contains("only an ended run is retried"), "{e}");
        assert!(retry_of(&json!({"status": "done"}), None, &env).is_err());
    }

    #[test]
    fn a_run_and_its_report_read_in_lines() {
        let v = json!({
            "run": "r1", "status": "copying", "asked": {"want": "stop"},
            "job": {"bucket": "home-a-temp-photos-a-2026-12-13"},
            "figures": {"objects": 3, "transferred": 2, "skipped": 0, "failed": 1},
            "error": "a line",
        });
        assert_eq!(
            run_line(&v),
            "r1 copying (stop asked) into home-a-temp-photos-a-2026-12-13: 2 of 3 copied, 0 \
             skipped, 1 failed\n    a line"
        );
        let report = json!({
            "comparison": {"source_objects": 3, "target_objects": 2, "missing": 1, "extra": 0, "size_differs": 0},
            "failed_keys": [{"key": "a/1.jpg", "message": "retries ran out"}],
            "tokens": [{"id": "tok-1", "revoked": true}],
        });
        let t = report_text(&report);
        assert!(t.contains("1 missing") && t.contains("failed: a/1.jpg retries ran out"));
        assert!(t.contains("token tok-1 revoked"));
        assert!(!t.contains("next:"), "not ended");
        assert!(!t.contains("retry:"), "no run named");
        let retried = json!({"run": "r2", "retry_of": "r1", "ending": "failed", "failed": 2});
        let t = report_text(&retried);
        assert!(t.contains("  a retry of run r1, into its bucket"), "{t}");
        assert!(t.contains("  retry: pigeon import retry r2 copies"), "{t}");
        let done = json!({"ending": "done", "bucket": "home-a-temp-photos-a-2026-12-13"});
        assert!(
            report_text(&done)
                .contains("next: add home-a-temp-photos-a-2026-12-13 to [buckets] imported"),
            "{}",
            report_text(&done)
        );
        assert!(report_text(&Value::Null).contains("no report yet"));
        let reordered = json!({"comparison": {"source_objects": 2, "target_objects": 2,
            "missing": 0, "extra": 0, "size_differs": 0, "reordered": 1, "unplaced": 1,
            "unplaced_keys": [{"key": "d/a.docx", "size": 2}]}});
        let t = report_text(&reordered);
        assert!(
            t.contains("  reordered: 1 keys listed after a later key"),
            "{t}"
        );
        assert!(t.contains("  unplaced: d/a.docx"), "{t}");
        assert!(!t.contains("repeated"), "{t}");
    }
}
