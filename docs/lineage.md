# Lineage: what each crate supersedes

pigeon-capabilities replaces `pigeon-security/pigeon` (the old platform). This page records,
for each crate, which old component it supersedes, so a reader who knows the old code can find
its successor. It is a record, not a plan: nothing here depends on the old platform, and
nothing stays compatible with it. Its formats (contract 1, the old record layout, its run
records, the old templates) are not read.

The code derived from the old platform was relicensed under MIT by its owners, so it is held
here under this repository's [licence](../LICENSE) like the rest.

Names in the tables are the old platform's: its components (`instances`, `data-ingest`),
crates (`pigeon_core`, `pigeon_ingest`, `pigeon-contract`) and files. "New" marks a crate with
no old counterpart.

## Domains

| Domain | What it's about |
|---|---|
| `email` | mail: MIME, providers (IMAP, Proton), import, receiving |
| `buckets` | the person's object storage at other providers: S3 protocol, provider quirks, import |
| `content` | what pigeon keeps, whatever it came from: addresses, dedupe, manifests, archives, browse |
| `transfer` | moving bytes into a space: frames, multipart publishing, signing |
| `web` | rendered pages: site config, blocks, the one template `site` (public sites and the console), routes |
| `spaces` | a space's record, its host, its resolved catalogue, federation, lent names, and its life: plan, retire, tenancy |
| `architecture` | the drawn model of a space: scan, check |
| `identity` | people, passkeys, OAuth, membership |
| `approvals` | one approval model for every change: subjects, grants, cards, the audit record |
| `policy` | rules over declared attributes, the public-mirror privacy scanner, proxy allow-lists |
| `git` | objects, packs, merge, rebase, history, landing, the changelog |
| `ci` | job classes, CI config, routing, job state |
| `models` | model calls: request shaping, streaming, caching, billing, pricing |
| `agents` | coding-agent sessions: budgets, limits, prompts, transcripts |
| `cloud` | cloud providers' APIs as data, observability, minted tokens, push |
| `kit` | versions, the wire, `Env`, problems, addresses, changes, declarations and settings, machines, fixtures |

## `kit`

| Crate | Supersedes |
|---|---|
| `kit/version` | `pigeon_core::versions` |
| `kit/wire` | `pigeon-contract`'s `wire.rs` and `caller.rs` (contract 2 only: a manifest is a list of declarations) |
| `kit/declare` | the types of the console's `catalogue.rs`; the offer `catalogue![]` replaces the `carried!` table |
| `kit/options` | the settings engine of `console/options.rs` |
| `kit/console` | the area ids of `sections.rs` and `areas.rs` |
| `kit/problem` | the six `Problem` structs, `Refused` and `Result<_, String>` |
| `kit/env`, `kit/address`, `kit/change`, `kit/machine`, `kit/fixtures`, `kit/testing`, `kit/kit` | new |

## Email

| Crate | Supersedes |
|---|---|
| `email/core` | the `email` crate (`src/email`) and `ingest/mail_digest.rs` |
| `email/receive` | the Data Worker's `mail.rs`, `mail_large*` and `mail_reparse`; the pure rules of `capabilities/email.rs` (`data-email`) |
| `email/import` | `mail_backfill.rs`'s run (`data-ingest-email`); `pigeon-cli`'s `mail-sync` run engine |
| `email/providers/imap` | `ingest/mail_backfill/imap.rs`, the session logic of `mail_backfill_imap.rs`, and `pigeon-cli`'s IMAP parser |
| `email/providers/protonmail` | `mail_backfill_manifest.rs`, `mail-export-manifest.py`, `mail-import.py` |

## Buckets

| Crate | Supersedes |
|---|---|
| `buckets/core` | `capabilities/data_read/scope.rs` (read scopes), `source_credentials.rs` (credential shapes) |
| `buckets/import` | `ingest/engine.rs` and its `decide`, `shard`, `estimate`, `admission`, `timing`, `metrics`, `watch`; `capabilities/ingest/{declaration,hosts}.rs` (`data-ingest`) |
| `buckets/providers/s3` | the signing and listing in `cloud/s3api.rs` |
| `buckets/providers/backblaze` | `ingest/backblaze.rs` (`data.read.backblaze`) |
| `buckets/providers/scaleway` | `ingest/scaleway.rs`, `capabilities/ingest/scaleway_source.rs` (`data.read.scaleway`) |
| `buckets/providers/digitalocean` | DigitalOcean Spaces settings (`data.read.digitalocean`) |

The old connectors `data.read.<provider>` are named `buckets.<provider>` here.

## Content

| Crate | Supersedes |
|---|---|
| `content/core` | `ingest/datastore.rs`, `datastore_stats`, `index.rs`, `unchanged.rs`; `pigeon_ingest::{blob_key, decide, metrics}` |
| `content/browse` | `ingest/browse.rs`, `browse_run.rs` |
| `content/manifest` | `ingest/manifest.rs`, `audit.rs`, `container_job.rs`; job rows from `jobs.rs` |
| `content/archive` | `ingest/archive.rs`, `transform_links.rs` |
| `content/retention` | `ingest/archive_delete.rs` |

## Transfer

| Crate | Supersedes |
|---|---|
| `transfer/core` | `ingest/protocol.rs` |
| `transfer/multipart` | `immutable_multipart.rs` |
| `transfer/signing` | the signing of `ingest/protocol.rs` and the grant of `ingest/managed_destination.rs` |

## Web

| Crate | Supersedes |
|---|---|
| `web/core` | the shared parts of the templates `blog`, `branding`, `fly`, `landing`, `timeline`: `site.toml`, `markdown.rs`, safe links, the no-script rule |
| `web/blocks` | the templates' page parts: `dots.rs`, `typing.rs` and tiles and steps (`branding`), the hero walks (`fly`), `content.rs` (`landing`), `model.rs`, `layout.rs`, `html.rs`, `redact.rs` (`timeline`), post lists and articles (`blog`) |
| `web/templates/site` | the five templates, as one; `content.rs`, `pages2.rs`, `feeds.rs` (`blog`) |
| `web/routes` | `instances/redirects.rs`, sites' `targets`, `auth`, `allow` and `path_mount`, `site_mount.rs` |
| `web/console` | the console's `console.rs`, `write.rs` (`ACTIONS`), `ops.rs`, `web/views/*.js`, as a capability each space turns on |

## Spaces

| Crate | Supersedes |
|---|---|
| `spaces/core` | `instances/record.rs`, `layout.rs`, `tools.rs` (`instances`); the `Grant` of `mcp-federation` as `share` and `accept` |
| `spaces/catalogue` | `catalogue::problems`, `row_text.rs`, `options_read.rs`'s `drawer` and `list` |
| `spaces/federation` | `mcp-federation`'s `federation.rs` (`permitted`, `valid_grants`, `grant_problems`) |
| `spaces/names` | the platform subdomains of `instances/plan.rs` and `record::subdomains`, as leases |
| `spaces/plan` | `instances/plan.rs`, `data_plan.rs` |
| `spaces/retire` | `instances/retire.rs` |
| `spaces/tenancy` | `tenancy/moving.rs` and the pure parts of `tenancy.rs`, `tenancy/evidence.rs`, `conversion.rs`, `zone.rs`, `account_move.rs`, `zone_move.rs` |
| `spaces/host` | new: a space's host as data (the runtime replaces the old platform's Workers) |

## Architecture

| Crate | Supersedes |
|---|---|
| `architecture/scan` | `architecture/{scan,inventory}.rs` |
| `architecture/check` | `architecture/check.rs` |

## Identity

| Crate | Supersedes |
|---|---|
| `identity/core` | the user and link rules of `users.rs`; the console's `session.rs` rules |
| `identity/membership` | the roles of `membership.rs` |
| `identity/oauth` | `pigeon_core::oauth` (PKCE, metadata, redirect rule) and `pigeon-cli`'s client side; the scope rules of `linked.rs` |
| `identity/passkeys` | `pigeon_core::webauthn`; the per-domain rules of `site_passkeys` |

## Approvals

| Crate | Supersedes |
|---|---|
| `approvals/core` | `pigeon_core::approval` and its kinds (`ToolCall`, `InstanceDraft`, `LinkedPlan`, cards), as one `Subject` |
| `approvals/grants` | `pigeon_core::approval_grant`, made general |
| `approvals/cards` | the pure rules of `cards.rs` and the text of `cards/steps.rs` |
| `approvals/audit` | the audit lines of approvals, policy calls and `mcp-federation` |

## Policy

| Crate | Supersedes |
|---|---|
| `policy/core` | `pigeon_core::{policy, policy_file}`; `ACTIONS`' policy field; the Lander's path rules; the tool-call gate's decision in `approvals.rs` |
| `policy/privacy` | `pigeon_core::privacy` |
| `policy/proxy` | the allow-list rules of `proxies/cf_proxy.rs` |

## Git

| Crate | Supersedes |
|---|---|
| `git/core` | `pigeon_core::{gitobj, pack, tarball, bundle}` |
| `git/history` | `pigeon_core::history`; the plans of `history_rewrite.rs` (`mirror`) |
| `git/merge` | `pigeon_core::{merge3, patch}` |
| `git/rebase` | `pigeon_core::rebase` |
| `git/land` | `land/{lanes,state,digest}.rs` and `pigeon_core::lanes` |
| `git/changelog` | `pigeon_core::changelog` |

## CI

| Crate | Supersedes |
|---|---|
| `ci/core` | `ci/{class,config,route,state}.rs` |
| `ci/providers/buildkite` | `ci/buildkite/ios.rs`, `pigeon_core::buildkite_setup` |

## Models

| Crate | Supersedes |
|---|---|
| `models/core` | `models/{turn,stream,cache,jobs,capabilities}.rs` |
| `models/billing` | `billing.rs`, `daily.rs`, `pigeon_core::model_prices` |
| `models/providers/anthropic` | the model gateway's `anthropic.rs` |
| `models/providers/openai` | the model gateway's `openai.rs` |

## Agents

| Crate | Supersedes |
|---|---|
| `agents/core` | `ai-agents`' `prompts`, `tools`, `transcript`, `handoff`, `branches`, `run`, `probe` |
| `agents/budget` | `ai-agents`' `budget`, `estimate`, `limits`, `preflight`, `models` |

## Cloud

| Crate | Supersedes |
|---|---|
| `cloud/core` | `cloud/provider.rs`; the rules of `redact.rs` and `iam.rs` |
| `cloud/observability` | the query building and summaries of `observability*` |
| `cloud/tokens` | the minting in `tokens.rs` |
| `cloud/apns` | `pigeon_core::apns` |
| `cloud/providers/digitalocean` | Droplet sizes and plans from `digitalocean/*` |
| `cloud/providers/cloudflare` | new: Cloudflare's API as the runtime uses it |

## Not carried over

The old platform's own I/O has no successor crate: the runtime (`runtime/`) is the host here.
Not carried over: routing and dispatch (`public_host`, `split`, `dispatch`), `secrets`,
`github`, `linked`'s account calls, `ledger`, `remote`, the Lander's Durable Object, the
gateways (model, CI, cloud), the Data Worker, and every Worker's `lib.rs`. The old templates
(`blog@1`, `blog@2`, `branding@1`, `fly@1`, `landing@1`, `timeline@1`) are not read: sites are
written for `site` directly.
