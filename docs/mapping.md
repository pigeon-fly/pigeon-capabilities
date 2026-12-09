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
| `web` | rendered pages: site config, blocks (content and data), the one template `site` (public sites and the console), routes (zones, hosts and paths, redirects, private paths) |
| `spaces` | a space's record and its resolved catalogue, calls across spaces (federation), lent subdomains (names), and its life: plan, retire, tenancy (the platform's `instances`) |
| `architecture` | the drawn model of a space: scan, layout, draw, check |
| `identity` | people, passkeys, OAuth, membership |
| `approvals` | one approval model for every change: subjects, bundles, approver sets, delegation, cards, the audit record |
| `policy` | the policy (rules over declared attributes), the public-mirror privacy scanner |
| `git` | objects, packs, merge, rebase, history, landing, the changelog |
| `ci` | job classes, CI config, routing, job state |
| `models` | model calls: request shaping, streaming, caching, billing, pricing |
| `agents` | coding-agent sessions: budgets, limits, prompts, transcripts |
| `cloud` | cloud providers' APIs as data: provider catalogue, IAM, redaction |
| `kit` | versions and pins, the wire between Workers, time and randomness as inputs (`env`), one problem type, snapshots across versions, addresses, declarations (with each tool's access and whether it is shareable) and the settings engine, the `Pure` and `Machine` traits, fixtures |

There is no `catalogue` domain. Each capability declares itself in the shape `kit` defines, each
host lists what it carries (its offer), and each space resolves what it runs
(`spaces.catalogue`). See design.md, "Declarations, the catalogue and spaces".

There is no federation capability either. Every call carries an `Address`, and a call into
another space is decided by `spaces.federation`. See design.md, "Federation: every call names a
space".

`storage` was the earlier draft's name for `buckets`. It was chosen to keep the platform's
connector names, but those are really `data.read.backblaze`, `data.read.scaleway` and
`data.read.digitalocean`, so no name fits unchanged either way. `buckets` says what it is.

## Templates (`pigeon-sites`)

None of the five templates moves. Their shared parts become `web/core` and `web/blocks`, the
one template `site` replaces them, and each stays frozen in the platform until no space pins it
(design.md, "Web: one template, built from blocks").

| Component | Version (serves) | Moves here | Stays in the host |
|---|---|---|---|
| template `blog` | 2.0.2 (2.0.2, 1.0.0) | `markdown.rs` → `web/core`; `content.rs`, `pages2.rs`, `feeds.rs` → `web/templates/site` (collections, feeds) and `web/blocks` (`posts`, `article`); `repo.rs`, `site.rs` → `site::convert` (reads `blog@1`, `blog@2` repositories) | `blog@1`, `blog@2` frozen until unpinned, then removed |
| template `branding` | 1.1.0 | `dots.rs`, `typing.rs` → `web/blocks` (`hero` styles `dots`, typing); `pages.rs` tiles and steps → `web/blocks` (`tiles`, `steps`); `repo.rs` → `site::convert` | `branding@1` frozen until unpinned |
| template `fly` | 1.2.0 | `fly1/` hero walks → `web/blocks` (`hero` style `walks`); fly's page → fly's own repository, as blocks | `fly@1` frozen until fly's site moves (first) |
| template `landing` | 1.1.0 | safe links and the no-script rule → `web/core`; `content.rs` → `web/blocks` (`prose`, `links`); `repo.rs` → `site::convert` | `landing@1` frozen until unpinned |
| template `timeline` | 1.0.2 | `model.rs`, `layout.rs`, `html.rs`, `redact.rs` → `web/blocks` (`timeline`); `repo.rs` → `site::convert` | `timeline@1` frozen until unpinned |
| capability `sites` | 1.0.0 | `sites/src/templates.rs` (500, selecting a template by pin) → the host's offer, picked by `spaces.catalogue` | `deploy`, `mount`, `public`, `queued`, `context`, the site migration (stage, verify) |

## Data (`data`, `data-ingest`, `data-email`, `data-ingest-email`, connectors)

| Component | Moves here | Stays in the host |
|---|---|---|
| `data` 2.0.0 (the data store) | `ingest/datastore.rs` (1.5k), `datastore_stats`, `index.rs`, `unchanged.rs` → `content/core`; `browse.rs`, `browse_run.rs` → `content/browse`; `archive_delete.rs` (1.5k) → `content/retention` | `data_store.rs`, `data_browse.rs`, `data_archive_delete.rs` (extract the plans), the Data Worker's `store`, `browse*` |
| `data.read.backblaze`, `.scaleway`, `.digitalocean` (connectors) | `capabilities/data_read/scope.rs` → `buckets/core` (read scopes); `cloud/s3api.rs` signing and listing (extract) → `buckets/providers/s3`; `ingest/scaleway.rs`, `ingest/backblaze.rs`, `capabilities/ingest/scaleway_source.rs` → `buckets/providers/{scaleway,backblaze}`; DigitalOcean Spaces settings → `buckets/providers/digitalocean` | the `data_read_*` tools, credentials, `ingest/net.rs`, `probe.rs` |
| `data-ingest` 2.0.0 (bucket import) | `ingest/engine.rs` (4.7k) → `buckets/import` (as a machine); `decide`, `shard`, `estimate`, `admission`, `timing`, `metrics`, `watch` → `buckets/import`; `manifest.rs`, `audit.rs`, `container_job.rs` → `content/manifest`; `archive.rs`, `transform_links.rs` → `content/archive`; `capabilities/ingest/{declaration,hosts}.rs` → `buckets/import` (run declarations) | `ingest.rs`, `connections`, `*_compute.rs`, `ingest-runner` (the container host), Scaleway and DigitalOcean compute |
| `data-email` 2.0.0 (receiving mail) | `data-worker/mail.rs` (730) → `email/receive`; `src/email` (1.1k) → `email/core` | `capabilities/email.rs` (Email Routing, forwarding, addresses), the Data Worker's `mail_large*`, `mail_reparse` |
| `data-ingest-email` (historical import) | `ingest/mail_backfill/imap.rs` (290) + the Data Worker's session logic (extract from `mail_backfill_imap.rs`) → `email/providers/imap`; `mail_backfill_manifest.rs` (extract) + `mail-export-manifest.py` → `email/providers/protonmail` (export); `mail_backfill.rs` (extract the run) → `email/backfill`; `ingest/mail_digest.rs` → `email/core` | the Data Worker's transport (`connect()`), storage and alarms; `mail_import.rs` routes; `capabilities/mail_backfill.rs` |
| upload paths (in `data`) | `ingest/protocol.rs` → `transfer/core`; `immutable_multipart.rs` (930) → `transfer/multipart`; `managed_destination.rs` → `transfer/destinations`; `source_credentials.rs` → `buckets/core` (credential shapes, no secrets) | the Data Worker's `mail_import`, `immutable_multipart`, `managed_dest` routes |

`pigeon-cli`'s `mail-sync` and run engine also land in `email/providers/imap` and `email/backfill`
(plan.md, P9).

## Spaces and their setup

| Component | Moves here | Stays in the host |
|---|---|---|
| `instances` 1.1.0: the record | `instances/record.rs` (1.5k), `layout.rs` (record layout and migration), `tools.rs` (tool shapes) → `spaces/core`. Reshaped as it moves: `CapabilitySettings`' provider fields (`backblaze`, `team_id`, Scaleway) and `pins` become each capability's `{pin, placement, options}`, checked against declarations; a one-time migration, at a new major | `instances.rs` (the Directory's reads and writes), `rename*`, `publishing` |
| `instances`: plan | `plan.rs` (1.8k), `data_plan.rs` (1.6k) → `spaces/plan` | `*_apply`, `data_apply.rs`, `data_mint.rs`, `data_publisher.rs` |
| `instances`: retire | `retire.rs` (560) → `spaces/retire` | `retiring.rs` (the reads, writes and journal) |
| `instances`: platform subdomains | `plan.rs`'s subdomain steps (`SeenSubdomain`, `subdomain_key`, `upstream_for`), `record::subdomains` → `spaces/names` (leases) and `spaces/plan` (wildcard route, lease table); names generated by `spaces/names` | `instance_subdomains`, `site_origin.js` (the protected origin and its key), `pigeon-sites` forwarding |
| `site_passkeys` and owner passkeys per domain | (extract) per-domain credentials and exact origin checks → `identity/passkeys` | ceremonies, storage |
| `instances`: tenancy | `tenancy/moving.rs` (190) → `spaces/tenancy`; extract the pure parts of `tenancy.rs` (2.5k: reservations, overlaps, slots, profile checks), `tenancy/evidence.rs` (750: evidence checks), `conversion.rs` (730: adoption), `zone.rs` (340: zone reservations), `account_move.rs` (670: `move_problem`, `moved_record`) and `zone_move.rs` (1.2k: snapshot, `portable`, `dns_actions`, batches) → `spaces/tenancy`, about 4–5k lines in all | `tenancy/secret_write.rs`, provider reads for evidence, the Directory's move writes, the copy and recreate applies |
| installed `instances.site_worker` 1.1.0 | — (it's code installed into a space's account, uploaded by the host) | `instances/site_worker.js` |
| `redirects` | `instances/redirects.rs` → `web/routes` (a redirect is a route row) | `site_redirect.js` becomes the routes table's lookup in the space's Worker |
| sites' places and access | `SiteRecord`'s `targets` (`Zone`, `Domain`, `PathMount`, `Subdomain`), `auth`, `allow` and `path_mount` (extract from `record.rs`) → `web/routes` (`[[route]]`, `[[access]]`); `instances/site_mount.rs`'s mount rules → `web/routes` | `site_mount.js`, `site_mount_auth.js`, the visitor sign-in (`site_passkeys`) |
| `multi-instance` | uses `spaces/*` | listing, creating, linking, retiring |
| `linked` 1.0.0, `linked.cloudflare` | — (mostly OAuth and account calls) | `linked.rs` (extract the scope rules → `identity/oauth`) |
| `architecture` 1.1.0 | `architecture/{scan,layout,draw,check,inventory}.rs` (3.2k) → `architecture/{scan,layout,draw,check}` | `architecture.rs` (reads manifests and records) |
| `console` (plumbing): the catalogue | `catalogue.rs` (910): its types → `kit/declare`; its entries → each capability's own `DECLARATION`; `catalogue::problems` → `spaces/catalogue` (`resolve`) | the host's offer (`catalogue![]`: which crates, where each may run), replacing the list |
| `console` (plumbing): settings | `console/options.rs` (1.4k): the engine → `kit/options`; each setting → its capability's declaration; `platform_settings.rs` → the platform's own declaration | pages, sessions, writes, `options_read` |
| `console` (plumbing): rows | `row_text.rs` → `spaces/catalogue` (how a resolved entry reads) | — |
| `console` (plumbing): serving | becomes the capability `console`, turned on per space: its declaration (options `mount`, `subdomain`, `path`; writes enable, move, disable) → `web/console`'s declaration; its plan steps (install the bundle, route, DNS, OAuth client, passkey enrolment) → `spaces/plan` | `console.rs`, `page.rs`: `/app` becomes the home space's console; the space's Worker serves the bundle and forwards `/api/*`; the platform's ceremony page for CLI approvals and secrets |
| `console` (plumbing): views | `sections.rs` (100), `areas.rs` (640): area ids → `kit::console`; each area's views → the owning capability's `console.toml`; area plans (Enable/Disable) → proposals from the CLI or MCP; `web/views/*.js` (~6k) → panels, built by `site`'s `console` variant; `web/fixtures/*.json` → the read tools' own fixtures | `/app` routing, `page.rs` (headers, CSP), serving the bundle |
| `console` (plumbing): reads | `web/ops.rs` (600): the list goes, derived from the `read` tools schemas reference | `/app/op` (the I/O) |
| `console` (plumbing): writes | `write.rs` (1.9k): `ACTIONS` goes but for secret input and approve/deny; the purpose binding and one-time challenge → `approvals/core`, `identity/passkeys`; the change in words → `approvals/cards` | the two endpoints' I/O, sealing secrets |
| `console` (plumbing): session | `session.rs` (150) rules → `identity/core` | the cookie, the Directory hash |
| `console` (plumbing): settings drawer | `options_read.rs` (2.6k): `drawer`, `list` → `spaces/catalogue`, shown read-only | `gather` (the reads and probes) |
| `contract` (the `pigeon-contract` crate, 1.2k; the wire between the core and capability Workers) | `wire.rs` (380): `Manifest` → a list of declarations; `CapabilityManifest`'s `tools`, `sections`, `secrets`, `options`, `versions`, `footprint`, `wants`, `routes` → the declaration's parts; `CallRequest` → `Call` (an `Address`); the `approval` op → `Propose`; `CORE_OPS` → tools of the platform's own declaration → `kit/wire`; `caller.rs` (310, `sign`, `verify`, `WorkerContext`) → `kit/wire`; `Refused` → `wire.*` problem codes | `ask.rs`, `serve.rs`, `keys.rs` (Fetcher, bindings): the platform's adapter crate |
| `versioning` (plumbing) | `pigeon_core::versions` (580) → `kit/version` | `versioning.rs` (the tools) |
| `public_host`, `split`, `dispatch` (plumbing) | — | all (routing and dispatch) |
| `observability` 1.2.0 | (extract) query building and summaries → `cloud/observability` | `observability*`, `cost.rs`, `expiry.rs` |
| `jobs` | (extract) job rows and their states → `content/manifest` | `jobs.rs`, `jobs_audit.rs` |
| `mcp-federation` | Stops being a capability. `federation.rs` (410): `permitted`, `valid_grants`, `grant_problems` and `Available::load`'s decisions → `spaces/federation` (`permitted`, `reach`); `Grant` → the record's `share`/`accept` in `spaces/core`; `READS` → each tool's `ToolSpec` (`read().shareable()`) in its own declaration; the patched `instance` argument → `kit::Address`; `federated_instances` → the space list of `spaces/catalogue`'s resolved view; the log line's fields → `approvals/audit`; `OPTIONS` → the record's settings, checked by `kit/options` | the reads of records, membership and OAuth registration; dispatch in the destination's scope (`local` executor); writing the audit record |

## People, access and approvals

| Component | Moves here | Stays in the host |
|---|---|---|
| `users` 1.0.0 | (extract) user and link rules → `identity/core`; `membership.rs` roles (extract) → `identity/membership` | `users.rs` (4.4k), `users/*` migrations |
| `passkeys` (plumbing) | `pigeon_core::webauthn` verification (extract the pure part) → `identity/passkeys` | ceremonies, storage |
| `site_passkeys` 1.0.0 | (extract) visitor scope rules → `identity/passkeys` | `site_passkeys/*` |
| `oauth` (plumbing) | `pigeon_core::oauth` (PKCE, metadata, redirect rule) + `pigeon-cli`'s client side → `identity/oauth` | `/oauth/*` routes, `portal_oauth.rs` |
| `secrets` 1.0.0 | — | all (Secrets Store) |
| `proxy` 1.0.0 | `proxies/cf_proxy.rs` allow-list rules (extract) → `policy/proxy` | issuing and revoking credentials |
| `approvals` 1.0.0 | `pigeon_core::approval` (600) → `approvals/core`, and its kinds (`ToolCall`, `InstanceDraft`, `LinkedPlan`, cards) → one `Subject` (`kit::change`); `pigeon_core::approval_grant` (460) → `approvals/grants`, made general (address patterns, declared `delegable` limits); `cards.rs`'s pure rules (payload, digest, state, view) and `cards/steps.rs` text → `approvals/cards`, rendering bundles of subjects; the tool-call gate's decision (extract from `approvals.rs`) → `policy/core`; redaction by field name → declared `sensitive` fields | `approvals.rs` (storing, the gate's I/O), `approver.rs` (becomes the one executor: policy and basis again, run once), `grants.rs` (keeping grants, taking uses), `delegates.rs` |
| `policy` 1.0.0 | `pigeon_core::{policy, policy_file}` (550) → `policy/core`, rules matching declared attributes (access, destructive, sensitive, address, paths) and naming approver sets; `ACTIONS`' policy field and the Lander's path rules fold in | `policy.rs` (the tool), reading `.pigeon/policy.toml` |
| privacy (in `policy` and the mirror) | `pigeon_core::privacy` (1.1k) → `policy/privacy` | `privacy.rs`, `privacy_lists.rs` (records, passkey writes) |

## Code and delivery

| Component | Moves here | Stays in the host |
|---|---|---|
| `source` 1.0.0 | `pigeon_core::{gitobj, pack, patch, history, tarball, bundle}` (2.4k) → `git/core`, `git/history` | `source/*`, `repository`, `artifacts` |
| `land` 1.0.0 | `land/{lanes,state,digest}.rs` (2k) + `pigeon_core::lanes` → `git/land` (a machine); `pigeon_core::{merge3, rebase}` (1.1k) → `git/merge`, `git/rebase` | `land.rs`, `land/{merge,watch}.rs`, the Lander object; its waits for a passkey or delegate become `git.land` subjects under `policy/core` |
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
account calls, `ledger`, `remote`, the console's routing, headers, session cookie and two write endpoints, the Lander's Durable Object,
the gateways (model, CI, cloud), and every Worker's `lib.rs`. These are hosts: they hold
bindings, secrets and sessions, and call what moved.

## The result, as a tree

```
kit/          version  env  problem  wire  address  change  declare  options  console  pure  machine  fixtures  testing
capabilities/
  email/      core  receive  import  providers/{imap, protonmail}
  buckets/    core  import  providers/{s3, backblaze, scaleway, digitalocean}
  content/    core  browse  manifest  archive  retention
  transfer/   core  multipart  destinations  signing
  web/        core  blocks  console  routes  templates/site
  spaces/     core  catalogue  federation  names  plan  retire  tenancy
  architecture/  scan  layout  draw  check
  identity/   core  membership  oauth  passkeys
  approvals/  core  grants  cards  audit
  policy/     core  privacy  proxy
  git/        core  history  merge  rebase  land  changelog
  ci/         core  providers/buildkite
  models/     core  billing  providers/{anthropic, openai}
  agents/     core  budget
  cloud/      core  observability  tokens  apns  providers/digitalocean
```

One name changes with the move, and needs a changelog entry in the platform: the connectors
`data.read.<provider>` become `buckets.<provider>`. The templates `blog`, `branding`, `fly`,
`landing` and `timeline` are replaced by `site`, not renamed: sites move to it one at a time.

Every other component keeps its name or is new: `email.imap`, `buckets.import`,
`spaces.plan` and the rest did not exist before. `instances` itself becomes `spaces` (open
question 7 in design.md).

## Across the mapping: what every move also does

- **Time and randomness** (`kit::env`): code that reads the clock or `getrandom` takes `Env`
  as it moves: `s3.rs`'s signing (→ `buckets/providers/s3`), `tokens.rs`'s and `identity.rs`'s
  expiry checks, `notify.rs`, `artifacts.rs` (extract). `approval.rs` and `caller.rs` change
  `now_ms` to `Env` with no change in behaviour.
- **Snapshots** (`kit::machine::Snapshot`): each long job's state becomes its machine's snapshot,
  with storage left in the host: `pigeon-cli`'s `state.rs` checkpoints and the Data Worker's
  backfill checkpoints (`email.backfill`), the ingest engine's runs (`buckets.import`),
  `land/state.rs` (`git.land`), `retire.rs`'s journal (`spaces.retire`).
- **Problems** (`kit::problem`): the six `Problem` structs (`blog`, `landing`, `timeline`,
  `branding`, `sites/templates.rs`, `console/options.rs`) and `contract`'s `Refused` become
  `kit::problem`; `Result<_, String>` (about 238 in `core`, `ingest` and the capabilities) turns
  into `Problems` as each file moves; approval notes such as "the record changed since this
  draft" become codes (`approval.stale`) with what was observed and expected in `data`.
