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
  `namePrefix` exactly the destination's (a wider one could reach outside it; a narrower one
  cannot reach all of it), hold every one of `WRITE_CAPABILITIES` (`listBuckets`,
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

## The lock key (0.1.2)

Dehydrating a space removes a file's bytes from its own bucket once they are proven in a B2
destination and locked there in GOVERNANCE for at least `LOCK_DAYS` (90). Files written
before the bucket had a default retention hold none, so each is locked on its own
(`buckets.s3`'s `put_object_retention`), with a key apart from the export's write key.

- `check_lock_authorization(dest, answer)` (`buckets.backblaze.lock_key`) on the authorization
  answer: the key is restricted to exactly the destination's bucket, prefix and S3 endpoint
  (the same scope check as a write key's), holds every one of `LOCK_CAPABILITIES`
  (`listFiles`, `readFiles`, `readFileRetentions`, `writeFileRetentions`), and nothing but
  them and `READ_CAPABILITIES`. `LOCK_REFUSED_CAPABILITIES` never pass, nor does a capability
  this crate does not know:
  - `bypassGovernance`: with `writeFileRetentions` it shortens or lifts a GOVERNANCE lock, the
    one pair that undoes what the key is for;
  - `writeFiles`, `deleteFiles`: they touch the files the lock protects (a new version, a hide
    marker, an unlocked version deleted); it also keeps the lock key and the write key apart,
    since the write key refuses `writeFileRetentions`;
  - `writeFileLegalHolds` (it lifts holds as well as sets them), `writeBucketRetentions` (it
    could lower the bucket's default);
  - as for a destination key: `writeBuckets`, `deleteBuckets`, `writeKeys`, `deleteKeys`,
    `listKeys`, `shareFiles`, `writeBucketEncryption`, `writeBucketReplications`,
    `writeBucketNotifications`.
- `check_default_retention(lock, min_days)` (`buckets.backblaze.lock`): `parse_lock`'s answer
  shows Object Lock on and a default retention, of either mode, of at least `min_days`. No
  request here changes a bucket: a key that could would break the lock key's deny-list.
- `parse_file_retention(file)` → `Option<Retention>` (`buckets.s3`'s, so it goes straight
  into `never_shortens`) from a native file answer's `fileRetention` (`b2_get_file_info`, or
  one of `b2_list_file_versions`' files): `mode` and `retainUntilTimestamp` (ms). A retention
  the key may not read, an unknown mode or no time is a problem, never "no lock".
- Tools, with fixtures: `check_lock_key`, `default_retention` (`min_days` 90 unless given),
  `file_retention`.

The owner makes the key and sets the bucket's default with the `b2` CLI (v4), signed in with
a key that may (never one Pigeon holds); `photos-a-backup` and `home-a/` stand for the
destination's bucket and prefix:

```sh
# Object Lock on the bucket, if it is not yet, and a 90-day governance default for new files.
b2 bucket update --file-lock-enabled photos-a-backup
b2 bucket update --default-retention-mode governance --default-retention-period 90d photos-a-backup

# The lock key: retention of exactly the destination's files, nothing else.
b2 key create --bucket photos-a-backup --name-prefix home-a/ pigeon-lock-home-a \
  listFiles,readFiles,readFileRetentions,writeFileRetentions,listBuckets,readBucketRetentions
```

`listBuckets` and `readBucketRetentions` are optional: they let the key read the default
retention (`lock_request`, `default_retention`). Turning Object Lock on cannot be undone.

## Unconfirmed (to check against a live key before an export runs)

- The exact capability names B2 answers for a write key (taken from B2's documentation:
  `writeFiles`, `deleteFiles`, `bypassGovernance`, `writeFileRetentions`, …), and whether a
  key made for one bucket answers `allowed.buckets` as a one-element list in v4, as a source
  key does.
- The shape of `fileLockConfiguration` in `b2_list_buckets` v4: `isClientAuthorizedToRead`,
  `value.isFileLockEnabled`, `value.defaultRetention.mode` (lowercase `governance` or
  `compliance`, or null) and `period { duration, unit }` (`days` or `years`, or null); and
  that `apiInfo.storageApi.apiUrl` and the top-level `accountId` are where v4 puts them.
- For the lock key: that a key with `writeFileRetentions` and no `bypassGovernance` may set and
  lengthen a GOVERNANCE retention through the S3 API's PutObjectRetention, and that
  `b2_get_file_info` v4 answers `fileRetention { isClientAuthorizedToRead, value { mode,
  retainUntilTimestamp } }` with the mode lowercase.
