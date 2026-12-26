//! `pigeon hydrate`'s arguments, and what each form does with the space's record, its settings
//! and this machine's state ([`super::state`]).
//!
//! Keys come from the environment only, never an argument (which a shell's history and `ps`
//! keep), and are held in memory: the destination's R2 access key (`PIGEON_R2_KEY_ID`,
//! `PIGEON_R2_SECRET`) and a bucket source's (`PIGEON_SOURCE_KEY_ID`, `PIGEON_SOURCE_SECRET`).
//! The console does not mint R2 keys yet (plan.md B8): the person makes one scoped to the
//! space's content bucket (Object Read & Write) in Cloudflare's dashboard. Since B10 that is the
//! space's data bucket unless the settings still name `[buckets] content`, and an R2 key can't
//! be narrowed to a prefix: the key also writes the space's mail and the console's records.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::{Context as _, Result, anyhow, bail};
use clap::Subcommand;
use pigeon_buckets::Keys;
use pigeon_buckets_hydrate::{Budget, DestSpec, Import, JobSpec, ReopenKeptArchives, SourceSpec};
use pigeon_content_manifest::{Report, RunState};
use pigeon_kit::{Requirement, Run, Snapshot};
use pigeon_spaces::host::{HostSettings, PATH};
use pigeon_web_console::host::imports::StartForm;
use serde_json::{Map, Value};

use super::folder::Folder;
use super::ports::Clock as _;
use super::s3::{Bucket, R2, R2_REGION};
use super::state::{self, IndexFile, RunDir, RunRecord, SystemClock, Web};
use super::{Ended, Host, Selected, admit, ours, report_text, resume};

/// The R2 access key's id.
pub const R2_KEY_ID: &str = "PIGEON_R2_KEY_ID";
/// The R2 access key's secret.
pub const R2_SECRET: &str = "PIGEON_R2_SECRET";
/// A bucket source's access key id.
pub const SOURCE_KEY_ID: &str = "PIGEON_SOURCE_KEY_ID";
/// A bucket source's secret access key.
pub const SOURCE_SECRET: &str = "PIGEON_SOURCE_SECRET";

#[derive(clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct ImportArgs {
    #[command(subcommand)]
    pub sub: Option<ImportSub>,
    #[command(flatten)]
    pub start: StartArgs,
}

#[derive(Subcommand)]
pub enum ImportSub {
    /// Propose a hosted run (plan.md I2): the space's Worker runs it once its approver approves
    /// it with the passkey; nothing runs on this machine and no key is needed here but the
    /// proposer key. The job is the console's start form's: the selection's source, the data
    /// bucket and the account's R2. It is checked here and printed, then proposed.
    Start(HostedStartArgs),
    /// Propose a hosted run's continuation from its checkpoint, as the console's Restart
    /// does: a stopped or idle run's job again, under the next run id, listing after the last
    /// key it finished.
    Restart {
        /// The hosted run (as `pigeon status` lists it).
        run: String,
        /// Where the console answers (default: https://<the lent name>).
        #[arg(long)]
        origin: Option<String>,
    },
    /// A hosted run's failed keys (0.22.1): every one its failures parts list (a run from
    /// before them: its report's first 200), with each key's size and problem; read with the
    /// proposer key. `--out` writes the keys, one a line, for `start --keys`.
    Failures {
        /// The hosted run (as `pigeon status` lists it).
        run: String,
        /// Write the keys here, one a line, instead of the table.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Where the console answers (default: https://<the lent name>).
        #[arg(long)]
        origin: Option<String>,
    },
    /// Propose runs reading exactly a hosted run's failed keys again (0.22.1), with its
    /// source and archive settings; a missing scan's: its missing keys. Each run names at
    /// most 10,000 keys; more are several proposals. The approver approves each as any start.
    Retry {
        /// The ended hosted run.
        run: String,
        /// The approved minutes of each run (default 60).
        #[arg(long)]
        minutes: Option<u64>,
        /// Step each as this many shards (1 to 32).
        #[arg(long)]
        shards: Option<u32>,
        /// Why, as the card shows it.
        #[arg(long, default_value = "")]
        reason: String,
        /// Propose from this part on (from 1): more than 10,000 keys are several parts, each
        /// its own proposal; after a retry stopped partway, the parts not yet proposed.
        #[arg(long, default_value_t = 1)]
        from_part: u32,
        /// Propose without asking.
        #[arg(long)]
        yes: bool,
        /// Where the console answers (default: https://<the lent name>).
        #[arg(long)]
        origin: Option<String>,
    },
    /// A run's tree (`trees/<run>/` in the content bucket) read under a read grant and summed
    /// up; `--against` compares it with another bucket's keys; `--write` proposes writing it
    /// for a run from before trees were written.
    Tree(crate::tree::TreeArgs),
    /// The imports kept on this machine for the space, or one of them.
    Status {
        run: Option<String>,
        #[arg(long, env = "PIGEON_STATE_DIR")]
        state_dir: Option<PathBuf>,
    },
    /// Stop a run here after the object in hand, as Ctrl-C does.
    Stop {
        run: String,
        #[arg(long, env = "PIGEON_STATE_DIR")]
        state_dir: Option<PathBuf>,
    },
}

/// `pigeon hydrate start`'s fields: the console's start form's, beside the selection's source.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct HostedStartArgs {
    /// Decide and record only: no blob is written.
    #[arg(long)]
    pub dry_run: bool,
    /// Only keys under this prefix (default: the selection's `prefix`).
    #[arg(long)]
    pub prefix: Option<String>,
    /// The approved minutes: the run stops itself, checkpointed, shortly before (default 60).
    #[arg(long)]
    pub minutes: Option<u64>,
    /// Objects over this many MiB are not read (skipped `too_large`).
    #[arg(long)]
    pub skip_over_mib: Option<u64>,
    /// Only objects over this many MiB are taken (the job's `only_over`, N × 1 MiB bytes); the
    /// rest are passed over unlisted. For the large objects a run with `--skip-over-mib`
    /// left out: started again from the start, it takes only those.
    #[arg(long)]
    pub only_over_mib: Option<u64>,
    /// Archives nested deeper than this are kept whole.
    #[arg(long)]
    pub max_depth: Option<u32>,
    /// The most members an archive is opened for.
    #[arg(long)]
    pub max_entries: Option<u64>,
    /// Step it as this many shards together (1 to 32; plan.md T4): each lists the whole
    /// source and takes its own keys, with its part of the budget. The count is approved.
    #[arg(long)]
    pub shards: Option<u32>,
    /// A scan (plan.md V0): list the source and count it by size and top-level prefix, read
    /// and write nothing. Approved as any start; not with `--dry-run` or more than one shard.
    #[arg(long)]
    pub scan: bool,
    /// Leave out a zip's own bytes when every member was opened and kept (the job's
    /// `keep_archives` false): the zip's line is `not_kept`, with what was extracted. A zip
    /// not opened completely, and a zip inside a zip, are still kept.
    #[arg(long)]
    pub drop_archives: bool,
    /// Read exactly this key, without listing (repeat it; 0.22.1): each under the
    /// selection's prefix, looked for at the source first (one not there is `missing`).
    /// Not with `--prefix`, `--only-over-mib`, `--skip-over-mib`, `--scan` or `--missing`.
    #[arg(long = "key")]
    pub keys: Vec<String>,
    /// Read exactly the keys in this file, one a line (blank lines and `#` lines left out),
    /// as `--key` does. Over 10,000 keys are proposed as several runs (`<run>-p1` …).
    #[arg(long = "keys")]
    pub keys_file: Option<PathBuf>,
    /// A missing scan (0.22.1): list the source under the prefix, look each key up in the
    /// index, read nothing, and write the keys with no sighting (`pigeon hydrate retry`
    /// then pulls them). May be sharded; not a dry run.
    #[arg(long)]
    pub missing: bool,
    /// Why, as the card shows it.
    #[arg(long, default_value = "")]
    pub reason: String,
    /// Propose without asking (it is only proposed: the approver still approves it). Without
    /// a terminal to ask at, it is proposed without asking.
    #[arg(long)]
    pub yes: bool,
    /// Where the console answers (default: https://<the lent name>).
    #[arg(long)]
    pub origin: Option<String>,
}

/// The console's start form for `pigeon hydrate start`: filled from the selection's `options`
/// as the console fills it (`StartForm::from_options`), then `a`'s fields over it. The
/// source's account, endpoint, region and bucket are the selection's only: a start is
/// admitted only for the source the selection names.
pub fn hosted_form(options: &Map<String, Value>, a: &HostedStartArgs) -> StartForm {
    let mut f = StartForm::from_options(options);
    f.dry_run = a.dry_run;
    if let Some(p) = &a.prefix {
        f.prefix = p.clone();
    }
    if a.minutes.is_some() {
        f.max_minutes = a.minutes;
    }
    f.skip_over_mib = a.skip_over_mib;
    f.max_depth = a.max_depth;
    f.max_entries = a.max_entries;
    f.shards = a.shards;
    f.scan = a.scan;
    f.reason = a.reason.clone();
    f
}

/// `pigeon hydrate start`'s job, what `check` answers for it and its subject: the console's
/// (`runtime.transport::imports`) for form `f`, with `keep_archives` false when `a` drops
/// archives and `only_over` set from `--only-over-mib` (0.21.11). The subject is the job, so
/// the passkey approves that too.
pub fn hosted_start(
    f: &StartForm,
    a: &HostedStartArgs,
    space: &str,
    account: &str,
    settings: &HostSettings,
    env: &pigeon_kit::Env,
) -> Result<(JobSpec, Value, pigeon_kit::change::Subject), String> {
    use pigeon_runtime_transport::imports as t;
    let mut job = t::start_job(f, space, account, settings, env)?;
    if a.drop_archives {
        job.keep_archives = false;
    }
    if let Some(mib) = a.only_over_mib {
        job.only_over = Some(mib.saturating_mul(1 << 20));
    }
    job.missing = a.missing;
    if job.missing {
        // A missing scan also counts the sightings of the space's imported buckets (0.22.3):
        // a space that hydrated from Super Slurper's copy holds its sightings there, at the
        // source's keys, and none at the source.
        let (_, source_bucket) = job.source.account_bucket();
        let source_bucket = source_bucket.to_owned();
        job.seen_in = settings
            .buckets
            .as_ref()
            .map(|b| b.imported.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|b| *b != source_bucket)
            .take(pigeon_buckets_hydrate::MAX_SEEN_IN)
            .map(|bucket| pigeon_buckets_hydrate::SeenIn {
                account: format!("r2:{space}"),
                bucket,
            })
            .collect();
    }
    let answer = t::check_job(&job, env)?;
    let subject = t::start_subject(&job)?;
    Ok((job, answer, subject))
}

/// The keys `--key` and `--keys` name (0.22.1), `file` the text of `--keys`'s file: sorted,
/// each once; a file's blank lines and `#` lines left out.
pub fn named_keys(a: &HostedStartArgs, file: Option<&str>) -> Vec<String> {
    let mut keys: Vec<String> = a.keys.clone();
    if let Some(text) = file {
        keys.extend(
            text.lines()
                .map(|l| l.trim_end_matches('\r'))
                .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
                .map(str::to_owned),
        );
    }
    keys.sort();
    keys.dedup();
    keys
}

/// `pigeon hydrate start`'s jobs: one, or with named `keys` (0.22.1) one for each
/// `buckets.hydrate::MAX_KEYS` of them (`<run>-p1`, `-p2` … when there are more), each
/// checked and its subject made. Named keys are refused with a prefix, a size pick-up or
/// limit, a scan or a missing scan, and each must be under the selection's prefix.
pub fn hosted_starts(
    f: &StartForm,
    a: &HostedStartArgs,
    keys: &[String],
    space: &str,
    account: &str,
    settings: &HostSettings,
    env: &pigeon_kit::Env,
) -> Result<Vec<(JobSpec, Value, pigeon_kit::change::Subject)>, String> {
    use pigeon_runtime_transport::imports as t;
    if keys.is_empty() {
        if a.keys_file.is_some() {
            return Err("the keys file names no key".into());
        }
        return hosted_start(f, a, space, account, settings, env).map(|j| vec![j]);
    }
    let refused = [
        ("--prefix", a.prefix.is_some()),
        ("--only-over-mib", a.only_over_mib.is_some()),
        ("--skip-over-mib", a.skip_over_mib.is_some()),
        ("--scan", a.scan),
        ("--missing", a.missing),
    ];
    if let Some((flag, _)) = refused.iter().find(|(_, set)| *set) {
        return Err(format!(
            "named keys are read exactly as named: not with {flag}"
        ));
    }
    if let Some(k) = keys.iter().find(|k| !k.starts_with(&f.prefix)) {
        return Err(format!(
            "{k} is not under the selection's prefix {:?}",
            f.prefix
        ));
    }
    let (base, _, _) = hosted_start(f, a, space, account, settings, env)?;
    let chunks: Vec<&[String]> = keys.chunks(pigeon_buckets_hydrate::MAX_KEYS).collect();
    let many = chunks.len() > 1;
    chunks
        .into_iter()
        .enumerate()
        .map(|(i, chunk)| {
            let mut job = base.clone();
            if many {
                job.run = format!("{}-p{}", base.run, i + 1);
            }
            job.keys = Some(chunk.to_vec());
            let answer = t::check_job(&job, env)?;
            let subject = t::start_subject(&job)?;
            Ok((job, answer, subject))
        })
        .collect()
}

/// What `pigeon hydrate start` prints of its job before proposing it: the run, where it reads
/// and writes, and `buckets.hydrate`'s `check` (what it picks up, where it lists from, when it
/// stops if it started now).
pub fn hosted_check_text(job: &JobSpec, answer: &Value) -> String {
    let source = serde_json::to_value(&job.source).unwrap_or(Value::Null);
    let s = |k: &str| source[k].as_str().unwrap_or("").to_owned();
    let mut lines = vec![
        format!(
            "run {}{}",
            job.run,
            if job.scan {
                " (scan)"
            } else if job.missing {
                " (missing scan)"
            } else if job.dry_run {
                " (dry run)"
            } else {
                ""
            }
        ),
        format!(
            "  from bucket {} of {} at {} ({}), {}",
            s("bucket"),
            s("account"),
            s("endpoint"),
            s("region"),
            if s("prefix").is_empty() {
                "every key".to_owned()
            } else {
                format!("keys under {}", s("prefix"))
            }
        ),
        format!("  into bucket {} at {}", job.dest.bucket, job.dest.endpoint),
        format!(
            "  picks up {}",
            if answer["scan"].as_bool() == Some(true) {
                "none: a scan lists every object under the prefix, counts it and reads none"
            } else if job.missing {
                "none: a missing scan lists every object under the prefix, looks each up in the \
                 index (and in the imported buckets it names), reads none and writes those with \
                 no sighting"
            } else if job.only_over.is_some() {
                "only the objects larger than it takes"
            } else if answer["picks_up"].as_bool() == Some(true) {
                "only the keys the job names"
            } else {
                "every object under the prefix"
            }
        ),
        match answer["start_after"].as_str() {
            Some(k) => format!("  lists after {k}, where the run it continues stopped"),
            None => "  lists from the start".to_owned(),
        },
        match answer["stop_at_ms"].as_i64() {
            Some(at) => format!(
                "  stops by itself, checkpointed, at {} if it started now",
                pigeon_kit::env::format_time(at - at % 1000)
            ),
            None => "  stops only when it is done or stopped".to_owned(),
        },
    ];
    if let Some(over) = job.skip_over {
        lines.push(format!("  skips objects over {} MiB", over >> 20));
    }
    if let Some(over) = job.only_over {
        lines.push(format!(
            "  takes only objects over {} MiB; the rest are passed over unlisted",
            over >> 20
        ));
    }
    if !job.keep_archives {
        lines.push(
            "  leaves out a zip's own bytes when every member was opened and kept (not_kept); \
             a zip not opened completely, and a zip inside a zip, are kept"
                .to_owned(),
        );
    }
    if let Some(keys) = &job.keys {
        let shown = pigeon_web_console::host::imports::KEYS_LISTED;
        lines.push(format!(
            "  reads exactly {} named key{}, each looked for at the source first:",
            keys.len(),
            if keys.len() == 1 { "" } else { "s" }
        ));
        for k in keys.iter().take(shown) {
            lines.push(format!("    {k}"));
        }
        if keys.len() > shown {
            lines.push(format!("    … and {} more", keys.len() - shown));
        }
    }
    if job.shard_count() > 1 {
        lines.push(format!(
            "  in {} shards stepped together ({}-s0 …), each its own keys and its part of the budget",
            job.shard_count(),
            job.run
        ));
    }
    lines.join("\n") + "\n"
}

#[derive(clap::Args, Clone, Default)]
pub struct StartArgs {
    /// A folder on this machine, or `s3://<bucket>[/<prefix>]`.
    pub from: Option<String>,
    /// Continue a run kept here: one cut off from its last snapshot, one stopped as a new run
    /// from its checkpoint.
    #[arg(long, conflicts_with = "from")]
    pub resume: Option<String>,
    /// The run's id (default: the date, the space and a random tail).
    #[arg(long)]
    pub run: Option<String>,
    /// Decide and record only: no blob is written.
    #[arg(long)]
    pub dry_run: bool,
    /// Only a folder's files under this path prefix (`s3://` carries its own).
    #[arg(long)]
    pub prefix: Option<String>,
    /// The source's account, as its lines record it (default: `local:<space>` for a folder,
    /// the selection's `source` for a bucket).
    #[arg(long)]
    pub account: Option<String>,
    /// A bucket source's S3 endpoint (default: the selection's).
    #[arg(long)]
    pub endpoint: Option<String>,
    /// A bucket source's region (default: the selection's).
    #[arg(long)]
    pub region: Option<String>,
    /// Read exactly these keys, without listing (repeat it).
    #[arg(long = "key")]
    pub keys: Vec<String>,
    /// Take only these keys of the listing (repeat it).
    #[arg(long = "only-key")]
    pub only_keys: Vec<String>,
    /// Stop, checkpointed, before this many minutes.
    #[arg(long)]
    pub max_minutes: Option<u64>,
    /// Write at most this many bytes.
    #[arg(long)]
    pub max_bytes: Option<u64>,
    /// Write at most this many objects.
    #[arg(long)]
    pub max_writes: Option<u64>,
    /// Skip objects larger than this many bytes.
    #[arg(long)]
    pub skip_over: Option<u64>,
    /// Read and hash every object, even one the index holds unchanged.
    #[arg(long)]
    pub revalidate: bool,
    /// Take each text's SimHash as it is read (the job's `fingerprints`).
    #[arg(long)]
    pub fingerprints: bool,
    /// Read again a zip the space holds whole without having opened it completely, and walk
    /// its members (the job's `reopen_kept_archives`).
    #[arg(long)]
    pub reopen_kept_archives: bool,
    /// The content bucket's S3 endpoint (default:
    /// `https://<account>.r2.cloudflarestorage.com`, the account from `.pigeon/host.toml` or
    /// `CLOUDFLARE_ACCOUNT_ID`).
    #[arg(long)]
    pub dest_endpoint: Option<String>,
    /// The R2 access key's id (or `PIGEON_R2_KEY_ID`); its secret only from `PIGEON_R2_SECRET`.
    #[arg(long, env = R2_KEY_ID)]
    pub r2_key_id: Option<String>,
    /// A bucket source's access key id (or `PIGEON_SOURCE_KEY_ID`); its secret only from
    /// `PIGEON_SOURCE_SECRET`.
    #[arg(long, env = SOURCE_KEY_ID)]
    pub source_key_id: Option<String>,
    /// Where runs are kept on this machine (default: the OS's per-user data folder).
    #[arg(long, env = "PIGEON_STATE_DIR")]
    pub state_dir: Option<PathBuf>,
    /// Resume a run idle for more than 30 days.
    #[arg(long)]
    pub restart: bool,
    /// Finish a run on the version that wrote it when the space's pin no longer allows it.
    #[arg(long)]
    pub drain: bool,
}

/// What a space says of its imports: its id, the selection and the content bucket.
pub struct SpaceImports {
    pub space: String,
    pub selected: Option<Selected>,
    pub settings: HostSettings,
}

/// Reads the record and settings as data, the selection's options as `pigeon hydrate` needs
/// them (the runtime's offer carries `buckets.hydrate` from 0.6.0).
pub fn space_imports(root: &Path) -> Result<SpaceImports> {
    let record_text =
        std::fs::read_to_string(root.join(".pigeon/space.toml")).context(".pigeon/space.toml")?;
    let settings_text = std::fs::read_to_string(root.join(PATH)).context(PATH)?;
    let record = pigeon_spaces::parse(&record_text).map_err(|p| anyhow!("{p}"))?;
    let settings = HostSettings::parse(PATH, &settings_text).map_err(|p| anyhow!("{p}"))?;
    // A record still selecting the former name is told the migration (plan.md S3).
    let renamed = pigeon_spaces_host::renamed_problems(&record);
    if renamed.has_errors() {
        bail!("{renamed}");
    }
    let selected = record
        .selection(pigeon_buckets_hydrate::NAME)
        .map(|s| -> Result<Selected> {
            let pin = s
                .pin
                .as_deref()
                .map(Requirement::parse)
                .transpose()
                .map_err(|p| anyhow!("the pin of buckets.hydrate: {p}"))?;
            Ok(Selected {
                pin,
                options: s.options.clone(),
            })
        })
        .transpose()?;
    Ok(SpaceImports {
        space: record.id.clone(),
        selected,
        settings,
    })
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// The state folder, never inside the repository (whose `.pigeon/` is committed).
fn state_root(given: Option<PathBuf>, repo: &Path) -> Result<PathBuf> {
    let dir = state::state_dir(given, &var)
        .ok_or_else(|| anyhow!("no folder to keep runs in: set PIGEON_STATE_DIR"))?;
    let abs = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if abs(&dir).starts_with(abs(repo)) {
        bail!(
            "{} is inside the space's repository: runs are kept outside it (PIGEON_STATE_DIR)",
            dir.display()
        );
    }
    Ok(dir)
}

/// A run id from the date, the space and a random tail.
pub fn new_run_id(now_ms: i64, space: &str, tail: &[u8]) -> String {
    let day = pigeon_kit::env::format_time(now_ms)
        .get(..10)
        .unwrap_or_default()
        .replace('-', "");
    let space: String = space
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(60)
        .collect();
    let tail = hex::encode(&tail[..tail.len().min(3)]);
    format!("{day}-{}-{tail}", space.trim_matches('-'))
}

/// The source `from` names: a folder (made absolute), or `s3://<bucket>[/<prefix>]` with the
/// selection's options filling what the flags leave out.
pub fn source_of(
    from: &str,
    a: &StartArgs,
    space: &str,
    options: &Map<String, Value>,
) -> Result<SourceSpec> {
    if let Some(rest) = from.strip_prefix("s3://") {
        let (bucket, prefix) = rest.split_once('/').unwrap_or((rest, ""));
        let opt = |name: &str| options.get(name).and_then(Value::as_str).map(str::to_owned);
        let need = |flag: &Option<String>, name: &str| {
            flag.clone()
                .or_else(|| opt(name))
                .ok_or_else(|| anyhow!("the source's {name}: --{name}, or the selection's option"))
        };
        return Ok(SourceSpec::S3(pigeon_buckets_s3::Source {
            account: a
                .account
                .clone()
                .or_else(|| opt("source"))
                .ok_or_else(|| anyhow!("the source's account: --account, or the selection's"))?,
            endpoint: need(&a.endpoint, "endpoint")?,
            region: need(&a.region, "region")?,
            bucket: bucket.to_owned(),
            prefix: prefix.to_owned(),
        }));
    }
    let path = std::fs::canonicalize(from).with_context(|| format!("the folder {from}"))?;
    if !path.is_dir() {
        bail!("{from} is not a folder");
    }
    let root = path
        .to_str()
        .ok_or_else(|| anyhow!("{from}: the folder's path is not UTF-8"))?
        .to_owned();
    if !root.starts_with('/') {
        bail!("{root}: a folder's path is absolute, from /");
    }
    Ok(SourceSpec::Local {
        account: a
            .account
            .clone()
            .unwrap_or_else(|| format!("local:{space}")),
        root,
    })
}

/// The job `a` asks for, of `run` to the space's content bucket.
pub fn job_of(
    a: &StartArgs,
    run: &str,
    space: &str,
    source: SourceSpec,
    dest: DestSpec,
) -> JobSpec {
    let mut only: Vec<String> = a.only_keys.clone();
    only.sort();
    only.dedup();
    JobSpec {
        run: run.to_owned(),
        space: space.to_owned(),
        source,
        dest,
        dry_run: a.dry_run,
        commit: format!("pigeon {}", env!("CARGO_PKG_VERSION")),
        max_minutes: a.max_minutes,
        max_bytes: a.max_bytes,
        max_writes: a.max_writes,
        skip_over: a.skip_over,
        only_keys: (!only.is_empty()).then_some(only),
        keys: (!a.keys.is_empty()).then(|| a.keys.clone()),
        revalidate: a.revalidate,
        fingerprints: a.fingerprints,
        reopen_kept_archives: if a.reopen_kept_archives {
            ReopenKeptArchives::Incomplete
        } else {
            ReopenKeptArchives::Off
        },
        ..JobSpec::default()
    }
}

/// What a job's run may write: as its job approves.
pub fn budget_of(job: &JobSpec) -> Budget {
    Budget {
        writes: job.max_writes,
        bytes: job.max_bytes,
    }
}

/// A record's status from a report.
pub fn status_of(r: &Report) -> &'static str {
    match r.state {
        RunState::Done => "done",
        RunState::Stopped => "stopped",
        _ => "failed",
    }
}

fn keys(id: Option<String>, secret_var: &str, what: &str, id_var: &str) -> Result<Keys> {
    match (id, var(secret_var)) {
        (Some(access_key_id), Some(secret_access_key)) => Ok(Keys {
            access_key_id,
            secret_access_key,
        }),
        _ => bail!("{what}: set {id_var} and {secret_var} (the secret only in the environment)"),
    }
}

fn dest_endpoint(a: &StartArgs, s: &HostSettings) -> Result<String> {
    if let Some(e) = &a.dest_endpoint {
        return Ok(e.trim_end_matches('/').to_owned());
    }
    let account = Some(s.account.clone())
        .filter(|a| !a.is_empty())
        .or_else(|| var("CLOUDFLARE_ACCOUNT_ID"))
        .ok_or_else(|| {
            anyhow!(
                "the content bucket's endpoint: --dest-endpoint, or the account in {PATH} \
                 (`account`) or CLOUDFLARE_ACCOUNT_ID"
            )
        })?;
    Ok(format!("https://{account}.r2.cloudflarestorage.com"))
}

/// `pigeon hydrate …`.
pub async fn import(root: &Path, args: ImportArgs) -> Result<i32> {
    match args.sub {
        Some(ImportSub::Status { run, state_dir }) => {
            let sp = space_imports(root)?;
            let st = state_root(state_dir, root)?;
            print!("{}", status(&st, &sp.space, run.as_deref())?);
            Ok(0)
        }
        Some(ImportSub::Stop { run, state_dir }) => {
            let sp = space_imports(root)?;
            let st = state_root(state_dir, root)?;
            let d = RunDir::of(&st, &sp.space, &run);
            let rec = d.record().map_err(|e| anyhow!(e))?;
            if rec.status != "running" {
                bail!("run {run} is {}", rec.status);
            }
            d.ask_stop().map_err(|e| anyhow!(e))?;
            println!("run {run} stops after the object in hand");
            Ok(0)
        }
        Some(
            ImportSub::Start(_)
            | ImportSub::Restart { .. }
            | ImportSub::Tree(_)
            | ImportSub::Failures { .. }
            | ImportSub::Retry { .. },
        ) => {
            bail!("a hosted run is proposed to the space's console, not run here")
        }
        None => {
            if let Some(code) = state::supervise().map_err(|e| anyhow!(e))? {
                return Ok(code);
            }
            start(root, args.start).await
        }
    }
}

/// The runs kept for `space`, or one run.
pub fn status(state_dir: &Path, space: &str, run: Option<&str>) -> Result<String> {
    let mut out = String::new();
    let when = |ms: i64| pigeon_kit::env::format_time(ms - ms % 1000);
    let counters = |r: &RunRecord| {
        let c = r.counters.clone().unwrap_or(Value::Null);
        let n = |k: &str| c.get(k).and_then(Value::as_u64).unwrap_or(0);
        format!(
            "listed {}, uploaded {}, duplicates {}, unchanged {}, conflicts {}, failed {}",
            n("listed"),
            n("uploaded"),
            n("duplicates"),
            n("unchanged"),
            n("conflicts"),
            n("failed")
        )
    };
    let word = |r: &RunRecord| match r.status.as_str() {
        "running" => "running, or cut off".to_owned(),
        s => s.to_owned(),
    };
    if let Some(run) = run {
        let r = RunDir::of(state_dir, space, run)
            .record()
            .map_err(|e| anyhow!(e))?;
        out.push_str(&format!(
            "run {}: {}{}\n  from {}{} to {}\n  started {}, last {} (buckets.hydrate {})\n  {}\n",
            r.run,
            word(&r),
            if r.dry_run { " (dry run)" } else { "" },
            r.from,
            if r.prefix.is_empty() {
                String::new()
            } else {
                format!(" under {}", r.prefix)
            },
            r.dest,
            when(r.created_ms),
            when(r.updated_ms),
            r.version,
            counters(&r)
        ));
        if let Some(c) = &r.continues {
            out.push_str(&format!("  continues {c}\n"));
        }
        if let Some(c) = &r.continued_by {
            out.push_str(&format!("  continued by {c}\n"));
        }
        if let Some(e) = &r.error {
            out.push_str(&format!("  error: {e}\n"));
        }
        if matches!(r.status.as_str(), "running" | "stopped") && r.continued_by.is_none() {
            out.push_str(&format!("  continue: pigeon hydrate --resume {}\n", r.run));
        }
        return Ok(out);
    }
    let runs = state::runs(state_dir, space).map_err(|e| anyhow!(e))?;
    if runs.is_empty() {
        out.push_str(&format!("no imports of {space} are kept here\n"));
    }
    for r in runs {
        out.push_str(&format!(
            "{}  {}  {}{}  {}\n",
            r.run,
            word(&r),
            r.from,
            if r.dry_run { "  (dry run)" } else { "" },
            counters(&r)
        ));
    }
    Ok(out)
}

/// Starts a run, or continues one with `--resume`.
async fn start(root: &Path, a: StartArgs) -> Result<i32> {
    let sp = space_imports(root)?;
    let st = state_root(a.state_dir.clone(), root)?;
    let clock = SystemClock;
    let content_bucket = sp.settings.content_bucket().map(str::to_owned);
    let pin = sp.selected.as_ref().and_then(|s| s.pin.clone());
    let index = IndexFile::open(state::space_dir(&st, &sp.space).join("index.jsonl"))
        .map_err(|e| anyhow!(e))?;
    // The keys before anything is kept: a run is not started without them.
    let r2 = keys(
        a.r2_key_id.clone(),
        R2_SECRET,
        "the content bucket's (the data bucket's) R2 key",
        R2_KEY_ID,
    )?;
    let source_keys = keys(
        a.source_key_id.clone(),
        SOURCE_SECRET,
        "the source bucket's key",
        SOURCE_KEY_ID,
    );
    let need_source_keys = |s3: bool| -> Result<()> {
        match (&source_keys, s3) {
            (Err(e), true) => bail!("{e}"),
            _ => Ok(()),
        }
    };

    let (dir, mut run, rec) = match &a.resume {
        Some(id) => {
            let d = RunDir::of(&st, &sp.space, id);
            let rec = d.record().map_err(|e| anyhow!(e))?;
            match rec.status.as_str() {
                "running" => {
                    let text = d
                        .snapshot()
                        .map_err(|e| anyhow!(e))?
                        .ok_or_else(|| anyhow!("run {id} has no snapshot to resume"))?;
                    let snapshot: Snapshot = serde_json::from_str(&text)
                        .map_err(|e| anyhow!("run {id}'s snapshot does not read: {e}"))?;
                    let r = resume(snapshot, pin.as_ref(), clock.now_ms(), a.restart, a.drain)
                        .map_err(|e| anyhow!("run {id} does not resume: {e}"))?;
                    admit(
                        &sp.space,
                        sp.selected.as_ref(),
                        content_bucket.as_deref(),
                        &r.machine.job,
                    )
                    .map_err(|e| anyhow!(e))?;
                    d.clear_stop().map_err(|e| anyhow!(e))?;
                    eprintln!("resuming run {id}");
                    (d, r, rec)
                }
                "stopped" => {
                    need_source_keys(rec.from.starts_with("s3://"))?;
                    continued(&st, &sp, &d, rec, pin.as_ref(), &clock)?
                }
                s => bail!("run {id} is {s}: nothing to continue"),
            }
        }
        None => {
            let from = a
                .from
                .as_deref()
                .ok_or_else(|| anyhow!("what to import: a folder, or s3://<bucket>/<prefix>"))?;
            let options = sp
                .selected
                .as_ref()
                .map(|s| s.options.clone())
                .unwrap_or_default();
            let source = source_of(from, &a, &sp.space, &options)?;
            let prefix = match &source {
                SourceSpec::Local { .. } => super::folder_prefix(a.prefix.as_deref().unwrap_or(""))
                    .map_err(|e| anyhow!(e))?,
                SourceSpec::S3(_) if a.prefix.is_some() => {
                    bail!("a bucket's prefix is in its s3:// address")
                }
                SourceSpec::S3(_) => String::new(),
                SourceSpec::R2(_) => bail!("an imported bucket is read by the space's Worker only"),
            };
            let bucket = content_bucket
                .clone()
                .ok_or_else(|| anyhow!("{PATH} names no data bucket to import into: [buckets]"))?;
            let dest = DestSpec {
                endpoint: dest_endpoint(&a, &sp.settings)?,
                bucket,
            };
            let env = clock.env();
            let id = match &a.run {
                Some(r) => r.clone(),
                None => new_run_id(env.now_ms, &sp.space, &env.entropy),
            };
            let job = job_of(&a, &id, &sp.space, source, dest);
            let v = ours().version;
            if let Some(p) = &pin
                && !p.matches(&v)
            {
                bail!("the space pins buckets.hydrate {p}; this pigeon carries {v}");
            }
            admit(
                &sp.space,
                sp.selected.as_ref(),
                content_bucket.as_deref(),
                &job,
            )
            .map_err(|e| anyhow!(e))?;
            let problems = job.check();
            if !problems.is_empty() {
                bail!("the job does not hold:\n{problems}");
            }
            need_source_keys(matches!(job.source, SourceSpec::S3(_)))?;
            let d = RunDir::of(&st, &sp.space, &id);
            let rec = new_record(&job, &prefix, clock.now_ms());
            d.create().map_err(|e| anyhow!(e))?;
            d.put_job(&job).map_err(|e| anyhow!(e))?;
            d.put_record(&rec).map_err(|e| anyhow!(e))?;
            let run = Run::start(Import::new(job.clone(), budget_of(&job)), &id, &env);
            eprintln!("run {id}: {} to {}", rec.from, rec.dest);
            (d, run, rec)
        }
    };

    let job = run.machine.job.clone();
    let web = Web::new().map_err(|e| anyhow!(e))?;
    let content = R2 {
        http: &web,
        clock: &clock,
        endpoint: pigeon_buckets_s3::Endpoint {
            base: job.dest.endpoint.clone(),
            region: R2_REGION.into(),
        },
        bucket: job.dest.bucket.clone(),
        keys: r2,
    };
    let stop = Arc::new(AtomicBool::new(false));
    if std::env::var_os(state::SUPERVISED).is_some() {
        state::watch_eof(std::io::stdin(), stop.clone());
    }
    let ended = match &job.source {
        SourceSpec::Local { root, .. } => {
            let folder = Folder::new(PathBuf::from(root));
            let mut host = Host::new(&content, &folder, &index, &clock, &dir, &stop);
            host.prefix = rec.prefix.clone();
            host.say = true;
            host.drive(&mut run).await
        }
        SourceSpec::S3(src) => {
            need_source_keys(true)?;
            let bucket = Bucket {
                http: &web,
                source: src.clone(),
                keys: source_keys.as_ref().ok().cloned(),
            };
            let mut host = Host::new(&content, &bucket, &index, &clock, &dir, &stop);
            host.say = true;
            host.drive(&mut run).await
        }
        // Read through the Worker's binding only (plan.md S2).
        SourceSpec::R2(s) => bail!(
            "run {} reads the imported bucket {}: the space's Worker runs it",
            job.run,
            s.bucket
        ),
    };
    let ended = ended.map_err(|e| anyhow!("run {}: {e}", job.run))?;
    let Ended::Done(report) = ended else {
        bail!("run {} was cut off", job.run);
    };
    let mut rec = dir.record().map_err(|e| anyhow!(e))?;
    rec.status = status_of(&report).to_owned();
    rec.error = report.error.clone();
    rec.updated_ms = clock.now_ms();
    dir.put_record(&rec).map_err(|e| anyhow!(e))?;
    print!("{}", report_text(&report));
    if rec.status == "stopped" {
        println!("continue: pigeon hydrate --resume {}", job.run);
    }
    Ok(if rec.status == "failed" { 1 } else { 0 })
}

/// A new run's record.
pub fn new_record(job: &JobSpec, prefix: &str, now_ms: i64) -> RunRecord {
    let from = match &job.source {
        SourceSpec::Local { root, .. } => root.clone(),
        SourceSpec::S3(s) => format!("s3://{}/{} at {}", s.bucket, s.prefix, s.endpoint),
        SourceSpec::R2(s) => format!("imported bucket {}/{}", s.bucket, s.prefix),
    };
    RunRecord {
        run: job.run.clone(),
        space: job.space.clone(),
        status: "running".into(),
        from,
        dest: job.dest.bucket.clone(),
        dry_run: job.dry_run,
        prefix: prefix.to_owned(),
        created_ms: now_ms,
        updated_ms: now_ms,
        version: super::run_version(),
        continues: job.resume.as_ref().map(|r| r.run.clone()),
        continued_by: None,
        counters: None,
        error: None,
    }
}

/// A stopped run continued as a new run from its checkpoint, as the console's restart does.
fn continued(
    st: &Path,
    sp: &SpaceImports,
    d: &RunDir,
    mut rec: RunRecord,
    pin: Option<&Requirement>,
    clock: &SystemClock,
) -> Result<(RunDir, Run<Import>, RunRecord)> {
    let (next_dir, run, next) =
        continue_run(st, &sp.space, d, &rec, pin, clock.now_ms(), &clock.env())
            .map_err(|e| anyhow!(e))?;
    admit(
        &sp.space,
        sp.selected.as_ref(),
        sp.settings.content_bucket(),
        &run.machine.job,
    )
    .map_err(|e| anyhow!(e))?;
    rec.continued_by = Some(next.run.clone());
    d.put_record(&rec).map_err(|e| anyhow!(e))?;
    eprintln!("run {} continues as run {}", rec.run, next.run);
    Ok((next_dir, run, next))
}

/// The run continuing stopped run `d` from its checkpoint: its job again under the next run id,
/// resuming it; kept, not yet stepped.
pub fn continue_run(
    st: &Path,
    space: &str,
    d: &RunDir,
    rec: &RunRecord,
    pin: Option<&Requirement>,
    now_ms: i64,
    env: &pigeon_kit::Env,
) -> Result<(RunDir, Run<Import>, RunRecord), String> {
    if let Some(by) = &rec.continued_by {
        return Err(format!("run {} was continued as {by}", rec.run));
    }
    let v = ours().version;
    if let Some(p) = pin
        && !p.matches(&v)
    {
        return Err(format!(
            "the space pins buckets.hydrate {p}; this pigeon carries {v}"
        ));
    }
    let checkpoint = d
        .checkpoint()?
        .ok_or_else(|| format!("run {} has no checkpoint to continue from", rec.run))?;
    let text = std::fs::read_to_string(d.dir.join("job.json"))
        .map_err(|e| format!("run {}'s job: {e}", rec.run))?;
    let mut job: JobSpec =
        serde_json::from_str(&text).map_err(|e| format!("run {}'s job: {e}", rec.run))?;
    let next = pigeon_web_console::host::imports::next_run(&rec.run, &|r| {
        RunDir::of(st, space, r).dir.exists()
    })
    .ok_or_else(|| format!("run {} was continued too often", rec.run))?;
    job.run = next.clone();
    job.resume = Some(pigeon_content_manifest::Resume {
        run: rec.run.clone(),
        checkpoint,
    });
    let nd = RunDir::of(st, space, &next);
    let nrec = new_record(&job, &rec.prefix, now_ms);
    nd.create()?;
    nd.put_job(&job)?;
    nd.put_record(&nrec)?;
    let run = Run::start(Import::new(job.clone(), budget_of(&job)), &next, env);
    Ok((nd, run, nrec))
}
