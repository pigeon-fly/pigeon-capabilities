# The runtime

The code that does I/O for a space: one Worker and one command line for every space, so a
host's repository holds only data (`.pigeon/space.toml`, `.pigeon/host.toml`, its content).

A workspace of its own. The crates under `kit/` and `capabilities/` decide; the runtime
connects, stores and sends what they ask for, and runs their machines (`kit/machine`). It may
depend on `worker`, `reqwest` and an async runtime; nothing outside `runtime/` may depend on
it. `cargo xtask check`, run from the root, holds both rules and the crates' names
(`pigeon-runtime-<folder>`), READMEs and changelogs.

| Crate | What |
|---|---|
| `transport` | Cloudflare's API over `fetch` (in the Worker) or reqwest (the command line); buckets through bindings or the API; the clock and randomness that become `Env`. |
| `worker` | The Worker every space runs: serving, mail, the console, the executor and its cron, federation, and the importer that runs approved bucket imports. It reads the space's record and settings as data, never compiled in. Built and released once per version. |
| `cli` | `pigeon`: build, plan, propose, bootstrap, apply, for any space's repository. |

See docs/design.md, "The runtime", and docs/plan.md, "H: hosts as data".
