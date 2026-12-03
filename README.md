# pigeon-capabilities

Pigeon's **pure capabilities**: code that only computes (parses, checks, renders, plans) and
never reads or writes anything itself. Each is a crate with its own version, changelog and
release tag, so the Pigeon platform, `pigeon-cli` and other consumers pin exactly the versions
they use, and the platform can carry two majors at once.

Capabilities are grouped by area and domain, such as `capabilities/data/email/providers/protonmail`
or `capabilities/data/bucket/import`. A job like an import is written once, as a machine that asks
its host (the CLI, the Data Worker) for I/O.

Status: **designed.** Capabilities move in from `pigeon-security/pigeon` one at a time. See
[docs/design.md](docs/design.md).

This repository is public: examples use `home-a`, `Person B` and `example.test`, never real
names.
