# pigeon-buckets-import

Copies a bucket's objects into the space: list, look up, stage, decide, upload, verify and record, resumable across versions.

Component `buckets.import`, layer 4 (Job), depending on `buckets`, `buckets.s3`, `content`,
`content.archive`, `content.manifest` and `transfer`. Ported from the platform's
`ingest/engine.rs`, the job half of `ingest/manifest.rs`, and `ingest/shard.rs`.

- **Job.** `JobSpec` (the platform's `job.json`, wire names kept): source (`s3` through
  `buckets.s3::Source`, or a local folder), destination, dry run, limits, approved minutes,
  continuation, `skip_over`, shard, `only_over` / `only_keys` / `keys` pick-ups, `revalidate`
  and `reopen_kept_archives`. `takes`, `past_last_key`, `picks_up`, `stop_at_ms` (five
  minutes or a tenth before the approved end), `start_after`, `shards`, `check`.
- **Machine.** `Import` asks its host (`Ask`): `list` a page, `lookup` its keys in the index,
  `stage` (read and hash) an object, `head` its blob key, `put` it create-only (single, or in
  parts past 16 MiB, with `transfer.multipart`'s plan), `write` a manifest part and `record`
  the status, checkpoint and report; and the kit's `checkpoint`, `sleep` and `progress`. One
  object at a time: an unchanged object (same key, ETag and size as a stored sighting) is
  not read, a SHA-256 seen in the run is a duplicate without a `head`, and `content::decide`
  settles the rest. Parts and `checkpoint.json` are written between pages; the snapshot is
  saved with them.
- **Stops.** At `stop_at_ms` the run stops after the object in hand; when the next write
  would pass its grant's budget it stops before that object (`budget_spent`). Either way the
  report says `stopped` and the checkpoint resumes after the last finished key.
- **Retries.** A failed effect is asked again after 2 s, then 10 s (or the problem's own
  `retry` hint); after three tries an object is recorded `failed` and the run goes on, a
  listing failure fails the run (`buckets.import.list`), and a lookup failure reads the page
  without the index.
- **Snapshots.** Schema 2 is the machine's state. Schema 1 is a run the platform stopped:
  `{"job": job.json, "checkpoint": checkpoint.json}`, migrated to a run that resumes from it
  under the same run id. `RESUMES` is 1 to 2. A snapshot idle for 30 days (`MAX_IDLE_MS`)
  waits for the person to restart or abandon it.
- **Write** `start` (effects `Create`, `Spend`): the job, addressed to the space.
- Tools, with fixtures: `check`, `takes`, `shards`, `start`.

## Deferred

- Archive members: a zip is recorded whole and flagged `not_opened`, so a later run with
  `reopen_kept_archives` reads it again. Walking members through `content.archive::plan` is
  the next slice.
- Transform links (`transform_links`) are kept on the job and not acted on.
- SimHash and BLAKE3 are the host's to compute; the machine records what it is given.
