Fixtures for this crate: see kit/fixtures for the formats.

- `hydrate/space.toml` and `hydrate/host.toml`: a space selecting `buckets.hydrate` inline, with
  no `[buckets] content` (its runs write into the data bucket: plan.md, B10) and a console
  (plan.md, B1); `src/tests.rs` loads and plans them, and adds a legacy `content` to some.
