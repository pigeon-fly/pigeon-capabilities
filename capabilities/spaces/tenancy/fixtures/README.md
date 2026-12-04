Fixtures for `spaces.tenancy` (placeholders only: spaces `home-a`, `tenant-a`, `incumbent-a`;
zones `example*.test`; account ids `0000…0001`, `0000…0002`; addresses in `192.0.2.0/24`).

- `tools/*.toml`: one tool call each (kit/fixtures): `resources`; `admit` (joined, claimed,
  claimed by a departed space, stale, another account) and `release`; `move_check` and the
  `move` write (made, a stage mismatch, a resource with no fate, stale); `zone_dns`,
  `zone_checklist`, `copy_sql` (and a trigger refused), `copy_verify`, the `zone_recreate`
  write (and a conflict); `rename_plan` (fresh and resumed) and the `rename_home` write (made,
  not a zone, already done).
