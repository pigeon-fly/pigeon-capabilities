//! The executor's pure part (design.md, "One executor"): the policy and the basis checked
//! again, then each subject run once, under an idempotency key. Running it is the host's.
//!
//! The host gives what is so *now* ([`Current`]: the policy's text, the writes it carries and
//! what it observes of each basis); [`plan`] decides a proposal, [`claim`] checks an approved
//! approval again and marks it executed before anything runs, answering the [`Order`]s to
//! run, and [`finish`] records each subject's answer.

use pigeon_kit::address::Address;
use pigeon_kit::change::{Digest, Observed, Subject};
use pigeon_kit::declare::{Declaration, WriteSpec};
use pigeon_kit::env::Env;
use pigeon_kit::problem::{Problem, Problems, codes};
use pigeon_policy::{Decision, Policy, Request, StandIn, Verdict};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::floor;
use crate::record::{Approval, Proposal, RunRecord, RunStatus, State, Undo, Via, kept_result};
use crate::sensitive;

/// A write the host carries, by its tool's full name (`buckets.import.start`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Declared {
    /// `capability.tool`.
    pub tool: String,
    pub write: WriteSpec,
}

impl Declared {
    /// The write `spec` of `capability`.
    pub fn new(capability: &str, spec: WriteSpec) -> Self {
        Declared {
            tool: format!("{capability}.{}", spec.name),
            write: spec,
        }
    }
}

/// What is so now, as the host reads it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Current {
    /// The policy file's text; when not given, `pigeon_policy::DEFAULT`.
    #[serde(default = "default_policy")]
    pub policy: String,
    /// The writes the host carries.
    #[serde(default)]
    pub writes: Vec<Declared>,
    /// What it observes now of each `what` the subjects' bases name.
    #[serde(default)]
    pub observed: Vec<Observed>,
    /// The grants its delegated decisions were made under, as the host keeps them now: a
    /// grant revoked, expired or missing since stops the approval before it runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grants: Vec<GrantNow>,
}

/// A delegation grant as the host keeps it now: enough to tell it still stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantNow {
    pub id: String,
    pub expires_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_ms: Option<i64>,
}

fn default_policy() -> String {
    pigeon_policy::DEFAULT.to_owned()
}

impl Current {
    /// What a host carrying `declarations` has now, under `policy`: every write each declares,
    /// nothing observed, no grants.
    pub fn carrying<'a>(
        policy: &str,
        declarations: impl IntoIterator<Item = &'a Declaration>,
    ) -> Current {
        Current {
            policy: policy.to_owned(),
            writes: declarations
                .into_iter()
                .flat_map(|d| d.writes.iter().map(|w| Declared::new(&d.name, w.clone())))
                .collect(),
            observed: Vec::new(),
            grants: Vec::new(),
        }
    }

    /// The write `to` names.
    pub fn write_for(&self, to: &Address) -> Option<&WriteSpec> {
        let full = to.tool_ref().to_string();
        self.writes
            .iter()
            .find(|d| d.tool == full)
            .map(|d| &d.write)
    }

    /// Each subject's write, in order; `approvals.unknown_write` for any the host does not
    /// carry.
    pub fn writes_for(&self, subjects: &[Subject]) -> Result<Vec<&WriteSpec>, Problems> {
        let mut out = Vec::new();
        let mut problems = Problems::new();
        for (i, s) in subjects.iter().enumerate() {
            match self.write_for(&s.to) {
                Some(w) => out.push(w),
                None => problems.push(
                    Problem::error(
                        crate::codes::UNKNOWN_WRITE,
                        format!("{} is not a write this host carries", s.to.tool_ref()),
                    )
                    .at(s.to.location())
                    .with("index", i),
                ),
            }
        }
        problems.into_result(out)
    }

    /// The policy, parsed.
    pub fn parsed_policy(&self) -> Result<Policy, Problems> {
        Policy::parse(&self.policy)
    }
}

/// Every `what` the subjects' bases name, once each, in order.
pub fn basis_whats(subjects: &[Subject]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for o in subjects.iter().flat_map(|s| &s.basis) {
        if !out.contains(&o.what) {
            out.push(o.what.clone());
        }
    }
    out
}

/// What has changed since each subject was proposed: `approval.stale` problems, under
/// `bundle.<index>`.
pub fn stale(subjects: &[Subject], observed: &[Observed]) -> Problems {
    let mut out = Problems::new();
    for (i, s) in subjects.iter().enumerate() {
        out.extend(s.stale(observed).under(&format!("bundle.{i}")));
    }
    out
}

/// The digest of a write's change schema, kept per subject.
pub fn schema_digest(write: &WriteSpec) -> Digest {
    Digest::of("change_schema", &write.change_schema)
}

/// The policy's requests for `subjects`, proposed by `actor`.
pub fn requests(actor: &str, subjects: &[Subject], writes: &[&WriteSpec]) -> Vec<Request> {
    subjects
        .iter()
        .zip(writes)
        .map(|(s, w)| Request::subject(actor, s, w))
        .collect()
}

/// A proposal as it is filed: each change sealed by its write's sensitive fields.
pub fn sealed(proposal: &Proposal, writes: &[&WriteSpec]) -> Proposal {
    let mut p = proposal.clone();
    for (s, w) in p.subjects.iter_mut().zip(writes) {
        s.change = sensitive::seal(&s.change, &w.sensitive);
    }
    p
}

/// A proposal decided: its writes must be carried, what it observed must still be so, and the
/// policy answers. A deny is `policy.denied`; otherwise the decision and each write's schema
/// digest, for [`Approval::new`].
pub fn plan(proposal: &Proposal, current: &Current) -> Result<(Decision, Vec<Digest>), Problems> {
    plan_through(proposal, current, None)
}

/// [`plan`], for a space whose owner is stood in for by its approver (a headless space,
/// plan.md F0): the set the policy asks for becomes the approver's
/// ([`StandIn::set`]); a set it cannot fill is `policy.denied`.
pub fn plan_through(
    proposal: &Proposal,
    current: &Current,
    stand_in: Option<&StandIn>,
) -> Result<(Decision, Vec<Digest>), Problems> {
    let policy = current.parsed_policy().map_err(|p| p.under("policy"))?;
    let writes = current.writes_for(&proposal.subjects)?;
    let mut shown = Problems::new();
    for (i, (s, w)) in proposal.subjects.iter().zip(&writes).enumerate() {
        if let Err(p) = floor::effects_of(s, w) {
            shown.extend(p.under(&format!("subjects.{i}")));
        }
    }
    shown.check()?;
    stale(&proposal.subjects, &current.observed).check()?;
    let reqs = requests(&proposal.proposer, &proposal.subjects, &writes);
    let mut decision = policy.decide_all(&reqs);
    if let Some(s) = stand_in
        && decision.verdict == Verdict::Approve
    {
        match s.set(&decision.approvers) {
            Ok(set) => decision.approvers = set,
            Err(why) => {
                decision.verdict = Verdict::Deny;
                decision.approvers = pigeon_policy::ApproverSet::none();
                decision.reason = why;
            }
        }
    }
    if decision.verdict == Verdict::Deny {
        let at = proposal.subjects[0].to.location();
        return Err(decision.problems(at));
    }
    let schemas = writes.iter().map(|w| schema_digest(w)).collect();
    Ok((decision, schemas))
}

/// A proposal filed: decided by the policy ([`plan`]), each change sealed, and the floor
/// worked out (the fixed one and the policy's `[[floor]]`), so a delegate may be asked.
pub fn file(env: &Env, proposal: &Proposal, current: &Current) -> Result<Approval, Problems> {
    file_through(env, proposal, current, None)
}

/// [`file`], for a space whose owner is stood in for by its approver ([`plan_through`]): the
/// approval's set names the approver.
pub fn file_through(
    env: &Env,
    proposal: &Proposal,
    current: &Current,
    stand_in: Option<&StandIn>,
) -> Result<Approval, Problems> {
    let (decision, schemas) = plan_through(proposal, current, stand_in)?;
    let writes = current.writes_for(&proposal.subjects)?;
    let bars = floor_of(
        &proposal.proposer,
        &proposal.subjects,
        &writes,
        current,
        &decision,
    )?;
    let filed = sealed(proposal, &writes);
    let mut a = Approval::new(env, filed, decision.approvers, decision.rule, schemas);
    a.floor = Some(bars);
    Ok(a)
}

/// The bars of a bundle, by the fixed floor and the policy's `[[floor]]`.
pub fn floor_of(
    actor: &str,
    subjects: &[Subject],
    writes: &[&WriteSpec],
    current: &Current,
    decision: &Decision,
) -> Result<Vec<floor::Bar>, Problems> {
    let policy = current.parsed_policy().map_err(|p| p.under("policy"))?;
    let kept = policy.kept_from_delegates(&requests(actor, subjects, writes));
    floor::bars(subjects, writes, &decision.approvers, &kept)
}

/// One subject to run, once. A host that has run `key` answers its result again rather than
/// running it twice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Order {
    /// `<approval id>/<digest hex, 16>/<index>`.
    pub key: String,
    pub index: usize,
    /// The approval it runs under.
    pub approval: String,
    /// The subject, its sensitive values sealed: the host fills them from what it keeps.
    pub subject: Subject,
}

/// Whether `a` may run now, read only: approved, not past its time, its digest current, each
/// write still of the shape approved, the policy satisfied by who approved it, and its basis
/// still so. The problems say what refuses it.
pub fn check(a: &Approval, current: &Current, now_ms: i64) -> Result<(), Problems> {
    let mut probe = a.clone();
    claim(&mut probe, current, now_ms).map(|_| ())
}

/// [`check`], for a space whose owner is stood in for ([`claim_through`]).
pub fn check_through(
    a: &Approval,
    current: &Current,
    stand_in: Option<&StandIn>,
    now_ms: i64,
) -> Result<(), Problems> {
    let mut probe = a.clone();
    claim_through(&mut probe, current, stand_in, now_ms).map(|_| ())
}

/// Checks `a` again and claims it to run, once, at `now_ms` (see [`check`]). A refusal that
/// ends it marks it: expired, stale, or denied by the policy. On success it is executed, with
/// its run started, before anything runs; the answer is each subject to run, in order.
pub fn claim(a: &mut Approval, current: &Current, now_ms: i64) -> Result<Vec<Order>, Problems> {
    claim_through(a, current, None, now_ms)
}

/// [`claim`], for a space whose owner is stood in for by its approver, as the host's settings
/// say *now* (plan.md F0): the approver's slot is read as the person's when the policy is
/// checked again ([`StandIn::filled`]). An approval its approver filled, claimed with no
/// stand-in or another, is denied: the person's slot is not filled.
pub fn claim_through(
    a: &mut Approval,
    current: &Current,
    stand_in: Option<&StandIn>,
    now_ms: i64,
) -> Result<Vec<Order>, Problems> {
    if a.state == State::Proposed {
        a.expire(now_ms);
    }
    if a.state == State::Proposed {
        return Err(Problems::one(
            Problem::error(
                codes::approval::PENDING,
                format!("approval {} waits for its approvers", a.id),
            )
            .with("id", a.id.as_str())
            .with("missing", json!(a.missing())),
        ));
    }
    a.open(now_ms)?;
    if let Some(until) = a.held_until_ms.filter(|t| now_ms < *t) {
        return Err(Problems::one(
            Problem::error(
                crate::codes::HELD,
                format!(
                    "approval {} was approved for the person by a delegate and is held until {}",
                    a.id,
                    pigeon_kit::env::format_time(until)
                ),
            )
            .with("id", a.id.as_str())
            .with("until_ms", until)
            .with("runs_in_ms", until - now_ms),
        ));
    }
    if let Err(p) = grants_stand(a, current, now_ms) {
        let first = p.iter().next().cloned();
        if let Some(f) = first {
            a.end(State::Denied, f.code, f.message, json!(f.data));
        }
        return Err(p);
    }
    let subjects = a.bundle.0.clone();
    let writes = match current.writes_for(&subjects) {
        Ok(w) => w,
        Err(p) => {
            let first = p
                .iter()
                .next()
                .map_or_else(String::new, |p| p.message.clone());
            a.end(
                State::Denied,
                crate::codes::UNKNOWN_WRITE,
                first,
                Value::Null,
            );
            return Err(p);
        }
    };
    let changed: Vec<usize> = writes
        .iter()
        .enumerate()
        .filter(|(i, w)| a.schemas.get(*i).is_some_and(|d| *d != schema_digest(w)))
        .map(|(i, _)| i)
        .collect();
    if !changed.is_empty() {
        let p = a.end(
            State::Expired,
            codes::approval::EXPIRED,
            "a write's change changed shape since it was approved: propose it again",
            json!({"subjects": changed}),
        );
        return Err(Problems::one(p));
    }
    let policy = match current.parsed_policy() {
        Ok(p) => p,
        Err(p) => {
            a.end(
                State::Denied,
                codes::policy::INVALID,
                "the policy does not parse, so it refuses everything",
                Value::Null,
            );
            return Err(p.under("policy"));
        }
    };
    let reqs = requests(&a.proposer, &subjects, &writes);
    if a.delegated().next().is_some() {
        let kept = policy.kept_from_delegates(&reqs);
        let checked = floor::bars(&subjects, &writes, &a.approvers, &kept).and_then(|bars| {
            a.delegated()
                .try_for_each(|d| floor::refuse(&a.id, &bars, &d.waives))
        });
        if let Err(p) = checked {
            let first = p
                .iter()
                .next()
                .map_or_else(String::new, |p| p.message.clone());
            let code = p
                .iter()
                .next()
                .map_or(codes::approval::FLOOR, |p| p.code.clone());
            a.end(State::Denied, code, first, Value::Null);
            return Err(p);
        }
    }
    let filled = match stand_in {
        Some(s) => s.filled(&a.filled()),
        None => a.filled(),
    };
    if let Err(p) = policy.check_again(&reqs, &filled) {
        let first = p
            .iter()
            .next()
            .map_or_else(String::new, |p| p.message.clone());
        let code = p
            .iter()
            .next()
            .map_or(codes::policy::DENIED, |p| p.code.clone());
        a.end(State::Denied, code, first, Value::Null);
        return Err(p);
    }
    let stale_now = stale(&subjects, &current.observed);
    if !stale_now.is_empty() {
        let whats: Vec<Value> = stale_now
            .iter()
            .filter_map(|p| p.data.get("what").cloned())
            .collect();
        a.end(
            State::Stale,
            codes::approval::STALE,
            "the space changed since you approved",
            json!({"what": whats}),
        );
        return Err(stale_now);
    }
    let key = format!("{}/{}", a.id, &a.digest.hex()[..16]);
    a.state = State::Executed;
    a.run = Some(RunRecord {
        key: key.clone(),
        status: RunStatus::Running,
        started_ms: now_ms,
        finished_ms: None,
        results: Vec::new(),
        problems: Problems::new(),
        undo: Vec::new(),
    });
    Ok(subjects
        .into_iter()
        .enumerate()
        .map(|(index, subject)| Order {
            key: format!("{key}/{index}"),
            index,
            approval: a.id.clone(),
            subject,
        })
        .collect())
}

/// Whether every grant its delegated decisions were made under still stands at `now_ms`, as
/// the host keeps them now: known, not revoked, not expired.
pub fn grants_stand(a: &Approval, current: &Current, now_ms: i64) -> Result<(), Problems> {
    for d in a.delegated() {
        let Via::Grant(id) = &d.via else { continue };
        let refuse = |code, why: &str, message: String| {
            Err(Problems::one(
                Problem::error(code, message)
                    .with("grant", id.as_str())
                    .with("why", why)
                    .with("id", a.id.as_str()),
            ))
        };
        match current.grants.iter().find(|g| g.id == *id) {
            None => {
                return refuse(
                    codes::approval::GRANT,
                    "unknown",
                    format!("grant {id}, which approved {}, is no longer kept", a.id),
                );
            }
            Some(g) if g.revoked_ms.is_some() => {
                return refuse(
                    codes::approval::REVOKED,
                    "revoked",
                    format!("grant {id} was revoked before {} ran", a.id),
                );
            }
            Some(g) if now_ms >= g.expires_ms => {
                return refuse(
                    codes::approval::GRANT,
                    "expired",
                    format!("grant {id} expired before {} ran", a.id),
                );
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// Records subject `index`'s answer: `Ok` keeps it (bounded), with how to reverse it when the
/// answer gives `undo` (a subject; [`crate::undo`]), and the run is done when it was the last;
/// `Err` fails the run, and the subjects after it do not run. Only a running run changes, in
/// order; answers whether it changed.
pub fn finish(
    a: &mut Approval,
    index: usize,
    answer: Result<&Value, &Problems>,
    now_ms: i64,
) -> bool {
    let total = a.bundle.len();
    let delegated = a.delegated().next().is_some();
    let Some(run) = a.run.as_mut().filter(|r| r.status == RunStatus::Running) else {
        return false;
    };
    if index != run.results.len() {
        return false;
    }
    match answer {
        Ok(v) => {
            let undo = v
                .get("undo")
                .and_then(|u| serde_json::from_value::<Subject>(u.clone()).ok());
            match undo {
                Some(subject) => run.undo.push(Undo {
                    index,
                    subject: Some(subject),
                    note: String::new(),
                }),
                None if delegated => run.undo.push(Undo {
                    index,
                    subject: None,
                    note: "its write gave no way to reverse it: undo it by hand".into(),
                }),
                None => {}
            }
            run.results.push(kept_result(v));
            if run.results.len() == total {
                run.status = RunStatus::Done;
                run.finished_ms = Some(now_ms);
            }
        }
        Err(p) => {
            run.status = RunStatus::Failed;
            run.finished_ms = Some(now_ms);
            run.problems = p.clone();
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_kit::declare::{Effect, write};

    #[test]
    fn a_host_carries_every_write_its_declarations_declare() {
        let d = pigeon_kit::Declaration::new(
            "buckets.import",
            "Copies a bucket",
            pigeon_kit::Version::new(0, 2, 0),
        )
        .write(write("start").effects(&[Effect::Create, Effect::Spend]));
        let c = Current::carrying(pigeon_policy::DEFAULT, [&d]);
        assert_eq!(c.policy, pigeon_policy::DEFAULT);
        let to = Address::new("home-a", "buckets.import", "start");
        assert_eq!(c.write_for(&to).map(|w| w.name.as_str()), Some("start"));
        let other = Address::new("home-a", "buckets.import", "stop");
        assert!(c.write_for(&other).is_none());
        assert!(c.observed.is_empty() && c.grants.is_empty());
    }
}
