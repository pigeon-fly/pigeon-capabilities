//! `pigeon`: the one command line for every space. A space's repository holds only data
//! (`.pigeon/space.toml`, `.pigeon/host.toml`, its site's files); this reads them and does the
//! rest.
//!
//! - `check`: the record and the settings read and hold, and the site builds (for CI).
//! - `build`: the site into `target/site/` (`public/`, `private/`, `manifest.json`).
//! - `plan`: the account read (with the run's key, or for a space with a console, headless or
//!   not, against its executor's snapshot), the plan printed and written to `plan.json`.
//!   Reads only.
//! - `propose`: for a space with a console, headless or not: the plan, its artifacts staged
//!   and the proposal sent; the owner approves it with a passkey (or, headless, an approver
//!   from their own platform's console) and the Worker's executor applies it. The Worker
//!   plans it again and refuses another digest, so another runtime's Worker is asked first: its
//!   dry plan, shown beside this one's and proposed once confirmed (`--yes`), or, before 0.4.1,
//!   this release's `compat.json`, which stops the proposal before staging when that Worker's
//!   planning is not this pigeon's.
//! - `propose-write <capability> <write> --change <file.json>`: for a space with a console: a
//!   capability write's subject (`<space>:buckets.hydrate.start`, its change the job) proposed
//!   in place of a host plan; the console checks it against what its Worker carries and the
//!   capability's own check, shows its card, and once the owner approves it with a passkey the
//!   executor checks it again and hands it to the capability (a bucket import is queued). A
//!   headless space's write waits for its approver, who approves it on their own console.
//! - `approve-delegated <proposal> --grant <id> --reason <text>`: a delegate's proposer key
//!   approves a capability write's proposal for the owner under a delegation grant the owner
//!   made with the passkey (plan.md B7); the console checks it against the grant and holds it
//!   (15 minutes unless the grant says otherwise) before the executor checks it again and runs
//!   it. The owner may stop it in the console until then.
//! - `apply --plan plan.json`: a bootstrap: read and plan again, refuse unless the digest is
//!   the one given, then run it on the run's key.
//! - `enrol`: for a space with a console page (`console = true`), after its first apply: a
//!   one-time enrolment code for the first passkey (printed once, to the owner), its hash put
//!   into the Worker as `ENROL`, and the console's first state written where the host keeps
//!   its objects. A headless console has no passkeys: refused.
//! - `lend-key`: the lending key's public half, which a borrower pins.
//! - `status`: for a space with a console, headless or not: the Worker's version and the
//!   proposals' outcomes, approvals held under a grant and their time left, and the grants.
//! - `trust-key`: for a space with `federation = true`, the `[[trust]]` row another platform's
//!   home record holds for this one: its platform, home space, issuer and the trust key's id
//!   and public half (from the executor's snapshot, or with `--direct` the account).
//! - `secret set <capability> <slot>`: for a space with a console, the value on stdin (never
//!   an argument) set as the Worker's secret `<slot>`, a `${SLOT}` the capability's selection
//!   names: its hash proposed with the proposer key, approved with the owner's passkey in the
//!   console (a headless space's: one of its approvers', on their console, through
//!   federation), then the value sent once. `status` lists each slot as set or not.
//! - `hydrate start [--dry-run] [--prefix P] [--minutes N] [--skip-over-mib N] [--reason R]`
//!   and `hydrate restart <run>`: a hosted run proposed with the proposer key (plan.md I2): the
//!   console's start form's job (`runtime.transport::imports`, from the selection and the
//!   settings), checked here and printed, then `buckets.hydrate.start` proposed; or a stopped
//!   run's continuation from its checkpoint, as the console's Restart. The space's Worker runs
//!   it once approved. `--key K` (repeated) and `--keys FILE` read exactly those keys (over
//!   10,000: several proposals); `--missing` lists the source and writes the keys the index
//!   has no sighting of.
//! - `hydrate failures <run> [--out FILE]` and `hydrate retry <run> [--minutes M] [--shards N]`
//!   (0.22.1): an ended hosted run's failed keys, read with the proposer key; and runs of
//!   exactly those keys (a missing scan's: its missing keys) proposed, as the console's Retry
//!   failed and Pull missing.
//! - `hydrate <folder | s3://bucket/prefix>`, `hydrate --resume <run>`, `hydrate status [<run>]`,
//!   `hydrate stop <run>`: a `buckets.hydrate` job run on this machine into the space's content
//!   bucket over R2's S3 API, with the keys the person gives in the environment, its snapshots
//!   and content index kept in the OS's data folder, resumed within the space's pin
//!   (`hydrate`, plan.md B8).
//! - `git token`, `git clone [dir]`, `git credential`: a space's git host in Artifacts
//!   (plan.md A2, [`git`]): git tokens from its console with the proposer key, a write token
//!   for the canonical repository only through the owner's passkey.
//! - `land <branch>`: the work fork's branch landed on canonical `main` by fast-forward
//!   (plan.md A5), or refused as behind `main`.
//! - `proposer-key new [--label <text>]`: for a space with a console and `federation = true`
//!   (headless, typically): a proposer key made here from the OS's randomness and printed
//!   once, and the request (`web.console`'s `ProposerRequest`, only the key's hash) the owner
//!   pastes into an approver's console under this space; that owner's passkey issues it.
//!
//! The Worker uploaded is the runtime's released bundle: the version `.pigeon/host.toml`
//! names (`runtime`), checked against its pinned digest (`bundle`); `--bundle <dir>` or
//! `PIGEON_BUNDLE` gives the files instead.
//!
//! Environment: `CLOUDFLARE_API_TOKEN` (never printed; a placeholder the session's proxy
//! replaces when unset), `CLOUDFLARE_ACCOUNT_ID` (for a `home` record whose settings name no
//! account), `FORWARD_TO`, `PIGEON_PROPOSE_KEY`.

mod app;
mod bucket;
mod copy;
mod dehydrate;
mod export;
mod git;
mod http;
mod import;
mod site;
mod transcode;
mod tree;

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};
use clap::{Parser, Subcommand};
use pigeon_cloud_cloudflare::machine::Key;
use pigeon_cloud_cloudflare::machine::executor::BOOTSTRAP_KEY;
use pigeon_cloud_cloudflare::machine::executor::check_secret_name;
use pigeon_cloud_cloudflare::machine::read::ReadAccount;
use pigeon_cloud_cloudflare::machine::run::{RunPlan, check_split};
use pigeon_kit::declare::Offer;
use pigeon_kit::{Day, Env};
use pigeon_runtime_transport::console::{
    COMPAT_FILE, Compat, FEATURE_DELEGATED, FEATURE_HYDRATE_RETRY, FEATURE_PLAN, FEATURE_READ_AT,
    FEATURE_RESTART, FEATURE_SECRET, FEATURE_SECRET_REMOTE, FEATURE_WRITES, PLAN_PATH, PlanAsked,
    PlanView, Snapshot, StepView, Submission, WRITE_PATH, WriteSubmission, bundle_digest,
    space_texts,
};
use pigeon_runtime_transport::{ApiObjects, Keys, Memory, Runner};
use pigeon_spaces::host::{HostSettings, PATH};
use pigeon_spaces_host::{Read, Space};
use pigeon_spaces_plan::host::proposal::Inputs;
use pigeon_spaces_plan::host::run::{
    Authorization, BUNDLE_FILES, BundleRef, ModuleRef, RELEASE_FILE, Release, check_approved,
    content_type,
};
use pigeon_spaces_plan::host::{HostPlan, Stage};
use serde::Deserialize;
use serde_json::{Value, json};

use pigeon_identity_passkeys::b64url;
use pigeon_runtime_transport::console::{PROPOSE_KEY_ENV, PROPOSER_PREFIXES};
use pigeon_web_console::host::{self, federation::ProposerRequest, secrets};

use crate::http::{Api, Console};

/// Where the runtime's releases are downloaded from.
pub const RELEASES: &str =
    "https://raw.githubusercontent.com/pigeon-fly/pigeon-capabilities/main/runtime/releases";

/// What the API key is when the session's proxy puts it on requests.
const PROXY_KEY: &str = "proxy-injected";

#[derive(Parser)]
#[command(
    name = "pigeon",
    about = "Check, build, plan, propose and apply a space"
)]
struct Cli {
    /// The repository's root (where `.pigeon/space.toml` is); found upwards when unset.
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check that the record and the settings read and hold, and that the site builds.
    Check,
    /// Build the site into target/site/.
    Build {
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Read the account and print the plan; writes plan.json.
    Plan(Args),
    /// Plan, stage the artifacts and send the proposal for the owner's approval. When the
    /// Worker that answers is another runtime's, its dry plan is shown beside this one's and,
    /// once confirmed, proposed as it planned it; a Worker without one whose planning this
    /// pigeon does not share (the release's compat.json) is refused before anything is staged.
    Propose {
        #[command(flatten)]
        args: Args,
        /// Propose the plan another runtime's Worker made without asking, when it is not this
        /// pigeon's (for a run with no one at the terminal).
        #[arg(long)]
        yes: bool,
    },
    /// Propose a capability write (`buckets.hydrate start --change job.json`) for the owner's
    /// approval: the console checks it, shows its card and, once approved with a passkey,
    /// hands it to the capability. Sent with the proposer key, as `propose`.
    ProposeWrite {
        /// The capability: `buckets.hydrate`.
        capability: String,
        /// Its write: `start`.
        write: String,
        /// The change, as JSON (`buckets.hydrate start`: the job).
        #[arg(long)]
        change: PathBuf,
        /// Why, as the console shows it.
        #[arg(long, default_value = "")]
        reason: String,
        #[command(flatten)]
        args: Args,
    },
    /// Approve a capability write's proposal for the owner under a delegation grant, with a
    /// delegate's proposer key (the one the grant names as its delegate). It is held for the
    /// grant's hold, and the owner can stop it in the console until then.
    ApproveDelegated {
        /// The proposal's id, as `propose-write` and `status` print it.
        proposal: String,
        /// The grant it is approved under.
        #[arg(long)]
        grant: String,
        /// Why: kept with the approval, as the console and the record show it.
        #[arg(long)]
        reason: String,
        #[command(flatten)]
        args: Args,
    },
    /// Apply exactly the plan in plan.json, on the run's key (a bootstrap).
    Apply {
        /// The plan made by `plan`.
        #[arg(long)]
        plan: PathBuf,
        #[command(flatten)]
        args: Args,
    },
    /// Make the one-time enrolment code for the console's first passkey (30 minutes) and put
    /// its hash into the Worker; prints the code once. Run by the owner, on the run's key.
    Enrol,
    /// Print the lending key's public half, for a borrower to pin as `[lender] key`.
    LendKey,
    /// Print the `[[trust]]` row another platform pins for this space's trust key: the issuer
    /// is the console name's origin. With `--aliases`, the row also lists the space's other
    /// console names as `aliases`, which a peer pins before the console name moves to one.
    TrustKey(TrustKeyArgs),
    /// Print what the space's console answers now: the runtime version and route table of the
    /// Worker that answers (against .pigeon/host.toml and the record), and the newest
    /// proposals with their outcomes. Read with the proposer key.
    Status(Args),
    /// Proposer keys issued from an approver's console on another platform.
    #[command(subcommand)]
    ProposerKey(ProposerKeyCommand),
    /// Worker secrets a capability's selection names (`${NAME}`), entered with the owner's
    /// passkey.
    #[command(subcommand)]
    Secret(SecretCommand),
    /// Print this build's release.json: the runtime's version and the capabilities its Worker
    /// runs inline, at their versions (plan.md D1). Written into each release folder.
    ReleaseJson,
    /// Hydrates the space from a bucket (`buckets.hydrate`). Two kinds, kept apart:
    /// `pigeon hydrate start` and `restart <run>` PROPOSE a hosted run, which the space's
    /// Worker runs once its approver approves it with the passkey (nothing runs here; only the
    /// proposer key is needed). `pigeon hydrate <folder | s3://bucket/prefix>`, `--resume
    /// <run>`, `status [<run>]` and `stop <run>` RUN a hydrate on this machine (a folder
    /// named `start`, `restart`, `status` or `stop` is given as `./start`); Ctrl-C stops it
    /// after the object in hand. Keys for a run here only from the environment:
    /// PIGEON_R2_KEY_ID and PIGEON_R2_SECRET for the content bucket (the data bucket, unless
    /// [buckets] content names one), PIGEON_SOURCE_KEY_ID and PIGEON_SOURCE_SECRET for a
    /// bucket source.
    Hydrate(Box<import::command::ImportArgs>),
    /// Copies a bucket into a new temporary R2 bucket of the space with Cloudflare's Super
    /// Slurper (`buckets.import`, plan.md S4), run by the space's executor once its approver
    /// approves the start with the passkey; through the console with the proposer key. A
    /// folder or an s3:// path is `pigeon hydrate`'s.
    #[command(subcommand)]
    Import(copy::CopyCommand),
    /// Copies one of the space's bound buckets into the Backblaze B2 bucket the record's
    /// `buckets.export` selection names, adding only, run by the space's `Importer` object
    /// once its approver approves the start with the passkey (a dry run too); through the
    /// console with the proposer key.
    #[command(subcommand)]
    Export(export::ExportCommand),
    /// Makes lighter, checked copies of the space's videos, sounds and pictures
    /// (`media.transcode`), run in containers by the space's `Transcoder` objects once its
    /// approver approves the start with the passkey (a dry run too); through the console with
    /// the proposer key. No source is changed or deleted.
    #[command(subcommand)]
    Transcode(transcode::TranscodeCommand),
    /// The space's own iOS app: its signing identity and its releases to TestFlight, each
    /// approved with the passkey.
    #[command(subcommand)]
    App(app::AppCommand),
    /// Removes the space's file blobs from its bucket once their bytes are proven in a
    /// locked Backblaze B2 copy (`buckets.dehydrate`), a mode at a time (inventory, verify,
    /// lock, tombstone, purge, restore), run by the space's `Importer` object once its
    /// approver approves the start and its mode's write; through the console with the
    /// proposer key. Mail's blobs are never removed.
    #[command(subcommand)]
    Dehydrate(dehydrate::DehydrateCommand),
    /// Reads of the space's bound buckets under a read grant (`buckets.read`, plan.md Q):
    /// grant, ls, head, zip, read, grants and revoke through the console with the proposer
    /// key; diff and zips page through those reads here. Nothing writes a bucket.
    #[command(subcommand)]
    Bucket(bucket::BucketCommand),
    /// A space's git host in Artifacts (plan.md A2): git tokens, a clone with the work fork
    /// as `work`, and git's credential helper. Sent with the proposer key, as `propose`.
    #[command(subcommand)]
    Git(git::GitCommand),
    /// Land BRANCH of the work fork on the canonical repository's main by fast-forward (plan.md
    /// A5); `behind` (an error) names main's tip to rebase on. Sent with the proposer key.
    Land {
        branch: String,
        /// Where the console answers (default: https://<the lent name>).
        #[arg(long)]
        origin: Option<String>,
    },
}

#[derive(Subcommand)]
enum ProposerKeyCommand {
    /// Make a proposer key and print it once, with the request an approver's console takes
    /// (only the key's hash). Nothing is sent: the key works once an approver issues it.
    New {
        /// What the key is for, as the consoles list it (at most 60 characters).
        #[arg(long, default_value = "")]
        label: String,
    },
}

#[derive(Subcommand)]
enum SecretCommand {
    /// Set the Worker secret <SLOT> (a `${SLOT}` <CAPABILITY>'s selection names) to the value
    /// on stdin, never an argument: its hash is proposed with the proposer key, the owner
    /// approves it with the passkey in the console (Settings, Secrets; for a headless space, an
    /// approver on their console, Settings, Trusted spaces), then the value is sent once and
    /// set. It is never shown or kept.
    Set {
        capability: String,
        slot: String,
        #[command(flatten)]
        args: Args,
    },
}

#[derive(clap::Args, Clone)]
struct TrustKeyArgs {
    #[command(flatten)]
    args: Args,
    /// List the space's other console names in the row, as `aliases` (plan.md L4).
    #[arg(long)]
    aliases: bool,
}

#[derive(clap::Args, Clone)]
struct Args {
    /// A directory holding the Worker bundle (index.js, index_bg.wasm) instead of the release.
    #[arg(long, env = "PIGEON_BUNDLE")]
    bundle: Option<PathBuf>,
    /// Upload a bundle that is not the one .pigeon/host.toml pins.
    #[arg(long)]
    unpinned: bool,
    /// Where the console answers (default: https://<the lent name>).
    #[arg(long)]
    origin: Option<String>,
    /// Read the account with the run's key even for a space with a console.
    #[arg(long)]
    direct: bool,
    /// Where `plan` writes the plan.
    #[arg(long, default_value = "plan.json")]
    out: PathBuf,
}

fn find_root(given: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(r) = given {
        return Ok(r);
    }
    let mut dir = std::env::current_dir()?;
    loop {
        if dir.join(".pigeon/space.toml").exists() {
            return Ok(dir);
        }
        if !dir.pop() {
            bail!("no .pigeon/space.toml here or above: pass --root");
        }
    }
}

/// What the runtime carries: `site` and `email.receive` inline in the space's Worker, and
/// `buckets.hydrate`, run by the space's `Importer` Durable Object (and by `pigeon hydrate`),
/// `buckets.import`, run by its executor (`pigeon import`), and `buckets.export`, run by its
/// `Importer` (`pigeon export`), and `media.transcode`, by its `Transcoder` objects (`pigeon
/// transcode`).
pub fn offer() -> Offer {
    pigeon_spaces_host::offer(vec![
        pigeon_site::declaration(),
        pigeon_email_receive::declaration(),
        pigeon_buckets_hydrate::declaration(),
        pigeon_buckets_import::declaration(),
        pigeon_buckets_export::declaration(),
        pigeon_buckets_dehydrate::declaration(),
        pigeon_content_dehydrate::declaration(),
        pigeon_media_transcode::declaration(),
        pigeon_apps_publish::declaration(),
    ])
}

/// What this build's Worker carries, as a release folder's `release.json` says it.
pub fn release() -> Release {
    Release {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        inline: offer()
            .entries
            .iter()
            .filter(|e| {
                e.placements
                    .allowed
                    .contains(&pigeon_kit::declare::Placement::Inline)
            })
            .map(|e| {
                (
                    e.declaration.name.clone(),
                    e.declaration.version.to_string(),
                )
            })
            .collect(),
    }
}

fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

struct Repo {
    root: PathBuf,
    record_text: String,
    settings_text: String,
    space: Space,
}

fn load(root: &Path) -> Result<Repo> {
    let record_text =
        std::fs::read_to_string(root.join(".pigeon/space.toml")).context(".pigeon/space.toml")?;
    let settings_text = std::fs::read_to_string(root.join(PATH)).context(PATH)?;
    let space = Space::load(&record_text, &settings_text, &offer(), &env_var)
        .map_err(|p| anyhow!("the record and its settings do not hold:\n{p}"))?;
    Ok(Repo {
        root: root.to_path_buf(),
        record_text,
        settings_text,
        space,
    })
}

fn settings(r: &Repo) -> &HostSettings {
    &r.space.settings
}

fn build_site(r: &Repo) -> Result<Option<site::Built>> {
    let Some(site) = r.space.site() else {
        return Ok(None);
    };
    let table = r.space.routes().map_err(|p| anyhow!("{p}"))?;
    let commit = site_commit(&r.root)?;
    let built = site::build(
        &r.root,
        &table,
        &site.name,
        &settings(r).static_cache,
        &commit,
    )?;
    // On a console host the site shares the console's origin: each outside origin its pages
    // load must be one `console_host_scripts` names (plan.md Z).
    let origins: Vec<&str> = built.origins.iter().map(String::as_str).collect();
    let problems =
        pigeon_spaces_host::console_host_csp_problems(&r.space.record, settings(r), &origins);
    if problems.has_errors() {
        bail!("the site's outside scripts on the console's host:\n{problems}");
    }
    Ok(Some(built))
}

/// The commit that last changed the site's files (`SITE_COMMIT` when set), short; `local`
/// outside git. It seeds what the pages draw, so a build must find the same one in every
/// clone: a shallow clone whose history ends before that commit names its oldest commit
/// instead (it seems to add every file), and is refused.
fn site_commit(root: &Path) -> Result<String> {
    if let Some(c) = env_var("SITE_COMMIT") {
        return Ok(c.trim().to_owned());
    }
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .filter(|c| !c.is_empty())
    };
    let Some(found) = git(&[
        "log",
        "-1",
        "--format=%h %H",
        "--",
        ".pigeon/site.toml",
        "content",
        "static",
    ]) else {
        return Ok("local".into());
    };
    let (short, full) = found.split_once(' ').unwrap_or((&found, &found));
    let shallow = git(&["rev-parse", "--git-path", "shallow"])
        .map(|p| root.join(p))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    shallow_check(short, full, &shallow)
}

/// `short` as the site's commit, unless `full` is where a shallow clone's history ends (a line
/// of its `shallow` file): then the commit that last changed the site is not in the clone.
fn shallow_check(short: &str, full: &str, shallow: &str) -> Result<String> {
    if shallow.lines().any(|l| l.trim() == full) {
        bail!(
            "this clone is shallow and its history ends at {short}, which may not be the commit \
             that last changed the site: that commit seeds what the pages draw, so a build here \
             would differ from one in a full clone and publish pages that did not change. \
             Fetch the history (`git fetch --unshallow`), or set SITE_COMMIT to that commit"
        );
    }
    Ok(short.to_owned())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

fn today() -> Day {
    Env {
        now_ms: now_ms(),
        entropy: [0; 32],
    }
    .day_utc()
}

fn os_seed() -> std::result::Result<[u8; 32], String> {
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).map_err(|e| format!("randomness: {e}"))?;
    Ok(seed)
}

/// The bundle's files: from `--bundle`, else the release `.pigeon/host.toml` names. Checked
/// against the pinned digest unless `unpinned`.
async fn bundle_files(r: &Repo, args: &Args) -> Result<Vec<(String, Vec<u8>)>> {
    let mut files = Vec::new();
    for (name, _) in BUNDLE_FILES {
        let bytes = match &args.bundle {
            Some(dir) => {
                let p = dir.join(name);
                std::fs::read(&p).with_context(|| format!("reading {}", p.display()))?
            }
            None => {
                let v = &settings(r).runtime;
                http::download(&format!("{RELEASES}/{v}/{name}")).await?
            }
        };
        files.push(((*name).to_owned(), bytes));
    }
    // A release from D1 on carries release.json too, under the same pin.
    let name = RELEASE_FILE.0;
    let release = match &args.bundle {
        Some(dir) => std::fs::read(dir.join(name)).ok(),
        None => {
            let v = &settings(r).runtime;
            http::download_if_there(&format!("{RELEASES}/{v}/{name}")).await?
        }
    };
    if let Some(bytes) = release {
        files.push((name.to_owned(), bytes));
    }
    let pin = &settings(r).bundle;
    let made = bundle_digest(files.iter().map(|(n, b)| (n.as_str(), b.as_slice())), &[]);
    if made != *pin {
        if !args.unpinned {
            bail!(
                "the bundle is {made}, not the {pin} that {PATH} pins for runtime {}: pin it, or \
                 pass --unpinned",
                settings(r).runtime
            );
        }
        eprintln!("note: uploading bundle {made}, not the pinned {pin}");
    }
    Ok(files)
}

/// A proposal's inputs from the repository, their bytes kept in `staged`, and the space as the
/// Worker plans it: with the inline versions the bundle's `release.json` names (plan.md D1),
/// as the Worker's `offer_for` does, else this build's.
struct Built {
    inputs: Inputs,
    staged: Memory,
    forward_to: Option<String>,
    notes: Vec<String>,
    space: Space,
    offer: Offer,
}

/// The offer a bundle's files plan with: this build's, its inline versions those the bundle's
/// `release.json` names when it holds one (`spaces.host::offer_as`, as the Worker plans).
fn offer_of(files: &[(String, Vec<u8>)]) -> Result<Offer> {
    let Some((_, bytes)) = files.iter().find(|(n, _)| n == RELEASE_FILE.0) else {
        return Ok(offer());
    };
    let release = Release::parse(bytes).map_err(|p| anyhow!("{p}"))?;
    pigeon_spaces_host::offer_as(&offer(), &release.inline).map_err(|p| {
        anyhow!(
            "the bundle's {} names what this pigeon does not run inline:\n{p}",
            RELEASE_FILE.0
        )
    })
}

async fn built(r: &Repo, args: &Args) -> Result<Built> {
    let mut staged = Memory::default();
    let mut notes = Vec::new();
    let site = match build_site(r)? {
        Some(b) => {
            b.add_to(&mut staged);
            notes.extend(b.notes.iter().map(|n| n.to_string()));
            Some(b.manifest)
        }
        None => None,
    };
    let forward_to = env_var("FORWARD_TO");
    let files = bundle_files(r, args).await?;
    let offer = offer_of(&files)?;
    let space = if offer == r.space.offer {
        r.space.clone()
    } else {
        Space::load(&r.record_text, &r.settings_text, &offer, &env_var)
            .map_err(|p| anyhow!("the record and its settings do not hold:\n{p}"))?
    };
    let texts = space_texts(forward_to.as_deref(), &r.record_text, &r.settings_text);
    check_split(&settings(r).runtime, &texts).map_err(|p| anyhow!("{p}"))?;
    let digest = bundle_digest(
        files.iter().map(|(n, b)| (n.as_str(), b.as_slice())),
        &texts,
    );
    let modules = files
        .into_iter()
        .map(|(name, bytes)| ModuleRef {
            content_type: content_type(&name).unwrap_or("text/plain").to_owned(),
            name,
            sha256: staged.keep(bytes),
        })
        .collect();
    Ok(Built {
        inputs: Inputs {
            record: r.record_text.clone(),
            host: r.settings_text.clone(),
            site,
            bundle: Some(BundleRef {
                digest: Some(digest),
                modules,
            }),
        },
        staged,
        forward_to,
        notes,
        space,
        offer,
    })
}

fn plan_with(b: &Built, read: &Read, notes: Vec<String>) -> Result<HostPlan> {
    let mut all = b.notes.clone();
    all.extend(notes);
    b.space
        .plan(
            read,
            b.inputs.site.as_ref(),
            b.inputs.bundle.as_ref().and_then(|x| x.digest.clone()),
            today(),
            all,
        )
        .map_err(|p| anyhow!("{p}"))
}

fn print_plan(p: &HostPlan) {
    println!(
        "space {} · stage {}",
        p.space,
        p.stage.map_or("all", Stage::as_str)
    );
    for (s, line) in p.steps.iter().zip(&p.lines) {
        println!("  [{}] {line}", s.kind());
    }
    for n in &p.notes {
        println!("  note: {n}");
    }
    println!(
        "{} change(s){}",
        p.changes().count(),
        if p.stopped {
            "; STOPPED: nothing can be applied"
        } else {
            ""
        }
    );
    println!(
        "approval bundle {} ({} subject(s))",
        p.approval.bundle,
        p.approval.subjects.len()
    );
    println!("digest {}", p.digest);
}

/// The account through the API on the run's key.
struct Direct {
    account: String,
    token: String,
    api: Api,
}

fn direct(r: &Repo) -> Result<Direct> {
    let account = r
        .space
        .account_id(env_var("CLOUDFLARE_ACCOUNT_ID").as_deref())
        .map_err(|p| anyhow!("{p}"))?;
    Ok(Direct {
        account,
        token: env_var("CLOUDFLARE_API_TOKEN").unwrap_or_else(|| PROXY_KEY.into()),
        api: Api::new()?,
    })
}

/// Reads the account with the run's key, and plans.
async fn plan_direct(
    r: &Repo,
    b: &Built,
    d: &Direct,
) -> Result<(HostPlan, pigeon_cloud_cloudflare::machine::read::Got)> {
    let objects = ApiObjects {
        account: d.account.clone(),
        http: &d.api,
        token: d.token.clone(),
    };
    let mut runner = Runner {
        account: d.account.clone(),
        http: &d.api,
        objects: &objects,
        staged: &b.staged,
        keys: Keys::new(Some(d.token.clone()), None),
        seed: None,
    };
    let ended = runner
        .run(ReadAccount {
            account: d.account.clone(),
            record: r.space.record.clone(),
            settings: r.space.settings.clone(),
            worker: r.space.worker(),
            key: Key::Run,
        })
        .await;
    let got = ended.result.map_err(|p| {
        let text = p.to_string();
        if text.contains("HTTP 401") || text.contains("HTTP 403") {
            anyhow!(
                "the key was refused reading the account (CLOUDFLARE_API_TOKEN, or the \
                 session's proxy): {text}"
            )
        } else {
            anyhow!("reading the account:\n{text}")
        }
    })?;
    if r.space.stage() == Some(Stage::Mail)
        && r.space
            .record
            .zones
            .iter()
            .any(|z| !got.read.account.routing.iter().any(|x| x.zone == z.name))
    {
        bail!("the mail stage needs Email Routing's settings, which the key cannot read");
    }
    let plan = plan_with(b, &got.read, got.notes.clone())?;
    Ok((plan, got))
}

fn console(r: &Repo, args: &Args) -> Result<Console> {
    console_at(r, args.origin.as_deref())
}

/// `r`'s console at `origin`, or on the space's name.
fn console_at(r: &Repo, origin: Option<&str>) -> Result<Console> {
    let origin = match (origin, console_name(r)) {
        (Some(o), _) => o.to_owned(),
        (None, Some(name)) => format!("https://{name}"),
        (None, None) => bail!("the space has no name to reach its console on: pass --origin"),
    };
    Console::new(&origin)
}

/// The name a space's console is on: a borrower's lent name, a lender's primary zone (the
/// Worker's own, `runtime/worker` `space.rs`).
fn console_name(r: &Repo) -> Option<String> {
    r.space.console_name()
}

/// The `[[trust]]` row another platform's home record holds for this space: the platform is
/// its console name, the issuer that name's origin, each of `aliases` (other console names)
/// an alias's origin, and the key's id follows from the key.
fn trust_row(platform: &str, owner: &str, public: &str, aliases: &[String]) -> String {
    let kid = pigeon_spaces::trust::key_id(public);
    let aliases = if aliases.is_empty() {
        String::new()
    } else {
        let list: Vec<String> = aliases.iter().map(|a| format!("\"https://{a}\"")).collect();
        format!("aliases = [{}]\n", list.join(", "))
    };
    format!(
        "[[trust]]\nplatform = \"{platform}\"\nowner = \"{owner}\"\nissuer = \
         \"https://{platform}\"\n{aliases}keys = [{{ kid = \"{kid}\", public = \"{public}\" }}]\n"
    )
}

/// The space's console names other than the console name: what a peer pins as `aliases`.
fn other_console_names(r: &Repo) -> Vec<String> {
    r.space.console_names().into_iter().skip(1).collect()
}

/// A new proposer key from `seed`, as the console makes one (`PROPOSER_PREFIXES`' first and
/// the seed, base64url), and the request for it to `space@platform`.
fn proposer_request(
    seed: &[u8; 32],
    space: &str,
    platform: &str,
    label: &str,
) -> Result<(String, ProposerRequest)> {
    let key = format!("{}{}", PROPOSER_PREFIXES[0], b64url(seed));
    let request = ProposerRequest::new(space, platform, &host::hash(&key), label)
        .map_err(|p| anyhow!("{p}"))?;
    Ok((key, request))
}

/// What `proposer-key new` prints: the key once, then the request and what to do with it.
fn proposer_text(key: &str, r: &ProposerRequest) -> String {
    format!(
        "proposer key (shown once; keep it as {PROPOSE_KEY_ENV}):\n{key}\n\n\
         request:\n{}\n\n\
         Paste the request into the console of one of {space}'s approvers, under {space}@{platform}, \
         and confirm it with that owner's passkey. Only the key's hash is in it; the key works \
         once it is issued, for {days} days.\n",
        r.text(),
        space = r.space,
        platform = r.platform,
        days = host::PROPOSER_TTL_MS / 86_400_000,
    )
}

/// Who a write proposed to `r`'s console waits for: the owner's passkey at their page, or a
/// headless space's approvers' on their own consoles (F1).
fn waits_for(r: &Repo, c: &Console) -> String {
    let s = settings(r);
    if s.headless() {
        format!(
            "the passkey of {} on their own console",
            s.approvers.join(" or ")
        )
    } else {
        format!(
            "the owner's passkey at {}{}",
            c.origin(),
            r.space.console_page()
        )
    }
}

/// Asks at the terminal whether to propose (`question`); `yes`, or no terminal to ask at (an
/// agent's run), proposes without asking: it is only a proposal, which the approver decides.
fn confirm_proposal(yes: bool, question: &str) -> Result<()> {
    use std::io::IsTerminal as _;
    if !yes && !std::io::stdin().is_terminal() {
        println!("{question} yes (no terminal to ask at)");
        return Ok(());
    }
    confirm(yes, question)
}

/// The Worker answering `c`, refused unless its console takes `feature`.
async fn worker_with(c: &Console, feature: &str, what: &str) -> Result<Live> {
    let live = live_worker(c).await?;
    if !live.has(feature) {
        bail!(
            "Worker {} does not take {what}: propose runtime {PIGEON} or later first",
            live.version
        );
    }
    Ok(live)
}

/// `hydrate start` (plan.md I2): the console's start form from the selection and `a`, its job
/// made and checked here as the console makes and checks it, printed, then proposed with the
/// proposer key as `buckets.hydrate.start`; the card and who approves it printed.
async fn hosted_start(root: &Path, a: &import::command::HostedStartArgs) -> Result<()> {
    let r = load(root)?;
    if !settings(&r).runs_executor() {
        bail!("{PATH} names no console: a hosted run is proposed to a space's console");
    }
    let selection = r
        .space
        .record
        .selection(pigeon_buckets_hydrate::NAME)
        .ok_or_else(|| {
            anyhow!(
                "the record selects no buckets.hydrate: its source is named in \
                 [capabilities.\"buckets.hydrate\"] options, changed by proposing the record"
            )
        })?;
    let form = import::command::hosted_form(&selection.options, a);
    let account = r
        .space
        .account_id(env_var("CLOUDFLARE_ACCOUNT_ID").as_deref())
        .map_err(|p| anyhow!("the account to write in: {p}"))?;
    let env = Env::new(now_ms(), os_seed().map_err(|e| anyhow!(e))?);
    let file = match &a.keys_file {
        Some(p) => Some(
            std::fs::read_to_string(p).with_context(|| format!("the keys file {}", p.display()))?,
        ),
        None => None,
    };
    let keys = import::command::named_keys(a, file.as_deref());
    let starts = import::command::hosted_starts(
        &form,
        a,
        &keys,
        &r.space.record.id,
        &account,
        settings(&r),
        &env,
    )
    .map_err(|e| anyhow!("the start does not hold: {e}"))?;
    for (job, answer, _) in &starts {
        print!("{}", import::command::hosted_check_text(job, answer));
    }
    let c = console_at(&r, a.origin.as_deref())?;
    let needs = if keys.is_empty() && !a.missing {
        (FEATURE_WRITES, "a capability write as a proposal")
    } else {
        (
            FEATURE_HYDRATE_RETRY,
            "named keys looked for first and missing scans",
        )
    };
    worker_with(&c, needs.0, needs.1).await?;
    let question = match starts.as_slice() {
        [(job, _, _)] => format!("propose run {} for its approval?", job.run),
        many => format!("propose {} runs for their approval?", many.len()),
    };
    confirm_proposal(a.yes, &question)?;
    let reason = if form.reason.trim().is_empty() {
        "import a bucket".to_owned()
    } else {
        form.reason.clone()
    };
    for (_, _, subject) in starts {
        let (status, answer) = c
            .post_any(
                WRITE_PATH,
                &WriteSubmission {
                    subject,
                    reason: reason.clone(),
                    also: Vec::new(),
                },
            )
            .await?;
        if !(200..300).contains(&status) {
            bail!(
                "the console refused it (HTTP {status}): {}",
                answer["error"].as_str().unwrap_or("no reason given")
            );
        }
        print!("{}", write_proposed_text(&answer, &waits_for(&r, &c)));
    }
    Ok(())
}

/// What `hydrate failures` prints of the console's answer: how many, whether every one, then
/// a row a key (its size and problem).
fn failures_text(f: &pigeon_web_console::host::imports::Failures) -> String {
    let mut out = format!(
        "run {}: {} failure{} counted, {} key{} listed{}\n",
        f.run,
        f.counted,
        if f.counted == 1 { "" } else { "s" },
        f.listed,
        if f.listed == 1 { "" } else { "s" },
        if f.complete {
            ""
        } else {
            " (not every one: the run kept only the first in its report, or has not ended)"
        }
    );
    for x in &f.failures {
        out.push_str(&format!(
            "  {}  {}  {}\n",
            x.key,
            pigeon_web_console::host::imports::bytes(x.size),
            x.problem
        ));
    }
    out
}

/// `hydrate failures <run>` (0.22.1): the run's failed keys, read with the proposer key;
/// printed, or written one a line to `out`.
async fn hosted_failures(
    root: &Path,
    run: &str,
    out: Option<&Path>,
    origin: Option<&str>,
) -> Result<()> {
    use pigeon_web_console::host::imports::{Failures, RUN_FAILURES, RunAsk};
    let r = load(root)?;
    let c = console_at(&r, origin)?;
    worker_with(&c, FEATURE_HYDRATE_RETRY, "a run's failures").await?;
    let (status, answer) = c
        .post_any(
            RUN_FAILURES,
            &RunAsk {
                run: run.to_owned(),
            },
        )
        .await?;
    if !(200..300).contains(&status) {
        bail!(
            "the console refused it (HTTP {status}): {}",
            answer["error"].as_str().unwrap_or("no reason given")
        );
    }
    let f: Failures = serde_json::from_value(answer).context("the console's failures")?;
    match out {
        Some(p) => {
            let text: String = f.failures.iter().map(|x| format!("{}\n", x.key)).collect();
            std::fs::write(p, text).with_context(|| format!("{}", p.display()))?;
            println!(
                "{} key{} of run {} written to {}{}",
                f.listed,
                if f.listed == 1 { "" } else { "s" },
                f.run,
                p.display(),
                if f.complete {
                    ""
                } else {
                    " (not every failure: only those the run listed)"
                }
            );
        }
        None => print!("{}", failures_text(&f)),
    }
    Ok(())
}

/// `hydrate retry <run>` (0.22.1): runs of exactly the run's failed keys (a missing scan's:
/// its missing keys) proposed with the proposer key, each printed.
async fn hosted_retry(
    root: &Path,
    ask: &pigeon_web_console::host::imports::RetryAsk,
    yes: bool,
    origin: Option<&str>,
) -> Result<()> {
    use pigeon_web_console::host::imports::{Failures, RUN_FAILURES, RUN_RETRY, RunAsk};
    let r = load(root)?;
    let c = console_at(&r, origin)?;
    worker_with(&c, FEATURE_HYDRATE_RETRY, "a run's retry").await?;
    let (status, answer) = c
        .post_any(
            RUN_FAILURES,
            &RunAsk {
                run: ask.run.clone(),
            },
        )
        .await?;
    if (200..300).contains(&status)
        && let Ok(f) = serde_json::from_value::<Failures>(answer)
        && !f.complete
    {
        println!(
            "warning: run {} counted {} failures and listed {} keys: only those listed are \
             retried",
            f.run, f.counted, f.listed
        );
    }
    confirm_proposal(
        yes,
        &format!(
            "propose runs reading run {}'s failed (or missing) keys again?",
            ask.run
        ),
    )?;
    // One part a request (0.22.2): the first as asked, then each after it. A Worker before
    // 0.22.2 proposes every part at once and answers no `parts`.
    let waits = waits_for(&r, &c);
    let mut ask = ask.clone();
    loop {
        let part = ask.part.unwrap_or(1);
        let (status, answer) = c.post_any(RUN_RETRY, &ask).await.map_err(|e| {
            anyhow!("{e}\npart {part} was not proposed: propose the rest with --from-part {part}")
        })?;
        if !(200..300).contains(&status) {
            bail!(
                "the console refused part {part} (HTTP {status}): {}\npropose the rest with \
                 --from-part {part}",
                answer["error"].as_str().unwrap_or("no reason given")
            );
        }
        print!("{}", retry_text(&answer, &waits));
        let parts = answer["parts"].as_u64().unwrap_or(1) as u32;
        if part >= parts {
            return Ok(());
        }
        ask.part = Some(part + 1);
    }
}

/// What `hydrate retry` prints of the console's answer: the keys, then each proposal.
fn retry_text(answer: &Value, waits_for: &str) -> String {
    let what = if answer["missing"] == true {
        "missing"
    } else {
        "failed"
    };
    let parts = answer["parts"].as_u64().unwrap_or(1);
    let mut out = format!(
        "{} {what} key{} of run {}{} proposed again{}\n",
        answer["keys"].as_u64().unwrap_or_default(),
        if answer["keys"] == 1 { "" } else { "s" },
        answer["run"].as_str().unwrap_or("?"),
        if parts > 1 {
            format!(", part {} of {parts}", answer["part"].as_u64().unwrap_or(1))
        } else {
            String::new()
        },
        if answer["complete"] == false {
            " (only those the run listed)"
        } else {
            ""
        }
    );
    for p in answer["proposals"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "run {} reads {} keys:\n",
            p["run"].as_str().unwrap_or("?"),
            p["keys"].as_u64().unwrap_or_default()
        ));
        out.push_str(&write_proposed_text(p, waits_for));
    }
    out
}

/// `hydrate restart <run>` (plan.md I2): the run's continuation from its checkpoint proposed
/// with the proposer key, as the console's Restart proposes it (the Worker reads the run's job
/// and checkpoint, which only it holds); the card and who approves it printed.
async fn hosted_restart(root: &Path, run: &str, origin: Option<&str>) -> Result<()> {
    use pigeon_web_console::host::imports::{RUN_RESTART, RunAsk};
    let r = load(root)?;
    if !settings(&r).runs_executor() {
        bail!("{PATH} names no console: a hosted run is proposed to a space's console");
    }
    let c = console_at(&r, origin)?;
    worker_with(&c, FEATURE_RESTART, "a proposer's restart").await?;
    let (status, answer) = c
        .post_any(
            RUN_RESTART,
            &RunAsk {
                run: run.to_owned(),
            },
        )
        .await?;
    if !(200..300).contains(&status) {
        bail!(
            "the console refused it (HTTP {status}): {}",
            answer["error"].as_str().unwrap_or("no reason given")
        );
    }
    println!(
        "run {run} continues as run {} from its checkpoint",
        answer["run"].as_str().unwrap_or("?")
    );
    print!("{}", write_proposed_text(&answer, &waits_for(&r, &c)));
    Ok(())
}

/// The proposal of `capability`'s write `write` in `space`, its change the JSON `change`.
fn write_submission(
    space: &str,
    capability: &str,
    write: &str,
    change: &str,
    reason: &str,
) -> Result<WriteSubmission> {
    let to = pigeon_kit::address::Address::new(space, capability, write);
    let problems = to.problems();
    if !problems.is_empty() {
        bail!("{to}: {problems}");
    }
    let change: Value = serde_json::from_str(change).context("the change is not JSON")?;
    Ok(WriteSubmission {
        subject: pigeon_kit::change::Subject::new(to, change),
        reason: reason.to_owned(),
        also: Vec::new(),
    })
}

/// What `propose-write` prints of the console's answer: the proposal, what it waits for (the
/// owner's passkey at their page, or a headless space's approver's), then its card's lines.
fn write_proposed_text(answer: &Value, waits_for: &str) -> String {
    let s = |v: &Value| v.as_str().unwrap_or("?").to_owned();
    let mut out = format!(
        "proposal {} ({}, {}) waits for {waits_for} until {} ms\n",
        s(&answer["id"]),
        s(&answer["write"]),
        s(&answer["digest"]),
        answer["expires_ms"].as_i64().unwrap_or_default(),
    );
    for l in answer["lines"].as_array().into_iter().flatten() {
        out.push_str(&format!("  {}\n", s(l)));
    }
    out
}

/// What `approve-delegated` prints: who approved it, under which grant, and when it runs.
fn delegated_text(answer: &Value, now_ms: i64) -> String {
    let s = |v: &Value| v.as_str().unwrap_or("?").to_owned();
    let until = answer["held_until_ms"].as_i64().unwrap_or(now_ms);
    format!(
        "proposal {} approved for the owner by {} under grant {}: held, it runs in {} min \
         unless the owner stops it\n",
        s(&answer["id"]),
        s(&answer["by"]),
        s(&answer["grant"]),
        minutes_left(until, now_ms)
    )
}

/// Whole minutes from `now_ms` to `until_ms`, rounded up; none once past.
fn minutes_left(until_ms: i64, now_ms: i64) -> i64 {
    (until_ms - now_ms + 59_999).max(0) / 60_000
}

/// How many of a scan's top-level prefixes `pigeon status` lists, largest first.
const SCAN_PREFIXES_SHOWN: usize = 10;

/// The console's status in words: the Worker against what the repository pins, then one
/// line per proposal, newest first, with how its run ended.
/// The status's first line: the console reached, and the console name when it was reached
/// on another (`--origin`).
fn console_line(origin: &str, name: Option<&str>) -> String {
    let origin = origin.trim_end_matches('/');
    match name {
        Some(n) if origin != format!("https://{n}") => {
            format!("console at {origin} (the console name is {n})\n")
        }
        _ => format!("console at {origin}\n"),
    }
}

fn status_text(st: &Value, want_runtime: &str, want_routes: &str, now_ms: i64) -> String {
    let s = |v: &Value| v.as_str().unwrap_or("?").to_owned();
    let mark = |live: &str, want: &str| {
        if live == want {
            "as pinned".to_owned()
        } else {
            format!("the repository has {want}")
        }
    };
    let worker = s(&st["worker"]);
    let routes = s(&st["routes"]);
    let mut out = format!(
        "space {} answers: runtime {worker} ({}), routes {routes} ({})\n",
        s(&st["space"]),
        mark(&worker, want_runtime),
        mark(&routes, want_routes),
    );
    match st["read_at_ms"].as_i64() {
        Some(at) => out.push_str(&format!(
            "the account was read {} s ago\n",
            (now_ms - at).max(0) / 1000
        )),
        None => out.push_str("the account has not been read yet\n"),
    }
    if let (Some(at), Some(reason)) = (
        st["read_failed"]["at_ms"].as_i64(),
        st["read_failed"]["reason"].as_str(),
    ) {
        out.push_str(&format!(
            "the last read failed {} s ago: {}\n",
            (now_ms - at).max(0) / 1000,
            reason.trim()
        ));
    }
    // A zone lender (plan.md L4): the registry's delegations, then each lease's last message.
    if let Some(d) = st.get("delegations").filter(|d| d.is_object()) {
        let n = d["in_force"].as_u64().unwrap_or_default();
        match d["fetched_ms"].as_i64() {
            Some(at) => out.push_str(&format!(
                "delegations: {n} in force, fetched {} min ago\n",
                (now_ms - at).max(0) / 60_000
            )),
            None => {
                out.push_str("delegations: not fetched yet: nothing the registry names is served\n")
            }
        }
        if let Some(e) = d["error"].as_str() {
            out.push_str(&format!("  the last fetch kept the set before: {e}\n"));
        }
    }
    for l in st["leases"].as_array().into_iter().flatten() {
        let uses: Vec<&str> = l["for"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let last = match l["last_mail_ms"].as_i64() {
            Some(at) => format!("last message {} min ago", (now_ms - at).max(0) / 60_000),
            None => "no message yet".to_owned(),
        };
        out.push_str(&format!(
            "lease {} to {} ({}): {last}\n",
            s(&l["host"]),
            s(&l["to"]),
            if uses.is_empty() {
                "nothing".to_owned()
            } else {
                uses.join(", ")
            }
        ));
    }
    for x in st["secrets"]["slots"].as_array().into_iter().flatten() {
        let state = match x["set_ms"].as_i64() {
            Some(at) if x["set"] == true => format!(
                "set {} min ago by {}",
                (now_ms - at).max(0) / 60_000,
                s(&x["by"])
            ),
            _ => "not set".to_owned(),
        };
        out.push_str(&format!(
            "secret {} of {}: {state}\n",
            s(&x["slot"]),
            s(&x["capability"])
        ));
    }
    for w in st["secrets"]["waiting"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "secret {} of {} from the command line ({}): {}\n",
            s(&w["slot"]),
            s(&w["capability"]),
            s(&w["id"]),
            s(&w["word"])
        ));
    }
    // Import runs (plan.md B5), newest first: stopped from the console, with the session.
    for r in st["runs"].as_array().into_iter().flatten() {
        let p = &r["progress"];
        let progress = match (p["done"].as_u64(), p["total"].as_u64()) {
            (Some(done), Some(total)) => format!(" {done}/{total} {}", s(&p["unit"])),
            (Some(done), None) => format!(" {done} {}", s(&p["unit"])),
            _ => String::new(),
        };
        out.push_str(&format!(
            "import {} {}{progress}\n",
            s(&r["run"]),
            s(&r["status"])
        ));
        // Where its time goes (plan.md T0), in a line.
        if let Some(t) =
            pigeon_content_manifest::Timings::of(Some(&r["timings"])).filter(|t| !t.is_empty())
        {
            out.push_str(&format!(
                "  {}\n",
                pigeon_web_console::host::imports::timings_text(&t)
            ));
        }
        // A scan's figures, and a moving run's time left from the latest scan of its source
        // (plan.md V0).
        if let Some(sc) = r
            .get("scan")
            .and_then(|v| serde_json::from_value::<pigeon_content_manifest::Scan>(v.clone()).ok())
        {
            out.push_str(&format!(
                "  scan: {}\n",
                pigeon_web_console::host::imports::scan_text(&sc)
            ));
            let mut by: Vec<_> = sc.prefixes.iter().collect();
            by.sort_by(|a, b| b.1.bytes.cmp(&a.1.bytes).then(a.0.cmp(b.0)));
            for (p, c) in by.iter().take(SCAN_PREFIXES_SHOWN) {
                let name = if p.is_empty() {
                    "(directly under the prefix)"
                } else {
                    p.as_str()
                };
                out.push_str(&format!(
                    "    {name}: {} objects, {}\n",
                    c.objects,
                    pigeon_web_console::host::imports::bytes(c.bytes)
                ));
            }
            let rest = by.len().saturating_sub(SCAN_PREFIXES_SHOWN);
            if rest > 0 || sc.other.objects > 0 {
                out.push_str(&format!(
                    "    and {rest} more prefix(es){}; the console's run view lists them\n",
                    if sc.other.objects > 0 {
                        format!(", and {} objects past the prefixes kept", sc.other.objects)
                    } else {
                        String::new()
                    }
                ));
            }
        }
        if let Some(eta) = r["eta_s"].as_u64() {
            out.push_str(&format!(
                "  about {} left, from the latest scan of its source\n",
                pigeon_web_console::host::imports::duration(eta)
            ));
        }
        if let Some(e) = r["error"].as_str() {
            out.push_str(&format!("  {e}\n"));
        }
        // A sharded run (plan.md T4): its figures above are its shards' summed.
        for sh in r["shards"].as_array().into_iter().flatten() {
            let done = sh["progress"]["done"]
                .as_u64()
                .map(|d| format!(" {d} {}", s(&sh["progress"]["unit"])))
                .unwrap_or_default();
            out.push_str(&format!(
                "  shard {} {}{done}\n",
                s(&sh["run"]),
                s(&sh["status"])
            ));
        }
    }
    for g in st["grants"].as_array().into_iter().flatten() {
        let state = if g["revoked_ms"].is_i64() {
            "revoked".to_owned()
        } else if g["stands"] == true {
            format!(
                "{} use(s) left, {} min left",
                g["uses_left"].as_i64().unwrap_or_default(),
                minutes_left(g["expires_ms"].as_i64().unwrap_or_default(), now_ms)
            )
        } else {
            "expired".to_owned()
        };
        out.push_str(&format!(
            "grant {} for {}: {state}\n",
            s(&g["id"]),
            s(&g["delegate"])
        ));
    }
    out.push_str(&tree::importer_lines(st, now_ms));
    out.push_str(&tree::tree_lines(st, None, now_ms));
    let proposals = st["proposals"].as_array().cloned().unwrap_or_default();
    if proposals.is_empty() {
        out.push_str("no proposals\n");
    }
    for p in &proposals {
        let ago = (now_ms - p["created_ms"].as_i64().unwrap_or(now_ms)).max(0) / 60_000;
        out.push_str(&format!(
            "proposal {} ({} min ago, by {}): {}",
            s(&p["id"]),
            ago,
            host::proposer_words(&s(&p["by"]), p["by_label"].as_str()),
            s(&p["word"])
        ));
        if let Some(reason) = p["outcome"]["reason"].as_str() {
            out.push_str(&format!(": {reason}"));
        }
        out.push('\n');
        if let Some(write) = p["write"].as_str() {
            out.push_str(&format!("  write {write}\n"));
        }
        if let Some(until) = p["held"]["until_ms"].as_i64() {
            out.push_str(&format!(
                "  held: approved for the owner by {} under grant {}; runs in {} min unless \
                 stopped\n",
                s(&p["held"]["by"]),
                s(&p["held"]["grant"]),
                minutes_left(until, now_ms)
            ));
        }
        // What changes, then the unchanged lines as one count (the console's own fold).
        let lines = p["lines"].as_array().cloned().unwrap_or_default();
        let kinds = p["kinds"].as_array().cloned().unwrap_or_default();
        let mut unchanged = 0;
        for (i, l) in lines.iter().enumerate() {
            if kinds.get(i).and_then(Value::as_str) == Some("unchanged") {
                unchanged += 1;
            } else {
                out.push_str(&format!("  {}\n", s(l)));
            }
        }
        if unchanged > 0 {
            out.push_str(&format!("  unchanged: {unchanged} resource(s)\n"));
        }
    }
    out
}

/// The secret's value from stdin, never an argument: read whole, trimmed (as its hash is
/// taken), refused when empty.
fn secret_from_stdin() -> Result<String> {
    use std::io::{IsTerminal as _, Read as _};
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        eprintln!(
            "type the value, then Enter and Ctrl-D (it shows as you type: pipe it in instead)"
        );
    }
    let mut value = String::new();
    stdin
        .read_to_string(&mut value)
        .context("reading the value from stdin")?;
    let value = value.trim().to_owned();
    if value.is_empty() {
        bail!("no value on stdin");
    }
    Ok(value)
}

/// What `secret set` says while a headless space's secret waits: approved by one of its
/// approvers on their own console, where the card shows the hash's first characters to
/// compare with these.
fn headless_wait(
    capability: &str,
    slot: &str,
    id: &str,
    hash: &str,
    space: &str,
    approvers: &[String],
    minutes: i64,
) -> String {
    format!(
        "secret {slot} of {capability} ({id}) waits for an approver's passkey ({}): approve it on \
         their console, Settings › Secrets › {space}, within {minutes} min; its hash \
         begins {}",
        approvers.join(", "),
        hash.chars().take(12).collect::<String>()
    )
}

/// `secret set`: the hash proposed, the owner's approval waited for, the value sent once.
async fn set_secret(
    c: &Console,
    r: &Repo,
    capability: &str,
    slot: &str,
    value: String,
) -> Result<()> {
    let hash = pigeon_identity_passkeys::value_hash(&value);
    let (status, answer) = c
        .post_any(
            secrets::SECRET_PROPOSE,
            &secrets::SecretProposal {
                capability: capability.to_owned(),
                slot: slot.to_owned(),
                hash: hash.clone(),
            },
        )
        .await?;
    if !(200..300).contains(&status) {
        bail!(
            "the console refused the secret (HTTP {status}): {}",
            answer["error"]
        );
    }
    let id = answer["id"].as_str().unwrap_or_default().to_owned();
    let until = answer["expires_ms"].as_i64().unwrap_or_default();
    let minutes = (until - now_ms()).max(0) / 60_000;
    if settings(r).headless() {
        println!(
            "{}",
            headless_wait(
                capability,
                slot,
                &id,
                &hash,
                &r.space.record.id,
                &settings(r).approvers,
                minutes
            )
        );
    } else {
        println!(
            "secret {slot} of {capability} ({id}) waits for the owner's passkey: approve it at \
             {}{}#settings/secrets within {minutes} min",
            c.origin(),
            r.space.console_page(),
        );
    }
    loop {
        tokio::time::sleep(READ_POLL).await;
        let st: Value = c
            .get(pigeon_runtime_transport::console::STATUS_PATH)
            .await?;
        let word = st["secrets"]["waiting"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|w| w["id"] == id.as_str())
            .and_then(|w| w["word"].as_str())
            .map(str::to_owned);
        match word.as_deref() {
            Some("approved") => break,
            Some("waiting") => {}
            _ => bail!("secret {id} no longer waits: it expired; set it again"),
        }
    }
    let (status, answer) = c
        .post_any(
            secrets::SECRET_PUT,
            &secrets::SecretPut {
                id: id.clone(),
                value,
            },
        )
        .await?;
    if !(200..300).contains(&status) {
        bail!(
            "secret {slot} was not set (HTTP {status}): {}",
            answer["error"]
        );
    }
    println!("secret {slot} of {capability} is set on the Worker; it is shown nowhere");
    Ok(())
}

/// The executor's read for planning `r`: when the record names zones the read did not look
/// for (a proposal adding the space's first zone), the executor is asked to look for them and
/// the read waited for, up to [`READ_WAIT`]. A zone still not there is not in the account, and
/// the plan says so.
async fn snapshot_for(c: &Console, r: &Repo) -> Result<Snapshot> {
    let s = snapshot(c).await?;
    let missing = missing_zones(r, &s);
    let artifacts = artifacts_unread(r, &s);
    if missing.is_empty() && !artifacts {
        return Ok(s);
    }
    if !missing.is_empty() {
        println!(
            "the account's read has no zone {}: asking the executor to look for it",
            missing.join(", ")
        );
    }
    if artifacts {
        worker_with(
            c,
            pigeon_runtime_transport::console::FEATURE_READ_ARTIFACTS,
            "a read of the space's Artifacts before the record names them",
        )
        .await?;
        println!(
            "the account's read has no Artifacts: asking the executor to read the space's \
             namespace and Queue (its key needs the Artifacts Read and Queues Read groups)"
        );
    }
    let _: Value = c
        .post(
            pigeon_runtime_transport::console::READ_PATH,
            &json!({ "zones": missing, "artifacts": artifacts }),
        )
        .await?;
    let started = std::time::Instant::now();
    loop {
        tokio::time::sleep(READ_POLL).await;
        let fresh = snapshot(c).await?;
        if fresh.read_at_ms > s.read_at_ms {
            println!("read again ({} s)", started.elapsed().as_secs());
            return Ok(fresh);
        }
        if started.elapsed() > READ_WAIT {
            let st: Value = c
                .get(pigeon_runtime_transport::console::STATUS_PATH)
                .await
                .unwrap_or_default();
            if let Some(reason) = st["read_failed"]["reason"].as_str() {
                bail!("the executor's read failed: {}", reason.trim());
            }
            bail!(
                "the executor has not read the account again within {} s: try again shortly",
                READ_WAIT.as_secs()
            );
        }
    }
}

/// How long `propose` waits for a read it asked for, and how often it looks.
const READ_WAIT: std::time::Duration = std::time::Duration::from_secs(180);
const READ_POLL: std::time::Duration = std::time::Duration::from_secs(5);

/// The record's zones the read holds nothing for.
fn missing_zones(r: &Repo, s: &Snapshot) -> Vec<String> {
    r.space
        .record
        .zones
        .iter()
        .map(|z| z.name.to_ascii_lowercase())
        .filter(|n| !s.read.account.zones.iter().any(|z| z.name == *n))
        .collect()
}

/// Whether the record keeps its repository in Artifacts and the read holds nothing of them (a
/// proposal moving the repository there, plan.md A3).
fn artifacts_unread(r: &Repo, s: &Snapshot) -> bool {
    matches!(
        r.space.record.repo,
        Some(pigeon_spaces::Repo::Artifacts { .. })
    ) && s.read.account.artifacts.is_none()
}

async fn snapshot(c: &Console) -> Result<Snapshot> {
    c.get("/_pigeon/console/account").await
}

/// What the Worker answers to a proposal.
#[derive(Debug, Deserialize)]
struct Proposed {
    id: String,
    digest: String,
    #[serde(default)]
    expires_ms: i64,
}

#[derive(Debug, Deserialize)]
struct Missing {
    missing: Vec<String>,
}

/// This pigeon's version: the runtime whose planning it carries.
const PIGEON: &str = env!("CARGO_PKG_VERSION");

/// The Worker that answers a space's console, from its status: its runtime version and what it
/// takes beyond 0.4.0's (none listed before 0.4.1).
#[derive(Debug, Deserialize)]
struct Live {
    #[serde(rename = "worker")]
    version: String,
    #[serde(default)]
    features: Vec<String>,
}

impl Live {
    fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }
}

async fn live_worker(c: &Console) -> Result<Live> {
    c.get(pigeon_runtime_transport::console::STATUS_PATH).await
}

/// Whether Worker `live` plans as this pigeon does, by this pigeon's release's compat.json
/// (`runtime/releases/<this version>/`, the planning this pigeon carries): when it does not,
/// stops before anything is staged, with the step to take. A release without the file (before
/// 0.4.0, or not cut yet) cannot say: the proposal goes ahead, as before.
async fn check_worker(live: &str) -> Result<()> {
    if live == PIGEON {
        return Ok(());
    }
    let url = format!("{RELEASES}/{PIGEON}/{COMPAT_FILE}");
    let Some(bytes) = http::download_if_there(&url).await? else {
        eprintln!(
            "note: Worker {live} answers and this pigeon is {PIGEON}, whose release has no \
             {COMPAT_FILE}: whether they plan alike is not known"
        );
        return Ok(());
    };
    let compat = Compat::parse(&bytes).map_err(|e| anyhow!("{url}: {e}"))?;
    match compat_stop(&compat, live) {
        Some(stop) => Err(anyhow!(stop)),
        None => Ok(()),
    }
}

/// What stops a proposal from this pigeon to Worker `live`, by this pigeon's `compat`: none
/// when `live` plans as it does; else why, and the stepping path.
fn compat_stop(compat: &Compat, live: &str) -> Option<String> {
    if live == PIGEON || compat.plans_like(live) {
        return None;
    }
    let oldest = compat
        .plans_from
        .iter()
        .filter_map(|v| pigeon_kit::Version::parse(v).ok().map(|p| (p, v)))
        .min()
        .map_or(PIGEON, |(_, v)| v.as_str());
    Some(format!(
        "Worker {live} answers this space and does not plan as pigeon {PIGEON} does (runtime \
         {PIGEON} plans from Worker {}): it would refuse this proposal's digest, so nothing was \
         staged. Step through first: pin runtime {oldest} (and its bundle digest) in {PATH} and \
         propose it with the pigeon built at runtime {live}, whose planning Worker {live} \
         shares; once Worker {oldest} answers (`pigeon status`), pin the runtime you want again \
         and propose it with this pigeon.",
        compat.plans_from.join(", ")
    ))
}

/// Whether `p` is worth proposing: a plan that stops, or changes nothing, is said and not sent.
fn worth_proposing(p: &PlanView) -> bool {
    if p.stopped {
        println!("the plan is stopped: nothing to propose");
        return false;
    }
    if p.changes == 0 {
        println!("nothing to change: no proposal sent");
        return false;
    }
    true
}

/// Stages what the Worker lacks of `b`'s artifacts.
async fn stage(c: &Console, b: &Built) -> Result<()> {
    let hashes: Vec<String> = b.staged.0.keys().cloned().collect();
    let missing: Missing = c
        .post("/_pigeon/stage/missing", &json!({ "hashes": hashes }))
        .await?;
    for h in &missing.missing {
        let bytes = b.staged.0.get(h).cloned().context("a staged hash")?;
        let _: serde_json::Value = c.post_bytes(&format!("/_pigeon/stage/{h}"), bytes).await?;
    }
    println!(
        "staged {} artifact(s) ({} already there)",
        missing.missing.len(),
        hashes.len() - missing.missing.len()
    );
    Ok(())
}

/// Asks at the terminal whether to go on (`question`); `yes` answers it. Refused without a
/// terminal to ask at.
fn confirm(yes: bool, question: &str) -> Result<()> {
    use std::io::{BufRead as _, IsTerminal as _, Write as _};
    if yes {
        println!("{question} yes (--yes)");
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        bail!("{question} Nobody is at the terminal to say: pass --yes to propose it");
    }
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    if matches!(line.trim(), "y" | "Y" | "yes") {
        Ok(())
    } else {
        bail!("not proposed")
    }
}

/// Two plans of the same inputs side by side: who planned each and against which read, then
/// what differs. A step in both (the same digest) is not shown; `-` is only this pigeon's,
/// `+` only the Worker's.
fn plan_diff(mine: &PlanView, theirs: &PlanView) -> String {
    let at = |v: &PlanView| v.read_at_ms.map_or("?".to_owned(), |a| a.to_string());
    let mut out = format!(
        "the Worker plans otherwise than this pigeon:\n  - pigeon {} (read of {}): {}\n  + \
         Worker {} (read of {}): {}\n",
        mine.worker,
        at(mine),
        mine.digest,
        theirs.worker,
        at(theirs),
        theirs.digest
    );
    if mine.inline != theirs.inline {
        let list = |v: &PlanView| {
            v.inline
                .iter()
                .map(|(n, x)| format!("{n}@{x}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        out.push_str(&format!(
            "  inline: - {}\n          + {}\n",
            list(mine),
            list(theirs)
        ));
    }
    if mine.routes != theirs.routes {
        out.push_str(&format!(
            "  routes: - {}\n          + {}\n",
            mine.routes, theirs.routes
        ));
    }
    let mut left: Vec<Option<&StepView>> = mine.steps.iter().map(Some).collect();
    let mut same = 0;
    let mut steps = String::new();
    for s in &theirs.steps {
        match left
            .iter_mut()
            .find(|m| m.is_some_and(|m| m.digest == s.digest))
        {
            Some(m) => {
                *m = None;
                same += 1;
            }
            None => steps.push_str(&format!("  + [{}] {}\n", s.kind, s.line)),
        }
    }
    for s in left.into_iter().flatten() {
        steps.push_str(&format!("  - [{}] {}\n", s.kind, s.line));
    }
    out.push_str(&steps);
    out.push_str(&format!("  {same} step(s) the same\n"));
    if mine.approval_bundle != theirs.approval_bundle {
        out.push_str(&format!(
            "  approval bundle: - {}\n                   + {}\n",
            mine.approval_bundle, theirs.approval_bundle
        ));
    }
    out
}

/// A proposal's refusal in words: the Worker's error and, when it says how it planned (from
/// runtime 0.4.1), its plan beside this pigeon's.
fn refusal_text(status: u16, answer: &Value, mine: &PlanView) -> String {
    let error = answer["error"].as_str().unwrap_or("refused");
    let mut out = format!("POST /_pigeon/console/proposals: HTTP {status}: {error}");
    if status == 409
        && answer.get("steps").is_some()
        && let Ok(theirs) = serde_json::from_value::<PlanView>(answer.clone())
    {
        out.push('\n');
        out.push_str(&plan_diff(mine, &theirs));
    } else if answer.get("error").is_none() {
        out.push_str(&format!(": {answer}"));
    }
    out
}

#[tokio::main]
async fn main() -> Result<()> {
    // `import` was the former engine's (now `hydrate`): its arguments are pointed there.
    if let Some(h) = copy::hint(&std::env::args().collect::<Vec<_>>()) {
        eprintln!("{h}");
        std::process::exit(2);
    }
    let cli = Cli::parse();
    let root = find_root(cli.root)?;
    match cli.command {
        Command::Check => {
            let r = load(&root)?;
            let routes = r.space.routes().map_err(|p| anyhow!("{p}"))?;
            r.space
                .resolve()
                .map_err(|p| anyhow!("the catalogue does not resolve:\n{p}"))?;
            println!(
                "space {} holds: runtime {}, routes {}",
                r.space.record.id,
                settings(&r).runtime,
                routes.digest().map_err(|p| anyhow!("{p}"))?
            );
            if let Some(b) = build_site(&r)? {
                println!(
                    "the site builds: {} object(s), manifest {}",
                    b.manifest.objects.len(),
                    b.manifest.digest()
                );
                // Against the last `pigeon build` here, when there is one (check reads no
                // account; `propose` compares with the live site).
                let last = root.join("target/site/manifest.json");
                if let Some(old) = std::fs::read(&last)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<site::Manifest>(&b).ok())
                {
                    for line in site::made_public(Some(&old), &b.manifest, "target/site") {
                        println!("  {line}");
                    }
                }
            }
            for n in &r.space.notes {
                println!("  note: {n}");
            }
        }
        Command::Build { out } => {
            let r = load(&root)?;
            let b = build_site(&r)?.ok_or_else(|| anyhow!("the record has no site"))?;
            let out = out.unwrap_or_else(|| root.join("target/site"));
            site::write(&out, &b)?;
            println!(
                "built {} object(s) into {} (manifest {})",
                b.manifest.objects.len(),
                out.display(),
                b.manifest.digest()
            );
            for n in b.notes.iter() {
                println!("  note: {n}");
            }
        }
        Command::Plan(args) => {
            let r = load(&root)?;
            let b = built(&r, &args).await?;
            let plan = if settings(&r).runs_executor() && !args.direct {
                let c = console(&r, &args)?;
                let s = snapshot_for(&c, &r).await?;
                let p = plan_with(&b, &s.read, vec![])?;
                println!(
                    "(against the executor's read of {} s ago)",
                    (now_ms() - s.read_at_ms) / 1000
                );
                p
            } else {
                plan_direct(&r, &b, &direct(&r)?).await?.0
            };
            print_plan(&plan);
            std::fs::write(&args.out, serde_json::to_vec_pretty(&plan)?)
                .with_context(|| format!("writing {}", args.out.display()))?;
            println!("wrote {}", args.out.display());
        }
        Command::Propose { args, yes } => {
            let r = load(&root)?;
            if !settings(&r).runs_executor() {
                bail!("{PATH} names no console: `pigeon apply` a plan instead");
            }
            let c = console(&r, &args)?;
            let live = live_worker(&c).await?;
            // Another runtime answers: plan as it does when it can say how (its dry plan), or
            // stop before staging when its planning is not this pigeon's.
            let dry = live.version != PIGEON && live.has(FEATURE_PLAN);
            if !dry {
                check_worker(&live.version).await?;
            }
            let b = built(&r, &args).await?;
            // The Worker that answers makes the bundle's digest again, and uploads it.
            let texts = space_texts(b.forward_to.as_deref(), &r.record_text, &r.settings_text);
            check_split(&live.version, &texts)
                .map_err(|p| anyhow!("Worker {} answers this space: {p}", live.version))?;
            let s = snapshot_for(&c, &r).await?;
            let plan = plan_with(&b, &s.read, vec![])?;
            print_plan(&plan);
            if let Some(new) = &b.inputs.site {
                for line in site::made_public(s.read.manifest.as_ref(), new, "the live site") {
                    println!("{line}");
                }
            }
            let mine = PlanView::of(PIGEON, Some(s.read_at_ms), &plan, &b.offer);
            if !dry && !worth_proposing(&mine) {
                return Ok(());
            }
            stage(&c, &b).await?;
            let (digest, read_at_ms) = if dry {
                let theirs: PlanView = c
                    .post(
                        PLAN_PATH,
                        &PlanAsked {
                            inputs: b.inputs.clone(),
                        },
                    )
                    .await?;
                if theirs.digest != mine.digest {
                    print!("{}", plan_diff(&mine, &theirs));
                }
                if !worth_proposing(&theirs) {
                    return Ok(());
                }
                if theirs.digest != mine.digest {
                    confirm(
                        yes,
                        &format!(
                            "propose the plan Worker {} made ({}), for the owner to approve?",
                            theirs.worker, theirs.digest
                        ),
                    )?;
                }
                (theirs.digest, theirs.read_at_ms.unwrap_or(s.read_at_ms))
            } else {
                (mine.digest.clone(), s.read_at_ms)
            };
            let sub = Submission {
                inputs: b.inputs,
                digest: digest.clone(),
                read_at_ms: live.has(FEATURE_READ_AT).then_some(read_at_ms),
            };
            let (status, answer) = c.post_any("/_pigeon/console/proposals", &sub).await?;
            if !(200..300).contains(&status) {
                bail!("{}", refusal_text(status, &answer, &mine));
            }
            let p: Proposed = serde_json::from_value(answer)
                .context("POST /_pigeon/console/proposals: the answer does not read")?;
            if p.digest != digest {
                bail!(
                    "the Worker planned {} for proposal {}, not {}",
                    p.digest,
                    p.id,
                    digest
                );
            }
            println!(
                "proposal {} ({}) waits for the owner's passkey at {}{} until {} ms",
                p.id,
                p.digest,
                c.origin(),
                r.space.console_page(),
                p.expires_ms
            );
        }
        Command::ProposeWrite {
            capability,
            write,
            change,
            reason,
            args,
        } => {
            let r = load(&root)?;
            if !settings(&r).runs_executor() {
                bail!("{PATH} names no console: a write is proposed to a space's console");
            }
            let text = std::fs::read_to_string(&change)
                .with_context(|| format!("reading {}", change.display()))?;
            let sub = write_submission(&r.space.record.id, &capability, &write, &text, &reason)?;
            let c = console(&r, &args)?;
            let live = live_worker(&c).await?;
            if !live.has(FEATURE_WRITES) {
                bail!(
                    "Worker {} does not take a capability write as a proposal: its runtime \
                     needs upgrading first",
                    live.version
                );
            }
            let (status, answer) = c.post_any(WRITE_PATH, &sub).await?;
            if !(200..300).contains(&status) {
                bail!(
                    "the console refused it (HTTP {status}): {}",
                    answer["error"].as_str().unwrap_or("no reason given")
                );
            }
            // A headless space's write waits for its approver, on their own console (F1).
            print!("{}", write_proposed_text(&answer, &waits_for(&r, &c)));
        }
        Command::ApproveDelegated {
            proposal,
            grant,
            reason,
            args,
        } => {
            let r = load(&root)?;
            if !settings(&r).runs_executor() {
                bail!("{PATH} names no console: a delegate approves on a space's console");
            }
            if reason.trim().is_empty() {
                bail!("a delegate always says why: --reason");
            }
            let c = console(&r, &args)?;
            let live = live_worker(&c).await?;
            if !live.has(FEATURE_DELEGATED) {
                bail!(
                    "Worker {} takes no delegated approval: its runtime needs upgrading first",
                    live.version
                );
            }
            let (status, answer) = c
                .post_any(
                    &pigeon_web_console::host::grants::approve_delegated_path(&proposal),
                    &serde_json::json!({"grant": grant, "reason": reason}),
                )
                .await?;
            if !(200..300).contains(&status) {
                bail!(
                    "the console refused it (HTTP {status}): {}",
                    answer["error"].as_str().unwrap_or("no reason given")
                );
            }
            print!("{}", delegated_text(&answer, now_ms()));
        }
        Command::Apply { plan, args } => {
            let approved: HostPlan = serde_json::from_slice(
                &std::fs::read(&plan).with_context(|| format!("reading {}", plan.display()))?,
            )
            .context("plan.json does not read")?;
            let r = load(&root)?;
            let b = built(&r, &args).await?;
            let d = direct(&r)?;
            let (fresh, got) = plan_direct(&r, &b, &d).await?;
            check_approved(&approved.digest, &fresh).map_err(|p| anyhow!("{p}"))?;
            println!("plan {} matches; applying", fresh.digest);
            let job = RunPlan {
                plan: fresh,
                auth: Authorization::Bootstrap,
                bootstrap: BOOTSTRAP_KEY.into(),
                account: d.account.clone(),
                settings: r.space.settings.clone(),
                carries: b.space.carries(),
                read: got.read,
                ids: got.ids,
                site: b.inputs.site.clone(),
                bundle: b.inputs.bundle.clone(),
                texts: space_texts(b.forward_to.as_deref(), &r.record_text, &r.settings_text),
                leases: r.space.leases(today()).map_err(|p| anyhow!("{p}"))?,
                upload_last: None,
                unbound: Vec::new(),
                key: Key::Run,
            };
            let objects = ApiObjects {
                account: d.account.clone(),
                http: &d.api,
                token: d.token.clone(),
            };
            let mut runner = Runner {
                account: d.account.clone(),
                http: &d.api,
                objects: &objects,
                staged: &b.staged,
                keys: Keys::new(Some(d.token.clone()), None),
                seed: Some(os_seed),
            };
            let ended = runner.run(job).await;
            for l in &ended.lines {
                println!("{l}");
            }
            ended.result.map_err(|p| anyhow!("the run stopped:\n{p}"))?;
        }
        Command::Enrol => {
            use pigeon_cloud_cloudflare::{Account, http::Secret};
            use pigeon_web_console::host::{ENROL_SECRET, LOCK, STATE, STATE_EMPTY};
            let r = load(&root)?;
            let s = settings(&r);
            if s.headless() {
                bail!(
                    "{PATH} names a headless console: it has no passkeys of its own; its \
                     approvals come from the approvers' consoles (`approvers`)"
                );
            }
            if !s.serves_console_page() {
                bail!("{PATH} runs no console (`console = true`): nothing to enrol");
            }
            let worker = r
                .space
                .worker()
                .ok_or_else(|| anyhow!("the record names no Worker"))?;
            let d = direct(&r)?;
            let api = Account::new(&d.account);
            use pigeon_runtime_transport::call;
            // The console's first state and the lock, where the host keeps its objects,
            // unless they are there: a second enrolment keeps the codes already used.
            let bucket = &s.ledger.bucket;
            for (key, text) in [
                (STATE, STATE_EMPTY),
                (LOCK, pigeon_cloud_tokens::proposal::Lock::FREE),
            ] {
                let there = call(&d.api, &d.token, api.get_object(bucket, key))
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
                if there.is_none() {
                    call(
                        &d.api,
                        &d.token,
                        api.put_object(
                            bucket,
                            key,
                            text.as_bytes().to_vec(),
                            "application/json",
                            Some("no-store"),
                        ),
                    )
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
                }
            }
            let seed = os_seed().map_err(|e| anyhow!(e))?;
            let mut random = [0u8; 20];
            random.copy_from_slice(&seed[..20]);
            let (code, kept) = pigeon_identity_passkeys::enrol::enrol_code(random, now_ms());
            call(
                &d.api,
                &d.token,
                api.put_secret(&worker, ENROL_SECRET, &Secret::new(kept)),
            )
            .await
            .map_err(|e| anyhow!("{e}"))?;
            // A lender's own name serves its site: its console signs in at /console/.
            let at = match (s.is_borrower(), console_name(&r)) {
                (true, Some(name)) => format!("https://{name}"),
                (false, Some(name)) => format!("https://{name}/console/"),
                (_, None) => format!("https://{}", r.space.record.id),
            };
            println!("enrolment code (one use, 30 minutes; not shown again):\n\n  {code}\n");
            println!(
                "Open {at}, choose \"Have an enrolment code?\", enter it and create the \
                 passkey when the browser asks."
            );
        }
        Command::Git(cmd) => git::run(&root, cmd).await?,
        Command::Land { branch, origin } => git::land(&root, branch, origin.as_deref()).await?,
        Command::Hydrate(args) => {
            let import::command::ImportArgs { sub, start } = *args;
            match sub {
                Some(import::command::ImportSub::Start(a)) => hosted_start(&root, &a).await?,
                Some(import::command::ImportSub::Restart { run, origin }) => {
                    hosted_restart(&root, &run, origin.as_deref()).await?
                }
                Some(import::command::ImportSub::Tree(a)) => tree::run(&root, &a).await?,
                Some(import::command::ImportSub::Failures { run, out, origin }) => {
                    hosted_failures(&root, &run, out.as_deref(), origin.as_deref()).await?
                }
                Some(import::command::ImportSub::Retry {
                    run,
                    minutes,
                    shards,
                    reason,
                    from_part,
                    yes,
                    origin,
                }) => {
                    let ask = pigeon_web_console::host::imports::RetryAsk {
                        run,
                        minutes,
                        shards,
                        reason,
                        part: (from_part != 1).then_some(from_part),
                    };
                    hosted_retry(&root, &ask, yes, origin.as_deref()).await?
                }
                sub => {
                    let code =
                        import::command::import(&root, import::command::ImportArgs { sub, start })
                            .await?;
                    if code != 0 {
                        std::process::exit(code);
                    }
                }
            }
        }
        Command::Import(cmd) => copy::run(&root, cmd).await?,
        Command::Export(cmd) => export::run(&root, cmd).await?,
        Command::Transcode(cmd) => transcode::run(&root, cmd).await?,
        Command::App(cmd) => app::run(&root, cmd).await?,
        Command::Dehydrate(cmd) => dehydrate::run(&root, cmd).await?,
        Command::Bucket(cmd) => bucket::run(&root, cmd).await?,
        Command::ReleaseJson => {
            print!("{}", release().text());
        }
        Command::LendKey => {
            let r = load(&root)?;
            let loc = settings(&r)
                .lend_key
                .clone()
                .ok_or_else(|| anyhow!("{PATH} keeps no lending key: the space lends nothing"))?;
            let d = direct(&r)?;
            let key = pigeon_runtime_transport::call(
                &d.api,
                &d.token,
                pigeon_cloud_cloudflare::Account::new(&d.account).get_object(&loc.bucket, &loc.key),
            )
            .await
            .map_err(|e| anyhow!("{e}"))?
            .map(|b| String::from_utf8_lossy(&b).trim().to_owned())
            .filter(|k| pigeon_spaces_names::lend::public_key_reads(k))
            .ok_or_else(|| {
                anyhow!(
                    "no lending key yet: the first apply that lends a name makes it ({}/{})",
                    loc.bucket,
                    loc.key
                )
            })?;
            println!("{key}");
        }
        Command::Status(args) => {
            let r = load(&root)?;
            if !settings(&r).runs_executor() {
                bail!("{PATH} has no console: `console = true` gives it one");
            }
            let c = console(&r, &args)?;
            let st: Value = c
                .get(pigeon_runtime_transport::console::STATUS_PATH)
                .await?;
            print!("{}", console_line(c.origin(), console_name(&r).as_deref()));
            let want_runtime = settings(&r).runtime.clone();
            let want_routes = r
                .space
                .routes()
                .and_then(|t| t.digest())
                .map_err(|p| anyhow!("{p}"))?;
            print!(
                "{}",
                status_text(&st, &want_runtime, &want_routes, now_ms())
            );
        }
        Command::Secret(SecretCommand::Set {
            capability,
            slot,
            args,
        }) => {
            let r = load(&root)?;
            if !settings(&r).runs_executor() {
                bail!(
                    "{PATH} has no console to approve a secret on: `console = true` or \"headless\""
                );
            }
            let record = pigeon_spaces::parse(&r.record_text).map_err(|p| anyhow!("{p}"))?;
            pigeon_web_console::slot_selected(&record, &capability, &slot)
                .and_then(|()| check_secret_name(&slot))
                .map_err(|p| anyhow!("{p}"))?;
            let c = console(&r, &args)?;
            let live = live_worker(&c).await?;
            let feature = if settings(&r).headless() {
                FEATURE_SECRET_REMOTE
            } else {
                FEATURE_SECRET
            };
            if !live.has(feature) {
                bail!(
                    "Worker {} takes no secrets{}: propose runtime {PIGEON} or later first",
                    live.version,
                    if settings(&r).headless() {
                        " while headless"
                    } else {
                        ""
                    }
                );
            }
            let value = secret_from_stdin()?;
            set_secret(&c, &r, &capability, &slot, value).await?;
        }
        Command::TrustKey(TrustKeyArgs { args, aliases }) => {
            let r = load(&root)?;
            let s = settings(&r);
            let loc = s.trust_key().ok_or_else(|| {
                anyhow!("{PATH} does not federate: set `federation = true` (with [buckets])")
            })?;
            let public = if s.runs_executor() && !args.direct {
                snapshot(&console(&r, &args)?).await?.read.trust_key
            } else {
                let d = direct(&r)?;
                pigeon_runtime_transport::call(
                    &d.api,
                    &d.token,
                    pigeon_cloud_cloudflare::Account::new(&d.account)
                        .get_object(&loc.bucket, &loc.key),
                )
                .await
                .map_err(|e| anyhow!("{e}"))?
                .map(|b| String::from_utf8_lossy(&b).trim().to_owned())
                .filter(|k| pigeon_spaces::trust::p256_point(k))
            }
            .ok_or_else(|| {
                anyhow!(
                    "no trust key yet: the first apply with `federation = true` makes it ({}/{})",
                    loc.bucket,
                    loc.key
                )
            })?;
            // The issuer is the console name (`console_name`, else the first lent name, else
            // the primary zone's apex), as the Worker signs with.
            let platform = console_name(&r).ok_or_else(|| {
                anyhow!("the space has no name: it borrows none and owns no zone")
            })?;
            let others = other_console_names(&r);
            let listed: &[String] = if aliases { &others } else { &[] };
            print!(
                "{}",
                trust_row(&platform, &r.space.record.id, &public, listed)
            );
            if !aliases && !others.is_empty() {
                eprintln!(
                    "the console also answers on {}: `--aliases` lists them in the row",
                    others.join(", ")
                );
            }
        }
        Command::ProposerKey(ProposerKeyCommand::New { label }) => {
            let r = load(&root)?;
            let s = settings(&r);
            if !s.runs_executor() {
                bail!(
                    "{PATH} has no console: `console = true` or `console = \"headless\"` gives it one"
                );
            }
            if !s.federation {
                bail!(
                    "{PATH} does not federate: a key from another platform's approver needs \
                     `federation = true` (a console with a page makes keys on its page)"
                );
            }
            let platform = console_name(&r).ok_or_else(|| {
                anyhow!("the space has no name: it borrows none and owns no zone")
            })?;
            let seed = os_seed().map_err(|e| anyhow!(e))?;
            let (key, request) = proposer_request(&seed, &r.space.record.id, &platform, &label)?;
            print!("{}", proposer_text(&key, &request));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    /// Every release folder's modules give the digest `releases/README.md` lists for it, the
    /// digest a host pins (`bundle`): what `pigeon` checks a downloaded release against.
    #[test]
    fn each_release_is_the_bundle_its_row_pins() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../releases");
        let readme = std::fs::read_to_string(dir.join("README.md")).unwrap();
        let mut rows = 0;
        let mut versions = Vec::new();
        for line in readme.lines() {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            let [_, version, digest, _] = cells.as_slice() else {
                continue;
            };
            let Some(digest) = digest.strip_prefix('`').and_then(|d| d.strip_suffix('`')) else {
                continue;
            };
            let mut files: Vec<(&str, Vec<u8>)> = super::BUNDLE_FILES
                .iter()
                .map(|(n, _)| (*n, std::fs::read(dir.join(version).join(n)).unwrap()))
                .collect();
            if let Ok(bytes) = std::fs::read(dir.join(version).join(super::RELEASE_FILE.0)) {
                let release = super::Release::parse(&bytes).unwrap();
                assert_eq!(
                    release.version, *version,
                    "release {version}'s release.json"
                );
                assert_eq!(
                    release.text().as_bytes(),
                    bytes,
                    "release {version}'s release.json"
                );
                files.push((super::RELEASE_FILE.0, bytes));
            }
            let made = super::bundle_digest(files.iter().map(|(n, b)| (*n, b.as_slice())), &[]);
            assert_eq!(made, digest, "release {version}");
            versions.push((*version).to_owned());
            rows += 1;
        }
        let folders = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().path().is_dir())
            .count();
        assert_eq!(rows, folders, "a row for every release folder");
        for version in &versions {
            each_release_from_0_4_0_says_whose_planning_it_shares(&dir, version, &versions);
        }
    }

    /// A release from 0.4.0 on holds compat.json beside its bundle (never in it: release.json
    /// takes no other key, and the pin covers only the bundle): the Workers it plans as, which
    /// `pigeon propose` checks before staging. It names the release itself and only releases
    /// no newer, each once. Releases before 0.4.0 may lack it; `propose` then cannot tell.
    fn each_release_from_0_4_0_says_whose_planning_it_shares(
        dir: &std::path::Path,
        version: &str,
        versions: &[String],
    ) {
        use pigeon_kit::Version;
        let v = Version::parse(version).unwrap();
        let file = dir.join(version).join(super::COMPAT_FILE);
        let Ok(bytes) = std::fs::read(&file) else {
            assert!(
                v < Version::parse("0.4.0").unwrap(),
                "release {version} has no {}",
                super::COMPAT_FILE
            );
            return;
        };
        let compat = super::Compat::parse(&bytes).unwrap();
        assert!(compat.plans_like(version), "release {version}: {compat:?}");
        let mut seen = std::collections::BTreeSet::new();
        for from in &compat.plans_from {
            assert!(seen.insert(from), "release {version} lists {from} twice");
            assert!(
                versions.contains(from),
                "release {version} lists {from}, no release"
            );
            assert!(
                Version::parse(from).unwrap() <= v,
                "release {version} lists a newer {from}"
            );
        }
    }

    /// The compatibility check: a Worker this pigeon's release plans from goes ahead; another
    /// stops with the step to take, the oldest Worker listed to step to.
    #[test]
    fn a_worker_whose_planning_differs_stops_the_proposal_with_the_step() {
        let compat = super::Compat {
            plans_from: vec!["0.3.19".into(), "0.3.18".into(), super::PIGEON.into()],
        };
        assert_eq!(super::compat_stop(&compat, "0.3.18"), None);
        assert_eq!(super::compat_stop(&compat, super::PIGEON), None);
        let none = super::Compat { plans_from: vec![] };
        assert_eq!(super::compat_stop(&none, super::PIGEON), None, "itself");
        let stop = super::compat_stop(&compat, "0.3.16").unwrap();
        assert!(stop.contains("Worker 0.3.16 answers"), "{stop}");
        assert!(stop.contains("nothing was staged"), "{stop}");
        assert!(stop.contains("pin runtime 0.3.18"), "{stop}");
        assert!(
            stop.contains("the pigeon built at runtime 0.3.16"),
            "{stop}"
        );
    }

    fn view(worker: &str, digest: &str, steps: &[(&str, &str, &str)]) -> super::PlanView {
        super::PlanView {
            worker: worker.into(),
            read_at_ms: Some(1_000),
            inline: [("site".to_owned(), "0.2.4".to_owned())].into(),
            digest: digest.into(),
            steps: steps
                .iter()
                .map(|(kind, digest, line)| super::StepView {
                    kind: (*kind).into(),
                    digest: (*digest).into(),
                    line: (*line).into(),
                })
                .collect(),
            publish: vec![],
            approval_bundle: "v1:ab".into(),
            routes: "v1:rr".into(),
            stopped: false,
            changes: 1,
            notes: vec![],
        }
    }

    /// Two plans' differences, step by step: a step both make is counted, not shown.
    #[test]
    fn the_step_diff_shows_only_what_differs() {
        let mine = view(
            "0.4.1",
            "v1:aa",
            &[
                ("unchanged", "v1:01", "bucket b is as it should be"),
                (
                    "change",
                    "v1:02",
                    "publish site main: 3 to upload, 0 to delete",
                ),
            ],
        );
        let mut theirs = view(
            "0.4.0",
            "v1:bb",
            &[
                ("unchanged", "v1:01", "bucket b is as it should be"),
                (
                    "change",
                    "v1:03",
                    "publish site main: 9 to upload, 0 to delete",
                ),
            ],
        );
        theirs.inline.insert("site".into(), "0.2.3".into());
        let d = super::plan_diff(&mine, &theirs);
        assert!(d.contains("- pigeon 0.4.1 (read of 1000): v1:aa"), "{d}");
        assert!(d.contains("+ Worker 0.4.0 (read of 1000): v1:bb"), "{d}");
        assert!(d.contains("inline: - site@0.2.4"), "{d}");
        assert!(d.contains("+ site@0.2.3"), "{d}");
        assert!(
            d.contains("  + [change] publish site main: 9 to upload"),
            "{d}"
        );
        assert!(
            d.contains("  - [change] publish site main: 3 to upload"),
            "{d}"
        );
        assert!(!d.contains("bucket b"), "{d}");
        assert!(d.contains("1 step(s) the same"), "{d}");
        assert!(!d.contains("routes"), "{d}");
    }

    /// A 409 from a Worker that says how it planned shows its plan beside this pigeon's; an
    /// older Worker's only its error.
    #[test]
    fn a_refusal_shows_the_worker_s_plan_when_it_gives_one() {
        let mine = view("0.4.1", "v1:aa", &[("change", "v1:02", "upload")]);
        let mut body =
            serde_json::to_value(view("0.4.1", "v1:bb", &[("change", "v1:03", "upload")])).unwrap();
        body["ok"] = false.into();
        body["error"] = "planned by different logic (worker 0.4.1)".into();
        let t = super::refusal_text(409, &body, &mine);
        assert!(t.contains("HTTP 409: planned by different logic"), "{t}");
        assert!(
            t.contains("+ [change] upload") && t.contains("- [change] upload"),
            "{t}"
        );
        let old = serde_json::json!({"ok": false, "error": "the snapshot moved; plan again",
            "digest": "v1:bb", "proposed": "v1:aa"});
        let t = super::refusal_text(409, &old, &mine);
        assert_eq!(
            t,
            "POST /_pigeon/console/proposals: HTTP 409: the snapshot moved; plan again"
        );
    }

    /// The CLI plans with the inline versions the bundle's release.json names, as the Worker
    /// does; without one, its own. A name this build does not carry is passed over (a release
    /// that adds a capability: spaces.host 0.4.2).
    #[test]
    fn a_bundle_s_release_sets_the_inline_versions_planned_with() {
        let own = super::offer_of(&[]).unwrap();
        assert_eq!(own, super::offer());
        let files = vec![(
            super::RELEASE_FILE.0.to_owned(),
            br#"{"version": "0.3.18", "inline": {"site": "0.2.3"}}"#.to_vec(),
        )];
        let offer = super::offer_of(&files).unwrap();
        assert_eq!(
            pigeon_runtime_transport::console::inline_versions(&offer)["site"],
            "0.2.3"
        );
        let files = vec![(
            super::RELEASE_FILE.0.to_owned(),
            br#"{"version": "0.3.18", "inline": {"email.import": "1.0.0"}}"#.to_vec(),
        )];
        assert_eq!(super::offer_of(&files).unwrap(), super::offer());
        let files = vec![(
            super::RELEASE_FILE.0.to_owned(),
            br#"{"version": "0.3.18", "inline": {"site": "two"}}"#.to_vec(),
        )];
        assert!(super::offer_of(&files).is_err());
    }

    /// This build's own release folder, once it is cut, says what this build carries: a
    /// release from D1 on (0.3.10) holds release.json, and it is `pigeon release-json`'s.
    #[test]
    fn this_release_says_what_it_carries() {
        let release = super::release();
        assert!(release.inline.contains_key("site"), "{release:?}");
        assert!(release.inline.contains_key("email.receive"), "{release:?}");
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../releases")
            .join(&release.version);
        let file = dir.join(super::RELEASE_FILE.0);
        let since_d1 = pigeon_kit::Version::parse(&release.version).unwrap()
            >= pigeon_kit::Version::parse("0.3.10").unwrap();
        if dir.is_dir() && since_d1 {
            assert_eq!(std::fs::read_to_string(file).unwrap(), release.text());
        }
    }

    #[test]
    fn the_trust_row_printed_is_one_a_home_record_holds() {
        let public = pigeon_identity_oauth::exchange::public_key(&[7; 32]).unwrap();
        let row = super::trust_row("blue-fig.example.test", "blue-fig", &public, &[]);
        let text = format!(
            "id = \"home-a\"\ntitle = \"Home A\"\naccount = {{ kind = \"home\" }}\n\n{row}"
        );
        let record = pigeon_spaces::parse(&text).expect("parses");
        let mut problems = pigeon_kit::Problems::new();
        pigeon_spaces::trust::check(&record, &mut problems);
        assert!(problems.is_empty(), "{problems}");
        let t = record.trusts("blue-fig.example.test").expect("a row");
        assert_eq!(t.owner, "blue-fig");
        assert_eq!(t.issuer, "https://blue-fig.example.test");
        assert_eq!(t.keys[0].kid, pigeon_spaces::trust::key_id(&public));
        assert_eq!(t.keys[0].public, public);
    }

    /// With `--aliases`, the row lists the other console names, and a home record holds it:
    /// the alias verifies with the same keys (plan.md L4).
    #[test]
    fn the_trust_row_with_aliases_is_one_a_home_record_holds() {
        let public = pigeon_identity_oauth::exchange::public_key(&[7; 32]).unwrap();
        let row = super::trust_row(
            "blue-fig.example.test",
            "blue-fig",
            &public,
            &["blue-fig.example-b.test".to_owned()],
        );
        assert!(
            row.contains("aliases = [\"https://blue-fig.example-b.test\"]\n"),
            "{row}"
        );
        let text = format!(
            "id = \"home-a\"\ntitle = \"Home A\"\naccount = {{ kind = \"home\" }}\n\n{row}"
        );
        let record = pigeon_spaces::parse(&text).expect("parses");
        let mut problems = pigeon_kit::Problems::new();
        pigeon_spaces::trust::check(&record, &mut problems);
        assert!(problems.is_empty(), "{problems}");
        let t = record.trusts("blue-fig.example.test").expect("a row");
        assert!(t.issues_as("https://blue-fig.example-b.test"));
        assert!(t.issues_as("https://blue-fig.example.test"));
    }

    /// home-a (spaces.host's fixture): its console on its zone's apex, the own lease's name
    /// another console name.
    fn home_a() -> super::Repo {
        let record_text =
            include_str!("../../../capabilities/spaces/host/fixtures/home-a/space.toml").to_owned();
        let settings_text = format!(
            "account = \"00000000000000000000000000000001\"\n{}",
            include_str!("../../../capabilities/spaces/host/fixtures/home-a/host.toml")
        );
        let space =
            pigeon_spaces_host::Space::load(&record_text, &settings_text, &super::offer(), &|_| {
                None
            })
            .expect("loads");
        super::Repo {
            root: std::path::PathBuf::from("."),
            record_text,
            settings_text,
            space,
        }
    }

    /// On the apex, `trust-key --aliases` lists the space's other names (the own lease's,
    /// where the console was), so a peer that pinned it keeps verifying; `status` reaches the
    /// apex and names it; the approval is asked at the page under /_pigeon/.
    #[test]
    fn on_the_apex_the_trust_row_aliases_the_other_names_and_status_names_the_apex() {
        let r = home_a();
        assert_eq!(super::console_name(&r).as_deref(), Some("example.test"));
        assert_eq!(super::other_console_names(&r), ["home-a.example.test"]);
        let public = pigeon_identity_oauth::exchange::public_key(&[7; 32]).unwrap();
        let row = super::trust_row(
            "example.test",
            "home-a",
            &public,
            &super::other_console_names(&r),
        );
        assert!(row.contains("issuer = \"https://example.test\"\n"), "{row}");
        assert!(
            row.contains("aliases = [\"https://home-a.example.test\"]\n"),
            "{row}"
        );
        let c = super::console_at(&r, None).unwrap();
        assert_eq!(c.origin(), "https://example.test");
        assert_eq!(
            super::console_line(c.origin(), super::console_name(&r).as_deref()),
            "console at https://example.test\n"
        );
        assert_eq!(
            super::console_line(
                "https://home-a.example.test",
                super::console_name(&r).as_deref()
            ),
            "console at https://home-a.example.test (the console name is example.test)\n"
        );
        assert!(
            super::waits_for(&r, &c).ends_with("at https://example.test/_pigeon/"),
            "{}",
            super::waits_for(&r, &c)
        );
    }

    /// `status` names the console it reached, and the console name when that is another.
    #[test]
    fn status_names_the_console() {
        assert_eq!(
            super::console_line(
                "https://rough-pear.example.test",
                Some("rough-pear.example.test")
            ),
            "console at https://rough-pear.example.test\n"
        );
        assert_eq!(
            super::console_line(
                "https://rough-pear.example-b.test/",
                Some("rough-pear.example.test")
            ),
            "console at https://rough-pear.example-b.test (the console name is rough-pear.example.test)\n"
        );
    }

    /// The request `proposer-key new` prints reads back as the console reads it, with the
    /// key's hash and never the key; the key is the console's shape.
    #[test]
    fn a_proposer_key_s_request_round_trips() {
        use pigeon_web_console::host::federation::ProposerRequest;
        let (key, r) =
            super::proposer_request(&[7; 32], "rough-pear", "Blue-Fig.Example.Test", "laptop\n")
                .unwrap();
        assert!(key.starts_with("pgp_") && key.len() == 4 + 43, "{key}");
        let back = ProposerRequest::parse(&r.text()).unwrap();
        assert_eq!(back, r);
        assert_eq!(
            (
                back.space.as_str(),
                back.platform.as_str(),
                back.label.as_str()
            ),
            ("rough-pear", "blue-fig.example.test", "laptop")
        );
        assert_eq!(back.key_hash, pigeon_web_console::host::hash(&key));
        let text = super::proposer_text(&key, &r);
        assert_eq!(text.matches(&key).count(), 1, "{text}");
        assert!(
            text.contains("PIGEON_PROPOSE_KEY") && text.contains(&r.text()),
            "{text}"
        );
        assert!(
            text.contains("under rough-pear@blue-fig.example.test"),
            "{text}"
        );
        let (other, _) =
            super::proposer_request(&[8; 32], "rough-pear", "blue-fig.example.test", "").unwrap();
        assert_ne!(other, key);
    }

    /// The site's commit seeds its pages: a shallow clone whose history ends at the commit
    /// found (so it seems to add every file) is refused, any other commit is taken.
    #[test]
    fn a_shallow_clone_does_not_seed_the_site_with_where_its_history_ends() {
        let full = "1234567890abcdef1234567890abcdef12345678";
        let shallow = format!("{full}\nfedcba0987654321fedcba0987654321fedcba09\n");
        let e = super::shallow_check("1234567", full, &shallow).unwrap_err();
        assert!(e.to_string().contains("git fetch --unshallow"), "{e}");
        assert!(e.to_string().contains("SITE_COMMIT"), "{e}");
        let other = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        assert_eq!(
            super::shallow_check("aaaaaaa", other, &shallow).unwrap(),
            "aaaaaaa"
        );
        assert_eq!(
            super::shallow_check("1234567", full, "").unwrap(),
            "1234567"
        );
    }

    /// `propose-write` sends the subject the console takes: this space, the capability's
    /// write, the change as given; and prints the answer's lines.
    #[test]
    fn a_write_proposal_is_the_subject_of_this_space() {
        let sub = super::write_submission(
            "home-a",
            "buckets.hydrate",
            "start",
            r#"{"run": "run-1", "max_minutes": 60}"#,
            "first copy",
        )
        .unwrap();
        assert_eq!(sub.subject.to.to_string(), "home-a:buckets.hydrate.start");
        assert_eq!(sub.subject.change["run"], "run-1");
        assert!(sub.subject.basis.is_empty());
        let wire = serde_json::to_value(&sub).unwrap();
        let back: pigeon_runtime_transport::console::WriteSubmission =
            serde_json::from_value(wire).unwrap();
        assert_eq!(back, sub);
        assert!(super::write_submission("home-a", "buckets.hydrate", "start", "{", "").is_err());
        assert!(super::write_submission("home-a", "Buckets", "start", "{}", "").is_err());

        let answer = serde_json::json!({
            "id": "00cc", "write": "buckets.hydrate.start", "digest": "v1:aa",
            "expires_ms": 5, "lines": ["Hydrate the space from a bucket's objects", "it creates, spends"],
        });
        assert_eq!(
            super::write_proposed_text(
                &answer,
                "the owner's passkey at https://home-a.example.test/console/"
            ),
            "proposal 00cc (buckets.hydrate.start, v1:aa) waits for the owner's passkey at \
             https://home-a.example.test/console/ until 5 ms\n  Hydrate the space from a bucket's objects\n  \
             it creates, spends\n"
        );
        assert!(
            super::write_proposed_text(
                &answer,
                "the passkey of owner:home-a@platform-a.example.test on their own console"
            )
            .starts_with(
                "proposal 00cc (buckets.hydrate.start, v1:aa) waits for the passkey of \
                 owner:home-a@platform-a.example.test on their own console until 5 ms\n"
            )
        );
    }

    /// A headless space's secret names its approvers and the hash's first characters, to
    /// compare with the card on their console; never the value.
    #[test]
    fn a_headless_secret_says_who_approves_it() {
        let hash = pigeon_identity_passkeys::value_hash("value-of-the-example-key");
        let t = super::headless_wait(
            "buckets.hydrate",
            "SOURCE_SECRET",
            "00ab",
            &hash,
            "home-b",
            &["owner:home-a@home-a.example.test".to_owned()],
            15,
        );
        assert!(t.contains("owner:home-a@home-a.example.test"), "{t}");
        assert!(
            t.contains("Settings › Secrets › home-b") && t.contains(&hash[..12]),
            "{t}"
        );
        assert!(!t.contains(&hash) && !t.contains("value-of-the-example-key"));
    }

    /// `pigeon status` lists each secret slot as set or not, never more.
    #[test]
    fn status_lists_the_secret_slots() {
        let st = serde_json::json!({
            "space": "rough-pear", "worker": "0.3.12", "routes": "v1:aa", "proposals": [],
            "secrets": {
                "slots": [
                    {"capability": "buckets.hydrate", "slot": "SOURCE_SECRET", "set": true,
                     "set_ms": 40_000, "by": "owner"},
                    {"capability": "buckets.hydrate", "slot": "OTHER_SECRET", "set": false}
                ],
                "waiting": [{"capability": "buckets.hydrate", "slot": "OTHER_SECRET",
                             "id": "00ab", "word": "waiting"}]
            }
        });
        let t = super::status_text(&st, "0.3.12", "v1:aa", 160_000);
        assert!(t.contains("secret SOURCE_SECRET of buckets.hydrate: set 2 min ago by owner\n"));
        assert!(t.contains("secret OTHER_SECRET of buckets.hydrate: not set\n"));
        assert!(t.contains(
            "secret OTHER_SECRET of buckets.hydrate from the command line (00ab): waiting\n"
        ));
    }

    /// `pigeon status` lists the import runs, newest first, with their progress and error.
    #[test]
    fn status_lists_the_import_runs() {
        let st = serde_json::json!({
            "space": "rough-pear", "worker": "0.3.12", "routes": "v1:aa", "proposals": [],
            "runs": [
                {"run": "run-a-2", "status": "running",
                 "progress": {"unit": "objects", "done": 120, "total": 4000},
                 "timings": {"objects": 120, "bytes_read": 240_000_000, "bytes_per_s": 2_500_000.0,
                   "objects_per_s": 1.25,
                   "effects": {"stage": {"count": 120, "ms": 90_000, "bytes": 240_000_000},
                               "head": {"count": 120, "ms": 10_000}}}},
                {"run": "run-a", "status": "failed", "error": "the source refused the key"},
                {"run": "run-b", "status": "queued"}
            ]
        });
        let t = super::status_text(&st, "0.3.12", "v1:aa", 160_000);
        assert!(
            t.contains(
                "import run-a-2 running 120/4000 objects\n  240.0 MB read, 2.5 MB/s, 1.2 objects/s; \
                 stage 120 in 1 min (90%), head 120 in 10.0 s (10%)\n"
            ),
            "{t}"
        );
        assert!(
            t.contains("import run-a failed\n  the source refused the key\n"),
            "{t}"
        );
        assert!(t.contains("import run-b queued\n"), "{t}");
    }

    /// `pigeon status` prints a scan's figures and its largest top-level prefixes, and a moving
    /// run's time left from the latest scan of its source (plan.md V0).
    #[test]
    fn status_prints_a_scan_and_a_run_s_time_left() {
        let mut sc = pigeon_content_manifest::Scan::default();
        sc.add("2024/a.jpg", "", 25_000, false);
        sc.add("2025/b.mov", "", 40 << 20, true);
        let st = serde_json::json!({
            "space": "rough-pear", "worker": "0.3.12", "routes": "v1:aa", "proposals": [],
            "runs": [
                {"run": "run-b", "status": "running", "eta_s": 7_500},
                {"run": "scan-a", "status": "done", "scan": sc}
            ]
        });
        let t = super::status_text(&st, "0.3.12", "v1:aa", 160_000);
        assert!(
            t.contains("import run-b running\n  about 2 h 5 min left"),
            "{t}"
        );
        assert!(
            t.contains("import scan-a done\n  scan: 2 objects, 42.0 MB; 1 over 16 MiB"),
            "{t}"
        );
        assert!(t.contains("    2025/: 1 objects, 41.9 MB\n"), "{t}");
    }

    /// `pigeon status` lists an approval held under a grant with its time left, and the grants;
    /// `approve-delegated` says when it runs.
    #[test]
    fn status_shows_held_approvals_and_grants() {
        let st = serde_json::json!({
            "space": "rough-pear", "worker": "0.6.0", "routes": "v1:aa",
            "proposals": [{
                "id": "00ab", "created_ms": 0, "by": "ai-agent:planner", "word": "held",
                "write": "buckets.hydrate.start", "lines": [], "kinds": [],
                "held": {"by": "ai-agent:executor", "grant": "grant-1", "until_ms": 900_000},
            }],
            "grants": [
                {"id": "grant-1", "delegate": "ai-agent:executor", "uses_left": 2,
                 "expires_ms": 3_600_000, "stands": true, "revoked_ms": null},
                {"id": "grant-0", "delegate": "ai-agent:executor", "uses_left": 1,
                 "expires_ms": 3_600_000, "stands": false, "revoked_ms": 10},
            ],
        });
        let t = super::status_text(&st, "0.6.0", "v1:aa", 120_000);
        assert!(
            t.contains(
                "  held: approved for the owner by ai-agent:executor under grant grant-1; runs in \
             13 min unless stopped\n"
            ),
            "{t}"
        );
        assert!(t.contains("grant grant-1 for ai-agent:executor: 2 use(s) left, 58 min left\n"));
        assert!(t.contains("grant grant-0 for ai-agent:executor: revoked\n"));
        let a = serde_json::json!({"id": "00ab", "by": "ai-agent:executor", "grant": "grant-1",
                                   "held_until_ms": 900_000});
        assert_eq!(
            super::delegated_text(&a, 0),
            "proposal 00ab approved for the owner by ai-agent:executor under grant grant-1: \
             held, it runs in 15 min unless the owner stops it\n"
        );
    }

    /// `pigeon status` says whether the Worker that answers is the one pinned, and each
    /// A read that failed is said under the read's age, with its reason.
    #[test]
    fn status_says_why_the_last_read_failed() {
        let st = serde_json::json!({
            "space": "rough-pear",
            "worker": "0.17.5",
            "routes": "v1:aa",
            "read_at_ms": 40_000,
            "read_failed": {"at_ms": 90_000, "reason": "error[cloud.tokens.group]: no `Artifacts Read` permission group\n"},
            "proposals": [],
        });
        let t = super::status_text(&st, "0.17.5", "v1:aa", 100_000);
        assert!(
            t.contains(
                "the account was read 60 s ago\nthe last read failed 10 s ago: \
                 error[cloud.tokens.group]: no `Artifacts Read` permission group\n"
            ),
            "{t}"
        );
    }

    /// proposal's state with its changes, the unchanged lines counted by their kind.
    #[test]
    fn status_reads_against_the_pins() {
        let st = serde_json::json!({
            "space": "rough-pear",
            "worker": "0.3.12",
            "routes": "v1:aa",
            "read_at_ms": 40_000,
            "proposals": [
                {"id": "00bb", "created_ms": 0, "by": "cli", "word": "failed",
                 "lines": ["bucket b is as it should be", "upload", "custom domain d is as it should be"],
                 "kinds": ["unchanged", "change", "unchanged"],
                 "outcome": {"reason": "the plan changed"}},
            ],
        });
        let t = super::status_text(&st, "0.3.12", "v1:bb", 100_000);
        assert_eq!(
            t,
            "space rough-pear answers: runtime 0.3.12 (as pinned), routes v1:aa (the \
             repository has v1:bb)\nthe account was read 60 s ago\nproposal 00bb (1 min ago, \
             by cli): failed: the plan changed\n  upload\n  unchanged: 2 resource(s)\n"
        );

        // A capability write: its kind, then its card's lines.
        let st = serde_json::json!({
            "space": "rough-pear", "worker": "0.3.12", "routes": "v1:bb", "read_at_ms": null,
            "proposals": [
                {"id": "00cc", "created_ms": 100_000, "by": "owner", "word": "applied",
                 "write": "buckets.hydrate.start",
                 "lines": ["Hydrate the space from a bucket's objects", "field run = run-1"],
                 "kinds": ["buckets.hydrate.start", "field"],
                 "outcome": {"reason": "queued for Importer: run run-1"}},
            ],
        });
        let t = super::status_text(&st, "0.3.12", "v1:bb", 100_000);
        assert!(
            t.ends_with(
                "proposal 00cc (0 min ago, by owner): applied: queued for Importer: run \
                 run-1\n  write buckets.hydrate.start\n  Hydrate the space from a bucket's objects\n  field run \
                 = run-1\n"
            ),
            "{t}"
        );
    }

    /// `pigeon status` names a proposer key by its label before its id (plan.md I3), so an
    /// agent's proposals are told apart from the owner's; a Worker before the label, or a key
    /// with none, shows the id as before.
    #[test]
    fn status_names_a_proposer_key_by_its_label() {
        let st = serde_json::json!({
            "space": "home-b", "worker": "0.8.1", "routes": "v1:aa",
            "proposals": [
                {"id": "00aa", "created_ms": 0, "by": "dea7f4ebe1e6", "by_label": "claude",
                 "word": "waiting", "write": "buckets.hydrate.start"},
                {"id": "00bb", "created_ms": 0, "by": "0123456789ab", "word": "applied"},
                {"id": "00cc", "created_ms": 0, "by": "owner", "by_label": null,
                 "word": "applied"}
            ]
        });
        let t = super::status_text(&st, "0.8.1", "v1:aa", 0);
        assert!(
            t.contains("proposal 00aa (0 min ago, by claude (dea7f4ebe1e6)): waiting\n"),
            "{t}"
        );
        assert!(t.contains("proposal 00bb (0 min ago, by 0123456789ab): applied\n"));
        assert!(t.contains("proposal 00cc (0 min ago, by owner): applied\n"));
    }

    /// `pigeon status` for a zone lender (plan.md L4): when the registry's delegations were
    /// fetched and how many are in force, then each lease's last message, so the owner sees
    /// an old address go quiet.
    #[test]
    fn status_shows_the_delegations_and_each_lease_s_last_message() {
        let st = serde_json::json!({
            "space": "rough-pear", "worker": "0.12.1", "routes": "v1:aa", "read_at_ms": 0,
            "proposals": [],
            "delegations": {"fetched_ms": 0, "tried_ms": 600_000, "in_force": 2,
                            "error": "the registry's statements do not verify"},
            "leases": [
                {"host": "rough-pear.example-b.test", "to": "rough-pear",
                 "for": ["site", "mail"], "last_mail_ms": 540_000},
                {"host": "soft-plum.example-b.test", "to": "soft-plum", "for": [],
                 "last_mail_ms": null},
            ],
        });
        let t = super::status_text(&st, "0.12.1", "v1:aa", 600_000);
        assert!(
            t.contains(
                "delegations: 2 in force, fetched 10 min ago\n  the last fetch kept the set \
                 before: the registry's statements do not verify\n"
            ),
            "{t}"
        );
        assert!(
            t.contains(
                "lease rough-pear.example-b.test to rough-pear (site, mail): last message 1 \
                 min ago\n"
            ),
            "{t}"
        );
        assert!(
            t.contains("lease soft-plum.example-b.test to soft-plum (nothing): no message yet\n"),
            "{t}"
        );
        // Not fetched yet: nothing the registry names is served.
        let mut none = st.clone();
        none["delegations"] = serde_json::json!({"in_force": 0});
        let t = super::status_text(&none, "0.12.1", "v1:aa", 600_000);
        assert!(t.contains("delegations: not fetched yet"), "{t}");
        // A space that lends nothing shows neither.
        let t = super::status_text(
            &serde_json::json!({"space": "home-a", "worker": "0.12.1", "routes": "v1:aa"}),
            "0.12.1",
            "v1:aa",
            0,
        );
        assert!(!t.contains("delegations") && !t.contains("lease "), "{t}");
    }

    fn selection() -> serde_json::Map<String, serde_json::Value> {
        serde_json::json!({
            "source": "backblaze:home-a", "endpoint": "https://s3.example.test",
            "region": "us-west-004", "bucket": "photos-a", "prefix": "2024/",
            "key_id": "${SOURCE_KEY_ID}", "secret": "${SOURCE_SECRET}",
        })
        .as_object()
        .unwrap()
        .clone()
    }

    /// `pigeon hydrate start`'s arguments make the console's start form for the same fields
    /// (plan.md I2): the selection's source, then the flags; and so the same job and subject
    /// as the console's Check and Propose (`runtime.transport::imports`, which both call).
    #[test]
    fn import_start_makes_the_console_s_form_and_job() {
        use pigeon_buckets_hydrate::{DestSpec, JobSpec};
        use pigeon_web_console::host::imports::StartForm;
        let a = super::import::command::HostedStartArgs {
            dry_run: true,
            prefix: Some("2024/06/".into()),
            minutes: Some(45),
            skip_over_mib: Some(64),
            max_depth: Some(1),
            max_entries: Some(100),
            reason: "a dry run first".into(),
            ..Default::default()
        };
        let form = super::import::command::hosted_form(&selection(), &a);
        // As the console's page sends it for the same fields.
        let console = StartForm {
            dry_run: true,
            prefix: "2024/06/".into(),
            max_minutes: Some(45),
            skip_over_mib: Some(64),
            max_depth: Some(1),
            max_entries: Some(100),
            reason: "a dry run first".into(),
            ..StartForm::from_options(&selection())
        };
        assert_eq!(form, console);
        // Without flags: the selection's prefix and 60 minutes, as the console's form opens.
        let plain = super::import::command::hosted_form(&selection(), &Default::default());
        assert_eq!(plain, StartForm::from_options(&selection()));
        assert_eq!(plain.max_minutes, Some(60));

        let account = "00000000000000000000000000000001";
        let settings = pigeon_spaces::host::HostSettings::parse(
            pigeon_spaces::host::PATH,
            "runtime = \"0.8.1\"\nconsole = true\ncompatibility_date = \"2026-11-01\"\n\n\
             [buckets]\nsite = \"home-b-site\"\n\
             data = \"home-b-data\"\naudit = \"home-b-audit\"\n",
        )
        .unwrap();
        let env = pigeon_kit::Env::test();
        let (job, answer, subject) = pigeon_runtime_transport::imports::check_start(
            &form, "home-b", account, &settings, &env,
        )
        .unwrap();
        let mut want = JobSpec {
            run: job.run.clone(),
            space: "home-b".into(),
            source: serde_json::from_value(serde_json::json!({
                "kind": "s3", "account": "backblaze:home-a", "endpoint": "https://s3.example.test",
                "region": "us-west-004", "bucket": "photos-a", "prefix": "2024/06/",
            }))
            .unwrap(),
            dest: DestSpec {
                endpoint: format!("https://{account}.r2.cloudflarestorage.com"),
                bucket: "home-b-data".into(),
            },
            dry_run: true,
            max_minutes: Some(45),
            skip_over: Some(64 << 20),
            ..JobSpec::default()
        };
        want.limits.max_depth = 1;
        want.limits.max_entries = 100;
        assert_eq!(job, want);
        assert!(
            job.run.contains("-backblaze-home-a-photos-a-"),
            "{}",
            job.run
        );
        assert_eq!(subject.to.to_string(), "home-b:buckets.hydrate.start");
        let text = super::import::command::hosted_check_text(&job, &answer);
        assert!(
            text.starts_with(&format!("run {} (dry run)\n", job.run)),
            "{text}"
        );
        assert!(
            text.contains(
                "  from bucket photos-a of backblaze:home-a at https://s3.example.test \
                 (us-west-004), keys under 2024/06/\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("  into bucket home-b-data at https://"),
            "{text}"
        );
        assert!(
            text.contains("  lists from the start\n  stops by itself"),
            "{text}"
        );
        assert!(text.contains("  skips objects over 64 MiB\n"), "{text}");
        assert!(!text.contains("SOURCE_SECRET"), "{text}");

        // `--shards` (plan.md T4): in the form, the job and its subject, and said before it is
        // proposed.
        let sharded = super::import::command::HostedStartArgs {
            shards: Some(4),
            ..a.clone()
        };
        let form = super::import::command::hosted_form(&selection(), &sharded);
        assert_eq!(form.shards, Some(4));
        let (job, answer, subject) = pigeon_runtime_transport::imports::check_start(
            &form, "home-b", account, &settings, &env,
        )
        .unwrap();
        assert_eq!(job.shards, Some(4));
        assert_eq!(subject.change["shards"], 4);
        let text = super::import::command::hosted_check_text(&job, &answer);
        assert!(text.contains("  in 4 shards stepped together"), "{text}");

        // `--drop-archives`: the job's `keep_archives` false, in its subject, and said; without
        // it the job keeps archives as the console's form does.
        let (job, _, _) = super::import::command::hosted_start(
            &super::import::command::hosted_form(&selection(), &a),
            &a,
            "home-b",
            account,
            &settings,
            &env,
        )
        .unwrap();
        assert!(job.keep_archives);
        assert!(!super::import::command::hosted_check_text(&job, &answer).contains("not_kept"));
        let drop = super::import::command::HostedStartArgs {
            drop_archives: true,
            ..a.clone()
        };
        let form = super::import::command::hosted_form(&selection(), &drop);
        let (job, answer, subject) =
            super::import::command::hosted_start(&form, &drop, "home-b", account, &settings, &env)
                .unwrap();
        assert!(!job.keep_archives);
        assert_eq!(subject.change["keep_archives"], false);
        let text = super::import::command::hosted_check_text(&job, &answer);
        assert!(
            text.contains("zip's own bytes") && text.contains("(not_kept)"),
            "{text}"
        );

        // `--only-over-mib` (0.21.11): the job's `only_over` in bytes, in its subject (so it
        // is approved), split into every shard, and said; without it, none.
        assert_eq!(job.only_over, None);
        let big = super::import::command::HostedStartArgs {
            only_over_mib: Some(256),
            shards: Some(4),
            dry_run: false,
            ..a.clone()
        };
        let form = super::import::command::hosted_form(&selection(), &big);
        let (job, answer, subject) =
            super::import::command::hosted_start(&form, &big, "home-b", account, &settings, &env)
                .unwrap();
        assert_eq!(job.only_over, Some(256 << 20));
        assert_eq!(subject.change["only_over"], 256u64 << 20);
        assert_eq!(answer["picks_up"], true);
        assert!(
            job.shards(4)
                .unwrap()
                .iter()
                .all(|s| s.only_over == Some(256 << 20))
        );
        assert!(job.takes("2024/06/a.mov", (256 << 20) + 1));
        assert!(!job.takes("2024/06/a.mov", 256 << 20));
        let text = super::import::command::hosted_check_text(&job, &answer);
        assert!(
            text.contains("  picks up only the objects larger than it takes\n")
                && text.contains("  takes only objects over 256 MiB; the rest are passed over"),
            "{text}"
        );

        // `--scan` (plan.md V0): in the form, the job and its subject, and said; refused as a
        // dry run.
        let scan = super::import::command::HostedStartArgs {
            scan: true,
            dry_run: false,
            ..a.clone()
        };
        let form = super::import::command::hosted_form(&selection(), &scan);
        assert!(form.scan);
        let (job, answer, subject) = pigeon_runtime_transport::imports::check_start(
            &form, "home-b", account, &settings, &env,
        )
        .unwrap();
        assert!(job.scan);
        assert_eq!(subject.change["scan"], true);
        let text = super::import::command::hosted_check_text(&job, &answer);
        assert!(
            text.contains(" (scan)\n") && text.contains("reads none"),
            "{text}"
        );
        let dry = super::import::command::hosted_form(
            &selection(),
            &super::import::command::HostedStartArgs {
                dry_run: true,
                ..scan.clone()
            },
        );
        assert!(
            pigeon_runtime_transport::imports::check_start(
                &dry, "home-b", account, &settings, &env
            )
            .is_err()
        );
    }

    /// Named keys (0.22.1): `--key` and `--keys`'s lines, sorted and each once, under the
    /// selection's prefix, refused with what picks otherwise; over `MAX_KEYS` several runs,
    /// `-p1` …; the printed job lists the first 20 and counts the rest. A missing scan is in
    /// its subject.
    #[test]
    fn named_keys_and_a_missing_scan_make_their_jobs() {
        use super::import::command::{
            HostedStartArgs, hosted_check_text, hosted_form, hosted_starts, named_keys,
        };
        let account = "00000000000000000000000000000001";
        let settings = pigeon_spaces::host::HostSettings::parse(
            pigeon_spaces::host::PATH,
            "runtime = \"0.8.1\"\nconsole = true\ncompatibility_date = \"2026-11-01\"\n\n\
             [buckets]\nsite = \"home-b-site\"\n\
             data = \"home-b-data\"\naudit = \"home-b-audit\"\n",
        )
        .unwrap();
        let env = pigeon_kit::Env::test();
        let a = HostedStartArgs {
            keys: vec!["2024/b.jpg".into(), "2024/a.jpg".into()],
            drop_archives: true,
            ..Default::default()
        };
        let keys = named_keys(&a, Some("# from a run\n2024/c.jpg\n\n2024/a.jpg\r\n"));
        assert_eq!(keys, ["2024/a.jpg", "2024/b.jpg", "2024/c.jpg"]);
        let form = hosted_form(&selection(), &a);
        let starts = hosted_starts(&form, &a, &keys, "home-b", account, &settings, &env).unwrap();
        assert_eq!(starts.len(), 1);
        let (job, answer, subject) = &starts[0];
        assert_eq!(job.keys.as_deref(), Some(keys.as_slice()));
        assert!(!job.keep_archives);
        assert_eq!(subject.change["keys"][2], "2024/c.jpg");
        let text = hosted_check_text(job, answer);
        assert!(
            text.contains("reads exactly 3 named keys") && text.contains("    2024/c.jpg\n"),
            "{text}"
        );

        for bad in [
            HostedStartArgs {
                prefix: Some("2024/".into()),
                ..a.clone()
            },
            HostedStartArgs {
                only_over_mib: Some(1),
                ..a.clone()
            },
            HostedStartArgs {
                skip_over_mib: Some(1),
                ..a.clone()
            },
            HostedStartArgs {
                scan: true,
                ..a.clone()
            },
            HostedStartArgs {
                missing: true,
                ..a.clone()
            },
        ] {
            let f = hosted_form(&selection(), &bad);
            assert!(hosted_starts(&f, &bad, &keys, "home-b", account, &settings, &env).is_err());
        }
        let outside = vec!["2023/a.jpg".to_owned()];
        let e = hosted_starts(&form, &a, &outside, "home-b", account, &settings, &env).unwrap_err();
        assert!(e.contains("not under the selection's prefix"), "{e}");

        // Sharded, and over `MAX_KEYS`: several runs, each printed with its first 20 keys.
        let max = pigeon_buckets_hydrate::MAX_KEYS;
        let many: Vec<String> = (0..max + 30).map(|i| format!("2024/{i:06}.jpg")).collect();
        let sharded = HostedStartArgs {
            shards: Some(4),
            ..a.clone()
        };
        let form = hosted_form(&selection(), &sharded);
        let starts =
            hosted_starts(&form, &sharded, &many, "home-b", account, &settings, &env).unwrap();
        assert_eq!(starts.len(), 2);
        assert!(starts[0].0.run.ends_with("-p1") && starts[1].0.run.ends_with("-p2"));
        assert_eq!(starts[0].0.keys.as_ref().unwrap().len(), max);
        assert_eq!(starts[1].0.shards, Some(4));
        let text = hosted_check_text(&starts[0].0, &starts[0].1);
        assert!(text.contains("    … and 9980 more\n"), "{text}");
        assert_eq!(text.matches("\n    2024/").count(), 20);

        // `--missing`: a missing scan, in its subject; not a dry run.
        let m = HostedStartArgs {
            missing: true,
            shards: Some(2),
            ..Default::default()
        };
        let form = hosted_form(&selection(), &m);
        let starts = hosted_starts(&form, &m, &[], "home-b", account, &settings, &env).unwrap();
        let (job, answer, subject) = &starts[0];
        assert!(job.missing && subject.change["missing"] == true && answer["missing"] == true);
        assert!(job.seen_in.is_empty(), "no imported bucket, none counted");
        // With an imported bucket (0.22.3), a missing scan also counts its sightings.
        let imported = pigeon_spaces::host::HostSettings::parse(
            pigeon_spaces::host::PATH,
            "runtime = \"0.8.1\"\nconsole = true\ncompatibility_date = \"2026-11-01\"\n\n\
             [buckets]\nsite = \"home-b-site\"\ndata = \"home-b-data\"\n\
             audit = \"home-b-audit\"\nimported = [\"home-b-temp-copy\"]\n",
        )
        .unwrap();
        let starts = hosted_starts(&form, &m, &[], "home-b", account, &imported, &env).unwrap();
        assert_eq!(
            starts[0].0.seen_in,
            [pigeon_buckets_hydrate::SeenIn {
                account: "r2:home-b".into(),
                bucket: "home-b-temp-copy".into(),
            }]
        );
        assert_eq!(
            starts[0].2.change["seen_in"][0]["bucket"],
            "home-b-temp-copy"
        );
        assert!(hosted_check_text(job, answer).contains(" (missing scan)\n"));
        let dry = HostedStartArgs {
            dry_run: true,
            ..m.clone()
        };
        let form = hosted_form(&selection(), &dry);
        assert!(hosted_starts(&form, &dry, &[], "home-b", account, &settings, &env).is_err());
    }

    /// What `hydrate failures` and `retry` print.
    #[test]
    fn failures_and_a_retry_print_their_keys_and_proposals() {
        use pigeon_web_console::host::imports::{Failures, manifest::Failure};
        let f = Failures {
            run: "r1".into(),
            failures: vec![Failure {
                key: "2024/a.jpg".into(),
                size: 2048,
                problem: "buckets.s3.answer: 500".into(),
            }],
            counted: 3,
            listed: 1,
            complete: false,
        };
        let t = super::failures_text(&f);
        assert!(
            t.starts_with("run r1: 3 failures counted, 1 key listed (not every one"),
            "{t}"
        );
        assert!(
            t.contains("  2024/a.jpg  2.0 KB  buckets.s3.answer: 500\n"),
            "{t}"
        );
        let answer = serde_json::json!({
            "run": "r1", "keys": 2, "complete": true, "missing": false,
            "proposals": [{"id": "00aa", "write": "buckets.hydrate.start", "digest": "v1:aa",
              "expires_ms": 5, "lines": ["Hydrate"], "run": "r2", "keys": 2}],
        });
        let t = super::retry_text(&answer, "the owner's passkey");
        assert!(
            t.starts_with(
                "2 failed keys of run r1 proposed again\nrun r2 reads 2 keys:\nproposal 00aa"
            ),
            "{t}"
        );
        let answer = serde_json::json!({
            "run": "r1", "keys": 10003, "complete": true, "missing": true, "parts": 2,
            "part": 2, "proposals": [],
        });
        assert!(
            super::retry_text(&answer, "the owner's passkey")
                .starts_with("10003 missing keys of run r1, part 2 of 2 proposed again\n")
        );
    }

    /// `start` and `restart` propose a hosted run; anything else after `hydrate` is still a
    /// run here, from a folder or a bucket. `import` is no longer its name.
    #[test]
    fn hydrate_start_proposes_and_a_folder_still_runs_here() {
        use super::import::command::ImportSub;
        use clap::Parser as _;
        let parse = |args: &[&str]| match super::Cli::try_parse_from(args).unwrap().command {
            super::Command::Hydrate(a) => *a,
            _ => panic!("not hydrate"),
        };
        let a = parse(&[
            "pigeon",
            "hydrate",
            "start",
            "--dry-run",
            "--minutes",
            "30",
            "--yes",
        ]);
        let Some(ImportSub::Start(s)) = a.sub else {
            panic!("not a hosted start");
        };
        assert!(s.dry_run && s.yes && s.minutes == Some(30));
        let a = parse(&["pigeon", "hydrate", "start", "--shards", "4"]);
        assert!(matches!(a.sub, Some(ImportSub::Start(s)) if s.shards == Some(4)));
        let a = parse(&["pigeon", "hydrate", "start", "--scan"]);
        assert!(matches!(a.sub, Some(ImportSub::Start(s)) if s.scan));
        let a = parse(&["pigeon", "hydrate", "start", "--drop-archives"]);
        assert!(matches!(a.sub, Some(ImportSub::Start(s)) if s.drop_archives));
        let a = parse(&["pigeon", "hydrate", "start", "--only-over-mib", "256"]);
        assert!(matches!(a.sub, Some(ImportSub::Start(s)) if s.only_over_mib == Some(256)));
        // Named keys, a missing scan, failures and retry (0.22.1).
        let a = parse(&[
            "pigeon",
            "hydrate",
            "start",
            "--key",
            "2024/a.jpg",
            "--key",
            "2024/b.jpg",
            "--keys",
            "keys.txt",
            "--shards",
            "2",
        ]);
        assert!(matches!(a.sub, Some(ImportSub::Start(s))
            if s.keys == ["2024/a.jpg", "2024/b.jpg"]
                && s.keys_file.as_deref() == Some(std::path::Path::new("keys.txt"))));
        let a = parse(&["pigeon", "hydrate", "start", "--missing", "--shards", "8"]);
        assert!(matches!(a.sub, Some(ImportSub::Start(s)) if s.missing));
        let a = parse(&["pigeon", "hydrate", "failures", "r1", "--out", "k.txt"]);
        assert!(
            matches!(a.sub, Some(ImportSub::Failures { run, out: Some(_), .. }) if run == "r1")
        );
        let a = parse(&[
            "pigeon",
            "hydrate",
            "retry",
            "r1",
            "--minutes",
            "30",
            "--shards",
            "4",
            "--yes",
        ]);
        assert!(
            matches!(a.sub, Some(ImportSub::Retry { run, minutes: Some(30), shards: Some(4), yes: true, .. }) if run == "r1")
        );
        let a = parse(&["pigeon", "hydrate", "restart", "20261211-run"]);
        assert!(matches!(a.sub, Some(ImportSub::Restart { run, .. }) if run == "20261211-run"));
        let a = parse(&["pigeon", "hydrate", "./start", "--dry-run"]);
        assert!(a.sub.is_none() && a.start.from.as_deref() == Some("./start"));
        let a = parse(&["pigeon", "hydrate", "s3://photos-a/2024/"]);
        assert!(a.sub.is_none() && a.start.from.as_deref() == Some("s3://photos-a/2024/"));
        // `import` is the bucket copy's again (plan.md S4).
        assert!(matches!(
            super::Cli::try_parse_from(["pigeon", "import", "start"])
                .unwrap()
                .command,
            super::Command::Import(super::copy::CopyCommand::Start { .. })
        ));
    }

    #[test]
    fn app_s_commands_parse() {
        use super::app::AppCommand;
        use clap::Parser as _;
        let app = |a: &[&str]| match super::Cli::try_parse_from(a).unwrap().command {
            super::Command::App(c) => c,
            _ => panic!("not app: {a:?}"),
        };
        assert!(matches!(
            app(&["pigeon", "app", "check"]),
            AppCommand::Check
        ));
        assert!(matches!(
            app(&["pigeon", "app", "identity", "--yes"]),
            AppCommand::Identity { yes: true, .. }
        ));
        let commit = "a".repeat(40);
        assert!(matches!(
            app(&["pigeon", "app", "propose", "--source", &commit]),
            AppCommand::Propose { source, yes: false, .. } if source == commit
        ));
        assert!(matches!(
            app(&["pigeon", "app", "status"]),
            AppCommand::Status { origin: None }
        ));
    }

    #[test]
    fn dehydrate_s_commands_parse() {
        use super::dehydrate::DehydrateCommand;
        use clap::Parser as _;
        let parse = |a: &[&str]| match super::Cli::try_parse_from(a).unwrap().command {
            super::Command::Dehydrate(c) => c,
            _ => panic!("not dehydrate: {a:?}"),
        };
        match parse(&[
            "pigeon",
            "dehydrate",
            "start",
            "--mode",
            "verify",
            "--dry-run",
            "--shards",
            "4",
            "--minutes",
            "60",
            "--only",
            "blobs.txt",
            "--reason",
            "a first pass",
            "--yes",
        ]) {
            DehydrateCommand::Start {
                mode,
                dry_run,
                shards,
                minutes,
                only,
                yes,
                ..
            } => {
                assert_eq!(mode, "verify");
                assert!(dry_run && yes);
                assert_eq!((shards, minutes), (Some(4), Some(60)));
                assert_eq!(only.unwrap().to_str(), Some("blobs.txt"));
            }
            c => panic!("{c:?}"),
        }
        assert!(matches!(
            parse(&["pigeon", "dehydrate", "status"]),
            DehydrateCommand::Status { run: None, .. }
        ));
        for sub in ["stop", "resume", "restore"] {
            parse(&["pigeon", "dehydrate", sub, "r1"]);
        }
    }

    #[test]
    fn transcode_s_commands_parse() {
        use super::transcode::TranscodeCommand as T;
        use clap::Parser as _;
        let parse = |a: &[&str]| match super::Cli::try_parse_from(a).unwrap().command {
            super::Command::Transcode(c) => c,
            _ => panic!("not transcode: {a:?}"),
        };
        let all = "pigeon transcode start --dry-run --kind video --kind audio --shards 4 \
                   --minutes 60 --max-files 500 --max-bytes 9 --max-size 8 --reason r --yes";
        match parse(&all.split_whitespace().collect::<Vec<_>>()) {
            T::Start {
                dry_run: true,
                kinds,
                shards: Some(4),
                minutes: Some(60),
                max_files: Some(500),
                max_bytes: Some(9),
                max_size: Some(8),
                yes: true,
                ..
            } => assert_eq!(kinds, ["video", "audio"]),
            other => panic!("{other:?}"),
        }
        assert!(super::Cli::try_parse_from(["pigeon", "transcode", "start"]).is_err());
        assert!(matches!(
            parse(&["pigeon", "transcode", "status"]),
            T::Status { run: None, .. }
        ));
        assert!(matches!(
            parse(&["pigeon", "transcode", "stop", "r1"]),
            T::Stop { run, .. } if run == "r1"
        ));
        assert!(matches!(
            parse(&["pigeon", "transcode", "resume", "r1", "--minutes", "30"]),
            T::Resume { run, minutes: Some(30), .. } if run == "r1"
        ));
    }

    #[test]
    fn export_s_commands_parse() {
        use super::export::ExportCommand;
        use clap::Parser as _;
        let parse = |a: &[&str]| match super::Cli::try_parse_from(a).unwrap().command {
            super::Command::Export(c) => c,
            _ => panic!("not export: {a:?}"),
        };
        match parse(&[
            "pigeon",
            "export",
            "start",
            "--dry-run",
            "--source",
            "home-a-data",
            "--prefix",
            "2024/",
            "--dest-prefix",
            "from-r2/2024/",
            "--shards",
            "4",
            "--minutes",
            "60",
            "--max-bytes",
            "1000",
            "--accept-retention",
            "--reason",
            "a copy off Cloudflare",
            "--yes",
        ]) {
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
                origin,
            } => {
                assert!(dry_run && accept_retention && yes);
                assert_eq!(source.as_deref(), Some("home-a-data"));
                assert_eq!(prefix.as_deref(), Some("2024/"));
                assert_eq!(dest_prefix.as_deref(), Some("from-r2/2024/"));
                assert_eq!(
                    (shards, minutes, max_bytes),
                    (Some(4), Some(60), Some(1000))
                );
                assert_eq!(reason, "a copy off Cloudflare");
                assert_eq!(origin, None);
            }
            other => panic!("{other:?}"),
        }
        // A start says why.
        assert!(super::Cli::try_parse_from(["pigeon", "export", "start"]).is_err());
        match parse(&["pigeon", "export", "start", "--reason", "r"]) {
            ExportCommand::Start {
                dry_run,
                yes,
                shards,
                ..
            } => assert!(!dry_run && !yes && shards.is_none()),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            parse(&["pigeon", "export", "status"]),
            ExportCommand::Status { run: None, .. }
        ));
        assert!(matches!(
            parse(&["pigeon", "export", "status", "r1"]),
            ExportCommand::Status { run: Some(r), .. } if r == "r1"
        ));
        assert!(matches!(
            parse(&["pigeon", "export", "stop", "r1"]),
            ExportCommand::Stop { run, .. } if run == "r1"
        ));
        assert!(matches!(
            parse(&["pigeon", "export", "resume", "r1", "--minutes", "30"]),
            ExportCommand::Resume { run, minutes: Some(30), .. } if run == "r1"
        ));
        assert!(matches!(
            parse(&["pigeon", "export", "compare", "r1"]),
            ExportCommand::Compare { run, .. } if run == "r1"
        ));
        assert!(super::Cli::try_parse_from(["pigeon", "export", "stop"]).is_err());
    }
}
