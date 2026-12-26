# pigeon-buckets-hydrate

Hydrates the space from a bucket: list, look up, stage, decide, upload, verify and record its objects as blobs, manifests and the content index, resumable across versions.

Component `buckets.hydrate`, layer 4 (Job), depending on `buckets`, `buckets.s3`, `content`,
`content.archive`, `content.manifest` and `transfer`.

- **Job.** `JobSpec` (`job.json`): the space (`space`), source (`s3` through
  `buckets.s3::Source`, `r2`: a bucket bound to the space's Worker, `R2Source`, plan.md S2, or
  a local folder), destination, dry run, limits, approved minutes,
  continuation, `skip_over`, shard, `only_over` / `only_keys` / `keys` pick-ups, `revalidate`
  and `reopen_kept_archives`. `takes`, `past_last_key`, `picks_up`, `stop_at_ms` (five
  minutes or a tenth before the approved end), `start_after`, `shards`, `check`.
- **Shards** (plan.md T4). A start with `shards = n` (1 to 32, `MAX_SHARDS`; 8 before 0.5.1) is approved whole and run as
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
- **Named keys** (0.5.6). A job's `keys` (sorted, each once, at most `MAX_KEYS`, 10,000) are
  read without a listing: the run asks `probe` for up to `PROBE_KEYS` (50) at a time, the host
  answering each key's object as a listing of one under it would. A key found is looked up and
  read as a listed object (an unchanged one skipped unread; one over a part staged in parts); a
  key not found is `missing` (`Counters::missing`), not failed. A run of named keys may be
  sharded: each shard takes the keys whose `shard_of` is its own.
- **Failures and missing parts** (0.5.6). Every failed line is written, uncapped, as the run
  flushes, to `ingest/runs/<run>/failures/<seq>.json` (`content.manifest::Failure`: the source
  key, a zip member's its zip's, the size and the problem); keys found missing to
  `missing/<seq>.json`. The report still lists the first `LIST_CAP`.
- **Missing scan** (0.5.6). A start with `missing = true` lists the source under its prefix,
  looks each page's keys up in the index and reads nothing: the keys with no sighting are
  counted `missing` and written to the missing parts, for a retry to pull. May be sharded;
  refused as a dry run, a scan, with named or chosen keys, `only_over` or `revalidate`.
- **Machine.** `Import` asks its host (`Ask`): `list` a page, `lookup` its keys in the index,
  `stage` (read and hash: SHA-256 and BLAKE3, and with the job's `fingerprints` a text's
  SimHash, `content::simhash`) an object, `open` a zip it holds whole, `head` its blob key, `put` it create-only (single, or in
  parts past 16 MiB, with `transfer.multipart`'s plan; carrying its BLAKE3, so a later `head`
  compares both hashes in `content::decide`), `write` a manifest part and `record`
  the job, status, checkpoint and report; and the kit's `checkpoint`, `sleep` and
  `progress`. An unchanged object (same key, ETag and size as a stored sighting) is
  not read, a SHA-256 seen in the run is a duplicate without a `head`, and `content::decide`
  settles the rest: an object at the blob's key with no SHA-256 to compare is a conflict
  (`unattested`), copied aside under `quarantine/` like a mismatch, never over it. `job.json`
  is recorded first, then `status.json`; parts, `checkpoint.json` and a running
  `status.json` are written between pages, and the snapshot is saved with them.
- **The window** (plan.md V1). The run holds up to `width` objects undecided at once
  (`Import::set_width`, set by the host; 1, the default, is one object at a time, effect for
  effect as before), each in its own phase (`Slot`), and asks for every ready object's next
  effect in one batch (phase `window`, `Import::in_window`). The host answers effects as they
  end (`Answer::Each`, each with the effect it answers): an object that waits holds its slot,
  not the window. Lines are kept in listing order: an object's lines wait in its slot until
  every object before it is decided, then are counted, so the checkpoint's `after_key` is the
  last key with everything before it decided. Listing, lookups, flushes, pauses and the end
  are asked with nothing under way. A failed effect pauses its own object (the run sleeps only
  when nothing else is under way). Of two objects with the same bytes, the one staged second
  waits for the first's decision and finds it `seen`. A write budget counts the writes under
  way; once spent, the objects after the first that could not write are let go and asked
  again by a later run. A snapshot recorded with one object in hand (`current`, 0.4.2 and
  before) resumes with it alone, then fills its window.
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
  `extracted`) and its bytes are not written. Another archive type is `not_opened`; a
  duplicate is not opened again.
- **Zips of any size** (plan.md X). A zip larger than a part (`SINGLE_MAX`), with more than
  `MEMBERS_MAX` members, or whose largest member does not fit beside it, is read by ranges and
  never held whole: `directory` sums its whole central directory once (`summed`: whether a
  name repeats, what classifies it), then reads it a page at a time (`page`, ZIP64 read);
  `stage_member` inflates one member as a stream (stored, deflate, Deflate64), its CRC-32
  checked, held whole under a part or staged in parts, then head, put and duplicate as any
  member (`put` carries `ranged`, so a host that lost it stages it again). Every
  `SPILL_LINES` member lines are written to the manifest, the parts' checkpoints naming the
  zip `inside`; its own line comes last. A zip inside a zip, once stored (or held already), is
  walked from its blob the same way, to `limits.max_depth` (past it `depth_limit`); a dry run
  stores nothing, so keeps it whole, `not_opened`. One budget of inflated bytes
  (`limits.max_total_bytes`) bounds a zip and those in it. Encrypted members stay whole,
  flagged. `reopen_kept_archives = "flagged"` (or `true`) walks the zips earlier runs kept
  whole (`over_spool` and the rest); `over_spool` is no longer given.
- **Stops.** At `stop_at_ms`, or once the person stops it (`Import::stop_now`, the write
  `stop`), the run stops after the objects in hand; when the next write would pass its grant's
  budget it stops before that object (`budget_spent`). Either way the report says `stopped`
  and the checkpoint resumes after the last finished key.
- **Retries.** A failed effect is asked again after a quarter of a second, then 5 s (or the
  problem's own `retry` hint); after three tries an object is recorded `failed` and the run
  goes on, a listing failure fails the run (`buckets.hydrate.list`), and a lookup failure reads
  the page without the index. A failure asked of a person (`ask_person`, as a host's
  `buckets.hydrate.too_slow`) is not asked again: the object is recorded `failed` at once.
- **Throttles** (0.5.5). A failure the source means as "fewer requests" (`buckets.s3.slow_down`:
  `503 SlowDown`, as Backblaze B2's "Your account has made too many requests", any `503` or
  `429`, `TooManyRequests`, `ServiceUnavailable`) is not a failed try. It is asked again after
  `buckets.s3::throttle_wait`: exponential backoff with full jitter, 1 s to 2 s on the first
  throttle, the ceiling doubling to 120 s, never under the answer's `Retry-After` (at most
  300 s); up to `THROTTLE_TRIES` (12) throttles in a row, then the try counts as one of the
  three above (waited as the last throttle was) and its throttles start again. An object
  throttled without end is recorded `failed`, the throttle its reason, after 36 throttles in a
  row (some 20 to 40 minutes). Every wait is a `sleep` (a window's slot paused, its others
  going on): the host ends the run's slice and sets its alarm, no isolate waits. Each throttle
  also slows the run (`Pace`, kept in the snapshot, each shard its own): new objects' first
  requests to the source go one at a time `pace.ms` apart, 250 ms doubled by each throttle to
  10 s, eased by a tenth after 50 reads of the source in a row that succeed, and let go below
  125 ms. The timings count throttles apart from retries (`throttled`, `throttle_ms`), with the
  pace now (`pace_ms`); a snapshot from before reads as not slowed.
- **A part found written.** A host that finds a manifest part already there with the same
  keys (written before its isolate was lost, and so before the snapshot) keeps it and tells
  the run (`Import::part_there`), whose counters become those of the lines there.
- **The tree.** Beside each manifest part it writes, the host writes the run's tree part,
  `trees/{run}/{seq:08}.csv` (`content.browse::tree_part`), from the lines it keeps there:
  every source path, a zip's members as `zip!/member`, beside its blob. The same seq, so a
  part written again writes its tree again.
- **Snapshots.** Schema 3 is the machine's state (the window's `window`, `width` and
  `spent_out` are left out while empty, so a run of one object at a time records as before); `RESUMES` is schemas 2 and 3, a schema 2
  snapshot migrated by moving its job's `instance` to `space`. The SHA-256 values seen in the
  run are at most `SEEN_MAX` (4096): past it the smallest are let go, and a later duplicate of
  one is answered by the blob's `HEAD` (a dry run counts it `would_upload` again). A snapshot idle for 30 days
  (`MAX_IDLE_MS`) waits for the person to restart or abandon it.
- **Writes** `start` (effects `Create`, `Spend`): the job, addressed to the space; `stop`
  (effect `Update`: it only narrows): `{space, run}`, addressed to the space; `tree` (effect
  `Create`): `{space, run}` (`TreeSpec`), the host writes a past run's tree from its manifest
  parts, never a blob or a manifest part.
- Tools, with fixtures: `check`, `takes`, `shards`, `start`, `stop`, `tree`.

## Deferred

- Zips inside zips, and zips over 16 MiB: kept whole, flagged.
- A member that does not read (`crc_mismatch`, `unreadable`) is retried as any failed
  effect is, then recorded `failed` with the flag in its error.
- Transform links (`transform_links`) are kept on the job and not acted on.

A missing scan's `seen_in` (0.5.7) names other buckets whose sightings, at the same key, count
as the source's: the space's imported buckets, Super Slurper's copies it hydrated from instead.
