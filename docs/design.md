# pigeon-capabilities: pure capabilities, grouped by domain, packaged and pinned

Status: **designed** (2026-12-03). Nothing moved yet.

This repository holds Pigeon's **pure capabilities**: code that parses, checks, renders, plans
and decides, but never reads or writes anything itself. Each one is a crate with **its own
version, changelog and release tag**, grouped by **domain** (`email`, `buckets`, `web`, `git`,
…) and, within a domain, by **role** (`core`, `providers`, `import`, `templates`). The platform (`pigeon-security/pigeon`), `pigeon-cli` and any other
**host** pin the versions they use and supply the I/O.

Capabilities move in **one at a time**, from the platform and from `pigeon-cli` (see "Moving
one in").

## The friction this design removes

| # | Friction (seen in the platform and while building `pigeon-cli`) | Here |
|---|---|---|
| F1 | Pure code sits in crates that depend on `worker`: by a quick scan, nearly 10,000 lines of `pigeon-core` never touch it (`versions`, `privacy`, `merge3`, `pack`, `policy`, `approval`). Native hosts can't use them; `pigeon-cli` rewrote PKCE. | No crate here may depend on `worker`, an async runtime or anything that does I/O. CI enforces it. |
| F2 | The same logic is written once per host. **Mail import over IMAP exists three times**: the Data Worker (`mail_backfill_imap.rs` over `pigeon_ingest::mail_backfill::imap`), the Python client (`mail-import.py`) and `pigeon-cli` (`mail-sync` plus its run engine). The Proton export manifest exists twice (Python, Worker). | Logic is written once as a **machine** that asks its host for effects (see "Two shapes"). Each host only executes effects. |
| F3 | The platform's workspace builds WASM by default, so native tools need their own repository. | No default target. Every crate builds natively and for `wasm32-unknown-unknown`. |
| F4 | All crates share the workspace version `0.1.0`; real versions exist only at run time, and two template majors are hand-kept lists inside `pigeon-blog`. | **Crate version = component version.** Two majors means two Cargo dependencies. |
| F5 | A consumer pins a whole monorepo commit to use one crate, and the GitHub mirror trails the source of truth. | GitHub is the source of truth here; consumers pin per-crate tags. |
| F6 | Tests may live only in the 60-second smoke suite, and version rules are checked after the fact. | Each crate has its own tests and fixtures. A release that breaks the previous release's fixtures must be a major bump with a migration. |
| F7 | Big mixed crates: `pigeon-ingest` (17k lines) holds the bucket engine, mail backfill, Backblaze and Scaleway specifics, the data store and the wire protocol together. | One concern per crate, placed by domain and role. |
| F8 | The public mirror needs a deny-list scan. | Public from day one: placeholders only, scanned by CI. |

## Domains and roles

There are no areas (no `site/`, `data/`, `platform/`). The tree is **domain / role**:

- A **domain** is what the code is about: `email`, `buckets`, `content`, `web`, `git`, and so on.
  Domains sit side by side, directly under `capabilities/`.
- Inside every domain, the **same few role folders** say what each crate does. A reader who knows
  one domain knows where to look in all of them.

| Role folder | Holds | Layer | Component name |
|---|---|---|---|
| `core/` | the domain's types and formats | 1 | `<domain>` (`email`) |
| `providers/<name>/` | how to talk to one service or protocol (sans-I/O), plus presets | 2 (protocol) or 3 (service) | `<domain>.<name>` (`email.protonmail`) |
| `<job>/` (`import/`, `export/`, `publish/`, `sync/`) | a whole job, as a machine | 4 | `<domain>.<job>` (`email.backfill`) |
| `templates/<name>/` | something a person picks and pins by name | 3 | `<name>` (`site`) |
| `<part>/` (any other name) | a library part of the domain | 2 | `<domain>.<part>` (`git.merge`) |

`kit/` is layer 0. Dependencies only point to a lower layer. Across domains, a crate may use
another domain's `core/` and its layer-2 parts (`email/backfill` uses `content` and `transfer`),
but never another domain's providers, templates or jobs.

### Goal tree

Every crate has the same shape (`Cargo.toml`, `CHANGELOG.toml`, `src/`, `fixtures/`, `tests/`).
It is written out in full for `email`, and shortened elsewhere.

```
pigeon-capabilities/
├── Cargo.toml                          workspace: members, shared dependency versions, lints
├── deny.toml                           banned crates (I/O, runtimes), licences, sources
├── clippy.toml                         banned std items (fs, net, env, clocks, threads)
├── CODEOWNERS                          by domain
├── kit/                                pigeon-kit (layer 0)
│   ├── Cargo.toml
│   ├── src/
│   │   ├── lib.rs
│   │   ├── version.rs                  Version, Requirement (from pigeon_core::versions)
│   │   ├── component.rs                Component, Entry, Kind
│   │   ├── address.rs                  Address { space, capability, tool }, SpaceRef { platform?, id }
│   │   ├── change.rs                   Subject { to, change, basis }, Observed, the canonical encoding and its versioned digest
│   │   ├── declare.rs                  Declaration, ToolSpec (read/write/approve, shareable), Depends, Placement, catalogue![]
│   │   ├── options.rs                  OptionSpec, Kind, Default, validate() (from console/options.rs: the engine, not the entries)
│   │   ├── console.rs                  ConsoleSchema: panels, data blocks bound to read tools, secret slots; check()
│   │   ├── pins.rs                     pin_status, upgrade steps
│   │   ├── pure.rs                     trait Pure, Tool, Error
│   │   ├── env.rs                      Env { now_ms, entropy }, rng(label), day_utc, durations
│   │   ├── problem.rs                  Problem { code, at, message, severity, data, next }, Problems
│   │   ├── wire.rs                     Manifest (declarations), Call, Propose, Answer, caller signing (from pigeon-contract)
│   │   ├── machine.rs                  trait Machine, Step, Snapshot { component, version, schema, at_ms, state, digest }, migrate
│   │   └── fixtures.rs                 the fixture runner, run!()
│   └── testing/                        pigeon-kit-testing: replays machines on transcripts
│
├── capabilities/
│   ├── email/
│   │   ├── core/                       pigeon-email               email
│   │   │   ├── Cargo.toml
│   │   │   ├── CHANGELOG.toml
│   │   │   ├── src/{lib.rs, message.rs, mime.rs, source.rs, attachment.rs}
│   │   │   ├── fixtures/parse/{multipart-alternative, broken-boundary, …}/{input.eml, output.json}
│   │   │   └── tests/fixtures.rs
│   │   ├── providers/
│   │   │   ├── imap/                   pigeon-email-imap          email.imap
│   │   │   │   ├── Cargo.toml
│   │   │   │   ├── CHANGELOG.toml
│   │   │   │   ├── src/{lib.rs, command.rs, reader.rs, parse.rs, client.rs, presets.rs}
│   │   │   │   ├── presets/{gmail.toml, fastmail.toml, icloud.toml, generic.toml}
│   │   │   │   ├── fixtures/transcripts/{login, list-literal-names, fetch-ranges, bye, …}.txt
│   │   │   │   └── tests/fixtures.rs
│   │   │   ├── protonmail/             pigeon-email-protonmail    email.protonmail
│   │   │   │   ├── Cargo.toml
│   │   │   │   ├── CHANGELOG.toml
│   │   │   │   ├── src/{lib.rs, bridge.rs, labels.rs, export.rs}
│   │   │   │   ├── fixtures/{bridge-folders, export-tree}/…
│   │   │   │   └── tests/fixtures.rs
│   │   │   ├── jmap/                   (later)                    email.jmap
│   │   │   └── gmail-api/              (later)                    email.gmail-api
│   │   └── import/                     pigeon-email-backfill        email.backfill
│   │       ├── Cargo.toml
│   │       ├── CHANGELOG.toml
│   │       ├── src/{lib.rs, machine.rs, effect.rs, cursor.rs, retry.rs, receipt.rs}
│   │       ├── fixtures/runs/{one-folder, uidvalidity-reset, retry-then-commit, cancelled, …}/
│   │       │   └── {start.json, transcript.json, receipt.json}
│   │       └── tests/fixtures.rs
│   │
│   ├── buckets/                        the person's object storage at other providers
│   │   ├── core/                       pigeon-buckets             buckets
│   │   ├── providers/
│   │   │   ├── s3/                     pigeon-buckets-s3          buckets.s3   (SigV4, ListObjectsV2, ranges)
│   │   │   ├── backblaze/              pigeon-buckets-backblaze   buckets.backblaze
│   │   │   ├── scaleway/               pigeon-buckets-scaleway    buckets.scaleway
│   │   │   └── digitalocean/           pigeon-buckets-digitalocean buckets.digitalocean
│   │   └── import/                     pigeon-buckets-import      buckets.import (listing, decide, shards, estimate)
│   │
│   ├── content/                        what pigeon keeps, whatever it came from
│   │   ├── core/                       pigeon-content             content (addresses, sightings, dedupe decisions)
│   │   ├── manifest/                   pigeon-content-manifest    content.manifest (run manifests, receipts)
│   │   └── archive/                    pigeon-content-archive     content.archive (ZIP plans, transform links)
│   │
│   ├── transfer/                       moving bytes to a space
│   │   ├── core/                       pigeon-transfer            transfer (staged 1 MiB frames, multipart)
│   │   └── signing/                    pigeon-transfer-signing    transfer.signing (HMAC now, grants later)
│   │
│   ├── web/                            pages pigeon renders
│   │   ├── core/                       pigeon-web                 web (site.toml, routes, design tokens)
│   │   ├── console/                    pigeon-web-console         web.console (the console as a capability: mount options, its writes)
│   │   ├── routes/                     pigeon-web-routes          web.routes (zones, hosts and paths → what answers; redirects; access)
│   │   ├── blocks/                     pigeon-web-blocks          web.blocks (hero, prose, tiles, steps, posts, timeline; stat, table, list, status, keyvalue, diff, chart)
│   │   └── templates/
│   │       └── site/                   pigeon-site                site  (the one template; variants `public` and `console`)
│   │
│   ├── git/
│   │   ├── core/                       pigeon-git                 git (objects, pack)
│   │   ├── merge/                      pigeon-git-merge           git.merge (merge3, patch)
│   │   ├── rebase/                     pigeon-git-rebase          git.rebase
│   │   └── history/                    pigeon-git-history         git.history
│   │
│   ├── spaces/                         a space: what it is, and its life (the platform's `instances`)
│   │   ├── core/                       pigeon-spaces              spaces (the record, its layout, digest and diff)
│   │   ├── catalogue/                  pigeon-spaces-catalogue    spaces.catalogue (resolve: what this space runs, and what a caller reaches)
│   │   ├── federation/                 pigeon-spaces-federation   spaces.federation (permitted, reach: calls across spaces)
│   │   ├── names/                      pigeon-spaces-names        spaces.names (lent subdomains: generated names, leases, reserved labels)
│   │   ├── plan/                       pigeon-spaces-plan         spaces.plan (set up and keep in step)
│   │   ├── retire/                     pigeon-spaces-retire       spaces.retire (shut down, with a journal)
│   │   └── tenancy/                    pigeon-spaces-tenancy      spaces.tenancy (shared accounts, adoption, moves)
│   │
│   ├── identity/
│   │   ├── oauth/                      pigeon-identity-oauth      identity.oauth (PKCE, metadata, redirect rules)
│   │   └── passkeys/                   pigeon-identity-passkeys   identity.passkeys (WebAuthn verification)
│   │
│   ├── approvals/
│   │   ├── core/                       pigeon-approvals           approvals (the state machine, bundles, approver sets)
│   │   ├── grants/                     pigeon-approvals-grants    approvals.grants (delegation: patterns and limits over subjects)
│   │   ├── cards/                      pigeon-approvals-cards     approvals.cards (a bundle in words: summaries, diffs, sensitive fields hidden)
│   │   └── audit/                      pigeon-approvals-audit     approvals.audit (one record per decision and per run)
│   │
│   ├── policy/
│   │   ├── core/                       pigeon-policy              policy (rules over declared attributes: what needs which approvers)
│   │   └── privacy/                    pigeon-policy-privacy      policy.privacy (the public-mirror scanner)
│   │
│   └── models/
│       └── pricing/                    pigeon-models-pricing      models.pricing (token prices, cost)
│
├── xtask/                              cargo xtask: check | graph | affected | new | release
├── docs/
│   ├── design.md
│   ├── moving.md
│   └── domains/<domain>.md             generated by `xtask graph`: crates, layers, dependents
└── .github/workflows/{ci.yml, release.yml}
```

### Names, from the path

| Path | Crate | Component (what spaces pin) | Tag |
|---|---|---|---|
| `email/core` | `pigeon-email` | `email` | `email-v1.0.0` |
| `email/providers/imap` | `pigeon-email-imap` | `email.imap` | `email.imap-v1.0.0` |
| `email/providers/protonmail` | `pigeon-email-protonmail` | `email.protonmail` | `email.protonmail-v1.0.0` |
| `email/backfill` | `pigeon-email-backfill` | `email.backfill` | `email.backfill-v1.0.0` |
| `buckets/providers/backblaze` | `pigeon-buckets-backblaze` | `buckets.backblaze` | `buckets.backblaze-v1.0.0` |
| `buckets/import` | `pigeon-buckets-import` | `buckets.import` | `buckets.import-v1.0.0` |
| `web/blocks` | `pigeon-web-blocks` | `web.blocks` | `web.blocks-v1.0.0` |
| `web/templates/site` | `pigeon-site` | `site` | `site-v1.0.0` |

- **Rule**: `core` takes the domain's bare name; `providers/` drops out; `templates/<name>` takes
  the bare name, because templates are already named on their own (`site@1`); anything else is
  `<domain>.<folder>`. The crate is `pigeon-` plus the same parts joined with `-`.
- **One rename**: the platform declares its bucket connectors as `data.read.backblaze`,
  `data.read.scaleway` and `data.read.digitalocean`. They become `buckets.<provider>`, with a
  changelog entry in the platform. The platform's five templates do not move: they are replaced
  by `site` (see "Web: one template, built from blocks"). See [mapping.md](mapping.md) for every
  component.
- **Crates keep their platform names** where they move whole (`pigeon-email`).
- `xtask check` refuses a crate whose names break the rule, duplicates, and empty role folders.

### Gmail, Fastmail and iCloud are presets

Gmail, Fastmail and iCloud are presets in `email/providers/imap/presets/*.toml`, not crates. A
preset holds the host, port and TLS mode, the login hint (app password), the special-use mapping
(`[Gmail]/All Mail` is `\All`) and which folders are left out by default. A service becomes its
own crate only when it has its own protocol (`gmail-api`, `jmap`) or logic of its own
(`protonmail`: Bridge's certificate pinning, Proton's labels, the `.eml` export).

## Two shapes of capability

Some capabilities answer a question; others run a job. `pigeon-kit` has one trait for each.

### `Pure`: a function

Given arguments, it gives an answer. Templates, parsers, checks and planners have this shape.
The platform hosts each tool as an MCP tool; Rust callers use the crate's typed API directly.

```rust
pub trait Pure {
    fn declaration() -> &'static Declaration;   // see "Declarations, the catalogue and spaces"
    fn tools() -> Vec<Tool>;                // names and JSON Schemas
    fn call(env: &Env, tool: &str, args: &Value) -> Result<Value, Problems>;   // deterministic given env
}
```

### `Machine`: a job that asks its host for effects

An import talks to a mail server, uploads, checkpoints and waits. A machine does none of that
itself. It says what it needs as **effects**, and the host does them and reports **outcomes**:

```rust
pub trait Machine {
    type Effect;    // what it asks the host to do
    type Outcome;   // what the host reports back
    type Receipt;   // what it ends with
    fn declaration() -> &'static Declaration;
    const SNAPSHOT_SCHEMA: u32;                           // the state's shape version
    const RESUMES: SchemaRange;                           // which older schemas it can resume
    fn step(&mut self, env: &Env, outcome: Option<Self::Outcome>) -> Step<Self::Effect, Self::Receipt>;
    fn snapshot(&self) -> Snapshot;                       // a checkpoint the host saves
    fn resume(snapshot: Snapshot) -> Result<Self, Problems>;     // and restores
    fn migrate(old: Snapshot) -> Result<Snapshot, Problems>;     // one step per schema bump
}
pub enum Step<E, R> { Do(Vec<E>), Wait, Done(R) }
```

`email.backfill`'s effects, for example:

```rust
pub enum Effect {
    Mail(email_imap::Request),        // List, Examine, Search, Size, Fetch{uid, offset, len}
    Upload(transfer::Frame),          // a 1 MiB staged frame, already built and hashed
    Checkpoint(Cursor),               // save before going on
    Sleep { ms: u64 },                // pacing and backoff
    Progress(Progress),               // for the host's bars
}
```

The IMAP protocol crate is itself sans-I/O: it turns `Request`s into bytes and parses bytes into
replies, so each host owns only its socket:

```
                       ┌──────────── pigeon-capabilities (pure) ────────────┐
                       │                                                    │
   host                │  email.backfill (machine)                            │
 ┌─────────────┐ steps │    ├─ email.protonmail / email.imap (requests)     │
 │ pigeon-cli  │◄─────►│    ├─ transfer (frames, signing)                   │
 │ Data Worker │effects│    └─ content (dedupe, manifest, receipt)          │
 │ (WASM)      │       │                                                    │
 └─────┬───────┘       └────────────────────────────────────────────────────┘
       │ executes: TCP/TLS socket, HTTPS POST, SQLite or Durable Object storage, timers
       ▼
  Bridge / Gmail / iCloud / Fastmail ─────────► the space's Data Worker
```

- **One import, every host.** The CLI runs `email.backfill` over a local socket and SQLite; the
  Data Worker runs **the same version** over `connect()` and its storage. The Python client
  retires. A fix lands once, and a space pins which import logic its imports run.
- **Fixtures are transcripts.** A machine's fixture is a list of outcomes and the effects
  expected after each. `pigeon-kit-testing` replays them, so retries, UIDVALIDITY resets and
  Ctrl-C are tested without a network, the same way on every host.
- **Hosts stay thin**: a loop of `step` → execute effects → `step(outcome)`. The executors (TLS
  socket, HTTP, storage) are a host's own code. For a space's own Worker and command line they
  live once, in this repository's `runtime/` ("The runtime: hosts as data"), not in each
  space's repository.

## Declarations, the catalogue and spaces

The platform keeps its catalogue by hand: `catalogue.rs` (910 lines) lists every capability's
name, summary, components, dependencies and placements, and `console/options.rs` (1.4k) lists
every setting. Both sit apart from the code they describe, so they drift, and a new capability
means editing them. The space's record (`instances/record.rs`) then has to know each capability's
settings by name: `CapabilitySettings` has fields for Backblaze, Scaleway and DigitalOcean.

The catalogue does three jobs. Each goes to the part that knows the answer:

| Job | Question | Owner |
|---|---|---|
| **Declaration** | What is `email.backfill`? Which settings, with which values, does it take? | the capability, in the shape `kit` defines |
| **Offer** | What does this host carry, at which versions, and where may each run? | the host (the platform, the CLI) |
| **Selection** | What does *this* space turn on, pinned how, placed where, with which values? | the space |

### Declaration: in each capability, typed by `kit`

```rust
// capabilities/email/backfill/src/declare.rs
pub const DECLARATION: Declaration = Declaration {
    name: "email.backfill",                    // checked against the path
    summary: "Import historical mail into a space",
    version: version!(),                     // from Cargo.toml, so it cannot drift
    serves: &["1.0"],
    depends: &[req("email", "^1"), req("transfer", "^1")],
    options: &[
        OptionSpec::enumeration("mailboxes", &["all", "inbox", "chosen"]).default("all"),
        OptionSpec::bytes("max_message").default(mib(50)).max(mib(150)),
    ],
    effects: &[Effect::Upload, Effect::Network],   // what its machine may ask a host to do
};
```

`kit` gives every crate the same checks: `options::validate(&DECLARATION, &values)`, which a
proposal runs when it is made (from the CLI or MCP) and the approval runs again before applying, and `declare::check`, which `xtask check` runs (the
name matches the path, the version matches `Cargo.toml` and `CHANGELOG.toml`, every dependency
names a real crate). Long help text can sit in a `declare.toml` beside the crate, so a typo fix
is not a code change.

### Offer: one macro call in each host

```rust
// in the platform
pub static OFFER: Offer = catalogue![
    site_v1 => Placement::Inline,
    site_v2 => Placement::Inline,          // a second major, carried only while a space pins site@1
    email_backfill => Placement::OwnWorker | Placement::Inline,
    …
];
```

The host lists the crates it links and where each may run (home only, inline, its own Worker).
It cannot list a capability it does not carry, or miss one it does. Two majors of `site` are two
entries, so the offer replaces the `carried!` table. The CLI's offer is short: `email.backfill`
and its providers. `xtask catalogue` writes `catalogue.json` for the whole repository, for docs.
Platform settings become the platform's own declaration, checked by the same `options` engine.
A capability in another Worker sends its declarations in its manifest (`kit::wire`, see
"Foundations in `kit`"); the offer adds them with `Placement::Remote`, and `resolve` treats them
as it treats linked ones.

### Selection: in the space

A space's record (`spaces/core`) stops knowing about providers. Each capability it turns on
carries its own pin, placement and settings, as data:

```toml
[capabilities."buckets.import"]
pin = "^2"
placement = "own_worker"
options = { source = "backblaze", bucket = "example-source-bucket" }
```

`pins` is no longer a separate map. `spaces/catalogue` puts the three together:

```
 declarations (kit types, in each crate)
        +  offer (the host)  +  selection (the space's record)
        │
        ▼
 spaces.catalogue::resolve() → Resolved { version picked per pin, placement, checked settings }
                                or Problems [ "data-email runs where data runs", … ]
        │
        ├──► the console's pages and capabilities_versions
        ├──► the CLI (what this space accepts)
        └──► spaces.plan (works from the resolved catalogue, not the raw record)
```

`catalogue::problems` (no home-only capability off home, only offered placements) becomes part
of `resolve`. There is no `catalogue/` domain.

### The cost

- **Approvals are bound to the record's digest**, and the record's stored form "must not change"
  without a migration. Reshaping `capabilities` is done as `layout.rs` did the last reshape: read
  both forms, write the new one once, refuse a setting given in both. `spaces/core` moves at a new
  major.
- **`kit` is under every crate**, so a breaking change there is a major for all of them. It holds
  types and checks only, never entries, and changes rarely.

### A space's life: `plan`, `retire`, `tenancy`

All three work the same way: the host observes the account, the pure crate decides the steps,
the host applies them, and the person's passkey approves the plan's digest first. All three
work from pigeon's **ledger** (what pigeon made): anything with pigeon's names that the ledger
does not hold is a conflict, listed and never touched.

- **`spaces.plan`**: from the resolved catalogue, what the account has and the ledger, the
  ordered steps to set the space up and keep it in step: its Worker, custom domains and pigeon
  subdomain, R2 bucket, data store and email. DNS is reviewed before mail (a live MX that is not
  Cloudflare's stops the plan; an old provider's records are listed as stale, to replace). It
  never deletes, and never plans the home space's platform parts.
- **`spaces.retire`**: the reverse, in a fixed order: turn off the Worker's workers.dev address
  and remove the Worker, detach domains and subdomains, empty and delete the bucket, then remove
  pigeon's own state (site users with their passkeys and sessions, publishing queue, ledger,
  link, and the record last). Each step is journalled, so a stopped run resumes. It refuses the
  home space and any space another depends on.
- **`spaces.tenancy`**: which account a space lives in. A shared account's reservation index
  (who holds which Worker, bucket, zone and secret slot, with no overlaps); adopting an existing
  account from read-only evidence, pinned by digest; moving a space to another account (record
  and link in one step, so neither account sees half a move); and the zone move (snapshot the
  DNS, copy the data store and verify it, recreate missing records; the registrar move stays the
  owner's).

## Web: one template, built from blocks

### Today

The platform carries five templates in four crates: `blog` (two majors, a Zola theme and a
native one), `branding` and `fly` (two families in one crate), `landing` and `timeline`. Each
reads its own repository layout and renders its own fixed page. They repeat the same parts:
`site.toml`, Markdown, safe links, a footer, a header, digests. Fly's hero cannot go on a blog,
a blog's post list cannot go on fly's site, and a timeline is a template of its own, not
something a page can include.

### The design

**One template, `site`, and a library of blocks.** A site's repository describes its pages as
blocks; the template lays them out. Both the blog's repository and fly's say what they are in
their own content, with the same blocks. `blog`, `branding`, `fly`, `landing` and `timeline` do
not move here.

```
web/
├── core/              site.toml, theme tokens, Markdown, safe links, the no-script rule, digests
├── blocks/            the blocks: each a typed content shape, a renderer, its CSS, fixtures
├── routes/            zones, hosts and paths → site, redirect, console, lent name; who may enter
└── templates/
    └── site/          the one template: reads a repo, builds pages from blocks, collections, feeds
```

| Block | What it renders | Comes from |
|---|---|---|
| `hero` | mark, wordmark, headline; `style = "dots" \| "walks" \| "plain"`; a headline whose last word types itself | `branding` (`dots`, `typing`), `fly` (walks) |
| `prose` | Markdown, raw HTML shown as text | `landing`, `blog` |
| `tiles` | a grid of feature tiles | `branding` |
| `steps` | numbered steps | `branding` |
| `posts` | a list of a collection's entries, newest first, paged; optionally by year, with short dates, and a menu of the collection's tag pages | `blog` |
| `article` | one entry: title, date, body, tags | `blog` |
| `timeline` | dated events, spans and groups on one spine | `timeline` (its renderer, now a block) |
| `links` | buttons and link rows | `landing` |
| `header`, `footer` | site-wide; nav from `site.toml` | all of them |

The template, `site`, owns what is about a whole site: pages from `content/*.toml`,
**collections** (a folder of Markdown entries with a permalink pattern, such as posts), feeds,
the sitemap, 404, static paths and the digest.

### How a repository describes itself

The blog:

```
.pigeon/site.toml        template = "site@1"; theme; nav; [collections.posts]
content/index.toml       [[block]] type = "posts", collection = "posts"
content/posts/*.md       entries, each rendered by the article block
content/pages/about.md   a prose page
static/
```

```toml
# .pigeon/site.toml
template = "site@1"
title = "Example blog"
theme = { accent = "#3b5bdb", font = "serif" }
nav = [{ label = "About", href = "/about/" }]

[collections.posts]
path = "content/posts"
permalink = "/:year/:slug/"
feed = true
```

Fly:

```toml
# content/index.toml
[[block]]
type = "hero"
style = "walks"
mark = "/mark.svg"
headline = "Your data, at home"
typed = ["mail", "photos", "files"]

[[block]]
type = "tiles"
tiles = [{ title = "Import", body = "…" }, { title = "Own it", body = "…" }]

[[block]]
type = "steps"
steps = ["Authorize", "Import", "Done"]

[[block]]
type = "timeline"
source = "content/timeline.toml"
```

What was a template's fixed page is now a few lines in the site's own repository, so a site
changes its page without a template release, and a new kind of site is new blocks, not a new
template.

### Rules that carry over

- **Pure and deterministic**: the same repository renders the same bytes; static files are
  seen by path only.
- **Scripts are per block, and off by default where the origin is shared.** Only `hero`'s
  typing and `timeline`'s interactions have a script. `scripts = false` in `site.toml` (which a
  site sharing the console's origin must set, as `landing` does today) renders their static
  fallback; every other block is script-free always.
- **Safe links**: a site path, a fragment, or an `http(s)` or `mailto` URL; anything else is
  refused when the site is built, with the file and line.
- **One version for the template, blocks inside it**: a site pins `site@1`; a block change is a
  release of `web.blocks` and then of `site`, with the changelog naming the block.

### Leaving the old templates

The old templates promise the same bytes to the sites that pin them, so they are not changed or
moved. They stay frozen in the platform's `pigeon-sites` until no space pins them:

1. `site::convert` (pure) reads a `blog@1`, `blog@2`, `branding@1`, `fly@1`, `landing@1` or
   `timeline@1` repository and writes the equivalent `site.toml` and `content/*.toml`.
2. The platform's site migration stages the converted site beside the live one and shows both;
   the person approves the switch with their passkey. Pages will not be byte-identical, so this
   is a reviewed change, not a silent one.
3. The blog's repository and fly's go first. When `capabilities_upgrade_plan` shows no space
   pins an old template, it is removed from the platform.

## The console: each capability's schema, built by `site`

### Today

The console (about 8.6k lines of Rust and 9k of JS, CSS and fixtures in the platform) knows every
capability from the outside: `ops.rs` hand-lists the tools the browser may read, `write.rs`'s
`ACTIONS` (1.9k) hand-lists every write, `sections.rs` and `areas.rs` hand-list areas and views,
`options.rs` holds every capability's settings form, and `web/views/*.js` (about 6k) draws each
view by hand. A new capability means editing all of them, and the console is a second place,
beside MCP, where settings, records and members are changed.

### The design

1. **Each capability owns its console schema**: a `console.toml` beside its code, versioned and
   released with it. It is data, not code: panels in areas, each a list of blocks bound to the
   capability's own read tools, and the secret slots it needs filled.
2. **`site` builds the console** with its `console` variant: the same template and blocks as a
   public site, with data blocks whose content comes from a read tool instead of a file.
3. **The console is read-only**, with three exceptions, all passkey-bound: **entering a secret**,
   **answering an approval** and **revoking a delegation** (see "Delegation"). Every other change (settings, turning capabilities on, pins,
   members, retiring) is *proposed* from the CLI or MCP and arrives in the console as an
   approval card.

### A capability's schema

```toml
# capabilities/email/backfill/console.toml
[[panel]]
area  = "email"
title = "Imports"

  [[panel.block]]
  type    = "table"
  source  = { tool = "email.backfill.runs" }
  columns = [
    { field = "source",   label = "From" },
    { field = "state",    format = "state" },
    { field = "messages", format = "count" },
    { field = "bytes",    format = "bytes" },
  ]
  empty   = "No imports yet. Run `pigeon data import` on a Mac."

  [[panel.block]]
  type   = "stat"
  source = { tool = "email.backfill.status" }
  field  = "pending"
  label  = "Waiting to upload"
```

```toml
# capabilities/buckets/providers/backblaze/console.toml
[[secret]]
name  = "application_key"
label = "Backblaze application key"
hint  = "A read-only key for the source bucket."
state = { tool = "buckets.backblaze.key_state" }   # answers set / missing / expires_soon, never the value
```

`kit::console` types the schema and checks it (`xtask check`): every `source` names a tool the
same capability declares as `read`; every `field` is in that tool's fixtures; every area is a
known area; every secret slot names a secret the capability declares. A schema can only show
what the capability's own read tools answer.

### How it is built

```
 capabilities' console.toml ──┐
                              ├─► the host's offer (catalogue![]) assembles them
 approvals' cards schema  ────┘          │
                                         ▼
                     site@1, variant = "console"
                     (web/core + web/blocks, data blocks bound to reads)
                                         │
                                         ▼
           a static bundle: HTML, CSS, schema.json, one runtime script (CSP-hashed)
                                         │
             browser ── /app/op reads (Addresses) ──► host ──► spaces.federation, tools
                     ── secret-put (passkey)      ──► host ──► Secrets Store
                     ── approve / deny (passkey)  ──► host ──► approvals ──► apply
```

- **One build per platform release**, not per space: the bundle carries every panel the host
  offers. Which panels show for a person and a space comes at run time from
  `spaces.catalogue::resolve` (what the space runs, and what the caller reaches in peers).
- **One script**, owned by the `site` template's `console` variant: it fetches reads, renders
  data blocks and runs the passkey ceremony for the three writes. Capabilities ship no script.
  Public sites keep their rule (no scripts but `hero`'s typing and `timeline`'s, off where the
  origin is shared).
- **The read list is derived**: the browser may call exactly the `read` tools some schema
  references. `ops.rs` goes. A tool that can write when given extra arguments must declare
  `write`, and a `read` tool whose fixtures show a write effect fails `xtask check`.
- **Data blocks are site blocks with a live source**: `stat`, `table`, `list`, `status`,
  `keyvalue`, `diff`, `chart`, and the existing `timeline`. On a public site their data comes
  from content files; in the console, from a read tool. Their fixtures render both.

### The three writes

| Write | What the person does | What is bound to the passkey | Where it goes |
|---|---|---|---|
| **Secret input** | types a value into a capability's declared slot | the space, the capability, the slot and a hash of the value | the host seals it into the Secrets Store; it is never readable again, the console shows only the slot's state words |
| **Approval** | reads a card (the change in words and its diff) and approves or refuses | the card's digest (the record's or plan's) | `approvals` checks it and the host applies it, as today |
| **Revoke a delegation** | taps revoke on a grant | the grant's id | `approvals.grants` ends it at once; approvals not yet run under it are refused |

All three are tied to the person signed in; apps no longer write through the console by bearer.
`write.rs`'s table of actions becomes these three, and its pure parts (the purpose binding, the
one-time challenge) go to `approvals/core` and `identity/passkeys`.

### Where changes come from

Proposals are made where a person or agent already works, and end in the console:

```
 pigeon space set email.backfill mailboxes=inbox     (CLI)
 card_propose / instance_propose                    (MCP, agents)
            │
            ▼
 approvals: a card with the change in words, diff and digest
            │
            ▼
 console: the card, approved with a passkey ──► host applies
```

Each panel may show a **"propose a change"** hint: the CLI command or MCP tool that makes the
change, ready to copy. The console never edits.

### What goes, what stays

- **Goes**: `ACTIONS` (but its two survivors), `ops.rs`'s list, `sections.rs` and `areas.rs`'s
  hand-kept areas and area plans, every settings form, and most of `web/views/*.js`: each view
  becomes a capability's `console.toml`.
- **Moves**: the settings engine to `kit/options` (shown read-only, as each capability's
  `settings` panel, generated from its declaration); `options_read`'s pure `drawer` and `list`
  to `spaces/catalogue`; session rules to `identity/core`; area ids to `kit::console`.
- **Stays in the host**: `/app` routing, response headers and the CSP, the session cookie,
  `gather` (the reads), the two write endpoints' I/O, and serving the bundle.

### The cost

- **Changing something takes two places**: propose (CLI or MCP), then approve (console). That is
  the rule already for anything that matters; settings join it.
- **Panels are as expressive as the blocks.** A view that needs more than the blocks offer needs
  a new block in `web/blocks` (a release of `site`), not a script in a capability. That is the
  point, but the first panels will find missing blocks.

## Approvals: one subject, one executor

### What makes unified approvals hard today

The platform's rules are right: a passkey bound to a digest, used once, policy checked again when
it runs. But they are kept by seven mechanisms, each with its own subject:

| Mechanism | Approves | Digest over | Run after by |
|---|---|---|---|
| tool-call gate (`approvals.rs`) | one MCP call | its arguments, canonical JSON | the agent calling again with the id; later the Approver |
| space draft (`InstanceDraft`) | a record | the record's *stored layout* | `instance-put` |
| plan (`LinkedPlan`, retire) | a list of steps | the plan | `*_apply`, `retiring.rs` |
| card (`cards.rs`) | console writes and checks | `{writes, checks}` | `write_make`, per write |
| console write (`write.rs`) | one action | a challenge, not an approval record | `finish` |
| delegated grant (`approval_grant.rs`) | an agent approving for the person | one hard-coded shape: DigitalOcean `data_ingest_plan` | the agent |
| landing (Lander, git proxy) | a landing, a ref update | its own policy rules | the Lander |

From that:

1. **No common subject**, so each needs its own wording, view, digest and executor.
2. **Digests over storage**: a record's digest is its stored layout's, so a reshape needs a
   migration and fields carry "must not change".
3. **Policy by name, in five places**: `.pigeon/policy.toml` (tool names, built into the Worker),
   `ACTIONS`' policy field, the approval `Kind`, the Lander's path rules, cards' checks. Nothing on
   a tool says it writes or destroys, and some "reads" write.
4. **Execution in five places**, each re-checking policy and staleness its own way; drafts check
   "the record changed since this draft", plans do not keep what they observed.
5. **Delegation is one hard-coded shape.**
6. **One approver per approval**: federation's two sides are two record edits that happen to
   match; `ci/` waiting for a delegate is the Lander's special case.
7. **Sensitive fields hidden by name** ("every field whose name says key, token, secret or value").
8. **Machines cannot wait for an approval** mid-run.

### One subject: an addressed change

```rust
// kit::change
pub struct Subject {
    pub to: Address,            // space, capability, write
    pub change: Value,          // typed by the write's declaration
    pub basis: Vec<Observed>,   // digests of what the proposer saw: record version, account state
}
```

| Old | New |
|---|---|
| tool call | a `Subject` for a declared write |
| space draft | a `spaces.core` write; the record version in `basis` |
| plan, retire | a `spaces.plan` or `spaces.retire` write; what was observed in `basis` |
| card | a **bundle**: subjects in order, one digest over the list, one ceremony |
| console write | secret input only, as a subject proposed and approved in one ceremony |
| landing | a `git.land` write; its change the commit range |

### Writes declare what approvals need

```rust
writes: &[write("buckets.import.start")
    .change::<StartImport>()                     // typed, checked by kit::options
    .destructive(false)
    .sensitive(&["connection.key"])              // declared, not guessed from names
    .summary(summary::start)                     // the change in words, pure, with fixtures
    .delegable(limits!(bytes, cost_usd, until))  // the fields a grant may bound
    .approvers(Approvers::Person)],              // or Person + Delegate, or BothSpaces
```

### One digest, over meaning

`kit::change` has one canonical encoding of the *typed* change and its schema version. A
record's digest is over its model, not its stored layout, so a reshape changes no digest. A
schema change bumps the version inside the digest; approvals are short-lived, so old ones
expire rather than migrate.

### Policy by declared attributes

```toml
[[rule]]
when = { access = "write", destructive = true }
need = "passkey"

[[rule]]
when = { address = "git.land", paths = [".pigeon/policy.toml", ".claude/settings.json"] }
need = "passkey"

[[rule]]
when = { address = "git.land", paths = ["ci/**"] }
need = "delegate"
```

The tool-call gate, `ACTIONS`' policy field and the Lander's rules become one rule set, in
`policy/core`. A `read` tool that writes fails `xtask check`.

### Approver sets

`approvals.core` asks for a set: the person; the person and a delegate; both spaces' owners. An
approval is complete when every party has approved the same digest. Federation's `share` and
`accept` are one subject with two approvers.

### One executor

Once approved, the host's executor (the Approver, made general) runs the subject once:

1. checks the policy again;
2. checks `basis` again, refusing with "the space changed since you approved" if what was
   observed is no longer so;
3. runs it in the destination's scope;
4. records the outcome and the `approvals.audit` record.

No caller comes back with an id; no mechanism keeps its own apply path.

### Delegation, generally

`approvals.grants` matches a grant (an address pattern, limits on the fields the write declares
`delegable`, an expiry, a number of uses) against a subject. Today's DigitalOcean grant is its
first fixture; any capability opts in by declaring delegable fields.

### Machines wait as an effect

```rust
Effect::Approve(Subject)    // the host files it; the machine answers Step::Wait
```

The snapshot is kept while it waits, and the machine goes on when the outcome comes, on any host.

```mermaid
flowchart LR
  P["proposer: CLI · MCP · agent · machine (Effect::Approve) · Lander"] -->|"Subject(s)"| POL["policy.core: rules over declared attributes"]
  POL -->|"no approval needed"| EXEC
  POL -->|"needs approvers"| APR["approvals.core: pending (bundle, digest, approver set)"]
  G["approvals.grants: a delegate approves within limits"] --> APR
  APR --> CARD["approvals.cards → the console's approval panel"]
  CARD -->|"passkey of every party"| APR
  APR -->|approved| EXEC["host executor: policy and basis again → run once"]
  EXEC --> AUD["approvals.audit"]
```

### Two rules that do not change

Every approval is used once, and nothing runs without the policy checked again when it runs.

## Delegation: agents deciding for you

An optional grant, made only with the person's passkey, lets named agents approve on their
behalf, within limits. Agents never approve destructive data actions: that floor is in code, and
no grant or policy lowers it.

### Today

`approval_grant.rs` is one hard-coded shape: a DigitalOcean `data_ingest_plan` on one space,
through one connection, for an exact set of keys, within byte, cost and time limits, for at most
a day and a few uses. Nothing else can be delegated, and nothing knows what is destructive.

### Writes declare their effects

```rust
write("buckets.import.start").effects(&[Create]),
write("content.retention.delete").effects(&[Delete]),
write("spaces.retire").effects(&[Delete, Revoke]),
write("web.publish").effects(&[Update, Expose]),
write("models.run").effects(&[Spend]),
```

| Effect | Destructive? |
|---|---|
| `Create`, `Update` (reversible: the previous value is kept) | no |
| `Overwrite`, `Delete`, `Purge`, shortening retention | **yes** |
| `Revoke` (access, keys, members) | **yes** |
| `Expose` (publish, share with a peer) | only if the grant names it |
| `Spend` | only within the grant's limits |

A plan is judged by its **computed steps**, not its name: a `spaces.plan` with one delete step is
destructive. A bundle is delegable only if every subject in it is. `xtask check` fails a write
whose fixtures show an effect it did not declare.

### The floor

In `approvals/core`, as code. A delegate never approves:

- any `Overwrite`, `Delete`, `Purge` or retention cut, or any `Revoke`;
- anything with a `sensitive` field (secrets, keys);
- a change to policy, grants or delegations (no widening its own power), identity, membership,
  passkeys, or federation trust (`share`, `accept`, leases);
- a subject where another party is required.

The policy may add exclusions; it cannot remove these.

### The grant

```toml
[delegation]
delegates    = ["ai-agent:executor"]
proposers    = ["ai-agent:planner"]
self_approve = false
spaces       = ["home-a"]

[[delegation.allow]]
address = "buckets.import.*"
limits  = { bytes_per_day = "500 GB", cost_usd_per_day = 50 }

[[delegation.allow]]
address = "email.backfill.*"

[[delegation.allow]]
address = "models.*"
limits  = { spend_usd_per_day = 20 }

[delegation.limits]
approvals_per_hour = 20
hold     = "15m"
expires  = "2027-01-03"     # at most 30 days; renewing takes the passkey again
notify   = "each"           # each | daily | none
```

- **Made, renewed and widened only by the person**, as an approval whose card lists what is
  allowed and, apart, what is never allowed. Off by default; it matches only what it names.
- **Agents check each other**: with `self_approve = false` (the default) a planner proposes and
  an executor approves. Every delegated approval carries the agent's reason, kept with it.
- **Hold**: a delegated decision waits before it runs; the console shows it ("approved for you
  by ai-agent:executor; runs in 12 min") and the person can stop it.
- **Undo**: only reversible changes pass the floor, so each run records how to reverse it; undo
  is an ordinary proposal.
- **Checked again at run time**: the grant (not revoked, not expired), its limits, the floor, the
  policy and the basis, so a revoke stops approvals not yet run.
- **Revoking is instant**: it only narrows, so it is the console's third write beside secret
  input and approvals: one tap and a passkey, no proposal.
- **On the record**: `approvals.audit` keeps the grant, delegate, proposer, reason, subject and
  outcome; the timeline shows "decided for you by … under grant …".
- **Machines**: `Effect::Approve` may be answered by a delegate under a grant, so a long import
  does not stall overnight.
- **Federation**: a grant covers the person's role in their spaces, never another space's owner.

```mermaid
flowchart TB
  YOU(["person"]) -->|"passkey: create / renew"| GRANT["delegation grant"]
  YOU -->|"one tap + passkey: revoke"| GRANT
  PLAN["ai-agent:planner proposes"] -->|Subject| POL["policy.core"]
  POL -->|"needs approval"| APR["approvals.core"]
  APR --> FLOOR{"floor: destructive? sensitive? policy, grants, identity, trust?"}
  FLOOR -->|yes| WAIT["waits for the person"]
  FLOOR -->|no| MATCH{"a grant allows it, within limits?"}
  MATCH -->|no| WAIT
  MATCH -->|yes| DEL["ai-agent:executor approves, with a reason"]
  DEL --> HOLD["hold: shown in the console, can be stopped"]
  HOLD --> EXEC["executor: grant, limits, floor, policy, basis again → run once"]
  WAIT -->|passkey| EXEC
  EXEC --> AUD["approvals.audit → timeline"]
  EXEC --> UNDO["records how to reverse it"]
```

## Federation: every call names a space

### Today

The platform's `mcp-federation` capability (`federation.rs`, 412 lines; `docs/plans/mcp-federation.md`)
lets one OAuth MCP connection to the home space read a linked space. Its rules are right:

- **bilateral**: each record grants the peer, the person, the app (or all the person's apps) and
  the tools; each half is approved with a passkey on its own space;
- **membership on both sides**: the same person, Viewer or higher, on both;
- **re-read on every call**: discovery and calls read both records and memberships again, so a
  revoke takes effect at once, even for a client with an old tool list;
- **no forwarded credentials**: the platform dispatches with the destination's scope; client
  tokens and keys never cross;
- **logged**: destination, source, person, app, tool and outcome; never arguments or results.

Its shape is a special case: one direction (home → linked, in code), three tools (`READS`, all
from one capability), one platform (the plan says another "would require a separate transport
design"), its own discovery tool (`federated_instances`), an `instance` argument patched into
each shared tool's schema, and grants in another hand-written field of `CapabilitySettings`.

### The tenet

**Every call is addressed to a space, and every crossing between spaces is a grant.**

```
caller (person + app) ──► Address { space, capability, tool } ──► decision ──► host executes
```

A local call is an address whose space is the caller's own. Grants, re-reading, audit and
"never forward credentials" are the rules of every call, not of a capability. Federation stops
being a capability and becomes how calls are addressed.

### `kit`: the vocabulary

`kit::address` holds `Address { space, capability, tool }` and `SpaceRef { platform?, id }`.
`kit::declare` adds a `ToolSpec` to each declaration: its access and whether a peer may be
granted it.

```rust
tools: &[
    tool("droplet_jobs").read().shareable(),
    tool("droplet_job").read().shareable(),
    tool("droplet_create").write(),           // never shared
],
```

`READS` goes: any tool declared read-and-shareable can be granted. Tools are not shareable
unless declared so. Writes are never shared; a write in another space goes through that
space's own approvals.

### `spaces/core`: grants are part of the record

```toml
[[share]]                      # this space lets a peer's callers read these tools
peer   = "tenant-a"
person = "person-b"
app    = "*"                   # or one app's id
tools  = ["digitalocean.droplet_jobs"]

[[accept]]                     # this space's callers may reach the peer
peer   = "tenant-a"
person = "person-b"
```

Both halves are still needed. They are one approval with two approvers, the owners of both spaces
(see "Approvals: one subject, one executor"), complete when both have approved the same digest.
Direction is which space shares and which accepts. "Home to linked only" becomes a `policy` rule, not code.

### `spaces/federation`: the decision, pure

```rust
pub fn permitted(call: &Address, caller: &Caller, source: &Record, destination: &Record,
                 access: &Access, tool: &ToolSpec) -> Decision;
pub fn reach(caller: &Caller, home: &Record, peers: &[Record], access: &Access,
             offers: &Offers) -> Reach;   // every space and tool this connection may call
```

`permitted` and `Available::load` with the I/O removed: the host reads the records and
memberships, the crate decides, the host dispatches and logs. Its fixtures are the plan's
canary: a missing grant, an app outside the grant, a revoke on either side, a demoted member.

### `spaces/catalogue`: one view across spaces

`resolve` also takes a caller's `Reach`, so the console, the MCP tool list and the CLI see one
catalogue whose tools are already addressed. `federated_instances` becomes that catalogue's list
of spaces; the patched `instance` argument becomes the address's `space`, the same on every
tool; `pigeon space list` shows every space the connection reaches.

### Machines reach spaces the same way

```rust
Effect::Call { to: Address, args: Value }
```

`email.backfill` on a Mac can write into any space the connection reaches, and the same
`permitted` runs whichever host executes it.

### Transport: the host's, and replaceable

| Executor | When | What crosses |
|---|---|---|
| `local` | the same platform and Directory (today) | nothing; the platform dispatches in the destination's scope |
| `binding` | another Worker of the same platform (`remote.rs`) | the bound Worker's own caller signature, as now |
| `platform` (later) | a space on another Pigeon platform | a short-lived assertion signed by the source platform, exchanged at the destination for a scoped token (OAuth token exchange, RFC 8693); never the client's token |

The assertion's format and checks are pure and live in `identity/oauth`; only the HTTP is the
host's.

### Audit: one record per call

Every dispatch records source space, destination space, person, app, tool and outcome, never
arguments, results or credentials. That rule belongs to every call, so it lives in
`approvals/audit`, and each host writes the record where it keeps logs.

```mermaid
flowchart LR
  subgraph CALLER["caller"]
    APP["app: CLI, iOS, MCP client"] --> PERSON["person (OAuth)"]
  end
  subgraph PURE["pigeon-capabilities (pure)"]
    ADDR["kit::Address"]
    DECL["ToolSpec: access, shareable"]
    REC["spaces.core: share / accept"]
    MEM["identity.membership"]
    FED["spaces.federation: permitted / reach"]
    RES["spaces.catalogue: one catalogue across spaces"]
    AUD["approvals.audit"]
  end
  subgraph HOST["host executors"]
    LOCAL["local"]
    BIND["binding"]
    PLAT["platform (later)"]
  end
  PERSON --> ADDR --> FED
  DECL --> FED
  REC --> FED
  MEM --> FED
  FED --> RES
  FED -->|allowed| LOCAL & BIND & PLAT
  FED --> AUD
```

### The cost

- **Wider than today.** Any read tool may be marked shareable. The guards are the same as
  today's, applied generally: not shareable unless declared, both sides grant, re-read per call.
- **The record changes shape again**: `share` and `accept` replace `federation`. It rides the
  same one-time migration as generic `capabilities` (plan.md, P2).
- **Across platforms is new work**: trust between platforms, their identities, revocation over a
  network. The design leaves room for it; it comes last, after the same-platform path runs on the
  pure decision.

## The console, per space

The console is a capability a space turns on or off. On, the space's own Worker serves it on the
space's own zone. Off, the space is headless: the CLI (and MCP) is how you reach it. Either way,
any console shows every space you reach, headless ones included, limited by your access.

### On or off, in the record

```toml
[capabilities."web.console"]
pin     = "^1"
options = { mount = "subdomain", subdomain = "console" }   # console.example.test
# or
options = { mount = "path", path = "/console" }            # example.test/console
```

- **Off by default.** A space without it serves no console, no routes and no console sign-in.
- **Turning it on, moving it or turning it off** is a proposal from the CLI
  (`pigeon space set web.console mount=subdomain subdomain=console`), approved with a passkey.
- **Checks**, as problems with codes: the subdomain is a valid label in one of the space's
  zones (`console.zone`); the path does not clash with another route (`web.routes`)
  (`console.path_taken`); a path mount needs every site on that host script-free
  (`console.shared_origin_scripts`), the rule `landing` follows today.
- **A subdomain is the default**: its own origin, so its cookie can be `__Host-` and never
  reaches the public site, and its CSP is its own. A path mount shares the site's origin, hence
  the script-free rule. On a lent name (see "Names"), only a path mount is possible.

### The space serves it

`spaces.plan` turns the record into steps in the space's own account:

1. **Install the bundle**: `site`'s `console` variant at the pinned version, installed into the
   space's account as `site_worker.js` is today. Upgrading it is a plan, approved.
2. **Route it**: the custom domain or route on the space's one Worker, and DNS if needed.
3. **Register it**: the console is an **OAuth client of the platform** for its origin
   (`https://console.example.test/callback`), like the CLI and the iOS app.
4. **Enrol a passkey** for its domain (below).

Turning it off is the reverse, under the ledger rule. **Requests stay same-origin**: the page
talks only to its own host (`/api/*`); the space's Worker keeps the OAuth tokens in an HttpOnly
cookie and forwards calls to the platform, so no token reaches script and the CSP keeps
`connect-src 'self'`. The platform's `/app` becomes the home space's console, mounted on the
platform's domain by the same means; old bookmarks redirect.

### Passkeys on the space's domain

A passkey belongs to one RP ID, so the platform's passkeys do not work on `example.test`.

| Option | How | Limit |
|---|---|---|
| Related Origin Requests (WebAuthn L3) | the platform lists console origins in `/.well-known/webauthn` | about five distinct domains per list; not in older browsers |
| **A passkey per console domain** (chosen) | turning a console on enrols a passkey for its domain, approved with one the person already has | one enrolment per domain |

Approvals are bound to the person and the digest, not to a domain: the platform keeps each
person's credentials for every domain and accepts any. It verifies `clientDataJSON.origin`
exactly against the origins it knows, so a page on a lent subdomain cannot use an assertion for
its parent's RP ID. `site_passkeys` already keeps per-space passkeys for visitors; this extends
it to owners and members (`identity.passkeys`).

### Off: the CLI is the entry point

| Console | CLI |
|---|---|
| panels | read commands generated from the same declarations (`pigeon space show`, `pigeon data status`) |
| approvals | `pigeon approvals`; `pigeon approve <id>` |
| secret input | `pigeon secret set buckets.backblaze application_key` (value on stdin) |

`approve` and `secret set` take the passkey on a **small fixed ceremony page of the platform**:
one card or one slot, then back to the terminal, as `pigeon space authorize` does. It is not the
console. The iOS app approves as it does today.

### Every space you reach, in one console

```
the console's space          every panel it runs; approvals you answer
spaces you are a member of   its panels, as far as your role allows (Viewer reads, Owner approves)
spaces shared with it        only the tools granted by share/accept
```

- **The console's space is the source**: `spaces.federation::reach(caller, source)` lists the
  spaces, `spaces.catalogue::resolve` each space's panels, and every read is an `Address` checked
  by `permitted` on each call, so a revoke hides a space at once.
- **A headless space needs nothing**: its panels are in the declarations and the bundle carries
  every panel the platform offers; another space's console shows them, limited by your role.
- **A space switcher** labels how you reach each space (`this console`, `member · Owner`,
  `member · Viewer`, `shared · 3 reads`).
- **Approvals across spaces**: one list of every card you must answer, each naming its space;
  a two-party approval shows your half.

## Zones and routes: several domains, one table

A space may own several zones, and says in one table what answers at each host and path, and
who may enter. Redirects, site mounts, the console's mount, lent names and private paths are all
rows of it.

### What exists today

The record already allows several zones (`zones: Vec<String>`), but what answers is spread over
four places: `redirects` (a whole host to a URL, `site_redirect.js`), each site's `targets`
(`Zone`, `Domain`, `PathMount` with one segment, `Subdomain`), each site's `auth` and `allow`
(passkey sign-in for a whole site, `site_passkeys`, with the RP ID the site's host), and the
console on the platform's host. A site is public or private as a whole; a private path inside a
public site cannot be said.

### Zones

```toml
[[zone]]
name    = "example.test"
primary = true                 # canonical links, feeds and the sitemap use it

[[zone]]
name = "example-b.test"        # a second domain the space owns
```

- Each zone is in the space's account (or its linked account) and is added by plan: the zone
  must exist there with its nameservers live; `spaces.plan` adds DNS and routes, never deletes.
- One zone is **primary**. Others serve what their routes say; a zone with no route of its own
  answers 404.
- Borrowed names (see "Names") are zones too, with their lease's limits (first level, the `for`
  list).
- Each zone has its own uses: a site, the console, mail (`email` addresses per zone).

### Routes

```toml
# example-b.test (and www) sends everything to example.test, path and query kept
[[route]]
hosts    = ["example-b.test", "www.example-b.test"]
redirect = { to = "https://example.test", keep_path = true, status = 301 }

[[route]]
hosts    = ["www.example.test"]
redirect = { to = "https://example.test", keep_path = true, status = 301 }

# the home page and the blog: one site at the root of example.test
[[route]]
hosts = ["example.test"]
path  = "/"
site  = "main"

# a private part of the same site
[[access]]
hosts = ["example.test"]
path  = "/abc/"
allow = ["members", "visitor:person-c"]     # space members, and invited visitors
```

`web.routes` (pure) compiles the table and answers one question for the space's Worker:

```rust
pub fn route(host: &str, path: &str, table: &Table) -> (Answer, Access);
pub enum Answer { Serve { site, path }, Redirect { to, status }, Console, Forward(Lease), NotFound }
pub enum Access { Public, Passkey { allow: Vec<Who> } }
```

- **The longest path wins**; routes on one host may not overlap but by prefix; a host is either
  a redirect or served, never both. Problems name the clash (`routes.overlap`,
  `routes.redirect_and_serve`).
- **Reserved paths**: `/.well-known/`, `/_pigeon/` (visitor sign-in and the origin check), and
  the console's path and `/api/` when the console is mounted on a path.
- **One host, one RP ID**: a visitor's passkey belongs to the host it was made on, so private
  paths sit under one canonical host; the redirect from `example-b.test` sends visitors there
  before they sign in.
- The table is data: the plan installs it with the space's Worker, as `PIGEON_REDIRECTS` is
  today, and `site_worker.js` asks `web.routes` (built to WASM) on each request.

### The blog under `/blog`

The site's own repository says where its pages go; the route says where the site is mounted:

```toml
# the site's .pigeon/site.toml
template = "site@1"

[collections.posts]
path      = "content/posts"
permalink = "/blog/posts/:slug/"

[collections.pages]
path      = "content/pages"
permalink = "/blog/pages/:slug/"
```

`content/index.toml` (blocks: a `hero`, then a `posts` block) is the home page at `/`. A post is
`example.test/blog/posts/<slug>/`, another page `example.test/blog/pages/<slug>/`. A site can
also be mounted below the root (`path = "/blog"`, permalinks then relative to it) when the home
page is a different site.

### Private paths

`[[access]]` rows are approved in the record, not written in the site's repository, so a change
to who may enter is always an approval. Visitors are invited by proposal (`pigeon site invite
person-c`), approved like any change; the console is read-only.

- **Enforced at the edge**: the space's Worker checks the visitor's passkey session before it
  serves anything under the path, as protected mounts are checked today.
- **Kept out of public files**: the site's build receives the access table, renders private
  pages into a separate prefix that is only served after the check, and leaves them out of
  feeds, the sitemap, `posts` blocks on public pages and any search index. Private pages carry
  `noindex` and `Cache-Control: private`. A fixture proves a private post appears in no public
  file.
- **Who**: `members` (the space's members), `visitor:<id>` (invited visitors with a passkey on
  this host), or a named group.

## Names: lending a subdomain to another space

Not everyone has a domain, and some features need one: a site, a console, later mail. A space
with a zone can lend a first-level subdomain of it to a space it federates with. The names do
not say who they are for: two short words, oddly paired.

```
rough-pear.example.test     soft-car.example.test     blue-night.example.test
```

### What exists today

The platform already serves **platform subdomains**: a hostname in the platform's own zone,
served by `pigeon-sites`, forwarded to the space Worker's protected `workers.dev` origin, which
accepts only requests bearing its origin key (`site_origin.js`, `PIGEON_ORIGIN_KEY`); the plan
keeps them (`SeenSubdomain`, `subdomain:{hostname}`), and `instance_subdomains` lists them. Their
names follow the space's id, so they say whose they are. Lending generalizes this: any space's
zone can lend, and every lent name is generated.

### `spaces.names`: the names

```rust
pub fn generate(env: &Env, taken: &Taken, words: &Words) -> Label;   // "rough-pear"
pub fn check(label: &str, zone: &Zone, taken: &Taken) -> Result<(), Problems>;
```

- **Two words, short and unrelated**: a first word from one list (textures, colours,
  temperatures, moods: `rough`, `soft`, `blue`, `dim`, `wry`) and a second from another
  (foods, objects, weather, places: `pear`, `car`, `night`, `fig`, `jar`). Words of three to five
  letters, labels of at most eleven. **Odd on purpose**: the two words come from different
  categories, and a short list of common compounds (`hot-dog`, `blue-sky`) is refused.
- **Clean lists**: no names of people, places or brands; nothing offensive in common languages;
  no confusable pairs (`l`/`1`, `rn`/`m`); no homophones of reserved labels. The lists live in the
  crate (`words/first.txt`, `words/second.txt`); changing them is a minor release and never
  changes a name already given.
- **Reserved labels** are never generated or accepted: `www`, `mail`, `mx`, `api`, `app`,
  `console`, `admin`, `login`, `auth`, `oauth`, `id`, `sso`, `status`, `cdn`, `_dmarc`, and any
  label the lending space already uses.
- **Random, never derived**: from `Env`'s entropy, not from a space's id, a person or an order,
  so nothing about the borrower can be read from the name. With lists of a few hundred words
  each there are a few hundred thousand names; a zone close to full gets a third word.
- **Not reused**: a name returned is kept aside for 180 days before it can be given again, so
  links to the old borrower never reach a new one.
- **Renaming** is a new name and an approval; the old one is kept aside as above.

### Leases: one approval, two parties

```toml
# the lending space's record
[[lend]]
name = "rough-pear"           # generated, shown on the card
to   = "tenant-a"
for  = ["site", "console"]    # what the borrower may serve there; "mail" later

# the borrowing space's record
[[borrow]]
name = "rough-pear.example.test"
from = "home-a"
```

A lease is one subject with two approvers, the owners of both spaces (approvals' approver
sets), as federation's `share` and `accept` are. The lender can end it, and the borrower can
release it; ending it is a narrowing change and takes one passkey. A lease needs the two spaces
to federate (the borrower must be a space the lender can name), but grants no tool access: a
name is not a share.

### How a lent name is served

```
 visitor ──► rough-pear.example.test ──► lending space's Worker (wildcard route on *.example.test)
                                             │  looks up the lease
                                             ▼
                           borrower's protected origin (its Worker, origin key, as today)
```

- **Not enumerable**: one wildcard DNS record and one wildcard route on `*.example.test`, and
  the zone's wildcard certificate, so no lent name appears in DNS or in certificate transparency
  logs. An unknown name answers exactly as a name never given.
- **First level only**: a wildcard certificate covers one level, so a borrower serves its site
  at `rough-pear.example.test` and its console at a path (`rough-pear.example.test/console`),
  never at `console.rough-pear.example.test`.
- **Cookies stay apart**: the lender's Worker strips `Set-Cookie` with a `Domain` attribute from
  the borrower's answers and drops the lender's own cookies from forwarded requests; the
  lender's console uses `__Host-` cookies, which a sibling subdomain cannot set or read.
- **What the borrower is told**: TLS ends at the lender's zone, so the lender's Worker sees the
  traffic it forwards. The lease card says so in words before either side approves.
- **Inside the borrower**, a borrowed name is a zone like its own for what `for` allows: `site`
  mounts there, the console mounts at a path, `spaces.plan` routes it. Features that need more
  (mail, which needs MX records and routing in the lender's zone) come later, each as a `for`
  value the lender grants.

### Where it lives

`spaces/names` (pure): generation, word lists, reserved labels, the lease model and its checks,
with fixtures fixing `Env`. `spaces/plan`: the lender's wildcard DNS, route and lease table; the
borrower's origin and its mounts. `spaces/core`: `lend` and `borrow` in the record.
`approvals`: the two-party lease. The platform's own subdomains become leases from the platform's
zone, and new ones get generated names.

## Foundations in `kit`: wire, env, snapshots, problems

Four things every crate relies on, settled before the crates that use them move.

### `kit::wire`: the contract between Workers, as declarations

**Today.** `pigeon-contract` (1.2k lines) is how the core Worker speaks to the capability Workers
(`pigeon-sites`, the model and CI gateways, the proxy) over service bindings: `wire.rs` (380:
`CONTRACT = 1`, peers one version behind accepted, `Manifest` → `CapabilityManifest { tools,
sections, routes, footprint, secrets, wants, versions, options: Value }`, `CallRequest`, `OPS`
and eleven `CORE_OPS`), `caller.rs` (310: the signed caller, HMAC, a minute, a nonce, bound to
op and body; already pure), `keys.rs`, `ask.rs` and `serve.rs` (I/O). `CapabilityManifest` is a
declaration written out by hand for the wire, so the platform has two catalogue models, linked
and remote, and `remote.rs` translates between them every minute.

**Design.** One type: a manifest is a list of declarations.

```rust
pub const CONTRACT: u32 = 2;                  // 2 = declarations; 1 still accepted
pub struct Manifest { pub contract: u32, pub worker: String, pub commit: String,
                      pub declarations: Vec<Declaration> }
pub struct Call    { pub to: Address, pub args: Value, pub caller: Signed }    // was CallRequest
pub struct Propose { pub subjects: Vec<Subject>, pub caller: Signed }         // was the `approval` op
pub struct Answer  { pub result: Result<Value, Problems> }                     // typed refusals
```

| `CapabilityManifest` | Becomes |
|---|---|
| `tools` | `ToolSpec`s: access, shareable, schema from the types |
| `sections` | the capability's `console.toml` panels |
| `secrets` (`SlotSpec`) | `console.toml` secret slots, with their state tool |
| `options: Value` | typed `OptionSpec`s; the core no longer re-checks untyped JSON |
| `versions` | the declaration's version, serves and changelog |
| `footprint` | the declaration's `architecture` part |
| `wants` | declared `events` |
| `routes` | `Placement::Remote { worker, routes }` |

- `wire.rs`'s types and `caller.rs`'s `sign`/`verify` move to `kit::wire`. `ask.rs`, `serve.rs`
  and `keys.rs` stay in the platform as a small adapter crate (`pigeon-wire-worker`).
- The core's own ops (`credential*`, `ci_scope`, `sites_scope`, `verify`, `grant`,
  `deploy_grant`, `service_user`) become tools of the platform's own declaration; `dispatch`
  becomes `Call` with an `Address`; `approval` becomes `Propose`. `CORE_OPS` and
  `CALLERLESS_OPS` go: "callerless" is a declared attribute.
- **Versioning**: `kit::wire`'s major is the contract number. The rule it already states (fields
  only added, unknown fields ignored, one version behind accepted) becomes checked: golden JSON
  fixtures for every message both ways, every previous-major fixture parsed in CI, and
  `cargo semver-checks` on the types.
- **Rollout**, receiver first as `caller.rs`'s context was: the core accepts 1 and 2; each Worker
  moves to 2 as its capability moves here; 1 goes when no manifest speaks it.

### `kit::env`: time and randomness are inputs

**Today.** Mixed: `approval.rs` takes `now_ms` (33 times) and `caller::sign` takes `now_ms` and
a nonce, but `s3.rs` reads `Date::now()` inside its signing, and `tokens.rs`, `identity.rs`,
`notify.rs` and `artifacts.rs` read the clock themselves; `pigeon-core` depends on `getrandom`.

**Design.**

```rust
pub struct Env {
    pub now_ms: i64,        // UTC milliseconds, from the host
    pub entropy: [u8; 32],  // fresh from the host's secure random source, every call
}
impl Env {
    pub fn rng(&self, label: &str) -> ChaCha20Rng;   // domain-separated ("webauthn.challenge")
    pub fn day_utc(&self) -> Day;                     // "per day" limits
}
pub fn parse_duration(s: &str) -> Result<Duration, Problems>;   // "15m", "30d"
```

- Every entry point takes it (`Pure::call`, `Machine::step`); nothing reads time or randomness
  another way (see "Purity, enforced").
- **As unpredictable as today**: in production `entropy` is fresh secure randomness for every
  call; pure code only expands it, by label, so no two uses share a stream. In tests the seed is
  fixed, so outputs are exact.
- **Never backwards within a machine**: a machine keeps the latest `now_ms` it has seen in its
  snapshot and uses the later of that and the host's, so a skewed clock or another host on
  resume cannot run an expiry or a hold backwards.
- **Fixtures set time**: `env = { now = "2026-12-04T10:00:00Z", seed = "00…01" }`, and a machine
  transcript may move it between outcomes (`at = "+16m"`). "The grant expired between approval
  and run", "the hold passed", "the challenge is too old", "the daily limit reset at midnight
  UTC" are ordinary tests.
- Days are UTC. A time zone per grant can come later if wanted.

### `kit::machine::Snapshot`: resuming across versions

**Today.** Each long job keeps its state its own way (the CLI's SQLite `state.rs`, the Data
Worker's backfill checkpoints, the ingest engine's runs, `land/state.rs`, `retire.rs`'s journal),
and none records which version wrote it. An upgrade during a long import is assumed to work.

**Design.**

```rust
pub struct Snapshot {
    pub component: String,   // "email.backfill"
    pub version: Version,    // the crate version that wrote it
    pub schema: u32,         // the state's shape, declared by the machine
    pub at_ms: i64,          // the latest Env::now_ms it saw
    pub state: Vec<u8>,      // canonical encoding (kit::change), no sensitive fields
    pub digest: Digest,      // checked on resume
}
```

1. **Within a major, every snapshot resumes**: a minor or patch must resume every schema its
   major wrote, through chained `migrate` steps. `xtask check` refuses a release that bumps
   `SNAPSHOT_SCHEMA` without a `migrate` step and its fixture.
2. **A new major declares what it resumes** (`RESUMES`), with fixtures recorded by the old major,
   or declares that it does not.
3. **The host decides on resume**:

```mermaid
flowchart TD
  S["host loads a snapshot (component, version, schema)"] --> D{"digest ok?"}
  D -->|no| C["Problem snapshot.corrupt → the person: restart or abandon"]
  D -->|yes| P{"the space's pin allows the newest offered version?"}
  P -->|no| OLD["resume on the version the pin allows"]
  P -->|yes| R{"the newest version's RESUMES covers this schema?"}
  R -->|yes| NEW["migrate → resume on the newest"]
  R -->|no| DRAIN["resume on the version that wrote it, until Done (the host keeps carrying it)"]
```

4. **No silent major crossing**: a run moves to a new major only if the pin allows it and the
   major declares it resumes the schema; otherwise it finishes where it started.
5. **The older major stays while it is needed**: while a space pins it *or a live snapshot needs
   it*. `capabilities_upgrade_plan` reports live snapshots per version.
6. **No secrets in snapshots**: `sensitive` fields are left out; a resumed machine asks for
   credentials again by effect. A stolen snapshot gives away progress, never keys.
7. **Snapshots between effects; effects repeat safely**: every effect carries a key (component,
   run, step), so a resumed machine that sends an effect again is not applied twice. Uploads
   already are (offset and SHA-256); the rule makes every effect so.
8. **Abandoned runs**: a machine declares `max_idle` (such as 30 days); an older snapshot is not
   resumed on its own, but shown in the console to restart or abandon.

Each release records snapshot fixtures (`fixtures/snapshots/<version>/*.snap`); CI resumes every
recorded snapshot of every version still promised and runs it to the end of its transcript.

### `kit::problem`: one shape for every refusal

**Today.** Six `Problem` structs (`blog`, `landing`, `timeline`, `branding`,
`sites/templates.rs`, `console/options.rs`'s `{capability, path, message}`), about 238
`Result<_, String>` in `core`, `ingest` and the capabilities, the contract's `Refused`, and notes
such as "the record changed since this draft". An agent cannot tell "retry later" from "never".

**Design.**

```rust
pub struct Problem {
    pub code: Code,                    // stable, dotted: "options.required", "approval.stale"
    pub at: Option<Location>,          // Path("federation.0.tools") | File { path, line, col }
                                       //   | Address(..) | Step(n)
    pub message: String,               // for people; free to reword
    pub severity: Severity,            // Error | Warning | Note
    pub data: BTreeMap<String, Value>, // for programs: limit, observed, expected; never sensitive
    pub next: Option<Next>,            // Retry { after_ms } | Propose(subjects) | Command(..) | AskPerson
}
pub struct Problems(Vec<Problem>);     // always a list, reported together
```

- **Codes are contract.** `kit` owns the common families (`options.*`, `policy.*`, `approval.*`
  such as `stale`, `expired`, `used`, `floor`; `federation.*`, `snapshot.*`, `wire.*`, `env.*`,
  `host.*`); each capability declares its own under its name
  (`code("email.backfill.uidvalidity_changed").next(Retry)`). `xtask check`: every code in a
  crate's fixtures is declared, none twice; removing a code or changing its meaning is a major.
  Messages may be reworded; agents act on `code` and `next`.
- **One shape, each surface its form**:

| Surface | Form |
|---|---|
| CLI | compiler style: `error[options.required]: pick at least one tool --> .pigeon/site.toml:4:1`, then `next` as a hint |
| MCP | `isError: true` with `{"problems": [...]}` |
| console | the message beside the field or panel at `at`; `Propose` shown as the command to copy |
| wire | `Answer { result: Err(Problems) }`; `Refused` becomes `wire.*` codes; an HTTP status per family |

- `data` never holds a field declared `sensitive`, checked by fixtures.
- Hosts turn their I/O errors into `host.*` problems (`host.io`, `host.timeout` with `Retry`).

### When

`env` and `problem` come at step 0: every crate's signatures use them. The snapshot rules come at
step 0 too, before `email.backfill` becomes a machine (step 5). `wire` (contract 2) comes with the
first capability hosted in another Worker (`site`, which `pigeon-sites` serves, step 7).

## The runtime: hosts as data

A space's host is the Worker that serves it and the command line that plans and applies it.
The first two hosts (pigeon-fly's, and the borrower's of Rollout 2) were each a Rust workspace
in the space's own repository: some 18,000 lines between them, most of it copied from one to the
other (the Cloudflare client, the account read, the host's plan, the run, mail, serving, the
Worker's runtime), and the rest code any space would need (the console, the executor, lending
and borrowing). What made the two spaces differ was already data: the record's selections,
`[[lend]]` or `[[borrow]]`, the console on or off.

Decided (2026-12-05): **the code moves here and a space's repository holds only data.**

```
the space's repository                     pigeon-capabilities
  .pigeon/space.toml   the record            kit/, capabilities/   pure: decide, plan, render
  .pigeon/host.toml    the host's settings   runtime/              I/O: one Worker, one CLI
  .pigeon/site.toml, content/, static/                  │
  docs/                                                 └─ a release: the Worker bundle
                                                           and `pigeon`, by version and digest
```

**Two tiers in one repository.** `kit/` and `capabilities/` stay pure ("Purity, enforced"
holds unchanged). `runtime/` is a Cargo workspace of its own, excluded from the root one, so the
bans never reach it and it may depend on `worker`, `reqwest` and an async runtime. It connects,
stores, sends and keeps time; everything it decides, it asks a capability. Two rules hold the
line, both in `cargo xtask check`: nothing outside `runtime/` depends on a runtime crate, and
every folder in `runtime/` is a crate named `pigeon-runtime-<folder>` with a README and a
changelog.

| Crate | What |
|---|---|
| `runtime/transport` | Cloudflare's API over `fetch` (the Worker) or reqwest (the command line), as `cloud.cloudflare` describes its requests and answers; buckets through bindings or the API; the clock and randomness that become `Env`. |
| `runtime/worker` | The one Worker: serving (`web.routes`, `site`), mail (`email.receive`), lending and borrowing (`spaces.names`), the passkey gate and the console (`web.console`, `identity.passkeys`), the executor and its cron (`approvals`, `cloud.tokens`, `spaces.plan`), federation (`spaces.federation`, `identity.oauth`). |
| `runtime/cli` | `pigeon`: build, plan, propose, bootstrap, apply, for any space's repository. |

**One bundle per release, not per space.** As for the console ("one build per platform
release"), the Worker is built once per runtime version and released with its modules' SHA-256
and the bundle's digest. Every space runs the same bytes; what differs reaches the Worker as
data at upload:

- **The record and the host's settings**, as one JSON text binding, checked by the plan
  against the binding size limit. The route table is compiled from them when the isolate starts
  (`web.routes` is pure and quick); nothing about a space is compiled in.
- **Secrets**, as today, and never in a proposal: the parent key (`MINT_KEY`), the lending key's
  seed, the trust key.
- **Which capabilities run** comes from the record's selections resolved against the runtime's
  offer (`spaces.catalogue::resolve`). A capability the record does not select answers nothing.

The plan's Worker step covers the bundle's digest and the bindings, so a change to either is a
change the owner approves. A proposal names the bundle by release and digest; the executor
fetches the release's modules and refuses any whose hash differs. Nothing is built from the
space's repository but its site.

**`.pigeon/host.toml`** replaces each host's `host/host.toml`: one type in `spaces.core` for every
host, the union of what the two hosts kept (the account, where the ledger, manifest, uploads and
leases are kept, the compatibility date, the lender's key or the leases' origins) and the
runtime's pin, `runtime = "<version>"` with `bundle = "sha256:…"`. Bumping the runtime is a
one-line change to it, planned and approved like any other.

**A thin wrapper, only when needed.** A host with code of its own (a capability not yet here)
keeps a workspace of one crate whose Worker is `pigeon_runtime_worker::serve(offer![…])` and
releases its own bundle. Neither host needs one.

**Staged, because the executor is live.** A Worker that runs an executor reads its proposals
with the format it was built with. A change to that format lands in two approvals: first a
Worker that reads both, then the change (the borrower's move to a `home` record went this way).

## Purity, enforced

`xtask check` runs these, and so does CI:

1. **Banned crates** (`deny.toml`): `worker`, `wasm-bindgen`, `js-sys`, `web-sys`, `tokio`,
   `async-std`, `futures-io`, `reqwest`, `ureq`, `hyper`, `rustls`, `getrandom`, `rand`, `uuid`
   with `v4`. `kit` alone may use `rand_chacha` (no `getrandom`), to expand `Env`'s entropy.
   Sources: crates.io and this repository only.
2. **Banned items** (`clippy.toml`): `std::fs`, `std::net`, `std::env`, `std::process`,
   `std::thread`, `SystemTime::now`, `Instant::now`, `chrono::Utc::now`, `js_sys::Date::now`,
   `rand::thread_rng`, `uuid::Uuid::new_v4`. Time and randomness are inputs (`kit::env`).
3. **No string errors**: a public function in a capability crate returns `Problems`, never
   `Result<_, String>`; `xtask check` reads the public signatures.
4. **Both targets build**, with no features: native and `wasm32-unknown-unknown`.
5. `#![forbid(unsafe_code)]` everywhere.
6. **The runtime stays above**: nothing outside `runtime/` depends on a `pigeon-runtime-*`
   crate; `runtime/` is excluded from the workspace, and its crates are named and documented like
   the others ("The runtime: hosts as data").
7. **The layer rule**: a crate depends only on `kit` and on crates in lower layers; across
   domains, only on another domain's `core` and layer-2 parts (`email.backfill` may use `content`
   and `transfer`; `email.protonmail` may not use `buckets.s3`). `xtask graph` draws the graph
   and fails on a breach or a cycle.

## Versions, changelogs and releases

- **`CHANGELOG.toml`** beside each `Cargo.toml` is `versioning.md`'s `Entry` list as data. The top
  entry equals the crate's version; a breaking entry has a migration and moves MAJOR (MINOR below
  1.0). `pigeon-kit` checks this in each crate's tests.
- **Fixtures are the compatibility promise.** For a crate whose version changed, CI runs the
  **previous tag's fixtures** and `cargo semver-checks` against the new code. Any failure
  requires a major bump with a breaking entry.
- **Dependents follow.** When a crate's major moves, `xtask affected` lists the crates that
  depend on it. Each is re-released, or keeps the old major on purpose (Cargo allows both).
- **Releasing**: `cargo xtask release email/providers/protonmail` (or its component name)
  checks all of the above, tags `email.protonmail-v1.2.0`, and pushes the tag. `release.yml`
  repeats the checks on the tag and publishes a GitHub Release with the changelog entry.

## Pinning and consuming

1. **Build pin: which versions a host carries.**
   `pigeon-email-backfill = { git = "https://github.com/pigeon-fly/pigeon-capabilities", tag = "email.backfill-v1.0.0" }`.
   `Cargo.lock` records the commit. Bumping is a one-line PR that shows the changelog in between.
2. **Space pin: which carried version a space runs.** Set only with the person's passkey. Today
   it is `Instance.pins` (`{"email.backfill": "^1", "site": "^1"}`); once `spaces/core` moves, each
   capability the space turns on carries its own `pin` (see "Selection: in the space").
3. **Carrying two majors**: two renamed dependencies on two tags, registered as two entries in the platform's
   offer (`catalogue![…]`). `spaces.catalogue::resolve` picks the newest offered version the space's pin allows, so a
   space can stay on `email.backfill` 1.x while another moves to 2.x. Carry at most two majors, and
   the older one only while a space pins it (`capabilities_upgrade_plan` reports when it can go).
4. **The CLI checks before it runs.** `pigeon data import` asks the space which `email.backfill`
   version it pins and refuses to run a carried version outside that range. A Mac's import then
   behaves exactly as the Worker's would for that space.

## Moving one in

Each move is code here first, built in the phases of [plan.md](plan.md) without a release; the
host side follows at the stand-up. The checklist lives in `docs/moving.md`:

1. **Here:** `cargo xtask new email/providers/protonmail` makes the folder, `Cargo.toml`,
   `CHANGELOG.toml` and fixture skeleton. Bring the code in with its history (`git subtree split`
   on its old directory) when it comes as a whole crate; copy it when it's part of a bigger one.
   Strip anything impure back to the host. Turn its smoke tests into fixtures.
2. **Host, at the stand-up:** release it at 1.0, then replace the old code with the tagged dependency, keep only the executors, add it
   to the host's `catalogue![]` offer, and land as usual (through the Lander for the platform, a PR for the CLI).

### Order

The order of work is in [plan.md](plan.md): ten build phases, then one stand-up that wires the
hosts, migrates and tests.

## Ownership and CI

- **`CODEOWNERS` by domain**: `capabilities/email/**`, `capabilities/web/**` and so on, so a
  person can own a domain. The `kit` is owned by the platform's owner.
- **`docs/domains/<domain>.md`**: what belongs in the domain, its crates and its layer map,
  generated by `xtask graph` and checked in CI.
- **CI runs only what a change affects**: `xtask affected` maps changed paths to crates and their
  dependents. On those, it runs fmt, clippy (with the purity lints), `cargo deny`, both targets,
  tests and fixtures, and (for version changes) the previous tag's fixtures and
  `cargo semver-checks`. The layer graph, the names and the privacy scan of added lines run on
  every PR.

## Open questions for the person

1. **Licence**: GPL-3.0-or-later like the platform, or MPL-2.0 / Apache-2.0 so others can embed
   the crates? **Decided: MIT**, so anyone can embed the crates.
2. **Tags or a registry**: git tags now; a private sparse Cargo registry served from R2 later
   would allow `version = "^1"` requirements.
3. **Which host leads `email.backfill`**: this plan switches the CLI first and the Data Worker
   second. Or should the Worker lead, since it holds the running backfills and their checkpoints?
   **Decided (P9): the Data Worker leads, the CLI follows.** The Worker holds the running
   backfills, their checkpoints and their manifest parts, so it switches first and no live run
   is left on the old code: its run record resumes as `email.backfill`'s schema 1
   (`{"from": "platform", "job", "run"}`), migrated into per-mailbox cursors with its counts and
   its next manifest part, its sealed password never read (the host passes the secret). The
   CLI has only its `cursors` table, which migrates the same way whenever it switches
   (`{"from": "cli", …}`), and then checks the space's pin before it runs ("Pinning and
   consuming", 4). Both migrations are in the crate, so the order is a choice of risk, not a
   constraint.
4. **Space-pinned import logic**: should `email.backfill` and `buckets.import` be pinned per space
   (as above), or follow whatever the platform carries, as most components do today?
   **Decided (P9): pinned per space, both.** They are the machines whose runs outlive a
   deploy, so the space's pin says which carried version a run may resume on:
   `decide_resume` honours it (a platform run stays on `^0.1` beside a later major that no
   longer reads its schema, rather than being stranded), and the CLI refuses a version
   outside it, so a Mac's import and the Worker's behave the same for one space. A space
   starts on the major the host carries at the stand-up; moving the pin takes the passkey, as
   any pin.
5. **Approval**: should a major build-pin bump in the platform wait for your passkey?
6. **`buckets`** (decided): the earlier draft said `storage/` to keep connector names, but
   those are `data.read.*`, so no name fitted unchanged. `buckets/` says what it is.
7. **`spaces`** (decided): the word throughout. DigitalOcean's Spaces stay under
   `buckets/providers/digitalocean` and are called that only there.
8. **The record's migration**: making `capabilities` generic changes every record's digest once.
   Should that one-time migration wait for your passkey per space, or once for all?
   **Decided (P2): once for all.** `spaces.migrate` proposes one bundle with a subject per
   space (`<space>:spaces.migrate`), each bound to the digest of its record as stored; one
   passkey approves it. A record that does not read is left as it is and listed; approvals
   pending on an old digest go stale and are proposed again.
9. **Federation's direction**: keep "home to linked only" as the default policy rule, or allow
   linked spaces to share with each other once both sides grant?
   **Decided (P2): home to linked stays the default.** `spaces.federation::Rules { direction }`
   defaults to `home_to_linked`, so the new decision agrees with today's side by side; a policy
   may set `any` to let linked spaces call each other. Both sides' grants and an exact role on
   both are needed either way.
10. **Federation across platforms**: wanted at all, and if so, which platforms are trusted, and
    who approves that trust (a passkey on each side)?
    **Built in P8, pure and off; whether to turn it on stays open until the stand-up.** If
    on: the home space's `[[trust]]` names each trusted platform (its home space, issuer and
    ES256 keys); adding, changing or removing one is `spaces.trust`, a trust write (never
    delegable) approved by both platforms' owners (`owner:home-a`,
    `owner:home-b@platform-b.example.test`). Calls carry a five-minute assertion signed by the
    source platform, exchanged at the destination (RFC 8693, `identity.oauth::exchange`) for a
    five-minute token narrowed to the tools shared; `spaces.federation::Rules {
    across_platforms }` is false by default. Leases across platforms stay refused.
11. **The template's name** (decided): `site`. Each `site.toml` names `site@1`; `convert`
    moves blog, branding, fly, landing and timeline sites onto it.
12. **Who proposes changes** now the console cannot: the CLI and MCP (agents included) as
    here, or also the iOS app? Every proposal still ends as a card approved in the console.
    **Decided (P4): the CLI and MCP, agents included.** `web.console::cli` generates the
    commands from each declaration's writes; each panel shows the command that proposes there.
    The iOS app answers cards (a passkey on the card's digest) but does not propose.
13. **Secret input**: one passkey per secret (as here), or one passkey for a batch of secrets
    entered together while setting up a capability?
    **Decided (P4): one passkey per secret.** Each slot's challenge binds its space, capability,
    slot and the value's SHA-256 (`identity.passkeys::write_digest`), so an assertion seals
    exactly one value.
14. **Approver sets** (decided): an approver set is a list of parties, each the owner of a
    space or that owner's delegate (`owner:home-a`, `delegate:home-a`); an owner fills their
    own delegate's slot, and one approver fills one slot. A write declares its approvers
    (`person`, `person+delegate`, `both-spaces`, the peer read from the change's `peer`), and a
    policy rule's `need` is unioned with it. In code only the writes that declare more need
    more than one approver: federation and leases (both spaces) and `ci/` and policy landings
    (person and delegate). Anything else, such as retiring a space or a major pin bump, takes
    a policy rule with `need = "person+delegate"`, with no code change. The executor checks
    the policy again at run time, so a stricter policy refuses an approval it no longer covers.
15. **Basis strictness** (decided): strict on what is recorded. The executor refuses
    (`approval.stale`) when anything a subject's basis observed has changed, or can no longer
    be observed; it ignores what the basis does not name. So strictness is narrowed by what
    the proposer records: a write observes only what its change depends on (the object's
    version, not the whole space), and unrelated changes do not void it. A change of a
    write's change schema expires the approval (`approval.expired`), whatever the basis.
16. **Abandoned runs**: is 30 days the right default `max_idle` for an import's snapshot before
    it waits for you to restart or abandon it?
    **Decided (P7): 30 days.** `buckets.import` declares `max_idle_ms` of 30 days; past it,
    `decide_resume` answers `Idle` and the run waits for the person. A stopped run's own
    checkpoint survives the wait, so restarting it continues after its last finished key.
    **Confirmed (P9) for `email.backfill`: 30 days too.** It declares the same `max_idle_ms`;
    past it the run waits for the person. Its checkpoint keeps each mailbox's UIDVALIDITY and
    last UID (or the export's cursor), so a restart continues after the last finished message;
    a mailbox whose UIDVALIDITY changed during the wait is read again from its start, with a
    notice, and the space keeps one copy of each message by its SHA-256.
17. **The console's default mount**: a subdomain (as here) or a path?
    **Decided (P4): a subdomain** (`console.<zone>`), its own origin with a `__Host-` cookie
    and the console's CSP. A path mount is an option, refused on a host whose sites run scripts
    (`console.shared_origin_scripts`).
18. **Passkeys per console domain** (as here), or Related Origin Requests where a person has few
    domains?
    **Decided (P4): per console domain.** The relying party is the console's registrable zone;
    `identity.passkeys` checks origins exactly and refuses a lent subdomain. Related Origin
    Requests can come later without changing a credential.
19. **Lent names and their traffic**: the lender's Worker sees what it forwards. Acceptable for
    federated spaces you trust, or should leases wait for a path that ends TLS at the borrower
    (Cloudflare for SaaS custom hostnames)?
    **Decided (P5): forward through the lender's Worker, said in words.** TLS ends at the
    lender's zone; the lease card tells both owners so, and both approve that card. The Worker
    forwards to the borrower's protected origin only GET and HEAD, posts to `/_pigeon/`, and
    writes to the console's API when the lease is `for` the console; anything else, and an
    unknown or expired name, answers as a name never given. It drops the lender's zone-wide
    cookies from requests and any `Set-Cookie` with a `Domain` from answers. Ending TLS at the
    borrower (custom hostnames) can come later as a lease term, not a blocker.
20. **Words**: two words of three to five letters (as here), or allow a third word from the
    start for more names?
    **Decided (P5): two words; a third only when a zone is crowded.** `first-second` of three
    to five letters (211 × 171 words, about 36,000 names per zone, at most 11 letters); a zone
    with half of those taken, or 64 clashing draws, gets `first-first-second`. Names never
    shorten or change once given.
21. **A second zone's default** (decided): 404 until a route says otherwise. `web.routes`
    notes each unrouted zone (`web.routes.zone_unrouted`); a redirect is one route away.
22. **Who a private path admits** (decided): `members`, `visitor:<id>` and `group:<name>`.
    People of federated spaces are invited as visitors; `space:<name>` is refused.
23. **`Expose` under delegation**: allowed when a grant names it (as here), or never delegable?
    **Decided (P6): only where a grant names it.** `Expose` is the one bar of the fixed floor
    a grant can lift, by `expose = true` on an `[[delegation.allow]]`; the delegate's approver
    carries what it lifted, and the executor checks it again when it runs. A trust change
    (`share`, `accept`, leases) stays with the people whatever a grant says.
24. **The default hold**: none (run and notify) or a short window such as 15 minutes?
    **Decided (P6): 15 minutes.** A grant may set 1 minute to 1 day, never none, so every
    delegated decision can be stopped; the console shows "runs in N min", and a waiting
    machine is answered once the hold has passed and everything is checked again.
25. **Revoking**: a passkey (as here), or also a signed-in session alone, to stop things quickly
    from a phone?
    **Decided (P6): a signed-in session is enough** to revoke a grant or stop a held
    approval, since both only narrow (`Via::Session`, kept on the record); approving, and
    making, renewing or widening a grant, always take the passkey.

## Log

- 2026-12-03: first design (flat `capabilities/<name>`).
- 2026-12-03: restructured by area, domain and role at the person's ask (`data/email/providers/
  protonmail`, `data/email/providers/imap`, `data/email/backfill`, `data/bucket/import`). Added the
  layer rule, names derived from the path, and the `Machine` shape. The machine shape came from
  finding the IMAP import written three times (Data Worker, Python client, `pigeon-cli`).
- 2026-12-03: areas dropped at the person's ask: domains side by side, the same role folders in
  each (`core`, `providers`, jobs, `templates`), names derived from the path with no overrides.
- 2026-12-03: the bucket domain is `buckets`, not `storage` (the connectors are `data.read.*`).
  `timeline` and `fly` sit under `web/templates`. Added [mapping.md](mapping.md).
- 2026-12-03: the catalogue is no longer a domain. Its types and the settings engine go to `kit`
  (`declare`, `options`), each capability carries its own declaration, each host its offer
  (`catalogue![]`, replacing `carried!`), and the space its selection, resolved by
  `spaces.catalogue`. Described `spaces.plan`, `spaces.retire` and `spaces.tenancy`.
- 2026-12-03: federation becomes a tenet, not a capability: every call has an `Address`
  (`kit::address`), tools declare whether they are shareable (`ToolSpec`), grants are the
  record's `share` and `accept`, `spaces.federation` decides, `spaces.catalogue` gives one view
  across spaces, `approvals.audit` records every call, and transport is the host's executor.
- 2026-12-03: one template, `site`, with a library of blocks (`web.blocks`). `blog`,
  `branding`, `fly`, `landing` and `timeline` do not move; their repositories describe their
  pages with blocks, and each old template retires from the platform once no space pins it.
- 2026-12-04: the console is built by `site`'s `console` variant from each capability's own
  `console.toml` (panels of data blocks bound to its read tools, and secret slots). It is
  read-only but for secret input and approvals; changes are proposed from the CLI or MCP.
- 2026-12-04: approvals unified: one `Subject` (an addressed, typed change with the basis it
  was proposed on), declared writes (destructive, sensitive, summary, delegable, approvers), one
  versioned digest over meaning, policy by attributes, approver sets, one executor, general
  delegation, and `Effect::Approve` for machines.
- 2026-12-04: foundations in `kit`: `wire` (the contract between Workers, as declarations;
  `pigeon-contract` mapped), `env` (time and randomness as inputs), `machine::Snapshot` (resuming
  across versions), `problem` (one shape for every refusal, with stable codes).
- 2026-12-04: the console is a capability each space turns on, served by the space's Worker on
  its own zone (a subdomain or a path), an OAuth client of the platform with a passkey per
  domain; off, the CLI is the entry point. A console shows every space you reach. Names: a space
  lends first-level subdomains with generated two-word names (`spaces.names`), by two-party
  lease, served through a wildcard route to the borrower's protected origin.
- 2026-12-04: zones and routes: a space owns several zones, one marked primary, and one table
  (`web.routes`) says what answers at each host and path (a site, a redirect, the console, a lent
  name) and who may enter (`[[access]]`, passkey and invited visitors). Sites set their own
  permalinks; private pages stay out of every public file.
- 2026-12-04: delegation: writes declare their effects, a fixed floor keeps destructive and
  sensitive actions with the person, and an optional passkey-approved grant lets named agents
  approve the rest within limits, with a hold, undo and instant revoke. `spaces` decided. The
  order of work moved to [plan.md](plan.md): build in phases, stand up at the end.
- 2026-12-05: the runtime. A space's host (its Worker and command line) moves here as
  `runtime/`, a workspace of its own above the pure crates; a space's repository keeps only its
  record, its host settings and its content. One Worker bundle per runtime release, the record
  and settings passed as data. Phases H0 to H7 in plan.md.
