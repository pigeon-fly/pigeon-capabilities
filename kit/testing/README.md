# pigeon-kit-testing

Runs a crate's fixture files in its tests. A dev-dependency only: it is the one kit crate that
reads files (`#![allow(clippy::disallowed_methods)]` at its root, documented). Layer 0.

- `check_tools!(Capability, "fixtures/tools")`: every `*.toml` / `*.json` tool fixture through a
  `Pure` capability.
- `check_transcripts!(Machine, "fixtures/runs")`: every transcript, from its `start`.
- `check_snapshots!(Machine, "fixtures/snapshots")`: every `<version>/<name>.snap` resumes; a
  `<name>.toml` or `.json` transcript beside it is run to its end from there. None recorded is
  fine.
- The functions behind them: `check_tools::<P>(dir)`, `check_transcripts::<M>(dir)`,
  `check_snapshots::<M>(dir)` (each `-> Problems`, every problem's message prefixed with its
  file and `data.fixture` set), `read_dir(dir, exts)`, `assert_clean(what, problems)`.

Folders are relative to the calling crate (`CARGO_MANIFEST_DIR`). A tool or transcript folder
with no fixtures is a problem (a mistyped path would otherwise pass).

## Deviations

- It is not re-exported by the `pigeon-kit` facade: a capability takes it as a
  dev-dependency, so a normal build never links file reading.

## Deferred

- Recording `.snap` fixtures at release (`xtask release`, at the stand-up).
- Running only the fixtures a change affects (CI, P1).
