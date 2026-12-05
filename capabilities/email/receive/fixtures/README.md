Fixtures for this crate: see kit/fixtures for the formats.

- `tools/`: `decide-*` (forward listed, catch-all store, reject unknown, forward all, loop,
  self-forward, unverified, large path, too large, not set up, another domain), `handover-*`
  (a lent name's mail handed over by its lender: `mail+tag@`, a folded loop header, another
  address, not set up), `store-*`
  (plain, attachment, malformed, duplicate delivery), `reparse-plan*`, `options-*` (the
  refusals), `status-*`, `addresses`, and the writes.
- `runs/`: the large path (`large-*`: main path, duplicate, publish failed, too large,
  reparse), with 256-byte chunks so a synthetic message spans several reads.

Every message is synthetic; addresses are on `example.test` and `example-b.test`.
