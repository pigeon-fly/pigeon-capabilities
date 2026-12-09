//! Approvals: one subject, one executor (design.md, "Approvals: one subject, one executor").
//!
//! Ported from the platform's `pigeon_core::approval`, made general. Every change is a
//! [`Subject`](pigeon_kit::Subject) (an addressed, typed change with the basis it was proposed
//! on); a proposal is a bundle of them ([`Proposal`]), decided by the policy
//! ([`executor::plan`]) into an [`Approval`] with one digest and one approver set. Each party
//! approves that digest ([`Approval::decide`]); once approved, the host's executor checks the
//! policy and the basis again and claims it before anything runs ([`executor::claim`]), then
//! runs each subject once under its key ([`executor::Order`]). [`Flow`] is the whole life as a
//! machine, so it runs the same on any host and its transcripts are its fixtures.
//!
//! Two rules do not change: every approval is used once, and nothing runs without the policy
//! checked again when it runs.
//!
//! ```
//! use pigeon_approvals::{Approval, Approver, Proposal, State};
//! use pigeon_kit::{Address, Env, Subject};
//! use pigeon_policy::ApproverSet;
//! use serde_json::json;
//!
//! let env = Env::test();
//! let to = Address::new("home-a", "email.backfill", "start");
//! let proposal = Proposal {
//!     subjects: vec![Subject::new(to.clone(), json!({"mailboxes": "all"}))],
//!     proposer: "ai-agent:planner".into(),
//!     reason: String::new(),
//!     lifetime: Default::default(),
//!     after: None,
//! };
//! let mut a = Approval::new(&env, proposal, ApproverSet::person(&to.space), None, vec![]);
//! let person = Approver::owner("person-b", &to.space);
//! a.decide(&person, true, &a.digest.to_string(), "", env.now_ms).unwrap();
//! assert_eq!(a.state, State::Approved);
//! ```
#![forbid(unsafe_code)]

pub mod executor;
pub mod floor;
pub mod flow;
pub mod machine;
pub mod record;
pub mod sensitive;
pub mod undo;

use pigeon_kit::declare::{CodeSpec, MachineSpec, NextKind, code};
use pigeon_kit::machine::{Pure, args, output, unknown_tool};
use pigeon_kit::problem::Problems;
use pigeon_kit::{Declaration, Env, tool};
use serde::Deserialize;
use serde_json::{Value, json};

pub use executor::{Current, Declared, GrantNow, Order};
pub use floor::{Bar, Why};
pub use flow::{Effect, Flow, Outcome, Receipt};
pub use record::{
    Approval, Approver, Decided, Ended, Lifetime, Proposal, Remote, RunRecord, RunStatus, State,
    Undo, Via,
};

/// This capability's own problem codes (kit's `approval.*` family covers the rest).
pub mod codes {
    use pigeon_kit::Code;

    /// A proposal names a write the host does not carry.
    pub const UNKNOWN_WRITE: Code = Code::new("approvals.unknown_write");
    /// A proposer has too many proposals waiting.
    pub const TOO_MANY: Code = Code::new("approvals.too_many");
    /// A proposal holds no subjects, or too many.
    pub const BUNDLE: Code = Code::new("approvals.bundle");
    /// A delegate approved it and it is held: it runs once the hold has passed.
    pub const HELD: Code = Code::new("approvals.held");
    /// There is nothing to take back, or no recorded way to.
    pub const UNDO: Code = Code::new("approvals.undo");
    /// A delegate approves without saying why.
    pub const REASON: Code = Code::new("approvals.reason");
    /// A change shows an effect its write does not declare.
    pub const EFFECTS: Code = Code::new("approvals.effects");
}

fn codes_declared() -> Vec<CodeSpec> {
    vec![
        code(codes::UNKNOWN_WRITE).summary("The proposal names a write this host does not carry."),
        code(codes::TOO_MANY)
            .summary("The proposer has too many proposals waiting.")
            .next(NextKind::AskPerson),
        code(codes::BUNDLE).summary("A proposal holds 1 to 64 subjects."),
        code(codes::HELD)
            .summary("A delegate approved it for the person; it runs once its hold has passed.")
            .retry(),
        code(codes::UNDO).summary("There is nothing to take back, or no recorded way to."),
        code(codes::REASON).summary("A delegate always says why it approves."),
        code(codes::EFFECTS).summary("The change shows an effect its write does not declare."),
    ]
}

/// What `approvals` is: its tools (the pure steps of an approval's life) and problems.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "approvals",
        "Approvals: one subject, one digest, approver sets, and the executor's checks.",
        pigeon_kit::version!(),
    )
    .depends("policy", "^0.1")
    .machine(MachineSpec {
        effects: ["current", "save", "refused", "run", "propose"]
            .map(str::to_owned)
            .to_vec(),
        // A draft waits seven days for its approvers; a flow idle longer has expired anyway.
        max_idle_ms: u64::try_from(record::DRAFT_TTL_MS).ok(),
    })
    .tool(
        tool("plan")
            .read()
            .describe("Decides a proposal by the policy: the approvers it needs, or why it is refused."),
    )
    .tool(
        tool("propose")
            .read()
            .describe("Computes the approval record a proposal files: its id, digest, approver set and expiry."),
    )
    .tool(
        tool("decide")
            .approve()
            .describe("Answers an approval for one approver: approve its digest, or refuse it."),
    )
    .tool(
        tool("floor")
            .read()
            .describe("What keeps a proposal's subjects from delegates: the fixed floor and the policy's [[floor]].")
    )
    .tool(
        tool("stop")
            .approve()
            .describe("The person stops an approval a delegate approved for them, during its hold: it never runs.")
    )
    .tool(
        tool("undo")
            .read()
            .describe("How an approval can be taken back: stop it while held, or the proposal that reverses what it ran.")
    )
    .tool(
        tool("claim")
            .read()
            .describe("Checks an approved approval again (policy, basis, expiry, schema) and claims it to run once."),
    );
    for c in codes_declared() {
        d = d.problem(c);
    }
    d
}

/// The pure steps as tools.
pub struct Approvals;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanArgs {
    proposal: Proposal,
    current: Current,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecideArgs {
    approval: Approval,
    approver: Approver,
    approve: bool,
    #[serde(default)]
    digest: Option<String>,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopArgs {
    approval: Approval,
    approver: Approver,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UndoArgs {
    approval: Approval,
    by: String,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClaimArgs {
    approval: Approval,
    current: Current,
}

impl Pure for Approvals {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "plan" => {
                let a: PlanArgs = args(input)?;
                let (decision, _) = executor::plan(&a.proposal, &a.current)?;
                output(&decision)
            }
            "propose" => {
                let a: PlanArgs = args(input)?;
                record::admit(&[], &a.proposal, env.now_ms)?;
                output(&executor::file(env, &a.proposal, &a.current)?)
            }
            "floor" => {
                let a: PlanArgs = args(input)?;
                let approval = executor::file(env, &a.proposal, &a.current)?;
                output(
                    &json!({"bars": approval.floor, "delegable": approval.floor.as_ref().is_some_and(|b| b.iter().all(Bar::waivable))}),
                )
            }
            "stop" => {
                let StopArgs {
                    mut approval,
                    approver,
                    reason,
                } = args(input)?;
                approval.stop(&approver, &reason, env.now_ms)?;
                output(&approval)
            }
            "undo" => {
                let UndoArgs {
                    approval,
                    by,
                    reason,
                } = args(input)?;
                output(&json!({
                    "way": undo::way(&approval, env.now_ms),
                    "proposal": undo::proposal(&approval, &by, &reason)?,
                }))
            }
            "decide" => {
                let DecideArgs {
                    mut approval,
                    approver,
                    approve,
                    digest,
                    reason,
                } = args(input)?;
                let digest = digest.unwrap_or_else(|| approval.digest.to_string());
                approval.decide(&approver, approve, &digest, &reason, env.now_ms)?;
                output(&approval)
            }
            "claim" => {
                let ClaimArgs {
                    mut approval,
                    current,
                } = args(input)?;
                let orders = executor::claim(&mut approval, &current, env.now_ms)?;
                output(&json!({"approval": approval, "orders": orders}))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn tool_fixtures() {
        pigeon_kit_testing::check_tools!(Approvals, "fixtures/tools");
    }

    #[test]
    fn flow_transcripts() {
        pigeon_kit_testing::check_transcripts!(Flow, "fixtures/runs");
    }
}
