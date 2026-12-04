//! A plan as subjects of the `apply` write (design.md, "Writes declare their effects").
//!
//! `apply` is declared `computed`: each subject lists the steps it applies and each step's
//! effects, and is judged by those. A plan's changes are split in two subjects: what only
//! makes or updates (a delegate may approve it under a grant, within the `space` and `kinds`
//! it bounds) and what removes or revokes (destructive: the person's alone, by the floor).
//! Each subject's basis is the record's digest and the state of exactly what its steps touch,
//! so applying one leaves the other fresh.

use pigeon_kit::declare::Effect;
use pigeon_kit::{Address, Problem, Problems, Subject};
use pigeon_spaces::Record;
use serde::{Deserialize, Serialize};

use crate::account::Account;
use crate::plan::Plan;
use crate::step::Step;
use crate::{NAME, codes};

/// The write a plan is applied by.
pub const APPLY: &str = "apply";

/// One step of a subject, with its effects.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Planned {
    pub effects: Vec<Effect>,
    #[serde(rename = "do")]
    pub step: Step,
}

/// The change an `apply` subject carries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub space: String,
    /// The plan's digest.
    pub plan: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// The kinds of its steps, sorted: what a grant may bound.
    pub kinds: Vec<String>,
    pub steps: Vec<Planned>,
    /// The steps in words.
    pub lines: Vec<String>,
}

/// The subjects that apply `plan`, made from `record` and read from `account`: none when it
/// changes nothing; `spaces.plan.stopped` when a step stops it.
pub fn subjects(plan: &Plan, record: &Record, account: &Account) -> Result<Vec<Subject>, Problems> {
    let stops: Vec<String> = plan
        .steps
        .iter()
        .filter(|s| s.stops())
        .map(Step::line)
        .collect();
    if !stops.is_empty() {
        let mut p = Problems::new();
        for line in stops {
            p.push(
                Problem::error(
                    codes::STOPPED,
                    format!("the plan cannot be applied: {line}"),
                )
                .with("space", plan.space.as_str()),
            );
        }
        return Err(p);
    }
    let basis = pigeon_spaces::digest(record)?.to_string();
    let (making, removing): (Vec<&Step>, Vec<&Step>) = plan.changes().partition(|s| s.creates());
    let mut out = Vec::new();
    for group in [making, removing] {
        if group.is_empty() {
            continue;
        }
        let mut kinds: Vec<String> = group.iter().map(|s| s.name().to_owned()).collect();
        kinds.sort();
        kinds.dedup();
        let change = Change {
            space: plan.space.clone(),
            plan: plan.digest.to_string(),
            account_id: plan.account_id.clone(),
            kinds,
            steps: group
                .iter()
                .map(|s| Planned {
                    effects: s.effects(),
                    step: (*s).clone(),
                })
                .collect(),
            lines: group.iter().map(|s| s.line()).collect(),
        };
        let mut subject = Subject::typed(Address::new(plan.space.as_str(), NAME, APPLY), &change)?
            .observed("record", basis.as_str());
        let mut whats: Vec<String> = group.iter().flat_map(|s| s.observes()).collect();
        whats.sort();
        whats.dedup();
        subject
            .basis
            .extend(account.observe(whats.iter().map(String::as_str)));
        out.push(subject);
    }
    Ok(out)
}
