//! `pigeon git …` and `pigeon land`: a space's git host in Artifacts (plan.md A2, A5), through
//! its console with the proposer key, found as `propose` finds it.
//!
//! - `git token --repo canonical|work --scope read|write [--ttl S]`: a git token, printed
//!   once with its remote. A write token for the canonical repository is proposed for the
//!   owner's passkey; this waits for the approval, then claims it (once, for at most an hour:
//!   the repository's seeding, plan.md A3).
//! - `git clone [dir]`: the canonical repository cloned, the work fork added as the remote
//!   `work`, and this command set as the clone's credential helper.
//! - `git credential get`: git's credential helper (`git config credential.helper "!pigeon
//!   git credential"`, with `credential.useHttpPath`): a read token for the canonical
//!   repository, a write token for the work fork, each for an hour. `store` and `erase` do
//!   nothing: nothing is kept.
//! - `land <branch>`: the work fork's `<branch>` landed on canonical `main` by fast-forward,
//!   or `behind` with `main`'s tip to rebase on.

use std::io::{BufRead, Write as _};
use std::path::Path;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use pigeon_cloud_cloudflare::artifacts::Scope;
use pigeon_runtime_transport::console::FEATURE_GIT;
use pigeon_runtime_transport::git::{
    LAND_PATH, LandAnswer, LandAsk, Landed, TOKEN_PATH, TokenAnswer, TokenAsk, Which,
};

use crate::http::Console;

/// How often a canonical write token's proposal is asked after, and for how long.
const CLAIM_POLL: Duration = Duration::from_secs(5);
const CLAIM_WAIT: Duration = Duration::from_secs(30 * 60);

#[derive(clap::Subcommand)]
pub enum GitCommand {
    /// Print a git token for the canonical repository or the work fork, and its remote. A
    /// write token for the canonical repository is proposed for the owner's passkey and
    /// waited for; it is for seeding the repository, once.
    Token {
        #[arg(long, value_parser = which)]
        repo: Which,
        #[arg(long, value_parser = scope)]
        scope: Scope,
        /// Seconds: at most a day for a read, an hour for a write (default an hour).
        #[arg(long)]
        ttl: Option<u64>,
        /// Where the console answers (default: https://<the lent name>).
        #[arg(long)]
        origin: Option<String>,
    },
    /// Clone the canonical repository into DIR (default: the space's id), add the work fork
    /// as the remote `work` and set `pigeon git credential` as the clone's credential helper.
    Clone {
        dir: Option<std::path::PathBuf>,
        #[arg(long)]
        origin: Option<String>,
    },
    /// git's credential helper: `git config credential.helper "!pigeon git credential"`.
    Credential {
        /// git's action: get, store or erase.
        action: String,
    },
}

fn which(s: &str) -> Result<Which, String> {
    match s {
        "canonical" => Ok(Which::Canonical),
        "work" => Ok(Which::Work),
        _ => Err("canonical or work".into()),
    }
}

fn scope(s: &str) -> Result<Scope, String> {
    match s {
        "read" => Ok(Scope::Read),
        "write" => Ok(Scope::Write),
        _ => Err("read or write".into()),
    }
}

/// What git asks a credential helper: its `key=value` lines up to an empty one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CredentialAsk {
    pub protocol: Option<String>,
    pub host: Option<String>,
    pub path: Option<String>,
}

/// Reads git's credential description.
pub fn read_credential_ask(input: impl BufRead) -> Result<CredentialAsk> {
    let mut a = CredentialAsk::default();
    for line in input.lines() {
        let line = line?;
        if line.is_empty() {
            break;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k {
            "protocol" => a.protocol = Some(v.to_owned()),
            "host" => a.host = Some(v.to_owned()),
            "path" => a.path = Some(v.to_owned()),
            _ => {}
        }
    }
    Ok(a)
}

/// Which repository of `canonical` in `namespace` the ask is for, on `account`'s git host;
/// none when it is not one of them (git then asks elsewhere).
pub fn credential_for(
    a: &CredentialAsk,
    account: &str,
    namespace: &str,
    canonical: &str,
) -> Option<Which> {
    if a.protocol.as_deref() != Some("https")
        || a.host.as_deref() != Some(&format!("{account}.artifacts.cloudflare.net"))
    {
        return None;
    }
    let path = a.path.as_deref()?.trim_start_matches('/');
    let repo = path
        .strip_prefix(&format!("git/{namespace}/"))?
        .trim_end_matches('/')
        .trim_end_matches(".git");
    [Which::Canonical, Which::Work]
        .into_iter()
        .find(|w| w.name(canonical) == repo)
}

/// A token as git sends it in Basic auth: the part before `?expires=`.
pub fn password(token: &str) -> &str {
    token.split("?expires=").next().unwrap_or(token)
}

/// What the helper answers git.
pub fn credential_answer(token: &str) -> String {
    format!("username=x\npassword={}\n", password(token))
}

/// The space's repository in Artifacts: its account, namespace and canonical repository.
fn artifacts(r: &crate::Repo) -> Result<(String, String, String)> {
    let Some(pigeon_spaces::Repo::Artifacts { namespace, repo }) = &r.space.record.repo else {
        bail!("the space's repository is not in Artifacts (its record's `repo`)");
    };
    let account = r.space.account_id(None).map_err(|p| anyhow!("{p}"))?;
    Ok((account, namespace.clone(), repo.clone()))
}

async fn git_console(root: &Path, origin: Option<&str>) -> Result<(crate::Repo, Console)> {
    let r = crate::load(root)?;
    if !crate::settings(&r).runs_executor() {
        bail!("{} has no console", pigeon_spaces::host::PATH);
    }
    let c = crate::console_at(&r, origin)?;
    let live = crate::live_worker(&c).await?;
    if !live.has(FEATURE_GIT) {
        bail!(
            "Worker {} makes no git tokens: propose runtime {} or later first",
            live.version,
            crate::PIGEON
        );
    }
    Ok((r, c))
}

/// A token for `ask`: at once, or (a canonical write) proposed, waited for and claimed.
async fn token(c: &Console, mut ask: TokenAsk, say: bool) -> Result<TokenAnswer> {
    let started = std::time::Instant::now();
    loop {
        let (status, body) = c.post_any(TOKEN_PATH, &ask).await?;
        if !(200..300).contains(&status) {
            bail!(
                "no git token (HTTP {status}): {}",
                body["error"].as_str().unwrap_or(&body.to_string())
            );
        }
        let a: TokenAnswer = serde_json::from_value(body)?;
        if a.token.is_some() {
            return Ok(a);
        }
        let Some(p) = a.proposal.clone() else {
            bail!("the console made no token and filed no proposal");
        };
        if ask.proposal.is_none() && say {
            eprintln!(
                "proposal {p}: a write token for the canonical repository waits for the \
                 owner's passkey in the console"
            );
        }
        if started.elapsed() > CLAIM_WAIT {
            bail!("proposal {p} was not approved within 30 minutes");
        }
        ask.proposal = Some(p);
        tokio::time::sleep(CLAIM_POLL).await;
    }
}

/// Runs `git` with `args` in `dir`, with `token` sent to `remote` alone: in the environment
/// (`GIT_CONFIG_*`), never an argument.
fn git_with(dir: Option<&Path>, args: &[&str], auth: Option<(&str, &str)>) -> Result<()> {
    let mut cmd = std::process::Command::new("git");
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    if let Some((remote, token)) = auth {
        cmd.env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", format!("http.{remote}.extraHeader"))
            .env(
                "GIT_CONFIG_VALUE_0",
                format!("Authorization: Bearer {token}"),
            );
    }
    let st = cmd.args(args).status()?;
    if !st.success() {
        bail!("git {} failed ({st})", args.first().copied().unwrap_or(""));
    }
    Ok(())
}

pub async fn run(root: &Path, cmd: GitCommand) -> Result<()> {
    match cmd {
        GitCommand::Token {
            repo,
            scope,
            ttl,
            origin,
        } => {
            let (_, c) = git_console(root, origin.as_deref()).await?;
            let a = token(
                &c,
                TokenAsk {
                    repo,
                    scope,
                    ttl,
                    proposal: None,
                },
                true,
            )
            .await?;
            eprintln!(
                "a {} token for {} until {} (id {})",
                scope.as_str(),
                a.remote,
                a.expires_at.as_deref().unwrap_or("?"),
                a.id.as_deref().unwrap_or("?")
            );
            println!("{}", a.token.as_deref().unwrap_or_default());
        }
        GitCommand::Clone { dir, origin } => {
            let (r, c) = git_console(root, origin.as_deref()).await?;
            let a = token(
                &c,
                TokenAsk {
                    repo: Which::Canonical,
                    scope: Scope::Read,
                    ttl: Some(600),
                    proposal: None,
                },
                false,
            )
            .await?;
            let dir = dir.unwrap_or_else(|| r.space.record.id.clone().into());
            let d = dir.to_string_lossy().into_owned();
            let t = a.token.as_deref().unwrap_or_default();
            git_with(None, &["clone", &a.remote, &d], Some((&a.remote, t)))?;
            if let Some(w) = &a.work_remote {
                git_with(Some(&dir), &["remote", "add", "work", w], None)?;
            }
            git_with(
                Some(&dir),
                &["config", "credential.helper", "!pigeon git credential"],
                None,
            )?;
            git_with(
                Some(&dir),
                &["config", "credential.useHttpPath", "true"],
                None,
            )?;
            eprintln!(
                "cloned {} into {d}; push branches to `work`, then `pigeon land <branch>`",
                a.remote
            );
        }
        GitCommand::Credential { action } => {
            if action != "get" {
                return Ok(());
            }
            let ask = read_credential_ask(std::io::stdin().lock())?;
            let r = crate::load(root)?;
            let (account, namespace, canonical) = artifacts(&r)?;
            let Some(repo) = credential_for(&ask, &account, &namespace, &canonical) else {
                if ask.path.is_none() {
                    eprintln!("pigeon: set `git config credential.useHttpPath true`");
                }
                return Ok(());
            };
            let scope = match repo {
                Which::Canonical => Scope::Read,
                Which::Work => Scope::Write,
            };
            let c = crate::console_at(&r, None)?;
            let a = token(
                &c,
                TokenAsk {
                    repo,
                    scope,
                    ttl: None,
                    proposal: None,
                },
                false,
            )
            .await?;
            let mut out = std::io::stdout().lock();
            out.write_all(credential_answer(a.token.as_deref().unwrap_or_default()).as_bytes())?;
        }
    }
    Ok(())
}

/// `pigeon land <branch>`.
pub async fn land(root: &Path, branch: String, origin: Option<&str>) -> Result<()> {
    pigeon_runtime_transport::git::branch_ok(&branch).map_err(|p| anyhow!("{p}"))?;
    let (_, c) = git_console(root, origin).await?;
    let (status, body) = c.post_any(LAND_PATH, &LandAsk { branch }).await?;
    if !(200..300).contains(&status) {
        bail!(
            "not landed (HTTP {status}): {}",
            body["error"].as_str().unwrap_or(&body.to_string())
        );
    }
    let a: LandAnswer = serde_json::from_value(body)?;
    match a.status {
        Landed::Landed => println!("landed {}: main {} -> {}", a.branch, a.before, a.after),
        Landed::UpToDate => println!("main is {} already", a.main),
        Landed::Behind => bail!(
            "{} is behind main ({}): rebase it on main and land again",
            a.branch,
            a.main
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCOUNT: &str = "00000000000000000000000000000001";

    #[test]
    fn the_helper_answers_for_the_spaces_two_repositories_alone() {
        let ask = |path: &str| {
            read_credential_ask(
                format!("protocol=https\nhost={ACCOUNT}.artifacts.cloudflare.net\npath={path}\n\n")
                    .as_bytes(),
            )
            .unwrap()
        };
        let f = |a: &CredentialAsk| credential_for(a, ACCOUNT, "home-a", "home-a");
        assert_eq!(f(&ask("git/home-a/home-a.git")), Some(Which::Canonical));
        assert_eq!(f(&ask("git/home-a/home-a-work.git")), Some(Which::Work));
        assert_eq!(f(&ask("git/home-a/other.git")), None);
        assert_eq!(f(&ask("git/tenant-c/home-a.git")), None);
        let elsewhere = read_credential_ask(
            "protocol=https\nhost=example.test\npath=git/home-a/home-a.git\n\n".as_bytes(),
        )
        .unwrap();
        assert_eq!(f(&elsewhere), None);
        assert_eq!(
            credential_answer("art_v1_abc?expires=1796382000"),
            "username=x\npassword=art_v1_abc\n"
        );
    }
}
