//! A machine with two schemas, run, snapshotted, resumed and migrated; and the resume rules.

use pigeon_kit_address::Address;
use pigeon_kit_change::Subject;
use pigeon_kit_declare::{Declaration, MachineSpec};
use pigeon_kit_env::{DAY_MS, Env, MINUTE_MS};
use pigeon_kit_machine::{
    Common, Machine, Offered, Progress, Reply, Resume, Run, SchemaRange, Snapshot, Step,
    decide_resume, migrate_chain,
};
use pigeon_kit_problem::Problems;
use pigeon_kit_version::{Requirement, Version};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Copies `total` items in pages of two, asking for approval first. Schema 1 kept `n`; schema
/// 2 keeps `copied` and `approved`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Copy {
    total: u64,
    copied: u64,
    approved: bool,
}

impl Machine for Copy {
    type Effect = Common;
    type Outcome = Reply;
    type Receipt = u64;
    const SNAPSHOT_SCHEMA: u32 = 2;
    const RESUMES: SchemaRange = SchemaRange::new(1, 2);
    const FORMERLY: &'static [&'static str] = &["demo.copier"];

    fn declaration() -> Declaration {
        Declaration::new("demo.copy", "Copies items.", Version::new(0, 2, 0)).machine(MachineSpec {
            effects: vec!["approve".into(), "progress".into(), "sleep".into()],
            max_idle_ms: Some(30 * DAY_MS as u64),
        })
    }

    fn step(&mut self, env: &Env, outcome: Option<Reply>) -> Step<Common, u64> {
        match outcome {
            Some(Reply::Approved { .. }) => self.approved = true,
            Some(Reply::Declined { .. }) => return Step::Done(self.copied),
            Some(Reply::Done) => self.copied = (self.copied + 2).min(self.total),
            _ => {}
        }
        if !self.approved {
            let subject = Subject::new(
                Address::new("tenant-a", "demo.copy", "start"),
                json!({"total": self.total}),
            );
            return Step::Do(vec![Common::Approve(subject)]);
        }
        if self.copied >= self.total {
            return Step::Done(self.copied);
        }
        Step::Do(vec![
            Common::Progress(Progress {
                unit: "items".into(),
                done: self.copied,
                total: Some(self.total),
                label: format!("at {}", env.now_ms),
            }),
            Common::Sleep { ms: 10 },
        ])
    }

    fn save(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    fn load(state: Value) -> Result<Self, Problems> {
        Snapshot::new("", Version::new(0, 0, 0), 0, state).state_as()
    }

    fn migrate(mut old: Snapshot) -> Result<Snapshot, Problems> {
        // Schema 1 → 2: `n` became `copied`; an old run had been approved.
        let n = old.state["n"].as_u64().unwrap_or(0);
        let total = old.state["total"].as_u64().unwrap_or(0);
        old.state = json!({"total": total, "copied": n, "approved": true});
        old.schema = 2;
        Ok(old)
    }
}

#[test]
fn runs_with_keys_and_resumes_the_same_keys() {
    let env = Env::test();
    let mut run = Run::start(
        Copy {
            total: 3,
            ..Copy::default()
        },
        "run-1",
        &env,
    );
    let Step::Do(first) = run.step(&env, None) else {
        panic!("asks for approval first")
    };
    assert_eq!(first[0].effect.kind(), "approve");
    assert_eq!(first[0].key.to_string(), "demo.copy/run-1/1.0");

    // Saved while waiting; resumed elsewhere, it asks again under the same key.
    let saved = run.snapshot();
    let mut again = Run::<Copy>::resume(saved.clone()).unwrap();
    let Step::Do(repeat) = again.step(&env, None) else {
        panic!("asks again")
    };
    assert_eq!(repeat, first);

    // The clock never goes backwards: a host behind the run's latest time is overruled.
    let later = env.with_now(env.now_ms + MINUTE_MS);
    let digest = "v1:00".to_string();
    let Step::Do(page) = again.step(&later, Some(Reply::Approved { digest })) else {
        panic!("copies")
    };
    assert_eq!(page[0].key.step, 2);
    let behind = env.with_now(env.now_ms - MINUTE_MS);
    let Step::Do(page) = again.step(&behind, Some(Reply::Done)) else {
        panic!("copies")
    };
    let Common::Progress(p) = &page[0].effect else {
        panic!("progress")
    };
    assert_eq!(p.label, format!("at {}", env.now_ms + MINUTE_MS));
    assert_eq!(again.at_ms, env.now_ms + MINUTE_MS);
    assert_eq!(again.step(&env, Some(Reply::Done)), Step::Done(3));
}

#[test]
fn snapshots_are_golden_and_tamper_evident() {
    let env = Env::test();
    let mut run = Run::start(
        Copy {
            total: 5,
            ..Copy::default()
        },
        "run-1",
        &env,
    );
    let _ = run.step(&env, None);
    let snap = run.snapshot();
    let text = include_str!("../fixtures/copy-0.2.0.snap");
    let written = serde_json::to_string_pretty(&snap).unwrap() + "\n";
    if written != text {
        show(&written);
    }
    assert_eq!(written, text, "the snapshot encoding or its digest changed");
    let fixture: Snapshot = serde_json::from_str(text).unwrap();
    assert_eq!(snap, fixture);

    let mut bad = fixture.clone();
    bad.state["copied"] = json!(4);
    assert_eq!(bad.verify().unwrap_err().codes(), ["snapshot.corrupt"]);
    assert!(matches!(
        decide_resume(&bad, None, &[Offered::of::<Copy>()], env.now_ms, None),
        Resume::Corrupt(_)
    ));
}

#[test]
fn older_schemas_migrate_step_by_step() {
    let old = Snapshot::new(
        "demo.copy",
        Version::new(0, 2, 0),
        1,
        json!({"total": 4, "n": 2}),
    )
    .with_run("run-1", 7, false, 1);
    let new = migrate_chain::<Copy>(old.clone()).unwrap();
    assert_eq!(new.schema, 2);
    assert!(new.verify().is_ok());
    let mut run = Run::<Copy>::resume(old).unwrap();
    assert_eq!(run.machine.copied, 2);
    assert_eq!(run.step, 7);
    let Step::Do(next) = run.step(&Env::test(), None) else {
        panic!("copies")
    };
    assert_eq!(next[0].key.step, 8);

    let newer = Snapshot::new("demo.copy", Version::new(0, 2, 0), 3, json!({}));
    assert_eq!(
        migrate_chain::<Copy>(newer).unwrap_err().codes(),
        ["snapshot.schema"]
    );
    let other = Snapshot::new("demo.other", Version::new(0, 2, 0), 2, json!({}));
    assert_eq!(
        migrate_chain::<Copy>(other).unwrap_err().codes(),
        ["snapshot.component"]
    );
}

#[test]
fn a_snapshot_under_a_former_name_is_taken_as_its_own() {
    let old = Snapshot::new(
        "demo.copier",
        Version::new(0, 1, 0),
        2,
        json!({"total": 4, "copied": 2, "approved": true}),
    )
    .with_run("run-1", 3, false, 1);
    let new = migrate_chain::<Copy>(old.clone()).unwrap();
    assert_eq!(new.component, "demo.copy");
    assert!(new.verify().is_ok());
    let run = Run::<Copy>::resume(old).unwrap();
    assert_eq!(run.machine.copied, 2);

    // A former name is taken only as written: one tampered with is still corrupt.
    let mut forged = Snapshot::new("demo.copier", Version::new(0, 1, 0), 2, json!({}));
    forged.run = "run-2".into();
    assert_eq!(
        migrate_chain::<Copy>(forged).unwrap_err().codes(),
        ["snapshot.corrupt"]
    );
}

#[allow(clippy::print_stdout)] // shows what to record when the fixture differs
fn show(written: &str) {
    println!("--- fixtures/copy-0.2.0.snap now writes:\n{written}");
}

fn offered(v: &str, schema: u32, resumes: SchemaRange) -> Offered {
    Offered {
        version: Version::parse(v).expect("a version"),
        schema,
        resumes,
    }
}

#[test]
fn the_host_decides_where_to_resume() {
    let now = Env::test().now_ms;
    let snap = Snapshot::new("demo.copy", Version::parse("1.2.0").unwrap(), 3, json!({}))
        .with_run("run-1", 4, true, now);
    let v1 = offered("1.4.0", 4, SchemaRange::new(1, 4));
    let v2_takes = offered("2.0.0", 5, SchemaRange::new(3, 5));
    let v2_not = offered("2.0.0", 5, SchemaRange::only(5));
    let pin_1 = Requirement::parse("^1").unwrap();
    let pin_2 = Requirement::parse("^2").unwrap();

    // Within the major: the newest the pin allows, migrating.
    assert_eq!(
        decide_resume(&snap, Some(&pin_1), &[v1, v2_takes], now, None),
        Resume::On {
            version: v1.version,
            migrate: true
        }
    );
    // Across majors, when the pin allows it and the new major resumes the schema.
    assert_eq!(
        decide_resume(&snap, Some(&pin_2), &[v1, v2_takes], now, None),
        Resume::On {
            version: v2_takes.version,
            migrate: true
        }
    );
    // No silent major crossing: it drains on its own major.
    assert_eq!(
        decide_resume(&snap, Some(&pin_2), &[v1, v2_not], now, None),
        Resume::Drain {
            version: v1.version
        }
    );
    // Nothing that takes it.
    assert!(matches!(
        decide_resume(&snap, Some(&pin_2), &[v2_not], now, None),
        Resume::Stranded(p) if p.codes() == ["snapshot.stranded"]
    ));
    // Idle too long: the person decides.
    assert!(matches!(
        decide_resume(&snap, None, &[v1], now + 31 * DAY_MS, Some(30 * DAY_MS as u64)),
        Resume::Idle(p) if p.codes() == ["snapshot.idle"]
    ));
}

#[test]
fn common_effects_on_the_wire() {
    let sleep = serde_json::to_value(Common::Sleep { ms: 5 }).unwrap();
    assert_eq!(sleep, json!({"effect": "sleep", "ms": 5}));
    let call = Common::Call {
        to: Address::new("home-a", "buckets", "list"),
        args: json!({}),
    };
    let back: Common = serde_json::from_value(serde_json::to_value(&call).unwrap()).unwrap();
    assert_eq!(back, call);
    assert_eq!(
        serde_json::to_value(Reply::Done).unwrap(),
        json!({"reply": "done"})
    );
}

#[test]
fn a_run_moves_forward_on_an_older_offered_version_before_it_strands() {
    let now = Env::test().now_ms;
    let snap = Snapshot::new("demo.copy", Version::parse("0.0.3").unwrap(), 1, json!({}))
        .with_run("run-1", 2, true, now);
    let v01 = offered("0.1.0", 2, SchemaRange::new(1, 2));
    let v1 = offered("1.0.0", 3, SchemaRange::only(3));

    // The newest (1.0.0) cannot read schema 1, but 0.1.0, newer than its writer, can.
    assert_eq!(
        decide_resume(&snap, None, &[v01, v1], now, None),
        Resume::On {
            version: v01.version,
            migrate: true
        }
    );
    // A pin that leaves 0.1.0 out still strands it.
    let pin_1 = Requirement::parse("^1").unwrap();
    assert!(matches!(
        decide_resume(&snap, Some(&pin_1), &[v01, v1], now, None),
        Resume::Stranded(p) if p.codes() == ["snapshot.stranded"]
    ));
}
