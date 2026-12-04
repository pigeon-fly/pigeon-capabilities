# pigeon-ci

CI jobs: a repository's job file, runner classes, routing to connectors and a job's states.

Component `ci`, layer 1 (Core). Ported from the platform's CI crate: `config` (`.pigeon/ci.toml`
read and checked), `class` (runner classes and what an offer covers), `route` (ranking
connectors, the wait limit's fallback, retries staying on their connector) and `state` (a job's
states and what reports, deadlines and cancels do).

Tools: `config`, `route`, `job_next`, `submit_plan` (read); `submit` (write, effects `Create`
and `Spend`) and `cancel` (write, `Update`). A job is approved as a `ci.submit` subject.

## Deferred

- The gateway, scheduler, notes, notifications, output and job-token scope (`gateway.rs`,
  `scheduler.rs`, `notes.rs`, `notify.rs`, `output.rs`, `scope.rs`, `reuse.rs`) and the
  Containers connector: they are the host's I/O and queues.
