//! What an executor keeps of the tokens it mints: each one's record ([`TokenUse`], never its
//! value), a run's [`Outcome`], how long each token lives, and the parent key it mints with. Moved from the borrower
//! host's executor (plan.md, "H: hosts as data", H1).

use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// How long a read-only token lives: the account read before a plan.
pub const READ_TTL_MS: i64 = 5 * 60_000;
/// How long a plan's token lives.
pub const WRITE_TTL_MS: i64 = 15 * 60_000;
/// How far before now a token is valid from, so a clock a little behind the provider's does
/// not make it not yet valid.
pub const MINT_SKEW_MS: i64 = 5_000;

/// `env` with its clock moved back by [`MINT_SKEW_MS`]: what a token is minted from.
pub fn skewed(env: &Env) -> Env {
    Env {
        now_ms: env.now_ms - MINT_SKEW_MS,
        entropy: env.entropy,
    }
}

/// One token an executor minted, as it is kept: never its value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUse {
    pub id: String,
    pub name: String,
    /// `read`, `write` or `bucket` ([`crate::bucket::PURPOSE_BUCKET`]).
    pub purpose: String,
    #[serde(default)]
    pub expires_on: Option<String>,
    pub minted_ms: i64,
    pub revoked: bool,
    /// The proposal it was minted for; none for a snapshot's read.
    #[serde(default)]
    pub proposal: Option<String>,
}

/// How an executor's run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Every step applied.
    Applied,
    /// Nothing applied: the plan changed, stopped, or does not hold.
    Refused,
    /// Something failed: before the plan (nothing applied) or during it (the ledger says how
    /// far).
    Failed,
}

/// What an executor's run did: how it ended, the plan made then, what it said, and every token
/// it minted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub status: Status,
    #[serde(default)]
    pub reason: Option<String>,
    /// The plan made now, by digest, and its steps in words.
    #[serde(default)]
    pub digest: Option<String>,
    #[serde(default)]
    pub lines: Vec<String>,
    /// What the run said, step by step.
    #[serde(default)]
    pub log: Vec<String>,
    pub tokens: Vec<TokenUse>,
    pub at_ms: i64,
}

impl Outcome {
    /// A run starting at `at_ms`: failed until it says otherwise.
    pub fn started(at_ms: i64) -> Self {
        Outcome {
            status: Status::Failed,
            reason: None,
            digest: None,
            lines: Vec::new(),
            log: Vec::new(),
            tokens: Vec::new(),
            at_ms,
        }
    }
}

/// Whether any of `tokens` was left unrevoked (the sweep revokes it).
pub fn left_behind(tokens: &[TokenUse]) -> bool {
    tokens.iter().any(|t| !t.revoked)
}

/// The parent key, trimmed; refused when it is not set (the owner has not added it as a
/// secret of the executor's Worker yet). `name` is the secret's name.
pub fn parent_key(value: Option<String>, name: &str) -> Result<String, Problems> {
    match value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()) {
        Some(v) => Ok(v),
        None => Err(Problems::one(Problem::error(
            codes::PARENT,
            format!(
                "the executor has no {name} yet: the owner adds it as a secret of the Worker in \
                 the dashboard (docs/keys.md)"
            ),
        ))),
    }
}
