Fixtures for `spaces.plan` (placeholders only: spaces `home-a`, `tenant-a`, `tenant-b`; zones
`example*.test`; account ids `0000…0001`, `0000…0002`).

- `tools/*.toml`: one tool call each (kit/fixtures): a new space, a space in step, conflicts and
  a blocked zone, a lender's wildcard, a borrower's protected origin, a borrowed name used beyond
  its lease, the home space with and without the platform's rules; `apply` when nothing
  changes, when a step stops it, and the console turned off (two subjects); `check`,
  `observe`, `ledger`.
- Mail: a landing-page space with `hello@` forwarded (listed) and the catch-all, against an
  account with its site and no Email Routing (`plan-mail`: exactly the mail steps;
  `apply-mail`: one delegable subject); mail set up by hand and adopted; mail in step; a
  foreign MX, a different SPF and another's rule (stops); mail turned off (`apply-mail-off`:
  removals, the person's); options that do not hold; `observe-mail`.
- Adopting: a cutover with the old instance's Worker, bucket and two custom domains live and
  this ledger empty (`plan-cutover`, `apply-cutover`), one where a domain and the bucket
  differ (`plan-cutover-differs`), and `ledger-adopt`.
