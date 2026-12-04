//! The executor's pure part (design.md, "One executor"): the policy and the basis checked
//! again, then each subject run once, under an idempotency key. Running it is the host's.
//!
//! The host gives what is so *now* ([`Current`]: the policy's text, the writes it carries and
//! what it observes of each basis); [`plan`] decides a proposal, [`claim`] checks an approved
//! approval again and marks it executed before anything runs, answering the [`Order`]s to
//! run, and [`finish`] records each subject's answer.

use pigeon_kit::address::Address;
use pigeon_kit::change::{Digest, Observed, Subject};
use pigeon_kit::declare::WriteSpec;
use pigeon_kit::problem::{Problem, Problems, codes};
use pigeon_policy::{Decision, Policy, Request, Verdict};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::record::{Approval, Proposal, RunRecord, RunStatus, State, kept_result};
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
}

fn default_policy() -> String {
    pigeon_policy::DEFAULT.to_owned()
}

impl Current {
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
    let policy = current.parsed_policy().map_err(|p| p.under("policy"))?;
    let writes = current.writes_for(&proposal.subjects)?;
    stale(&proposal.subjects, &current.observed).check()?;
    let reqs = requests(&proposal.proposer, &proposal.subjects, &writes);
    let decision = policy.decide_all(&reqs);
    if decision.verdict == Verdict::Deny {
        let at = proposal.subjects[0].to.location();
        return Err(decision.problems(at));
    }
    let schemas = writes.iter().map(|w| schema_digest(w)).collect();
    Ok((decision, schemas))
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

/// Checks `a` again and claims it to run, once, at `now_ms` (see [`check`]). A refusal that
/// ends it marks it: expired, stale, or denied by the policy. On success it is executed, with
/// its run started, before anything runs; the answer is each subject to run, in order.
pub fn claim(a: &mut Approval, current: &Current, now_ms: i64) -> Result<Vec<Order>, Problems> {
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
    if let Err(p) = policy.check_again(&reqs, &a.filled()) {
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

/// Records subject `index`'s answer: `Ok` keeps it (bounded), and the run is done when it was
/// the last; `Err` fails the run, and the subjects after it do not run. Only a running run
/// changes, in order; answers whether it changed.
pub fn finish(
    a: &mut Approval,
    index: usize,
    answer: Result<&Value, &Problems>,
    now_ms: i64,
) -> bool {
    let total = a.bundle.len();
    let Some(run) = a.run.as_mut().filter(|r| r.status == RunStatus::Running) else {
        return false;
    };
    if index != run.results.len() {
        return false;
    }
    match answer {
        Ok(v) => {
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
