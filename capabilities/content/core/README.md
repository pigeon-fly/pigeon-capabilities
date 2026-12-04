# pigeon-content

What pigeon keeps, whatever it came from: blob addresses, sightings, dedupe decisions and
tombstones.

Component `content`, layer 1 (Core).

- `blob_key(sha256)`, `blob_sha256(key)`, `quarantine_key(run, sha256)`: one blob per SHA-256
  at `blobs/sha256/<2>/<2>/<64>`.
- `sniff(head) -> (mime, Kind)` by bytes, `normalise(path)`; `Metrics { size, sha256, blake3?,
  mime, kind }`.
- `decide(&Metrics, &Lookup, dry_run) -> Decision { verdict, reason }`: the platform's five
  rules (decision 13.1); `Verdict::held()`.
- `sighting_id(&Source, chain)`; `unchanged(&Known, etag, size)` (the ETag rule of
  `unchanged.rs`).
- `Tombstone { sha256, reason, approval, evidence, at_ms, purge_after_ms, state }`: a delete
  hides a blob and keeps its bytes (`restore` undoes it); `purgeable(now)` and `purged(now)`
  only after the grace (`content.not_yet`); `visible(sha, tombstones)`.
- Tools, with fixtures: `address`, `decide`, `unchanged`, `sighting`.

Ported from `pigeon_ingest::{blob_key, decide, unchanged, metrics}` and the tombstone half of
`archive_delete.rs`.

## Deferred

- SimHash fingerprints (`metrics::simhash`) hash shingles with BLAKE3, which is not among the
  workspace's dependencies; the hint is left to the host for now.
- The D1 tables and SQL of `datastore.rs` and `index.rs` stay in the host (the Data Worker).
