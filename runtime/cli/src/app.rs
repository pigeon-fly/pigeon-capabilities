//! `pigeon app`: the space's own iOS app (docs/apps.md), as its record selects it
//! (`apps.publish`) and `.pigeon/app.toml` says what it shows.
//!
//! - `check`: the options, the file and its icon, read here; nothing is sent.
//! - `identity --reason R [--yes]`: proposes the signing identity, made or renewed
//!   (`apps.publish.identity`). Run it again after signing in or push is turned on.
//! - `propose --source COMMIT --reason R [--yes]`: stages the icon as the site's files are
//!   staged, and proposes one release (`apps.publish.start`) of the app's source at COMMIT.
//! - `status`: the identity and the newest releases, from the console.
//!
//! Each proposal waits for its approver's passkey; the space's Worker does the rest.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use clap::Subcommand;
use pigeon_apps::{APP_TOML, App};
use pigeon_apps_publish::Settings;
use pigeon_kit::Env;
use pigeon_kit::change::Subject;
use pigeon_runtime_transport::apps::{self, APPS_STATUS};
use pigeon_runtime_transport::console::{FEATURE_APPS, WRITE_PATH, WriteSubmission};
use serde_json::{Value, json};

use crate::import::sha256_hex;
use crate::{
    Missing, Repo, confirm_proposal, console_at, load, now_ms, os_seed, settings, waits_for,
    worker_with, write_proposed_text,
};

#[derive(Subcommand, Clone, Debug)]
pub enum AppCommand {
    /// Read the app's options, `.pigeon/app.toml` and its icon, and say what does not hold.
    Check,
    /// Propose the app's signing identity, made or renewed, for the approver's passkey: the
    /// Worker's own key, a distribution certificate and an App Store profile.
    Identity {
        /// Why, as the proposal's card says.
        #[arg(long, default_value = "the app's signing identity")]
        reason: String,
        /// Propose without asking.
        #[arg(long)]
        yes: bool,
        /// Where the console answers (default: https://<the console name>).
        #[arg(long)]
        origin: Option<String>,
    },
    /// Propose one release of the app to TestFlight, for the approver's passkey.
    Propose {
        /// The commit of pigeon-capabilities the app is built from: all 40 characters.
        #[arg(long)]
        source: String,
        /// Why, as the proposal's card says.
        #[arg(long, default_value = "a release of the app")]
        reason: String,
        /// Propose without asking.
        #[arg(long)]
        yes: bool,
        /// Where the console answers (default: https://<the console name>).
        #[arg(long)]
        origin: Option<String>,
    },
    /// The signing identity and the newest releases.
    Status {
        #[arg(long)]
        origin: Option<String>,
    },
}

/// The app as the repository says it.
#[derive(Debug)]
pub struct Read {
    pub settings: Settings,
    pub app: App,
    pub icon: Vec<u8>,
}

/// Reads the options of the record as written, the app's file and its icon.
pub fn read(root: &Path, record_text: &str) -> Result<Read> {
    let record = pigeon_spaces::parse(record_text).map_err(|p| anyhow!("{p}"))?;
    let settings = apps::settings(&record).map_err(|e| anyhow!("{e}"))?;
    let text = std::fs::read_to_string(root.join(APP_TOML)).context(APP_TOML)?;
    let app = App::parse(&text).map_err(|p| anyhow!("{p}"))?;
    let icon = std::fs::read(root.join(&app.icon)).with_context(|| app.icon.clone())?;
    pigeon_apps::icon::check(&icon).map_err(|p| anyhow!("{}: {p}", app.icon))?;
    // As the Worker will write it, so what the template refuses is said before a build is made.
    pigeon_ios::render(&pigeon_ios::AppBuild {
        space: record.id.clone(),
        name: app.name.clone(),
        bundle_id: settings.bundle_id.clone(),
        team_id: settings.team_id.clone(),
        version: app.version.clone(),
        build: 1,
        source: "0".repeat(40),
        // The console's own name is the Worker's to give.
        origin: Some("https://console.example.test".to_owned()),
        sign_in: settings.sign_in,
        push: settings.push,
        accent: Some(app.accent.clone()),
        icon: icon.clone(),
    })
    .map_err(|p| anyhow!("the app cannot be made: {p}"))?;
    Ok(Read {
        settings,
        app,
        icon,
    })
}

/// What `check` prints.
pub fn check_text(r: &Read) -> String {
    let on = |b: bool| if b { "on" } else { "off" };
    let s = &r.settings;
    let mut out = format!(
        "{} {} ({}), team {}\n  icon {}: {} B, accent {}\n  sign in {}, push {}\n  built by \
         Buildkite's {}/{}\n",
        r.app.name,
        r.app.version,
        s.bundle_id,
        s.team_id,
        r.app.icon,
        r.icon.len(),
        r.app.accent,
        on(s.sign_in),
        on(s.push),
        s.buildkite_org,
        s.buildkite_pipeline,
    );
    out.push_str(&format!(
        "  the Worker needs the secrets {} and {}, set in the console's Settings\n",
        s.asc_key, s.buildkite_token
    ));
    out
}

/// What `status` prints.
pub fn status_text(v: &Value) -> String {
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("?").to_owned();
    let mut out = String::new();
    if let Some(p) = v["problem"].as_str() {
        out.push_str(&format!("the Worker's options do not hold: {p}\n"));
    }
    match &v["identity"] {
        Value::Null => out.push_str("no signing identity yet: `pigeon app identity`\n"),
        i => out.push_str(&format!(
            "signing identity of {}: certificate {} until {}, profile until {}\n",
            s(i, "bundle_id"),
            s(i, "certificate_serial"),
            s(i, "certificate_expires"),
            s(i, "profile_expires"),
        )),
    }
    let why = |v: &Value| {
        v["why"]
            .as_str()
            .map(|w| format!("\n    {w}"))
            .unwrap_or_default()
    };
    let run = &v["identity_run"];
    if !run.is_null() && run["status"] != "done" {
        out.push_str(&format!(
            "identity run {}: {}{}\n",
            s(run, "run"),
            s(run, "status"),
            why(run)
        ));
    }
    let releases = v["releases"].as_array().map_or(&[][..], Vec::as_slice);
    if releases.is_empty() {
        out.push_str("no release yet\n");
    }
    for r in releases {
        let number = r["build_number"]
            .as_u64()
            .map(|n| format!(" ({n})"))
            .unwrap_or_default();
        let url = r["build_url"]
            .as_str()
            .map(|u| format!(" {u}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "{} {}: {}{number} of {}{url}{}\n",
            s(r, "release"),
            s(r, "status"),
            s(r, "version"),
            s(r, "source").get(..12).unwrap_or("?"),
            why(r)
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

async fn file(r: &Repo, c: &crate::Console, subject: Subject, reason: String) -> Result<()> {
    let body = WriteSubmission {
        subject,
        reason,
        also: Vec::new(),
    };
    let (status, answer) = c.post_any(WRITE_PATH, &body).await?;
    refused(status, &answer)?;
    print!("{}", write_proposed_text(&answer, &waits_for(r, c)));
    Ok(())
}

/// Runs `pigeon app <cmd>` for the repository at `root`.
pub async fn run(root: &Path, cmd: AppCommand) -> Result<()> {
    let r = load(root)?;
    let origin = match &cmd {
        AppCommand::Check => {
            print!("{}", check_text(&read(root, &r.record_text)?));
            return Ok(());
        }
        AppCommand::Identity { origin, .. }
        | AppCommand::Propose { origin, .. }
        | AppCommand::Status { origin } => origin.clone(),
    };
    if !settings(&r).runs_executor() {
        bail!(
            "{} names no console: an app is proposed to a space's console",
            pigeon_spaces::host::PATH
        );
    }
    let space = r.space.record.id.clone();
    // The proposal is made, and what does not hold is said, before the console is asked.
    let made = match &cmd {
        AppCommand::Identity { .. } | AppCommand::Propose { .. } => {
            let read = read(root, &r.record_text)?;
            let env = Env::new(now_ms(), os_seed().map_err(|e| anyhow!(e))?);
            let icon = sha256_hex(&read.icon);
            let subject = match &cmd {
                AppCommand::Propose { source, .. } => {
                    apps::start(&space, &read.settings, &read.app, &icon, source, &env)
                }
                _ => apps::identity(&space, &read.settings, &read.app, &env),
            }
            .map_err(|e| anyhow!("it does not hold: {e}"))?;
            print!("{}", check_text(&read));
            Some((subject, icon, read.icon))
        }
        _ => None,
    };
    let c = console_at(&r, origin.as_deref())?;
    worker_with(&c, FEATURE_APPS, "the space's own app").await?;
    match (cmd, made) {
        (AppCommand::Identity { reason, yes, .. }, Some((subject, ..))) => {
            confirm_proposal(yes, "propose the signing identity for its approval?")?;
            file(&r, &c, subject, reason).await
        }
        (
            AppCommand::Propose {
                source,
                reason,
                yes,
                ..
            },
            Some((subject, hash, icon)),
        ) => {
            confirm_proposal(
                yes,
                &format!("propose this release, built from {source}, for its approval?"),
            )?;
            let missing: Missing = c
                .post("/_pigeon/stage/missing", &json!({ "hashes": [&hash] }))
                .await?;
            if !missing.missing.is_empty() {
                let _: Value = c
                    .post_bytes(&format!("/_pigeon/stage/{hash}"), icon)
                    .await?;
            }
            file(&r, &c, subject, reason).await
        }
        _ => {
            print!("{}", status_text(&c.get(APPS_STATUS).await?));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const RECORD: &str = r#"
id = "home-a"
title = "home-a"
account = { kind = "home" }
worker = "space"

[capabilities."apps.publish"]
pin = "^0.1"

[capabilities."apps.publish".options]
bundle_id = "test.example.app"
team_id = "0000000000"
asc_issuer_id = "00000000-0000-0000-0000-000000000000"
asc_key_id = "0000000000"
asc_key = "${APPLE_ASC_KEY}"
buildkite_org = "example"
buildkite_pipeline = "ios-release"
buildkite_token = "${BUILDKITE_TOKEN}"
"#;
    const TOML: &str = "name = \"Example\"\nversion = \"0.1.0\"\nicon = \".pigeon/app/icon.png\"\n";

    /// A repository of its own for the test `name`.
    fn repo(name: &str, toml: &str, icon: &[u8]) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("pigeon-app-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join(".pigeon/app")).unwrap();
        std::fs::write(d.join(APP_TOML), toml).unwrap();
        std::fs::write(d.join(".pigeon/app/icon.png"), icon).unwrap();
        d
    }

    #[test]
    fn the_app_is_read_from_the_repository_with_its_secrets_named_not_read() {
        let d = repo("read", TOML, &pigeon_apps::icon::sample());
        let r = read(&d, RECORD).unwrap();
        let t = check_text(&r);
        assert!(t.starts_with("Example 0.1.0 (test.example.app)"), "{t}");
        assert!(t.contains("APPLE_ASC_KEY and BUILDKITE_TOKEN"), "{t}");
        let env = Env::new(0, [7; 32]);
        let s = apps::start(
            "home-a",
            &r.settings,
            &r.app,
            &sha256_hex(&r.icon),
            "main",
            &env,
        );
        assert!(s.unwrap_err().contains("source"));
        let commit = "a".repeat(40);
        apps::start(
            "home-a",
            &r.settings,
            &r.app,
            &sha256_hex(&r.icon),
            &commit,
            &env,
        )
        .unwrap();
    }

    #[test]
    fn what_does_not_hold_is_said() {
        let icon = pigeon_apps::icon::sample();
        let bad = repo("version", &TOML.replace("0.1.0", "v1"), &icon);
        assert!(
            read(&bad, RECORD)
                .unwrap_err()
                .to_string()
                .contains("version")
        );
        let bad = repo("icon", TOML, b"text");
        assert!(
            read(&bad, RECORD)
                .unwrap_err()
                .to_string()
                .contains("icon.png")
        );
        let good = repo("good", TOML, &icon);
        let none = RECORD.split("[capabilities").next().unwrap();
        assert!(
            read(&good, none)
                .unwrap_err()
                .to_string()
                .contains("apps.publish")
        );
    }

    #[test]
    fn the_status_reads_in_lines() {
        let t = status_text(&json!({"identity": null, "identity_run": null, "releases": []}));
        assert_eq!(
            t,
            "no signing identity yet: `pigeon app identity`\nno release yet\n"
        );
        let t = status_text(&json!({
            "identity": {"bundle_id": "test.example.app", "certificate_serial": "0A",
                "certificate_expires": "2027", "profile_expires": "2027"},
            "identity_run": {"run": "i1", "status": "failed", "why": "no answer"},
            "releases": [{"release": "r1", "status": "failed", "version": "0.1.0",
                "build_number": 7, "source": "a".repeat(40), "why": "the build ended"}],
        }));
        assert!(t.contains("identity run i1: failed\n    no answer"), "{t}");
        assert!(
            t.contains("r1 failed: 0.1.0 (7) of aaaaaaaaaaaa\n    the build ended"),
            "{t}"
        );
    }
}
