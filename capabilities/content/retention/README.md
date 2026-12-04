# pigeon-content-retention

Deletes as tombstones on proven evidence, a separate purge after a grace, and restore.

Component `content.retention`, layer 2 (Part), depending on `content`, `content.archive` and
`content.manifest`. Ported from the platform's `ingest/archive_delete.rs`.

- **Evidence.** `part_rows(lines)`: the archive and member rows a host keeps of each manifest
  part (hashes, counts and decisions; never a path or a name). `judge_run(&RunFacts)`: a live
  run of this space that did not keep archives, finished `done`, every part projected.
  `judge(&RunEvidence, &BlobFacts)`: a zip at its blob key, extracted completely by the run,
  every member held and still indexed, nested archives proven the same way, no other sighting,
  record or transform link keeping it. `evidence_digest` is the platform's, so its plans
  check here.
- **Delete** (write `delete`, effect `Delete`): `review` → `delete_change` → a subject observing
  each blob's evidence digest. Once approved, `tombstones(env, change, approval, fresh)` writes
  one open tombstone per blob, refusing (`content.retention.stale`) if a fresh review no
  longer matches. The bytes stay.
- **Purge** (write `purge`, effect `Purge`, destructive): `purge_change(tombstones, now)` only
  after each tombstone's grace (`content.not_yet`); once approved, the host removes the object
  and the index row, and `purged` closes the tombstones.
- **Restore** (write `restore`, effect `Update`): before a purge only; `restored`.
- Tools, with fixtures: `rows`, `review`, `delete`, `tombstones`, `purge`, `purged`, `restore`,
  `restored`.

The grace is 7 days by default, a day to a year (`content.retention.grace`).
