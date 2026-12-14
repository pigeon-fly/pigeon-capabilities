Fixtures for this crate: see kit/fixtures for the formats.

- `hydrate/space.toml` and `hydrate/host.toml`: a space selecting `buckets.hydrate` inline, with
  no `[buckets] content` (its runs write into the data bucket: plan.md, B10) and a console
  (plan.md, B1); `src/tests.rs` loads and plans them, and adds a legacy `content` to some.
- `home-a/space.toml` and `home-a/host.toml`: a space that owns its zone and lends its names,
  its console on the zone's apex beside its site (`console_name`, `console_path = "/_pigeon/"`),
  the site loading one outside script (`console_host_scripts` and the `csp`), and its own
  lease's name moved to the apex (`[[moved]]`); `src/tests.rs` loads, plans and varies them for
  each refusal.
