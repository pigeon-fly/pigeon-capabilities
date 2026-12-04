Fixtures for this crate: see kit/fixtures for the formats.

- `tools/`: the job checks, pick-ups, shards and the `start` subject.
- `runs/`: transcripts from a job: the main path, a refused job, retries, a dry run, the
  approved time running out, the write budget running out, and a source that cannot be listed.
- `snapshots/0.0.0/`: a run the platform stopped (schema 1), resumed and migrated.
- `snapshots/0.1.0/`: a run recorded by this version mid-page (schema 2).
