# pigeon-buckets-s3

S3-compatible requests: SigV4 signing, presigned links, request plans and XML answers.

Component `buckets.s3`, layer 2 (Provider), depending on `buckets`. Sans I/O: it builds signed
requests a host sends as they are and reads the answers. Path-style addressing only. Ported
from the platform's `core/s3.rs` and `cloud/s3api.rs`; the signing time is `Env`'s.

- `sign` (AWS Signature Version 4; checked against AWS's documented example), `presign_get`
  (1 to 3600 s) and `presign_url`, `uri_encode`, `object_path`, `query_string`, `amz_date`.
- `Request { method, url, headers }` builders: `list_buckets`, `list_objects`,
  `list_versions`, `head_object`, `get_object` (with a range). A request holds a signature,
  never the secret.
- Readers: `parse_list_buckets`, `parse_list_objects` (entities and numeric references
  decoded), `versions_empty`, `parse_head_object` (its own HTTP-date reader, no date crate),
  `parse_error`.
- `Source { account, endpoint, region, bucket, prefix }`: a run's source, as each provider
  binds it; `narrow` (a prefix within the approved one) and `probe_in_scope` (a one-key probe
  listing stayed in scope).
- Tools, with fixtures: `request`, `presign`, `parse`.
