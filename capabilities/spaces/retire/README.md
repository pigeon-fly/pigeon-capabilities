# pigeon-spaces-retire

Retire a space: an ordered teardown of what pigeon made for it, and nothing else, its data kept
or exported first, each step journalled (design.md, "A space's life"). Ported from the
platform's `instances/retire.rs`.

Component `spaces.retire`, layer 2 (Part). Depends on `spaces` (the record), `spaces.names`
(leases, `finish`, the names ledger) and `spaces.plan` (`Account`, `Ledger`, the observation
keys).

- `plan(&Inputs, today) -> Plan`: `Inputs { record, others, account, ledger, objects, data,
  site_users, settings, linked, keep_link }`. Steps, in phase order: each lease the space lends
  ended and each name it borrows given back, the name kept aside `REUSE_DAYS`; federation with
  each peer revoked (its own `share`/`accept` rows and the peer's rows naming it); each bucket
  that holds data exported to where `data` says (`fate = "export"`) before anything stops
  serving; custom domains on pigeon's Worker detached, pigeon's routes and DNS removed; the
  workers.dev address turned off and the Worker deleted; the bucket emptied (once exported)
  and deleted; the console's OAuth client and relying party forgotten; site users removed;
  pigeon's settings forgotten; the link unlinked (or only forgotten when another space shares
  the account, or kept when asked); the record last. What pigeon did not make is kept; a
  bucket `fate = "keep"` stays with its data.
- Refusals: the home space (one blocked line; `spaces.retire.home` for the write); a space
  another depends on (its Worker serves it, or a site reads a bucket that would go); a bucket
  that holds data with no fate; a ledger that lists account things with no account to read.
  Each is a blocked line, and the write refuses with `spaces.retire.blocked`.
- `subject(plan, inputs)`: the one subject of `retire` (create, delete, purge, revoke; not
  computed, no delegable fields: never delegated). Its change lists each step with its effects
  and every line; its basis is the record's digest and the state of what each step touches
  (`worker:`, `bucket:`, `objects:`, `domain:`, `record:<peer>`, …).
- `Journal`: the approved run as a machine (effects `apply`, `stuck`). It asks for each step in
  order, naming the account for steps in it; a failure tells the person and waits for `retry`
  or `stop`; its snapshot resumes at the step it was on. It refuses a journal that is not
  approved or does not end with the space's record.
- `after(record, others, names, steps, today)`: the other spaces' records and the lenders' names
  ledgers once the lease and federation steps run (`spaces.names::finish`).
- Tools, with fixtures: `plan`, `after`; the write `retire`. Transcripts in `fixtures/runs`;
  `tests/never_delegated.rs` runs the floor on the subject.

## Deferred

- Mail, the data store and the publishing queue have no steps yet: they wait for the `email`
  and `content` capabilities. Settings are forgotten by the keys the host lists.
- The export itself (copying objects, verifying counts) is the host's or `transfer`'s; the plan
  only orders it before the bucket is emptied.
- Every API call, and making each step idempotent so a resumed step finds its work done, are
  the host's.
