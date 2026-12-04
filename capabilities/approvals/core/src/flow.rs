//! One approval from proposal to run, as a machine (design.md, "Machines wait as an effect").
//!
//! A [`Flow`] starts from a [`Proposal`], asks its host what is so now, decides it by the
//! policy, files the approval and waits for its approvers. When every party has approved it
//! asks again what is so now, checks the policy and the basis again ([`executor::claim`]),
//! saves the claim, and only then runs each subject once, in order. Every step is an effect
//! the host carries out, so the same flow runs on any host and its transcripts are its
//! fixtures.
//!
//! | Effect | The host |
//! |---|---|
//! | `current { what }` | answers `current` with the policy's text, the writes it carries, and what it observes of each `what` |
//! | `save { approval }` | keeps the record (and its card, its audit records), answers `done` |
//! | `refused { problems }` | tells whoever asked, answers `done` |
//! | `run { key, index, approval, subject }` | runs the subject once under `key`, answers `ran` or `failed` |
//! | `propose { subjects, after }` | files a follow-up proposal (a flow of its own), answers `done` |
//!
//! While it waits, the host steps it with `decided` (an approver's answer, verified by the
//! host) or `tick` (time passing, so it can expire). A delegate's approval under a grant is
//! held ([`Approval::held_until_ms`]): the flow waits, the person may stop it with a refusal,
//! and the first `tick` after the hold checks everything again (the grant, the floor, the
//! policy, the basis) before it runs. A subject's `ran` answer may carry `undo`, the subject
//! that reverses it, which the run records ([`crate::undo`]).

use pigeon_kit::change::Subject;
use pigeon_kit::declare::Declaration;
use pigeon_kit::env::Env;
use pigeon_kit::machine::{Machine, SchemaRange, Step, args};
use pigeon_kit::problem::Problems;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::executor::{self, Current, Order};
use crate::record::{Approval, Approver, Proposal, RunStatus, State};

/// What the flow asks its host to do. On the wire: `{"effect": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum Effect {
    /// Tell me what is so now: the policy, the writes, and each of `what`.
    Current { what: Vec<String> },
    /// Keep this record.
    Save { approval: Box<Approval> },
    /// Tell whoever asked why it was refused.
    Refused { problems: Problems },
    /// Run one subject, once.
    Run(Order),
    /// File a follow-up proposal, after this approval.
    Propose {
        subjects: Vec<Subject>,
        after: String,
    },
}

/// What the host answers. On the wire: `{"outcome": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    /// What is so now.
    Current(Current),
    /// The effects are done: saved, told, filed.
    Done,
    /// An approver answered, as the host verified them.
    Decided {
        approver: Approver,
        approve: bool,
        /// The digest they signed.
        #[serde(default)]
        digest: String,
        #[serde(default)]
        reason: String,
    },
    /// Time passed.
    Tick,
    /// The subject ran; its answer, and any follow-up it proposes.
    Ran {
        #[serde(default)]
        value: Value,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        propose: Vec<Subject>,
    },
    /// The subject did not run, or failed.
    Failed { problems: Problems },
}

/// How a flow ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    /// The approval's id; none when the policy refused it before one was filed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub state: State,
    /// How its run went, when it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunStatus>,
    /// The subjects that ran.
    #[serde(default)]
    pub ran: usize,
    /// Why it did not run, or failed: their codes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    /// Nothing asked yet.
    Start,
    /// Asked what is so, to decide the proposal.
    Planning,
    /// Saving the new record; then it waits.
    Filing,
    /// Waiting for approvers or time.
    Waiting,
    /// Telling an approver why their answer was refused; then it waits again.
    Telling,
    /// Asked what is so, to run.
    Rechecking,
    /// Saving the claim; then it runs.
    Claiming,
    /// Running the subject at `next`.
    Running,
    /// Saving how it ended; then it is done.
    Ending,
    /// Done.
    Done,
}

/// One approval's life, as a machine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    proposal: Proposal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    approval: Option<Approval>,
    phase: Phase,
    /// The effects asked for and not yet answered: asked again after a resume.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending: Vec<Effect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    orders: Vec<Order>,
    #[serde(default)]
    next: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    follow_ups: Vec<Subject>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    problems: Vec<String>,
}

/// The flow's start state, as a transcript's `start` gives it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    proposal: Proposal,
}

impl Flow {
    /// A flow for `proposal`.
    pub fn new(proposal: Proposal) -> Self {
        Flow {
            proposal,
            approval: None,
            phase: Phase::Start,
            pending: Vec::new(),
            orders: Vec::new(),
            next: 0,
            follow_ups: Vec::new(),
            problems: Vec::new(),
        }
    }

    /// Its approval, once filed.
    pub fn approval(&self) -> Option<&Approval> {
        self.approval.as_ref()
    }

    fn ask(&mut self, phase: Phase, effects: Vec<Effect>) -> Step<Effect, Receipt> {
        self.phase = phase;
        self.pending = effects.clone();
        Step::Do(effects)
    }

    /// Keeping the record, once there is one.
    fn saving(&self) -> Vec<Effect> {
        self.approval
            .iter()
            .map(|a| Effect::Save {
                approval: Box::new(a.clone()),
            })
            .collect()
    }

    fn whats(&self) -> Vec<String> {
        executor::basis_whats(&self.proposal.subjects)
    }

    fn receipt(&self) -> Receipt {
        let a = self.approval.as_ref();
        Receipt {
            id: a.map(|a| a.id.clone()),
            state: a.map_or(State::Denied, |a| a.state),
            run: a.and_then(|a| a.run.as_ref()).map(|r| r.status),
            ran: a
                .and_then(|a| a.run.as_ref())
                .map_or(0, |r| r.results.len()),
            problems: self.problems.clone(),
        }
    }

    fn refuse_and_end(&mut self, problems: Problems) -> Step<Effect, Receipt> {
        self.problems = problems.codes().iter().map(|c| (*c).to_owned()).collect();
        let mut effects = self.saving();
        effects.push(Effect::Refused { problems });
        self.ask(Phase::Ending, effects)
    }

    fn end(&mut self) -> Step<Effect, Receipt> {
        let mut effects = self.saving();
        if let (Some(a), false) = (&self.approval, self.follow_ups.is_empty()) {
            effects.push(Effect::Propose {
                subjects: std::mem::take(&mut self.follow_ups),
                after: a.id.clone(),
            });
        }
        self.ask(Phase::Ending, effects)
    }

    fn plan(&mut self, env: &Env, current: &Current) -> Step<Effect, Receipt> {
        let a = match executor::file(env, &self.proposal, current) {
            Ok(a) => a,
            Err(p) => return self.refuse_and_end(p),
        };
        let approved = a.state == State::Approved;
        self.approval = Some(a);
        if approved {
            // The policy needs no one: check and claim with what was just read.
            return self.run(env, current);
        }
        let save = self.saving();
        self.ask(Phase::Filing, save)
    }

    fn run(&mut self, env: &Env, current: &Current) -> Step<Effect, Receipt> {
        let Some(a) = self.approval.as_mut() else {
            return Step::Done(self.receipt());
        };
        match executor::claim(a, current, env.now_ms) {
            Ok(orders) => {
                self.orders = orders;
                self.next = 0;
                let save = self.saving();
                self.ask(Phase::Claiming, save)
            }
            Err(p) => self.refuse_and_end(p),
        }
    }

    fn run_next(&mut self) -> Step<Effect, Receipt> {
        match self.orders.get(self.next).cloned() {
            Some(order) => self.ask(Phase::Running, vec![Effect::Run(order)]),
            None => self.end(),
        }
    }

    fn waiting(&mut self, env: &Env, outcome: Outcome) -> Step<Effect, Receipt> {
        let Some(a) = self.approval.as_mut() else {
            return Step::Done(self.receipt());
        };
        if a.expire(env.now_ms) {
            let p = a
                .ended
                .as_ref()
                .map(|e| e.code.to_string())
                .unwrap_or_default();
            self.problems = vec![p];
            return self.end();
        }
        match outcome {
            Outcome::Decided {
                approver,
                approve,
                digest,
                reason,
            } => match a.decide(&approver, approve, &digest, &reason, env.now_ms) {
                Ok(()) => match a.state {
                    State::Approved if a.is_held(env.now_ms) => {
                        // Approved for the person by a delegate: held, and it may be stopped.
                        let save = self.saving();
                        self.ask(Phase::Telling, save)
                    }
                    State::Approved => {
                        let mut effects = self.saving();
                        effects.push(Effect::Current { what: self.whats() });
                        self.ask(Phase::Rechecking, effects)
                    }
                    State::Proposed => {
                        let save = self.saving();
                        self.ask(Phase::Telling, save)
                    }
                    _ => {
                        self.problems = vec![pigeon_kit::codes::approval::DENIED.to_string()];
                        self.end()
                    }
                },
                Err(p) => {
                    if a.state.ended() {
                        self.refuse_and_end(p)
                    } else {
                        self.ask(Phase::Telling, vec![Effect::Refused { problems: p }])
                    }
                }
            },
            Outcome::Tick if a.state == State::Approved && !a.is_held(env.now_ms) => {
                // The hold has passed: check everything again, then run.
                self.ask(
                    Phase::Rechecking,
                    vec![Effect::Current { what: self.whats() }],
                )
            }
            _ => Step::Wait,
        }
    }
}

impl Machine for Flow {
    type Effect = Effect;
    type Outcome = Outcome;
    type Receipt = Receipt;
    const SNAPSHOT_SCHEMA: u32 = 1;
    const RESUMES: SchemaRange = SchemaRange::only(1);

    fn declaration() -> Declaration {
        crate::declaration()
    }

    fn step(&mut self, env: &Env, outcome: Option<Outcome>) -> Step<Effect, Receipt> {
        let Some(outcome) = outcome else {
            if !self.pending.is_empty() {
                return Step::Do(self.pending.clone());
            }
            return match self.phase {
                Phase::Start => self.ask(
                    Phase::Planning,
                    vec![Effect::Current { what: self.whats() }],
                ),
                Phase::Done => Step::Done(self.receipt()),
                _ => Step::Wait,
            };
        };
        let asked = std::mem::take(&mut self.pending);
        match (self.phase, outcome) {
            (Phase::Planning, Outcome::Current(c)) => self.plan(env, &c),
            (Phase::Filing | Phase::Telling, Outcome::Done) => {
                self.phase = Phase::Waiting;
                Step::Wait
            }
            (Phase::Waiting, o) => self.waiting(env, o),
            (Phase::Rechecking, Outcome::Current(c)) => self.run(env, &c),
            (Phase::Claiming, Outcome::Done) => self.run_next(),
            (Phase::Running, Outcome::Ran { value, propose }) => {
                if let Some(a) = self.approval.as_mut() {
                    executor::finish(a, self.next, Ok(&value), env.now_ms);
                }
                self.follow_ups.extend(propose);
                self.next += 1;
                self.run_next()
            }
            (Phase::Running, Outcome::Failed { problems }) => {
                if let Some(a) = self.approval.as_mut() {
                    executor::finish(a, self.next, Err(&problems), env.now_ms);
                }
                self.problems = problems.codes().iter().map(|c| (*c).to_owned()).collect();
                self.follow_ups.clear();
                self.end()
            }
            (Phase::Ending, Outcome::Done) => {
                self.phase = Phase::Done;
                Step::Done(self.receipt())
            }
            (Phase::Done, _) => Step::Done(self.receipt()),
            (_, _) => {
                // An outcome this point does not expect (an approver's answer while a save is
                // pending, say): ask again for what it waits on; the host answers that first.
                if asked.is_empty() {
                    Step::Wait
                } else {
                    self.pending = asked.clone();
                    Step::Do(asked)
                }
            }
        }
    }

    fn save(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    fn load(state: Value) -> Result<Self, Problems> {
        if state.get("phase").is_some() {
            return args(&state);
        }
        let Start { proposal } = args(&state)?;
        Ok(Flow::new(proposal))
    }
}
