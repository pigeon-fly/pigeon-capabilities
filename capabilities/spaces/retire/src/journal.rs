//! The retire run, as a machine: once the subject is approved, the host starts it with the
//! approved steps; it asks for each step in order, records each as done, and on a failure stops
//! and waits for the person to retry or stop. Its snapshot is the journal, so a run that stopped
//! part way resumes at the step it was on. The host makes every step idempotent: a step asked
//! again after a restart finds its work done and answers `done`.

use pigeon_kit::declare::Declaration;
use pigeon_kit::env::Env;
use pigeon_kit::machine::{Machine, SchemaRange, Step as Next, args};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codes;
use crate::step::Step;

/// What the run asks its host. On the wire: `{"effect": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum Effect {
    /// Run step `index` of `of`; in the account `account_id`, when the step acts there.
    Apply {
        index: usize,
        of: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_id: Option<String>,
        line: String,
        step: Step,
    },
    /// Tell the person the run stopped at a step, and why.
    Stuck {
        index: usize,
        line: String,
        problems: Problems,
    },
}

/// What the host answers. On the wire: `{"outcome": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    /// The step is done (or the person was told).
    Done,
    /// The step did not work.
    Failed { problems: Problems },
    /// The person asks to try the failed step again.
    Retry,
    /// The person stops the run where it is.
    Stop,
}

/// Where a run failed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    pub index: usize,
    pub problems: Problems,
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub space: String,
    /// `retired`, or `stopped` part way.
    pub status: String,
    pub done: usize,
    pub of: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<Failure>,
}

/// The journal of one approved retire.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    pub space: String,
    /// The approved subject's digest.
    pub approved: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// The steps that change something, in order.
    pub steps: Vec<Step>,
    /// Which are done.
    #[serde(default)]
    pub done: Vec<bool>,
    /// The step asked and not yet answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<usize>,
    /// Where it stopped, until the person retries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<Failure>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
}

fn bad(why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::JOURNAL, why))
}

impl Journal {
    /// A journal for `steps` (the approved change's), keeping only those that change something.
    /// They must end with removing the space's record, and none may stop the plan.
    pub fn new(
        space: &str,
        approved: &str,
        account_id: Option<&str>,
        steps: &[Step],
    ) -> Result<Self, Problems> {
        let steps: Vec<Step> = steps.iter().filter(|s| s.changes()).cloned().collect();
        let j = Journal {
            space: space.to_owned(),
            approved: approved.to_owned(),
            account_id: account_id.map(str::to_owned),
            done: vec![false; steps.len()],
            steps,
            asked: None,
            failed: None,
            stopped: false,
        };
        j.check()?;
        Ok(j)
    }

    fn check(&self) -> Result<(), Problems> {
        if self.approved.is_empty() {
            return Err(bad("a retire runs only once its subject is approved"));
        }
        if self.done.len() != self.steps.len() {
            return Err(bad("the journal marks a different number of steps"));
        }
        match self.steps.last() {
            Some(Step::RemoveRecord { id }) if *id == self.space => Ok(()),
            _ => Err(bad("a retire ends with removing the space's own record")),
        }
    }

    /// The first step not done.
    pub fn next(&self) -> Option<usize> {
        self.done.iter().position(|d| !d)
    }

    /// Whether every step is done.
    pub fn complete(&self) -> bool {
        self.next().is_none()
    }

    fn receipt(&self) -> Receipt {
        Receipt {
            space: self.space.clone(),
            status: if self.complete() {
                "retired"
            } else {
                "stopped"
            }
            .into(),
            done: self.done.iter().filter(|d| **d).count(),
            of: self.steps.len(),
            failed: self.failed.clone(),
        }
    }

    fn ask(&mut self, i: usize) -> Next<Effect, Receipt> {
        self.asked = Some(i);
        let step = self.steps[i].clone();
        Next::Do(vec![Effect::Apply {
            index: i,
            of: self.steps.len(),
            account_id: self.account_id.clone().filter(|_| step.in_account()),
            line: step.line(),
            step,
        }])
    }

    fn go_on(&mut self) -> Next<Effect, Receipt> {
        if self.stopped {
            return Next::Done(self.receipt());
        }
        if self.failed.is_some() {
            return Next::Wait;
        }
        match self.asked.or_else(|| self.next()) {
            Some(i) => self.ask(i),
            None => Next::Done(self.receipt()),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    space: String,
    approved: String,
    #[serde(default)]
    account_id: Option<String>,
    steps: Vec<Step>,
}

impl Machine for Journal {
    type Effect = Effect;
    type Outcome = Outcome;
    type Receipt = Receipt;
    const SNAPSHOT_SCHEMA: u32 = 1;
    const RESUMES: SchemaRange = SchemaRange::only(1);

    fn declaration() -> Declaration {
        crate::declaration()
    }

    fn step(&mut self, _env: &Env, outcome: Option<Outcome>) -> Next<Effect, Receipt> {
        match outcome {
            None => self.go_on(),
            Some(Outcome::Done) => {
                if let Some(i) = self.asked.take() {
                    self.done[i] = true;
                }
                self.go_on()
            }
            Some(Outcome::Failed { problems }) => match self.asked.take() {
                Some(index) => {
                    let line = self.steps[index].line();
                    self.failed = Some(Failure {
                        index,
                        problems: problems.clone(),
                    });
                    Next::Do(vec![Effect::Stuck {
                        index,
                        line,
                        problems,
                    }])
                }
                None => self.go_on(),
            },
            Some(Outcome::Retry) => {
                self.failed = None;
                self.go_on()
            }
            Some(Outcome::Stop) => {
                self.asked = None;
                self.stopped = true;
                Next::Done(self.receipt())
            }
        }
    }

    fn save(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    fn load(state: Value) -> Result<Self, Problems> {
        if state.get("done").is_some() {
            let j: Journal = args(&state)?;
            j.check()?;
            return Ok(j);
        }
        let s: Start = args(&state)?;
        Journal::new(&s.space, &s.approved, s.account_id.as_deref(), &s.steps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_journal_needs_an_approval_and_ends_with_the_record() {
        let last = Step::RemoveRecord {
            id: "tenant-a".into(),
        };
        assert!(Journal::new("tenant-a", "", None, std::slice::from_ref(&last)).is_err());
        assert!(Journal::new("tenant-a", "v1:a", None, &[Step::Unlink]).is_err());
        let other = Step::RemoveRecord {
            id: "home-a".into(),
        };
        assert!(Journal::new("tenant-a", "v1:a", None, &[other]).is_err());
        let j = Journal::new("tenant-a", "v1:a", None, &[Step::Unlink, last]).unwrap();
        assert_eq!(j.next(), Some(0));
        let back = Journal::load(j.save()).unwrap();
        assert_eq!(back, j);
    }
}
