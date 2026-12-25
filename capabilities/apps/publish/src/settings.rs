//! The selection's options (`[capabilities."apps.publish".options]`), read.

use pigeon_apps_apple::{valid_bundle_id, valid_ten};
use pigeon_kit::{OptionSpec, Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::codes;

/// How a secret's slot is written.
const SLOT: &str = r"\$\{[A-Z_]{1,64}\}";

/// The options a space's selection sets.
pub fn options() -> Vec<OptionSpec> {
    vec![
        OptionSpec::string("bundle_id")
            .label("Bundle id")
            .hint("The app's name at Apple, for good: test.example.app.")
            .pattern(r"[A-Za-z0-9-]{1,64}(\.[A-Za-z0-9-]{1,64}){1,8}")
            .mono(),
        OptionSpec::string("team_id")
            .label("Team")
            .hint("The Apple developer team's id: ten letters and digits.")
            .pattern(r"[A-Z0-9]{10}")
            .mono(),
        OptionSpec::string("asc_issuer_id")
            .label("App Store Connect issuer")
            .hint("The issuer id shown over the team's API keys.")
            .pattern(r"[0-9a-fA-F-]{36}")
            .mono(),
        OptionSpec::string("asc_key_id")
            .label("App Store Connect key id")
            .hint("The API key's id: ten letters and digits.")
            .pattern(r"[A-Z0-9]{10}")
            .mono(),
        OptionSpec::string("asc_key")
            .label("App Store Connect key")
            .hint("The Worker secret holding the API key's .p8, as ${APPLE_ASC_KEY}.")
            .pattern(SLOT)
            .mono(),
        OptionSpec::enumeration("builder", &["buildkite"])
            .label("Builder")
            .hint("Who runs the Mac.")
            .default("buildkite"),
        OptionSpec::string("buildkite_org")
            .label("Buildkite organization")
            .hint("The organization's slug.")
            .pattern(r"[a-z0-9][a-z0-9-]{0,99}")
            .mono(),
        OptionSpec::string("buildkite_pipeline")
            .label("Buildkite pipeline")
            .hint("The pipeline's slug, such as ios-release.")
            .pattern(r"[a-z0-9][a-z0-9-]{0,99}")
            .mono(),
        OptionSpec::string("buildkite_token")
            .label("Buildkite token")
            .hint("The Worker secret holding an API token with read_builds and write_builds, as ${BUILDKITE_TOKEN}.")
            .pattern(SLOT)
            .mono(),
        OptionSpec::bool("sign_in")
            .label("Sign in")
            .hint("The app signs in to the console: the association file, OAuth and the contract.")
            .default(false),
        OptionSpec::bool("push")
            .label("Push")
            .hint("The app is told when an approval waits.")
            .default(false),
        OptionSpec::string("apns_key")
            .label("Push key")
            .hint("With push: the Worker secret holding the APNs key's .p8, as ${APPLE_APNS_KEY}.")
            .pattern(SLOT)
            .mono()
            .optional()
            .shown_if("push"),
        OptionSpec::string("apns_key_id")
            .label("Push key id")
            .hint("With push: the APNs key's id.")
            .pattern(r"[A-Z0-9]{10}")
            .mono()
            .optional()
            .shown_if("push"),
    ]
}

/// The options, read. A secret is its slot's name, never its value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub bundle_id: String,
    pub team_id: String,
    pub asc_issuer_id: String,
    pub asc_key_id: String,
    pub asc_key: String,
    pub buildkite_org: String,
    pub buildkite_pipeline: String,
    pub buildkite_token: String,
    pub sign_in: bool,
    pub push: bool,
}

impl Settings {
    /// Reads the options as the record writes them (`${NAME}` unfilled): every one that is
    /// missing or wrong is named.
    pub fn of(options: &Map<String, Value>) -> Result<Settings, Problems> {
        let set = pigeon_kit::options::resolve(&self::options(), &Value::Object(options.clone()))
            .map_err(|p| {
            Problems(
                p.0.into_iter()
                    .map(|p| Problem {
                        code: codes::OPTIONS,
                        ..p
                    })
                    .collect(),
            )
        })?;
        let mut out = Problems::new();
        let mut bad = |k: &str, why: &str| {
            out.push(Problem::error(codes::OPTIONS, why).at_path(k));
        };
        let text = |k: &str| set.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        let on = |k: &str| set.get(k).and_then(Value::as_bool).unwrap_or(false);
        let slot = |k: &str| {
            text(k)
                .strip_prefix("${")
                .and_then(|s| s.strip_suffix('}'))
                .unwrap_or("")
                .to_owned()
        };
        let s = Settings {
            bundle_id: text("bundle_id"),
            team_id: text("team_id"),
            asc_issuer_id: text("asc_issuer_id"),
            asc_key_id: text("asc_key_id"),
            asc_key: slot("asc_key"),
            buildkite_org: text("buildkite_org"),
            buildkite_pipeline: text("buildkite_pipeline"),
            buildkite_token: slot("buildkite_token"),
            sign_in: on("sign_in"),
            push: on("push"),
        };
        if !valid_bundle_id(&s.bundle_id) {
            bad(
                "bundle_id",
                "a bundle id is letters, digits and - in parts with dots",
            );
        }
        if !valid_ten(&s.team_id) {
            bad("team_id", "a team id is ten capitals and digits");
        }
        if s.asc_key.is_empty() {
            bad(
                "asc_key",
                "name the Worker secret holding the key, as ${APPLE_ASC_KEY}",
            );
        }
        if s.buildkite_token.is_empty() {
            bad(
                "buildkite_token",
                "name the Worker secret holding the token, as ${BUILDKITE_TOKEN}",
            );
        }
        if s.push && (text("apns_key").is_empty() || text("apns_key_id").is_empty()) {
            bad("push", "push needs apns_key and apns_key_id");
        }
        if s.push && !s.sign_in {
            bad(
                "push",
                "push needs sign_in: a device is registered by a signed-in app",
            );
        }
        out.into_result(s)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;

    use super::*;

    pub(crate) fn good() -> Map<String, Value> {
        json!({
            "bundle_id": "test.example.app", "team_id": "0000000000",
            "asc_issuer_id": "00000000-0000-0000-0000-000000000000",
            "asc_key_id": "0000000000", "asc_key": "${APPLE_ASC_KEY}",
            "builder": "buildkite", "buildkite_org": "example",
            "buildkite_pipeline": "ios-release", "buildkite_token": "${BUILDKITE_TOKEN}",
            "sign_in": false, "push": false
        })
        .as_object()
        .expect("an object")
        .clone()
    }

    #[test]
    fn the_designs_example_reads() {
        let s = Settings::of(&good()).expect("reads");
        assert_eq!(
            (s.asc_key.as_str(), s.buildkite_token.as_str()),
            ("APPLE_ASC_KEY", "BUILDKITE_TOKEN")
        );
        let mut least = good();
        for k in ["builder", "sign_in", "push"] {
            least.remove(k);
        }
        assert_eq!(Settings::of(&least).expect("the defaults"), s);
    }

    #[test]
    fn what_is_missing_or_wrong_is_refused() {
        for (k, v) in [
            ("bundle_id", json!("example")),
            ("bundle_id", Value::Null),
            ("team_id", json!("short")),
            ("asc_key", json!("the key itself")),
            ("buildkite_token", Value::Null),
            ("builder", json!("other")),
            ("buildkite_org", json!("../x")),
            ("push", json!(true)),
        ] {
            let mut o = good();
            if v.is_null() {
                o.remove(k);
            } else {
                o.insert(k.into(), v.clone());
            }
            let p = Settings::of(&o).expect_err(k);
            assert!(
                p.codes().iter().all(|c| *c == "apps.publish.options"),
                "{p}"
            );
        }
    }
}
