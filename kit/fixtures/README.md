# pigeon-kit-fixtures

Fixtures as data (design.md, "Fixtures are transcripts"). Pure: text in, `Problems` out; the
files are read by `pigeon-kit-testing`. Layer 0.

- `ToolFixture { summary, env: FixtureEnv, tool, input, expect: Expect { output, problems,
  exact } }`: one tool call and its answer (an output matched as a subset, or `exact`; or the
  problem codes, in order).
- `Transcript { summary, env, start, steps }` (`[[step]]` in TOML) of `TranscriptStep { at,
  outcome, expect: StepExpect { do, wait, done } }`: a machine run, outcome by outcome. `at`
  moves time (`"+16m"`, or RFC 3339).
- `FixtureEnv { now, seed }` → `env()`; each defaults to `Env::test()`'s.
- `parse::<T>(file, text)`: `.toml`, `.json` or `.snap`; `fixtures.parse` at the file, line and
  column.
- `contains(expected, actual, at)` (subset) and `equal`: each difference is a
  `fixtures.mismatch` at its path, with `expected` and `actual` in `data`.
- `run_tool(&fixture, call)`, `run_pure::<P: Pure>(&fixture)`.
- `replay::<M>(&transcript)` (from `start` via `Machine::load`), `replay_from::<M>(snapshot,
  &transcript)` (a resumed run), `replay_run(run, &env, steps)`; they stop at the first step
  that differs. `step_value` writes a step as a fixture would. Runs are named `RUN`
  (`fixture`).

`fixtures/tools/` and `fixtures/runs/` hold examples of both formats; `tests/run.rs` runs them.

## Deviations

- Effects are compared as their JSON, without their keys (`Run` tests the keys).
- The plan names `fixtures` and `testing`; the formats and runners are here, pure, so a host
  can run fixtures too (a Worker over bundled files), and `testing` only adds files and macros.

## Deferred

- Recording a transcript from a live run (with `xtask record`, P5 with `email.backfill`).
- Byte fixtures (`input.eml` and `output.json` pairs) as a format: each parser crate's own tests
  read them until a second one needs the same (P2).
