//! `pigeon transcode`: lighter, checked copies of the space's videos, sounds and pictures, made
//! by its `Transcoder` objects once its approver approves the start with the passkey (a dry run
//! too). No source is changed or deleted. Everything here goes through the console with the
//! proposer key:
//!
//! - `start [--dry-run] [--kind video|audio|image]… [--shards N] [--minutes M] [--max-files N]
//!   [--max-bytes B] [--max-size B] --reason R [--yes]`: the job made from the record's options
//!   and the settings' container image (`runtime.transport::transcodes`, as the console checks
//!   it), printed with what it does, then `media.transcode.start` proposed.
//! - `status [<run>]`: the newest runs, or one with its machines and its summary.
//! - `stop <run>`: asked of the run, done by its machines at their next step.
//! - `resume <run>`: a stopped run's continuation proposed for the passkey: its job again under
//!   a new run id, each machine after the last source it decided.

use std::path::Path;

use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use pigeon_kit::Env;
use pigeon_media_transcode::JobSpec;
use pigeon_runtime_transport::console::{FEATURE_TRANSCODE, WRITE_PATH, WriteSubmission};
use pigeon_web_console::host::transcodes::{
    TRANSCODE_RESUME, TRANSCODE_STATUS, TRANSCODE_STOP, TranscodeAsk, TranscodeForm,
    TranscodeResumeAsk, TranscodeStatusAsk,
};
use serde_json::Value;

use crate::{
    confirm_proposal, console_at, load, now_ms, os_seed, settings, waits_for, worker_with,
    write_proposed_text,
};

#[derive(Subcommand, Clone, Debug)]
pub enum TranscodeCommand {
    /// Propose a run that makes the lighter copies still missing, for the approver's passkey.
    Start {
        /// Only list what would be taken: no container is started and nothing is written.
        #[arg(long)]
        dry_run: bool,
        /// Only this kind: video, audio or image. Repeat it for more; all three by default.
        #[arg(long = "kind")]
        kinds: Vec<String>,
        /// Split the sources into this many machines, each with a container of its own.
        #[arg(long)]
        shards: Option<u32>,
        /// The approved minutes, from the run's start (the options' by default, else a day).
        #[arg(long)]
        minutes: Option<u64>,
        /// The most sources each machine takes: a small first run is made with it.
        #[arg(long)]
        max_files: Option<u64>,
        /// The most bytes of sources each machine takes.
        #[arg(long)]
        max_bytes: Option<u64>,
        /// Leaves sources larger than this many bytes.
        #[arg(long)]
        max_size: Option<u64>,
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
    /// The newest runs, or run <RUN> with its machines and its summary.
    Status {
        run: Option<String>,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Stop run <RUN> at its machines' next step; it can be resumed.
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
}

/// What `start` prints of the job before it is proposed.
pub fn job_text(job: &JobSpec) -> String {
    format!(
        "run {}\n  {}\n  in the container image {}\n",
        job.run,
        pigeon_media_transcode::says(job),
        job.image,
    )
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("?")
}

/// A machine's or a run's counts in a line.
fn counts_text(c: &Value, dry: bool) -> String {
    let n = |k: &str| c[k].as_u64().unwrap_or(0);
    if dry {
        return format!(
            "{} listed, {} media, {} already made, {} would be taken ({} B)",
            n("listed"),
            n("media"),
            n("held"),
            n("would_take"),
            n("would_take_bytes"),
        );
    }
    format!(
        "{} listed, {} media, {} already made, {} made ({} B from {} B), {} left as they are, \
         {} failed",
        n("listed"),
        n("media"),
        n("held"),
        n("made"),
        n("made_bytes"),
        n("made_from_bytes"),
        n("passthrough") + n("kept") + n("unreadable"),
        n("failed"),
    )
}

/// One run's line, as `status` lists it.
pub fn run_line(v: &Value) -> String {
    let asked = v["asked"]["want"]
        .as_str()
        .map(|w| format!(" ({w} asked)"))
        .unwrap_or_default();
    let dry = v["job"]["dry_run"] == true;
    let mut line = format!(
        "{} {}{asked}{}: {}",
        text(v, "run"),
        text(v, "status"),
        if dry { " (dry run)" } else { "" },
        counts_text(&v["figures"], dry),
    );
    if let Some(e) = v["error"].as_str() {
        line.push_str(&format!("\n    {e}"));
    }
    line
}

/// Each machine of a run in a line: its ending, or the source in its hand.
pub fn machines_text(machines: &Value, dry: bool) -> String {
    let mut out = String::new();
    for m in machines.as_array().into_iter().flatten() {
        let state = match m["ending"].as_str() {
            Some(e) => format!("ended {e}"),
            None => match m["in_hand"]["sha256"].as_str() {
                Some(s) => format!(
                    "is at {} ({}, {} B)",
                    s.get(..12).unwrap_or(s),
                    text(&m["in_hand"], "mime"),
                    m["in_hand"]["size"].as_u64().unwrap_or(0),
                ),
                None => "is under way".to_owned(),
            },
        };
        out.push_str(&format!(
            "  {} {state}: {}\n",
            text(m, "machine"),
            counts_text(&m["counts"], dry)
        ));
    }
    out
}

/// What `status <run>` prints of a run's summary.
pub fn summary_text(s: &Value) -> String {
    if s.is_null() {
        return "  no summary yet: it has not ended\n".into();
    }
    let mut out = String::new();
    if s["dry_run"] != true {
        out.push_str(if s["complete"] == true {
            "  complete: every file it took has its copy, or a record of why it has none\n"
        } else {
            "  not complete: it stopped before the end, or some files failed\n"
        });
    }
    let failures = s["failures"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    for f in failures.iter().take(20) {
        out.push_str(&format!(
            "  no copy of {} ({}): {}\n",
            text(f, "sha256"),
            text(f, "mime"),
            text(f, "reason"),
        ));
    }
    if failures.len() > 20 {
        out.push_str(&format!("  and {} more\n", failures.len() - 20));
    }
    for e in s["machines"].as_array().into_iter().flatten() {
        if e["ending"] == "stopped"
            && let Some(a) = e["after"].as_str()
        {
            out.push_str(&format!("  {} stopped after {a}\n", text(e, "run")));
        }
    }
    for p in s["problems"].as_array().into_iter().flatten() {
        out.push_str(&format!("  problem: {}\n", text(p, "message")));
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

/// Runs `pigeon transcode <cmd>` for the repository at `root`.
pub async fn run(root: &Path, cmd: TranscodeCommand) -> Result<()> {
    let r = load(root)?;
    if !settings(&r).runs_executor() {
        bail!(
            "{} names no console: a transcode is proposed to a space's console",
            pigeon_spaces::host::PATH
        );
    }
    let origin = match &cmd {
        TranscodeCommand::Start { origin, .. }
        | TranscodeCommand::Status { origin, .. }
        | TranscodeCommand::Stop { origin, .. }
        | TranscodeCommand::Resume { origin, .. } => origin.clone(),
    };
    let c = console_at(&r, origin.as_deref())?;
    worker_with(&c, FEATURE_TRANSCODE, "transcodes").await?;
    match cmd {
        TranscodeCommand::Start {
            dry_run,
            kinds,
            shards,
            minutes,
            max_files,
            max_bytes,
            max_size,
            reason,
            yes,
            ..
        } => {
            let form = TranscodeForm {
                kinds,
                dry_run,
                max_minutes: minutes,
                max_files,
                max_bytes,
                max_size,
                shards,
            };
            let env = Env::new(now_ms(), os_seed().map_err(|e| anyhow!(e))?);
            let (job, subject) = pigeon_runtime_transport::transcodes::check_start(
                &r.space.record,
                settings(&r),
                &form,
                &env,
            )
            .map_err(|e| anyhow!("the start does not hold: {e}"))?;
            print!("{}", job_text(&job));
            confirm_proposal(yes, &format!("propose run {} for its approval?", job.run))?;
            let write = WriteSubmission {
                subject,
                reason,
                also: Vec::new(),
            };
            let (status, answer) = c.post_any(WRITE_PATH, &write).await?;
            refused(status, &answer)?;
            print!("{}", write_proposed_text(&answer, &waits_for(&r, &c)));
        }
        TranscodeCommand::Status { run, .. } => {
            let ask = TranscodeStatusAsk { run: run.clone() };
            let (status, answer) = c.post_any(TRANSCODE_STATUS, &ask).await?;
            refused(status, &answer)?;
            if run.is_some() {
                let dry = answer["run"]["job"]["dry_run"] == true;
                println!("{}", run_line(&answer["run"]));
                print!("{}", machines_text(&answer["machines"], dry));
                print!("{}", summary_text(&answer["summary"]));
            } else {
                let runs = answer["runs"].as_array().cloned().unwrap_or_default();
                if runs.is_empty() {
                    println!("no transcode has run here");
                }
                for v in &runs {
                    println!("{}", run_line(v));
                }
            }
        }
        TranscodeCommand::Stop { run, .. } => {
            let (status, answer) = c.post_any(TRANSCODE_STOP, &TranscodeAsk { run }).await?;
            refused(status, &answer)?;
            println!(
                "transcode {}: stop asked (it was {}); it stops at its next step",
                text(&answer, "run"),
                text(&answer, "status"),
            );
        }
        TranscodeCommand::Resume {
            run,
            minutes,
            reason,
            ..
        } => {
            let ask = TranscodeResumeAsk {
                run,
                reason,
                max_minutes: minutes,
            };
            let (status, answer) = c.post_any(TRANSCODE_RESUME, &ask).await?;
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
    use serde_json::json;

    use super::*;

    #[test]
    fn a_run_its_machines_and_its_summary_read_in_lines() {
        let v = json!({
            "run": "r1", "status": "running", "asked": {"want": "stop"}, "job": {},
            "figures": {"listed": 9, "media": 7, "held": 1, "made": 3, "made_bytes": 30,
                "made_from_bytes": 300, "kept": 1, "passthrough": 1, "failed": 1},
            "error": "a line",
        });
        assert_eq!(
            run_line(&v),
            "r1 running (stop asked): 9 listed, 7 media, 1 already made, 3 made (30 B from 300 \
             B), 2 left as they are, 1 failed\n    a line"
        );
        let dry = json!({
            "run": "r2", "status": "done", "job": {"dry_run": true},
            "figures": {"listed": 9, "media": 7, "would_take": 6, "would_take_bytes": 60},
        });
        let line = run_line(&dry);
        assert!(
            line.contains("(dry run)") && line.contains("6 would be taken (60 B)"),
            "{line}"
        );
        let machines = json!([
            {"machine": "r1-s0", "counts": {"listed": 4},
             "in_hand": {"sha256": "ab".repeat(32), "mime": "video/mp4", "size": 5}},
            {"machine": "r1-s1", "ending": "done", "counts": {"listed": 5}},
        ]);
        let t = machines_text(&machines, false);
        assert!(
            t.contains("r1-s0 is at abababababab (video/mp4, 5 B): 4 listed"),
            "{t}"
        );
        assert!(t.contains("r1-s1 ended done: 5 listed"), "{t}");
        let s = json!({
            "complete": false,
            "failures": [{"sha256": "cd", "mime": "video/mp4", "reason": "cut short"}],
            "machines": [{"run": "r1-s0", "ending": "stopped", "after": "ab"}],
            "problems": [{"message": "out of time"}],
        });
        let t = summary_text(&s);
        for want in [
            "not complete",
            "no copy of cd (video/mp4): cut short",
            "r1-s0 stopped after ab",
            "problem: out of time",
        ] {
            assert!(t.contains(want), "{want}: {t}");
        }
        assert!(summary_text(&Value::Null).contains("no summary yet"));
    }
}
