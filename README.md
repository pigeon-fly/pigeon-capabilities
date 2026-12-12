# pigeon-capabilities

Pigeon, as a standalone replacement for the old Pigeon platform (named in
[docs/lineage.md](docs/lineage.md)). It does not depend on the old platform, is not adopted by
it, and keeps no compatibility with it.

Two tiers live here:

- **Pure capabilities** (`kit/`, `capabilities/`): code that only computes (parses, checks,
  renders, plans) and never reads or writes anything itself. Each is a crate with its own
  version, changelog and release tag. They are grouped by domain and role, such as
  `capabilities/email/providers/protonmail` or `capabilities/buckets/hydrate`. A job like an
  import is written once, as a machine that asks its host for I/O.
- **The runtime** (`runtime/`): the code that does I/O. One Worker and one command line,
  `pigeon`, released together and pinned by version and digest (see
  [runtime/README.md](runtime/README.md)).

The hosts are the runtime and the spaces that pin it (pigeon-fly, windy-glue, damp-jazz). A
space's repository holds only data: its record (`.pigeon/space.toml`), its host settings
(`.pigeon/host.toml`, which names the runtime's version) and its content.

The design is [docs/design.md](docs/design.md), the order of work is
[docs/plan.md](docs/plan.md), and which old component each crate supersedes is
[docs/lineage.md](docs/lineage.md).

`cargo xtask new capabilities/<domain>/<role>` makes a crate; `cargo xtask check` holds every
crate to the rules (see [xtask/README.md](xtask/README.md)).

This repository is public: examples use `home-a`, `Person B` and `example.test`, never real
names.

Licensed under the [MIT licence](LICENSE).
