# Plan: building pigeon-capabilities in phases

Status: **P0 to P9 built** (2026-12-04); the stand-up is next. The design is [design.md](design.md); what moves from
the platform is [mapping.md](mapping.md).

## Approach: build first, stand up at the end

The repository is built in ten phases, P0 to P9. Each phase is a series of commits here, with no
deploys and no change to the platform, the CLI or the Data Worker along the way. Everything is
wired into the hosts in one last phase, the stand-up, and tested there end to end.

- **One branch per phase** (`build/phase-N`), merged with `--no-ff` so its commits stay in the
  history, and tagged `phase-0` … `phase-9` at the merge (P7 was built as 7a, 7b and 7c).
- **Every commit compiles and its fixtures pass.** Fixtures are the design's contract and cost
  little to write as we go. Running anything for real waits for the stand-up.
- **No releases while building.** Crates stay at `0.x` with no per-crate tags; 1.0 releases and
  tags come at the stand-up.
- **The hosts do not change.** The platform, `pigeon-cli` and the Data Worker keep running
  today's code. Moving them onto these crates, the record migration and the switch-over all wait
  for the stand-up.
- **Privacy**: fixtures are recorded with placeholders (`xtask record`), and every PR passes the
  platform's privacy check before it merges.

```mermaid
flowchart LR
  P0["P0 Foundations"] --> P1["P1 Approvals"] --> P2["P2 Spaces record"] --> P3["P3 Web"] --> P4["P4 Console"] --> P5["P5 Names"] --> P6["P6 Delegation"] --> P7["P7 Remaining domains"] --> P8["P8 Cross-platform"] --> P9["P9 Email import"] --> S["Stand-up: wire hosts · migrate · test · deploy"]
```

## Decided

- **`spaces`**, not `instances`, is the word throughout: domain, crates, components and docs.
- **The repository's name** stays `pigeon-capabilities`.
- **The licence** is MIT (open question 1), in the workspace's `Cargo.toml` and `LICENSE`.
- **Where the source lives**: GitHub (`pigeon-fly/pigeon-capabilities`) is the source of truth
  while we build and roll out. Once the stand-up is done, the source moves to the platform, like
  `pigeon-security/pigeon`: changes land through the Lander, and GitHub becomes a read-only
  mirror of `main` (rollout step R6).

The other open questions in design.md wait for the phase that needs them; each phase below names
the ones it settled.

## P0: Foundations (repo, `kit`, CI)

- The workspace, `deny.toml` and `clippy.toml` (no I/O, no clocks, no randomness), `#![forbid(unsafe_code)]`.
- `xtask`: `check` (names, layers, declarations, problem codes, no string errors), `graph`,
  `new`, `record` (fixtures with placeholders), `release` (used only at the stand-up).
- CI on ubuntu and macOS: fmt, clippy, both targets, fixtures, on the crates a change affects.
- `CODEOWNERS` by domain; the stricter-review list: `kit`, `approvals`, `policy`, `identity`,
  `spaces/federation`.
- `kit`, as small crates:
  - `version`, from `pigeon_core::versions`
  - `env`: `Env { now_ms, entropy }`, `rng(label)`, `day_utc`, durations
  - `problem`: `Problem`, `Code`, `Location`, `Next`, `Problems`
  - `address`: `Address`, `SpaceRef`
  - `change`: `Subject`, `Observed`, the canonical encoding and its versioned digest
  - `declare`: `Declaration`, `ToolSpec`, writes, `Placement`, `catalogue![]`
  - `options`: `OptionSpec`, `validate`
  - `console`: the schema types and their checks
  - `wire`: from `pigeon-contract`'s `wire.rs` and `caller.rs`
  - `machine`: `Machine`, `Step`, `Snapshot`, `migrate`, `RESUMES`
  - `fixtures`, `testing`

## P1: Approvals, one subject, one executor

- `approvals/core`, from `pigeon_core::approval`: the state machine, `Subject`, bundles, approver
  sets.
- `approvals/grants`, from `approval_grant`, made general (address patterns, declared limits) so
  P6 adds only the delegation rules.
- `approvals/cards`: subjects in words, diffs, declared sensitive fields hidden.
- `approvals/audit`: one record per decision and per run.
- `policy/core`, from `policy` and `policy_file`: rules over declared attributes, approver sets.
- The executor's pure part: policy and basis checked again, run once. Running it is the host's.
- Fixtures: each old kind as a subject (tool call, draft, plan, card, landing).
- Settles: open questions 14 (approver sets) and 15 (basis strictness).

## P2: The space's record, catalogue, federation and wire

- `spaces/core`: the new record: generic `capabilities` (pin, placement, options), `share` and
  `accept`, `[[zone]]`, `[[route]]`, `[[access]]`, `[[lend]]` and `[[borrow]]`, its digest over
  meaning; and `migrate`, which reads today's stored records and writes the new form, with
  fixtures from today's layouts.
- `spaces/catalogue`: `resolve(declarations, offer, record, reach)`; the offer of linked and remote
  capabilities.
- `spaces/federation`: `permitted`, `reach`; the federation canary as fixtures.
- `identity/membership`: the roles `reach` needs.
- Settles: open questions 8 (the migration's approval) and 9 (federation's direction).

## P3: Web, zones and routes

- `web/core`; `web/blocks`, content blocks and the data blocks the console needs.
- `web/templates/site`, the `public` variant: collections, permalinks, feeds, private pages kept
  out, and `convert` from each old template.
- `web/routes`: zones, redirects, mounts, `[[access]]`, reserved paths, clash problems.
- Fixtures: two zones, one redirecting to the primary; a blog at `/blog/posts/:slug/` and
  `/blog/pages/:slug/`; a private `/abc/`; a private post in no public file.
- Settles: open questions 11 (the template's name), 21 (a second zone's default) and 22 (who a
  private path admits).

## P4: The console, per space, and headless spaces

- `site`'s `console` variant and its one runtime script.
- `web/console`: the console as a capability: `mount` options, its writes, its plan inputs.
- `console.toml` for the crates built so far (approvals, spaces, web).
- `identity/passkeys`: credentials per domain, exact origin checks.
- `identity/oauth`: from `pigeon_core::oauth` and `pigeon-cli`'s client side; a client per console
  origin.
- The CLI's read and proposal commands, generated from declarations, as data; the CLI changes at
  the stand-up.
- Settles: open questions 12, 13, 17 and 18.

## P5: Names, lent subdomains

- `spaces/names`: word lists, reserved labels, generation from `Env`, the 180-day reuse delay,
  leases and their checks.
- The lender's and the borrower's plan inputs: wildcard DNS and route, the lease table, a
  borrowed zone's limits.
- Settles: open questions 19 (forwarded traffic) and 20 (words).

## P6: Delegation

- Writes declare their `effects` (`Create`, `Update`, `Overwrite`, `Delete`, `Purge`, `Revoke`,
  `Expose`, `Spend`).
- The fixed floor in `approvals/core`.
- Delegation grants in `approvals/grants`: allow patterns, limits, `self_approve`, hold, expiry;
  today's DigitalOcean grant as a preset.
- Undo records; `Effect::Approve` answered by a delegate.
- Settles: open questions 23 to 25.

## P7: The remaining domains

- `spaces/plan`, `spaces/retire`, `spaces/tenancy`, now that the record, zones, routes, the
  console and names exist.
- `buckets/*`, with the ingest engine as a machine.
- `content/*`, with deletes as tombstones and a separate purge.
- `transfer/*`.
- `git/*` (landings as `git.land` subjects), `ci/*`, `models/*`, `agents/*`, `cloud/*`,
  `architecture/*`, `policy/privacy`, `policy/proxy`, `identity/core`.

## P8: Federation across platforms

- The token-exchange assertion and its checks in `identity/oauth`.
- `SpaceRef { platform }` in `kit::address`.
- Another platform's trust as a two-party approval.
- Built pure only; whether to turn it on is decided at the stand-up (open question 10).

## P9: Email import, one implementation

- `email/core`.
- `email/providers/imap`: the CLI's and the platform's parsers merged; gmail, fastmail, icloud
  and generic presets.
- `email/providers/protonmail`: Bridge and the `.eml` export.
- `email/import` as a machine, with snapshot fixtures and its `console.toml`.
- `transfer` and `content/manifest` already exist from P7.
- Settles: open questions 3, 4 and 16.

## Built: what each phase left for later

Each crate's README lists its own gaps; these are the ones the stand-up or a later change needs.

- **Hosts do all I/O.** The console's live endpoints, the Worker's forwarding of lent names,
  the lease and name ledgers, the expiry sweeps, seen token ids, signing keys, certificate
  pinning, exports' copies and the import effects are the hosts' to carry out.
- **Approvals across platforms** need a way for the other platform's owner's passkey approval
  to arrive (P8). Turning cross-platform federation on is open question 10.
- **web.routes** needs a zone of the space's own, so a space with only a borrowed name cannot be
  planned yet; a share change touching two peers at once names no peer and is refused.
- **site**: tag pages, the web manifest and icons; a redirect for blog@1's old feed path needs
  per-path redirects inside a site. The console's script is syntax-checked, not yet run in a
  browser.
- **Imports**: archive members are not walked (`buckets.import`); attachments are not lines of
  their own and the end-of-run completeness check is not ported (`email.import`); Gmail API,
  JMAP and Email Routing sources are not built.
- **Not ported yet**: `architecture` layout and draw, observability monitors, git.land's bisect
  and incidents, agents' prompts and handoff, transfer destinations, tenancy's adoption of
  incumbents.
- **kit**: `snapshot::no_migration` should be public; `decide_resume` strands a 0.0.x snapshot
  when the newest version offered cannot read it even if an older offered one can; xtask's
  string-error scan misreads a `Result<BTreeMap<String, String>, Problems>`.

## Rollout 1: pigeon-fly, the landing page and then email

The first space to move onto these crates is pigeon-fly: its landing page first, then its mail.
It is a slice of the stand-up below, done for one space so every step is checked on a small,
public site before any other space moves. Every other space keeps today's code throughout.

pigeon-fly today, on the platform's old instance structure:
- the landing page is live on its zone and `www`, built by the old `fly@1` template;
- mail for `hello@` is configured to forward to the owner's address, but Email Routing (MX, SPF,
  DKIM and the catch-all) was never turned on, so nothing is received and nothing is stored.

So nothing is lost in the move: the site is rebuilt from git and there is no mail yet.

| Phase | Where | What | Approval | Done when |
|---|---|---|---|---|
| R0: fill the gaps (**done**) | this repository | `email/receive`; mail and DNS steps in `spaces/plan`; adopting what already exists; three kit fixes | none | crates and fixtures pass; a plan for a pigeon-fly-shaped record lists the mail steps and adopts its live Worker, bucket and domains |
| R1: release | this repository | Release the crates by git tag (open question 2), or by commit until tags can be pushed | none | the platform can pin a released version |
| R2: platform wiring, off | the platform, through the Lander | New records read; `spaces/plan` and `site` behind a per-space switch, off for every space | the delegate (it touches `ci/`) | every existing instance's plan unchanged |
| R3: landing page on preview | pigeon-fly's repository and the platform | `convert` from `fly@1` to `site`; migrate pigeon-fly's record; the switch on for pigeon-fly only; build to the preview address | the owner's passkey (the migration) | the preview matches today's site page by page; the old site still serves |
| R4: cut over | the platform | Apply the new plan, adopting the live Worker, bucket and domains; retire the old instance's ledger rows | the owner's passkey | the zone and `www` serve the new build |
| R5: email | the platform | Apply the mail steps: Email Routing, MX, SPF, DKIM, the catch-all to the space's Worker, `hello@` forwarded | the owner's passkey | mail to `hello@` and to any other address is forwarded or stored as listed |
| R6: settle | both | A week of watching; clear the `fly@1` pin and pigeon-fly's old paths; move this repository's source onto the platform, GitHub as its mirror | the owner's passkey (the move) | no errors or bounces; GitHub follows the platform |

### R0: fill the gaps

- **`email/receive`**, from the Data Worker's `mail.rs` and the platform's
  `capabilities/email.rs`: addresses and the catch-all, forwarding (`listed` or everything),
  storing a received message as content, large messages, reparsing; its declaration, writes with
  their effects, `console.toml` and fixtures.
- **Mail settings** are the `email.receive` capability's options, flat keys:
  `domain` (the primary zone when unset), `addresses`, `catch_all`, `forward_to` and
  `forward_scope` (`listed` or `all`).
- **Mail in `spaces/plan`**: Email Routing on, MX, SPF and DKIM records, the catch-all rule to a
  Worker, forward destinations and their verification. Creates stay delegable; removals stay
  with the person.
- **Adopting what exists** in `spaces/plan`: a Worker, bucket, custom domain or DNS record that
  already exists and matches the plan is adopted into the ledger rather than made again, so the
  cutover has no gap. One that exists but differs is a stop, never an overwrite.
- **kit**: `snapshot::no_migration` public; `decide_resume` also tries the older versions on
  offer before it strands a snapshot; xtask's string-error scan reads nested generics.

R0 left for later: retire and tenancy do not read the new mail ledger rows; mail on a subdomain;
adopting OAuth clients and relying parties; a forward destination shared by two spaces of one
account; a received message's manifest line names no mailbox (`content.manifest`'s `MailLocation`
has no routed-mail variant); BLAKE3 left to the host.

### R1: release

The platform pins a released version. Tags cannot be pushed from the build sessions yet, so until
they can, the platform pins a commit of `main` (`git = …, rev = …`); tags follow, and the pin moves
to them, with no change to the code.

### R2: platform wiring, off

- The platform depends on the released crates and re-exports `kit`, pushed to a `claude/` branch
  with `branch_push` and landed with `land`.
- The record store reads both forms. A migrated record is written only after the owner's
  passkey, and only for the space asked: open question 8's one bundle, narrowed to one space.
- The space's Worker gains the `web.routes` table and serves `site`'s output; old instances keep
  today's path. The per-space switch is off by default.

### R3 and R4: the landing page

- `convert` runs on pigeon-fly's repository; its notes list anything dropped. The converted
  `.pigeon/site.toml` and content go in by PR.
- The new record: one zone, primary; `www` redirects to it; the console off.
- The preview is compared with the live site: pages, links, assets, `robots.txt`, the sitemap.
- Cutting over applies the plan, adopting what is live, then retires the old instance's rows with
  the account link kept. Rolling back proposes the old instance again; every old release can be
  rebuilt from git.

### R5: email

- Only once the landing page has settled, so the two never fail together.
- Checked: mail to `hello@` is forwarded and stored; mail to any other address is stored by the
  catch-all; SPF and DKIM pass; a large message arrives whole.
- Rolling back turns the catch-all rule off; the MX records can stay.

### Not in this rollout

The console, lent names, delegation grants, federation across platforms, email import, and every
other space; each moves later the same way, from R3.

## Stand-up: wire the hosts, migrate, test, deploy

Only now does anything run for real.

1. **Release**: tags or a registry (open question 2); release every crate at 1.0 with its tag and
   changelog.
2. **The platform**, through the Lander: re-export `kit`; the offer `catalogue![]`; the one
   executor; the record migration, approved with the owner's passkey; contract 2 beside 1; routes
   in each space's Worker; the console as a capability; the ceremony page.
3. **Side by side on the platform**: the new policy, approvals, federation and plan decisions run
   beside the old ones, compared without acting; each switches once they agree.
4. **`pigeon-cli`**, by PR: `kit::problem`; `email.import` as a machine; `approvals`, `approve`,
   `secret set` and the generated commands.
5. **The Data Worker**: the backfill on `email.import`; the Python client retires.
6. **End to end**: two zones with the redirect, the blog paths, a private path; the console on a
   space's zone and a headless space through it; a lent name; a delegated import; an import from
   a Mac resumed across an upgrade.
7. **Old code goes**: the old templates as their pins clear, `catalogue.rs`, `ACTIONS`,
   `ops.rs`'s list, contract 1.
