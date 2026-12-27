# pigeon-kit-declare

What a capability is, in the shape `kit` defines (design.md, "Declarations, the catalogue and
spaces"). Layer 0.

Every capability crate exposes `pub fn declaration() -> Declaration` at its root and checks it
in its tests with `check` (or `check_at_path`).

- `Declaration { name, summary, version, kind, serves, depends, options, tools, writes,
  problems, secrets, events, placement, machine, architecture, changelog }`, built with
  `Declaration::new(name, summary, version!())` and `.depends(name, "^1")`, `.option(..)`,
  `.tool(..)`, `.write(..)`, `.problem(..)`, `.secret(..)`, `.event(..)`, `.placement(..)`,
  `.machine(..)`, `.serves(..)`, `.architecture(..)`, `.changelog(..)`. Lookups: `find_tool`,
  `find_write`, `find_full_tool("email.import.runs")`, `served`.
- `tool(name)` → `ToolSpec { name, description, input_schema, access, shareable, callerless }`
  with `.read()`, `.write()`, `.approve()`, `.shareable()`, `.callerless()`, `.describe(..)`,
  `.input(schema)`. `Access::{Read, Write, Approve}`.
- `write(name)` → `WriteSpec { name, summary, change_schema, effects, sensitive, delegable,
  approvers, trust, computed }` with `.effects(&[Effect::Create])`, `.sensitive(&[..])`,
  `.delegable(&[..])`, `.approvers(..)`, `.change(schema)`, `.trust()` (it changes who may do
  what: policy, grants, identity, trust between spaces; never delegable) and `.computed()`
  (the effects are an upper bound; each subject's change lists its steps' effects, and the
  floor judges those); `destructive()` is derived from the effects, `delegable_at_all()`.
  `Effect::{Create, Update, Overwrite, Delete, Purge, Revoke, Expose, Spend}` with
  `is_destructive`, `is_reversible`, `name`, `parse`, `ALL`; `Approvers::{Person,
  PersonAndDelegate, BothSpaces}`. Every write declares at least one effect, each once
  (`check`, and `xtask check` over the sources); a write no delegate ever approves declares no
  delegable fields.
- `code("email.import.x")` → `CodeSpec { code, summary, next }`, `.retry()`, `.next(NextKind)`.
- `secret(name)` → `SecretSpec`; `MachineSpec { effects, max_idle_ms }`; `Depend`.
- `Placement::{Inline, OwnWorker, Remote { worker, routes }}`; `Placements { allowed,
  home_only }` (`Placement::OwnWorker | Placement::Inline`, `.home_only()`).
- `Offer { entries: Vec<Offered> }`, `Offered { declaration, placements }`, `catalogue![krate =>
  placement, …]` (calls `krate::declaration()`), `Offer::check`, `find`, `with_remote`.
- `check(&Declaration) -> Problems` and `check_at_path(&Declaration, path)`.
- `names`: names from the path. `names_for_path(path) -> Names { path, domain, role, component,
  crate_name }`, `Role::{Kit, Facade, Core, Part, Provider, Template, Job}` with `layer()`,
  `Names::tag(version)`, `dependency_problem(from, to)` (the layer rule), `JOBS`, `DOMAIN_JOBS` (a job folder in
  one domain only: `buckets/dehydrate`, `media/transcode`).

## Deviations

- The design sketches `pub const DECLARATION: Declaration` with `&'static` slices. Declarations
  hold `String`s and `Vec`s here (they travel in manifests and are built from TOML), so a crate
  writes `pub fn declaration() -> Declaration`; `version!()` still ties the version to
  `Cargo.toml`.
- `Pure::tools()` is not separate: tools are the declaration's.
- Writes name a write tool of the same capability by its local name (`start`), not a full
  address; a write tool without a write, or a write without a tool, is a problem.
- Layer rule details chosen here: parts may use any domain's parts (cycles are `xtask graph`'s
  to refuse), providers of one domain may use each other, templates are used only by their own
  domain's jobs.

## Deferred

- `declare.toml` beside a crate for long help text (with the first capability that needs it).
- Checking the version against `CHANGELOG.toml` is `xtask check`'s; checking that every code in
  a crate's fixtures is declared, and that fixtures show no undeclared effect, come with the
  first capability crates.
