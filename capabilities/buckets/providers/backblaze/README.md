# pigeon-buckets-backblaze

Backblaze B2 as a source: connections, their read-only keys, and the run's source.

Component `buckets.backblaze`, layer 2 (Provider), using `buckets.s3`. Ported from the
platform's `ingest/backblaze.rs` and `core/s3.rs` (`backblaze_read_scope`).

- `Source { name, region, bucket, prefix }`: `validate`, `endpoint`, `bind(narrowed)` → the
  run's `buckets.s3` source.
- `AUTHORIZE_URL` and `check_authorization(source, answer)`: the host calls B2's native
  authorization with the key (Basic auth, no redirect) and passes the JSON; only a key that
  lists and reads exactly the bucket and prefix, and can do nothing else, passes
  (`read_scope`). An S3 listing proves access, not that the key cannot write.
- Tools, with fixtures: `bind`, `check_key`.
