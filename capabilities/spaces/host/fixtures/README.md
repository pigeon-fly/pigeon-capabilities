Fixtures for this crate: see kit/fixtures for the formats.

- `import/space.toml` and `import/host.toml`: a space selecting `buckets.import` inline, with
  no `[buckets] content` (its imports go into the data bucket: plan.md, B10) and a console
  (plan.md, B1); `src/tests.rs` loads and plans them, and adds a legacy `content` to some.
