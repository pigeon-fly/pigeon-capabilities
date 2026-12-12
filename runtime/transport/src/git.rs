//! What the command line and the Worker's console agree on for a space's git host in
//! Artifacts (plan.md A2, A5): the git token a proposer asks for ([`TOKEN_PATH`]) and what may
//! be issued without the owner ([`decide`]), and a branch landed on canonical `main` by
//! fast-forward ([`LAND_PATH`]).

use pigeon_cloud_cloudflare::artifacts::Scope;
use pigeon_kit::problem::{Code, Problem, Problems};
use serde::{Deserialize, Serialize};

/// Where a proposer asks for a git token ([`TokenAsk`] in, [`TokenAnswer`] out).
pub const TOKEN_PATH: &str = "/_pigeon/console/git/token";
/// Where a proposer asks for a branch of the work fork to land on canonical `main`
/// ([`LandAsk`] in, [`LandAnswer`] out).
pub const LAND_PATH: &str = "/_pigeon/console/git/land";

/// An ask a git route refuses.
pub const REFUSED: Code = Code::new("runtime.git");

fn refused(message: String) -> Problems {
    Problems::one(Problem::error(REFUSED, message))
}

/// The longest a read token lives: a day.
pub const READ_TTL_MAX_S: u64 = 24 * 60 * 60;
/// The longest a write token lives: an hour.
pub const WRITE_TTL_MAX_S: u64 = 60 * 60;
/// How long a token lives when the ask names no time: an hour.
pub const TTL_DEFAULT_S: u64 = 60 * 60;

/// Which of the space's two repositories.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Which {
    /// The canonical repository: `main` moves only by a landing.
    Canonical,
    /// The work fork, where agents push their branches.
    Work,
}

impl Which {
    pub fn as_str(self) -> &'static str {
        match self {
            Which::Canonical => "canonical",
            Which::Work => "work",
        }
    }

    /// The repository's name, for a space whose canonical repository is `canonical`.
    pub fn name(self, canonical: &str) -> String {
        match self {
            Which::Canonical => canonical.to_owned(),
            Which::Work => format!("{canonical}{}", pigeon_spaces_plan::artifacts::WORK_SUFFIX),
        }
    }
}

/// A git token asked for. With `proposal`, the token an approved proposal of the asker's
/// allows is claimed (the canonical write token, once); `repo` and `scope` are then the
/// proposal's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenAsk {
    pub repo: Which,
    pub scope: Scope,
    /// Seconds; [`TTL_DEFAULT_S`] when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<String>,
}

/// What the console does with a [`TokenAsk`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Issued to the asker now, for `ttl_s` seconds.
    Issue { ttl_s: u64 },
    /// Filed as a proposal the owner approves with the passkey; claimed once approved.
    Propose { ttl_s: u64 },
}

/// What may be issued for `ask` (its `proposal` aside): a read token for either repository up
/// to a day, a write token for the work fork up to an hour, directly; a write token for the
/// canonical repository, up to an hour, only through the owner's approval. Why not, when it
/// is refused.
pub fn decide(ask: &TokenAsk) -> Result<Decision, Problems> {
    let ttl_s = ask.ttl.unwrap_or(TTL_DEFAULT_S);
    let max = match ask.scope {
        Scope::Read => READ_TTL_MAX_S,
        Scope::Write => WRITE_TTL_MAX_S,
    };
    let min = pigeon_cloud_cloudflare::artifacts::REPO_TOKEN_TTL_MIN_S;
    if !(min..=max).contains(&ttl_s) {
        return Err(refused(format!(
            "a {} token lives {min} to {max} seconds, not {ttl_s}",
            ask.scope.as_str()
        )));
    }
    Ok(match (ask.repo, ask.scope) {
        (Which::Canonical, Scope::Write) => Decision::Propose { ttl_s },
        _ => Decision::Issue { ttl_s },
    })
}

/// A git token issued (`token` its value: once, never kept), or a proposal filed for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenAnswer {
    /// The token's value, when it was issued.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// The repository's git remote.
    pub remote: String,
    /// The other repository's remote: the work fork's beside the canonical's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_remote: Option<String>,
    /// The proposal filed, when the token waits for the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<String>,
    /// The proposal's state in words (`waiting`, `approved, queued`, `applied`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// A branch of the work fork to land on canonical `main`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LandAsk {
    pub branch: String,
}

/// How a landing ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Landed {
    /// `main` moved from `before` to `after`.
    Landed,
    /// `main` is the branch's tip already.
    UpToDate,
    /// `main` is not an ancestor of the branch's tip, or moved while it landed: rebase on
    /// `main` (its tip is `main`) and land again.
    Behind,
}

/// What a landing answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LandAnswer {
    pub status: Landed,
    pub branch: String,
    /// `main` before.
    pub before: String,
    /// The branch's tip: `main` after, when it landed.
    pub after: String,
    /// `main`'s tip as it is now.
    pub main: String,
}

/// Whether `branch` is a branch name a landing takes: a ref under `refs/heads/` that git
/// would take, never `main` itself.
pub fn branch_ok(branch: &str) -> Result<(), Problems> {
    let bad = branch.is_empty()
        || branch.len() > 200
        || branch == pigeon_spaces_plan::artifacts::DEFAULT_BRANCH
        || branch.starts_with('/')
        || branch.ends_with('/')
        || branch.ends_with(".lock")
        || branch.starts_with('-')
        || branch.contains("..")
        || branch.contains("//")
        || branch.contains("@{")
        || branch
            .bytes()
            .any(|b| b <= b' ' || b == 0x7f || b"~^:?*[\\".contains(&b));
    if bad {
        return Err(refused(format!(
            "{branch:?} is not a branch a landing takes"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(repo: Which, scope: Scope, ttl: Option<u64>) -> TokenAsk {
        TokenAsk {
            repo,
            scope,
            ttl,
            proposal: None,
        }
    }

    #[test]
    fn reads_and_the_work_forks_writes_are_issued_and_a_canonical_write_is_proposed() {
        assert_eq!(
            decide(&ask(Which::Canonical, Scope::Read, Some(86_400))),
            Ok(Decision::Issue { ttl_s: 86_400 })
        );
        assert_eq!(
            decide(&ask(Which::Work, Scope::Write, None)),
            Ok(Decision::Issue { ttl_s: 3600 })
        );
        assert_eq!(
            decide(&ask(Which::Canonical, Scope::Write, Some(600))),
            Ok(Decision::Propose { ttl_s: 600 })
        );
        // A write lives an hour at most, a read a day, any token a minute at least.
        assert!(decide(&ask(Which::Work, Scope::Write, Some(3601))).is_err());
        assert!(decide(&ask(Which::Canonical, Scope::Write, Some(7200))).is_err());
        assert!(decide(&ask(Which::Work, Scope::Read, Some(86_401))).is_err());
        assert!(decide(&ask(Which::Work, Scope::Read, Some(59))).is_err());
    }

    #[test]
    fn an_ask_reads_as_the_command_line_sends_it() {
        let a: TokenAsk =
            serde_json::from_str(r#"{"repo":"work","scope":"write","ttl":600}"#).unwrap();
        assert_eq!(a, ask(Which::Work, Scope::Write, Some(600)));
        assert!(serde_json::from_str::<TokenAsk>(r#"{"repo":"other","scope":"read"}"#).is_err());
        assert_eq!(Which::Work.name("home-a"), "home-a-work");
        assert_eq!(Which::Canonical.name("home-a"), "home-a");
    }

    #[test]
    fn a_landing_takes_a_branch_and_never_main() {
        assert!(branch_ok("agent/fix-1").is_ok());
        for b in ["", "main", "a..b", "a b", "-x", "x.lock", "a:b", "/a", "a/"] {
            assert!(branch_ok(b).is_err(), "{b:?}");
        }
    }
}
