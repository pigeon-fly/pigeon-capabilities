# pigeon-buckets-backblaze

Backblaze B2 as a source and a destination: connections, their scoped keys, and the run's
buckets.

Component `buckets.backblaze`, layer 2 (Provider), using `buckets.s3`.

## As a source

- `Source { name, region, bucket, prefix }`: `validate`, `endpoint`, `bind(narrowed)` → the
  run's `buckets.s3` source.
- `AUTHORIZE_URL` and `check_authorization(source, answer)`: the host calls B2's native
  authorization with the key (Basic auth, no redirect) and passes the JSON; only a key that
  lists and reads exactly the bucket and prefix, and can do nothing else, passes
  (`read_scope`). An S3 listing proves access, not that the key cannot write.
- Tools, with fixtures: `bind`, `check_key`.

## As a destination

- `Destination { name, region, bucket, prefix }` (a source's rules,
  `buckets.backblaze.destination`): `validate`, `endpoint`, `bind()` → the bucket and prefix
  an export writes to, as a `buckets.s3` `Source` (the address type; nothing is read from it).
- `check_write_authorization(dest, answer, allow_delete)` (`buckets.backblaze.write_key`) on
  the same authorization answer: the key must be restricted to exactly the bucket, with its
  `namePrefix` exactly the destination's (a wider one could write outside it; a narrower one
  cannot list or write all of it), hold every one of `WRITE_CAPABILITIES` (`listBuckets`,
  `listFiles`, `readFiles`, `writeFiles`), and nothing but them and `READ_CAPABILITIES`.
  `deleteFiles` passes only with `allow_delete`; `REFUSED_CAPABILITIES` (governance bypass,
  retention and legal-hold writes, bucket and key management, sharing, bucket encryption,
  replication and notification writes) and any capability this crate does not know never
  pass. Each problem names the missing or extra capabilities (in `data` too), never the key
  or token.
- Object Lock, sans I/O (`buckets.backblaze.lock`): `list_buckets(answer, bucket)` → a
  `Request { method, url, body }` for B2's native `b2_list_buckets` (v4) for one bucket, at
  the authorization answer's `apiUrl` (only `https://*.backblazeb2.com`) with its
  `accountId`; the host adds `Authorization` with the session token, which the request never
  holds. `parse_lock(answer, bucket)` → `Lock { enabled, readable, default_retention:
  Option<Retention { mode, days }> }` from `fileLockConfiguration`; a year is 365 days. A
  configuration the key may not read is `readable: false`, not a problem.
- Tools, with fixtures: `bind_destination`, `check_write_key`, `lock_request`, `lock`.

## Unconfirmed (to check against a live key before an export runs)

- The exact capability names B2 answers for a write key (taken from B2's documentation:
  `writeFiles`, `deleteFiles`, `bypassGovernance`, `writeFileRetentions`, …), and whether a
  key made for one bucket answers `allowed.buckets` as a one-element list in v4, as a source
  key does.
- The shape of `fileLockConfiguration` in `b2_list_buckets` v4: `isClientAuthorizedToRead`,
  `value.isFileLockEnabled`, `value.defaultRetention.mode` (lowercase `governance` or
  `compliance`, or null) and `period { duration, unit }` (`days` or `years`, or null); and
  that `apiInfo.storageApi.apiUrl` and the top-level `accountId` are where v4 puts them.
