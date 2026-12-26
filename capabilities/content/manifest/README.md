# pigeon-content-manifest

Run manifests: lines, ids, parts, checkpoints, counters, status and reports.

Component `content.manifest`, layer 2 (Part), depending on `content` and `content.archive`.
What a run that brings content into a space writes back under `ingest/runs/{run}/`:
`buckets.hydrate` writes it, and `email.import` (P9) will. Wire names are stable, so an older
run's lines, checkpoints and reports read.

- `ManifestLine` (with `Origin`, `MailOrigin`/`MailLocation`, `Member`, `Hint`, `Link`,
  `Extracted`); `line_id(origin, chain)`, which is `content`'s sighting id;
  `bound_line` (each line ≤ 1 MiB); and `complete(lines, chain_len, reopened)`, the proof that
  an archive was opened completely with every direct member held.
- `Counters` (`add` for shards), `Checkpoint` (with `inside`, the object a part stopped in),
  `Resume`, `fenced`, `RunState`, `Status`, `Activity`, and `Report` (`failed_from`,
  `bounded`).
- Keys: `run_prefix`, `job_key`, `part_key`, `checkpoint_key`, `status_key`, `report_key`,
  `manifest_part`; `run_id`, `new_run(env, …)` (the day and nonce come from `Env`; at most
  `NEW_RUN_MAX`, 80, characters since 0.1.7: a longer one keeps its date, provider and hex
  and is cut in the middle, so `-2` … `-99` and a shard's `-s31` fit), `valid_run`.
- Notes parts (0.1.8): `failures_prefix` / `failures_key` (`failures/<seq>.json`, each a JSON
  array of `Failure`: a failed line's source key, a zip member's its zip's, its size and
  problem; every failure, where the report keeps the first `LIST_CAP`) and `missing_prefix` /
  `missing_key` (`missing/<seq>.json`, each a JSON array of keys not at the source or not in
  the index). `Counters::missing` and `missing_bytes`.
- `Tally`: counters, flag counts, the report's capped lists and duplicate groups, as lines are
  recorded (`record`), and the report at the end (`report(&Ending)`).
- `cut(run, lines, settled_lines, settled, now) -> Vec<Part>`: lines as immutable parts of at
  most 5,000 lines and 8 MiB, each followed by its checkpoint; a part is cut only inside the
  last object, and a checkpoint inside it names it, so a resumed run records it again whole.
- `Timings` (where a run's time goes, by effect, `TIMED`; its wall and idle time, and the most
  an alarm held and asked: plan.md V0) and `Scan` (a whole source listed: count, bytes, sizes,
  top-level prefixes, and `eta_s`, a run's time left from it; `shared` drops the prefixes).
- Tools, with fixtures: `keys`, `line_id`, `complete`, `cut`, `report`.

## Left out

- The job (`JobSpec`) belongs to `buckets.hydrate`. Timings stay the host's own JSON.
