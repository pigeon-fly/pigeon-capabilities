# pigeon-cloud-tokens

The short-lived Cloudflare tokens an account's executor mints for each approved plan
(docs/plan.md, "Minted keys (N5)"): what the plan's steps need, the body that mints it, its
name, and the decisions over the account's token list. Pure: the host holds the parent key
(whose only permission is to create API tokens), lists the permission groups and tokens, mints,
applies and revokes.

Component `cloud.tokens`, layer 2 (Part): `mint_body`, the permission-group lookup by name and
scope, the `minted` name parser, the sweep and the soft ceiling, and the permissions each step
needs.

- `needs(steps, account, zones) -> Needs`: per `spaces.plan` step (`step_groups`, an exhaustive
  match), the permission groups by API name at account scope and on the zones it touches, each
  touched zone with `Zone Read`. A step that names a hostname or route pattern
  (`detach_domain`, `remove_route`) finds its zone in `zones`, or is refused. Ids are 32 hex
  digits, so a resource is never a wildcard.
- `Needs::read()`, `Needs::read_for(account, zones)`: what re-planning reads (the Read groups),
  for the read-only token the approved digest is re-planned with.
- `PermissionGroups::parse`, `mint_body(needs, groups, space, digest, ttl_ms, env)`: the body
  of `POST /accounts/{id}/tokens`. A group not listed at its scope is refused, never widened;
  the TTL is 1 to 30 minutes.
- `name(space, digest, at)`, `parse(name)`: `pigeon:<space>:<12 hex of the plan digest>:<RFC 3339>`.
- `sweep(tokens, now)`: pigeon-named tokens that expired or are 30 minutes old (a bucket
  token: 7 days).
  `ceiling(tokens, now, ceiling)`: room under the soft ceiling (300).
- `used`: what an executor keeps of the tokens it mints. `TokenUse` (id, name, purpose,
  expiry, when minted, revoked, the proposal: never the value), `left_behind`; a run's
  `Outcome` (`applied`, `refused` or `failed`, the plan's digest and lines, its log, its tokens); the read
  token's 5 minutes and the plan's token's 15 (`READ_TTL_MS`, `WRITE_TTL_MS`), minted from 5
  seconds back (`skewed`); `parent_key` (the key that mints, refused while unset:
  `cloud.tokens.parent`).
- `proposal`: a proposal as the executor keeps it (`Proposal`: its inputs, the digest and
  lines planned on arrival, its `Status`, the owner's `Approval`, the run's `Outcome`), at most
  `MAX_PENDING` waiting for `PROPOSAL_TTL_MS`; the executor's `Lock` (one run at a time,
  `LOCK_MS`); how long challenges, staged objects and history are kept. A proposal may carry,
  in place of a host plan, a capability write (`write`) or a canonical git write token
  (`git_token`, `GitToken`: its repository, lifetime, and when its proposer claimed it, once).

- `bucket` (plan.md S4): a bucket token, for a job that runs outside the executor (Super
  Slurper's target). `bucket_mint_body(account, bucket, jurisdiction, groups, space, ttl_ms,
  env)`: `Workers R2 Storage Bucket Item Write` (object read and write) on
  `com.cloudflare.edge.r2.bucket.<account>_<jurisdiction>_<bucket>` alone, for the job's
  approved time (1 minute to 7 days, `BUCKET_TTL_MAX_MS`). Named `pigeon-r2:<space>:<time>`
  (`bucket_name`, `parse_bucket`), purpose `bucket`; the sweep revokes it once expired or 7
  days old (not at 30 minutes, as a plan token), and the ceiling counts it. The executor
  revokes it when the job ends. `s3_credentials(id, value)`: R2's S3 credentials of an API
  token, its id and the SHA-256 of its value (Cloudflare's R2 docs, "Get S3 API credentials
  from an API token"); never kept. Unconfirmed live: that the permission groups list the
  group at scope `com.cloudflare.edge.r2.bucket`.

Tools (read): `needs`, `mint_body`, `bucket_mint_body`, `parse_name`, `sweep`, `ceiling`.

| Step | Account | Zone |
|---|---|---|
| `ok`, `keep`, `conflict`, `blocked`, `pending`, `adopt` | — | — |
| `create_bucket` | Workers R2 Storage Write | — |
| `upload_worker`, `upload_capability_worker`, `enable_workers_dev`, `disable_workers_dev` | Workers Scripts Write | — |
| `upload_worker` that names a container | Workers Scripts Write, Workers Containers Write | — |
| `attach_domain` (zone id), `detach_domain` (by hostname) | Workers Scripts Write | Workers Routes Write, DNS Write |
| `add_dns`, `remove_dns` | — | DNS Write |
| `add_route` (zone id), `remove_route` (by pattern) | — | Workers Routes Write |
| `register_client`, `remove_client`, `add_relying_party`, `remove_relying_party` | — (the host's) | — |
| `enable_email_routing`, `disable_email_routing` | — | Zone Settings Write, DNS Write |
| `set_mail_rule`, `remove_mail_rule` | — | Email Routing Rules Write |
| `add_destination`, `remove_destination` | Email Routing Addresses Write | — |

| `artifacts` (a host step): namespace, repository, fork | Artifacts Edit | — |
| `artifacts` (a host step): Queue, consumer, subscription | Queues Write | — |

A space whose repository is in Artifacts also reads Artifacts Read and Queues Read
(`READ_ARTIFACTS`); its git tokens are made on Artifacts Edit, `main`'s tip read on Artifacts
Read (`cloud.cloudflare`'s `machine::git`).

Re-planning reads Account Settings, Workers Scripts, Workers R2 Storage and Email Routing
Addresses on the account, and Zone, DNS, Workers Routes, Zone Settings and Email Routing Rules
on each zone (all Read).

## Deferred

- The executor's calls (list, mint, read, revoke), the sweep's schedule and the bootstrap
  upload's key: the host's, until the executor is a machine (plan.md, H2).
- Per-call checks of what a minted token is used for (`policy/proxy`'s map) stay there.
