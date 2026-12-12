# pigeon-buckets-import

Copies a source bucket 1-to-1 into a temporary R2 bucket of the space with Cloudflare's Super
Slurper, then compares the two.

Component **`buckets.import`** 0.1.0 (plan.md S4), layer 4 (Job), depending on nothing but
`kit`. A new capability reusing the name: the former `buckets.import` (0.4 and before, which
turned a bucket's objects into the space's blobs) is `buckets.hydrate` since 0.5.0 (plan.md
S3). A record that selects `buckets.import` at a pin of 0.4 or before is refused with that
migration (`spaces.host::RENAMED`); a pin of `^0.1` names this capability.

The import is the first of two stages: Super Slurper copies the source (Backblaze B2 or another
S3-compatible store) into `<space>-temp-<source>-<date>`, same keys and same bytes, outside any
Worker's limits; `buckets.hydrate` then reads that bucket inside R2 into the space's blobs,
manifests and index. The temporary bucket is not the data bucket.

- **Name** (`temp_bucket(space, source, day, existing)`): `<space>-temp-<source>-<YYYY-MM-DD>`,
  the day the import is approved (UTC), such as `home-a-temp-photos-a-2026-12-13`. The space
  and source are lowercased, every other character a `-`, runs of `-` as one, none at either
  end. Without the date if it does not fit 63 characters; else the source is cut and ends
  `-<6 hex of the SHA-256 of the source as given>`. A name in `existing` is never given:
  `-2`, `-3`, … to `-99` (counted in the length, so a repeat may drop the date).
- **Job** (`JobSpec`, approved by `start`): `space`, `run`, `source` (`account`: whose keys,
  `endpoint` `https://`, `region`, `bucket`, `prefix`), `bucket` (the temporary bucket, named
  when the job is proposed, `<space>-temp-…`) and `max_minutes` (1 to 7 days).
- **Super Slurper** (`slurper`): `Call` (create `POST /accounts/{account}/slurper/jobs`, get,
  progress, logs with `limit` ≤ 50 and `offset`, pause, resume, abort, all `PUT` but create
  and reads), `CreateJob::new(source, target)` (always `overwrite: false`; source vendors
  `s3`, `gcs`, `r2`; target `r2`; secrets hidden from `Debug`), `Envelope::read`, `Job`,
  `Progress` (`running`, `paused`, `aborted`, `completed`; objects, transferred, skipped,
  failed), `LogEntry` and `LogType::means` (failed, skipped, job error, job event). 409 on
  create is the account's concurrent job limit (`CONCURRENT_LIMIT`).
- **Run** (`Import`, a machine): `create_bucket` (create-only: an existing bucket fails the
  run, `buckets.import.exists`) → `mint` (a `cloud.tokens` bucket token for that bucket alone,
  for the time left of the approved time) → `start_job` (the host builds the body with the
  space's source keys and the token's S3 credentials, `cloud.tokens::s3_credentials`; `busy`
  waits 5 minutes and asks again; `remint` when the host lost the token's value) → `poll`
  every 5 minutes (`sleep`, with `progress`), reading `logs` whenever the counts name more
  failed or skipped objects than the logs did, and to their end once the job ends → `revoke`
  → `list` both buckets a page at a time and merge them in key order (`Merge`) → `Report`.
  **Stop** pauses the job (`Paused`), to `restart` (resume) or `abandon` (abort). A job not
  completed in its approved time is aborted (`buckets.import.time`), one aborted elsewhere
  fails the run (`buckets.import.aborted`). Every token minted is revoked before the run ends;
  one that cannot be is left to the sweep (`buckets.import.revoke`, a warning). The token's
  value is never in the run's state.
- **Report**: the counts, every key failed or skipped (up to 10,000 each, with the reason),
  the comparison (every key missing, extra or of another size, up to 10,000 each; ETags are
  not compared, Super Slurper does not keep them), job errors, problems, the tokens and
  whether each was revoked, and the bucket's name for the hydrate. `complete()`: completed,
  nothing failed or skipped, the same keys and sizes.

Tools (read): `temp_bucket`, `check`, `compare`. Writes: `start` (create, spend; delegable
fields `DELEGABLE`), `stop` (update).

## Limits

- One Super Slurper job per run; the account's concurrent job limit is waited for.
- At most 7 days of approved time (a bucket token's longest life).
- Super Slurper skips objects over 1 TB and archived storage classes; they are reported as
  skipped, not copied.
- The comparison lists both buckets whole: about one listing call per 1,000 objects on each.

## Unconfirmed (to check live before S4 runs, plan.md S)

- That Super Slurper takes Backblaze B2 as vendor `s3` with B2's S3 endpoint. Cloudflare lists
  B2 as tested; the API names only `s3`, `gcs` and `r2`.
- Which permission groups the slurper endpoints need (the executor's own token), and that
  the bucket token's group (`Workers R2 Storage Bucket Item Write`) is listed at scope
  `com.cloudflare.edge.r2.bucket`.
- Whether the target bucket must exist first. The run creates it before the job either way.
- Whether `Content-Type` and custom metadata come through unchanged (Cloudflare says custom
  metadata does; it says nothing of `Content-Type`). The comparison checks keys and sizes only.
- What the logs' `offset` counts (taken as entries read, oldest first), whether `objects` in
  the progress is final before the job completes, and the shape of a job id.
- Whether a source `pathPrefix` keeps the prefix in the copied keys (taken as yes: keys are
  copied as they are, and the temporary bucket is compared whole).

## Deferred

- The executor's effects (Cloudflare calls, the token's value from mint to start, the
  5-minute watch), the console and the CLI: plan.md S4's runtime half.
- Binding, hydrating and removing the temporary bucket: plan.md S5.
