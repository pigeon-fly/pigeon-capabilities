# pigeon-buckets-import

Copies a source bucket 1-to-1 into a temporary R2 bucket of the space with Cloudflare's Super
Slurper, then compares the two.

Component **`buckets.import`** 0.1.0 (plan.md S4), layer 4 (Job), depending on `kit` and
`buckets` core (its comparison). A new capability reusing the name: the former `buckets.import` (0.4 and before, which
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
  for the time left of the approved time) → `start_job` (the host prechecks the target's
  credentials with Super Slurper's connectivity precheck, again for about 30 s as they are
  new, then the source's; then builds the body with the space's source keys and the token's
  S3 credentials, `cloud.tokens::s3_credentials`; `busy` waits 5 minutes and asks again;
  `remint` when the host lost the token's value) → `poll` every 5 minutes (`sleep`, with `progress`), reading `logs` whenever the counts name more
  failed or skipped objects than the logs did, and to their end once the job ends → `revoke`
  → `list` both buckets a page at a time and merge them in key order (`Merge`, from `buckets`
  core's `compare`, re-exported here; a key R2
  lists after a longer one it begins is put in its place, or compared against the keys
  counted missing; one that cannot be is counted `unplaced`) → `Report`.
  **Stop** pauses the job (`Paused`), to `restart` (resume) or `abandon` (abort). A job not
  completed in its approved time is aborted (`buckets.import.time`), one aborted elsewhere
  fails the run (`buckets.import.aborted`). Every token minted is revoked before the run ends;
  one that cannot be is left to the sweep (`buckets.import.revoke`, a warning). The token's
  value is never in the run's state. **Compare again** (`compare_again`): a run that ended,
  done or failed, after its job completed lists both buckets anew and ends with a new report,
  copying nothing; its errors are noted, not kept.
- **Report**: the counts, every key failed or skipped (up to 10,000 each, with the reason),
  the comparison (every key missing, extra or of another size, up to 10,000 each; ETags are
  not compared, Super Slurper does not keep them), job errors, problems, the tokens and
  whether each was revoked, and the bucket's name for the hydrate. `complete()`: completed,
  nothing failed or skipped, the same keys and sizes.

- **Retry** (0.1.8, `JobSpec::retry_of`, `JobSpec::retry`): a new run into an earlier run's
  temporary bucket, to copy what it did not (objects failed by a throttling source, say).
  `bucket` is that run's bucket and `retry_of` its run id (a valid run id, not the retry's
  own). The run asks `check_bucket` instead of `create_bucket`: the host answers `done` when
  the bucket exists in the account and it keeps an ended run `retry_of` of this space that
  created it; `missing` fails the run (`buckets.import.missing`), `refused` too
  (`buckets.import.retry`). Then as any run: a new bucket token, a new job (never overwriting,
  so only the keys not there are copied; the rest are counted skipped), polled, revoked, and
  the two buckets compared whole. The report names the run retried (`retry_of`). A first
  run's job, state and report are written without `retry_of`, byte for byte as before.

Tools (read): `temp_bucket`, `check`, `compare`. Writes: `start` (create, spend; delegable
fields `DELEGABLE`), `stop` (update).

## Selecting it

A space enables it in its record, from runtime 0.17.0 (which carries it inline):

```toml
[capabilities."buckets.import"]
pin = "^0.1"

[capabilities."buckets.import".options]
source = "backblaze:home-a"        # whose keys (a label)
endpoint = "https://s3.eu-central-003.example.test"
region = "eu-central-003"
bucket = "photos-a"
prefix = "2024/"                   # optional: only keys under it
key_id = "${IMPORT_KEY_ID}"        # the Worker secrets holding the source's key
secret = "${IMPORT_SECRET}"
max_minutes = 2880                 # optional: the default approved time (1 to 10080)
```

Options (`options()`, all optional): `source`, `endpoint`, `region`, `bucket`, `prefix`, as
`buckets.hydrate`'s; `max_minutes` (default 2 days, `DEFAULT_MINUTES`). A space that names no
source here uses `buckets.hydrate`'s options, so one source serves both stages. The source's
keys are the Worker secrets its own `key_id` and `secret` options name (such as
`"${IMPORT_KEY_ID}"` and `"${IMPORT_SECRET}"`, set by the owner; named, never filled from the
host's variables), else the ones `buckets.hydrate`'s selection names. Name them here when the
hydrate reads the imported bucket (`imported`), which leaves `buckets.hydrate` with no S3
source or key; never one of the Worker's own secrets. Without them a run fails before its job
starts, naming what is missing. A read-only key on the source bucket is enough. A run that
completes says what follows: add its bucket to `[buckets] imported`, then hydrate from it.

The runtime half (runtime 0.17.0, `runtime/worker/src/copy/`): the approved `start` is kept by
the executor, whose alarm steps the run and wakes at least every 5 minutes while one is under
way; the console's Imports view (`#imports`) lists the runs with their counts, failed and
skipped keys, the temporary bucket, and Stop (pause), Resume, Abandon (abort) and Compare
again, and on an ended run's view Retry into this bucket; the CLI is `pigeon import start |
status | stop | resume | abandon | compare | retry`. The
temporary bucket's listing token, minted for the comparison, is asked again for about 30 s
when R2 refuses it before it has listed once (runtime 0.17.11). Runs are this space's only: they are
not shared across federation.

### What the owner grants `MINT_KEY`

The executor mints every token from the space's parent key (`MINT_KEY`), as for its plans, and
revokes each when done. For imports that key must:

- create API tokens (`API Tokens Write`, or a token made with "Create additional tokens");
- be able to grant, at the account: `Workers R2 Storage Write` and `Workers R2 Storage Read`
  (the executor's own 15-minute token: create the bucket, Super Slurper's job, its progress
  and logs);
- be able to grant, on a bucket: `Workers R2 Storage Bucket Item Write` (the job's target
  credentials, for the approved time, and a 30-minute token to list the bucket after).

## Limits

- One Super Slurper job per run; the account's concurrent job limit is waited for.
- At most 7 days of approved time (a bucket token's longest life).
- Super Slurper skips objects over 1 TB and archived storage classes; they are reported as
  skipped, not copied.
- The comparison lists both buckets whole: about one listing call per 1,000 objects on each.

## Unconfirmed (to check live before S4 runs, plan.md S)

- Confirmed (December 2026): Super Slurper takes Backblaze B2 as vendor `s3` only with the
  bucket in the endpoint's host (`https://<bucket>.s3.<region>.backblazeb2.com`); with
  `https://s3.<region>.backblazeb2.com` its precheck answers `Preconnectivity failed, check
  source tokens`. The run tries the bucket-in-host form when the named one is refused.
- Confirmed: the slurper endpoints take a token minted from an account-owned key with `Workers
  R2 Storage Write` and `Read`, and its answers are not always enveloped (a list of jobs is `[]`).
- That the slurper endpoints take `Workers R2 Storage Write` (the executor's own token), and that
  the bucket token's group (`Workers R2 Storage Bucket Item Write`) is listed at scope
  `com.cloudflare.edge.r2.bucket`.
- Whether the target bucket must exist first. The run creates it before the job either way.
- Whether `Content-Type` and custom metadata come through unchanged (Cloudflare says custom
  metadata does; it says nothing of `Content-Type`). The comparison checks keys and sizes only.
- That a job created but not answered (its isolate lost) is not left running twice: the run
  asks again with `overwrite: false`, so a second job copies nothing already there.
- What the logs' `offset` counts (taken as entries read, oldest first), whether `objects` in
  the progress is final before the job completes, and the shape of a job id.
- Whether a source `pathPrefix` keeps the prefix in the copied keys (taken as yes: keys are
  copied as they are, and the temporary bucket is compared whole).

## Deferred

- Binding, hydrating and removing the temporary bucket: plan.md S5.
