# pigeon-kit-console

A capability's console schema: its `console.toml` (design.md, "The console"). Layer 0.

- `ConsoleSchema { panels: Vec<Panel>, secrets: Vec<SecretSlot> }` (`[[panel]]`, `[[secret]]`).
- `Panel { area, title, description, propose, blocks }` (`[[panel.block]]`).
- `Block::{Stat, Table, List, Status, KeyValue, Diff, Chart, Timeline}` (`type = "…"`), each
  bound to a `Source { tool, args }` naming one of the capability's read tools by full name
  (`email.backfill.runs`). `Column { field, label, format }`, `Format` (`text`, `count`, `bytes`,
  `duration`, `time`, `date`, `ago`, `state`, `money`, `percent`, `code`, `link`, `bool`),
  `ChartKind`.
- `SecretSlot { name, label, hint, state }`: the value never comes back; `state` is a read.
- `AREAS` (and `find_area`): `overview`, `approvals`, one per domain, `settings`, `timeline`.
- `parse(file, text) -> Result<ConsoleSchema, Problems>` (`console.parse` at the line).
- `check(&ConsoleSchema, &Declaration) -> Problems`: `console.area`, `console.source`,
  `console.not_read`, `console.block`, `console.secret`, each at its dotted path.
- `sources(&schema)`: the read tools a schema references; the console's read list.
- `check_fields(&schema, samples)`: every field a block reads is in its tool's sample answer.

Fixtures: `fixtures/good.toml` (every block type) and `fixtures/bad.toml` (each refusal).

## Deviations

- Area ids are new (`email`, `buckets`, …: one per domain, plus `overview`, `approvals`,
  `settings`, `timeline`), not the platform's console areas; they are listed here, stable once
  shipped.

## Deferred

- Running `check_fields` against each read tool's fixture outputs in `xtask check` (with the
  first capability that ships a `console.toml`, P4).
- The approvals cards schema (P1) and the renderer (`site`'s console variant, P4).
