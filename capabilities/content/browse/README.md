# pigeon-content-browse

What a space holds, as a tree: index rows, browse nodes and entries, and run history.

Component `content.browse`, layer 2 (Part), depending on `content`, `content.archive` and
`content.manifest`. Typed rows rather than SQL: the host's storage (SQLite in the CLI, D1 or Durable
Object storage in a Worker) holds them, each insert idempotent.

- `index_rows(run, lines, dry_run) -> IndexRows`: blobs (only `upload` and `duplicate` lines
  of a live run prove a blob is stored, `proves_stored`), sightings and hints (with transform
  links).
- `project_lines(lines, dry_run) -> Projection`: account, bucket or mailbox, folder, archive,
  message and file nodes, with stable ids (`account_id`, `bucket_id`, `folder_id`,
  `occurrence`), and entries with size bands and scopes; a real node replaces a placeholder;
  lines past the limits or with a wrong id are counted in `omitted`.
- `part_history`, `page`, `Query` (`valid`, `matches`), `entry`, `replay_frame`: a run's
  history, every line, as `stored`, `duplicate`, `failed` and the rest.
- `run_view(lines, dir, dry_run) -> RunView`: a run by its source paths, one folder at a
  time: sub-folders (lines, bytes and verdicts under each), then files with their verdict,
  every line whatever its verdict; a member's path is its zip's key, `!/` and its path in the
  zip, so a zip with member lines opens as a folder beside its own line (`members`). At most
  `MAX_VIEW` (1000) folders and files, the rest counted in `omitted`.
- `tree_csv(lines) -> String` and `tree_part(run, part_key, body)`: a run's tree as CSV,
  `path,size,sha256,blob,verdict,reason,flags,depth,parent`, one part beside each manifest
  part at `trees/{run}/{seq:08}.csv` (`tree_key`): every source path, a zip's members as
  `zip!/member`, beside the blob it was stored as.
- Tools, with fixtures: `index`, `tree`, `history`, `run_view`, `tree_csv`.

## Left to the host

The schema and SQL, the totals and facets it keeps per scope, and the backfill over old parts.
