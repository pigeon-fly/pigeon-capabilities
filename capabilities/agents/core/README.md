# pigeon-agents

An AI agent run as a machine: its states and next action, the model turns it sends, how its
transcript is kept, cut and compacted, and the branch tools' checks and scripts.

Component `agents`, layer 1 (Core). Ported from the platform's AI agents crate: `run` (the
states, the transitions, `next(View) -> Action` once per alarm, and what to do when a turn's
model job fails: again, fall back, wait for the gateway, token capacity or the provider,
repair or strip thinking, or fail), `transcript` (request bodies for a turn and for the last
turn, results cut to size, compaction, thinking stripped or repaired, notes and events) and
`branches` (`branch_restack` and `branch_combine`: input checks, the ownership rule, the git
scripts the sandbox runs and how their output is read). `REFUSED` is `models`' own.

Tools (read): `next`, `transition`, `on_failure`, `request`, `compaction`, `compacted`,
`repair`, `results`, `notes`, `branch_restack`, `branch_combine`, `branch_outcome`.
Writes: `start` (Create, Spend), `stop` and `push` (Update), carried out by the host.

## Deferred

- `prompts` (the system prompts and the repository map), `tools` (the tool lists per role)
  and `probe`: they hold the platform's own text and lists; the host gives the system prompt,
  the tools and the repository map to `request`.
- `handoff`: it reads `agents.budget`'s types, and a core may not depend on a part; it belongs
  in `agents.budget` or a new part.
- `Role` is also defined in `agents.budget`; that crate could use this one's once it depends
  on `agents`.
- The run's object, its sandbox, the gateway and the Worker stay in the host.
