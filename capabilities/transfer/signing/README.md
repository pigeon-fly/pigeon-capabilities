# pigeon-transfer-signing

Signed transfer requests and run grants: HMAC over method, path, time and body digest.

Component `transfer.signing`, layer 2 (Part). Ported from the platform's `ingest/protocol.rs`
and the grant of `ingest/managed_destination.rs`; time comes from `Env`.

- `sign(env, method, path, body, key) -> "t=<ms>,v1=<hex>"`, `verify(env, header, …)`,
  `verify_digest` (a claimed digest before a large body), `message`, `SIGNATURE_HEADER`,
  `MAX_SKEW_MS` (60 s). Problems: `transfer.signing.{malformed, stale, mismatch, key}`.
- `Grant { instance, run, issued_ms, expires_ms, dry_run, max_bytes, max_objects }`
  (`instance` on the wire, `space` in Rust), `Grant::check(now)`, `issue(env, grant, key)`,
  `verify_grant(env, token, key, space)`; `valid_run`.
- Tools, with fixtures: `message`, `grant`.

## Deferred

- Grants for delegation (P6's approvals grants) are not these: these bound one run's writes
  to the destination.
