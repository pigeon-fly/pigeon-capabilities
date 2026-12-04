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
//! let to = Address::new("home-a", "email.import", "start");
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
pub mod flow;
pub mod machine;
pub mod record;
pub mod sensitive;

use pigeon_kit::declare::{CodeSpec, MachineSpec, NextKind, code};
use pigeon_kit::machine::{Pure, args, output, unknown_tool};
use pigeon_kit::problem::Problems;
use pigeon_kit::{Declaration, Env, tool};
use serde::Deserialize;
use serde_json::{Value, json};

pub use executor::{Current, Declared, Order};
pub use flow::{Effect, Flow, Outcome, Receipt};
pub use record::{
    Approval, Approver, Decided, Ended, Lifetime, Proposal, RunRecord, RunStatus, State, Via,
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
}

fn codes_declared() -> Vec<CodeSpec> {
    vec![
        code(codes::UNKNOWN_WRITE).summary("The proposal names a write this host does not carry."),
        code(codes::TOO_MANY)
            .summary("The proposer has too many proposals waiting.")
            .next(NextKind::AskPerson),
        code(codes::BUNDLE).summary("A proposal holds 1 to 64 subjects."),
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
                let (decision, schemas) = executor::plan(&a.proposal, &a.current)?;
                let writes = a.current.writes_for(&a.proposal.subjects)?;
                let filed = executor::sealed(&a.proposal, &writes);
                output(&Approval::new(
                    env,
                    filed,
                    decision.approvers,
                    decision.rule,
                    schemas,
                ))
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
