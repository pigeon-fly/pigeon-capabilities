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
- Delegation: a delegate's decision keeps its `grant`, its reason and `held_until_ms`
  ("… for you, under grant grant-1: …; held until …, it may be stopped"); a refusal during
  the hold is `stopped`; an approval refused at run time because its grant was revoked or
  expired is `ended` with the grant; a delegated run says "decided for you under grant …"
  and how many ways back (`undo`) it recorded; an undo proposal names what it `undoes`.
  `revoked(grant, delegate, by, passkey, at_ms)` records revoking a grant (signed in is
  enough).
- `Record { kind, at_ms, approval, digest, subjects, actor, by, party, approve, via, reason,
  rule, state, run, key, ran, verdict, codes, grant, held_until_ms, undo, undoes, line }`;
  `line` is one sentence for people. A host keeps its own records with `Record::new`; kind
  `proposer_key` is one of a proposer key an approver on another platform issued (`approve`
  true) or revoked (`approve` false).
  No record holds a change's values, so sealed and sensitive fields never reach it.
- As a `Pure` capability (`Audit`): `records`, `revoked` and `call`, with fixtures for each
  kind of record.

## Deferred

- Storage, retention and search of records are the host's.
