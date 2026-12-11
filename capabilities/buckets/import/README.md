# pigeon-buckets-import

Copies a bucket's objects into the space: list, look up, stage, decide, upload, verify and record, resumable across versions.

Component `buckets.import`, layer 4 (Job), depending on `buckets`, `buckets.s3`, `content`,
`content.archive`, `content.manifest` and `transfer`.

- **Job.** `JobSpec` (`job.json`): the space (`space`), source (`s3` through
  `buckets.s3::Source`, or a local folder), destination, dry run, limits, approved minutes,
  continuation, `skip_over`, shard, `only_over` / `only_keys` / `keys` pick-ups, `revalidate`
  and `reopen_kept_archives`. `takes`, `past_last_key`, `picks_up`, `stop_at_ms` (five
  minutes or a tenth before the approved end), `start_after`, `shards`, `check`.
- **Shards** (plan.md T4). A start with `shards = n` (1 to 8) is approved whole and run as
  `JobSpec::shards(n)`: `<run>-s0` … `<run>-s<n-1>`, each listing the whole source and taking
  its own keys (`shard_of`), with its part of the approved bytes and writes (`split`, adding up
  to the approved exactly) and the full minutes. A restart of a sharded run carries each
  shard's checkpoint in `resumes`. The machine never runs a sharded job whole.
- **Scan** (plan.md V0). A start with `scan = true` lists the whole source under its prefix
  and nothing else: no lookup, stage, head, put or manifest line. Its report (and the
  snapshot's `scan`) holds `content.manifest::Scan`: the count, the bytes, a histogram by size,
  the objects over one part and the bytes under each top-level prefix (200 by name, the rest
  as `other`). Approved as any start; refused as a dry run, in shards, for chosen keys or
  continuing a run. The host keeps the most bytes and subrequests of an alarm in the timings
  (`Import::alarm`), beside the run's wall and idle time.
- **Machine.** `Import` asks its host (`Ask`): `list` a page, `lookup` its keys in the index,
  `stage` (read and hash: SHA-256 and BLAKE3, and with the job's `fingerprints` a text's
  SimHash, `content::simhash`) an object, `open` a zip it holds whole, `head` its blob key, `put` it create-only (single, or in
  parts past 16 MiB, with `transfer.multipart`'s plan; carrying its BLAKE3, so a later `head`
  compares both hashes in `content::decide`), `write` a manifest part and `record`
  the job, status, checkpoint and report; and the kit's `checkpoint`, `sleep` and
  `progress`. One object at a time: an unchanged object (same key, ETag and size as a stored sighting) is
  not read, a SHA-256 seen in the run is a duplicate without a `head`, and `content::decide`
  settles the rest: an object at the blob's key with no SHA-256 to compare is a conflict
  (`unattested`), copied aside under `quarantine/` like a mismatch, never over it. `job.json`
  is recorded first, then `status.json`; parts, `checkpoint.json` and a running
  `status.json` are written between pages, and the snapshot is saved with them.
- **Archives.** A zip held whole (at most 16 MiB) that `content.archive::zip_fate` opens
  (new, a conflict, or one kept whole that the job reopens) is opened before it is written:
  the host reads its directory (`open`, answered `directory`), `content.archive::classify`
  keeps a document or package format whole, and `content.archive::plan` walks the rest under
  the job's `limits` (at most `MEMBERS_MAX`, 2000, members, in `ARCHIVE_SCRATCH`, 32 MiB).
  Each member read is staged (`stage` with `member`), decided and written (`put` with
  `member`) as an object is, a line of its own (`member`: the zip's SHA-256, its path and
  index; its id from the zip's key and the index); one skipped is recorded with its flag.
  Then the zip's own line, before its members'. When the job does not keep archives and the
  walk was complete with every member held, the zip is `not_kept` (with the proof,
  `extracted`) and its bytes are not written. One level is walked: a zip inside a zip is kept
  whole, `not_opened`. A zip too large to hold is `over_spool`, another archive type
  `not_opened`; a duplicate is not opened again.
- **Stops.** At `stop_at_ms`, or once the person stops it (`Import::stop_now`, the write
  `stop`), the run stops after the object in hand; when the next write would pass its grant's
  budget it stops before that object (`budget_spent`). Either way the report says `stopped`
  and the checkpoint resumes after the last finished key.
- **Retries.** A failed effect is asked again after 2 s, then 10 s (or the problem's own
  `retry` hint); after three tries an object is recorded `failed` and the run goes on, a
  listing failure fails the run (`buckets.import.list`), and a lookup failure reads the page
  without the index.
- **Snapshots.** Schema 3 is the machine's state; `RESUMES` is schemas 2 and 3, a schema 2
  snapshot migrated by moving its job's `instance` to `space`. The SHA-256 values seen in the
  run are at most `SEEN_MAX` (4096): past it the smallest are let go, and a later duplicate of
  one is answered by the blob's `HEAD` (a dry run counts it `would_upload` again). A snapshot idle for 30 days
  (`MAX_IDLE_MS`) waits for the person to restart or abandon it.
- **Writes** `start` (effects `Create`, `Spend`): the job, addressed to the space; `stop`
  (effect `Update`: it only narrows): `{space, run}`, addressed to the space.
- Tools, with fixtures: `check`, `takes`, `shards`, `start`, `stop`.

## Deferred

- Zips inside zips, and zips over 16 MiB: kept whole, flagged.
- A member that does not read (`crc_mismatch`, `unreadable`) is retried as any failed
  effect is, then recorded `failed` with the flag in its error.
- Transform links (`transform_links`) are kept on the job and not acted on.
