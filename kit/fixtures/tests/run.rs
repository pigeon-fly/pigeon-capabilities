//! The runners, on a small pure capability and a small machine, over this crate's fixtures.

use pigeon_kit_declare::{Declaration, tool};
use pigeon_kit_env::{Env, format_time};
use pigeon_kit_fixtures::{ToolFixture, Transcript, parse, replay, replay_from, run_pure};
use pigeon_kit_machine::{
    Common, Machine, Progress, Pure, Reply, Run, SchemaRange, Step, args, output, unknown_tool,
};
use pigeon_kit_problem::Problems;
use pigeon_kit_version::Version;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

struct Math;

impl Pure for Math {
    fn declaration() -> Declaration {
        Declaration::new("demo.math", "Adds.", Version::new(0, 1, 0)).tool(tool("add"))
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        #[derive(Deserialize)]
        struct Add {
            a: i64,
            b: i64,
        }
        match name {
            "add" => {
                let Add { a, b } = args(input)?;
                output(&json!({"sum": a + b, "at": env.now_ms}))
            }
            _ => Err(unknown_tool(&Self::declaration(), name)),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Count {
    to: u64,
    at: u64,
}

impl Machine for Count {
    type Effect = Common;
    type Outcome = Reply;
    type Receipt = Value;
    const SNAPSHOT_SCHEMA: u32 = 1;
    const RESUMES: SchemaRange = SchemaRange::only(1);

    fn declaration() -> Declaration {
        Declaration::new("demo.count", "Counts.", Version::new(0, 1, 0))
    }

    fn step(&mut self, env: &Env, outcome: Option<Reply>) -> Step<Common, Value> {
        if outcome == Some(Reply::Done) {
            self.at += 1;
        }
        if self.at >= self.to {
            return Step::Done(json!({"counted": self.at}));
        }
        Step::Do(vec![
            Common::Progress(Progress {
                unit: "numbers".into(),
                done: self.at,
                total: Some(self.to),
                label: format_time(env.now_ms),
            }),
            Common::Sleep { ms: 1000 },
        ])
    }

    fn save(&self) -> Value {
        json!({"to": self.to, "at": self.at})
    }

    fn load(state: Value) -> Result<Self, Problems> {
        pigeon_kit_machine::args(&state)
    }
}

fn tool_fixture(file: &str, text: &str) -> ToolFixture {
    parse(file, text).expect("parses")
}

#[test]
fn tool_fixtures_pass() {
    for (file, text) in [
        ("add.toml", include_str!("../fixtures/tools/add.toml")),
        (
            "add-exact.json",
            include_str!("../fixtures/tools/add-exact.json"),
        ),
        (
            "bad-args.toml",
            include_str!("../fixtures/tools/bad-args.toml"),
        ),
        (
            "unknown.toml",
            include_str!("../fixtures/tools/unknown.toml"),
        ),
    ] {
        let found = run_pure::<Math>(&tool_fixture(file, text));
        assert!(found.is_empty(), "{file}:\n{found}");
    }
}

#[test]
fn a_wrong_expectation_is_reported_where_it_differs() {
    let mut f = tool_fixture("add.toml", include_str!("../fixtures/tools/add.toml"));
    f.expect.output = Some(json!({"sum": 6}));
    let found = run_pure::<Math>(&f);
    assert_eq!(found.codes(), ["fixtures.mismatch"]);
    assert!(found.to_string().contains("output.sum"));
    f.expect.output = None;
    f.expect.problems = Some(vec!["wire.bad_request".into()]);
    assert_eq!(run_pure::<Math>(&f).codes(), ["fixtures.mismatch"]);
}

#[test]
fn transcripts_replay() {
    let t: Transcript =
        parse("count.toml", include_str!("../fixtures/runs/count.toml")).expect("parses");
    let found = replay::<Count>(&t);
    assert!(found.is_empty(), "{found}");

    // The same steps from a snapshot taken after the first step.
    let env = Env::test();
    let mut run = Run::start(Count { to: 2, at: 0 }, "fixture", &env);
    let _ = run.step(&env, None);
    let resumed = Transcript {
        steps: t.steps.clone(),
        ..t.clone()
    };
    assert!(replay_from::<Count>(run.snapshot(), &resumed).is_empty());

    // A step that differs stops the replay there.
    let mut wrong = t;
    wrong.steps[2].expect.done = Some(json!({"counted": 3}));
    let found = replay::<Count>(&wrong);
    assert_eq!(found.codes(), ["fixtures.mismatch"]);
    assert!(found.to_string().contains("step.2.expect.done.counted"));
}
