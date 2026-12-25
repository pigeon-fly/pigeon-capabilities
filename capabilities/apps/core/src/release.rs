//! One release: what was approved, how far it is, and which step may come next. The host keeps
//! the record; every move is decided here.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// How long a release may stand still before it is failed: 2 hours.
pub const STALE_MS: i64 = 2 * 3_600_000;
/// The largest archive a release takes: 32 MiB.
pub const IPA_MAX: u64 = 32 * 1024 * 1024;
/// The most characters of a failure's reason that are kept.
pub const WHY_MAX: usize = 500;

/// How far a release is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Approved: its build is being asked for.
    Queued,
    /// The build is made; the Mac archives, unsigned.
    Building,
    /// The signing identity was handed out, once.
    Signing,
    /// The signed archive is here, on its way to App Store Connect.
    Uploading,
    /// App Store Connect has it all and works on it.
    Processing,
    /// In TestFlight.
    Ready,
    /// Over, with a reason.
    Failed,
}

impl State {
    /// Whether anything may still happen.
    pub fn open(self) -> bool {
        !matches!(self, State::Ready | State::Failed)
    }

    /// The word on the wire.
    pub fn word(self) -> &'static str {
        match self {
            State::Queued => "queued",
            State::Building => "building",
            State::Signing => "signing",
            State::Uploading => "uploading",
            State::Processing => "processing",
            State::Ready => "ready",
            State::Failed => "failed",
        }
    }

    /// Whether a release here may move to `to`: one step forward, or `failed` while open.
    pub fn may(self, to: State) -> bool {
        use State::*;
        matches!(
            (self, to),
            (Queued, Building)
                | (Building, Signing)
                | (Signing, Uploading)
                | (Uploading, Processing)
                | (Processing, Ready)
        ) || (to == Failed && self.open())
    }
}

/// The build a release asked its builder for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Build {
    pub id: String,
    pub number: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// The signed archive as the job sent it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ipa {
    pub sha256: String,
    pub size: u64,
}

/// What App Store Connect gave the upload: its ids, kept as each is known, so a restart goes
/// on and never sends twice.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Upload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Every part is there and the file was declared whole.
    #[serde(default)]
    pub sent: bool,
}

/// A release's record. Never a secret: the key handed out is not in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub id: String,
    pub space: String,
    pub state: State,
    pub bundle_id: String,
    pub name: String,
    pub version: String,
    pub accent: String,
    /// The commit of this repository the app is built from.
    pub source: String,
    pub icon_sha256: String,
    #[serde(default)]
    pub sign_in: bool,
    #[serde(default)]
    pub push: bool,
    /// Assigned before the build is asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_number: Option<u64>,
    /// When the build was asked for: written before the ask, so it is never asked twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<Build>,
    /// The one job this release belongs to, bound at its first `start`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    /// When the signing identity was handed out: once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipa: Option<Ipa>,
    #[serde(default)]
    pub upload: Upload,
    /// App Store Connect's own word for the processing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processing: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    pub started_ms: i64,
    pub moved_ms: i64,
}

fn no(code: pigeon_kit::Code, why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(code, why))
}

impl Release {
    /// Moves to `to`.
    pub fn go(&mut self, to: State, now_ms: i64) -> Result<(), Problems> {
        if !self.state.may(to) {
            return Err(no(
                codes::STATE,
                format!(
                    "a {} release does not become {}",
                    self.state.word(),
                    to.word()
                ),
            ));
        }
        self.state = to;
        self.moved_ms = now_ms;
        Ok(())
    }

    /// Ends it as failed, with `why` cut to [`WHY_MAX`]; one already over is left as it is.
    pub fn fail(&mut self, why: &str, now_ms: i64) {
        if self.go(State::Failed, now_ms).is_ok() {
            self.why = Some(clean(why));
        }
    }

    /// Whether it is open and has stood still for [`STALE_MS`].
    pub fn stale(&self, now_ms: i64) -> bool {
        self.state.open() && now_ms.saturating_sub(self.moved_ms) >= STALE_MS
    }

    /// The build it asked for is made.
    pub fn built(&mut self, build: Build, now_ms: i64) -> Result<(), Problems> {
        self.go(State::Building, now_ms)?;
        self.build = Some(build);
        Ok(())
    }

    fn of_job(&self, job: &str) -> Result<(), Problems> {
        match &self.job {
            Some(j) if j == job => Ok(()),
            Some(_) => Err(no(codes::JOB, "the release belongs to another job")),
            None => Err(no(codes::JOB, "the release's job has not started")),
        }
    }

    /// The job's `start`: binds the release to the job. The same job may ask again until the
    /// identity is handed out; a retried job takes over in the same window.
    pub fn start(&mut self, job: &str, now_ms: i64) -> Result<(), Problems> {
        if job.is_empty() {
            return Err(no(codes::JOB, "the job has no id"));
        }
        if self.state != State::Building || self.build_number.is_none() {
            return Err(no(
                codes::STATE,
                format!("a {} release does not start", self.state.word()),
            ));
        }
        self.job = Some(job.to_owned());
        self.moved_ms = now_ms;
        Ok(())
    }

    /// The job's `identity`: once, and only after `start`. Keep the record before answering.
    pub fn hand_identity(&mut self, job: &str, now_ms: i64) -> Result<(), Problems> {
        self.of_job(job)?;
        if self.identity_ms.is_some() {
            return Err(no(codes::STATE, "the identity was handed out already"));
        }
        self.go(State::Signing, now_ms)?;
        self.identity_ms = Some(now_ms);
        Ok(())
    }

    /// The job's `upload`: answers whether the archive is new. The same bytes sent again are
    /// not, and change nothing.
    pub fn take_ipa(&mut self, job: &str, ipa: Ipa, now_ms: i64) -> Result<bool, Problems> {
        self.of_job(job)?;
        check_ipa(&ipa)?;
        if self.ipa.as_ref() == Some(&ipa) && self.state != State::Failed {
            return Ok(false);
        }
        self.go(State::Uploading, now_ms)?;
        self.ipa = Some(ipa);
        Ok(true)
    }
}

/// Whether an archive is one a release takes.
pub fn check_ipa(ipa: &Ipa) -> Result<(), Problems> {
    if ipa.size == 0 || ipa.size > IPA_MAX {
        return Err(no(codes::IPA, "an archive has 1 byte to 32 MiB"));
    }
    if !crate::app::valid_sha256(&ipa.sha256) {
        return Err(no(codes::IPA, "an archive comes with its SHA-256 in hex"));
    }
    Ok(())
}

/// A reason as it is kept: one line, no control character, at most [`WHY_MAX`] characters.
pub fn clean(why: &str) -> String {
    let line: String = why
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(WHY_MAX)
        .collect();
    line.trim().to_owned()
}

/// The next build number: one more than the highest of App Store Connect's and our own.
pub fn next_build_number(theirs: Option<u64>, ours: Option<u64>) -> u64 {
    theirs.unwrap_or(0).max(ours.unwrap_or(0)).saturating_add(1)
}

/// Whether `s` can be a release's id: it names an object and goes in a header.
pub fn valid_id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release() -> Release {
        serde_json::from_value(serde_json::json!({
            "id": "20261225-app-0a1b2c", "space": "home-a", "state": "queued",
            "bundle_id": "test.example.app", "name": "Example", "version": "0.1.0",
            "accent": "#3366ff", "source": "a".repeat(40), "icon_sha256": "b".repeat(64),
            "build_number": 7, "started_ms": 0, "moved_ms": 0
        }))
        .expect("a release")
    }

    fn build() -> Build {
        Build {
            id: "b-1".into(),
            number: 3,
            url: None,
        }
    }

    fn ipa() -> Ipa {
        Ipa {
            sha256: "c".repeat(64),
            size: 10,
        }
    }

    #[test]
    fn the_whole_way() {
        let mut r = release();
        r.built(build(), 1).expect("built");
        r.start("job-1", 2).expect("start");
        r.start("job-1", 3).expect("start again");
        r.hand_identity("job-1", 4).expect("identity");
        assert!(r.take_ipa("job-1", ipa(), 5).expect("upload"));
        assert!(!r.take_ipa("job-1", ipa(), 6).expect("the same bytes"));
        assert_eq!(r.moved_ms, 5);
        r.go(State::Processing, 7).expect("processing");
        r.go(State::Ready, 8).expect("ready");
        assert!(!r.stale(i64::MAX));
    }

    #[test]
    fn the_identity_is_handed_out_once_and_after_start_to_its_job_alone() {
        let mut r = release();
        r.built(build(), 1).expect("built");
        assert_eq!(
            r.hand_identity("job-1", 2).expect_err("no start").codes(),
            ["apps.job"]
        );
        r.start("job-1", 2).expect("start");
        assert_eq!(
            r.hand_identity("job-2", 3).expect_err("another").codes(),
            ["apps.job"]
        );
        r.hand_identity("job-1", 3).expect("once");
        assert_eq!(
            r.hand_identity("job-1", 4).expect_err("twice").codes(),
            ["apps.state"]
        );
        // Nor may a job start again once it is out.
        assert_eq!(
            r.start("job-1", 4).expect_err("late").codes(),
            ["apps.state"]
        );
    }

    #[test]
    fn another_archive_is_refused_once_one_is_in() {
        let mut r = release();
        r.built(build(), 1).expect("built");
        r.start("job-1", 2).expect("start");
        r.hand_identity("job-1", 3).expect("identity");
        r.take_ipa("job-1", ipa(), 4).expect("upload");
        let other = Ipa {
            sha256: "d".repeat(64),
            size: 10,
        };
        assert_eq!(
            r.take_ipa("job-1", other, 5).expect_err("another").codes(),
            ["apps.state"]
        );
        for bad in [
            Ipa {
                size: IPA_MAX + 1,
                ..ipa()
            },
            Ipa { size: 0, ..ipa() },
            Ipa {
                sha256: "x".into(),
                size: 1,
            },
        ] {
            assert_eq!(check_ipa(&bad).expect_err("refused").codes(), ["apps.ipa"]);
        }
    }

    #[test]
    fn a_failure_ends_it_once_and_its_reason_is_one_line() {
        let mut r = release();
        r.fail(&format!("line\nnext {}", "x".repeat(600)), 5);
        assert_eq!(r.state, State::Failed);
        let why = r.why.clone().expect("why");
        assert!(why.starts_with("line next") && why.chars().count() == WHY_MAX);
        r.fail("later", 6);
        assert_eq!(r.why, Some(why));
        assert!(r.built(build(), 7).is_err());
    }

    #[test]
    fn it_is_stale_after_two_hours_without_a_move() {
        let r = release();
        assert!(!r.stale(STALE_MS - 1));
        assert!(r.stale(STALE_MS));
    }

    #[test]
    fn build_numbers_pass_both_sides() {
        assert_eq!(next_build_number(None, None), 1);
        assert_eq!(next_build_number(Some(41), Some(7)), 42);
        assert_eq!(next_build_number(Some(7), Some(41)), 42);
    }

    #[test]
    fn only_one_step_forward_or_failed() {
        use State::*;
        let all = [
            Queued, Building, Signing, Uploading, Processing, Ready, Failed,
        ];
        for (i, a) in all.iter().enumerate() {
            for (j, b) in all.iter().enumerate() {
                let want = (j == i + 1 && *b != Failed) || (*b == Failed && a.open());
                assert_eq!(a.may(*b), want, "{a:?} {b:?}");
            }
        }
    }
}
