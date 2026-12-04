# pigeon-ci-buildkite

Buildkite as a CI connector: its setup planned against what is there, and the iOS pipelines.

Component `ci.buildkite`, layer 2 (Provider). Ported from the platform's `buildkite_setup`
(`setup`: the cluster, hosted queues, pipeline, webhook and MCP portal server wanted, compared
with what Buildkite shows and pigeon recorded; nothing not pigeon's is adopted, changed or
deleted) and its iOS pipelines (`ios`: steps, checks, YAML and a shape check).

Tools: `setup_plan`, `ios_pipelines` (read); `setup_apply` (write, effects `Create` and
`Update`).

## Deferred

- The Buildkite API calls, the webhook's signature check and the connector's dispatch
  (`ci/src/buildkite.rs`): the host's I/O.
