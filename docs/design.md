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
| `<job>/` (`import/`, `export/`, `publish/`, `sync/`) | a whole job, as a machine | 4 | `<domain>.<job>` (`email.import`) |
| `templates/<name>/` | something a person picks and pins by name | 3 | `<name>` (`blog`) |
| `<part>/` (any other name) | a library part of the domain | 2 | `<domain>.<part>` (`git.merge`) |

`kit/` is layer 0. Dependencies only point to a lower layer. Across domains, a crate may use
another domain's `core/` and its layer-2 parts (`email/import` uses `content` and `transfer`),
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
│   │   ├── declare.rs                  Declaration, ToolSpec (read/write/approve, shareable), Depends, Placement, catalogue![]
│   │   ├── options.rs                  OptionSpec, Kind, Default, validate() (from console/options.rs: the engine, not the entries)
│   │   ├── pins.rs                     pin_status, upgrade steps
│   │   ├── pure.rs                     trait Pure, Tool, Error
│   │   ├── machine.rs                  trait Machine, Step, Snapshot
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
│   │   └── import/                     pigeon-email-import        email.import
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
│   │   ├── redirects/                  pigeon-web-redirects       web.redirects
│   │   └── templates/
│   │       ├── blog/                   pigeon-blog                blog
│   │       ├── timeline/               pigeon-timeline            timeline
│   │       ├── branding/               pigeon-branding            branding
│   │       ├── fly/                    pigeon-fly-template        fly   (split from pigeon-branding)
│   │       └── landing/                pigeon-landing             landing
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
│   │   ├── plan/                       pigeon-spaces-plan         spaces.plan (set up and keep in step)
│   │   ├── retire/                     pigeon-spaces-retire       spaces.retire (shut down, with a journal)
│   │   └── tenancy/                    pigeon-spaces-tenancy      spaces.tenancy (shared accounts, adoption, moves)
│   │
│   ├── identity/
│   │   ├── oauth/                      pigeon-identity-oauth      identity.oauth (PKCE, metadata, redirect rules)
│   │   └── passkeys/                   pigeon-identity-passkeys   identity.passkeys (WebAuthn verification)
│   │
│   ├── approvals/
│   │   ├── core/                       pigeon-approvals           approvals (who may approve what)
│   │   ├── grants/                     pigeon-approvals-grants    approvals.grants
│   │   └── audit/                      pigeon-approvals-audit     approvals.audit (what every call records, and what it never does)
│   │
│   ├── policy/
│   │   ├── core/                       pigeon-policy              policy (the policy file and its rules)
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
| `email/import` | `pigeon-email-import` | `email.import` | `email.import-v1.0.0` |
| `buckets/providers/backblaze` | `pigeon-buckets-backblaze` | `buckets.backblaze` | `buckets.backblaze-v1.0.0` |
| `buckets/import` | `pigeon-buckets-import` | `buckets.import` | `buckets.import-v1.0.0` |
| `web/templates/blog` | `pigeon-blog` | `blog` | `blog-v2.0.3` |

- **Rule**: `core` takes the domain's bare name; `providers/` drops out; `templates/<name>` takes
  the bare name, because templates are already named on their own (`blog@2`); anything else is
  `<domain>.<folder>`. The crate is `pigeon-` plus the same parts joined with `-`.
- **One rename**: the platform declares its bucket connectors as `data.read.backblaze`,
  `data.read.scaleway` and `data.read.digitalocean`. They become `buckets.<provider>`, with a
  changelog entry in the platform. `blog` and the other templates keep their names. See
  [mapping.md](mapping.md) for every component.
- **Crates keep their platform names** (`pigeon-email`, `pigeon-blog`, `pigeon-branding`,
  `pigeon-landing`, `pigeon-timeline`). The `fly` template, inside `pigeon-branding` today, gets
  its own crate, `pigeon-fly-template`.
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
    fn call(tool: &str, args: &Value) -> Result<Value, Error>;   // deterministic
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
    fn step(&mut self, outcome: Option<Self::Outcome>) -> Step<Self::Effect, Self::Receipt>;
    fn snapshot(&self) -> Snapshot;                       // a checkpoint the host saves
    fn resume(snapshot: Snapshot) -> Result<Self, Error>; // and restores
}
pub enum Step<E, R> { Do(Vec<E>), Wait, Done(R) }
```

`email.import`'s effects, for example:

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
   host                │  email.import (machine)                            │
 ┌─────────────┐ steps │    ├─ email.protonmail / email.imap (requests)     │
 │ pigeon-cli  │◄─────►│    ├─ transfer (frames, signing)                   │
 │ Data Worker │effects│    └─ content (dedupe, manifest, receipt)          │
 │ (WASM)      │       │                                                    │
 └─────┬───────┘       └────────────────────────────────────────────────────┘
       │ executes: TCP/TLS socket, HTTPS POST, SQLite or Durable Object storage, timers
       ▼
  Bridge / Gmail / iCloud / Fastmail ─────────► the space's Data Worker
```

- **One import, every host.** The CLI runs `email.import` over a local socket and SQLite; the
  Data Worker runs **the same version** over `connect()` and its storage. The Python client
  retires. A fix lands once, and a space pins which import logic its imports run.
- **Fixtures are transcripts.** A machine's fixture is a list of outcomes and the effects
  expected after each. `pigeon-kit-testing` replays them, so retries, UIDVALIDITY resets and
  Ctrl-C are tested without a network, the same way on every host.
- **Hosts stay thin**: a loop of `step` → execute effects → `step(outcome)`. The executors (TLS
  socket, HTTP, storage) are a host's own code and stay in the host's repository.

## Declarations, the catalogue and spaces

The platform keeps its catalogue by hand: `catalogue.rs` (910 lines) lists every capability's
name, summary, components, dependencies and placements, and `console/options.rs` (1.4k) lists
every setting. Both sit apart from the code they describe, so they drift, and a new capability
means editing them. The space's record (`instances/record.rs`) then has to know each capability's
settings by name: `CapabilitySettings` has fields for Backblaze, Scaleway and DigitalOcean.

The catalogue does three jobs. Each goes to the part that knows the answer:

| Job | Question | Owner |
|---|---|---|
| **Declaration** | What is `email.import`? Which settings, with which values, does it take? | the capability, in the shape `kit` defines |
| **Offer** | What does this host carry, at which versions, and where may each run? | the host (the platform, the CLI) |
| **Selection** | What does *this* space turn on, pinned how, placed where, with which values? | the space |

### Declaration: in each capability, typed by `kit`

```rust
// capabilities/email/import/src/declare.rs
pub const DECLARATION: Declaration = Declaration {
    name: "email.import",                    // checked against the path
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

`kit` gives every crate the same checks: `options::validate(&DECLARATION, &values)`, which the
console and the CLI both run before saving, and `declare::check`, which `xtask check` runs (the
name matches the path, the version matches `Cargo.toml` and `CHANGELOG.toml`, every dependency
names a real crate). Long help text can sit in a `declare.toml` beside the crate, so a typo fix
is not a code change.

### Offer: one macro call in each host

```rust
// in the platform
pub static OFFER: Offer = catalogue![
    blog_v1 => Placement::Inline,
    blog_v2 => Placement::Inline,
    email_import => Placement::OwnWorker | Placement::Inline,
    …
];
```

The host lists the crates it links and where each may run (home only, inline, its own Worker).
It cannot list a capability it does not carry, or miss one it does. Two majors of `blog` are two
entries, so the offer replaces the `carried!` table. The CLI's offer is short: `email.import`
and its providers. `xtask catalogue` writes `catalogue.json` for the whole repository, for docs.
Platform settings become the platform's own declaration, checked by the same `options` engine.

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

Both halves are still needed, and each is approved on its own space. Direction is which space
shares and which accepts. "Home to linked only" becomes a `policy` rule, not code.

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

`email.import` on a Mac can write into any space the connection reaches, and the same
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
  same one-time migration as generic `capabilities` (Order, step 11).
- **Across platforms is new work**: trust between platforms, their identities, revocation over a
  network. The design leaves room for it; it comes last, after the same-platform path runs on the
  pure decision.

## Purity, enforced

`xtask check` runs these, and so does CI:

1. **Banned crates** (`deny.toml`): `worker`, `wasm-bindgen`, `js-sys`, `web-sys`, `tokio`,
   `async-std`, `futures-io`, `reqwest`, `ureq`, `hyper`, `rustls`, `getrandom`, `rand`. Sources:
   crates.io and this repository only.
2. **Banned std items** (`clippy.toml`): `std::fs`, `std::net`, `std::env`, `std::process`,
   `std::thread`, `SystemTime`, `Instant`. Time and ids are inputs (`now_ms`, `run_id`).
3. **Both targets build**, with no features: native and `wasm32-unknown-unknown`.
4. `#![forbid(unsafe_code)]` everywhere.
5. **The layer rule**: a crate depends only on `kit` and on crates in lower layers; across
   domains, only on another domain's `core` and layer-2 parts (`email.import` may use `content`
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
   `pigeon-email-import = { git = "https://github.com/pigeon-fly/pigeon-capabilities", tag = "email.import-v1.0.0" }`.
   `Cargo.lock` records the commit. Bumping is a one-line PR that shows the changelog in between.
2. **Space pin: which carried version a space runs.** Set only with the person's passkey. Today
   it is `Instance.pins` (`{"email.import": "^1", "blog": "^2"}`); once `spaces/core` moves, each
   capability the space turns on carries its own `pin` (see "Selection: in the space").
3. **Carrying two majors**: two renamed dependencies on two tags, registered as two entries in the platform's
   offer (`catalogue![…]`). `spaces.catalogue::resolve` picks the newest offered version the space's pin allows, so a
   space can stay on `email.import` 1.x while another moves to 2.x. Carry at most two majors, and
   the older one only while a space pins it (`capabilities_upgrade_plan` reports when it can go).
4. **The CLI checks before it runs.** `pigeon data import` asks the space which `email.import`
   version it pins and refuses to run a carried version outside that range. A Mac's import then
   behaves exactly as the Worker's would for that space.

## Moving one in

Each move is one PR here (with a first release) and one in the host repository. The checklist
lives in `docs/moving.md`:

1. **Here:** `cargo xtask new email/providers/protonmail` makes the folder, `Cargo.toml`,
   `CHANGELOG.toml` and fixture skeleton. Bring the code in with its history (`git subtree split`
   on its old directory) when it comes as a whole crate; copy it when it's part of a bigger one.
   Strip anything impure back to the host. Turn its smoke tests into fixtures. Release.
2. **Host:** replace the old code with the tagged dependency, keep only the executors, add it
   to the host's `catalogue![]` offer, and land as usual (through the Lander for the platform, a PR for the CLI).

### Order

The first moves come from `pigeon-cli`. The code is fresh and already split, and they prove the
machine shape on a native host before the Worker switches over.

| # | Path | From | Notes |
|---|---|---|---|
| 0 | `kit` (with `address`, `declare` and its `ToolSpec`, `options`), `kit/testing` | `pigeon_core::versions` (582 lines); the types of `catalogue.rs` and the engine of `console/options.rs` | The contract. The platform re-exports `versions`, so its 101 references keep working. Every crate moved after this is born with its declaration. |
| 1 | `email/core` | the platform's `src/email` | Already pure. The CLI's monorepo pin becomes a tag. |
| 2 | `email/providers/imap` | `pigeon-cli`'s `mail-sync::proto`, plus the platform's `mail_backfill::imap` | Merge the two parsers; add the gmail, fastmail, icloud and generic presets. |
| 3 | `transfer/core`, `transfer/signing`, `content/manifest` | the CLI's `wire.rs`; the platform's `protocol`, `audit` | Frames, signing and receipts both hosts share. |
| 4 | `email/providers/protonmail` | the CLI's Bridge setup; `mail-export-manifest.py`; the Worker's export manifest | Bridge and the export method. |
| 5 | `email/import` | the CLI's run engine, recast as a machine | The CLI switches first, then the Data Worker's backfill; the Python client retires. |
| 6 | `web/templates/{timeline,blog}` | `src/timeline`, `src/blog` | First case of two majors: `blog-v1.x` and `blog-v2.x` replace `TEMPLATES`. |
| 7 | `web/templates/{branding,fly,landing}`, `web/core` | the platform | The same pattern. |
| 8 | `buckets/*`, `content/core`, `content/archive` | `pigeon-ingest` | Split as it moves: S3 signing and listing, provider quirks, the engine as a machine. |
| 9 | `identity/oauth` | `pigeon_core::oauth` plus the CLI's client side | The CLI and the platform share one PKCE and redirect rule set. |
| 10 | `git/*`, `policy/*`, `approvals/*`, `identity/passkeys`, `models/pricing` | pure modules of `pigeon-core` | One at a time, when a second host wants one. |
| 11 | `spaces/federation`, `approvals/audit` | `federation.rs` (`permitted`, `Available::load` without I/O; `grant_problems`) | The platform keeps today's behaviour, now decided by the pure crate. Fixtures from the federation canary. |
| 12 | `spaces/core`, `spaces/catalogue` | `instances/{record,layout,tools}.rs`, `catalogue::problems` | A new major: the record's `capabilities` become generic, `pins` fold into them, and `share`/`accept` replace `federation`, in one migration. The platform's offer replaces `catalogue.rs`; `READS` becomes "read and shareable"; home → linked becomes a policy rule; `resolve` takes the caller's reach, so `federated_instances` and the patched `instance` argument go. |
| 13 | `spaces/{plan,retire,tenancy}` | `instances/{plan,data_plan,retire}.rs`, the tenancy modules (extract) | The executors (`*_apply`, `retiring.rs`, the Directory writes) stay. |
| 14 | the `platform` executor; token exchange in `identity/oauth` | new | Federation across Pigeon platforms. Last, once the same-platform path runs on the pure decision. |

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
   the crates?
2. **Tags or a registry**: git tags now; a private sparse Cargo registry served from R2 later
   would allow `version = "^1"` requirements.
3. **Which host leads `email.import`**: this plan switches the CLI first and the Data Worker
   second. Or should the Worker lead, since it holds the running backfills and their checkpoints?
4. **Space-pinned import logic**: should `email.import` and `buckets.import` be pinned per space
   (as above), or follow whatever the platform carries, as most components do today?
5. **Approval**: should a major build-pin bump in the platform wait for your passkey?
6. **`buckets`** (decided): the earlier draft said `storage/` to keep connector names, but
   those are `data.read.*`, so no name fitted unchanged. `buckets/` says what it is.
7. **`spaces` or `instances`**: `spaces` is the word the CLI and the console use, but it can be
   confused with DigitalOcean Spaces (under `buckets/providers/digitalocean`). `instances` keeps
   the platform's own word.
8. **The record's migration**: making `capabilities` generic changes every record's digest once.
   Should that one-time migration wait for your passkey per space, or once for all?
9. **Federation's direction**: keep "home to linked only" as the default policy rule, or allow
   linked spaces to share with each other once both sides grant?
10. **Federation across platforms**: wanted at all, and if so, which platforms are trusted, and
    who approves that trust (a passkey on each side)?

## Log

- 2026-12-03: first design (flat `capabilities/<name>`).
- 2026-12-03: restructured by area, domain and role at the person's ask (`data/email/providers/
  protonmail`, `data/email/providers/imap`, `data/email/import`, `data/bucket/import`). Added the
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
