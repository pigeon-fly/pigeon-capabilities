//! The signing identity: the Worker's own RSA key (a Worker secret), a distribution certificate
//! for it and an App Store profile. Only the last two, both public, are ever kept in a bucket.
//!
//! [`next`] says what a run does next, from what the host kept and which key its Worker has.
//! Setting a secret restarts the Worker, so a run is always ready to be picked up again.

use pigeon_apps_apple::api::{Certificate, Profile, needed};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::settings::Settings;
use crate::{codes, no};

/// How long the Worker may take to have the key it was given, before the run fails.
pub const KEY_WAIT_MS: i64 = 10 * 60_000;
/// How long a run may stand still before it fails.
pub const STALE_MS: i64 = 30 * 60_000;
/// How much of its life a certificate or profile must have left to be used.
pub const LEFT_MS: i64 = 24 * 3_600_000;

/// What a person approves: the identity of this app, made or renewed. Approved again later, it
/// keeps the key and its certificate while they hold, turns on what the app needs, and makes a
/// new profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentitySpec {
    pub space: String,
    /// The run's id.
    pub run: String,
    pub bundle_id: String,
    pub team_id: String,
    /// The name a new bundle id is registered under.
    pub name: String,
    pub sign_in: bool,
    pub push: bool,
}

impl IdentitySpec {
    pub fn check(&self) -> Problems {
        let mut out = crate::ids(&self.space, &self.run, &self.bundle_id, &self.team_id);
        if !pigeon_apps::valid_name(&self.name) {
            out.push(Problem::error(codes::JOB, "the app has a name").at_path("name"));
        }
        out
    }

    /// Whether it is this space's app, as its options are now.
    pub fn fits(&self, s: &Settings) -> bool {
        self.bundle_id == s.bundle_id
            && self.team_id == s.team_id
            && self.sign_in == s.sign_in
            && self.push == s.push
    }

    /// What it does, in lines.
    pub fn says(&self) -> Vec<String> {
        let mut out = vec![format!(
            "The signing identity of {} for the team {}: the Worker's own key, kept as its \
             secret, a distribution certificate and a new App Store profile",
            self.bundle_id, self.team_id
        )];
        let kinds = needed(self.sign_in, self.push);
        if !kinds.is_empty() {
            out.push(format!("Turned on for the bundle id: {}", kinds.join(", ")));
        }
        out.push("The key and certificate there are kept while they hold; nothing at Apple is revoked or deleted".into());
        out
    }
}

/// The identity as kept: public parts, and which key they are for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub bundle_id: String,
    pub team_id: String,
    /// The SHA-256 of the key's public half.
    pub key: String,
    pub certificate: Certificate,
    pub profile: Profile,
    /// What the profile was made with (`ASSOCIATED_DOMAINS`, …).
    pub capabilities: Vec<String>,
    pub run: String,
    pub made_ms: i64,
}

/// Whether something that ends at `expires` still has a day to go; one whose end does not read
/// has not.
pub fn holds(expires: &str, now_ms: i64) -> bool {
    pigeon_kit::env::parse_time(expires).is_ok_and(|t| t - now_ms >= LEFT_MS)
}

impl Identity {
    /// Whether its certificate still has a day to go.
    pub fn certificate_holds(&self, now_ms: i64) -> bool {
        holds(&self.certificate.expires, now_ms)
    }

    /// Whether a release of the app as its options are now can be signed with it, by the key
    /// the Worker has (its public half's SHA-256).
    pub fn usable(&self, s: &Settings, key: Option<&str>, now_ms: i64) -> Result<(), Problems> {
        let again = |why: &str| {
            Err(Problems::one(
                Problem::error(
                    codes::IDENTITY,
                    format!("{why}: make the signing identity again"),
                )
                .command("pigeon app identity"),
            ))
        };
        if self.bundle_id != s.bundle_id || self.team_id != s.team_id {
            return again("the signing identity is another app's");
        }
        if key != Some(self.key.as_str()) {
            return again("the Worker does not have the signing identity's key");
        }
        if !self.certificate_holds(now_ms) || !holds(&self.profile.expires, now_ms) {
            return again("the signing identity has ended or is about to");
        }
        let lacks = needed(s.sign_in, s.push)
            .into_iter()
            .find(|k| !self.capabilities.iter().any(|c| c == k));
        match lacks {
            Some(k) => again(&format!("the profile was made without {k}")),
            None => Ok(()),
        }
    }
}

/// How far a run is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Queued,
    /// The key was given to the Worker, which must have it before anything is asked of Apple.
    Key,
    Done,
    Failed,
}

/// A run's record. Never the key: its public half's SHA-256.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityRun {
    pub spec: IdentitySpec,
    pub stage: Stage,
    /// The key this run made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_ms: Option<i64>,
    /// How often a profile was asked for: each has a name of its own.
    #[serde(default)]
    pub profiles: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    pub started_ms: i64,
    pub moved_ms: i64,
}

/// What a run does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdentityStep {
    /// Make a key, keep its public half's SHA-256 in the record, then give it to the Worker.
    MakeKey,
    /// The Worker does not have the key yet: look again later.
    Wait,
    /// With the key the Worker has: the bundle id and what it may do, the key's certificate
    /// (the one there, else a new one), a new profile.
    Ask,
    Fail(String),
    Over,
}

impl IdentityRun {
    pub fn new(spec: IdentitySpec, now_ms: i64) -> IdentityRun {
        IdentityRun {
            spec,
            stage: Stage::Queued,
            key: None,
            key_ms: None,
            profiles: 0,
            why: None,
            started_ms: now_ms,
            moved_ms: now_ms,
        }
    }

    pub fn open(&self) -> bool {
        matches!(self.stage, Stage::Queued | Stage::Key)
    }

    /// What to do next. `here` is the SHA-256 of the public half of the key the Worker has;
    /// `kept` the identity there is.
    pub fn next(&self, here: Option<&str>, kept: Option<&Identity>, now_ms: i64) -> IdentityStep {
        if !self.open() {
            return IdentityStep::Over;
        }
        if now_ms.saturating_sub(self.moved_ms) >= STALE_MS {
            return IdentityStep::Fail("it stood still for half an hour".into());
        }
        match (&self.key, here) {
            // This run's own key: Apple is asked for nothing before the Worker has it.
            (Some(made), Some(here)) if made == here => IdentityStep::Ask,
            (Some(_), _) => {
                if self.key_ms.is_some_and(|t| now_ms - t >= KEY_WAIT_MS) {
                    IdentityStep::Fail("the key was made, but the Worker does not have it".into())
                } else {
                    IdentityStep::Wait
                }
            }
            (None, None) => IdentityStep::MakeKey,
            // The key there is, unless the certificate for it has ended: then both anew.
            (None, Some(here)) => match kept {
                Some(k) if k.key == here && !k.certificate_holds(now_ms) => IdentityStep::MakeKey,
                _ => IdentityStep::Ask,
            },
        }
    }

    pub fn fail(&mut self, why: &str, now_ms: i64) {
        if self.open() {
            self.stage = Stage::Failed;
            self.why = Some(pigeon_apps::release::clean(why));
            self.moved_ms = now_ms;
        }
    }

    /// The next profile's name, unlike any before it.
    pub fn profile_name(&mut self) -> String {
        self.profiles += 1;
        format!(
            "{} {} {}",
            self.spec.bundle_id, self.spec.run, self.profiles
        )
    }
}

/// Refuses a second run while `other` is open.
pub fn free(other: Option<&IdentityRun>) -> Result<(), Problems> {
    match other.filter(|o| o.open()) {
        Some(o) => Err(no(
            codes::BUSY,
            format!("the signing identity {} is under way", o.spec.run),
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::good;

    const NOW: i64 = 1_798_156_800_000;

    fn spec() -> IdentitySpec {
        IdentitySpec {
            space: "home-a".into(),
            run: "20261225-identity-0a1b2c".into(),
            bundle_id: "test.example.app".into(),
            team_id: "0000000000".into(),
            name: "Example".into(),
            sign_in: false,
            push: false,
        }
    }

    fn identity(expires: &str) -> Identity {
        Identity {
            bundle_id: "test.example.app".into(),
            team_id: "0000000000".into(),
            key: "k1".into(),
            certificate: Certificate {
                id: "C1".into(),
                serial: "01".into(),
                expires: expires.into(),
                content: "AAAA".into(),
            },
            profile: Profile {
                id: "P1".into(),
                uuid: "u".into(),
                name: "n".into(),
                expires: "2027-12-25T00:00:00.000+00:00".into(),
                content: "AAAA".into(),
            },
            capabilities: vec![],
            run: "r".into(),
            made_ms: 0,
        }
    }

    const LATER: &str = "2027-12-25T00:00:00.000+00:00";
    const PAST: &str = "2026-12-01T00:00:00.000+00:00";

    #[test]
    fn a_first_run_makes_a_key_and_waits_for_the_worker_to_have_it() {
        let mut r = IdentityRun::new(spec(), NOW);
        assert_eq!(r.next(None, None, NOW), IdentityStep::MakeKey);
        r.key = Some("k1".into());
        r.key_ms = Some(NOW);
        r.stage = Stage::Key;
        assert_eq!(r.next(None, None, NOW + 1), IdentityStep::Wait);
        assert_eq!(r.next(Some("old"), None, NOW + 1), IdentityStep::Wait);
        assert_eq!(r.next(Some("k1"), None, NOW + 1), IdentityStep::Ask);
        assert!(matches!(
            r.next(None, None, NOW + KEY_WAIT_MS),
            IdentityStep::Fail(_)
        ));
        r.fail("x", NOW);
        assert_eq!(r.next(None, None, NOW), IdentityStep::Over);
    }

    #[test]
    fn a_later_run_keeps_the_key_until_its_certificate_ends() {
        let r = IdentityRun::new(spec(), NOW);
        assert_eq!(
            r.next(Some("k1"), Some(&identity(LATER)), NOW),
            IdentityStep::Ask
        );
        assert_eq!(
            r.next(Some("k1"), Some(&identity(PAST)), NOW),
            IdentityStep::MakeKey
        );
        // Its certificate is another key's: this key gets one of its own.
        assert_eq!(
            r.next(Some("k2"), Some(&identity(LATER)), NOW),
            IdentityStep::Ask
        );
        assert_eq!(
            r.next(None, Some(&identity(LATER)), NOW),
            IdentityStep::MakeKey
        );
    }

    #[test]
    fn a_release_needs_the_identity_as_the_app_is_now() {
        let mut s = Settings::of(&good()).expect("settings");
        let id = identity(LATER);
        id.usable(&s, Some("k1"), NOW).expect("usable");
        let refused = |id: &Identity, s: &Settings, key: Option<&str>| {
            let p = id.usable(s, key, NOW).expect_err("refused");
            assert_eq!(p.codes(), ["apps.publish.identity"]);
        };
        refused(&id, &s, None);
        refused(&id, &s, Some("k2"));
        refused(&identity(PAST), &s, Some("k1"));
        refused(&identity("soon"), &s, Some("k1"));
        s.sign_in = true;
        refused(&id, &s, Some("k1"));
        let mut signed = id;
        signed.capabilities = vec!["ASSOCIATED_DOMAINS".into()];
        signed.usable(&s, Some("k1"), NOW).expect("usable");
        s.push = true;
        refused(&signed, &s, Some("k1"));
    }

    #[test]
    fn each_profile_has_a_name_of_its_own() {
        let mut r = IdentityRun::new(spec(), NOW);
        assert_ne!(r.profile_name(), r.profile_name());
        assert!(free(Some(&r)).is_err());
        r.stage = Stage::Done;
        free(Some(&r)).expect("free");
    }
}
