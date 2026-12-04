# pigeon-kit-change

One subject for every approval (design.md, "Approvals"). Layer 0.

- `Subject { to: Address, change: Value, basis: Vec<Observed> }`: `new`, `typed`, `observed`,
  `digest`, `change_as`, `stale(now)` (`approval.stale` with expected and observed).
- `Observed { what, digest }`: the digest is any stable text (a `Digest`, a commit id).
- `Bundle(Vec<Subject>)`: one digest over the list in order; `digests()` per subject.
- `canonical(&Value)` and `sorted` (ported from the platform's approval module): keys sorted at
  every depth, no whitespace. `encode`, `to_value` for typed values.
- `Digest`: SHA-256 over `"pigeon.digest.v<schema>\n<kind>\n" + canonical`, written
  `v1:<64 hex>`. `Digest::of(kind, &value)`, `of_typed`, `of_text`, `parse`, `schema`,
  `is_current`. `DIGEST_SCHEMA = 1`. Kinds in use: `subject`, `bundle`, `snapshot`.
- `propose(&[Subject]) -> Next` and `proposed(&Next)`, for `Next::Propose`.

`fixtures/digests.json` holds golden digests, computed independently; a change in encoding or
hashing fails them and needs a new `DIGEST_SCHEMA`.

## Deferred

- A write's own change schema version inside the subject (P1, with `approvals/core`).
- Leaving out `sensitive` fields before a digest or a card (P1, `approvals/cards`).
