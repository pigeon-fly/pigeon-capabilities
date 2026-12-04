# pigeon-approvals-audit

Approval audit records: one record per decision and per run, as data the host stores.
Component `approvals.audit`, layer 2. From the platform's audit lines for approvals and
policy calls, now over any `Approval`.

- `records(before: Option<&Approval>, after: &Approval, now_ms) -> Vec<Record>`: what happened
  between what the host kept and what it keeps now, in order. A new approval is `proposed`
  (naming who must approve); each new decision is a `decision` (by passkey, by the policy, or
  under a grant with its reason); a denial, expiry or stale basis with no new decision is
  `ended` with its code; a run that newly finished is `run` (its key, how many ran, its
  codes). A claimed run that is still running records nothing yet.
- `call(&Request, &Decision, at_ms) -> Record`: a call the policy decided without an
  approval, as the old one-line audit entry.
- `Record { kind, at_ms, approval, digest, subjects, actor, by, party, approve, via, reason,
  rule, state, run, key, ran, verdict, codes, line }`; `line` is one sentence for people.
  No record holds a change's values, so sealed and sensitive fields never reach it.
- As a `Pure` capability (`Audit`): `records` and `call`, with fixtures for each kind of record.

## Deferred

- Storage, retention and search of records are the host's.
- Undo records (what reverses a run) wait for writes to declare their undo.
