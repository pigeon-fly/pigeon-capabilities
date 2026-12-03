# pigeon-capabilities: pure capabilities, packaged and pinned

Status: **designed** (2026-12-03). Nothing moved yet.

This repository holds Pigeon's **pure capabilities**. A pure capability is code that only
computes: it parses, checks, renders, plans and decides, and never reads or writes anything
itself. Each one is a crate with **its own version, changelog and release tag**. The platform
(`pigeon-security/pigeon`), `pigeon-cli` and anything else **pin** the versions they use, and
the platform can carry several majors at once. That is what lets one space use `blog` 1.x while
another uses `blog` 2.x.

Capabilities move here from the platform **one at a time**. Each move is a small change in each
repository (see "Moving one in").

## The friction this design removes

What got in the way, as seen in the platform and in building `pigeon-cli`:

| # | Friction | Here |
|---|---|---|
| F1 | Pure code sits in crates that depend on `worker`. By a quick scan, nearly 10,000 lines of `pigeon-core` never touch `worker` (`versions`, `privacy`, `merge3`, `pack`, `policy`, `approval`, `history`, `changelog`), but the crate does, so nothing native can use them. `pigeon-cli` had to rewrite PKCE and form encoding. | A crate here may not depend on `worker`, any async runtime, or anything that does I/O. CI enforces it (see "Purity, enforced"). |
| F2 | The platform's workspace builds for `wasm32-unknown-unknown` by default, so native tools and tests need `--target` everywhere. The CLI had to live in its own repository. | No default target. CI builds every crate both natively and for `wasm32-unknown-unknown`. |
| F3 | Every crate shares the workspace version (`0.1.0`), while the real versions are declared at run time (`Component`, `versioning.md`). Carrying two majors means hand-kept lists inside one crate (`TEMPLATES`, `TEMPLATE_V1` in `pigeon-blog`). | **Crate version = component version.** Each crate has its own `version`, its changelog beside it, and a tag per release. Carrying two majors is two Cargo dependencies (see "Carrying majors side by side"). |
| F4 | To use one small crate, a consumer pins a whole monorepo commit (`pigeon-cli` pins `pigeon-email` at one platform commit). The GitHub mirror trails the source of truth, so a pin can name a commit that isn't public yet. | GitHub **is** the source of truth here. Consumers pin a **per-crate tag** (`email-v1.0.0`) that exists once it's released. |
| F5 | Tests may live only in the platform's smoke suite (60 s cap, a policy rule), so pure code is tested far from where it lives. | Every crate has its own unit tests and **fixtures** (input → expected output). The fixtures double as the compatibility check between versions. |
| F6 | Version rules (changelog order, breaking means a major bump and a migration) are checked by a smoke test and at run time, after the fact. | Checked at **release**: a tag whose crate breaks the previous release's fixtures or public API without a breaking changelog entry and a major bump fails CI. |
| F7 | Big mixed crates: `pigeon-ingest` (17k lines) bundles the wire protocol with the engine and provider code, so taking the protocol pulls in `zip` and `blake3`. `pigeon-capabilities` is 97k lines. | One component per crate, kept small. A crate that grows two concerns is split before it moves. |
| F8 | The public mirror needs a deny-list scan because it is generated from private records. | Public from day one: placeholders only (`home-a`, `Person B`, `example.test`), checked by CI over every added line. |

## Repository layout

```
pigeon-capabilities/
  Cargo.toml                 workspace only: members, shared dependency versions, lints
  deny.toml                  cargo-deny: banned crates (I/O, runtimes), licences, sources
  clippy.toml                disallowed types and methods (fs, net, env, clocks, randomness)
  kit/                       pigeon-kit: the contract every capability builds on
    src/version.rs           Version, Requirement (moved from pigeon_core::versions)
    src/component.rs         Component, Entry, Kind; the declaration rules
    src/pins.rs              pin_status, upgrade steps (moved from pigeon_core::versions)
    src/pure.rs              the Pure trait, Tool, Error
    src/fixtures.rs          the fixture runner every crate's tests call
  capabilities/
    email/                   pigeon-email      (component `email`)
      Cargo.toml             its own version
      CHANGELOG.toml         newest first; the top entry equals Cargo.toml's version
      src/lib.rs
      fixtures/<tool>/<case>/{input.json, output.json}
      tests/fixtures.rs      one line: pigeon_kit::fixtures::run!(pigeon_email)
    timeline/  blog/  branding/  landing/  ingest-protocol/  …   one directory per component
  xtask/                     native-only helper: cargo xtask {check, release, new, graph}
  docs/
    design.md                this file
    moving.md                the checklist for moving one capability in
  .github/workflows/
    ci.yml                   every PR: purity, both targets, tests, fixtures, semver, privacy
    release.yml              on a tag <name>-v<semver>: verify, then publish the release
```

- **Crate names stay as they are in the platform** (`pigeon-email`, `pigeon-blog`). A move then
  changes only where the platform gets the crate (`path` → `git` + `tag`), not its code.
- **Component names are the platform's** (`email`, `blog`, `timeline`), as `versioning.md`
  defines them. The crate declares its component name in `Cargo.toml`
  (`[package.metadata.pigeon] component = "blog"`), and `xtask check` keeps names unique.
- **Tags are per crate**: `<component>-v<semver>`, such as `blog-v2.0.2`. A release tags exactly
  one crate.

## The contract: `pigeon-kit`

Small, and changed rarely. It is the only crate every capability depends on.

```rust
/// A pure capability. Everything it needs comes in as arguments: there are no handles, clocks
/// or randomness inside.
pub trait Pure {
    /// The component this crate is (name, kind, version, changelog), read from Cargo.toml and
    /// CHANGELOG.toml at build time, so the code and the release can't disagree.
    fn component() -> Component;
    /// The tools it offers, with JSON Schemas for their arguments.
    fn tools() -> Vec<Tool>;
    /// Runs a tool. Deterministic: the same arguments always give the same answer.
    fn call(tool: &str, args: &serde_json::Value) -> Result<serde_json::Value, Error>;
}
```

- **First residents:** `Version`, `Requirement`, `Component`, `Entry`, `Kind`, `pin_status` and
  `upgrade` move here from `pigeon_core::versions`. They are already pure (582 lines with no
  `worker`), and both the platform (pins) and the CLI (showing upgrades) need them.
  `pigeon_core::versions` becomes a re-export, so the platform's 101 references keep working.
- **Typed APIs stay.** `Pure` is the uniform surface the platform hosts as MCP tools. Each crate
  keeps its own typed Rust API (`pigeon_blog::render(site, files)`), which callers in Rust use
  directly. `Pure::call` is a thin JSON wrapper over that API.
- **Time and randomness are inputs.** A capability that needs "now" takes `now_ms`; one that
  needs an id takes it from the caller. That is what makes fixtures exact.

## Purity, enforced

`xtask check` runs these, and so does CI:

1. **Banned dependencies** (`deny.toml`): `worker`, `wasm-bindgen`, `js-sys`, `web-sys`, `tokio`,
   `async-std`, `reqwest`, `ureq`, `hyper`, `getrandom`, `rand`, `std-env`-style crates. Only
   crates.io and this repository are allowed as sources.
2. **Banned std items** (`clippy.toml`, `disallowed-types` / `disallowed-methods`): `std::fs`,
   `std::net`, `std::env`, `std::process`, `std::thread`, `std::time::SystemTime`,
   `std::time::Instant`.
3. **Both targets build**: `cargo build --workspace` natively and
   `--target wasm32-unknown-unknown`, with no feature needed for either.
4. **No `unsafe`** (`#![forbid(unsafe_code)]`, workspace lint).
5. **Dependency graph**: a capability may depend on `pigeon-kit` and on other capabilities
   (`blog` uses `timeline`), with no cycles. `xtask graph` draws it and fails on a cycle.

## Versions, changelogs and releases

- **`CHANGELOG.toml`** is the platform's `Entry` list as data:

  ```toml
  [[entry]]
  version = "2.0.0"
  breaking = true
  summary = "Sites take [site.theme] in place of [site.look]."
  migration = "In .pigeon/site.toml, rename [site.look] to [site.theme]."

  [[entry]]
  version = "1.0.0"
  summary = "The state when versions began."
  ```

  The declaration rules from `versioning.md` are checked by `pigeon-kit` in each crate's tests:
  entries are newest first, the top one equals `Cargo.toml`'s version, and a breaking entry has a
  migration and moves MAJOR (MINOR below 1.0).
- **Fixtures are the compatibility promise.** `fixtures/<tool>/<case>/` holds `input.json` and
  `output.json` (or `output.html`, `output.txt`). On a release, CI runs the **previous release's
  fixtures** against the new code:
  - all pass: the release may be MINOR or PATCH;
  - any fail: the release must be MAJOR, with a breaking entry whose migration explains it.
- **API compatibility**: `cargo semver-checks` against the previous tag, with the same rule.
- **Releasing** is `cargo xtask release blog`. It reads the version and changelog, checks the
  rules above, writes the tag `blog-v2.0.3`, and pushes it. `release.yml` repeats every check on
  the tag and publishes a GitHub Release with the changelog entry. Nothing is published to
  crates.io.

## Pinning and consuming

Two levels of pin, the same versions:

1. **Build pin: which versions a binary carries.** The platform (and the CLI) depend on a tag:

   ```toml
   pigeon-email = { git = "https://github.com/pigeon-fly/pigeon-capabilities", tag = "email-v1.0.0" }
   ```

   `Cargo.lock` records the exact commit. Moving a pin is a one-line PR, and it shows the
   changelog entries in between.
2. **Space pin: which carried version a space uses.** This is unchanged from `versioning.md`:
   `Instance.pins` such as `{"blog": "^1"}`, set only with the person's passkey. The platform
   resolves a space's pin against the versions it **carries**, and those are now exactly its
   build pins.

### Carrying majors side by side

The platform carries two majors of a component by depending on both tags under different names:

```toml
pigeon-blog-v1 = { package = "pigeon-blog", git = "…/pigeon-capabilities", tag = "blog-v1.4.2" }
pigeon-blog-v2 = { package = "pigeon-blog", git = "…/pigeon-capabilities", tag = "blog-v2.0.3" }
```

Cargo allows two semver-incompatible versions of one package in one build. A small table in the
platform maps each carried crate to its `Component` and `Pure` implementation:

```rust
carried![pigeon_blog_v1, pigeon_blog_v2, pigeon_timeline, pigeon_email];
```

Dispatch then picks, for each space, the newest carried version its pin allows. This replaces
the hand-kept `TEMPLATES` list in `pigeon-blog`. An old major is dropped once no space pins it,
which `capabilities_upgrade_plan` already reports. Each carried major adds to the Worker's size,
so carry two majors at most, and only while a space needs the older one.

```
                 pigeon-capabilities (GitHub, public)
   ┌────────────────────────────────────────────────────────────────┐
   │ kit ◄── email   timeline ◄── blog   branding   landing   …      │
   │  tags:  email-v1.0.0  blog-v1.4.2  blog-v2.0.3  kit-v1.0.0      │
   └───────┬──────────────────────┬──────────────────────┬──────────┘
           │ git + tag            │ git + tag (2 majors)  │ git + tag
           ▼                      ▼                       ▼
     pigeon-cli            pigeon platform Worker      other consumers
     (native)              carried![blog_v1, blog_v2, …]
                           space pins ──► choose a carried version
```

## Moving one in

Each capability moves in two PRs, one in each repository. The checklist lives in
`docs/moving.md`:

1. **Here:** copy the crate with its history (`git subtree split` or `git filter-repo` on its
   directory), add `CHANGELOG.toml` from its declared `Component` (its existing entries; the first
   release is the version the platform declares today), add `[package.metadata.pigeon]`, implement
   `Pure`, and turn its smoke scenarios into fixtures. Strip anything that isn't pure into the
   platform (step 2). Release the first tag.
2. **Platform:** replace `path = "../<crate>"` with the `git` + `tag` dependency, delete the
   directory, keep any I/O wrapper in the capability that hosts it, register it in `carried!`,
   and move its smoke scenarios to "the carried versions answer the same fixtures". This lands
   through the Lander, like any change.

### Suggested order

Small and already pure first; splits later.

| # | Component | From | Notes |
|---|---|---|---|
| 0 | `kit` | `pigeon_core::versions` | The contract, plus the first real code. The platform re-exports it. |
| 1 | `email` | `src/email` (1.1k lines) | Already pure, and `pigeon-cli` uses it, so the CLI's monorepo pin becomes a tag. |
| 2 | `timeline` | `src/timeline` (2.6k) | Pure; `blog` needs it. |
| 3 | `blog` | `src/blog` (3.5k) | Shows two majors: `blog@1` and `blog@2` become `blog-v1.x` and `blog-v2.x` tags, and `TEMPLATES` goes. |
| 4 | `branding`, `landing` | `src/branding`, `src/landing` | Pure templates, the same pattern as `blog`. |
| 5 | `ingest-protocol` | part of `src/ingest` | Split first: the wire frames and mail-import protocol only, so the CLI stops pulling the engine. |
| 6 | `privacy`, `merge3`, `policy-file`, … | pure modules of `pigeon-core` | One at a time, each when a second consumer wants it. |

What stays in the platform: anything that needs `worker`, bindings, the network, storage, clocks
or secrets. That includes the hosts (`Capability` implementations) that call a pure capability
and do its I/O.

## CI (`ci.yml`)

On every PR, for the whole workspace:

- `cargo fmt --check`, and `cargo clippy --all-targets -D warnings` with the purity lints;
- `cargo deny check` (bans, licences, sources);
- build natively and for `wasm32-unknown-unknown`;
- `cargo test` (unit tests, fixtures, changelog rules);
- for each crate whose version changed: the previous tag's fixtures and `cargo semver-checks`,
  so the version bump has to fit the change;
- a privacy scan of added lines: no addresses other than `example.test`, no 32-hex account ids,
  no personal paths.

## Open questions for the person

1. **Licence.** GPL-3.0-or-later like the platform, or MPL-2.0 / Apache-2.0 so others can embed
   these crates more easily?
2. **Tags or a registry.** Git tags need nothing new. A private Cargo registry (a sparse index
   the platform could serve from R2) gives `version = "^1"` requirements and faster builds, and
   could come later without changing crate names.
3. **Does the platform keep a fallback?** For the first moves, should the platform keep the old
   `path` crate for one release, so it can switch back by changing one line, or cut straight over?
4. **Lander approval.** Does a build-pin bump (`tag = "blog-v2.0.3"`) land like any change, or
   should a **major** bump wait for the person, as `.pigeon/policy.toml` changes do?

## Log

- 2026-12-03: designed from the platform's `versioning.md`, its pure crates (`email`, `timeline`,
  `blog`, `branding`, `landing`, `ingest`) and the pure modules of `pigeon-core`, and from the
  friction met while building `pigeon-cli` (F1, F2, F4). Nothing moved.
