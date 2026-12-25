//! `pigeon export`: one of the space's bound R2 buckets copied into the Backblaze B2 bucket
//! the record's `buckets.export` selection names, key for key, adding only, run by the space's
//! `Importer` object once its approver approves the start with the passkey (a dry run too).
//! Everything here goes through the console with the proposer key:
//!
//! - `start [--dry-run] [--source BUCKET] [--prefix P] [--dest-prefix P] [--shards N]
//!   [--minutes M] [--max-bytes B] [--accept-retention] --reason R [--yes]`: the job made from
//!   the record's options and the settings (`runtime.transport::exports`, as the console checks
//!   it), printed with what it does, then `buckets.export.start` proposed, as `pigeon import
//!   start` and `pigeon hydrate start` propose theirs.
//! - `status [<run>]`: the newest runs, or one with its summary.
//! - `compare <run>`: an ended run's comparison of the source with B2, as its last pass made it.
//! - `stop <run>`: asked of the run, done by the `Importer` at its next step.
//! - `resume <run>`: a stopped run's continuation proposed for the passkey: its job again
//!   under a new run id, each shard after the last key it decided.

use std::path::Path;

use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use pigeon_buckets_export::JobSpec;
use pigeon_kit::Env;
use pigeon_runtime_transport::console::{FEATURE_EXPORT, WRITE_PATH, WriteSubmission};
use pigeon_web_console::host::exports::{
    EXPORT_RESUME, EXPORT_STATUS, EXPORT_STOP, ExportAsk, ExportForm, ExportResumeAsk,
    ExportStatusAsk,
};
use serde_json::Value;

use crate::{
    confirm_proposal, console_at, load, now_ms, os_seed, settings, waits_for, worker_with,
    write_proposed_text,
};

#[derive(Subcommand, Clone, Debug)]
pub enum ExportCommand {
    /// Propose a copy of one of the space's bound buckets into the record's Backblaze B2
    /// bucket, adding only, for the approver's passkey.
    Start {
        /// Only list and decide what would be copied: nothing is written.
        #[arg(long)]
        dry_run: bool,
        /// The bound bucket to copy (the content bucket by default).
        #[arg(long)]
        source: Option<String>,
        /// Only keys under this prefix of the source.
        #[arg(long)]
        prefix: Option<String>,
        /// Under the options' prefix in B2: it may be narrowed, never moved.
        #[arg(long)]
        dest_prefix: Option<String>,
        /// Split the keys into this many shards, run side by side (2 to 32).
        #[arg(long)]
        shards: Option<u32>,
        /// The approved minutes, from the run's start (the options' by default; at most 10080).
        #[arg(long)]
        minutes: Option<u64>,
        /// The most bytes it writes.
        #[arg(long)]
        max_bytes: Option<u64>,
        /// Go on when the B2 bucket keeps a default retention (Object Lock).
        #[arg(long)]
        accept_retention: bool,
        /// Why, as the proposal's card says.
        #[arg(long)]
        reason: String,
        /// Propose without asking.
        #[arg(long)]
        yes: bool,
        /// Where the console answers (default: https://<the console name>).
        #[arg(long)]
        origin: Option<String>,
    },
    /// The newest runs, or run <RUN> with its summary.
    Status {
        run: Option<String>,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Stop run <RUN> at its next step; it can be resumed.
    Stop {
        run: String,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Propose the continuation of stopped run <RUN>, for the approver's passkey.
    Resume {
        run: String,
        /// The continuation's approved minutes (the run's by default).
        #[arg(long)]
        minutes: Option<u64>,
        #[arg(long, default_value = "")]
        reason: String,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Ended run <RUN>'s comparison of the source with B2.
    Compare {
        run: String,
        #[arg(long)]
        origin: Option<String>,
    },
}

/// What `start` prints of the job before it is proposed.
pub fn job_text(job: &JobSpec) -> String {
    let mut out = format!(
        "run {}\n  {}\n  from the bound bucket {}{}\n  into {} ({}) {}/{}\n",
        job.run,
        pigeon_buckets_export::says(job),
        job.source.bucket,
        if job.source.prefix.is_empty() {
            String::new()
        } else {
            format!(" under {}", job.source.prefix)
        },
        job.dest.account,
        job.dest.region,
        job.dest.bucket,
        job.dest.prefix,
    );
    if job.accept_retention {
        out.push_str("  goes on under a default retention: what it writes is kept that long\n");
    }
    out
}

fn n(v: &Value, k: &str) -> u64 {
    v["figures"][k].as_u64().unwrap_or(0)
}

/// One run's line, as `status` lists it.
pub fn run_line(v: &Value) -> String {
    let s = |k: &str| v[k].as_str().unwrap_or("?").to_owned();
    let asked = v["asked"]["want"]
        .as_str()
        .map(|w| format!(" ({w} asked)"))
        .unwrap_or_default();
    let dry = v["job"]["dry_run"] == true;
    let dest = format!(
        "{}/{}",
        v["job"]["dest"]["bucket"].as_str().unwrap_or("?"),
        v["job"]["dest"]["prefix"].as_str().unwrap_or("")
    );
    let mut line = if dry {
        format!(
            "{} {}{asked} (dry run) into {dest}: {} listed, {} would copy ({} B), {} same, {} \
             conflict",
            s("run"),
            s("status"),
            n(v, "listed"),
            n(v, "would_copy"),
            n(v, "would_copy_bytes"),
            n(v, "same"),
            n(v, "conflict"),
        )
    } else {
        format!(
            "{} {}{asked} into {dest}: {} listed, {} copied ({} B), {} same, {} conflict, {} \
             failed",
            s("run"),
            s("status"),
            n(v, "listed"),
            n(v, "copied"),
            n(v, "bytes_copied"),
            n(v, "same"),
            n(v, "conflict"),
            n(v, "failed"),
        )
    };
    if let Some(e) = v["error"].as_str() {
        line.push_str(&format!("\n    {e}"));
    }
    line
}

/// What `status <run>` prints of a run's summary.
/// Each machine of a run in a line (0.21.7): where it steps, and its counts or ending.
pub fn shards_text(shards: &Value) -> String {
    let mut out = String::new();
    for m in shards.as_array().into_iter().flatten() {
        let c = &m["counts"];
        let state = match m["ending"].as_str() {
            Some(e) => format!("ended {e}"),
            None => "under way".to_owned(),
        };
        out.push_str(&format!(
            "  {} {state} in {}: {} listed, {} copied ({} B), {} failed\n",
            m["machine"].as_str().unwrap_or("?"),
            m["object"].as_str().unwrap_or("?"),
            c["listed"].as_u64().unwrap_or(0),
            c["copied"].as_u64().unwrap_or(0),
            c["bytes_copied"].as_u64().unwrap_or(0),
            c["failed"].as_u64().unwrap_or(0),
        ));
    }
    out
}

pub fn summary_text(s: &Value) -> String {
    if s.is_null() {
        return "  no summary yet: it has not ended\n".into();
    }
    let mut out = String::new();
    if s["dry_run"] != true {
        out.push_str(if s["complete"] == true {
            "  complete: every source key is in B2, of its size\n"
        } else {
            "  not complete: see the conflicts, failures and comparison\n"
        });
    }
    for c in s["conflicts"].as_array().into_iter().flatten().take(20) {
        out.push_str(&format!(
            "  conflict: {} is {} B in B2 as {}, {} B here: left alone\n",
            c["key"].as_str().unwrap_or("?"),
            c["dest_size"],
            c["dest_key"].as_str().unwrap_or("?"),
            c["size"],
        ));
    }
    for f in s["failures"].as_array().into_iter().flatten().take(20) {
        out.push_str(&format!(
            "  failed: {} {}\n",
            f["key"].as_str().unwrap_or("?"),
            f["reason"].as_str().unwrap_or("")
        ));
    }
    for l in s["multipart"].as_array().into_iter().flatten().take(20) {
        out.push_str(&format!(
            "  multipart: {} in {} parts, sha256 {}\n",
            l["dest_key"].as_str().unwrap_or("?"),
            l["parts"],
            l["sha256"].as_str().unwrap_or("?")
        ));
    }
    for e in s["shards"].as_array().into_iter().flatten() {
        if let Some(a) = e["after"].as_str() {
            out.push_str(&format!(
                "  {} ended {} after {a}\n",
                e["run"].as_str().unwrap_or("?"),
                e["ending"].as_str().unwrap_or("?")
            ));
        }
    }
    for p in s["problems"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "  problem: {}\n",
            p["message"].as_str().unwrap_or("?")
        ));
    }
    out
}

/// What `compare <run>` prints of a run's summary.
pub fn comparison_text(s: &Value) -> String {
    let c = &s["comparison"];
    if s.is_null() || c.is_null() {
        return "  no comparison: the run has not ended, or did not compare\n".into();
    }
    let mut out = format!(
        "  compared: {} in the source ({} B), {} in B2 ({} B); {} the same, {} missing, {} \
         extra, {} of another size\n",
        c["source_objects"],
        c["source_bytes"],
        c["target_objects"],
        c["target_bytes"],
        c["same"],
        c["missing"],
        c["extra"],
        c["size_differs"]
    );
    for (field, what) in [("missing_keys", "missing"), ("extra_keys", "extra")] {
        for k in c[field].as_array().into_iter().flatten().take(20) {
            out.push_str(&format!("  {what}: {}\n", k["key"].as_str().unwrap_or("?")));
        }
    }
    for k in c["size_keys"].as_array().into_iter().flatten().take(20) {
        out.push_str(&format!(
            "  size: {} {} B here, {} B in B2\n",
            k["key"].as_str().unwrap_or("?"),
            k["source"],
            k["target"]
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

/// Runs `pigeon export <cmd>` for the repository at `root`.
pub async fn run(root: &Path, cmd: ExportCommand) -> Result<()> {
    let r = load(root)?;
    if !settings(&r).runs_executor() {
        bail!(
            "{} names no console: an export is proposed to a space's console",
            pigeon_spaces::host::PATH
        );
    }
    let origin = match &cmd {
        ExportCommand::Start { origin, .. }
        | ExportCommand::Status { origin, .. }
        | ExportCommand::Stop { origin, .. }
        | ExportCommand::Resume { origin, .. }
        | ExportCommand::Compare { origin, .. } => origin.clone(),
    };
    let c = console_at(&r, origin.as_deref())?;
    worker_with(&c, FEATURE_EXPORT, "bucket exports").await?;
    match cmd {
        ExportCommand::Start {
            dry_run,
            source,
            prefix,
            dest_prefix,
            shards,
            minutes,
            max_bytes,
            accept_retention,
            reason,
            yes,
            ..
        } => {
            let form = ExportForm {
                source,
                prefix,
                dest_prefix,
                shards,
                max_minutes: minutes,
                max_bytes,
                max_writes: None,
                dry_run,
                accept_retention,
                reason: reason.clone(),
            };
            let env = Env::new(now_ms(), os_seed().map_err(|e| anyhow!(e))?);
            let (job, subject) = pigeon_runtime_transport::exports::check_start(
                &r.space.record,
                settings(&r),
                &form,
                &env,
            )
            .map_err(|e| anyhow!("the start does not hold: {e}"))?;
            print!("{}", job_text(&job));
            confirm_proposal(yes, &format!("propose run {} for its approval?", job.run))?;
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
        ExportCommand::Status { run, .. } => {
            let (status, answer) = c
                .post_any(EXPORT_STATUS, &ExportStatusAsk { run: run.clone() })
                .await?;
            refused(status, &answer)?;
            if run.is_some() {
                println!("{}", run_line(&answer["run"]));
                print!("{}", shards_text(&answer["shards"]));
                print!("{}", summary_text(&answer["summary"]));
            } else {
                let runs = answer["runs"].as_array().cloned().unwrap_or_default();
                if runs.is_empty() {
                    println!("no export has run here");
                }
                for v in &runs {
                    println!("{}", run_line(v));
                }
            }
        }
        ExportCommand::Compare { run, .. } => {
            let (status, answer) = c
                .post_any(EXPORT_STATUS, &ExportStatusAsk { run: Some(run) })
                .await?;
            refused(status, &answer)?;
            println!("{}", run_line(&answer["run"]));
            print!("{}", comparison_text(&answer["summary"]));
        }
        ExportCommand::Stop { run, .. } => {
            let (status, answer) = c.post_any(EXPORT_STOP, &ExportAsk { run }).await?;
            refused(status, &answer)?;
            println!(
                "export {}: stop asked (it was {}); it stops at its next step",
                answer["run"].as_str().unwrap_or("?"),
                answer["status"].as_str().unwrap_or("?"),
            );
        }
        ExportCommand::Resume {
            run,
            minutes,
            reason,
            ..
        } => {
            let ask = ExportResumeAsk {
                run,
                reason,
                max_minutes: minutes,
            };
            let (status, answer) = c.post_any(EXPORT_RESUME, &ask).await?;
            refused(status, &answer)?;
            print!("{}", write_proposed_text(&answer, &waits_for(&r, &c)));
            if let Some(next) = answer["run"].as_str() {
                println!("it continues as run {next} once approved");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    #[test]
    fn a_run_and_its_summary_read_in_lines() {
        let v = json!({
            "run": "r1", "status": "running", "asked": {"want": "stop"},
            "job": {"dest": {"bucket": "photos-copy-a", "prefix": "from-r2/"}},
            "figures": {"listed": 3, "copied": 2, "bytes_copied": 30, "same": 1},
            "error": "a line",
        });
        assert_eq!(
            run_line(&v),
            "r1 running (stop asked) into photos-copy-a/from-r2/: 3 listed, 2 copied (30 B), \
             1 same, 0 conflict, 0 failed\n    a line"
        );
        let dry = json!({
            "run": "r2", "status": "done",
            "job": {"dry_run": true, "dest": {"bucket": "photos-copy-a", "prefix": ""}},
            "figures": {"listed": 3, "would_copy": 2, "would_copy_bytes": 30},
        });
        assert!(run_line(&dry).contains("(dry run)") && run_line(&dry).contains("2 would copy"));
        let s = json!({
            "complete": false,
            "conflicts": [{"key": "a.txt", "dest_key": "from-r2/a.txt", "size": 10, "dest_size": 7}],
            "failures": [{"key": "b.txt", "reason": "retries ran out"}],
            "multipart": [{"dest_key": "from-r2/big.bin", "parts": 2, "sha256": "ab"}],
            "shards": [{"run": "r1", "ending": "stopped", "after": "b.txt"}],
            "comparison": {"source_objects": 3, "target_objects": 2, "missing": 1,
                "missing_keys": [{"key": "c.txt", "size": 1}]},
        });
        let t = summary_text(&s);
        assert!(t.contains("not complete"), "{t}");
        assert!(t.contains("conflict: a.txt is 7 B in B2"), "{t}");
        assert!(t.contains("failed: b.txt retries ran out"), "{t}");
        assert!(t.contains("multipart: from-r2/big.bin in 2 parts"), "{t}");
        assert!(t.contains("r1 ended stopped after b.txt"), "{t}");
        let c = comparison_text(&s);
        assert!(
            c.contains("1 missing") && c.contains("missing: c.txt"),
            "{c}"
        );
        assert!(summary_text(&Value::Null).contains("no summary yet"));
        let shards = json!([
            {"machine": "r1-s0", "object": "home-a/export/r1-s0", "ending": null,
             "counts": {"listed": 4, "copied": 3, "bytes_copied": 30}},
            {"machine": "r1-s1", "object": "home-a/export/r1-s1", "ending": "done",
             "counts": {"listed": 2, "copied": 2, "bytes_copied": 20}},
        ]);
        assert_eq!(
            shards_text(&shards),
            "  r1-s0 under way in home-a/export/r1-s0: 4 listed, 3 copied (30 B), 0 failed\n  \
             r1-s1 ended done in home-a/export/r1-s1: 2 listed, 2 copied (20 B), 0 failed\n"
        );
        assert_eq!(shards_text(&Value::Null), "");
        assert!(comparison_text(&Value::Null).contains("no comparison"));
    }
}
