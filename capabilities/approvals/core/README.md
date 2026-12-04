# pigeon-approvals

Approvals: one subject, one digest, approver sets, and the executor's pure part (design.md,
"Approvals: one subject, one executor"). Component `approvals`, layer 1 (Core). Ported from the
platform's `pigeon_core::approval`; the tool-call gate, space drafts, linked plans, cards and
landings become one record over a bundle of `kit::change::Subject`s.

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
  order; a failure stops the bundle).
- `sensitive`: declared sensitive paths (never by name); `seal` (each value replaced by its
  digest before the approval's digest is taken, so no approval keeps a secret),
  `seal_matches` (the host checks what it keeps), `hide` (for cards and audit).
- `flow::Flow`: the whole life as a `Machine`: effects `current`, `save`, `refused`, `run`,
  `propose` (a run's follow-up); outcomes `current`, `done`, `decided`, `tick`, `ran`,
  `failed`. Resumed, it asks again for what it had asked.
- `machine`: `Common::Approve(subject)` from a waiting machine becomes a `Proposal`
  (`proposal_for`), and its end the machine's `Reply` (`answer`).
- As a `Pure` capability (`Approvals`): `plan`, `propose`, `decide`, `claim`.

Fixtures: `fixtures/tools` (each old kind as a subject: tool call, draft, plan, card, landing;
refusals: wrong approver, a delegate in the person's slot, wrong digest, expired, another
digest schema, replay, pending, stale, a changed change schema, a stricter policy) and
`fixtures/runs` (flows: a call approved and run, allowed at once, denied by the policy and by
the person, a wrong approver then expiry, a wrong digest, a stale basis, a landing with two
approvers, a card bundle with a sealed secret and a failed second run, federation's two
owners, a stricter policy at run time, a follow-up proposal).

## Deferred

- The fixed floor and delegation's rules (P6): a delegate's approval arrives as
  `Via::Grant`, checked by `approvals.grants`; the floor will be checked in `decide` and again
  in `claim`.
- Checking a change against its write's `change_schema` (JSON Schema): the schema's digest is
  kept and checked, the change itself is not validated here yet.
- Undo records (P6).
