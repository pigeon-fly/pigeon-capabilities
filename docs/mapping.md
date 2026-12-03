# Mapping: the platform's capabilities into this repository

Status: **draft** (2026-12-03). Read from the platform's own declarations (`capabilities_versions`:
the catalogue of 25 capabilities and 47 declared components) and its source. Nothing moved.

How to read this:

- **Moves here** is the pure code (it parses, checks, plans, renders or decides) and the path it
  takes in this repository. "Pure" was judged by a quick scan: the file never uses `worker`,
  `Env` or a capability `Context`. Each file is confirmed when it moves.
- **Stays in the host** is the code that does I/O: Cloudflare APIs, bindings, storage, the
  network, secrets, sessions. It stays in the platform (or the CLI) and calls what moved.
- **Extract** marks a host file with pure logic inside it, which has to be pulled apart before it
  can move.
- Line counts are rough; they show scale.

By the same scan, about 42,000 lines of the platform's capability and Worker crates are pure
already, against about 112,000 that do I/O. That excludes the pure crates (`email`, `blog`,
`timeline`, `branding`, `landing`: about 11,600) and `pigeon-core`'s pure modules (about 9,800).

## Domains used

| Domain | What it's about |
|---|---|
| `email` | mail: MIME, providers (IMAP, Proton), import, receiving |
| `buckets` | the person's object storage at other providers: S3 protocol, provider quirks, import |
| `content` | what pigeon keeps, whatever it came from: addresses, dedupe, manifests, archives, browse |
| `transfer` | moving bytes into a space: frames, multipart publishing, signing |
| `web` | rendered pages: templates, site config, redirects, mounts |
| `spaces` | a space's record, plan, layout, tenancy, retirement (the platform's `instances`) |
| `catalogue` | what capabilities exist, where they run, their options and settings |
| `architecture` | the drawn model of a space: scan, layout, draw, check |
| `identity` | people, passkeys, OAuth, membership |
| `approvals` | what waits for a passkey, grants and delegation |
| `policy` | the policy file, the public-mirror privacy scanner |
| `git` | objects, packs, merge, rebase, history, landing, the changelog |
| `ci` | job classes, CI config, routing, job state |
| `models` | model calls: request shaping, streaming, caching, billing, pricing |
| `agents` | coding-agent sessions: budgets, limits, prompts, transcripts |
| `cloud` | cloud providers' APIs as data: provider catalogue, IAM, redaction |
| `kit` | versions and pins, the `Pure` and `Machine` traits, fixtures |

`storage` was the earlier draft's name for `buckets`. It was chosen to keep the platform's
connector names, but those are really `data.read.backblaze`, `data.read.scaleway` and
`data.read.digitalocean`, so no name fits unchanged either way. `buckets` says what it is.

## Templates (`pigeon-sites`)

| Component | Version (serves) | Moves here | Stays in the host |
|---|---|---|---|
| template `blog` | 2.0.2 (2.0.2, 1.0.0) | `src/blog` (3.5k) → `web/templates/blog`, released as `blog-v1.0.0` and `blog-v2.0.2`; `TEMPLATES` goes | — |
| template `timeline` | 1.0.2 | `src/timeline` (2.6k) → `web/templates/timeline` | — |
| template `branding` | 1.1.0 | `src/branding` (3.1k, the `branding@1` part) → `web/templates/branding` | — |
| template `fly` | 1.2.0 | the `fly@1` part of `src/branding` → `web/templates/fly` (split from `branding`) | — |
| template `landing` | 1.1.0 | `src/landing` (1.2k) → `web/templates/landing` | — |
| capability `sites` | 1.0.0 | `sites/src/templates.rs` (500, selecting a template by pin) → `web/core`, replaced by `carried!` | `deploy`, `mount`, `public`, `queued`, `context` |

## Data (`data`, `data-ingest`, `data-email`, `data-ingest-email`, connectors)

| Component | Moves here | Stays in the host |
|---|---|---|
| `data` 2.0.0 (the data store) | `ingest/datastore.rs` (1.5k), `datastore_stats`, `index.rs`, `unchanged.rs` → `content/core`; `browse.rs`, `browse_run.rs` → `content/browse`; `archive_delete.rs` (1.5k) → `content/retention` | `data_store.rs`, `data_browse.rs`, `data_archive_delete.rs` (extract the plans), the Data Worker's `store`, `browse*` |
| `data.read.backblaze`, `.scaleway`, `.digitalocean` (connectors) | `capabilities/data_read/scope.rs` → `buckets/core` (read scopes); `cloud/s3api.rs` signing and listing (extract) → `buckets/providers/s3`; `ingest/scaleway.rs`, `ingest/backblaze.rs`, `capabilities/ingest/scaleway_source.rs` → `buckets/providers/{scaleway,backblaze}`; DigitalOcean Spaces settings → `buckets/providers/digitalocean` | the `data_read_*` tools, credentials, `ingest/net.rs`, `probe.rs` |
| `data-ingest` 2.0.0 (bucket import) | `ingest/engine.rs` (4.7k) → `buckets/import` (as a machine); `decide`, `shard`, `estimate`, `admission`, `timing`, `metrics`, `watch` → `buckets/import`; `manifest.rs`, `audit.rs`, `container_job.rs` → `content/manifest`; `archive.rs`, `transform_links.rs` → `content/archive`; `capabilities/ingest/{declaration,hosts}.rs` → `buckets/import` (run declarations) | `ingest.rs`, `connections`, `*_compute.rs`, `ingest-runner` (the container host), Scaleway and DigitalOcean compute |
| `data-email` 2.0.0 (receiving mail) | `data-worker/mail.rs` (730) → `email/receive`; `src/email` (1.1k) → `email/core` | `capabilities/email.rs` (Email Routing, forwarding, addresses), the Data Worker's `mail_large*`, `mail_reparse` |
| `data-ingest-email` (historical import) | `ingest/mail_backfill/imap.rs` (290) + the Data Worker's session logic (extract from `mail_backfill_imap.rs`) → `email/providers/imap`; `mail_backfill_manifest.rs` (extract) + `mail-export-manifest.py` → `email/providers/protonmail` (export); `mail_backfill.rs` (extract the run) → `email/import`; `ingest/mail_digest.rs` → `email/core` | the Data Worker's transport (`connect()`), storage and alarms; `mail_import.rs` routes; `capabilities/mail_backfill.rs` |
| upload paths (in `data`) | `ingest/protocol.rs` → `transfer/core`; `immutable_multipart.rs` (930) → `transfer/multipart`; `managed_destination.rs` → `transfer/destinations`; `source_credentials.rs` → `buckets/core` (credential shapes, no secrets) | the Data Worker's `mail_import`, `immutable_multipart`, `managed_dest` routes |

`pigeon-cli`'s `mail-sync` and run engine also land in `email/providers/imap` and `email/import`
(see design.md, "Order").

## Spaces and their setup

| Component | Moves here | Stays in the host |
|---|---|---|
| `instances` 1.1.0 | `instances/record.rs` (1.5k) → `spaces/core`; `plan.rs` (1.8k), `data_plan.rs` (1.6k), `layout.rs` → `spaces/plan`; `retire.rs` → `spaces/retire`; `tenancy/moving.rs` → `spaces/tenancy`; `tools.rs` (tool shapes) → `spaces/core` | `instances.rs`, `*_apply`, `account_move`, `zone_move`, `rename*`, `publishing`, the JS site and mount Workers |
| installed `instances.site_worker` 1.1.0 | — (it's code installed into a space's account, uploaded by the host) | `instances/site_worker.js` |
| `redirects` | `instances/redirects.rs` → `web/redirects` | the record writes |
| `multi-instance` | uses `spaces/*` | listing, creating, linking, retiring |
| `linked` 1.0.0, `linked.cloudflare` | — (mostly OAuth and account calls) | `linked.rs` (extract the scope rules → `identity/oauth`) |
| `architecture` 1.1.0 | `architecture/{scan,layout,draw,check,inventory}.rs` (3.2k) → `architecture/{scan,layout,draw,check}` | `architecture.rs` (reads manifests and records) |
| `console` (plumbing) | `console/options.rs` (1.4k), `platform_settings.rs` → `catalogue/options`; `catalogue.rs` (910) → `catalogue/core`; `row_text.rs` → `catalogue/core` | pages, sessions, writes, `options_read` |
| `versioning` (plumbing) | `pigeon_core::versions` (580) → `kit` | `versioning.rs` (the tools) |
| `public_host`, `split`, `dispatch` (plumbing) | — | all (routing and dispatch) |
| `observability` 1.2.0 | (extract) query building and summaries → `cloud/observability` | `observability*`, `cost.rs`, `expiry.rs` |
| `jobs` | (extract) job rows and their states → `content/manifest` | `jobs.rs`, `jobs_audit.rs` |
| `mcp-federation` | (extract) grant matching → `approvals/grants` | `federation.rs` |

## People, access and approvals

| Component | Moves here | Stays in the host |
|---|---|---|
| `users` 1.0.0 | (extract) user and link rules → `identity/core`; `membership.rs` roles (extract) → `identity/membership` | `users.rs` (4.4k), `users/*` migrations |
| `passkeys` (plumbing) | `pigeon_core::webauthn` verification (extract the pure part) → `identity/passkeys` | ceremonies, storage |
| `site_passkeys` 1.0.0 | (extract) visitor scope rules → `identity/passkeys` | `site_passkeys/*` |
| `oauth` (plumbing) | `pigeon_core::oauth` (PKCE, metadata, redirect rule) + `pigeon-cli`'s client side → `identity/oauth` | `/oauth/*` routes, `portal_oauth.rs` |
| `secrets` 1.0.0 | — | all (Secrets Store) |
| `proxy` 1.0.0 | `proxies/cf_proxy.rs` allow-list rules (extract) → `policy/proxy` | issuing and revoking credentials |
| `approvals` 1.0.0 | `pigeon_core::{approval, approval_grant}` (1.1k) → `approvals/core`, `approvals/grants`; `cards/steps.rs` text → `approvals/cards` | `approvals.rs`, `approver.rs`, `grants.rs`, `delegates.rs` |
| `policy` 1.0.0 | `pigeon_core::{policy, policy_file}` (550) → `policy/core` | `policy.rs` (the tool) |
| privacy (in `policy` and the mirror) | `pigeon_core::privacy` (1.1k) → `policy/privacy` | `privacy.rs`, `privacy_lists.rs` (records, passkey writes) |

## Code and delivery

| Component | Moves here | Stays in the host |
|---|---|---|
| `source` 1.0.0 | `pigeon_core::{gitobj, pack, patch, history, tarball, bundle}` (2.4k) → `git/core`, `git/history` | `source/*`, `repository`, `artifacts` |
| `land` 1.0.0 | `land/{lanes,state,digest}.rs` (2k) + `pigeon_core::lanes` → `git/land` (a machine); `pigeon_core::{merge3, rebase}` (1.1k) → `git/merge`, `git/rebase` | `land.rs`, `land/{merge,watch}.rs`, the Lander object |
| `mirror` 1.0.0 | `history_rewrite.rs` plans (extract) → `git/history` | `mirror.rs`, pushes |
| `changelog` 1.0.0 | `pigeon_core::changelog` (170) → `git/changelog` | `changelog.rs` |
| `github` 1.0.0 | — | all (GitHub App) |
| `ci` 1.0.0, `ci.containers`, `ci.buildkite` | `ci/{class,config,route,state}.rs` (770) → `ci/core`; `ci/buildkite/ios.rs` → `ci/providers/buildkite`; `pigeon_core::buildkite_setup` (500) → `ci/providers/buildkite` | `gateway`, `scheduler`, `containers`, `notify`, `output` |
| `apple` 1.0.0 | `ci/buildkite/ios.rs` covers the build steps; `pigeon_core::apns` payloads (250) → `cloud/apns` | `apple.rs` (App Store Connect, signing) |

## Models, agents and cloud

| Component | Moves here | Stays in the host |
|---|---|---|
| `models` 1.1.0 (serves 1.1.0, 1.0.0) | `models/{turn,stream,openai,cache,jobs,capabilities}.rs` (1.9k) → `models/core`, `models/providers/{anthropic,openai}`; `billing.rs`, `daily.rs` + `pigeon_core::model_prices` → `models/billing` | `anthropic.rs` calls, `runner.rs`, `platform_gateways.rs`, the gateway Worker |
| `ai-agents` 1.0.0 | `ai-agents/{budget,estimate,limits,preflight,models}.rs` (2.1k) → `agents/budget`; `prompts`, `tools`, `transcript`, `handoff`, `branches`, `run`, `probe` (3k) → `agents/core` (the session as a machine) | `object.rs`, `sandbox.rs`, `service.rs`, the Worker |
| `cloud` 1.0.0 | `cloud/provider.rs` → `cloud/core`; `redact.rs`, `iam.rs` rules (extract) → `cloud/core`; `s3api.rs` → `buckets/providers/s3` (above) | `transport`, `link`, `slots`, `sink`, `tools`, compute |
| `digitalocean` 1.0.0 | Spaces settings → `buckets/providers/digitalocean`; Droplet sizes and plans (extract) → `cloud/providers/digitalocean` | `digitalocean/*`, `cloud/digitalocean_*` |

## Stays entirely in the platform

Routing and dispatch (`public_host`, `split`, `dispatch`), `secrets`, `github`, `linked`'s
account calls, `ledger`, `remote`, the console's pages and sessions, the Lander's Durable Object,
the gateways (model, CI, cloud), and every Worker's `lib.rs`. These are hosts: they hold
bindings, secrets and sessions, and call what moved.

## The result, as a tree

```
capabilities/
  email/      core  receive  import  providers/{imap, protonmail}
  buckets/    core  import  providers/{s3, backblaze, scaleway, digitalocean}
  content/    core  browse  manifest  archive  retention
  transfer/   core  multipart  destinations  signing
  web/        core  redirects  templates/{blog, timeline, branding, fly, landing}
  spaces/     core  plan  retire  tenancy
  catalogue/  core  options
  architecture/  scan  layout  draw  check
  identity/   core  membership  oauth  passkeys
  approvals/  core  grants  cards
  policy/     core  privacy  proxy
  git/        core  history  merge  rebase  land  changelog
  ci/         core  providers/buildkite
  models/     core  billing  providers/{anthropic, openai}
  agents/     core  budget
  cloud/      core  observability  apns  providers/digitalocean
```

One name changes with the move, and needs a changelog entry in the platform: the connectors
`data.read.<provider>` become `buckets.<provider>`. The `fly` template keeps its name but gets
its own crate, `pigeon-fly-template` (it ships inside `pigeon-branding` today).

Every other component keeps its name or is new: `email.imap`, `buckets.import`,
`spaces.plan` and the rest did not exist before.
