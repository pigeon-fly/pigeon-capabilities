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
//!   from their own platform's console) and the Worker's executor applies it.
//! - `apply --plan plan.json`: a bootstrap: read and plan again, refuse unless the digest is
//!   the one given, then run it on the run's key.
//! - `enrol`: for a space with a console page (`console = true`), after its first apply: a
//!   one-time enrolment code for the first passkey (printed once, to the owner), its hash put
//!   into the Worker as `ENROL`, and the console's first state written where the host keeps
//!   its objects. A headless console has no passkeys: refused.
//! - `lend-key`: the lending key's public half, which a borrower pins.
//! - `status`: for a space with a console, headless or not: the Worker's version and the
//!   proposals' outcomes.
//! - `trust-key`: for a space with `federation = true`, the `[[trust]]` row another platform's
//!   home record holds for this one: its platform, home space, issuer and the trust key's id
//!   and public half (from the executor's snapshot, or with `--direct` the account).
//! - `proposer-key new [--label <text>]`: for a space with a console and `federation = true`
//!   (headless, typically): a proposer key made here from the OS's randomness and printed
//!   once, and the request (`web.console`'s `ProposerRequest`, only the key's hash) the owner
//!   pastes into an approver's console under this space; that owner's passkey issues it.
//! - `convert-host`: a host's old `host/host.toml` as `.pigeon/host.toml`, once.
//!
//! The Worker uploaded is the runtime's released bundle: the version `.pigeon/host.toml`
//! names (`runtime`), checked against its pinned digest (`bundle`); `--bundle <dir>` or
//! `PIGEON_BUNDLE` gives the files instead.
//!
//! Environment: `CLOUDFLARE_API_TOKEN` (never printed; a placeholder the session's proxy
//! replaces when unset), `CLOUDFLARE_ACCOUNT_ID` (for a `home` record whose settings name no
//! account), `FORWARD_TO`, `PIGEON_PROPOSE_KEY`.

mod http;
mod site;

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};
use clap::{Parser, Subcommand};
use pigeon_cloud_cloudflare::machine::Key;
use pigeon_cloud_cloudflare::machine::executor::BOOTSTRAP_KEY;
use pigeon_cloud_cloudflare::machine::read::ReadAccount;
use pigeon_cloud_cloudflare::machine::run::RunPlan;
use pigeon_kit::declare::Offer;
use pigeon_kit::{Day, Env};
use pigeon_runtime_transport::console::{Snapshot, bundle_digest, space_texts};
use pigeon_runtime_transport::{ApiObjects, Keys, Memory, Runner};
use pigeon_spaces::host::{HostSettings, OLD_PATH, PATH};
use pigeon_spaces_host::{Read, Space};
use pigeon_spaces_plan::host::proposal::{Inputs, Submitted};
use pigeon_spaces_plan::host::run::{
    Authorization, BUNDLE_FILES, BundleRef, ModuleRef, RELEASE_FILE, Release, check_approved,
    content_type,
};
use pigeon_spaces_plan::host::{HostPlan, Stage};
use serde::Deserialize;
use serde_json::{Value, json};

use pigeon_identity_passkeys::b64url;
use pigeon_runtime_transport::console::{PROPOSE_KEY_ENV, PROPOSER_PREFIXES};
use pigeon_web_console::host::{self, federation::ProposerRequest};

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
    /// Plan, stage the artifacts and send the proposal for the owner's approval.
    Propose(Args),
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
    /// Print the `[[trust]]` row another platform pins for this space's trust key.
    TrustKey(Args),
    /// Print what the space's console answers now: the runtime version and route table of the
    /// Worker that answers (against .pigeon/host.toml and the record), and the newest
    /// proposals with their outcomes. Read with the proposer key.
    Status(Args),
    /// Proposer keys issued from an approver's console on another platform.
    #[command(subcommand)]
    ProposerKey(ProposerKeyCommand),
    /// Print this build's release.json: the runtime's version and the capabilities its Worker
    /// runs inline, at their versions (plan.md D1). Written into each release folder.
    ReleaseJson,
    /// Write .pigeon/host.toml from a host's old host/host.toml.
    ConvertHost {
        /// The runtime's version the space runs.
        #[arg(long)]
        runtime: String,
        /// That version's bundle digest.
        #[arg(long)]
        bundle: String,
        /// The space has a console (passkeys, proposals, the executor).
        #[arg(long)]
        console: bool,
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

/// What the runtime carries: `site` and `email.receive`, inline in the space's Worker.
pub fn offer() -> Offer {
    pigeon_spaces_host::offer(vec![
        pigeon_site::declaration(),
        pigeon_email_receive::declaration(),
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
    let settings_text = std::fs::read_to_string(root.join(PATH)).with_context(|| {
        format!("{PATH} (a host's old {OLD_PATH} converts with `pigeon convert-host`)")
    })?;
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
    site::build(
        &r.root,
        &table,
        &site.name,
        &settings(r).static_cache,
        &commit,
    )
    .map(Some)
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

/// A proposal's inputs from the repository, their bytes kept in `staged`.
struct Built {
    inputs: Inputs,
    staged: Memory,
    forward_to: Option<String>,
    notes: Vec<String>,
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
    let texts = space_texts(forward_to.as_deref(), &r.record_text, &r.settings_text);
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
    })
}

fn plan_with(r: &Repo, b: &Built, read: &Read, notes: Vec<String>) -> Result<HostPlan> {
    let mut all = b.notes.clone();
    all.extend(notes);
    r.space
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
    let plan = plan_with(r, b, &got.read, got.notes.clone())?;
    Ok((plan, got))
}

fn console(r: &Repo, args: &Args) -> Result<Console> {
    let origin = match (&args.origin, console_name(r)) {
        (Some(o), _) => o.clone(),
        (None, Some(name)) => format!("https://{name}"),
        (None, None) => bail!("the space has no name to reach its console on: pass --origin"),
    };
    Console::new(&origin)
}

/// The name a space's console is on: a borrower's lent name, a lender's primary zone (the
/// Worker's own, `runtime/worker` `space.rs`).
fn console_name(r: &Repo) -> Option<String> {
    match &settings(r).lender {
        Some(l) => Some(l.name.to_ascii_lowercase()),
        None => r.space.record.primary_zone().map(str::to_ascii_lowercase),
    }
}

/// The `[[trust]]` row another platform's home record holds for this space: the platform is
/// its name, the issuer that name's origin, and the key's id follows from the key.
fn trust_row(platform: &str, owner: &str, public: &str) -> String {
    let kid = pigeon_spaces::trust::key_id(public);
    format!(
        "[[trust]]\nplatform = \"{platform}\"\nowner = \"{owner}\"\nissuer = \
         \"https://{platform}\"\nkeys = [{{ kid = \"{kid}\", public = \"{public}\" }}]\n"
    )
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

/// The console's status in words: the Worker against what the repository pins, then one
/// line per proposal, newest first, with how its run ended.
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
            s(&p["by"]),
            s(&p["word"])
        ));
        if let Some(reason) = p["outcome"]["reason"].as_str() {
            out.push_str(&format!(": {reason}"));
        }
        out.push('\n');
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

/// The executor's read for planning `r`: when the record names zones the read did not look
/// for (a proposal adding the space's first zone), the executor is asked to look for them and
/// the read waited for, up to [`READ_WAIT`]. A zone still not there is not in the account, and
/// the plan says so.
async fn snapshot_for(c: &Console, r: &Repo) -> Result<Snapshot> {
    let s = snapshot(c).await?;
    let missing = missing_zones(r, &s);
    if missing.is_empty() {
        return Ok(s);
    }
    println!(
        "the account's read has no zone {}: asking the executor to look for it",
        missing.join(", ")
    );
    let _: Value = c
        .post(
            pigeon_runtime_transport::console::READ_PATH,
            &json!({ "zones": missing }),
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

#[tokio::main]
async fn main() -> Result<()> {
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
                let p = plan_with(&r, &b, &s.read, vec![])?;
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
        Command::Propose(args) => {
            let r = load(&root)?;
            if !settings(&r).runs_executor() {
                bail!("{PATH} names no console: `pigeon apply` a plan instead");
            }
            let b = built(&r, &args).await?;
            let c = console(&r, &args)?;
            let s = snapshot_for(&c, &r).await?;
            let plan = plan_with(&r, &b, &s.read, vec![])?;
            print_plan(&plan);
            if plan.stopped {
                bail!("the plan is stopped: nothing to propose");
            }
            if plan.changes().count() == 0 {
                println!("nothing to change: no proposal sent");
                return Ok(());
            }
            let hashes: Vec<String> = b.staged.0.keys().cloned().collect();
            let missing: Missing = c
                .post("/_pigeon/stage/missing", &json!({ "hashes": hashes }))
                .await?;
            for h in &missing.missing {
                let bytes = b.staged.0.get(h).cloned().context("a staged hash")?;
                let _: serde_json::Value =
                    c.post_bytes(&format!("/_pigeon/stage/{h}"), bytes).await?;
            }
            println!(
                "staged {} artifact(s) ({} already there)",
                missing.missing.len(),
                hashes.len() - missing.missing.len()
            );
            let p: Proposed = c
                .post(
                    "/_pigeon/console/proposals",
                    &Submitted {
                        inputs: b.inputs,
                        digest: plan.digest.clone(),
                    },
                )
                .await?;
            if p.digest != plan.digest {
                bail!(
                    "the Worker planned {} for proposal {}, not {}",
                    p.digest,
                    p.id,
                    plan.digest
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
                carries: r.space.carries(),
                read: got.read,
                ids: got.ids,
                site: b.inputs.site.clone(),
                bundle: b.inputs.bundle.clone(),
                texts: space_texts(b.forward_to.as_deref(), &r.record_text, &r.settings_text),
                leases: r.space.leases(today()).map_err(|p| anyhow!("{p}"))?,
                upload_last: None,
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
            let at = match (&s.lender, console_name(&r)) {
                (Some(_), Some(name)) => format!("https://{name}"),
                (None, Some(name)) => format!("https://{name}/console/"),
                (_, None) => format!("https://{}", r.space.record.id),
            };
            println!("enrolment code (one use, 30 minutes; not shown again):\n\n  {code}\n");
            println!(
                "Open {at}, choose \"Have an enrolment code?\", enter it and create the \
                 passkey when the browser asks."
            );
        }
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
            let st: Value = console(&r, &args)?
                .get(pigeon_runtime_transport::console::STATUS_PATH)
                .await?;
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
        Command::TrustKey(args) => {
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
            let platform = match (&s.lender, r.space.record.primary_zone()) {
                (Some(l), _) => l.name.clone(),
                (None, Some(z)) => z.to_owned(),
                (None, None) => bail!("the space has no name: it borrows none and owns no zone"),
            };
            print!("{}", trust_row(&platform, &r.space.record.id, &public));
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
        Command::ConvertHost {
            runtime,
            bundle,
            console,
        } => {
            let old = std::fs::read_to_string(root.join(OLD_PATH)).context(OLD_PATH)?;
            let text = pigeon_spaces::host::convert(&old, &runtime, &bundle, console)
                .map_err(|p| anyhow!("{p}"))?;
            let to = root.join(PATH);
            std::fs::write(&to, text).with_context(|| format!("writing {}", to.display()))?;
            println!("wrote {PATH}");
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
            rows += 1;
        }
        let folders = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().path().is_dir())
            .count();
        assert_eq!(rows, folders, "a row for every release folder");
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
        let row = super::trust_row("blue-fig.example.test", "blue-fig", &public);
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

    /// `pigeon status` says whether the Worker that answers is the one pinned, and each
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
    }
}
