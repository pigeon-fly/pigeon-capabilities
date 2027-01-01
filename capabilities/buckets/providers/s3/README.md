# pigeon-buckets-s3

S3-compatible requests: SigV4 signing, presigned links, request plans and XML answers.

Component `buckets.s3`, layer 2 (Provider), depending on `buckets`. Sans I/O: it builds signed
requests a host sends as they are and reads the answers. Path-style addressing only. The
signing time is `Env`'s.

- `sign` (AWS Signature Version 4; checked against AWS's documented GET, PUT and
  sub-resource examples), `canonical_request`, `presign_get` (1 to 3600 s) and `presign_url`,
  `uri_encode`, `object_path`, `query_string`, `amz_date`.
- `Payload`: what a body is signed as, its `x-amz-content-sha256`: `Empty`, `Unsigned`
  (`UNSIGNED-PAYLOAD`) or `Sha256` (hashed beforehand; `Payload::of`).
- `Request { method, url, headers }` builders: `list_buckets`, `list_objects`,
  `list_versions`, `head_object`, `get_object` (with a range). A request holds a signature,
  never the secret. Reads sign only `host` and `x-amz-*`: a range's `range` header is sent
  unsigned (0.1.3), since a proxy on the way may drop it and the provider would then refuse
  a signature that names it.
- Write builders, each checked before it is signed (`buckets.s3.header`, `.part`, `.key`):
  `put_object` (a length, a payload, user metadata as `x-amz-meta-*` through `meta_headers`,
  and `if-none-match: *` on request), `create_multipart_upload` (`POST ?uploads`),
  `upload_part` (parts 1 to 10000, at most 5 GiB each), `complete_multipart_upload` (the
  request and its body, `complete_body`, signed with the body's SHA-256; parts ascending),
  `abort_multipart_upload` and `list_parts` (after a marker).
- Readers: `parse_list_buckets`, `parse_list_objects` (entities and numeric references
  decoded), `versions_empty`, `parse_head_object` (its own HTTP-date reader, no date crate),
  `parse_error`; `parse_initiate_multipart` (the upload id), `parse_complete_multipart` (the
  ETag; an `<Error>` body answered with status 200 is an error), `parse_list_parts` (parts
  and the next marker) and `etag_of` (an answer's `etag` header, as given).
- `Source { account, endpoint, region, bucket, prefix }`: a run's source, as each provider
  binds it; `narrow` (a prefix within the approved one) and `probe_in_scope` (a one-key probe
  listing stayed in scope).
- Throttles (0.1.4, `throttle`): `answer_problem(status, body, retry_after, now_ms)` makes an
  answer that asks for fewer requests (`503 SlowDown`, as B2's "Your account has made too many
  requests", any `503` or `429`, or a code of `THROTTLE_CODES` such as `TooManyRequests`) a
  `buckets.s3.slow_down` problem carrying its `Retry-After` (`retry_after_ms`: seconds or an
  HTTP date) as `Next::Retry`, and any other a `buckets.s3.answer` one; `throttled` tells
  them apart. `throttle_wait` is the wait before a throttled try: full jitter, 1 s up to 2 s
  doubled per try, at most 120 s, never under the `Retry-After` (at most 300 s). A host that
  reads no headers passes none.
- Object Lock retention (0.1.5, `retention`), for a dehydrated space's backup:
  `put_object_retention(env, endpoint, bucket, key, version_id, retain_until_ms, keys)` →
  `(Request, body)`: `PUT ?retention` (and `versionId`), GOVERNANCE until the time, which is
  after now (else `buckets.s3.retention`). Only GOVERNANCE is ever set, and
  `x-amz-bypass-governance-retention` is never sent, so no request built here can shorten
  or lift a lock. `get_object_retention` (`GET ?retention`). `parse_object_retention(status,
  xml, retry_after, now_ms)` → `Option<Retention { mode, retain_until_ms }>`: a `404
  NoSuchObjectLockConfiguration` (B2: `ObjectLockConfigurationNotFoundError`) or a `<Retention>` without a mode is `None`; an unknown
  mode or an unreadable date is `buckets.s3.answer`, never a lock; any other non-2xx goes
  through `answer_problem` (throttles are `buckets.s3.slow_down`), as does
  `parse_put_retention`'s. `parse_head_lock(headers)` → `HeadLock { lock_mode,
  retain_until_ms, legal_hold, meta }` from a HEAD's `x-amz-object-lock-*` and
  `x-amz-meta-*` headers (names without the prefix, lowercased: `sha256`).
  `never_shortens(current, wanted_until_ms, now_ms)` → `Decision::Keep` (locked, either mode,
  until then or later) or `Decision::Set { retain_until_ms }` (no lock, an ended one, or a
  shorter GOVERNANCE one: lengthening needs no bypass); a shorter live COMPLIANCE lock is
  refused, since only COMPLIANCE lengthens it and this crate never sets it.
- Checksum: PutObjectRetention carries `Content-MD5`, the body's MD5 in base64. S3's API
  reference marks it required for this call, and B2 follows S3's API; `x-amz-checksum-sha256`
  is not documented for this call by B2, so it is not relied on. The body is signed through
  `x-amz-content-sha256` as well. The MD5 is the crate's own (`md5`, RFC 1321's test suite;
  `content_md5`), so no dependency is added; it is never used for anything that must resist
  tampering.
- Tools, with fixtures: `request` (also `put_retention`, `get_retention`), `presign`, `parse`
  (also `retention`, `retention_set`, and `head` with its optional `headers`: lock and
  metadata), `retention` (`never_shortens`).

## Unconfirmed (to check live)

The write requests follow S3's documentation; none has been sent to Backblaze B2 yet, so these
stay to be checked against a live bucket before `buckets.export` relies on them:

- whether B2 honours `If-None-Match: *` on PutObject (a `412` when the key exists), and on
  CreateMultipartUpload or only at completion, or ignores it;
- whether B2 accepts `UNSIGNED-PAYLOAD` for UploadPart (and PutObject) over HTTPS;
- that `x-amz-meta-*` names and values round-trip: lowercased names, and the values HEAD
  answers;
- whether B2 counts 5 GiB or 5 GB as the largest part and put (`MAX_PUT` is S3's 5 GiB).
- that B2 takes `Content-MD5` on PutObjectRetention as S3 does (and whether it also accepts
  `x-amz-checksum-sha256` there), answers GetObjectRetention of a never-locked file with
  `404 NoSuchObjectLockConfiguration`, and writes `x-amz-object-lock-retain-until-date` as
  RFC 3339 (an HTTP date reads too).
