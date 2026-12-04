//! The audit record: one per decision and per run (design.md, "One executor", "Audit: one
//! record per call").
//!
//! Records are data the host stores and the timeline reads. They are derived from an
//! approval's changes ([`records`]: what happened between the record the host kept and the one
//! it keeps now), and from the policy's decisions on calls that need no approval
//! ([`call`], ported from `policy_file::audit_line`). They hold addresses, digests, parties
//! and codes, never a change's values, so nothing sensitive reaches them.
#![forbid(unsafe_code)]

use pigeon_approvals::{Approval, RunStatus, State, Via};
use pigeon_kit::env::Env;
use pigeon_kit::machine::{Pure, args, output, unknown_tool};
use pigeon_kit::problem::Problems;
use pigeon_kit::{Declaration, tool};
use pigeon_policy::{Decision, Party, Request, Verdict};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// What a record is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// An approval was filed.
    Proposed,
    /// Someone (or the policy) approved or refused it.
    Decision,
    /// It ended without running: expired, stale, or refused by the policy when it ran.
    Ended,
    /// Its one run finished.
    Run,
    /// A call the policy decided with no approval.
    Call,
}

/// One audit record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub kind: Kind,
    pub at_ms: i64,
    /// The approval, for all but calls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<String>,
    /// What was approved: the bundle's digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// The addresses, in order.
    pub subjects: Vec<String>,
    /// Who proposed it, or who called.
    pub actor: String,
    /// Who decided (a decision), or who ran it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub party: Option<Party>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approve: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<Via>,
    /// The approver's reason (a delegate always gives one), or the policy rule's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// The policy rule that decided, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    /// The approval's state after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<State>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunStatus>,
    /// The run's idempotency key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The subjects that ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ran: Option<usize>,
    /// For a call: the policy's verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
    /// Problem codes: why it ended, failed or was refused.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<String>,
    /// One line for the timeline.
    pub line: String,
}

fn base(a: &Approval, kind: Kind, at_ms: i64, line: String) -> Record {
    Record {
        kind,
        at_ms,
        approval: Some(a.id.clone()),
        digest: Some(a.digest.to_string()),
        subjects: a.bundle.0.iter().map(|s| s.to.to_string()).collect(),
        actor: a.proposer.clone(),
        by: None,
        party: None,
        approve: None,
        via: None,
        reason: String::new(),
        rule: a.rule.clone(),
        state: Some(a.state),
        run: None,
        key: None,
        ran: None,
        verdict: None,
        codes: Vec::new(),
        line,
    }
}

fn what(a: &Approval) -> String {
    match a.bundle.0.as_slice() {
        [one] => one.to.to_string(),
        many => format!("{} changes", many.len()),
    }
}

/// The records for what happened to an approval between `before` (as the host kept it; none
/// when it is new) and `after`, kept at `now_ms`, in order.
pub fn records(before: Option<&Approval>, after: &Approval, now_ms: i64) -> Vec<Record> {
    let mut out = Vec::new();
    if before.is_none() {
        out.push(base(
            after,
            Kind::Proposed,
            after.created_ms,
            format!(
                "{} proposed {} ({})",
                after.proposer,
                what(after),
                if after.approvers.is_empty() {
                    "the policy needs no approver".to_owned()
                } else {
                    format!("for {}", after.approvers.words())
                }
            ),
        ));
    }
    let seen = before.map_or(0, |b| b.decisions.len());
    for d in after.decisions.iter().skip(seen) {
        let verb = if d.approve { "approved" } else { "refused" };
        let line = match &d.via {
            Via::Policy => format!("the policy approved {} (rule {})", what(after), d.reason),
            Via::Grant(g) => format!(
                "{} {verb} {} for you, under grant {g}: {}",
                d.by,
                what(after),
                d.reason
            ),
            Via::Passkey | Via::Session => format!(
                "{} {verb} {}{}",
                d.by,
                what(after),
                d.party
                    .as_ref()
                    .map_or_else(String::new, |p| format!(" as {}", p.words()))
            ),
        };
        let mut r = base(after, Kind::Decision, d.at_ms, line);
        r.by = Some(d.by.clone());
        r.party = d.party.clone();
        r.approve = Some(d.approve);
        r.via = Some(d.via.clone());
        r.reason = d.reason.clone();
        out.push(r);
    }
    let was = before.map(|b| b.state);
    let decided_now = after.decisions.len() > seen;
    if matches!(after.state, State::Denied | State::Expired | State::Stale)
        && was != Some(after.state)
        && !(after.state == State::Denied && decided_now)
    {
        let (code, message) = after
            .ended
            .as_ref()
            .map_or((String::new(), String::new()), |e| {
                (e.code.to_string(), e.message.clone())
            });
        let mut r = base(
            after,
            Kind::Ended,
            now_ms,
            format!("{} was not run: {message}", what(after)),
        );
        r.codes = if code.is_empty() { vec![] } else { vec![code] };
        out.push(r);
    }
    let finished = |a: &Approval| {
        a.run
            .as_ref()
            .is_some_and(|r| r.status != RunStatus::Running)
    };
    if finished(after) && !before.is_some_and(finished) {
        if let Some(run) = &after.run {
            let mut r = base(
                after,
                Kind::Run,
                run.finished_ms.unwrap_or(run.started_ms),
                match run.status {
                    RunStatus::Done => format!("{} ran, once", what(after)),
                    _ => format!(
                        "{} failed after {} of {}",
                        what(after),
                        run.results.len(),
                        after.bundle.len()
                    ),
                },
            );
            r.run = Some(run.status);
            r.key = Some(run.key.clone());
            r.ran = Some(run.results.len());
            r.codes = run
                .problems
                .codes()
                .iter()
                .map(|c| (*c).to_owned())
                .collect();
            out.push(r);
        }
    }
    out
}

/// The record of a call the policy decided (`policy_file::audit_line`, kept as data).
pub fn call(request: &Request, decision: &Decision, at_ms: i64) -> Record {
    Record {
        kind: Kind::Call,
        at_ms,
        approval: None,
        digest: None,
        subjects: vec![request.to.to_string()],
        actor: request.actor.clone(),
        by: None,
        party: None,
        approve: None,
        via: None,
        reason: decision.reason.clone(),
        rule: decision.rule.clone(),
        state: None,
        run: None,
        key: None,
        ran: None,
        verdict: Some(decision.verdict),
        codes: decision
            .problems(request.to.location())
            .codes()
            .iter()
            .map(|c| (*c).to_owned())
            .collect(),
        line: format!(
            "{} called {}: {}",
            request.actor,
            request.to,
            match decision.verdict {
                Verdict::Allow => "allowed".to_owned(),
                Verdict::Deny => format!("refused, {}", decision.reason),
                Verdict::Approve => format!("needs {}", decision.approvers.words()),
            }
        ),
    }
}

/// What `approvals.audit` is.
pub fn declaration() -> Declaration {
    Declaration::new(
        "approvals.audit",
        "The audit record: one per decision and per run, as data the host keeps.",
        pigeon_kit::version!(),
    )
    .depends("approvals", "^0.1")
    .depends("policy", "^0.1")
    .tool(
        tool("records")
            .read()
            .describe("The audit records for what happened to an approval between two of its states.")
            .input(json!({"type": "object", "properties": {
                "before": {"type": "object"}, "after": {"type": "object"}}, "required": ["after"]})),
    )
    .tool(
        tool("call")
            .read()
            .describe("The audit record of a call the policy decided.")
            .input(json!({"type": "object", "properties": {
                "request": {"type": "object"}, "decision": {"type": "object"}}, "required": ["request", "decision"]})),
    )
}

/// Audit as a pure capability.
pub struct Audit;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordsArgs {
    #[serde(default)]
    before: Option<Approval>,
    after: Approval,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallArgs {
    request: Request,
    decision: Decision,
}

impl Pure for Audit {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "records" => {
                let a: RecordsArgs = args(input)?;
                output(&records(a.before.as_ref(), &a.after, env.now_ms))
            }
            "call" => {
                let a: CallArgs = args(input)?;
                output(&call(&a.request, &a.decision, env.now_ms))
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
        pigeon_kit_testing::check_tools!(Audit, "fixtures/tools");
    }
}
