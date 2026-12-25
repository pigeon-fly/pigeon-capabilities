# xtask

Repository tasks, run as `cargo xtask <task>` (the alias is in `.cargo/config.toml`). A dev
tool: it reads files and runs `cargo metadata` and `git`, so it allows the purity lints at its
root and is left out of the wasm build (`--exclude xtask`).

- `check`: every crate's name derives from its path (`kit::declare::names_for_path`); each has
  `README.md`, a `CHANGELOG.toml` that parses and whose top entry is the crate's version, and
  `#![forbid(unsafe_code)]` in `src/lib.rs`; no public function returns `Result<_, String>`;
  every `write(..)` declaration in a capability's source declares its effects (`.effects(..)`
  in its builder chain, `xtask.effects`; tests and files with their own `fn write` aside); no
  banned crate (from `deny.toml`'s `[bans]`, wrappers honoured) in any crate's normal or build
  dependencies, transitively; the layer rule (`kit::declare::dependency_problem`); no
  `pigeon-kit-testing` outside dev-dependencies; no stray `src` folder inside a crate, no folder
  under `kit/` or `capabilities/` that is neither a crate nor `providers/`/`templates/` holding
  crates; no component twice; kit's problem codes valid and unique. (A stray `src` folder
  without a `Cargo.toml` beside it stops cargo itself, before xtask runs: cargo's error names
  it.) Banned crates are found in the resolved graph, where features are unified across the
  workspace, so one crate that enables a banned feature shows in every crate that shares the
  dependency; the first problem names the crate that brought it in. And the old platform stays
  out (`xtask.independence`): no tracked text file names `pigeon_core`, `pigeon-core`,
  `pigeon_ingest`, `pigeon-ingest`, `pigeon_contract`, `pigeon-contract`, `pigeon-security` or
  the domain `pigeon.dev` (a whole name: `pigeon.devices` is not one); each hit is reported as
  `path:line: <name>`. `docs/lineage.md` (the record of what came from where), every
  `CHANGELOG.toml` (history is not rewritten), `runtime/releases/` (immutable), `target/`,
  `.git/` and the rule's own files (`xtask/src/independence.rs`, this README) are exempt.
- `graph [--dot]`: the crates, their layers and edges; fails on a layer breach or a cycle.
- `new <path> [--summary "<one line>"]`: scaffolds a crate at `kit/<name>` or
  `capabilities/<domain>/<role>` (or `providers/<name>`, `templates/<name>`): `Cargo.toml` with
  the derived name, `README.md`, `CHANGELOG.toml`, `src/lib.rs` (with `#![forbid(unsafe_code)]`
  and, for a capability, `pub fn declaration()`), `fixtures/` and `tests/`. The workspace glob
  picks it up; nothing else is edited.
- `record [--check] [--account-ids] <file>…`: scrubs fixtures in place: email addresses become
  `user@example.test` (`user-2@…` for a second), host names `example.test`
  (`host-2.example.test`, …), and with `--account-ids` 32-hex ids
  `00000000000000000000000000000001`, `…0002`. It prints counts, never the originals. `--check`
  changes nothing and fails if anything would change.
- `release [--stand-up]`: prints the release plan (component, version, tag, whether the tag
  exists). It refuses to tag unless `--stand-up` (once, when the repository stands up); then
  it tags locally and never pushes.
- `swift [--check]`: writes `Contract.swift` and `Tokens.swift` into
  `capabilities/apps/templates/ios/app/Pigeon/Generated/`, from
  `capabilities/web/console/contract.toml`: the console's contract as data (its shapes, the
  tones, the block types) and its look (colours light and dark, radii, spaces). `web.console`'s
  tests hold that file to its Rust types and its style sheet, so the Swift cannot drift from
  either. `--check`, which `check` runs, changes nothing and names a file that is not up to
  date (`xtask.swift`).

Every task prints problems in the CLI form and exits non-zero if there are errors.
