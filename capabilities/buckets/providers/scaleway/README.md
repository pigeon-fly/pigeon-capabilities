# pigeon-buckets-scaleway

Scaleway Object Storage as a source: connections, regions and the run's source.

Component `buckets.scaleway`, layer 2 (Provider), using `buckets` and `buckets.s3`. Ported from
the platform's `capabilities/ingest/scaleway_source.rs` and `cloud/s3api.rs`.

- `Source { project, region, bucket, prefix }`: `validate` (a project UUID, `REGIONS` fr-par,
  nl-ams, pl-waw), `account(space)` (read-only, limited to the bucket), `bind(space, narrowed)`.
- `slug`, `source_slot`: the name of the secret holding a space's source key.
- Running a job on a Scaleway Instance belongs to `cloud`, not here.
- Tools, with fixtures: `bind`.
