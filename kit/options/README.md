# pigeon-kit-options

The settings engine (design.md, "Declarations"). Layer 0. The engine of the platform's console
options module, without its per-capability entries, drawers or record plumbing.

- `OptionSpec { name, label, hint, kind, optional, default, shown_if, sensitive }`, built with
  `OptionSpec::{bool, string, enumeration, choices, resolved, multi, bytes, count, duration,
  list, rows}` and `.default(..)`, `.min(..)`, `.max(..)`, `.pattern(..)`, `.optional()`,
  `.shown_if(..)`, `.sensitive()`, `.key(..)`, `.map()`, `.label(..)`, `.hint(..)`, `.mono()`.
- `Kind::{Bool, String, Enumeration, Multi, Bytes, Count, Duration, List, Rows}`, serialized
  flat with `"kind"`. Patterns are `regex-lite`, anchored.
- `validate(&[OptionSpec], &Value) -> Problems`: `options.unknown`, `.required`, `.type`,
  `.pattern`, `.too_long`, `.min`, `.max`, `.choice`, `.duplicate`, `.too_many`, each at the
  field's dotted path (`redirects.1.host`). Sensitive values never appear in messages.
- `resolve` (defaults filled, sizes and durations as whole numbers), `redact`, `check_specs`
  (`options.spec`), `parse_bytes`, `human_bytes`, `kib`/`mib`/`gib`, `at`, `is_set`, `rows_of`.

`fixtures/validate.json`: cases of specs, values and the codes expected.

## Deviations

- The platform's `Pattern` held a Rust function beside a JavaScript regex; here a pattern is
  one regular expression, data, checked by `regex-lite` (so a declaration can travel as JSON).
- `Placement`, `Modes`, connections, credentials and checks are not option kinds: placement is
  the declaration's (`kit::declare`), secrets are console slots (`kit::console`), and checks are
  read tools.

## Deferred

- Cross-field rules (the platform's `Options::rules`): a capability checks those in its own
  `Pure` tool for now; a declarative form can come with P2's `spaces/catalogue`.
