# pigeon-kit

The kit as one dependency. Layer 0 (a facade: it adds nothing of its own).

Modules: `pigeon_kit::{version, env, problem, address, change, declare, options, console, wire,
machine, fixtures}`, each the crate `pigeon-kit-<name>` re-exported whole.

At the root: `Address`, `SpaceRef`, `Subject`, `Observed`, `Digest`, `Declaration`,
`ToolSpec`, `WriteSpec`, `tool`, `write`, `Placement`, `Placements`, `Offer`, `catalogue!`,
`Env`, `Day`, `Duration`, `Machine`, `Run`, `Step`, `Snapshot`, `SchemaRange`, `Common`,
`Reply`, `Pure`, `OptionSpec`, `Problem`, `Problems`, `Code`, `Location`, `Next`, `Severity`,
`codes`, `Version`, `Requirement`, `version!`.

## Deviations

- `testing` is not a module here: capabilities take `pigeon-kit-testing` as a dev-dependency,
  so a normal build never links the one kit crate that reads files.

## Deferred

- Nothing: new kit crates are added here as they come.
