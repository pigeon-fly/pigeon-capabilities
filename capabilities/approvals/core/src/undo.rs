//! Undo (design.md, "The grant": "Undo"): only reversible changes pass the floor, so what a
//! delegate approved can be taken back.
//!
//! - **Within the hold**, nothing has run: the person stops it ([`Approval::stop`]); signed in
//!   is enough, since stopping only narrows.
//! - **Once it ran**, each subject's run recorded how to reverse it ([`Undo`], from the
//!   `undo` subject in the write's answer); undoing is an ordinary proposal of those subjects,
//!   in reverse order ([`proposal`]), decided by the policy and the floor like any other. An
//!   undo of a create is a delete, so it waits for the person.

use pigeon_kit::problem::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::record::{Approval, Lifetime, Proposal, RunStatus, State};

/// How an approval can be taken back now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "how", rename_all = "snake_case")]
pub enum Way {
    /// Held: stop it before `until_ms`, and nothing runs.
    Stop { until_ms: i64 },
    /// It ran: propose these subjects' reversal (`subjects` of them, `missing` with no way).
    Propose { subjects: usize, missing: usize },
    /// Nothing to take back: it has not been approved, did not run, or ran nothing.
    Nothing,
}

/// How `a` can be taken back at `now_ms`.
pub fn way(a: &Approval, now_ms: i64) -> Way {
    if let (true, Some(until_ms)) = (a.is_held(now_ms), a.held_until_ms) {
        return Way::Stop { until_ms };
    }
    match &a.run {
        Some(run) if a.state == State::Executed && run.status != RunStatus::Running => {
            let subjects = run.undo.iter().filter(|u| u.subject.is_some()).count();
            let missing = run.results.len().saturating_sub(subjects);
            if run.results.is_empty() {
                Way::Nothing
            } else {
                Way::Propose { subjects, missing }
            }
        }
        _ => Way::Nothing,
    }
}

/// The ordinary proposal that reverses what `a` ran, proposed by `by`: each recorded undo
/// subject, last first, after `a`. `approvals.undo` when `a` did not run, or recorded no way
/// to reverse anything it ran.
pub fn proposal(a: &Approval, by: &str, reason: &str) -> Result<Proposal, Problems> {
    let refuse = |message: String| {
        Problems::one(Problem::error(crate::codes::UNDO, message).with("id", a.id.as_str()))
    };
    let Some(run) = a.run.as_ref().filter(|r| r.status != RunStatus::Running) else {
        return Err(refuse(format!(
            "approval {} has not run: stop it instead, while it is held",
            a.id
        )));
    };
    let mut subjects: Vec<_> = run
        .undo
        .iter()
        .filter(|u| u.index < run.results.len())
        .filter_map(|u| u.subject.clone())
        .collect();
    if subjects.is_empty() {
        return Err(refuse(format!(
            "approval {} recorded no way to reverse what it ran",
            a.id
        )));
    }
    subjects.reverse();
    Ok(Proposal {
        subjects,
        proposer: by.to_owned(),
        reason: if reason.trim().is_empty() {
            format!("undo {}", a.id)
        } else {
            format!("undo {}: {reason}", a.id)
        },
        lifetime: Lifetime::Draft,
        after: Some(a.id.clone()),
    })
}
