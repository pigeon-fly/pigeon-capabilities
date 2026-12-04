//! Fixtures, as data: what a tool call or a machine run is expected to do (design.md, "Fixtures
//! are transcripts"). Pure: text in, [`Problems`] out. `pigeon-kit-testing` reads the files.
//!
//! A tool fixture (`fixtures/tools/*.toml`):
//!
//! ```toml
//! env = { now = "2026-12-04T10:00:00Z", seed = "00…01" }   # optional
//! tool = "list"
//! input = { bucket = "example-source-bucket" }
//!
//! [expect]
//! output = { count = 2 }            # matched as a subset; `exact = true` for equality
//! # problems = ["wire.bad_request"] # or the codes it refuses with
//! ```
//!
//! A machine transcript (`fixtures/runs/*.toml`): the start state, then each outcome and what
//! the machine does next. `at` moves time between steps.
//!
//! ```toml
//! start = { total = 3 }
//!
//! [[step]]                          # the first step has no outcome
//! expect.do = [{ effect = "approve" }]
//!
//! [[step]]
//! at = "+16m"
//! outcome = { reply = "approved", digest = "v1:…" }
//! expect.do = [{ effect = "progress" }, { effect = "sleep" }]
//!
//! [[step]]
//! outcome = { reply = "done" }
//! expect.done = 3
//! ```
#![forbid(unsafe_code)]

use pigeon_kit_env::{Env, parse_at, parse_seed, parse_time};
use pigeon_kit_machine::{Keyed, Machine, Pure, Run, Snapshot, Step};
use pigeon_kit_problem::{Problem, Problems, codes, join_path};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The run id a transcript's run gets.
pub const RUN: &str = "fixture";

/// A fixture's time and seed; each defaults to `Env::test()`'s.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixtureEnv {
    /// RFC 3339 (`2026-12-04T10:00:00Z`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<String>,
    /// 64 hex digits (`…`, `_` and spaces ignored), or fewer, padded on the left with zeros.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
}

impl FixtureEnv {
    /// The [`Env`] it describes (`env.*` problems at `env.now`, `env.seed`).
    pub fn env(&self) -> Result<Env, Problems> {
        let base = Env::test();
        let now = match &self.now {
            Some(t) => parse_time(t).map_err(|p| p.under("env.now"))?,
            None => base.now_ms,
        };
        let entropy = match &self.seed {
            Some(s) => parse_seed(s).map_err(|p| p.under("env.seed"))?,
            None => base.entropy,
        };
        Ok(Env::new(now, entropy))
    }
}

/// One tool call and what it should answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolFixture {
    /// What it shows, for the reader.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default)]
    pub env: FixtureEnv,
    pub tool: String,
    #[serde(default)]
    pub input: Value,
    pub expect: Expect,
}

/// What a tool call should answer: an output, or problems with these codes (in order).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problems: Option<Vec<String>>,
    /// The output must equal, not only contain, the expected one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exact: bool,
}

/// A machine run: a start state and each step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transcript {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default)]
    pub env: FixtureEnv,
    /// The state the machine is loaded from (`Machine::load`); unused when resuming a snapshot.
    #[serde(default)]
    pub start: Value,
    #[serde(rename = "step", default)]
    pub steps: Vec<TranscriptStep>,
}

/// One step: the time, the outcome fed in, and what the machine answers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptStep {
    /// Moves time: `"+16m"` from the previous step, or an RFC 3339 time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// The outcome of the previous step's effects; none on the first step and after a resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Value>,
    pub expect: StepExpect,
}

/// What a step answers: effects (matched one by one as subsets), a wait, or a receipt.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepExpect {
    #[serde(rename = "do", default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wait: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<Value>,
}

/// Parses a fixture by its file name: `.toml`, or `.json` (and `.snap`, which is JSON).
/// Problems are `fixtures.parse`, at the file (and line, for TOML).
pub fn parse<T: DeserializeOwned>(file: &str, text: &str) -> Result<T, Problems> {
    if file.ends_with(".toml") {
        toml::from_str(text).map_err(|e| {
            let (line, col) = e.span().map(|s| line_col(text, s.start)).unwrap_or((0, 0));
            parse_problem(file, line, col, e.message())
        })
    } else if file.ends_with(".json") || file.ends_with(".snap") {
        serde_json::from_str(text).map_err(|e| {
            let line = u32::try_from(e.line()).unwrap_or(0);
            let col = u32::try_from(e.column()).unwrap_or(0);
            parse_problem(file, line, col, &e.to_string())
        })
    } else {
        Err(parse_problem(
            file,
            0,
            0,
            "a fixture is .toml, .json or .snap",
        ))
    }
}

fn parse_problem(file: &str, line: u32, col: u32, message: &str) -> Problems {
    Problems::one(
        Problem::error(
            codes::fixtures::PARSE,
            format!("{file} is not a fixture: {message}"),
        )
        .at_file(file, line, col),
    )
}

fn line_col(text: &str, offset: usize) -> (u32, u32) {
    let before = text.get(..offset).unwrap_or(text);
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (
        u32::try_from(line).unwrap_or(u32::MAX),
        u32::try_from(col).unwrap_or(u32::MAX),
    )
}

/// Whether `actual` holds `expected`: objects by each expected key (others are ignored),
/// arrays element by element with the same length, anything else equal. Each difference is a
/// `fixtures.mismatch` at its path under `at`, with `expected` and `actual` in `data`.
pub fn contains(expected: &Value, actual: &Value, at: &str) -> Problems {
    let mut out = Problems::new();
    walk(expected, actual, at, false, &mut out);
    out
}

/// Like [`contains`], but objects must have the same keys too.
pub fn equal(expected: &Value, actual: &Value, at: &str) -> Problems {
    let mut out = Problems::new();
    walk(expected, actual, at, true, &mut out);
    out
}

fn walk(expected: &Value, actual: &Value, at: &str, exact: bool, out: &mut Problems) {
    match (expected, actual) {
        (Value::Object(e), Value::Object(a)) => {
            for (k, ev) in e {
                let here = join_path(at, k);
                match a.get(k) {
                    Some(av) => walk(ev, av, &here, exact, out),
                    None => out.push(mismatch(&here, ev, &Value::Null, "is missing")),
                }
            }
            if exact {
                for (k, av) in a {
                    if !e.contains_key(k) {
                        out.push(mismatch(&join_path(at, k), &Value::Null, av, "is extra"));
                    }
                }
            }
        }
        (Value::Array(e), Value::Array(a)) => {
            if e.len() != a.len() {
                out.push(mismatch(
                    at,
                    expected,
                    actual,
                    &format!("has {} items, not {}", a.len(), e.len()),
                ));
                return;
            }
            for (i, (ev, av)) in e.iter().zip(a).enumerate() {
                walk(ev, av, &join_path(at, &i.to_string()), exact, out);
            }
        }
        (Value::Number(e), Value::Number(a)) if e.as_f64() == a.as_f64() => {}
        _ if expected == actual => {}
        _ => out.push(mismatch(at, expected, actual, "differs")),
    }
}

fn mismatch(at: &str, expected: &Value, actual: &Value, how: &str) -> Problem {
    let place = if at.is_empty() { "the value" } else { at };
    Problem::error(codes::fixtures::MISMATCH, format!("{place} {how}"))
        .at_path(at.to_owned())
        .with("expected", expected.clone())
        .with("actual", actual.clone())
}

/// Runs one tool fixture through `call`; empty when it answers as expected.
pub fn run_tool(
    fixture: &ToolFixture,
    call: impl FnOnce(&Env, &str, &Value) -> Result<Value, Problems>,
) -> Problems {
    let env = match fixture.env.env() {
        Ok(e) => e,
        Err(p) => return p,
    };
    let answer = call(&env, &fixture.tool, &fixture.input);
    let e = &fixture.expect;
    match (&e.output, &e.problems, answer) {
        (Some(_), Some(_), _) | (None, None, _) => Problems::one(
            Problem::error(
                codes::fixtures::PARSE,
                "expect holds exactly one of output and problems",
            )
            .at_path("expect"),
        ),
        (Some(want), None, Ok(got)) => {
            if e.exact {
                equal(want, &got, "output")
            } else {
                contains(want, &got, "output")
            }
        }
        (None, Some(want), Err(got)) => {
            let got: Vec<String> = got.codes().iter().map(|c| c.to_string()).collect();
            if got == *want {
                Problems::new()
            } else {
                Problems::one(mismatch("problems", &json!(want), &json!(got), "differ"))
            }
        }
        (Some(want), None, Err(got)) => Problems::one(
            mismatch("output", want, &Value::Null, "is missing: it refused").with(
                "problems",
                serde_json::to_value(&got).unwrap_or(Value::Null),
            ),
        ),
        (None, Some(want), Ok(got)) => Problems::one(mismatch(
            "problems",
            &json!(want),
            &got,
            "are missing: it answered",
        )),
    }
}

/// Runs one tool fixture through a [`Pure`] capability.
pub fn run_pure<P: Pure>(fixture: &ToolFixture) -> Problems {
    run_tool(fixture, P::call)
}

/// Replays a transcript on machine `M`, loaded from `start`. Stops at the first step that
/// differs (its problems are at `step.<i>`).
pub fn replay<M>(transcript: &Transcript) -> Problems
where
    M: Machine,
    M::Effect: Serialize,
    M::Outcome: DeserializeOwned,
    M::Receipt: Serialize,
{
    let env = match transcript.env.env() {
        Ok(e) => e,
        Err(p) => return p,
    };
    let machine = match M::load(transcript.start.clone()) {
        Ok(m) => m,
        Err(p) => return p.under("start"),
    };
    replay_run(Run::start(machine, RUN, &env), &env, &transcript.steps)
}

/// Replays a transcript's steps on a run resumed from `snapshot` (`snapshot.*` problems when it
/// does not resume). The first step's outcome is usually none: the machine asks again.
pub fn replay_from<M>(snapshot: Snapshot, transcript: &Transcript) -> Problems
where
    M: Machine,
    M::Effect: Serialize,
    M::Outcome: DeserializeOwned,
    M::Receipt: Serialize,
{
    let env = match transcript.env.env() {
        Ok(e) => e,
        Err(p) => return p,
    };
    match Run::<M>::resume(snapshot) {
        Ok(run) => replay_run(run, &env, &transcript.steps),
        Err(p) => p,
    }
}

/// Replays `steps` on `run`, from `env`.
pub fn replay_run<M>(mut run: Run<M>, env: &Env, steps: &[TranscriptStep]) -> Problems
where
    M: Machine,
    M::Effect: Serialize,
    M::Outcome: DeserializeOwned,
    M::Receipt: Serialize,
{
    let mut now = env.now_ms;
    let mut finished = false;
    for (i, s) in steps.iter().enumerate() {
        let at = format!("step.{i}");
        if finished {
            return Problems::one(
                Problem::error(codes::fixtures::MISMATCH, "the machine was already done")
                    .at_path(at),
            );
        }
        if let Some(t) = &s.at {
            match parse_at(t, now) {
                Ok(ms) => now = ms,
                Err(p) => return p.under(&format!("{at}.at")),
            }
        }
        let outcome = match &s.outcome {
            None => None,
            Some(v) => match serde_json::from_value::<M::Outcome>(v.clone()) {
                Ok(o) => Some(o),
                Err(e) => {
                    return Problems::one(
                        Problem::error(
                            codes::fixtures::PARSE,
                            format!("the outcome does not fit the machine: {e}"),
                        )
                        .at_path(format!("{at}.outcome")),
                    );
                }
            },
        };
        let step = run.step(&env.with_now(now), outcome);
        finished = matches!(step, Step::Done(_));
        let found = expect_step(&s.expect, step, &format!("{at}.expect"));
        if !found.is_empty() {
            return found;
        }
    }
    Problems::new()
}

/// A step as a fixture would write it: `{"do": [effects]}`, `{"wait": true}` or
/// `{"done": receipt}`.
pub fn step_value<E: Serialize, R: Serialize>(step: &Step<Keyed<E>, R>) -> Value {
    match step {
        Step::Do(es) => json!({"do": es
            .iter()
            .map(|k| serde_json::to_value(&k.effect).unwrap_or(Value::Null))
            .collect::<Vec<_>>()}),
        Step::Wait => json!({"wait": true}),
        Step::Done(r) => json!({"done": serde_json::to_value(r).unwrap_or(Value::Null)}),
    }
}

fn expect_step<E: Serialize, R: Serialize>(
    want: &StepExpect,
    got: Step<Keyed<E>, R>,
    at: &str,
) -> Problems {
    let actual = step_value(&got);
    let expected = match (&want.effects, want.wait, &want.done) {
        (Some(es), false, None) => json!({"do": es}),
        (None, true, None) => json!({"wait": true}),
        (None, false, Some(r)) => json!({"done": r}),
        _ => {
            return Problems::one(
                Problem::error(
                    codes::fixtures::PARSE,
                    "expect holds exactly one of do, wait and done",
                )
                .at_path(at.to_owned()),
            );
        }
    };
    let kind = |v: &Value| v.as_object().and_then(|o| o.keys().next().cloned());
    if kind(&expected) != kind(&actual) {
        return Problems::one(mismatch(at, &expected, &actual, "is another kind of step"));
    }
    contains(&expected, &actual, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subset_and_exact_matching() {
        let got = json!({"a": 1, "b": [1, {"c": 2, "d": 3}], "e": "x"});
        assert!(contains(&json!({"b": [1, {"c": 2}]}), &got, "").is_empty());
        assert!(contains(&json!({"a": 1.0}), &got, "").is_empty());
        let p = contains(&json!({"b": [1, {"c": 5}], "z": 0}), &got, "output");
        assert_eq!(p.len(), 2);
        assert_eq!(
            p.iter().map(|p| p.at.clone()).collect::<Vec<_>>(),
            [
                Some(pigeon_kit_problem::Location::Path("output.b.1.c".into())),
                Some(pigeon_kit_problem::Location::Path("output.z".into()))
            ]
        );
        assert_eq!(contains(&json!([1]), &json!([1, 2]), "").len(), 1);
        assert_eq!(
            equal(&json!({"a": 1}), &json!({"a": 1, "b": 2}), "").len(),
            1
        );
    }

    #[test]
    fn parses_by_extension_with_places() {
        let ok: ToolFixture =
            parse("a.toml", "tool = \"t\"\n[expect]\noutput = { n = 1 }\n").unwrap();
        assert_eq!(ok.tool, "t");
        let bad = parse::<ToolFixture>("a.toml", "tool = \"t\"\nnope = 1\n[expect]\n").unwrap_err();
        assert_eq!(bad.codes(), ["fixtures.parse"]);
        assert_eq!(
            bad.iter().next().unwrap().at,
            Some(pigeon_kit_problem::Location::file("a.toml", 2, 1))
        );
        assert!(parse::<ToolFixture>("a.json", "{\"tool\": \"t\", \"expect\": {}}").is_ok());
        assert_eq!(
            parse::<ToolFixture>("a.yaml", "").unwrap_err().codes(),
            ["fixtures.parse"]
        );
    }

    #[test]
    fn envs_default_to_the_test_env() {
        assert_eq!(FixtureEnv::default().env().unwrap(), Env::test());
        let e = FixtureEnv {
            now: Some("2026-12-04T10:00:00Z".into()),
            seed: Some("01".into()),
        }
        .env()
        .unwrap();
        assert_eq!(e.now_ms, Env::test().now_ms);
        assert_eq!(e.entropy[31], 1);
        let bad = FixtureEnv {
            now: Some("never".into()),
            seed: None,
        };
        assert!(bad.env().is_err());
    }
}
