//! A space's own app (`apps.publish`), as `pigeon app` proposes it and the console checks it
//! again: the options its record selects, and the subjects of its two writes. Pure: no I/O.

use pigeon_apps::App;
use pigeon_apps_publish::{IdentitySpec, NAME, Settings, StartSpec, new_run};
use pigeon_kit::Env;
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_spaces::Record;

/// Where the console answers the app's identity and releases (`pigeon app status`), to the
/// owner or a proposer key.
pub const APPS_STATUS: &str = "/_pigeon/console/apps/status";

/// The app `record` selects. `record` as it is written: its `${NAME}`s not filled.
pub fn settings(record: &Record) -> Result<Settings, String> {
    let s = record.selection(NAME).ok_or_else(|| {
        format!(
            "the record selects no {NAME}: [capabilities.\"{NAME}\"] pin = \"^0.1\" with its \
             [capabilities.\"{NAME}\".options] (docs/apps.md)"
        )
    })?;
    Settings::of(&s.options).map_err(|p| p.to_string())
}

/// The signing identity of the app, made or renewed: the subject proposed.
pub fn identity(space: &str, s: &Settings, app: &App, env: &Env) -> Result<Subject, String> {
    let job = IdentitySpec {
        space: space.to_owned(),
        run: new_run(env, "identity"),
        bundle_id: s.bundle_id.clone(),
        team_id: s.team_id.clone(),
        name: app.name.clone(),
        sign_in: s.sign_in,
        push: s.push,
    };
    job.check().into_result(()).map_err(|p| p.to_string())?;
    Subject::typed(Address::new(space, NAME, "identity"), &job).map_err(|p| p.to_string())
}

/// One release of the app from commit `source`, with the icon of this SHA-256: the subject
/// proposed.
pub fn start(
    space: &str,
    s: &Settings,
    app: &App,
    icon_sha256: &str,
    source: &str,
    env: &Env,
) -> Result<Subject, String> {
    let job = StartSpec {
        space: space.to_owned(),
        release: new_run(env, "app"),
        bundle_id: s.bundle_id.clone(),
        team_id: s.team_id.clone(),
        buildkite_org: s.buildkite_org.clone(),
        buildkite_pipeline: s.buildkite_pipeline.clone(),
        sign_in: s.sign_in,
        push: s.push,
        name: app.name.clone(),
        version: app.version.clone(),
        accent: app.accent.clone(),
        icon_sha256: icon_sha256.to_owned(),
        source: source.to_owned(),
    };
    job.check().into_result(()).map_err(|p| p.to_string())?;
    Subject::typed(Address::new(space, NAME, "start"), &job).map_err(|p| p.to_string())
}
