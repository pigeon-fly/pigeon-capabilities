# pigeon-capabilities

Pigeon's **pure capabilities**: code that only computes (parses, checks, renders, plans) and
never reads or writes anything itself. Each is a crate with its own version, changelog and
release tag, so the runtime (`runtime/`) and other consumers pin exactly the versions they use,
and a host can carry two majors at once.

Capabilities are grouped by domain and role, such as `capabilities/email/providers/protonmail`
or `capabilities/buckets/import`. A job like an import is written once, as a machine that asks
its host (the space Worker, `runtime/worker`, or the `pigeon` command line, `runtime/cli`) for
I/O.

Status: **all ten build phases (P0 to P9) done**: 75 crates, every one pure, with its
declaration and fixtures. The runtime hosts `site` and `email.receive`; the other machines, such
as `email.backfill`, have no host yet. The design is [docs/design.md](docs/design.md), what moves
from `pigeon-security/pigeon` is [docs/mapping.md](docs/mapping.md), and the order of work is
[docs/plan.md](docs/plan.md), whose "Built" section lists what each phase left for later.
Next: the first rollout, pigeon-fly (plan.md, "Rollout 1").

`cargo xtask new capabilities/<domain>/<role>` makes a crate; `cargo xtask check` holds every
crate to the rules (see [xtask/README.md](xtask/README.md)).

This repository is public: examples use `home-a`, `Person B` and `example.test`, never real
names.

Licensed under the [MIT licence](LICENSE).
