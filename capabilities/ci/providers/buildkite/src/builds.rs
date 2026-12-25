//! A build asked for by a host: Buildkite's REST request and what is read from each answer.
//! The host sends it with the organization's API token (`read_builds`, `write_builds`).

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::codes;

/// Where every request goes.
pub const HOST: &str = "https://api.buildkite.com";

/// The most characters of Buildkite's own words that are kept.
const SAID_MAX: usize = 300;

/// One request: `GET` without a body, `POST` with one.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub path: String,
    pub body: Option<Value>,
}

/// A build to make.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewBuild {
    pub commit: String,
    pub branch: String,
    pub message: String,
    /// The build's environment. Anyone who can see the build can read it: never a secret.
    #[serde(default)]
    pub env: Vec<(String, String)>,
    /// What [`find`] finds it by.
    #[serde(default)]
    pub meta_data: Vec<(String, String)>,
}

/// Whether `s` is an organization's or a pipeline's slug: it goes in a path.
pub fn valid_slug(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

fn builds(org: &str, pipeline: &str) -> Result<String, Problems> {
    if !valid_slug(org) || !valid_slug(pipeline) {
        return Err(no("a slug is a-z, 0-9 and `-`"));
    }
    Ok(format!(
        "/v2/organizations/{org}/pipelines/{pipeline}/builds"
    ))
}

fn no(why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::BUILD, why))
}

/// Asks for a build. A pipeline's branch filter does not stop it: the host decided already.
pub fn create(org: &str, pipeline: &str, b: &NewBuild) -> Result<Ask, Problems> {
    let map = |pairs: &[(String, String)]| -> Map<String, Value> {
        pairs.iter().map(|(k, v)| (k.clone(), json!(v))).collect()
    };
    if b.commit.len() != 40 || !b.commit.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(no("a build is asked for at a commit's full id"));
    }
    Ok(Ask {
        path: builds(org, pipeline)?,
        body: Some(json!({
            "commit": b.commit,
            "branch": b.branch,
            "message": b.message,
            "env": map(&b.env),
            "meta_data": map(&b.meta_data),
            "ignore_pipeline_branch_filters": true,
        })),
    })
}

/// The builds holding this meta-data, newest first: the one an ask made whose answer was lost.
pub fn find(org: &str, pipeline: &str, key: &str, value: &str) -> Result<Ask, Problems> {
    let plain = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    };
    if !plain(key) || !plain(value) {
        return Err(no("a build is looked up by plain meta-data"));
    }
    Ok(Ask {
        path: format!("{}?meta_data[{key}]={value}", builds(org, pipeline)?),
        body: None,
    })
}

/// One build, by its number.
pub fn get(org: &str, pipeline: &str, number: u64) -> Result<Ask, Problems> {
    Ok(Ask {
        path: format!("{}/{number}", builds(org, pipeline)?),
        body: None,
    })
}

/// A build as Buildkite shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Build {
    pub id: String,
    pub number: u64,
    pub state: String,
    pub web_url: Option<String>,
    pub commit: String,
}

impl Build {
    fn read(v: &Value) -> Result<Build, Problems> {
        let text = |k: &str| v[k].as_str().map(str::to_owned);
        let (Some(id), Some(number)) = (text("id"), v["number"].as_u64()) else {
            return Err(no("Buildkite's build has no id or number"));
        };
        Ok(Build {
            id,
            number,
            state: text("state").unwrap_or_default(),
            web_url: text("web_url").filter(|u| u.starts_with("https://buildkite.com/")),
            commit: text("commit").unwrap_or_default(),
        })
    }

    /// Whether it ended without passing: nothing more comes from its job.
    pub fn lost(&self) -> bool {
        matches!(
            self.state.as_str(),
            "failed" | "canceled" | "skipped" | "not_run" | "waiting_failed"
        )
    }
}

/// An answer's JSON when its status is a success, else Buildkite's own reason.
pub fn answer(status: u16, body: &[u8]) -> Result<Value, Problems> {
    let v: Option<Value> = serde_json::from_slice(body).ok();
    if (200..300).contains(&status) {
        return v.ok_or_else(|| no("Buildkite's answer is not JSON"));
    }
    let said: String = v
        .as_ref()
        .and_then(|v| v["message"].as_str())
        .unwrap_or("")
        .chars()
        .take(SAID_MAX)
        .collect();
    let mut p = Problem::error(codes::BUILD, format!("Buildkite answered {status}: {said}"));
    if status == 429 || status >= 500 {
        p = p.retry(60_000);
    }
    Err(Problems::one(p))
}

/// [`create`]'s or [`get`]'s answer.
pub fn read(v: &Value) -> Result<Build, Problems> {
    Build::read(v)
}

/// [`find`]'s answer: the newest build, if any.
pub fn read_found(v: &Value) -> Result<Option<Build>, Problems> {
    v.as_array()
        .ok_or_else(|| no("Buildkite's builds are not a list"))?
        .first()
        .map(Build::read)
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build() -> NewBuild {
        NewBuild {
            commit: "a".repeat(40),
            branch: "main".into(),
            message: "Example 0.1.0 (7)".into(),
            env: vec![("PIGEON_RELEASE".into(), "r-1".into())],
            meta_data: vec![("pigeon-release".into(), "r-1".into())],
        }
    }

    #[test]
    fn a_build_is_asked_for_at_its_commit() {
        let a = create("example", "ios-release", &build()).expect("asks");
        assert_eq!(
            a.path,
            "/v2/organizations/example/pipelines/ios-release/builds"
        );
        let b = a.body.expect("a body");
        assert_eq!(b["env"]["PIGEON_RELEASE"], "r-1");
        assert_eq!(b["meta_data"]["pigeon-release"], "r-1");
        assert_eq!(b["commit"], "a".repeat(40));
        let mut head = build();
        head.commit = "HEAD".into();
        assert!(create("example", "ios-release", &head).is_err());
    }

    #[test]
    fn a_slug_or_value_that_would_leave_its_path_is_refused() {
        for s in ["", "../x", "a/b", "A", "-a", "a?b"] {
            assert!(create(s, "ios-release", &build()).is_err(), "{s}");
            assert!(get("example", s, 1).is_err(), "{s}");
        }
        assert!(find("example", "ios-release", "k", "a&b=c").is_err());
        assert_eq!(
            find("example", "ios-release", "pigeon-release", "r-1")
                .expect("asks")
                .path,
            "/v2/organizations/example/pipelines/ios-release/builds?meta_data[pigeon-release]=r-1"
        );
    }

    #[test]
    fn answers_read() {
        let v = json!({"id": "b-1", "number": 3, "state": "scheduled", "commit": "a", "web_url": "javascript:x"});
        let b = read(&v).expect("reads");
        assert_eq!((b.number, b.web_url.clone(), b.lost()), (3, None, false));
        assert_eq!(read_found(&json!([v])).expect("reads"), Some(b));
        assert_eq!(read_found(&json!([])).expect("reads"), None);
        assert!(read(&json!({"id": "b-1"})).is_err());
        assert!(answer(200, b"x").is_err());
        let p = answer(422, br#"{"message":"No commit"}"#).expect_err("refused");
        assert_eq!(p.codes(), ["ci.buildkite.build"]);
        assert!(p.to_string().contains("422: No commit"));
    }
}
