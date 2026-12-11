# pigeon-approvals

Approvals: one subject, one digest, approver sets, and the executor's pure part (design.md,
"Approvals: one subject, one executor"). Component `approvals`, layer 1 (Core). Tool calls,
space drafts, linked plans, cards and landings are one record over a bundle of
`kit::change::Subject`s.

- `record`: `Approval` (id, sealed `Bundle`, its `Digest`, each write's change-schema digest,
  `ApproverSet`, proposer, `State` = proposed, approved, denied, expired, stale, executed,
  decisions, the one `RunRecord`, how it `Ended`). `Approval::new(env, Proposal, set, rule,
  schemas)` (no approvers: approved by the policy at once), `decide(approver, approve,
  digest, reason, now)` (one slot per approver, only for this digest; the owner also fills
  their delegate's slot), `expire` (past its time, or a digest of another schema), `open`,
  `purpose()` (the passkey challenge's binding), `admit` (at most 5 waiting per proposer,
  1 to 64 subjects). `Lifetime`: call 10 min, plan 30 min, draft or card 7 days; 10 min to run
  once approved. `Approver { id, holds, via: passkey | policy | grant }` (as the host verified
  them).
- `executor`: `Current` (the policy's text, the writes the host carries, what it observes now),
  `plan` (writes carried, basis still so, the policy's decision), `claim` (open, each write's
  change schema unchanged, `Policy::check_again` with the parties that approved, the basis
  again: "the space changed since you approved"; then executed, with its run started, before
  anything runs) answering an `Order` per subject with its idempotency key
  `<id>/<digest hex 16>/<index>`, `check` (the same, read only), `finish` (each answer, in
  order; a failure stops the bundle). For a space with no page (headless, plan.md F0),
  `plan_through`, `file_through`, `claim_through` and `check_through` take the host's
  `pigeon_policy::StandIn`: the set names its approver; claimed, their slot is the person's.
- `floor`: the fixed floor, as code: `Bar { index, why: destructive | sensitive | trust |
  parties | expose | policy, effect, rule, message }`; `subject_bars`, `bars` (with the
  policy's `[[floor]]`), `refuse(id, bars, waives)` (`approval.floor` for each bar a grant
  does not lift: only an `expose` the grant names), `effects_of` (a `computed` write's
  subject by the effects its change lists for its steps; an undeclared one is
  `approvals.effects`), `is_trust` (a `trust` write, or `policy`, `approvals`, `identity`,
  `spaces.federation`, `spaces.names`, `spaces.share`/`lease`/`accept`, or a landing touching
  `.pigeon/**`, `.claude/settings.json`, `ci/**`, `rust-toolchain.toml`), `NEVER` (in words,
  for a grant's card).
- Delegation in the record: `executor::file` (plan, seal, and the floor worked out, kept as
  `Approval::floor`); `decide` refuses a delegate (`Via::Grant`) without a reason
  (`approvals.reason`), without the floor worked out, for more than the person alone, or past
  a bar its `Approver::waives` does not lift; a delegate's approval is held
  (`held_until_ms`, `Approver::hold_ms` or `DEFAULT_HOLD_MS` = 15 min, 1 min to 1 day) and
  may be stopped until then (`Approval::stop`, a refusal; `Via::Session` may refuse or stop,
  never approve). `claim` refuses a held approval (`approvals.held`, not ended), then checks
  each grant again (`Current::grants`: `GrantNow { id, expires_ms, revoked_ms }`:
  `approval.revoked`, `approval.grant` expired or unknown) and the floor again with each
  decision's `waives`.
- `undo`: `finish` records `RunRecord::undo` (`Undo { index, subject, note }`) from a
  write's answer's `undo` subject (and, for a delegated run, notes the subjects with no way
  back); `way(a, now)` (stop while held, propose once it ran, nothing), `proposal(a, by,
  reason)` (the reversing subjects, last first, `after` the approval: an ordinary proposal).
- `sensitive`: declared sensitive paths (never by name); `seal` (each value replaced by its
  digest before the approval's digest is taken, so no approval keeps a secret),
  `seal_matches` (the host checks what it keeps), `hide` (for cards and audit).
- `flow::Flow`: the whole life as a `Machine`: effects `current`, `save`, `refused`, `run`,
  `propose` (a run's follow-up); outcomes `current`, `done`, `decided`, `tick`, `ran`,
  `failed`. Resumed, it asks again for what it had asked.
- `machine`: `Common::Approve(subject)` from a waiting machine becomes a `Proposal`
  (`proposal_for`), and its end the machine's `Reply` (`answer`); a delegate may answer it
  under a grant, and `waiting(a, now)` says what it waits for (approvers, a hold, the
  executor's check).
- As a `Pure` capability (`Approvals`): `plan`, `propose`, `decide`, `floor`, `stop`, `undo`,
  `claim`.

Fixtures: `fixtures/tools` (each old kind as a subject: tool call, draft, plan, card, landing;
refusals: wrong approver, a delegate in the person's slot, wrong digest, expired, another
digest schema, replay, pending, stale, a changed change schema, a stricter policy) and
`fixtures/runs` (flows: a call approved and run, allowed at once, denied by the policy and by
the person, a wrong approver then expiry, a wrong digest, a stale basis, a landing with two
approvers, a card bundle with a sealed secret and a failed second run, federation's two
owners, a stricter policy at run time, a follow-up proposal).

Delegation fixtures: `fixtures/tools` (`decide-delegate-*`: an unnamed and a named expose,
no floor, no reason; `decide-session-approve`; `claim-held`, `claim-delegated-*`: runs, the
floor again, revoked; `stop-*`, `undo-*`, `floor-plan-*`, `plan-undeclared-effect`) and
`fixtures/runs` (`delegated-held-then-runs`, `delegated-stopped-in-hold`,
`delegated-revoked-in-hold`, `delegated-grant-expired-in-hold`, `delegated-floor`).

## Deferred

- Checking a change against its write's `change_schema` (JSON Schema): the schema's digest is
  kept and checked, the change itself is not validated here yet.
- Computing a plan's steps is the planner's: a `computed` write's subjects carry the effects
  of the steps they list, and the host runs only those steps.
