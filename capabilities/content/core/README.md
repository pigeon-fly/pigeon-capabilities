# pigeon-content

What pigeon keeps, whatever it came from: blob addresses, sightings, dedupe decisions and
tombstones.

Component `content`, layer 1 (Core).

- `blob_key(sha256)`, `blob_sha256(key)`, `quarantine_key(run, sha256)`: one blob per SHA-256
  at `blobs/sha256/<2>/<2>/<64>`.
- `sniff(head) -> (mime, Kind)` by bytes, `normalise(path)`; `Metrics { size, sha256, blake3?,
  simhash?, mime, kind }`.
- `Blake3` (incremental) and `blake3_hex`: BLAKE3's hash mode, pure, checked against the
  official test vectors; hosts compute it beside SHA-256.
- `simhash(text)`: 64 bits as 16 hex, from shingles of three words hashed with BLAKE3;
  `distance`, `near` (3 bits or fewer). A hint, never decisive.
- `decide(&Metrics, &Lookup, dry_run) -> Decision { verdict, reason }`: five rules (an object
  at the key with no SHA-256 is a `conflict`, `unattested`); `Verdict::held()`.
- `sighting_id(&Source, chain)`; `unchanged(&Known, etag, size)` (the ETag rule).
- `Tombstone { sha256, reason, approval, evidence, at_ms, purge_after_ms, state }`: a delete
  hides a blob and keeps its bytes (`restore` undoes it); `purgeable(now)` and `purged(now)`
  only after the grace (`content.not_yet`); `visible(sha, tombstones)`.
- Tools, with fixtures: `address`, `decide`, `unchanged`, `sighting`, `fingerprint`.


## Deferred

- The D1 tables and SQL of the content index stay in the host.
