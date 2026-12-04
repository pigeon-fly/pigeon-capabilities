# pigeon-spaces-tenancy

Which account a space lives in (design.md, "A space's life"): a shared account's reservation
index, moving a space between accounts, the zone move that follows, and the home space's
rename. Ported from the platform's `instances/tenancy.rs`, `tenancy/moving.rs`,
`account_move.rs`, `zone_move.rs` and `rename.rs`.

Component `spaces.tenancy`, layer 2 (Part). Depends on `spaces` (the record) and `spaces.plan`
(`Ledger`).

- `index`: `Index { account_id, revision, members, claims, departed, arriving }`, its claims
  of `Resource { kind, id }` (`worker`, `bucket`, `domain`, `zone`, `secret`, `secret_prefix`).
  `overlaps` (a hostname or zone inside a zone, a secret inside a namespace), `covers`,
  `resources(record)`; `admit(record, revision)` refuses every overlap with another space's
  claim (`spaces.tenancy.claimed`), a revision the plan did not read (`.stale`) and a record
  naming another account (`.account`); `release`; `release_moved` / `admit_moved`, the two
  halves of a move: the source keeps the departed space's claims until cleanup, the
  destination adopts exactly the staged Worker and bucket and its zones arrive.
- `moving`: `move_problem(record)` (only a linked space with one site, lending and borrowing
  nothing, no capability in a Worker of its own; never the home space), `moved_record`,
  `seeded_ledger`, `fates(record, ledger)` (a later step for every source resource, or
  `.fate`), `transition(pinned, record, ledger, source, destination, stage, today)` checking
  every pin, and `subject`: the write `move` (update), its basis the record, both indexes'
  revisions and the stage.
- `zone`: `DnsRecord` (`from_api`), `portable`, `dns_actions`, `idempotent_create`,
  `insert_batches` (at most `MAX_PARAMS` 90), `missing_rows`, `checklist(ZoneState)`, and
  `recreate_subject`: the write `zone_recreate` (create), refused when a name is held
  differently or nothing is missing (`.dns`).
- `rename`: `Tombstone`, `Stored`, `Seen`, `Step`, `renamed`, `plan(seen, from, to)`
  (resumable: a second run finds nothing to do), `alias_of(aliases, id)` over aliases the host
  gives, and `subject`: the write `rename_home` (create, update, overwrite, revoke), refused
  when blocked or done (`.rename`).
- Tools, with fixtures: `resources`, `admit`, `release`, `move_check`, `zone_dns`,
  `zone_checklist`, `copy_sql`, `copy_verify`, `rename_plan`; the writes `move`,
  `zone_recreate`, `rename_home`. None is delegable.

## Deferred

- Adopting an existing account from read-only evidence (the platform's incumbent review and
  conversion) and the per-tenant secret, queue, database and Container claims wait for the
  capabilities that make those resources.
- The data store copy itself (reading and writing buckets and databases), the source cleanup
  after a move, and every provider call are the host's.
