# pigeon-capabilities: pure capabilities, grouped by area, packaged and pinned

Status: **designed** (2026-12-03). Nothing moved yet.

This repository holds Pigeon's **pure capabilities**: code that parses, checks, renders, plans
and decides, but never reads or writes anything itself. Each one is a crate with **its own
version, changelog and release tag**, grouped into **areas** the way the console groups them
(Site, Data, Code, Platform). The platform (`pigeon-security/pigeon`), `pigeon-cli` and any other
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
| F7 | Big mixed crates: `pigeon-ingest` (17k lines) holds the bucket engine, mail backfill, Backblaze and Scaleway specifics, the data store and the wire protocol together. | One concern per crate, placed by area and layer. |
| F8 | The public mirror needs a deny-list scan. | Public from day one: placeholders only, scanned by CI. |

## Areas and layers

The tree is **area / domain / role**. Areas are the console's: **data**, **site**, **code**,
**platform**. Within a domain, a crate has one of five roles, and dependencies only point down
this list:

| Layer | Role | Examples |
|---|---|---|
| 0 | `kit`: the contract (versions, the `Pure` and `Machine` traits, effects, fixtures) | `kit/` |
| 1 | **model**: data types and formats | `email/message` (MIME), `data/store` (content addressing) |
| 2 | **protocol**: a sans-I/O client of a wire protocol | `email/providers/imap`, `bucket/providers/s3` |
| 3 | **provider**: one service's settings and quirks, over a protocol | `email/providers/protonmail`, `bucket/providers/backblaze` |
| 4 | **pipeline**: a whole job as a machine (import, publish, plan) | `email/import`, `bucket/import` |

Protocols and providers sit together under `providers/` because a reader looks for "how pigeon
talks to X" in one place. `xtask graph` still knows which is which (from
`[package.metadata.pigeon] layer`) and enforces the direction.

### The tree

```
pigeon-capabilities/
  kit/                                pigeon-kit                 Version, Requirement, Component, pins;
                                                                 Pure, Machine, Effect; fixture runner
  kit/testing/                        pigeon-kit-testing         a fake host that runs machines on fixtures

  capabilities/
    data/
      store/                          pigeon-data-store          content addresses (SHA-256, BLAKE3), index
                                                                 entries, dedupe decisions, manifests, receipts
      wire/                           pigeon-data-wire           upload frames: staged mail import, multipart
      archive/                        pigeon-data-archive        ZIP opening plans, nested archives, transform links
      email/
        message/                      pigeon-email               MIME model and parsing, Source
        providers/
          imap/                       pigeon-email-imap          sans-I/O IMAP4rev1; presets: gmail, fastmail,
                                                                 icloud, generic (presets/*.toml)
          protonmail/                 pigeon-email-protonmail    Bridge (IMAP preset, cert pin policy, label
                                                                 and folder mapping); Proton export (.eml tree
                                                                 → manifest)
          jmap/                       (later)                    Fastmail over JMAP
          gmail-api/                  (later)                    Gmail's REST API
        import/                       pigeon-email-import        the import machine: folders, UIDVALIDITY,
                                                                 UID windows, checkpoints, retries, receipt
      bucket/
        providers/
          s3/                         pigeon-bucket-s3           sans-I/O S3: SigV4, ListObjectsV2, ranges
          backblaze/                  pigeon-bucket-backblaze    B2 settings and quirks (over s3)
          scaleway/                   pigeon-bucket-scaleway
          digitalocean/               pigeon-bucket-digitalocean
        import/                       pigeon-bucket-import       the import machine: listing, decide, shards,
                                                                 estimate, checkpoints, receipt
    site/
      timeline/                       pigeon-timeline            the timeline renderer
      templates/
        blog/                         pigeon-blog
        branding/                     pigeon-branding
        landing/                      pigeon-landing
    code/
      git/                            pigeon-git                 pack, objects, merge3, rebase, patch, history
      privacy/                        pigeon-privacy             the public-mirror scanner
      policy/                         pigeon-policy              the policy file and its rules
    platform/
      oauth/                          pigeon-oauth               PKCE, metadata, redirect rules (server and client)
      approvals/                      pigeon-approvals           approval and grant rules

  xtask/                              cargo xtask: check | graph | affected | new | release
  docs/   design.md  moving.md  areas/<area>.md
  .github/workflows/   ci.yml  release.yml
  deny.toml  clippy.toml  CODEOWNERS
```

`gmail`, `fastmail` and `icloud` are **presets** inside `email/providers/imap` (host, port, TLS,
login hints, special-use mapping, Gmail's `[Gmail]/All Mail`), not crates. A preset is data
plus a small `Quirks` impl. A service gets its own crate only when it has its own protocol
(Gmail's API, JMAP) or real logic of its own (Proton: Bridge pinning and the export format).

### Names, from the path

The path decides every name, so there is nothing to keep in step:

| Path | Crate | Component (what spaces pin) | Tag |
|---|---|---|---|
| `capabilities/data/email/providers/protonmail` | `pigeon-email-protonmail` | `email.protonmail` | `email.protonmail-v1.0.0` |
| `capabilities/data/email/providers/imap` | `pigeon-email-imap` | `email.imap` | `email.imap-v1.0.0` |
| `capabilities/data/email/import` | `pigeon-email-import` | `email.import` | `email.import-v1.0.0` |
| `capabilities/data/email/message` | `pigeon-email` | `email` | `email-v1.0.0` |
| `capabilities/data/bucket/import` | `pigeon-bucket-import` | `bucket.import` | `bucket.import-v1.0.0` |
| `capabilities/site/templates/blog` | `pigeon-blog` | `blog` | `blog-v2.0.3` |

- The rule: drop the area, `providers/` and `templates/`. Join what's left with `-` for the
  crate (prefixed `pigeon-`) and with `.` for the component. A domain's `message`, `model` or
  `core` crate takes the domain's bare name.
- Component names follow `versioning.md`'s `owner.part` convention. A component the platform
  already declares under another name keeps it with `component = "storage.backblaze"` in its
  metadata. `xtask check` refuses duplicates and anything else that departs from the rule.
- Moving a crate to a new folder changes nothing a consumer sees, as long as its names stay.

## Two shapes of capability

Some capabilities answer a question; others run a job. `pigeon-kit` has one trait for each.

### `Pure`: a function

Given arguments, it gives an answer. Templates, parsers, checks and planners have this shape.
The platform hosts each tool as an MCP tool; Rust callers use the crate's typed API directly.

```rust
pub trait Pure {
    fn component() -> Component;           // from Cargo.toml and CHANGELOG.toml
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
    fn component() -> Component;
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
    Upload(data_wire::Frame),         // a 1 MiB staged frame, already built and hashed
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
 │ pigeon-cli  │◄─────►│    ├─ data.wire (frames)                           │
 │ Data Worker │effects│    └─ data.store (dedupe, receipt)                 │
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

## Purity, enforced

`xtask check` runs these, and so does CI:

1. **Banned crates** (`deny.toml`): `worker`, `wasm-bindgen`, `js-sys`, `web-sys`, `tokio`,
   `async-std`, `futures-io`, `reqwest`, `ureq`, `hyper`, `rustls`, `getrandom`, `rand`. Sources:
   crates.io and this repository only.
2. **Banned std items** (`clippy.toml`): `std::fs`, `std::net`, `std::env`, `std::process`,
   `std::thread`, `SystemTime`, `Instant`. Time and ids are inputs (`now_ms`, `run_id`).
3. **Both targets build**, with no features: native and `wasm32-unknown-unknown`.
4. `#![forbid(unsafe_code)]` everywhere.
5. **The layer rule**: a crate depends only on `kit` and on crates in lower layers. Across
   domains, only layers 0–2 may be shared (`email.import` may use `data.wire` and `data.store`;
   `email.protonmail` may not use `bucket.s3`). Across areas, only `kit` and the `data/store`
   family. `xtask graph` draws the graph and fails on a breach or a cycle.

## Versions, changelogs and releases

- **`CHANGELOG.toml`** beside each `Cargo.toml` is `versioning.md`'s `Entry` list as data. The top
  entry equals the crate's version; a breaking entry has a migration and moves MAJOR (MINOR below
  1.0). `pigeon-kit` checks this in each crate's tests.
- **Fixtures are the compatibility promise.** For a crate whose version changed, CI runs the
  **previous tag's fixtures** and `cargo semver-checks` against the new code. Any failure
  requires a major bump with a breaking entry.
- **Dependents follow.** When a crate's major moves, `xtask affected` lists the crates that
  depend on it. Each is re-released, or keeps the old major on purpose (Cargo allows both).
- **Releasing**: `cargo xtask release data/email/providers/protonmail` (or its component name)
  checks all of the above, tags `email.protonmail-v1.2.0`, and pushes the tag. `release.yml`
  repeats the checks on the tag and publishes a GitHub Release with the changelog entry.

## Pinning and consuming

1. **Build pin: which versions a host carries.**
   `pigeon-email-import = { git = "https://github.com/pigeon-fly/pigeon-capabilities", tag = "email.import-v1.0.0" }`.
   `Cargo.lock` records the commit. Bumping is a one-line PR that shows the changelog in between.
2. **Space pin: which carried version a space runs.** Unchanged from `versioning.md`:
   `Instance.pins` such as `{"email.import": "^1", "blog": "^2"}`, set only with the person's
   passkey.
3. **Carrying two majors**: two renamed dependencies on two tags, registered in the platform's
   `carried![…]` table. Dispatch picks the newest carried version the space's pin allows, so a
   space can stay on `email.import` 1.x while another moves to 2.x. Carry at most two majors, and
   the older one only while a space pins it (`capabilities_upgrade_plan` reports when it can go).
4. **The CLI checks before it runs.** `pigeon data import` asks the space which `email.import`
   version it pins and refuses to run a carried version outside that range. A Mac's import then
   behaves exactly as the Worker's would for that space.

## Moving one in

Each move is one PR here (with a first release) and one in the host repository. The checklist
lives in `docs/moving.md`:

1. **Here:** `cargo xtask new data/email/providers/protonmail` makes the folder, `Cargo.toml`,
   `CHANGELOG.toml` and fixture skeleton. Bring the code in with its history (`git subtree split`
   on its old directory) when it comes as a whole crate; copy it when it's part of a bigger one.
   Strip anything impure back to the host. Turn its smoke tests into fixtures. Release.
2. **Host:** replace the old code with the tagged dependency, keep only the executors, register
   it in `carried!`, and land as usual (through the Lander for the platform, a PR for the CLI).

### Order

The first moves come from `pigeon-cli`. The code is fresh and already split, and they prove the
machine shape on a native host before the Worker switches over.

| # | Path | From | Notes |
|---|---|---|---|
| 0 | `kit`, `kit/testing` | `pigeon_core::versions` (582 lines) | The contract. The platform re-exports `versions`, so its 101 references keep working. |
| 1 | `data/email/message` | the platform's `src/email` | Already pure. The CLI's monorepo pin becomes a tag. |
| 2 | `data/email/providers/imap` | `pigeon-cli`'s `mail-sync::proto`, plus the platform's `mail_backfill::imap` | Merge the two parsers; add presets (gmail, fastmail, icloud, generic). |
| 3 | `data/wire`, `data/store` (the receipt part) | the CLI's `wire.rs`; the platform's `audit`, `protocol` | Frames and receipts both hosts share. |
| 4 | `data/email/providers/protonmail` | the CLI's Bridge setup; `mail-export-manifest.py`; the Worker's export manifest | Bridge preset and pin policy; the export method (design phase 6 of `pigeon-cli`). |
| 5 | `data/email/import` | the CLI's run engine, recast as a machine | The CLI switches first, then the Data Worker's backfill, then the Python client retires. |
| 6 | `site/timeline`, `site/templates/blog` | `src/timeline`, `src/blog` | First case of two majors: `blog-v1.x` and `blog-v2.x` replace `TEMPLATES`. |
| 7 | `site/templates/{branding,landing}` | the platform | The same pattern. |
| 8 | `data/bucket/providers/*`, `data/bucket/import`, `data/archive` | `pigeon-ingest` | Split as it moves: S3 signing and listing, provider quirks, the engine as a machine. |
| 9 | `code/*`, `platform/*` | pure modules of `pigeon-core` | One at a time, when a second host wants one (`platform/oauth` first: the CLI uses it). |

## Ownership and CI

- **`CODEOWNERS` by area**: `capabilities/data/**`, `site/**` and so on, so a person can own an
  area. The `kit` is owned by the platform's owner.
- **`docs/areas/<area>.md`**: what belongs in the area, its crates and its layer map, generated
  by `xtask graph` and checked in CI.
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
4. **Space-pinned import logic**: should `email.import` and `bucket.import` be pinned per space
   (as above), or follow whatever the platform carries, as most components do today?
5. **Approval**: should a major build-pin bump in the platform wait for your passkey?

## Log

- 2026-12-03: first design (flat `capabilities/<name>`).
- 2026-12-03: restructured by area, domain and role at the person's ask (`data/email/providers/
  protonmail`, `data/email/providers/imap`, `data/email/import`, `data/bucket/import`). Added the
  layer rule, names derived from the path, and the `Machine` shape. The machine shape came from
  finding the IMAP import written three times (Data Worker, Python client, `pigeon-cli`).
