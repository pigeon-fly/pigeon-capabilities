Fixtures for `spaces` (placeholders only: spaces `home-a`, `tenant-a`, `tenant-b`, `tenant-c`,
`incumbent-a`; people `person-b`, `person-c`; zones `example*.test`).

- `layouts/*.json`: stored instance records as the platform keeps them today, in the flat layout
  (`*.flat.json`) and the reshaped one (`*.reshaped.json`); `home-a` in both.
- `migrated/*.toml`: what `migrate_all` writes for each, all of `layouts/` migrated together
  (`tests/records.rs`).
- `records/*.toml`: records of the new form written by hand.
- `tools/*.toml|json`: one tool call each (kit/fixtures).
