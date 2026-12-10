# pigeon-content

What pigeon keeps, whatever it came from: blob addresses, sightings, dedupe decisions and
tombstones.

Component `content`, layer 1 (Core).

- `blob_key(sha256)`, `blob_sha256(key)`, `quarantine_key(run, sha256)`: one blob per SHA-256
  at `blobs/sha256/<2>/<2>/<64>`.
- `sniff(head) -> (mime, Kind)` by bytes, `normalise(path)`; `Metrics { size, sha256, blake3?,
  mime, kind }`.
- `decide(&Metrics, &Lookup, dry_run) -> Decision { verdict, reason }`: five rules (an object
  at the key with no SHA-256 is a `conflict`, `unattested`); `Verdict::held()`.
- `sighting_id(&Source, chain)`; `unchanged(&Known, etag, size)` (the ETag rule).
- `Tombstone { sha256, reason, approval, evidence, at_ms, purge_after_ms, state }`: a delete
  hides a blob and keeps its bytes (`restore` undoes it); `purgeable(now)` and `purged(now)`
  only after the grace (`content.not_yet`); `visible(sha, tombstones)`.
- Tools, with fixtures: `address`, `decide`, `unchanged`, `sighting`.


## Deferred

- SimHash fingerprints (`metrics::simhash`) hash shingles with BLAKE3, which is not among the
  workspace's dependencies; the hint is left to the host for now.
- The D1 tables and SQL of the content index stay in the host.
