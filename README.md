# pigeon-capabilities

Pigeon's **pure capabilities**: code that only computes (parses, checks, renders, plans) and
never reads or writes anything itself. Each is a crate with its own version, changelog and
release tag, so the Pigeon platform, `pigeon-cli` and other consumers pin exactly the versions
they use, and the platform can carry two majors at once.

Capabilities are grouped by domain and role, such as `capabilities/email/providers/protonmail`
or `capabilities/buckets/import`. A job like an import is written once, as a machine that asks
its host (the CLI, the Data Worker) for I/O.

Status: **P0 (foundations) done**: the workspace, the `kit` crates (`pigeon-kit` and
`kit/<name>`), `cargo xtask` and CI. The design is [docs/design.md](docs/design.md), what
moves from `pigeon-security/pigeon` is [docs/mapping.md](docs/mapping.md), and the order of
work is [docs/plan.md](docs/plan.md): ten build phases, then one stand-up. Next: P1.

`cargo xtask new capabilities/<domain>/<role>` makes a crate; `cargo xtask check` holds every
crate to the rules (see [xtask/README.md](xtask/README.md)).

This repository is public: examples use `home-a`, `Person B` and `example.test`, never real
names.
