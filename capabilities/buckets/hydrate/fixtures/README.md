Fixtures for this crate: see kit/fixtures for the formats.

- `tools/`: the job checks (an r2 source's and one refused, plan.md S2; a scan's, and a scan
  refused as a dry run, in shards and for chosen sizes), pick-ups, shards (33 refused since
  0.5.1), the `start` and `stop` subjects, and a job that still says `instance`, refused.
- `runs/`: transcripts from a job: the main path, two pages, a refused job, retries, a dry
  run, an unattested object at the blob's key, the approved time running out, the write
  budget running out, a source that cannot be listed, a run that fingerprints (BLAKE3
  deciding a duplicate and a conflict), a zip's members walked, a zip held whole reopened,
  a zip not kept once every member is held, a scan (plan.md V0) that lists two pages and
  reads nothing, and a stage given up on as too slow, not asked again (0.13.3).
- `snapshots/0.1.0/`: a run recorded mid-page (schema 2, migrated on resume).
- `snapshots/0.3.0/`: a run the person stopped while a put was in flight (schema 3).
- `snapshots/0.4.0/`: a run recorded while it walked a zip, a member's head pending (schema 3).
- `snapshots/0.4.2/`: a run recorded with one object in hand (`current`), its head pending,
  three more objects in the page (schema 3): resumed one at a time here, and with a window of
  eight in `tests/import.rs` and the Worker's tests.
