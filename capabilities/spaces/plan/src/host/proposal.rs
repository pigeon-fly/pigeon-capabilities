//! A proposal: what a host's plan is made from, but the account. The command line sends it
//! with the digest it planned against the executor's last read; the executor plans it again
//! on arrival and once more, against a fresh read, before it applies the approved digest.
//! Moved from the borrower host (plan.md, "H: hosts as data", H1).

use pigeon_kit::{Problem, Problems};
use pigeon_spaces::{Account, Record};
use pigeon_web::publish::Manifest;
use serde::{Deserialize, Serialize};

use super::run::BundleRef;
use super::{HostPlan, HostStep};
use crate::codes;
use crate::step::Step;

/// What a plan is made from, besides the account.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inputs {
    /// The space's record (`.pigeon/space.toml`), as text.
    pub record: String,
    /// The host's settings (`host/host.toml`), as text.
    pub host: String,
    /// The site's build, by its objects' hashes.
    #[serde(default)]
    pub site: Option<Manifest>,
    /// The Worker bundle, by its modules' hashes.
    #[serde(default)]
    pub bundle: Option<BundleRef>,
}

impl Inputs {
    /// The site's manifest holds, when there is one.
    pub fn check(&self) -> Result<(), Problems> {
        match &self.site {
            Some(m) => m.check(),
            None => Ok(()),
        }
    }
}

/// What a proposal sends: the inputs and the digest the command line planned.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submitted {
    pub inputs: Inputs,
    pub digest: String,
}

/// The account the space runs in: the host's own (`host_account`, for a `home` record), else
/// the record's linked account; 32 lowercase hex digits.
pub fn account_id(record: &Record, host_account: &str) -> Result<String, Problems> {
    let a = match (&record.account, host_account.trim()) {
        (_, a) if !a.is_empty() => a,
        (
            Account::Linked {
                account_id: Some(a),
            },
            _,
        ) => a.as_str(),
        _ => "",
    };
    if a.len() == 32 && a.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(a.to_owned())
    } else {
        Err(Problems::one(Problem::error(
            codes::HOST,
            "no account: host.toml's account = \"<32 lowercase hex>\", or the record's linked \
             account_id",
        )))
    }
}

/// The space steps of `plan` that change something: what a token is minted for.
pub fn space_changes(plan: &HostPlan) -> Vec<Step> {
    plan.changes()
        .filter_map(|s| match s {
            HostStep::Space(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}
