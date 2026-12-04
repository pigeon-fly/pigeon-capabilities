//! Machines wait as an effect (design.md, "Machines wait as an effect"): a machine asks
//! `Common::Approve(subject)` and answers `Step::Wait`; the host files the subject as a
//! proposal ([`proposal_for`]), runs it through a [`Flow`](crate::Flow), and answers the
//! machine when the approval ends ([`answer`]). For a machine's subject, "running" it is
//! answering the machine: the executor's checks (policy and basis again, once) come first.

use pigeon_kit::machine::{Common, Reply};
use pigeon_kit::problem::{Problem, Problems};

use crate::record::{Approval, Lifetime, Proposal, State};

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
