//! A retire plan as the one subject of the `retire` write. Destructive and never delegable:
//! the person approves the whole teardown, with what each step does and the state of what it
//! touches as its basis.

use pigeon_kit::declare::Effect;
use pigeon_kit::{Address, Observed, Problem, Problems, Subject};
use serde::{Deserialize, Serialize};

use crate::plan::{Inputs, Plan};
use crate::step::Step;
use crate::{NAME, codes};

/// The write a space is retired by.
pub const RETIRE: &str = "retire";

/// One step of the subject, with its effects.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Planned {
    pub effects: Vec<Effect>,
    #[serde(rename = "do")]
    pub step: Step,
}

/// The change a `retire` subject carries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub space: String,
    /// The plan's digest.
    pub plan: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// The steps that change something, in order.
    pub steps: Vec<Planned>,
    /// Every line of the plan, kept ones included.
    pub lines: Vec<String>,
}

/// What `what` holds now, from the inputs the plan was made from.
pub fn state(i: &Inputs, what: &str) -> Result<String, Problems> {
    if let Some(peer) = what.strip_prefix("record:") {
        return match i.others.iter().find(|o| o.id == peer) {
            Some(r) => Ok(pigeon_spaces::digest(r)?.to_string()),
            None => Ok(pigeon_spaces_plan::account::ABSENT.to_owned()),
        };
    }
    if let Some(b) = what.strip_prefix("objects:") {
        return Ok(i.objects.get(b).copied().unwrap_or(0).to_string());
    }
    Ok(i.account.state(what))
}

/// The subject that retires `i.record` by `plan`; `spaces.retire.blocked` when a step stops
/// it, `spaces.retire.home` for the home space.
pub fn subject(plan: &Plan, i: &Inputs) -> Result<Subject, Problems> {
    if let Some(why) = crate::plan::refusal(&i.record) {
        return Err(Problems::one(
            Problem::error(codes::HOME, why).with("space", plan.space.as_str()),
        ));
    }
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
                    codes::BLOCKED,
                    format!("the space cannot be retired: {line}"),
                )
                .with("space", plan.space.as_str()),
            );
        }
        return Err(p);
    }
    let change = Change {
        space: plan.space.clone(),
        plan: plan.digest.to_string(),
        account_id: plan.account_id.clone(),
        steps: plan
            .changes()
            .map(|s| Planned {
                effects: s.effects(),
                step: s.clone(),
            })
            .collect(),
        lines: plan.lines(),
    };
    let mut subject = Subject::typed(Address::new(plan.space.as_str(), NAME, RETIRE), &change)?
        .observed("record", pigeon_spaces::digest(&i.record)?.to_string());
    let mut whats: Vec<String> = plan.changes().flat_map(Step::observes).collect();
    whats.sort();
    whats.dedup();
    for w in whats {
        let s = state(i, &w)?;
        subject.basis.push(Observed::new(w, s));
    }
    Ok(subject)
}
