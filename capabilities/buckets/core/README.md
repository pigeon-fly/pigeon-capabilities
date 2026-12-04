# pigeon-buckets

Storage accounts, their scopes, listings and keys: what a space may read from a bucket.

Component `buckets`, layer 1 (Core). Hosts do the I/O; this crate says what may be read and
checks what came back. Ported from the platform's `capabilities/data_read.rs`,
`data_read/scope.rs` and `ingest/connections.rs`.

- `Account` (`scaleway`, `digitalocean`, `backblaze` constructors; `id`, `binding`,
  `bucket_allowed`), `Provider`, `Mode`, `validate`, `find`, `find_for`.
- `Profile` → `Scope`: one bucket under one prefix; `key`, `listing_prefix`,
  `filter_listing` (a provider's page kept to the exact prefix, made space-relative).
- `PageScope::encode`/`decode`: a provider's continuation token, HMAC-bound to the space, the
  scope and the listing (the platform's v1 format, so its tokens read).
- `Listing`, `Object`, `Bucket`: one shape for every provider.
- `Keys` (redacted `Debug`, never serialized) and `parse_keys`.
- `valid_name` (connections) and `provider_refusal` (status, code and region only).
- Tools, with fixtures: `accounts`, `scope`, `refusal`.
