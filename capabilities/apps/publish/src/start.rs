//! One release: what a person approves, and what the host does next ([`next`]), from the
//! record alone. Each ask that must not happen twice is marked in the record before it is made.

use pigeon_apps::{Release, State, Upload};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::settings::Settings;
use crate::{codes, no};

/// How long the build asked for may take to be found when its answer was lost.
pub const BUILD_WAIT_MS: i64 = 10 * 60_000;

/// What a person approves: this app, at this version, from this commit, with this icon.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartSpec {
    pub space: String,
    /// The release's id.
    pub release: String,
    pub bundle_id: String,
    pub team_id: String,
    pub buildkite_org: String,
    pub buildkite_pipeline: String,
    pub sign_in: bool,
    pub push: bool,
    pub name: String,
    pub version: String,
    pub accent: String,
    /// The icon's SHA-256: staged as a site's files are.
    pub icon_sha256: String,
    /// The commit of the public repository that is built and signed: 40 hex.
    pub source: String,
}

impl StartSpec {
    pub fn check(&self) -> Problems {
        let mut out = crate::ids(&self.space, &self.release, &self.bundle_id, &self.team_id);
        let mut must = |ok: bool, path: &str, why: &str| {
            if !ok {
                out.push(Problem::error(codes::JOB, why).at_path(path));
            }
        };
        must(
            pigeon_apps::valid_name(&self.name),
            "name",
            "a name is 1 to 30 characters",
        );
        must(
            pigeon_apps::valid_version(&self.version),
            "version",
            "a version is one to three numbers with dots",
        );
        must(
            pigeon_apps::valid_accent(&self.accent),
            "accent",
            "an accent is #rrggbb",
        );
        must(
            pigeon_apps::valid_sha256(&self.icon_sha256),
            "icon_sha256",
            "the icon is named by its SHA-256 in hex",
        );
        must(
            pigeon_apps::valid_commit(&self.source),
            "source",
            "the source is a commit's full id: 40 hex characters",
        );
        out
    }

    /// Whether it is this space's app, as its options are now.
    pub fn fits(&self, s: &Settings) -> bool {
        self.bundle_id == s.bundle_id
            && self.team_id == s.team_id
            && self.buildkite_org == s.buildkite_org
            && self.buildkite_pipeline == s.buildkite_pipeline
            && self.sign_in == s.sign_in
            && self.push == s.push
    }

    /// What it does, in lines.
    pub fn says(&self) -> Vec<String> {
        vec![
            format!(
                "Builds {} {} ({}) on Buildkite's {}/{} and uploads it to App Store Connect for TestFlight",
                self.name,
                self.version,
                self.bundle_id,
                self.buildkite_org,
                self.buildkite_pipeline
            ),
            format!("The code built and signed: commit {}", self.source),
            format!(
                "Icon {}",
                &self.icon_sha256[..self.icon_sha256.len().min(12)]
            ),
        ]
    }

    /// The release's record, as approved.
    pub fn release(&self, now_ms: i64) -> Release {
        Release {
            id: self.release.clone(),
            space: self.space.clone(),
            state: State::Queued,
            bundle_id: self.bundle_id.clone(),
            name: self.name.clone(),
            version: self.version.clone(),
            accent: self.accent.clone(),
            source: self.source.clone(),
            icon_sha256: self.icon_sha256.clone(),
            sign_in: self.sign_in,
            push: self.push,
            build_number: None,
            asked_ms: None,
            build: None,
            job: None,
            identity_ms: None,
            ipa: None,
            upload: Upload::default(),
            processing: None,
            why: None,
            started_ms: now_ms,
            moved_ms: now_ms,
        }
    }
}

/// What a release needs done next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    /// Read App Store Connect's highest build number and keep one more.
    Number,
    /// Mark the ask (`asked_ms`), then ask for the build.
    Build,
    /// The ask was marked and its answer is not here: look the build up. Never ask again.
    FindBuild,
    /// The job is on the Mac: see that the build has not ended without it.
    WatchBuild,
    /// Find the upload of this number at App Store Connect, else make one.
    Upload,
    /// Reserve the archive's place in it.
    Reserve,
    /// Send its parts, declare it whole, and go to `processing`.
    Send,
    /// See how App Store Connect gets on.
    WatchProcessing,
    Fail(String),
    Over,
}

/// What `r` needs next.
pub fn next(r: &Release, now_ms: i64) -> Next {
    if !r.state.open() {
        return Next::Over;
    }
    if r.stale(now_ms) {
        return Next::Fail(format!(
            "it stood still for 2 hours while {}",
            r.state.word()
        ));
    }
    match r.state {
        State::Queued => match (r.build_number, r.asked_ms) {
            (None, _) => Next::Number,
            (Some(_), None) => Next::Build,
            (Some(_), Some(t)) if now_ms - t < BUILD_WAIT_MS => Next::FindBuild,
            _ => Next::Fail("the build was asked for, and Buildkite shows none".into()),
        },
        State::Building | State::Signing => Next::WatchBuild,
        State::Uploading => match (&r.upload.id, &r.upload.file) {
            (None, _) => Next::Upload,
            (Some(_), None) => Next::Reserve,
            (Some(_), Some(_)) => Next::Send,
        },
        State::Processing => Next::WatchProcessing,
        State::Ready | State::Failed => Next::Over,
    }
}

/// How long to wait before looking again, for a step that watches.
pub fn wait_ms(n: &Next) -> i64 {
    match n {
        Next::WatchBuild => 5 * 60_000,
        Next::WatchProcessing => 2 * 60_000,
        _ => 30_000,
    }
}

/// Refuses a second release while `other` is open.
pub fn free(other: Option<&Release>) -> Result<(), Problems> {
    match other.filter(|o| o.state.open()) {
        Some(o) => Err(no(
            codes::BUSY,
            format!("release {} is {}: one at a time", o.id, o.state.word()),
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use pigeon_apps::{Build, STALE_MS};

    use super::*;
    use crate::settings::tests::good;

    pub(crate) fn spec() -> StartSpec {
        StartSpec {
            space: "home-a".into(),
            release: "20261225-app-0a1b2c".into(),
            bundle_id: "test.example.app".into(),
            team_id: "0000000000".into(),
            buildkite_org: "example".into(),
            buildkite_pipeline: "ios-release".into(),
            sign_in: false,
            push: false,
            name: "Example".into(),
            version: "0.1.0".into(),
            accent: "#3366ff".into(),
            icon_sha256: "b".repeat(64),
            source: "a".repeat(40),
        }
    }

    #[test]
    fn a_spec_is_the_app_the_options_say() {
        let s = Settings::of(&good()).expect("settings");
        assert!(spec().check().is_empty());
        assert!(spec().fits(&s));
        for change in [
            |s: &mut StartSpec| s.bundle_id = "test.other.app".into(),
            |s: &mut StartSpec| s.buildkite_pipeline = "other".into(),
            |s: &mut StartSpec| s.sign_in = true,
        ] {
            let mut x = spec();
            change(&mut x);
            assert!(!x.fits(&s));
        }
        for change in [
            |s: &mut StartSpec| s.source = "main".into(),
            |s: &mut StartSpec| s.icon_sha256 = "x".into(),
            |s: &mut StartSpec| s.version = "v1".into(),
            |s: &mut StartSpec| s.release = "../x".into(),
        ] {
            let mut x = spec();
            change(&mut x);
            assert_eq!(x.check().codes(), ["apps.publish.job"]);
        }
    }

    #[test]
    fn a_build_is_asked_for_once() {
        let mut r = spec().release(0);
        assert_eq!(next(&r, 1), Next::Number);
        r.build_number = Some(7);
        assert_eq!(next(&r, 1), Next::Build);
        r.asked_ms = Some(1);
        assert_eq!(next(&r, 2), Next::FindBuild);
        assert!(matches!(next(&r, 1 + BUILD_WAIT_MS), Next::Fail(_)));
    }

    #[test]
    fn an_upload_goes_on_from_what_is_known() {
        let mut r = spec().release(0);
        r.build_number = Some(7);
        r.built(
            Build {
                id: "b".into(),
                number: 1,
                url: None,
            },
            1,
        )
        .expect("built");
        assert_eq!(next(&r, 2), Next::WatchBuild);
        r.state = State::Uploading;
        assert_eq!(next(&r, 2), Next::Upload);
        r.upload.id = Some("u".into());
        assert_eq!(next(&r, 2), Next::Reserve);
        r.upload.file = Some("f".into());
        assert_eq!(next(&r, 2), Next::Send);
        r.state = State::Processing;
        assert_eq!(next(&r, 2), Next::WatchProcessing);
        assert!(matches!(next(&r, 1 + STALE_MS), Next::Fail(_)));
        assert!(free(Some(&r)).is_err());
        r.state = State::Ready;
        assert_eq!(next(&r, i64::MAX), Next::Over);
        free(Some(&r)).expect("free");
    }
}
