# pigeon-spaces-names

Lent subdomains: generated names, two-party leases, reserved labels (design.md, "Names: lending
a subdomain to another space").

Component `spaces.names`, layer 2 (Part). Depends on `spaces` (the record's `[[lend]]` and
`[[borrow]]` rows) and `web.routes` (labels, reserved labels, `Use`, borrowed zones).

- **Words** (`words/first.txt`, `words/second.txt`, `words/refused.txt`): 211 first words and
  171 second words of three to five letters, no names of people, places or brands, nothing
  offensive, no `rn`/`vv`; common compounds (`short-bread`, `blue-moon`) refused.
  `Words::check` holds the lists to it.
- **Generation**: `generate(&Env, &Taken, &Words) -> Result<String, Problems>`: `first-second`
  from `Env::rng("spaces.names.generate")`, one seed one name, retried on a clash; a zone with
  half its two-word names taken, or 64 clashes, gets `first-first-second`.
- **Taken**: `Taken::of(zone, lender, ledger, extra, today)`: reserved labels (`web.routes`'
  and `reserved::RESERVED`), `extra` (the platform's own, in its zone), every first-level label
  the lender's routes, private paths and console use, names it lends, and names in its
  `Ledger` kept aside for `REUSE_DAYS` (180). `check(label, &taken)` says why not.
- **Leases**: `propose(env, lender, borrower, ledger, offer, extra, words)` answers one
  `<lender>:spaces.names:lease` subject (`Approvers::BothSpaces`, `peer` the borrower, basis
  both records' digests and the ledger's) carrying the lease and its card's words. `grant`
  writes the lender's `[[lend]]` and the borrower's `[[borrow]]` (a rename puts the old name
  aside). `propose_end(End | Release, …)` answers the lender's `end` or the borrower's
  `release` (one passkey); `finish` removes both rows and puts the name aside; `expired` lists
  leases past their `until`, which the host finishes without a new approval.
- **Refusals**: a lent name never moves to another space (`spaces.names.transfer`) nor is lent
  onward (`spaces.names.onward`): `check_change(current, next)` for record edits.
- **No enumeration**: `lookup` and `leases_for` answer only a lease's lender and borrower;
  anyone else, and any name never given, expired or returned, gets the same
  `spaces.names.unknown`. The lender's Worker answers an unknown or expired name, or a method
  the lease does not carry, as `NotFound`.
- **Plan inputs**: `lender_plan` (per lending zone a wildcard `AAAA 100::` proxied record and a
  `*.zone/*` route on the lender's Worker; the `LeaseTable`), `borrower_plan` (each borrowed
  name as a `web.routes::Zone` with `borrowed_for`, and its `Limits`), `check_borrower`.
  `LeaseTable::forward(host, method, path, now_ms)` is what the lender's Worker does;
  `plan::request_cookies` and `plan::set_cookie_passes` keep cookies apart.
- Tools, with fixtures: `generate`, `check`, `lookup`, `leases`, `lender_plan`,
  `borrower_plan`, `forward`, `check_change`; writes `lease`, `end`, `release`.

Decided here: forwarded traffic (question 19) and the words (question 20); see design.md.

## Deferred

- Mail on a lent name (`for = ["mail"]`) is refused until MX records and routing in the
  lender's zone exist.
- Leases across platforms stay refused (`spaces.names.peer`), even to a platform the home
  space trusts: a lent name would be served by another platform's Worker, which the
  forwarding here cannot reach. Revisit with open question 10 at the stand-up.
- Running the ledger, the expiry sweep and the Workers is the host's, at the stand-up.
