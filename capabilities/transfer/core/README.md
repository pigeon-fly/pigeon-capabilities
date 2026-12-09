# pigeon-transfer

Moving bytes into a space: parts, frames, resumable hashing and integrity checks.

Component `transfer`, layer 1 (Core). Hosts move the bytes; this crate says how to cut them
and proves what arrived.

- `parts(size, part_bytes) -> Vec<Part>`: numbered parts (`PART_BYTES` 16 MiB, at most
  `MAX_PARTS` 10,000, a part a whole number of 64-byte blocks); `part_bytes(size, part, n)`;
  `Range::header()` for an HTTP range read.
- `frames(bytes) -> Vec<Frame>`: a small body as hashed 1 MiB staged frames (`email.backfill`).
- `ChainDigest`: SHA-256 whose state saves at a block boundary (`state_hex`,
  `from_state_hex`, `update`, `finish`), ported from `ingest/backup_digest.rs`.
- `Resumable { expected, digest, done }`: a transfer read in order that checkpoints as JSON,
  refuses bytes out of order (`transfer.order`) or off a block (`transfer.block`) and proves
  the digest at its end (`transfer.digest_mismatch`).
- `check(&Expected, &Observed) -> Problems`: `transfer.size_mismatch`,
  `transfer.digest_mismatch` (an unattested object is a mismatch).
- Tools, with fixtures: `parts`, `check`.

## Deferred

- BLAKE3: the platform records it beside SHA-256 when both sides have one. No pure BLAKE3 is
  in the workspace's dependencies yet; hosts may still pass one through `content`'s `Head`.
