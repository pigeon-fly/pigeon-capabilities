# pigeon-content-browse

What a space holds, as a tree: index rows, browse nodes and entries, and run history.

Component `content.browse`, layer 2 (Part), depending on `content`, `content.archive` and
`content.manifest`. Ported from the platform's `ingest/index.rs`, `ingest/browse.rs` and
`ingest/browse_run.rs`, as typed rows rather than SQL: the host's storage (SQLite in the CLI,
D1 or Durable Object storage in a Worker) holds them, each insert idempotent.

- `index_rows(run, lines, dry_run) -> IndexRows`: blobs (only `upload` and `duplicate` lines
  of a live run prove a blob is stored, `proves_stored`), sightings and hints (with transform
  links).
- `project_lines(lines, dry_run) -> Projection`: account, bucket or mailbox, folder, archive,
  message and file nodes, with stable ids (`account_id`, `bucket_id`, `folder_id`,
  `occurrence`), and entries with size bands and scopes; a real node replaces a placeholder;
  lines past the limits or with a wrong id are counted in `omitted`.
- `part_history`, `page`, `Query` (`valid`, `matches`), `entry`, `replay_frame`: a run's
  history, every line, as `stored`, `duplicate`, `failed` and the rest.
- Tools, with fixtures: `index`, `tree`, `history`.

## Left to the host

The schema and SQL, the totals and facets it keeps per scope, and the backfill over old parts.
