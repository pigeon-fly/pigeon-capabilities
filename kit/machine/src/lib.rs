//! Jobs that ask their host for effects, and pure tools (design.md, "Two shapes").
//!
//! A [`Machine`] does no I/O. It says what it needs as effects, the host does them and reports
//! outcomes, and the machine goes on: `step` → execute → `step(outcome)`. A [`Run`] wraps a
//! machine with what every host needs: a run id, keys on every effect so a resumed run that
//! asks again is not applied twice, a clock that never goes backwards, and [`Snapshot`]s that
//! resume across versions ([`decide_resume`]).
//!
//! A [`Pure`] capability answers a tool call from its arguments and an [`Env`], deterministic
//! given both.
//!
//! ```
//! use pigeon_kit_declare::Declaration;
//! use pigeon_kit_env::Env;
//! use pigeon_kit_machine::{Machine, Run, SchemaRange, Step};
//! use pigeon_kit_problem::Problems;
//! use pigeon_kit_version::Version;
//! use serde_json::{Value, json};
//!
//! /// Counts to three, one effect at a time.
//! struct Count(u64);
//!
//! impl Machine for Count {
//!     type Effect = u64;
//!     type Outcome = ();
//!     type Receipt = u64;
//!     const SNAPSHOT_SCHEMA: u32 = 1;
//!     const RESUMES: SchemaRange = SchemaRange::only(1);
//!     fn declaration() -> Declaration {
//!         Declaration::new("demo.count", "Counts.", Version::new(0, 1, 0))
//!     }
//!     fn step(&mut self, _env: &Env, outcome: Option<()>) -> Step<u64, u64> {
//!         if outcome.is_some() {
//!             self.0 += 1;
//!         }
//!         if self.0 == 3 { Step::Done(self.0) } else { Step::Do(vec![self.0]) }
//!     }
//!     fn save(&self) -> Value {
//!         json!(self.0)
//!     }
//!     fn load(state: Value) -> Result<Self, Problems> {
//!         Ok(Count(state.as_u64().unwrap_or(0)))
//!     }
//! }
//!
//! let env = Env::test();
//! let mut run = Run::start(Count(0), "run-1", &env);
//! let Step::Do(effects) = run.step(&env, None) else { panic!() };
//! assert_eq!(effects[0].key.to_string(), "demo.count/run-1/1.0");
//! let saved = run.snapshot();
//! let mut run = Run::<Count>::resume(saved).unwrap();
//! // A resumed run asks again with the same key.
//! let Step::Do(again) = run.step(&env, None) else { panic!() };
//! assert_eq!(again, effects);
//! ```
#![forbid(unsafe_code)]

mod effects;
mod pure;
mod snapshot;

use std::fmt;

use pigeon_kit_declare::Declaration;
use pigeon_kit_env::{Env, later_of};
use pigeon_kit_problem::Problems;
use pigeon_kit_version::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use effects::{Common, Progress, Reply};
pub use pure::{Pure, args, output, unknown_tool};
pub use snapshot::{
    Offered, Resume, SNAPSHOT_KIND, Snapshot, decide_resume, migrate_chain, no_migration,
};

/// A range of snapshot schemas, both ends included. `SchemaRange::NONE` holds none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaRange {
    pub from: u32,
    pub to: u32,
}

impl SchemaRange {
    /// No schema: a major that resumes nothing older.
    pub const NONE: SchemaRange = SchemaRange { from: 1, to: 0 };

    pub const fn new(from: u32, to: u32) -> Self {
        SchemaRange { from, to }
    }

    /// Exactly one schema.
    pub const fn only(schema: u32) -> Self {
        SchemaRange {
            from: schema,
            to: schema,
        }
    }

    pub const fn contains(&self, schema: u32) -> bool {
        self.from <= schema && schema <= self.to
    }

    pub const fn is_empty(&self) -> bool {
        self.from > self.to
    }
}

/// What a machine answers each step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step<E, R> {
    /// Do these, then step again with the outcome.
    Do(Vec<E>),
    /// Nothing to do until an outcome comes (an approval, a timer the host keeps).
    Wait,
    /// Finished, with a receipt.
    Done(R),
}

impl<E, R> Step<E, R> {
    /// The same step with each effect mapped.
    pub fn map<F, G: FnMut(E) -> F>(self, f: G) -> Step<F, R> {
        match self {
            Step::Do(es) => Step::Do(es.into_iter().map(f).collect()),
            Step::Wait => Step::Wait,
            Step::Done(r) => Step::Done(r),
        }
    }
}

/// A job that asks its host for effects.
///
/// - `step` is deterministic given `env` and the outcome; time and randomness come only from
///   `env`.
/// - After `load`, a machine that was waiting for an outcome asks for the same effects again
///   on `step(None)`; [`Run`] gives them the same keys.
/// - `save` leaves out every `sensitive` value: a resumed machine asks for credentials again.
pub trait Machine: Sized {
    /// What it asks the host to do (embed [`Common`] for approvals, calls, checkpoints, sleep
    /// and progress).
    type Effect;
    /// What the host reports back (embed [`Reply`]).
    type Outcome;
    /// What it ends with.
    type Receipt;

    /// The state's shape version, bumped with a `migrate` step and a fixture.
    const SNAPSHOT_SCHEMA: u32;
    /// The schemas it resumes. Within a major, every schema the major wrote; a new major
    /// declares which older ones it takes, or [`SchemaRange::NONE`].
    const RESUMES: SchemaRange;
    /// The names it was declared under before (a renamed component): a snapshot written under
    /// one of them is taken as its own. None by default.
    const FORMERLY: &'static [&'static str] = &[];

    /// Its declaration (name, version, `machine` effects and `max_idle_ms`).
    fn declaration() -> Declaration;

    fn step(
        &mut self,
        env: &Env,
        outcome: Option<Self::Outcome>,
    ) -> Step<Self::Effect, Self::Receipt>;

    /// Its state, for a snapshot.
    fn save(&self) -> Value;

    /// Restores a state of `SNAPSHOT_SCHEMA`.
    fn load(state: Value) -> Result<Self, Problems>;

    /// Moves a snapshot one schema forward (`old.schema` to `old.schema + 1`). The default has
    /// no steps.
    fn migrate(old: Snapshot) -> Result<Snapshot, Problems> {
        Err(snapshot::no_migration(old.schema))
    }
}

/// Which effect this is: the component, the run, the step that asked, and its place in it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EffectKey {
    pub component: String,
    pub run: String,
    pub step: u64,
    pub index: u32,
}

impl fmt::Display for EffectKey {
    /// `component/run/step.index`, such as `email.import/run-1/3.0`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}/{}/{}.{}",
            self.component, self.run, self.step, self.index
        )
    }
}

/// An effect with its key. A host that has applied a key answers it again without redoing it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keyed<E> {
    pub key: EffectKey,
    pub effect: E,
}

/// A machine in a run: keys, the never-backwards clock and snapshots.
#[derive(Debug)]
pub struct Run<M> {
    pub machine: M,
    /// The run id the host gave it.
    pub run: String,
    /// The number of the last step that asked for effects.
    pub step: u64,
    /// Whether that step's effects still wait for their outcome.
    pub pending: bool,
    /// The latest `now_ms` it has seen.
    pub at_ms: i64,
    component: String,
    version: Version,
}

impl<M: Machine> Run<M> {
    /// A new run of `machine`, named `run` by the host.
    pub fn start(machine: M, run: &str, env: &Env) -> Self {
        let d = M::declaration();
        Run {
            machine,
            run: run.to_owned(),
            step: 0,
            pending: false,
            at_ms: env.now_ms,
            component: d.name,
            version: d.version,
        }
    }

    /// One step, at the later of the host's time and the latest the run has seen. Effects are
    /// keyed; a step with no outcome while effects are pending (after a resume) asks again
    /// under the same step number.
    pub fn step(
        &mut self,
        env: &Env,
        outcome: Option<M::Outcome>,
    ) -> Step<Keyed<M::Effect>, M::Receipt> {
        self.at_ms = later_of(self.at_ms, env.now_ms);
        let env = env.with_now(self.at_ms);
        let again = self.pending && outcome.is_none();
        let number = if again { self.step } else { self.step + 1 };
        match self.machine.step(&env, outcome) {
            Step::Do(effects) => {
                self.step = number;
                self.pending = true;
                Step::Do(
                    effects
                        .into_iter()
                        .enumerate()
                        .map(|(i, effect)| Keyed {
                            key: EffectKey {
                                component: self.component.clone(),
                                run: self.run.clone(),
                                step: number,
                                index: u32::try_from(i).unwrap_or(u32::MAX),
                            },
                            effect,
                        })
                        .collect(),
                )
            }
            Step::Wait => {
                self.pending = false;
                Step::Wait
            }
            Step::Done(r) => {
                self.pending = false;
                Step::Done(r)
            }
        }
    }

    /// A checkpoint for the host to save.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot::new(
            &self.component,
            self.version,
            M::SNAPSHOT_SCHEMA,
            self.machine.save(),
        )
        .with_run(&self.run, self.step, self.pending, self.at_ms)
    }

    /// Restores a run: the digest is checked, the component must be this machine's, and older
    /// schemas are migrated step by step ([`migrate_chain`]).
    pub fn resume(snapshot: Snapshot) -> Result<Self, Problems> {
        let s = migrate_chain::<M>(snapshot)?;
        let d = M::declaration();
        let machine = M::load(s.state).map_err(|p| p.under("state"))?;
        Ok(Run {
            machine,
            run: s.run,
            step: s.step,
            pending: s.pending,
            at_ms: s.at_ms,
            component: d.name,
            version: d.version,
        })
    }
}
