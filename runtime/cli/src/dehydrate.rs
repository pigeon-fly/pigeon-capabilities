//! `pigeon dehydrate`: the space's file blobs removed from its bucket once their bytes are
//! proven in a locked Backblaze B2 copy (`buckets.dehydrate`), a mode at a time, run by the
//! space's `Importer` object once its approver approves the start and its
//! `content.dehydrate.<mode>` write with the passkey. Everything goes through the console with
//! the proposer key:
//!
//! - `start --mode <inventory|verify|lock|tombstone|shorten|purge|restore> [--dry-run] [--shards N]
//!   [--minutes M] [--max-reads N] [--max-bytes B] [--only FILE] --reason R [--yes]`: the job
//!   made from the record's selection (`runtime.transport::dehydrates`, as the console checks
//!   it), printed with what it does, then proposed with its mode's write.
//! - `status [<run>]`: the newest runs, or one with its machines and summary.
//! - `stop <run>`: asked of the run, done by the `Importer` at its next step.
//! - `resume <run>`: a stopped run's continuation proposed, after the last blob it decided.
//! - `restore <run>`: an ended restore's B2 keys proposed as `buckets.hydrate` runs.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};
use clap::Subcommand;
use pigeon_buckets_dehydrate::JobSpec;
use pigeon_kit::Env;
use pigeon_runtime_transport::console::{FEATURE_DEHYDRATE, WRITE_PATH, WriteSubmission};
use pigeon_web_console::host::dehydrate::{
    DEHYDRATE_RESTORE, DEHYDRATE_RESUME, DEHYDRATE_STATUS, DEHYDRATE_STOP, DehydrateAsk,
    DehydrateForm, DehydrateResumeAsk, DehydrateStatusAsk,
};
use serde_json::Value;

use crate::{
    confirm_proposal, console_at, load, now_ms, os_seed, settings, waits_for, worker_with,
    write_proposed_text,
};

#[derive(Subcommand, Clone, Debug)]
pub enum DehydrateCommand {
    /// Propose a dehydrate run of one mode, with its mode's write, for the approver's passkey.
    Start {
        /// inventory, verify, lock, tombstone, purge or restore.
        #[arg(long)]
        mode: String,
        /// Read and judge only: no lock, mark, tombstone or delete.
        #[arg(long)]
        dry_run: bool,
        /// Split the blobs into this many machines, run side by side (2 to 32).
        #[arg(long)]
        shards: Option<u32>,
        /// The approved minutes (the selection's by default).
        #[arg(long)]
        minutes: Option<u64>,
        /// The most copies it reads back from B2.
        #[arg(long)]
        max_reads: Option<u64>,
        /// The most bytes it reads back from B2.
        #[arg(long)]
        max_bytes: Option<u64>,
        /// Only the blobs whose SHA-256 is a line of this file.
        #[arg(long)]
        only: Option<PathBuf>,
        /// Why, as the proposal's card says.
        #[arg(long)]
        reason: String,
        /// Propose without asking.
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        origin: Option<String>,
    },
    /// The newest runs, or run <RUN> with its machines and summary.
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
        #[arg(long)]
        minutes: Option<u64>,
        #[arg(long, default_value = "")]
        reason: String,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Propose `buckets.hydrate` runs reading back the B2 keys ended restore <RUN> lists.
    Restore {
        run: String,
        #[arg(long, default_value = "")]
        reason: String,
        #[arg(long)]
        origin: Option<String>,
    },
}

/// The SHA-256s of `text`, one a line (blank lines and `#` comments skipped), lowercased.
pub fn only_of(text: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for (i, l) in text.lines().enumerate() {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let s = l.to_ascii_lowercase();
        if !pigeon_content::valid_sha256(&s) {
            bail!("line {} is not a SHA-256: {l}", i + 1);
        }
        out.push(s);
    }
    if out.is_empty() {
        bail!("the file names no SHA-256");
    }
    Ok(out)
}

/// What `start` prints of the job before it is proposed.
pub fn job_text(job: &JobSpec) -> String {
    let mut out = format!(
        "run {} ({})\n  {}\n",
        job.run,
        job.mode.name(),
        pigeon_buckets_dehydrate::says(job)
    );
    for r in &job.sources.rules {
        out.push_str(&format!(
            "  {} {}/{} -> {} {}/{}\n",
            r.from_account, r.from_bucket, r.from_prefix, r.to.account, r.to.bucket, r.to.prefix
        ));
    }
    if let Some(to) = &job.sources.exported {
        out.push_str(&format!(
            "  every blob at its own key -> {} {}/{}\n",
            to.account, to.bucket, to.prefix
        ));
    }
    out.push_str(&format!(
        "  policy: {:?}, locked {} days, {} days' grace{}\n",
        job.policy.require,
        job.policy.min_lock_days,
        job.policy.grace_days,
        if job.policy.require_rendition {
            ", only with a checked lighter copy in the space"
        } else {
            ""
        }
    ));
    out
}

fn n(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or(0)
}

/// One run's line, as `status` lists it.
pub fn run_line(v: &Value) -> String {
    let s = |k: &str| v[k].as_str().unwrap_or("?").to_owned();
    let f = &v["figures"];
    let asked = v["asked"]["want"]
        .as_str()
        .map(|w| format!(" ({w} asked)"))
        .unwrap_or_default();
    let dry = if v["job"]["dry_run"] == true {
        " (dry run)"
    } else {
        ""
    };
    let mut line = format!(
        "{} {} {}{asked}{dry}: {} blobs, {} kept, {} verified, {} locked, {} tombstoned, {} \
         purged, {} restored, {} failed, {} throttled",
        s("run"),
        v["job"]["mode"].as_str().unwrap_or("?"),
        s("status"),
        n(f, "blobs"),
        n(f, "kept"),
        n(f, "verified"),
        n(f, "locked"),
        n(f, "tombstoned"),
        n(f, "purged"),
        n(f, "restored"),
        n(f, "failed"),
        n(f, "throttled"),
    );
    for (name, what) in [
        ("shortened", "shortened"),
        ("already_short", "already within the grace"),
        ("would_shorten", "would be shortened"),
    ] {
        if n(f, name) > 0 {
            line.push_str(&format!(", {} {what}", n(f, name)));
        }
    }
    if let Some(e) = v["error"].as_str() {
        line.push_str(&format!("\n    {e}"));
    }
    for note in v["notes"].as_array().into_iter().flatten() {
        line.push_str(&format!("\n    note: {}", note.as_str().unwrap_or("?")));
    }
    line
}

/// Each machine of a run in a line.
pub fn shards_text(shards: &Value) -> String {
    let mut out = String::new();
    for m in shards.as_array().into_iter().flatten() {
        let state = match m["ending"].as_str() {
            Some(e) => format!("ended {e}"),
            None => "under way".to_owned(),
        };
        out.push_str(&format!(
            "  {} {state} in {}: {} blobs, {} failed\n",
            m["machine"].as_str().unwrap_or("?"),
            m["object"].as_str().unwrap_or("?"),
            n(&m["counts"], "blobs"),
            n(&m["counts"], "failed"),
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
    if let Some(kept) = s["kept"].as_object() {
        let by: Vec<String> = kept.iter().map(|(k, v)| format!("{k} {v}")).collect();
        if !by.is_empty() {
            out.push_str(&format!("  kept: {}\n", by.join(", ")));
        }
    }
    for f in s["failures"].as_array().into_iter().flatten().take(20) {
        out.push_str(&format!(
            "  failed: {} {}\n",
            f["sha256"].as_str().unwrap_or("?"),
            f["detail"]
                .as_str()
                .or(f["reason"].as_str())
                .unwrap_or_default()
        ));
    }
    for h in s["hydrate"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "  to read back: {} keys from {} {} (pigeon dehydrate restore {})\n",
            h["keys"].as_array().map_or(0, Vec::len),
            h["account"].as_str().unwrap_or("?"),
            h["bucket"].as_str().unwrap_or("?"),
            s["run"].as_str().unwrap_or("<run>"),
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

fn refused(status: u16, answer: &Value) -> Result<()> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    bail!(
        "the console refused it (HTTP {status}): {}",
        answer["error"].as_str().unwrap_or("no reason given")
    )
}

/// Runs `pigeon dehydrate <cmd>` for the repository at `root`.
pub async fn run(root: &Path, cmd: DehydrateCommand) -> Result<()> {
    let r = load(root)?;
    if !settings(&r).runs_executor() {
        bail!(
            "{} names no console: a dehydrate is proposed to a space's console",
            pigeon_spaces::host::PATH
        );
    }
    let origin = match &cmd {
        DehydrateCommand::Start { origin, .. }
        | DehydrateCommand::Status { origin, .. }
        | DehydrateCommand::Stop { origin, .. }
        | DehydrateCommand::Resume { origin, .. }
        | DehydrateCommand::Restore { origin, .. } => origin.clone(),
    };
    let c = console_at(&r, origin.as_deref())?;
    worker_with(&c, FEATURE_DEHYDRATE, "dehydrates").await?;
    match cmd {
        DehydrateCommand::Start {
            mode,
            dry_run,
            shards,
            minutes,
            max_reads,
            max_bytes,
            only,
            reason,
            yes,
            ..
        } => {
            let only = match only {
                Some(p) => Some(only_of(
                    &std::fs::read_to_string(&p)
                        .with_context(|| format!("reading {}", p.display()))?,
                )?),
                None => None,
            };
            let form = DehydrateForm {
                mode,
                dry_run,
                shards,
                max_minutes: minutes,
                max_reads,
                max_bytes,
                only,
                reason: reason.clone(),
            };
            let env = Env::new(now_ms(), os_seed().map_err(|e| anyhow!(e))?);
            let (job, mut subjects) = pigeon_runtime_transport::dehydrates::check_start(
                &r.space.record,
                settings(&r),
                &form,
                &env,
            )
            .map_err(|e| anyhow!("the start does not hold: {e}"))?;
            print!("{}", job_text(&job));
            confirm_proposal(yes, &format!("propose run {} for its approval?", job.run))?;
            let subject = subjects.remove(0);
            let (status, answer) = c
                .post_any(
                    WRITE_PATH,
                    &WriteSubmission {
                        subject,
                        reason,
                        also: subjects,
                    },
                )
                .await?;
            refused(status, &answer)?;
            print!("{}", write_proposed_text(&answer, &waits_for(&r, &c)));
        }
        DehydrateCommand::Status { run, .. } => {
            let (status, answer) = c
                .post_any(DEHYDRATE_STATUS, &DehydrateStatusAsk { run: run.clone() })
                .await?;
            refused(status, &answer)?;
            if run.is_some() {
                println!("{}", run_line(&answer["run"]));
                print!("{}", shards_text(&answer["shards"]));
                print!("{}", summary_text(&answer["summary"]));
            } else {
                let runs = answer["runs"].as_array().cloned().unwrap_or_default();
                if runs.is_empty() {
                    println!("no dehydrate has run here");
                }
                for v in &runs {
                    println!("{}", run_line(v));
                }
            }
        }
        DehydrateCommand::Stop { run, .. } => {
            let ask = DehydrateAsk {
                run,
                reason: String::new(),
            };
            let (status, answer) = c.post_any(DEHYDRATE_STOP, &ask).await?;
            refused(status, &answer)?;
            println!(
                "dehydrate {}: stop asked (it was {}); it stops at its next step",
                answer["run"].as_str().unwrap_or("?"),
                answer["status"].as_str().unwrap_or("?"),
            );
        }
        DehydrateCommand::Resume {
            run,
            minutes,
            reason,
            ..
        } => {
            let ask = DehydrateResumeAsk {
                run,
                reason,
                max_minutes: minutes,
            };
            let (status, answer) = c.post_any(DEHYDRATE_RESUME, &ask).await?;
            refused(status, &answer)?;
            print!("{}", write_proposed_text(&answer, &waits_for(&r, &c)));
            if let Some(next) = answer["run"].as_str() {
                println!("it continues as run {next} once approved");
            }
        }
        DehydrateCommand::Restore { run, reason, .. } => {
            let (status, answer) = c
                .post_any(DEHYDRATE_RESTORE, &DehydrateAsk { run, reason })
                .await?;
            refused(status, &answer)?;
            for p in answer["proposals"].as_array().into_iter().flatten() {
                println!(
                    "proposed {}: buckets.hydrate run {} reads {} keys back from {}",
                    p["id"].as_str().unwrap_or("?"),
                    p["run"].as_str().unwrap_or("?"),
                    p["keys"],
                    p["bucket"].as_str().unwrap_or("?"),
                );
            }
            for e in answer["refused"].as_array().into_iter().flatten() {
                println!("not proposed: {}", e.as_str().unwrap_or("?"));
            }
            println!("{}", waits_for(&r, &c));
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
    fn a_run_its_summary_and_a_list_of_blobs_read_in_lines() {
        let v = json!({
            "run": "r1", "status": "running", "asked": {"want": "stop"},
            "job": {"mode": "verify"},
            "figures": {"blobs": 3, "kept": 1, "verified": 2, "throttled": 1},
            "notes": ["photos-copy-a's default retention: too short"],
        });
        let l = run_line(&v);
        assert!(
            l.starts_with("r1 verify running (stop asked): 3 blobs, 1 kept, 2 verified"),
            "{l}"
        );
        assert!(
            l.contains("1 throttled") && l.contains("note: photos-copy-a"),
            "{l}"
        );
        let s = json!({
            "run": "r1",
            "kept": {"mail": 1},
            "hydrate": [{"account": "backblaze:home-a", "bucket": "photos-copy-a",
                "keys": ["from-r2/a.jpg"]}],
            "failures": [{"sha256": "ab", "reason": "read", "detail": "retries ran out"}],
        });
        let t = summary_text(&s);
        assert!(t.contains("kept: mail 1"), "{t}");
        assert!(
            t.contains("1 keys from backblaze:home-a photos-copy-a"),
            "{t}"
        );
        assert!(t.contains("failed: ab retries ran out"), "{t}");
        assert!(summary_text(&Value::Null).contains("no summary yet"));
        let a = "a".repeat(64);
        assert_eq!(
            only_of(&format!("# blobs\n{}\n\n", a.to_uppercase())).unwrap(),
            vec![a]
        );
        assert!(only_of("not-a-sha\n").is_err());
        assert!(only_of("\n").is_err());
    }
}
