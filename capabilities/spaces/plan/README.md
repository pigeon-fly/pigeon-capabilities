# pigeon-spaces-plan

Set a space up and keep it in step: from its record and resolved catalogue, the steps in its
account, diffed against what the account holds (design.md, "A space's life", "The space serves
it", "Zones", "How a lent name is served"). Ported from the platform's `instances/plan.rs`.

Component `spaces.plan`, layer 2 (Part). Depends on `spaces` (the record), `spaces.catalogue`
(`Resolved`), `spaces.names` (`lender_plan`, `borrower_plan`, `check_change`, `check_borrower`),
`web.routes` (the table, compiled), `web.console` (`plan_inputs`) and `identity.passkeys`.

- `table(record, borrowed, resolved) -> Table`: the space's route table from its record: own
  zones, borrowed names (whole, unexpired leases), enabled routes, private paths, lends, and
  the console's mount from the resolved `web.console` options (none: headless).
- `plan(&Inputs, today) -> Plan`: `Inputs { record, resolved, peers, account, ledger, rules,
  scripted, lender_cookies }`. Steps: each own zone in the account and live; a bucket per
  site; the one Worker, uploaded with the compiled route table, the lease table, the console's
  bundle and the inline capabilities (its `module` digest kept in the ledger); a Worker per
  capability placed in its own; workers.dev for a borrower's protected origin or a preview; a
  custom domain per host an own zone serves; a lending zone's wildcard `AAAA 100::` record and
  `*.zone/*` route; the console's OAuth client and passkey relying party. Each is `ok`, a
  change, a `conflict` (pigeon's name, not in the ledger: never touched, the plan stops),
  `blocked` (a zone not in the account or not live, no account linked) or `keep`. What the
  ledger holds and the record no longer wants (a custom domain, a wildcard, a console's client
  or relying party) is removed; Workers and buckets stay until `spaces.retire`. The home space
  needs the platform's `rules`: its own Workers and hosts are kept, and it uploads no Worker.
  Problems with the record refuse the plan: its table (`web.routes.*`), the console's mount
  (`console.*`), a borrowed name used beyond its lease (`spaces.names.limit`), a name lent
  onward or moved (`spaces.names.onward`, `.transfer`).
- `Step::effects` (create, update, delete, revoke), `Step::observes` (the observation keys its
  basis names: `worker:`, `workers_dev:`, `bucket:`, `domain:`, `dns:`, `route:`, `client:`,
  `party:`, `zone:`), `Step::line`; `Account::state` / `observe` answer the keys from what the
  host reads; `Ledger::after(step)` is the ledger once a step is done.
- `subjects(plan, record, account)`: the `apply` write, declared `computed` with each step
  listing its effects, as at most two subjects: what only makes or updates (delegable within
  the `space` and `kinds` a grant bounds), and what removes or revokes (destructive: the
  person's, by the floor). Each observes the record's digest and exactly what its steps touch.
  A plan a step stops is refused (`spaces.plan.stopped`).
- `check(current, next, peers, resolved, today)`: what a plan would refuse in a record edit,
  before it is proposed.
- Tools, with fixtures: `plan`, `table`, `check`, `observe`, `ledger`; the write `apply`.
  `tests/delegated.rs` runs the floor on both subjects.

## Deferred

- The data store, mail and DNS review before mail (a live MX that is not Cloudflare's stops the
  plan; an old provider's records listed as stale) wait for the `email` and `content`
  capabilities and their steps.
- Visitor sign-in relying parties for private paths are `site_passkeys`' at run time; the plan
  makes only the console's.
- `web.routes` refuses a table whose only zones are borrowed (no own primary zone), so a space
  with no zone of its own cannot serve a borrowed name yet; the fixtures give the borrower an
  unrouted zone of its own. That rule belongs to `web.routes`.
- Uploading the Worker, the tables' bytes, the origin key and every API call are the host's.
