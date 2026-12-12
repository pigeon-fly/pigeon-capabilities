//! Snapshots, and resuming them across versions (design.md, "`kit::machine::Snapshot`").

use pigeon_kit_change::Digest;
use pigeon_kit_problem::{Next, Problem, Problems, codes};
use pigeon_kit_version::{Requirement, Version};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Machine, SchemaRange};

/// The digest kind of a snapshot.
pub const SNAPSHOT_KIND: &str = "snapshot";

/// A checkpoint a host saves, and restores on any host and, by the rules of
/// [`decide_resume`], on a later version.
///
/// The digest covers every other field (canonical JSON, kind `snapshot`). A `.snap` fixture is
/// this, as JSON.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// The component that wrote it (`email.import`).
    pub component: String,
    /// The crate version that wrote it.
    pub version: Version,
    /// The state's shape, declared by the machine.
    pub schema: u32,
    /// The run id.
    #[serde(default)]
    pub run: String,
    /// The last step that asked for effects.
    #[serde(default)]
    pub step: u64,
    /// Whether that step's effects still wait for their outcome.
    #[serde(default)]
    pub pending: bool,
    /// The latest `Env::now_ms` it saw.
    pub at_ms: i64,
    /// The machine's state, with no sensitive values.
    pub state: Value,
    /// Checked on resume.
    pub digest: Digest,
}

impl Snapshot {
    /// A snapshot of `state`, with no run yet, sealed.
    pub fn new(component: &str, version: Version, schema: u32, state: Value) -> Self {
        let mut s = Snapshot {
            component: component.to_owned(),
            version,
            schema,
            run: String::new(),
            step: 0,
            pending: false,
            at_ms: 0,
            state,
            digest: Digest::of_text(SNAPSHOT_KIND, ""),
        };
        s.digest = s.computed();
        s
    }

    /// The same, in run `run` at `step`, at `at_ms`, sealed again.
    pub fn with_run(mut self, run: &str, step: u64, pending: bool, at_ms: i64) -> Self {
        self.run = run.to_owned();
        self.step = step;
        self.pending = pending;
        self.at_ms = at_ms;
        self.sealed()
    }

    /// The same with its digest recomputed (after a migration changed it).
    pub fn sealed(mut self) -> Self {
        self.digest = self.computed();
        self
    }

    /// The digest its fields have now.
    pub fn computed(&self) -> Digest {
        Digest::of(
            SNAPSHOT_KIND,
            &json!({
                "component": self.component,
                "version": self.version.to_string(),
                "schema": self.schema,
                "run": self.run,
                "step": self.step,
                "pending": self.pending,
                "at_ms": self.at_ms,
                "state": self.state,
            }),
        )
    }

    /// `snapshot.corrupt` unless the digest matches.
    pub fn verify(&self) -> Result<(), Problems> {
        if self.digest == self.computed() {
            Ok(())
        } else {
            Err(Problems::one(
                Problem::error(
                    codes::snapshot::CORRUPT,
                    format!(
                        "the snapshot of {} run {} does not match its digest",
                        self.component, self.run
                    ),
                )
                .with("expected", self.computed().to_string())
                .with("observed", self.digest.to_string())
                .ask_person(),
            ))
        }
    }

    /// The state as `T`, or `snapshot.state`.
    pub fn state_as<T: serde::de::DeserializeOwned>(&self) -> Result<T, Problems> {
        serde_json::from_value(self.state.clone()).map_err(|e| {
            Problems::one(
                Problem::error(
                    codes::snapshot::STATE,
                    format!("the state does not decode: {e}"),
                )
                .at_path("state"),
            )
        })
    }
}

/// The problem a machine's `migrate` answers for a schema it has no migration from.
pub fn no_migration(schema: u32) -> Problems {
    Problems::one(Problem::error(
        codes::snapshot::NO_MIGRATION,
        format!("there is no migration from schema {schema}"),
    ))
}

/// Brings a snapshot to `M::SNAPSHOT_SCHEMA`: checks the digest and the component, then calls
/// `M::migrate` once per schema, each step moving exactly one schema forward.
///
/// A snapshot written under one of `M::FORMERLY` is taken as `M`'s own, its component renamed
/// and its digest sealed again. Refuses (`snapshot.schema`) a schema newer than `M`'s, and an
/// older one from another major that `M::RESUMES` does not cover.
pub fn migrate_chain<M: Machine>(snapshot: Snapshot) -> Result<Snapshot, Problems> {
    snapshot.verify()?;
    let d = M::declaration();
    let mut snapshot = snapshot;
    if snapshot.component != d.name && M::FORMERLY.contains(&snapshot.component.as_str()) {
        snapshot.component = d.name.clone();
        snapshot = snapshot.sealed();
    }
    if snapshot.component != d.name {
        return Err(Problems::one(Problem::error(
            codes::snapshot::COMPONENT,
            format!("the snapshot is of {}, not {}", snapshot.component, d.name),
        )));
    }
    let within = snapshot.version.compatible(&d.version) || d.version.compatible(&snapshot.version);
    if snapshot.schema > M::SNAPSHOT_SCHEMA || (!within && !M::RESUMES.contains(snapshot.schema)) {
        return Err(Problems::one(
            Problem::error(
                codes::snapshot::SCHEMA,
                format!(
                    "{} {} does not resume schema {} (written by {})",
                    d.name, d.version, snapshot.schema, snapshot.version
                ),
            )
            .with("schema", snapshot.schema)
            .with("resumes", json!([M::RESUMES.from, M::RESUMES.to])),
        ));
    }
    let mut s = snapshot;
    while s.schema < M::SNAPSHOT_SCHEMA {
        let from = s.schema;
        let next = M::migrate(s)?;
        if next.schema != from + 1 {
            return Err(Problems::one(Problem::error(
                codes::snapshot::SCHEMA,
                format!(
                    "the migration from schema {from} answered schema {}, not {}",
                    next.schema,
                    from + 1
                ),
            )));
        }
        s = next.sealed();
    }
    Ok(s)
}

/// A version a host carries of a machine, for [`decide_resume`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offered {
    pub version: Version,
    /// Its `SNAPSHOT_SCHEMA`.
    pub schema: u32,
    /// Its `RESUMES`.
    pub resumes: SchemaRange,
}

impl Offered {
    /// What machine `M` offers.
    pub fn of<M: Machine>() -> Self {
        Offered {
            version: M::declaration().version,
            schema: M::SNAPSHOT_SCHEMA,
            resumes: M::RESUMES,
        }
    }

    fn takes(&self, s: &Snapshot) -> bool {
        let within = s.version.compatible(&self.version) || self.version.compatible(&s.version);
        if within {
            s.schema <= self.schema
        } else {
            s.schema <= self.schema && self.resumes.contains(s.schema)
        }
    }
}

/// Where a host resumes a snapshot.
#[derive(Clone, Debug, PartialEq)]
pub enum Resume {
    /// On `version`, the newest the pin allows that takes it, migrating first when the schema
    /// differs.
    On { version: Version, migrate: bool },
    /// On the version that wrote it (or the newest of its major that takes it), until Done:
    /// the newest allowed version does not resume it. The host keeps carrying that version.
    Drain { version: Version },
    /// The digest does not match: the person restarts or abandons it.
    Corrupt(Problems),
    /// Idle longer than the machine's `max_idle`: shown to the person, not resumed on its own.
    Idle(Problems),
    /// No offered version can run it.
    Stranded(Problems),
}

/// The host's decision on resume (design.md, the resume flowchart).
///
/// 1. A digest that does not match: [`Resume::Corrupt`].
/// 2. Idle longer than `max_idle_ms`: [`Resume::Idle`].
/// 3. The newest offered version `pin` allows (any, with no pin): if it takes the snapshot
///    (within its major, a schema no newer than its own; across majors, one its `RESUMES`
///    covers), [`Resume::On`] it.
/// 4. Otherwise the newest allowed version, no older than the one that wrote it, that takes it:
///    [`Resume::On`] it, so a run moves forward rather than drains when it can.
/// 5. Otherwise [`Resume::Drain`] on the version that wrote it, or the newest of that major
///    that takes it; no silent major crossing.
/// 6. None: [`Resume::Stranded`].
pub fn decide_resume(
    snapshot: &Snapshot,
    pin: Option<&Requirement>,
    offered: &[Offered],
    now_ms: i64,
    max_idle_ms: Option<u64>,
) -> Resume {
    if let Err(p) = snapshot.verify() {
        return Resume::Corrupt(p);
    }
    if let Some(max) = max_idle_ms {
        let idle = now_ms.saturating_sub(snapshot.at_ms);
        if idle > i64::try_from(max).unwrap_or(i64::MAX) {
            return Resume::Idle(Problems::one(
                Problem::error(
                    codes::snapshot::IDLE,
                    format!(
                        "{} run {} has been idle {} ms, longer than {} ms",
                        snapshot.component, snapshot.run, idle, max
                    ),
                )
                .with("idle_ms", idle)
                .next(Next::AskPerson),
            ));
        }
    }
    let newest = offered
        .iter()
        .filter(|o| pin.is_none_or(|r| r.matches(&o.version)))
        .max_by_key(|o| o.version);
    if let Some(o) = newest.filter(|o| o.takes(snapshot)) {
        return Resume::On {
            version: o.version,
            migrate: o.schema != snapshot.schema,
        };
    }
    let forward = offered
        .iter()
        .filter(|o| pin.is_none_or(|r| r.matches(&o.version)))
        .filter(|o| o.version >= snapshot.version && o.takes(snapshot))
        .max_by_key(|o| o.version);
    if let Some(o) = forward {
        return Resume::On {
            version: o.version,
            migrate: o.schema != snapshot.schema,
        };
    }
    if let Some(o) = offered.iter().find(|o| o.version == snapshot.version) {
        return Resume::Drain { version: o.version };
    }
    let drain = offered
        .iter()
        .filter(|o| snapshot.version.compatible(&o.version) && o.takes(snapshot))
        .max_by_key(|o| o.version);
    if let Some(o) = drain {
        return Resume::Drain { version: o.version };
    }
    Resume::Stranded(Problems::one(
        Problem::error(
            codes::snapshot::STRANDED,
            format!(
                "no version offered here resumes {} schema {} (written by {})",
                snapshot.component, snapshot.schema, snapshot.version
            ),
        )
        .next(Next::AskPerson),
    ))
}
