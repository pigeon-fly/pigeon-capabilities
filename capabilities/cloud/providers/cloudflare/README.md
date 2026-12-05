# pigeon-cloud-cloudflare

Cloudflare's API as a space's host uses it, as data: zones and DNS, Workers routes, Workers
(scripts, workers.dev, custom domains, uploads, secrets, cron triggers), R2 buckets and
objects, Email Routing (settings, rules, forward destinations) and the account's API tokens
(permission groups, list, mint, revoke).

Component `cloud.cloudflare`, layer 2 (Provider). Moved from the two hosts' copies of the same
client (docs/plan.md, H1).

- `Account::<endpoint>` answers a `Call` (one request and how its answer reads) or a `List`
  (a paged request, by page number or cursor, and how each page reads). A host sends the
  request with its token and hands the answer back; nothing here does I/O.
- Absence is an answer where it is one: a 404 reads as none for the workers.dev subdomain,
  Email Routing, objects, and a token already revoked.
- Messages name the call as `METHOD path` with the account id replaced (`redact`).
- `Token` and `Secret` never print; a secret leaves only in a request's body.
- `multipart` encodes an upload for a transport that sends bytes, with a boundary made from
  the parts, never a fixed string (a Worker that uploads itself would hold it).

## Deferred

- The requests as effects of `spaces.plan`'s machines (H2); the transports themselves are
  `runtime/transport`'s.
