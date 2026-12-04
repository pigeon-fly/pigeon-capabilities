# pigeon-approvals-cards

Approval cards: subjects in words, diffs of declared fields, declared sensitive fields hidden.
Component `approvals.cards`, layer 2. From the platform's `cards.rs` pure rules (title, steps,
state, view) and `cards/steps.rs` text, now over any `Approval`.

- `render(&Approval, &Current, before) -> Card { id, title, state, status, digest, proposer,
  reason, expires, approvers: [Slot { party, words, by }], destructive, subjects }`; one
  `SubjectCard { address, summary, does, destructive, fields, diff, basis }` per subject.
- `summary(&Subject, &WriteSpec)`: the write's summary with `{dotted.path}` filled from the
  change (a sensitive field as `‹hidden›`, an absent one as `?`); without a summary,
  `capability.tool in space`.
- `fields` (the change's leaves, a sensitive subtree as one hidden field), `diff(before,
  after, sensitive)` (added, changed, removed; a sensitive field only as "it changes"),
  `effect_words`.
- As a `Pure` capability (`Cards`): `render`, with fixtures for each old kind (a tool call, a
  draft with its diff, a plan's steps, a card bundle with a hidden key, a landing with one of
  two slots filled, federation's two owners) and a stale approval.

## Deferred

- The console's panel markup (P4, `web/console` and `site`'s console variant) reads `Card`.
- Card kinds' labels and "who may approve" by role (`cards.rs` `Kind`, `Who`): approver sets
  and membership roles (P2, `identity/membership`) replace them.
