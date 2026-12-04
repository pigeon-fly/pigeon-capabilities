//! Machines wait as an effect (design.md, "Machines wait as an effect"): a machine asks
//! `Common::Approve(subject)` and answers `Step::Wait`; the host files the subject as a
//! proposal ([`proposal_for`]), runs it through a [`Flow`](crate::Flow), and answers the
//! machine when the approval ends ([`answer`]). For a machine's subject, "running" it is
//! answering the machine: the executor's checks (policy and basis again, once) come first.
//!
//! A delegate may answer it under a grant, so a long import does not stall overnight: the
//! approval is then held ([`Waiting::Held`]) and the machine is answered only once the hold
//! has passed and the executor has checked the grant, the floor, the policy and the basis
//! again. Until then [`answer`] is `None`, and [`waiting`] says what it waits for.

use pigeon_kit::machine::{Common, Reply};
use pigeon_kit::problem::{Problem, Problems};

use pigeon_policy::Party;
use serde::{Deserialize, Serialize};

use crate::record::{Approval, Lifetime, Proposal, State, Via};

/// What a waiting machine's approval waits for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "for", rename_all = "snake_case")]
pub enum Waiting {
    /// Its approvers: these parties have not approved.
    Approvers { missing: Vec<Party> },
    /// A delegate approved it for the person under `grant`; it may run from `until_ms`, and
    /// the person may stop it until then.
    Held {
        by: String,
        grant: String,
        reason: String,
        until_ms: i64,
    },
    /// Approved: the executor checks it again and runs it.
    Checking,
    /// It has ended: [`answer`] says how.
    Ended,
}

/// What `a` waits for at `now_ms`.
pub fn waiting(a: &Approval, now_ms: i64) -> Waiting {
    match a.state {
        State::Proposed => Waiting::Approvers {
            missing: a.missing(),
        },
        State::Approved if a.is_held(now_ms) => {
            let d = a.delegated().last();
            Waiting::Held {
                by: d.map(|d| d.by.clone()).unwrap_or_default(),
                grant: match d.map(|d| &d.via) {
                    Some(Via::Grant(g)) => g.clone(),
                    _ => String::new(),
                },
                reason: d.map(|d| d.reason.clone()).unwrap_or_default(),
                until_ms: a.held_until_ms.unwrap_or(now_ms),
            }
        }
        State::Approved => Waiting::Checking,
        _ => Waiting::Ended,
    }
}

/// The proposal a machine's `Common::Approve` files, proposed by `machine:<component>`
/// (`None` for any other effect).
pub fn proposal_for(effect: &Common, component: &str, run: &str) -> Option<Proposal> {
    match effect {
        Common::Approve(subject) => Some(Proposal {
            subjects: vec![subject.clone()],
            proposer: format!("machine:{component}"),
            reason: format!("asked by run {run} of {component}"),
            lifetime: Lifetime::Draft,
            after: None,
        }),
        _ => None,
    }
}

/// What the waiting machine is answered, once the approval has ended: `approved` with the
/// digest when the executor claimed it, `declined` with why when it was refused, expired or
/// went stale; `None` while it still waits (approved but not yet checked again counts as
/// waiting).
pub fn answer(a: &Approval) -> Option<Reply> {
    match a.state {
        State::Proposed | State::Approved => None,
        State::Executed => Some(Reply::Approved {
            digest: a.digest.to_string(),
        }),
        State::Denied | State::Expired | State::Stale => {
            let problems = match &a.ended {
                Some(e) => Problems::one(
                    Problem::error(e.code.clone(), e.message.clone()).with("id", a.id.as_str()),
                ),
                None => Problems::one(Problem::error(
                    pigeon_kit::codes::approval::DENIED,
                    format!("approval {} was refused", a.id),
                )),
            };
            Some(Reply::Declined { problems })
        }
    }
}
