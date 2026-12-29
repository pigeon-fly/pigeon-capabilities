# pigeon-buckets-export

Copies objects from one of the space's R2 buckets into a Backblaze B2 bucket, key for key,
adding only, then compares the two.

Component **`buckets.export`**, layer 4 (Job), depending on `kit`, `buckets` core (its
comparison), `buckets.s3` (the write requests the host signs), `buckets.backblaze` (the
destination, its key check and its Object Lock) and `transfer` (part planning and the
resumable SHA-256). The way back of `buckets.import`: R2 → B2, through B2's S3-compatible API.
The machine is sans I/O; the Worker host that performs its effects is the runtime's (see
[Host contract](#host-contract)).

**Only adds.** It never deletes and never overwrites. Each source key is HEADed at the
destination first: absent, it is copied; present at the same size, it is `same` (already
there, not written again); present at another size, it is a `conflict` (reported, up to
10,000 keys, never replaced). The only removal the run ever asks for is the abort of its own
unfinished multipart upload.

- **Job** (`JobSpec`, approved by `start`): `space`, `run` (`new_run`:
  `<YYYYMMDD>-export-<source bucket>-<6 hex>`), `source` (`bucket`: one of the space's bound
  buckets, `[buckets] imported` or the data bucket, the host refusing any other; `prefix`),
  `dest` (`DestSpec`: `account`, `backblaze:<label>`, whose key writes; `name`, `region`,
  `bucket`, `prefix`, as `buckets.backblaze::Destination`), `dry_run`, `max_minutes` (1 to
  10080), `max_bytes` and `max_writes` (optional, not 0), `shards` (1 to 32), and
  `accept_retention` (default false), and `include` (0.1.4, the selection's: up to 32
  prefixes; only keys that start with one, after the source's prefix, are listed, copied and
  compared; empty, every key). A shard's job (`JobSpec::shards`) carries `shard`
  (`index`, `count`, `parent`) and its split of the bytes and writes; a run that continues a
  stopped one carries `resume` (`run`, `after`), or `resumes` (one per shard).
- **Keys**: a source key `k` under the source's prefix `p` goes to the destination's prefix
  plus `k` less `p` (`JobSpec::dest_key`; `relative` and `dest_relative` the other way). A
  shard takes a key by the SHA-256 of that shared part (`shard_of`), so both listings split
  alike.
- **Preflight**, before any write: `check_key` (B2 authorizes the key; it must be scoped to
  exactly the destination's bucket and prefix, write, and never delete:
  `check_write_authorization(dest, answer, false)`, `buckets.backblaze.write_key`, then
  `buckets.export.key`), then `lock` (`parse_lock`). A default retention fails the run
  (`buckets.export.retention`) unless `accept_retention`; a configuration the key may not
  read is noted.
- **Walk**: the source is listed a page at a time (1,000 keys, R2's cursor; after
  `resume.after` on the first page), every key HEADed at the destination (50 at a time), then
  decided in listing order. A copy of at most 16 MiB (`SINGLE_MAX`) is one `put`; a larger one
  is a multipart upload: `create_multipart` (no metadata), parts of `part_size` (16 MiB, more
  only past 10,000 parts) each read as a ranged R2 read (`put_part`), `complete`. The run keeps
  the upload's id, the parts done with their ETags and the SHA-256's state after each part
  (`transfer::ChainDigest`) in its snapshot, so a lost isolate goes on mid-object; the last
  part's answer is the object's SHA-256, in the report's `multipart` lines. Every put and
  completion is verified by a HEAD: the size, and for a single put the `sha256` metadata. Writes
  are asked without `if-none-match: *` (B2 answers it `501 NotImplemented`): the HEAD just
  before each write is the guard; a `412` from a destination that sends one is still a race,
  and the key is HEADed again (`raced`).
- **Failures**: each effect is tried 3 times (`ATTEMPTS`, 1 s then 10 s apart). A put, a
  multipart create or a verification that fails, a source object that changed, or a part that
  keeps failing counts the key `failed` with its reason (up to 10,000); its multipart upload,
  if not completed, is aborted. A completion that keeps failing is verified by HEAD all the
  same (it may have gone through), else aborted. An abort that fails is a warning
  (`buckets.export.abort`). A HEAD batch of the walk that keeps failing counts each of its
  keys `failed` with the reason, and the walk goes on: the run ends `done`, not complete, and
  a later run copies them; 5 such batches in a row (`HEAD_FAILS_MAX`) fail the run. A listing
  that keeps failing fails the run. A throttle (0.1.3: B2's `503 SlowDown`, any `503` or `429`,
  `buckets.s3.slow_down` with its `Retry-After`) is not a failed try: it is waited out
  (`buckets.s3::throttle_wait`, 2 s doubling to 120 s with full jitter, or the `Retry-After` up
  to 300 s), up to `THROTTLE_TRIES` (12) in a row before it counts as one of the 3 tries;
  counted in `counts.throttled` and `counts.throttle_ms`. The host answers a B2 throttle (S3
  or native API) as `buckets.s3.slow_down`, with its `Retry-After`.
- **Dry run**: preflight, list and HEAD only: `would_copy` and its bytes, `same`, `conflict`.
  No `put`, `create_multipart`, `put_part`, `complete` or `abort` is asked, and no comparison.
- **Budgets and time**: before each copy, the approved writes (copies begun) and bytes; before
  each decision, the approved time less five minutes or a tenth of it. Past any, the run stops
  `stopped` (`buckets.export.budget`, `buckets.export.time`) with the last key it decided
  (`Report::after`; `Report::resume` makes the `resume` of a run that continues it). A
  multipart upload in hand goes on to the time's end, and is aborted past it or on a stop.
  Shards split the bytes and writes (`split`: the parts add up) and each has the full time.
- **Compare**: both buckets listed under their prefixes and merged with `buckets` core's
  `Merge` by the key both share (R2's out-of-order listing is placed); a shard compares its own
  keys. Keys the destination holds of its own are `extra`, as expected.
- **Report**: `counts` (`listed`, `copied`, `bytes_copied`, `same`, `conflict`, `failed`,
  `would_copy`, `writes`, `bytes_written`, `parts`, `raced`, `throttled`, `throttle_ms`, …), `conflicts`, `failures`,
  `multipart`, `after`, `lock`, `comparison`, `notes`, `problems`. `complete()`: done, not a
  dry run, nothing failed, no conflict, and the comparison has nothing missing, of another
  size or unplaced.

Tools (read): `check` (what is wrong, what it would do in a line, its shards and when its
time ends), `keys` (each source key's destination key), `compare` (two listings). Writes:
`start` (create, spend; delegable fields `DELEGABLE`), `stop` (update).

## Selecting it

```toml
[capabilities."buckets.export"]
pin = "^0.1"

[capabilities."buckets.export".options]
account = "backblaze:home-a"       # whose key writes (a label)
region = "us-west-004"
bucket = "photos-copy-a"
prefix = "from-r2/"                # optional: where the keys go
key_id = "${EXPORT_KEY_ID}"        # the Worker secrets holding the B2 key
secret = "${EXPORT_SECRET}"
max_minutes = 2880                 # optional: the default approved time (1 to 10080)
```

The key's secrets are named, never filled from the host's variables
(`spaces.host::SECRET_SELECTIONS`). The key is a B2 application key restricted to the
destination bucket and prefix with `listBuckets`, `listFiles`, `readFiles` and `writeFiles`
(and, if wanted, `readBuckets`, `readBucketRetentions` and the like), and **without**
`deleteFiles` or any retention, bucket or key capability: the run refuses any other.

## Host contract

The host holds the job (the source's binding, the destination's endpoint
`https://s3.<region>.backblazeb2.com` and bucket, its region) and the key's secret; the run's
effects never carry them. Every write the host signs with `buckets.s3`'s builders and the
key (`pigeon_buckets::Keys`); every answer is the JSON below, or the kit's `{"reply":
"done"}` / `{"reply": "failed", "problems": […]}` (a failure is tried again by the run).
Common effects: `checkpoint` (save the snapshot; it comes before each page and each part),
`progress`, `sleep`.

| Effect (`{"effect": …}`) | What the host does | It answers |
| --- | --- | --- |
| `check_key` | `GET buckets.backblaze::AUTHORIZE_URL` with the key (Basic `key_id:secret`). Keeps the answer's `authorizationToken` for `lock`, and drops it from what it answers. | `{"answer": "authorized", "value": <the JSON, without authorizationToken>}`; `failed` on 401 or another error. |
| `lock` | `buckets.backblaze::list_buckets(authorization, dest.bucket)`: `POST <apiUrl>/b2api/v4/b2_list_buckets`, `Authorization: <authorizationToken>`. | `{"answer": "buckets", "value": <the JSON>}`. |
| `list_source` `{prefix, start_after?, cursor?, limit}` | The source binding's `list({prefix, startAfter, cursor, limit})`. | `{"answer": "listed", "objects": [{"key", "size", "etag"}], "next": <cursor if truncated, else null>}`. |
| `list_dest` `{prefix, token?, limit}` | `buckets.s3::list_objects` (ListObjectsV2) of the destination, read with `parse_list_objects`. | `{"answer": "listed", "objects": [{"key", "size"}], "next": <NextContinuationToken or null>}`. |
| `head` `{keys}` (at most 50) | `buckets.s3::head_object` of each destination key (concurrently is fine); `404` is absent. Another status fails the batch, its reason naming B2's status and, when B2 sends them, its `x-amz-error-code` and `x-amz-error-message` headers. | `{"answer": "heads", "objects": [{"key", "size": <content-length>, "sha256": <x-amz-meta-sha256, if any>}]}`, naming only the keys found. |
| `put` `{source_key, dest_key, size, etag?, if_none_match}` | Reads the source object (`get(source_key, {onlyIf: {etagMatches: etag}})`); if it is gone, or not `size` bytes, answers `source_changed`. Hashes it (`buckets.s3::sha256_hex`), then `buckets.s3::put_object(dest_key, size, Payload::Sha256(h), [("sha256", h)], if_none_match, keys)` and sends the bytes. | `{"answer": "put", "sha256": h}`; on `412`, `{"answer": "exists"}`; `{"answer": "source_changed", "size": <now, or absent if gone>}`. |
| `create_multipart` `{dest_key, if_none_match}` | `buckets.s3::create_multipart_upload(dest_key, [], if_none_match, keys)`, read with `parse_initiate_multipart`. | `{"answer": "created", "upload_id"}`; on `412`, `{"answer": "exists"}`. |
| `put_part` `{source_key, etag?, dest_key, upload_id, part, offset, length, last, sha_state}` | Reads `length` bytes from `offset` of the source (`get(source_key, {range: {offset, length}, onlyIf: {etagMatches: etag}})`; `source_changed` if it is not the object listed). Takes them into `sha_state` (`transfer::ChainDigest`, `{"state": [8 words], "bytes": n}`): `update` for a part that is not `last`, `finish` for the last. Sends them with `buckets.s3::upload_part(dest_key, upload_id, part, length, Payload::Sha256(<the part's SHA-256>), keys)`; the ETag is read with `etag_of`. | `{"answer": "part_put", "etag": <as B2 gave it>, "sha_state": <after the part>}`, or for the last part `{"answer": "part_put", "etag", "sha256": <the object's>}`. |
| `complete` `{dest_key, upload_id, parts: [{number, etag}]}` | `buckets.s3::complete_multipart_upload(dest_key, upload_id, [(number, etag)], keys)` with the body it returns; the answer read by `parse_complete_multipart` (an `<Error>` with status 200 is a failure). | `{"reply": "done"}`. |
| `abort` `{dest_key, upload_id}` | `buckets.s3::abort_multipart_upload(dest_key, upload_id, keys)`; `404` (`NoSuchUpload`) is done. | `{"reply": "done"}`. |

A host answers each effect once; if its isolate is lost, it resumes the snapshot and the run
asks the same effect again (the same part with the same `sha_state`).

## Limits

- One effect at a time (a HEAD batch of 50 is one): about four requests per small object
  (HEAD, put, verifying HEAD; listing pages besides).
- A part is held in memory by the host: 16 MiB, more only for objects over about 160 GB.
- The comparison lists both buckets whole under their prefixes, once per shard.
- The report keeps up to 10,000 conflicts, failures and multipart lines each; past it, only
  counted.

## Unconfirmed (to check live before exporting)

- B2 does not honour `if-none-match: *`: a PutObject carrying it is answered `501
  NotImplemented` ("A header you provided implies functionality that is not implemented"),
  seen on the first live export. Since 0.1.1 the run asks every write without it.
- That B2 keeps `x-amz-meta-sha256` and answers it on HEAD (a single put that does not verify
  is counted failed, and its object is left as it is).
- A `create_multipart` whose answer is lost with its isolate is asked again: the first
  upload, if B2 made it, is left unfinished (B2 drops unfinished uploads only when a person or
  a lifecycle rule cancels them).
- R2's `startAfter` with a listing that puts a key after a longer one it begins: a resume may
  pass over such a key; the comparison then counts it missing, and a run without `resume`
  copies it.

## Deferred

- The runtime half: the executor's run of an approved `start`, the console view and the CLI
  (phase E3).
