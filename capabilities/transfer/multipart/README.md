# pigeon-transfer-multipart

Create-only multipart publishing that resumes: verified part chains, completion and
reconciliation.

Component `transfer.multipart`, layer 2 (Part). Ported from the platform's
`ingest/immutable_multipart.rs`, with the destination's awaits pulled out.

- `Write::new(key, size, write_id)`: a blob over one part at its own digest's key;
  `Write::canary`, `canary_part`, `canary_sha256`, `is_canary_key`.
- `Checkpoint`: `prove`, `pin_proof`, `confirm_proof` (parts sent ahead carry their prefix
  state), `pin`, `confirm` (in order, with problems), `next_parts(parallel)` (what a resumed
  sender sends), `prefix_for`, `completion_xml` (only once complete).
- `Completion::of(status, body)`, `definitive`, `refused`, `detail`; `reconcile(write,
  observed)`; `CREATE_ONLY`, `completion_headers`.
- The slot: `Saved` (starting, open, published, closed), `begin` and `after_head` decide each
  start; `opened`; `Started::reply`; `initiation_pending`.
- Tools, with fixtures: `plan`, `start`, `completion`, `reconcile`.

## Deferred

- `send_parts` and `PartGauge` (threads and a condition variable) stay in the host: the
  checkpoint says which parts may go (`next_parts`), the host sends them.
