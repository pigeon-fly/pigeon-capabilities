Fixtures for `spaces.retire` (placeholders only: spaces `home-a`, `tenant-a`, `incumbent-a`;
zones `example*.test`; account ids `0000…0001`, `0000…0002`; buckets `example-b-site`,
`example-backup-bucket`, `example-source-bucket`).

- `tools/*.toml`: one tool call each (kit/fixtures): the full ordered plan; a kept bucket, a
  kept link, a shared account; the home space, a ledger with no account; the `retire` subject
  and its refusals (home, a bucket with data and no fate, a dependent); `after`.
- `runs/*.toml`: the journal: retired in order, failed then retried, stopped part way, resumed.
