//! This crate's own fixture folders, through its macros.

use pigeon_kit_declare::{Declaration, tool};
use pigeon_kit_env::Env;
use pigeon_kit_machine::{
    Common, Machine, Progress, Pure, Reply, SchemaRange, Step, args, output, unknown_tool,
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
                label: pigeon_kit_env::format_time(env.now_ms),
            }),
            Common::Sleep { ms: 1000 },
        ])
    }

    fn save(&self) -> Value {
        json!({"to": self.to, "at": self.at})
    }

    fn load(state: Value) -> Result<Self, Problems> {
        args(&state)
    }
}

#[test]
fn fixtures() {
    pigeon_kit_testing::check_tools!(Math, "fixtures/tools");
    pigeon_kit_testing::check_transcripts!(Count, "fixtures/runs");
    pigeon_kit_testing::check_snapshots!(Count, "fixtures/snapshots");
}

#[test]
fn a_missing_folder_is_reported() {
    let found = pigeon_kit_testing::check_tools::<Math>(std::path::Path::new("no/such/folder"));
    assert_eq!(found.codes(), ["fixtures.parse"]);
    let none = pigeon_kit_testing::check_snapshots::<Count>(std::path::Path::new("no/such"));
    assert!(none.is_empty());
}
