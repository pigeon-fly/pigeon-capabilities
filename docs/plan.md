# Plan: building pigeon-capabilities in phases

Status: **P0 to P9 built** (2026-12-04); the spaces run on the runtime; **independent**
(2026-12-10, below). The design is [design.md](design.md); which old component each crate
supersedes is [lineage.md](lineage.md).

## Approach: build first, then roll out

The repository is built in ten phases, P0 to P9. Each phase is a series of commits here, with no
deploys along the way. The rollouts then stood the spaces up on these crates, and the cutover
retires the old platform.

- **One branch per phase** (`build/phase-N`), merged with `--no-ff` so its commits stay in the
  history, and tagged `phase-0` … `phase-9` at the merge (P7 was built as 7a, 7b and 7c).
- **Every commit compiles and its fixtures pass.** Fixtures are the design's contract and cost
  little to write as we go. Running anything for real waited for the rollouts.
- **No releases while building.** Crates stay at `0.x` with no per-crate tags; 1.0 releases and
  tags come at the cutover.
- **Privacy**: fixtures are recorded with placeholders (`xtask record`); examples use
  `home-a`, `Person B` and `example.test`.

```mermaid
flowchart LR
  P0["P0 Foundations"] --> P1["P1 Approvals"] --> P2["P2 Spaces record"] --> P3["P3 Web"] --> P4["P4 Console"] --> P5["P5 Names"] --> P6["P6 Delegation"] --> P7["P7 Remaining domains"] --> P8["P8 Cross-platform"] --> P9["P9 Email import"] --> S["Cutover: release · spaces pin it · old platform retired"]
```

## Decided

- **`spaces`**, not `instances`, is the word throughout: domain, crates, components and docs.
- **The repository's name** stays `pigeon-capabilities`.
- **The licence** is MIT (open question 1), in the workspace's `Cargo.toml` and `LICENSE`.
- **Where the source lives**: GitHub (`pigeon-fly/pigeon-capabilities`) is the source of truth,
  and stays so. Nothing moves into the old platform's Lander, and there is no read-only mirror.
- **Independence** (2026-12-10): this repository and the spaces on its runtime replace the old
  platform. Nothing depends on it, nothing moves from it, and nothing stays compatible with it
  (see "Independence (2026-12-10)").

The other open questions in design.md wait for the phase that needs them; each phase below names
the ones it settled.

## P0: Foundations (repo, `kit`, CI)

- The workspace, `deny.toml` and `clippy.toml` (no I/O, no clocks, no randomness), `#![forbid(unsafe_code)]`.
- `xtask`: `check` (names, layers, declarations, problem codes, no string errors), `graph`,
  `new`, `record` (fixtures with placeholders), `release` (used only at the cutover).
- CI on ubuntu and macOS: fmt, clippy, both targets, fixtures, on the crates a change affects.
- `CODEOWNERS` by domain; the stricter-review list: `kit`, `approvals`, `policy`, `identity`,
  `spaces/federation`.
- `kit`, as small crates:
  - `version`
  - `env`: `Env { now_ms, entropy }`, `rng(label)`, `day_utc`, durations
  - `problem`: `Problem`, `Code`, `Location`, `Next`, `Problems`
  - `address`: `Address`, `SpaceRef`
  - `change`: `Subject`, `Observed`, the canonical encoding and its versioned digest
  - `declare`: `Declaration`, `ToolSpec`, writes, `Placement`, `catalogue![]`
  - `options`: `OptionSpec`, `validate`
  - `console`: the schema types and their checks
  - `wire`: manifests as declarations, the signed caller
  - `machine`: `Machine`, `Step`, `Snapshot`, `migrate`, `RESUMES`
  - `fixtures`, `testing`

## P1: Approvals, one subject, one executor

- `approvals/core`: the state machine, `Subject`, bundles, approver sets.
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
  meaning; and `migrate`, which read the old stored records and wrote the new form (deleted
  2026-12-10: no record is migrated).
- `spaces/catalogue`: `resolve(declarations, offer, record, reach)`; the offer of linked and remote
  capabilities.
- `spaces/federation`: `permitted`, `reach`; the federation canary as fixtures.
- `identity/membership`: the roles `reach` needs.
- Settles: open questions 8 (the migration's approval) and 9 (federation's direction).

## P3: Web, zones and routes

- `web/core`; `web/blocks`, content blocks and the data blocks the console needs.
- `web/templates/site`, the `public` variant: collections, permalinks, feeds, private pages kept
  out, and `convert` from each old template (deleted 2026-12-10).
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
- `identity/oauth`: PKCE, metadata, redirect rules, the client side; a client per console
  origin.
- The CLI's read and proposal commands, generated from declarations, as data; the CLI changed
  later.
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
- Built pure only; turned on for one pair of hosts in Rollout 2 (N7, open question 10).

## P9: Email import, one implementation

- `email/core`.
- `email/providers/imap`: the CLI's and the platform's parsers merged; gmail, fastmail, icloud
  and generic presets.
- `email/providers/protonmail`: Bridge and the `.eml` export.
- `email/import` as a machine, with snapshot fixtures and its `console.toml`.
- `transfer` and `content/manifest` already exist from P7.
- Settles: open questions 3, 4 and 16.

## Built: what each phase left for later

Each crate's README lists its own gaps; these are the ones a later change needs.

- **Hosts do all I/O.** The console's live endpoints, the Worker's forwarding of lent names,
  the lease and name ledgers, the expiry sweeps, seen token ids, signing keys, certificate
  pinning, exports' copies and the import effects are the hosts' to carry out.
- **Approvals across platforms** arrive as a signed approval (`identity.oauth::approval`,
  checked by `spaces.federation::approval_in`, decided by `Approval::decide_remote`); the
  hosts carry it, sign it with their trust key and keep its `jti`. Turning cross-platform
  federation on is open question 10 (on for one pair of hosts, N7).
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
It was done for one space first, so every step is checked on a small, public site before any
other space moves.

pigeon-fly today, on the platform's old instance structure:
- the landing page is live on its zone and `www`, built by the old `fly@1` template;
- mail for `hello@` is configured to forward to the owner's address, but Email Routing (MX, SPF,
  DKIM and the catch-all) was never turned on, so nothing is received and nothing is stored.

So nothing is lost in the move: the site is rebuilt from git and there is no mail yet.

**Changed (2026-12-04): pigeon-fly stands up on its own host, not on the platform.** The
platform retired pigeon-fly's old instance (its Workers, buckets, databases and custom domains are
gone; the zone and the account stay). pigeon-fly now runs on a small host of its own, in the same
Cloudflare account, built from these crates and kept in pigeon-fly's own private repository.

| Phase | Where | What | Approval | Done when |
|---|---|---|---|---|
| R0: fill the gaps (**done**) | this repository | `email/receive`; mail and DNS steps in `spaces/plan`; adopting what already exists; three kit fixes | none | crates and fixtures pass |
| R1: release | this repository | The host pins a commit of `main` (tags once they can be pushed) | none | the host builds against the pin |
| I0: the host's repository | pigeon-fly's repository | A Rust workspace under `host/` (the Worker and a command line), the space record `.pigeon/space.toml`, the site's content | none | the workspace builds and its tests pass |
| I1: the Worker | `host/worker` | Serves the `site` output from R2 by `web.routes`; receives mail by `email.receive` | none | fixtures replayed against the Worker locally |
| I2: the command line | `host/cli` | Reads the record, builds the site (`convert` from `fly@1` once), reads the account, plans with `spaces/plan`, applies exactly the approved plan, keeps the ledger in R2 | none | a plan against the live account lists the expected steps |
| I3: preview | the account | Apply: the Worker and its bucket, the site published, on its workers.dev address | none (initial stand-up) | the preview matches the old site page by page |
| I4: the domains | the account | Apply: the zone and `www` attached to the Worker | none (initial stand-up) | both serve the new build |
| I5: email | the account | Apply: Email Routing, MX, SPF, DKIM, the catch-all to the Worker, `hello@` forwarded; any leftover rule is adopted or stops the plan | none (initial stand-up); the owner verifies the destination | mail to `hello@` is forwarded and stored; other addresses stored |
| I6: approvals on pigeon-fly | the host | pigeon-fly's console (`web.console`), passkeys (`identity.passkeys`) and approvals (`approvals/core` and its executor) in the host Worker; from then on every apply is proposed there and runs only once approved | the owner enrols a passkey | an apply waits for the owner's passkey and runs exactly the approved plan |
| I7: settle | both | A week of watching | none | no errors or bounces |

Approvals: the initial stand-up (I3 to I5) runs without them, applied directly by the command
line with the account's token. `plan` prints the steps and their digest; `apply` re-reads the
account and refuses unless it still gives that digest, so what runs is what was read. From I6 on,
approvals go through pigeon-fly itself: `apply` proposes the plan as an approvals subject to
pigeon-fly's console and runs only once the owner approves it with a passkey. GitHub stays a plain
remote: nothing in the stand-up depends on its workflows.

The account is shared with other spaces, so a Workers token reaches their Workers too; the host
only ever writes the names in its own ledger, and adopts nothing it is not given.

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

The host pins a released version. Tags cannot be pushed from the build sessions yet, so until
they can, the host pins a commit of `main` (`git = …, rev = …`); tags follow, and the pin moves
to them, with no change to the code. (Since H4 a space pins a runtime release instead, in
`.pigeon/host.toml`.)

### S: `site` draws everything `fly@1` did

I3 converted pigeon-fly's page from `fly@1` to `site@1` and lost much of its design: the
walks through the dots, the CSS-only typing, the accented wordmark, the quote grid, the
checklist, the story with its photo, the closing card and its note, the sample timeline, the
tile and step pictures, the side-by-side sections, the footer's swap, the icons and the theme.
The fix is in `site`, not in the host: `site` gains every feature `fly@1` had, as general blocks
and options. A site's own files say what is shown and how (`.pigeon/site.toml`: the theme and
settings; `content/*.toml`: the blocks and their display options), so the crates name no site
and carry no site's colours, words or pictures.

| Phase | What | Done when |
|---|---|---|
| S1: foundation (done) | `[theme]`: every token, light and dark, with neutral defaults; a `label` on every content block; `[icons]` (favicon, touch icon) and theme colours in the head; a seed in `build`'s options (the host passes the commit), one per page; the hero's typing in CSS alone (no script), its keyframes in a generated stylesheet, so `scripts = false` keeps it | fixtures pass; a `scripts = false` page holds no script and no inline style |
| S2: the hero (done) | the walks through the dots (seeded SVG, no script; count, colour, start and gap; hidden under reduced motion); a wordmark's accented ending; headline lines and their breaks; status beside the button; a contact button that shows its address; the typed words' seeded order | the hero renders `fly@1`'s from the same content |
| S3: new blocks (done) | `quotes` (a grid and a note), `checklist` (lead, text, link), `story` (paragraphs, a floated photo, a signature), `closing` (a card, the contact and a note after it), `events` (a sample timeline), `columns` (blocks side by side) | each has fixtures, light and dark |
| S4: pictures (done) | `visual` on tiles and steps (the built-in pictures); `number`, `wide` and the connected layout of steps | as above |
| S5: the footer (done) | the alternate line as a swap in place (`style = "swap"`), without script | as above |
| S6: convert and release (done) | `convert` from `fly@1` keeps everything (its notes list nothing for a `fly@1` page); a whole-page fixture with placeholder names; `site` 0.2 | the host pins the commit |
| S7: pigeon-fly | its page converted again from its `fly@1` content; its theme, mark and icons in its own files; `scripts = false`; the pin `^0.2`; plan and apply | screenshots of old and new agree, desktop and phone, light and dark |

S1 and S2 come first; S3 to S5 can be built side by side; S7 waits for S6.

### Not in this rollout

The console, lent names, delegation grants, federation across platforms, email import, and every
other space; each moves later the same way, from R3.

### Rollout 2: a space whose identity is a lent name

A new space is created for the owner and named by a generated two-word name that pigeon-fly lends
from its zone. The name is the space's id: its record, federation and its console know it by
that name. Later the space adopts a zone of its own and serves its sites and console there; the
name stays its identity, and the link from name to space stays private to the lender's lease
table. No DNS record, certificate, public file or mail header names it where it can be listed or
guessed.

Decided: a new space, in its own private repository on a host of its own (like pigeon-fly's), in
a different Cloudflare account from the lender; the first lease is granted without approvals,
like the initial stand-up; the space receives mail.

| Phase | Where | What | Done when |
|---|---|---|---|
| N0: prerequisites | the accounts | The token reaches both accounts (the lender's DNS and Workers routes; the borrower's Workers, R2 and, at N6, its zone); a private repository with a neutral name; the mail decision below | plans read both accounts |
| N1: crate gaps | this repository | below | fixtures pass, including a lender and borrower pair with placeholder names |
| N2: the lender lends | pigeon-fly's host | The wildcard record and route (`lender_plan`); the lease table in the lender's bucket; the Worker forwards by `LeaseTable::forward` to the borrower's protected origin with its origin key, cookies kept apart; mail for the borrower handed over the same way | fixtures replayed: a lease forwards, an unknown name and a never-given one answer alike |
| N3: the borrower's host | the new repository | A host built like pigeon-fly's: its Worker answers only requests carrying its origin key; `site@1`; `email.receive` takes the messages the lender hands over | builds; its preview refuses a request without the key |
| N4: the lease and the space | both | Generate the name against the lender's `Taken`; grant (`[[lend]]` in the lender's record, `[[borrow]]` and the id in the borrower's); apply both sides | the site answers at the lent name; mail arrives; an unknown name answers like one never given |
| N5: console, approvals and minted keys | the borrower, then each host | `web.console` at `/console` on the lent name, passkeys, approvals (as I6); an executor Worker that holds the account's parent key and applies an approved plan with a key minted for that plan alone | an apply waits for the owner's passkey and runs on a key that is revoked after it |
| N6: a zone of its own (section E) | the borrower's account | The space adopts its zone; sites and console move to it; the name stays the id and the lookup; a checklist of what could link the two | the zone serves the space; nothing public names the lent name |
| N7: the lender, owned through federation (resumes at H6) | both hosts | The lender is managed from the borrower's console across platforms (P8, below): trust, grants, a remote approver; the lender's own executor and parent key | a change to the lender is approved with the borrower's passkey and applied on a minted key; no long-lived key reaches the lender's account |

**Mail on a lent name** is on the name itself, `<local>@<name>.<zone>`, through Cloudflare's
Email Routing alone. A lent name with mail has one address, `mail@<name>.<zone>`. Email Routing
onboards a subdomain on its own and has no catch-all there, so per mail lease the lender's plan
adds: the subdomain onboarded (its MX and SPF; Email Routing asks a subdomain for no DKIM key of
its own), an explicit proxied `AAAA 100::` at the name
(an explicit record there stops the wildcard covering it), and one literal routing rule for
`mail@` to the lender's Worker. Once per zone with any mail
lease, wildcard `*.<zone>` MX and SPF records mirror them, so a guessed name's MX and SPF answers
equal a lent one's. Limit: 30 mail domains a zone, the apex included.

What still shows: a child of a lent name answers NXDOMAIN where a child of a guess gets the
wildcard, unless `*.<name>.<zone>` mirrors the zone's wildcard records too; Cloudflare's mail servers likely answer an
onboarded and an unknown subdomain differently. So a name with mail can be found by guessing,
and a name without mail cannot. The later fix is an MX of the lender's own behind the wildcard,
accepting every address alike and handing messages to its Worker.

**The passkey gate is every domain's default face.** A zone or lent name shows only the
console's passkey sign-in until someone signs in; `face = "site"` on the zone or the `[[borrow]]`
serves the site publicly. For lent names the lender serves the same gate, byte for byte, for a
`gate` lease and for any name never given, and answers the gate's challenge and verify alike
(forwarded for a lease, answered by itself otherwise), so over the web a `gate` name cannot be
told from an unknown one. Only `site` names, and names with mail, can be found by guessing.
Existing records that serve a site publicly write `face = "site"`.

**Minted keys (N5).** A host never keeps a key that can change its account. Each account has
one parent key, made by hand once, whose only permission is to create API tokens; it lives as a
secret of the account's executor Worker, put there by the owner, and nothing else reads it. For
each approved plan the executor works out from its steps exactly the permissions and zones they
need, mints a token for that account and those zones that expires within minutes, applies the
plan, and revokes the token. The ledger keeps the token's id and expiry, never its value; a sweep
revokes any left behind. A session or command line only plans and proposes: it holds no key at
all, since a key a session holds can do anything the plan's author can. The parent can mint any
permission in its account, so it is as strong as the account; it is safe only because the
executor acts on a passkey approval alone.

- **A new crate, `cloud/tokens`**, ported from the platform's minting: `needs(&[Step]) -> Needs`
  (the permission groups and zones each step needs, beside `policy/proxy`'s per-call map),
  `mint_body(needs, groups, ttl, now)`, the token's name (`pigeon:<space>:<plan digest>`),
  expiry, and the sweep's decisions. Pure; the host lists the permission groups, mints and
  revokes.
- **The executor** is the host's: the approved digest is re-planned against the account with a
  read-only minted token, refused unless it matches, then applied with the write token.
- **The snapshot** a plan is proposed against is the executor's last read of the account, made
  on a read-only minted token after every apply and on a schedule (every ten minutes), and
  nowhere else: no button or endpoint makes the executor read on demand. It is never trusted
  for a write: the read at approval is what the digest is checked against, so a proposal made
  against a stale snapshot is refused, not misapplied. A change made outside pigeon waits at
  most one schedule to reach it.
- **Bootstrap**: the executor's first upload needs a key the parent did not mint: a key the
  owner makes for that one upload, expiring within a day, deleted after.

**Owned through federation (N7).** The borrower's owner is the lender's owner too, and runs it
from the borrower's console. Nothing new is invented for this: it is federation across platforms
(P8, open question 10), turned on between exactly these two hosts. Each host is a platform of
one space, its home space: the lender's platform is its zone, the borrower's its lent name.

- **Ownership is membership.** The owner holds `owner` on both spaces (`identity.membership`,
  kept by each host, never in a record). Nothing in either record says one owns the other.
- **Trust, both ways.** Each home record gets a `[[trust]]` row for the other platform: its home
  space, issuer and ES256 keys, pinned in the record. No public file lists them, so the link
  between the two stays as private as the lease table. Each host signs its assertions with a
  key of its own, a Worker secret.
- **Grants.** The lender's `[[share]]` names the borrower's space and the owner, and grants its
  read tools: its account snapshot, its proposals and their cards, its ledger. The borrower's
  `[[accept]]` names the lender's space. Writes are never shared.
- **Reads cross; writes don't.** The borrower's console reaches the lender through `reach` and
  `spaces.catalogue`, so its proposals show on the approval panel beside the borrower's own.
  Proposing to the lender stays the lender's: its command line proposes there, holding no
  Cloudflare key.
- **A remote approver.** The lender's policy makes its writes need
  `owner:<borrower>@<borrower's platform>` (open question 14's party form). Approving on the
  panel uses the owner's passkey on the borrower's domain; the borrower sends the approval as a
  five-minute assertion bound to the subject's digest, signed with its trust key. This is the
  one new piece, the gap P8 left ("a way for the other platform's owner's passkey approval to
  arrive"), built: `identity.oauth::approval` (the assertion and its checks),
  `spaces.federation::approval_out` and `approval_in` (against the trust rows), and
  `approvals.core`'s `Approval::decide_remote` (a party filled that way).
- **The lender's executor** is the borrower's (N5) with a remote approval: it checks the
  assertion against the trust row, then policy and basis again, mints for its own account
  (`cloud.tokens`), applies and revokes. Its parent key is a secret of the lender's Worker.
- **Bootstrap.** The first trust rows and grants can't be approved over a federation that does
  not exist yet: they are granted like the first lease, as the initial stand-up, together with
  the lender's executor upload on a key that expires within a day. After it, the lender's
  long-lived key is deleted everywhere it is kept, CI included.
- **The trust key (built first, for runtime 0.3).** `federation = true` in `.pigeon/host.toml`
  (with `[buckets]`) makes the first apply set the Worker secret `TRUST_KEY` (ES256) and keep its
  public half at `_pigeon/trust-key.pub` in the data bucket; the key's id follows from the key
  (`spaces/core` `trust::key_id`). `pigeon trust-key` prints the `[[trust]]` row the other side
  pins. `[[trust]]` rows need `federation = true` (`spaces.host.federation`), and
  `spaces.federation::platform::rules_for` turns calls across platforms on only for such a home.
  The Worker keeps the assertion ids it has seen under `_pigeon/federation/seen/`.
- **Reads across platforms (built second, for runtime 0.3).** A federating space answers
  `POST /_pigeon/federation/token` (an assertion another platform's trust key signed, exchanged
  for a five-minute token) and `POST /_pigeon/federation/call` (`web.console.proposals` and
  `account`, as a `[[share]]` row allows, decided again on every call; the forward address is
  never in either). Every refusal answers exactly as the gate. The owner's console page reads
  each space an `[[accept]]` row names on a trusted platform and shows it under "Trusted
  spaces", read only. A lender forwards a `POST` under `/_pigeon/federation/` on a lease
  without a gate session (`spaces.names` 0.2.5), so a lent borrower is reachable: the lender
  must run a runtime with that change.
- **Approvals across platforms (built third, for runtime 0.3).** The space a change waits on
  names who else approves it in its settings: `approvers = ["owner:<space>@<platform>"]`, a
  platform its record trusts and that row's home space (`spaces.host.federation`). Trust alone
  lets no one approve. Where the reads say so, a waiting proposal under "Trusted spaces" carries
  "Approve with a passkey": the owner's passkey on their own console, bound to the platform,
  space, proposal and plan digest. Their Worker signs the decision
  (`identity.oauth::approval`, five minutes, with `TRUST_KEY`) and posts it to
  `/_pigeon/federation/approve`, which checks it (`approval_in`, the id seen once, an approver,
  the proposal still waiting with that digest), marks it approved by `<person>@<platform>`,
  audits it and hands it to the executor, which runs it as a local approval. A refusal takes
  the session alone. A lender has no console of its own yet, so it cannot be approved this way
  until it has one (F5).
- **Released as runtime 0.3.0** (bundle `sha256:35ec26d982a79875f488bfa287a42e8c1262d7ea5edb5ec63fd5dbf5da0ac1b3`,
  `runtime/releases/0.3.0/`) with the 0.3.0 command line. A host moves to it by proposing
  `runtime = "0.3.0"` and that `bundle` with a 0.3.0 `pigeon`; `federation`, `[[trust]]` and
  `approvers` are each a later proposal of their own.
- **A lender's console (runtime 0.3.1).** A lender with `console = true` serves the borrower's
  console on its own primary name: `/console/` (signing in there with the gate, enrolling with
  `pigeon enrol`'s code) and the Worker's own paths under `/_pigeon/`; the rest of the name is
  its site as before. Its executor is the same Durable Object, and the command line reaches it
  on the primary zone. `federation` no longer needs `[buckets]`: before buckets by role, the
  trust key's public half sits beside the ledger, as the lending key's does. So the first
  lender moves to the executor without moving its buckets.
- **Each lease's own copy address (runtime 0.3.2).** A lease's `[lend."<name>"] forward_to`
  in the lender's settings may be a literal address of its own, or `${FORWARD_TO}` for the
  lender's. Either way the lender's plan adds it as a forward destination, waits on it until it
  is verified, and keeps it while a lease copies to it. The addresses live in the space's own
  settings, never in this repository.
  From runtime 0.3.4 a copy may go to another lent name's address (its lease receives it as
  any mail for it); a copy to the lease's own name is refused, as it would come back.
- **Open question 10 is answered for this pair only**: `Rules::across_platforms` turns on for
  exactly one trusted platform each side. Leases across platforms, still refused in the pure
  decision, are the lend protocol's (its own Ed25519 key); folding its key into the trust row is
  later work.

N1, the crate gaps:
- **`web.routes`**: a space whose only zone is borrowed can be planned (today the primary must be
  owned): the borrowed name serves as its primary until an owned zone is added, and stays served
  afterwards (a redirect or the site, the space's choice).
- **`spaces/core`**: an id may be a lent name (`first-second`), checked as a borrowed name of its
  own record; the id never changes when zones are added, and a zone never becomes the id.
- **`spaces/names`**: `create`: generate a name and write a new borrower record whose id is that
  name, in one step with the grant; `for = ["mail"]` stops being refused and means `mail@` at the
  name; the lender's mail steps above; `LeaseTable::forward_mail(recipient)` answers the borrower
  for `mail@` (and `mail+tag@`) at its name, and nothing otherwise, exactly as for an unknown
  name.
- **`spaces/plan`**: a borrower plan in another account than the lender's: the borrower's steps
  name no zone, the lender's steps run in the lender's account, and each side's ledger keeps its
  own.
- **`email/receive`**: a message handed over by a lender (raw, over HTTPS, with the origin key)
  takes the same path as one from Email Routing; the domain is the lent name.
- **`web.routes` and `spaces/names`**: `face = "gate" | "site"` per zone and per borrowed name,
  `gate` by default; the lender's forward answers the gate for a `gate` lease and for any unknown
  name, and forwards the gate's endpoints only for a lease.
- **`spaces/federation`**: peers address the space by its id, the lent name; nothing it sends
  carries the zone it adopts later unless the space says so.

## H: hosts as data

Decided 2026-12-05 (design.md, "The runtime: hosts as data"): the two hosts' code moves into
this repository, pure parts into `capabilities/`, I/O into `runtime/`, and each space's
repository keeps only `.pigeon/` (record, host settings, site), its content and its docs. The
lender's executor (N7) is built once, in the runtime, rather than copied a second time into its
host; N7 resumes at H6.

| Phase | Where | What | Done when |
|---|---|---|---|
| H0: the boundary | this repository | `runtime/`, a workspace of its own, excluded from the root; `xtask check` refuses a pure crate depending on it and checks its crates' names, READMEs and changelogs; CI builds it; design.md's section | `cargo xtask check` and the runtime's CI pass with three empty crates |
| H1: the pure parts, as they are | `capabilities/` | The hosts' duplicated pure code, merged once and taken by both hosts in place of their own (table below), with no change in behaviour | both hosts' tests pass on the moved code; their plans against the live accounts show no change |
| H2: machines | `capabilities/` | The account read, the run and the executor become `kit::machine` machines asking for Cloudflare calls and object reads; their fixtures are transcripts | the executor's tests run without a network, refusals included |
| H3: the runtime | `runtime/` | The Worker (fetch, mail, cron) and `pigeon`, from the hosts' runtime code with every host-specific line made data; record and settings read at run time, not by `build.rs` | one bundle serves both hosts' fixtures; `pigeon plan` in each repository equals its host's own |
| H4: host settings as schema | `spaces/core` | `.pigeon/host.toml`: one type for every host, the union of both, with `runtime` and `bundle` | both hosts' settings read; the old `host/host.toml` converts by a command |
| H5: the borrower cut over | its repository | Two approvals (its live executor reads proposals with the old format): a Worker of its own that reads both formats, then the released bundle | its plan shows no change on the released bundle; its console, mail and lease answer as before |
| H6: the lender cut over, N7 resumed | pigeon-fly's repository | One apply on its long-lived key: the released bundle with its executor and parent key, the federation endpoints, its record as `home` with trust and grants (N7's bootstrap) | a lender change approved on the borrower's console applies on a minted key; the long-lived key is deleted |
| H7: the hosts' code goes | both repositories | `host/` deleted; CI is `pigeon check` (the record and settings hold, the pin resolves) | each repository holds no Rust |

Status (2026-12-05): H0 to H5 and H7 are done, and H6's cut-over: both spaces run runtime 0.1.0
(`runtime/releases/0.1.0`) and their repositories hold only `.pigeon/`, their content and docs.
The borrower moved in two approvals: the runtime with its space built in (`PIGEON_BAKED_*`,
proposed by its old host), then the release with `PIGEON_SPACE`. The lender moved by one
bootstrap `pigeon apply`, the Worker upload alone. Learned on the way: a run inside the
approval's request is canceled when the request is (the lender's forward was, after 7 s), and
the proposal stayed `running`; from 0.1.1 the cron runs every approved proposal, and marks a
run that stopped failed. Left of H6, with N7: the lender's console and executor (its parent
key), the federation endpoints, its record as `home`; then the long-lived key is deleted.

Where the hosts' code goes:

| The hosts' code | Destination | Tier |
|---|---|---|
| The Cloudflare client's requests and answers | `cloud.cloudflare` (new, as data, like `cloud.digitalocean`) | pure |
| Sending them | `runtime/transport` | runtime |
| The account read | `cloud.cloudflare` (`seen`: the answers as `spaces.plan`'s `Account`; a provider may use a part, not the other way round), a machine from H2 | pure |
| The host's plan: host steps, publish, leases, the bundle check | `spaces.plan` | pure |
| The run: authorization, bundle by hash, the Worker's own upload last | `spaces.plan` (a machine from H2) | pure |
| The executor and proposals: mint, read, plan again, check the digest, apply, revoke | `cloud.tokens` (`used`: a minted token's record, a run's outcome, lifetimes, the parent key) and `spaces.plan` (`host::proposal`: the inputs, the account; `host::run`: the approved-plan check); the loop a machine from H2 | pure |
| The site's build, its manifest and the publish diff | `site`, `content.manifest` | pure |
| Record and settings: parse, check, resolve, the offer, peers, the lease table | `spaces.core` (`Record::substitute`, `lent_host`), `spaces.catalogue` (`inline`), `spaces.names` (`stand_in`), `web.routes` (`Compiled::digest`), `spaces.plan` (`host::Location`); `host.toml` itself at H4 | pure |
| Lending and borrowing: the lease table, forwarding, origin signatures, the gate | `spaces.names` (`lend`: the lease table and its origins, the lender's answers and mail handover, signed requests, the borrower's check), `web.routes` (`gate`), `identity.passkeys` | pure |
| The console: enrolment, sessions, passkeys, proposals and runs, the page | `web.console` (`host`: paths, object keys, records, who, replies, the page), `identity.passkeys` (`enrol`), `web.routes` (`gate::session_cookie`), `cloud.tokens` (`proposal`: the kept proposal, the lock); its handlers, over the objects, a machine from H2; `approvals.cards` once proposals are approvals (H5) | pure |
| The console's objects, replaced conditionally | effects named by `buckets.core`; executed by `runtime/worker` | both |
| Mail handed over or routed | `spaces.names` (`lend::lent_recipient`, `copy_to`); `email.receive` for the index keys and content types, moved at H5 and H6: it is inline in both live Workers, so a new version of it changes their plans' digests, and the borrower's live executor would refuse every proposal; driving `Large` against the bucket is the runtime's (H3) | pure |
| Serving routes and the site | `web.routes` (`resolve`, `gate`), `web` (`serve`: a served path as the object it reads, the fallback content type); each host's own answers (its gate, its version path, its CSP) its settings at H4 | pure |
| The Worker's entry, bindings and cron; the command line; HTTP; the OS's randomness | `runtime/worker`, `runtime/cli`, `runtime/transport` | runtime |

## R3: a space's buckets by what they may serve, and runs without a cron

Decided 2026-12-05 with the borrower's owner, who stands up a second space beside the first and
retires the first after (a rename in place would make one apply delete the console's state on
the executor being replaced). What changes in this repository; the space itself is data.

**Buckets by role.** A host's buckets are named by what may be read from them, and the Worker
holds each under a binding of that role, so a path that may not read a bucket has no handle on
it, whatever a bug in resolution does:

| Binding | Bucket | Holds | Read by |
|---|---|---|---|
| `SITE` | `<space>-public-site` | the public site's build, nothing else | the public serving path, and nothing else |
| `GATED` | `<space>-gated-site` | a site served only behind the gate or an `[[access]]` row | the serving path, after the session check |
| `DATA` | `<space>-data` | `mail/` (`email.receive`'s keys under it), `_pigeon/` (ledger, manifests, uploads, the console's records), `_pigeon/stage/` | mail, the console, the executor |
| `AUDIT` | `<space>-data-audit` | `approvals.audit` records, `YYYY/MM/DD/<ms>-<id>.json`, under a bucket lock | written by the executor; never served |

- `.pigeon/host.toml` names them in `[buckets]` (`public`, `gated`, `data`, `audit`) and the
  audit lock in `[audit]` (`retention_days`, absent: kept forever). With `[buckets]`,
  `mail_bucket`, `[ledger]`, `[manifest]` and `[uploads]` are not written: they follow from
  `data`. Without it the settings read as before, and a host on them plans exactly as before.
- A record site's bucket is `public` or `gated`. `check` refuses a site in `public` that any
  route serves behind the gate or an `[[access]]` row, and a site in `gated` that a route serves
  in public: which bucket a site lives in is what it may be served as. One site per bucket (a
  site's keys are its paths).
- The plan makes every bucket `[buckets]` names, and a new step, `lock_bucket`, sets the audit
  bucket's lock rule (R2's bucket lock: no object in it overwritten or deleted before its age,
  or ever). The account read reads that rule, so a rule changed outside pigeon is planned back.

**Names carry the space.** A space named by its lent name gets its id as its Worker
(`worker_for`), and its buckets `<space>-…`, so the account says which space each thing is.
Its workers.dev origin then shows the name; it still answers only the lender's signed
requests. The neutral `space` the first borrower took is still accepted.

**The executor in a Durable Object.** The first platform's *Approver*, in the runtime: a SQLite
Durable Object class `Executor`, one per space (`idFromName(<space>)`), bound as `EXECUTOR`.

- Approving records the decision and enqueues the proposal's id with the object (`INSERT OR
  IGNORE`, an alarm in 0 s), and returns. The alarm runs the queue oldest first. One object and
  alarms that never overlap are the lock: the R2 lock object goes.
- A proposal found `running` when an alarm starts died with the last one: it is marked failed
  ("the run stopped: read the account before proposing again"), never run twice.
- After a run the alarm reads the account again for the snapshot; it re-arms itself hourly for
  the sweep (minted tokens live minutes), the snapshot and clearing what expired. The cron goes.
  (Nothing in the runtime set it: the first borrower's came from its old host's bootstrap.)
- The upload carries the class's migration (`new_sqlite_classes = ["Executor"]`, tag `v1`):
  `upload_worker` names the binding and the tag, and the account read keeps each script's
  `migration_tag`, so the migration is sent once. SQLite Durable Objects are on the Workers Free
  plan.

**Audit.** Each decision (approved, rejected) and each run's end is one `approvals.audit`
record in `AUDIT`: who, which proposal and digest, the steps' names, the tokens' ids, the
outcome; never a value. A failure to write it is logged and does not stop the run.

| Phase | What | Done when |
|---|---|---|
| R3.1 settings (done) | `spaces.core`: `[buckets]`, `[audit]`, the Worker named after the space; `spaces.host`: the site's bucket checked against its access | the two live hosts' settings read and plan unchanged |
| R3.2 plan (done) | `spaces.plan`: the host's buckets, `lock_bucket`, the executor object on the upload; `cloud.cloudflare`: the lock call and read, bindings by role, the Durable Object binding and migration | a plan for a space with `[buckets]` from an empty account, and again once applied |
| R3.3 runtime 0.2.0 (done) | `runtime/worker`: bindings by role, `Executor`, no cron, audit records; old settings still served by `SITE`/`MAIL` | the console tests run on the queue; a release with its digest |

Found on the way: nothing in the runtime ever set a cron trigger; a space's `*/10` came from the
host bootstrap that H7 removed, and so did the console's first `STATE`, `LOCK` and `ENROL`. The
CLI's `pigeon enrol` now does the last three for a space with a console: it writes the empty
state and the free lock to the ledger's bucket when they are absent, and puts a fresh enrolment
code as the Worker's `ENROL` secret, printing it once. A space on runtime 0.2 runs approved
proposals from `Executor`'s alarm, armed by the approval itself and by the owner opening the
console; the hourly tend (clearing, sweeping, refreshing) runs from the same alarm.

## C: the console and the gate in the site's look

Decided 2026-12-06 with the owner, from the design mock-ups made in a session ("Pigeon console
design", https://claude.ai/artifact/8uysm1PWp1Vx8Bfpd3pqkV: the console's approvals and the gate's
three states). Once this section exists it wins where the two differ.

The console (`web.console`'s `host` page) and the gate (`web.routes::gate`) are drawn in
neutral greys, apart from the site. They move to the site's look: `web`'s tokens (one pink
accent, `#B03A6A` light and `#E07FA8` dark; Inter, with a monospace face for ids, digests and
commands; 6px corners and 3px tags; the dotted field), light or dark by the browser's
preference. As in S, the crates carry no space's words or pictures: what names a space comes
from its record, and the mark is a file the host serves.

**The console** is one page: a top bar (the mark and the wordmark; a green dot that says
"Signed in with passkey" on hover or focus; the space switcher on the right, a menu that opens
on All spaces), then Approvals, "Waiting for you": the cards waiting across every space the
person reaches, stacked, each naming its space. A card is approved in place: Approve with
passkey turns its last row into "Confirm with your passkey" with the full digest and Cancel
while the browser asks, then Approved and what happens next; Refuse shows Refused, nothing
changed, with Undo. A card a delegate approved under a grant shows who approved it, under which
grant and when it runs, and offers only Stop it. The cards cover every kind `approvals.cards`
renders: a proposal from the CLI; a change with its before and after; a secret, its value
hidden ("it changes"); a landing with one of two slots filled; a share that needs both spaces'
owners; a destructive change, marked; a delegated decision held before it runs.

**The gate** keeps its words and ids ("Sign in with a passkey", "Have an enrolment code?",
"Enrol", and one failure, "Not signed in.") on the dotted field with the mark and one heading,
"This site is private.". It still names no host, space or person.

**What holds.** Nothing inline: every rule is in the one style sheet each already serves
(`host::CSS`, `gate::CSS`), and the card's states are classes the one runtime script sets
(`host::js`, which already runs the passkey's begin and finish); no capability ships a script.
The gate stays byte-identical from a lender and its borrowers, so a lender and the spaces it
lends names to move to a new `web.routes` together. Each crate whose drawn HTML changes fails
the previous tag's fixtures, so it moves with a breaking entry and its migration.

| Phase | What | Done when |
|---|---|---|
| C0: decide | the open questions below, answered here | each has an answer in this section |
| C1: `web` | the site's tokens as the default theme, light and dark, by `prefers-color-scheme`; the shared rules both pages use (label, tag, chip, the dotted field, the hatched frame) | fixtures pass; minor |
| C2: `web.blocks` | `approval_card` redrawn as the stacked card: space, title, capability, summary, diff, approvers' slots, destructive, digest, actions, and its states (`data-state`: waiting, signing, approved, refused, held) drawn in markup and shown by CSS; `ApprovalCard` gains `capability`, `approvers`, `delegated` and `never_delegated` (serde defaults) | a fixture per kind above, light and dark; 0.4.0, breaking |
| C3: `web.console` | `approvals.cards::Card` mapped to `ApprovalCard` here, so `web.blocks` reads no other domain's part; `render::switcher` as the menu, All spaces first; `host::page` and `STYLE` as above; `host::js` switches a card's state around the passkey's begin and finish | the host's page fixtures; 0.3.0, breaking |
| C4: `web.routes` | `gate::HTML` and `STYLE` as above; `SCRIPT` and the ids unchanged | the gate's fixtures; 0.3.0, breaking |
| C5: `site` | the `console` variant's `console.css` and `index.html` to the same top bar and cards, from C1 and C2, so the runtime's console matches when it replaces the host's page | its console fixtures |
| C6: release | `cargo xtask check`, `xtask graph`, the previous tags' fixtures, `xtask record --check`; the changelogs; the host pins the commit (R1) | CI passes on the pinned commit |
| C7: pigeon-fly | its host serves the mark (and the fonts, if C0 keeps them) under `/_pigeon/console/` and `/_pigeon/gate/`; the pins move, the lent names' gate with them; plan and apply, approved on the new card | screenshots of the console and the gate agree with the mock-ups, desktop and phone, light and dark |

C1 comes first; C2 and C4 can be built side by side; C3 waits for C2; C5 waits for C1 and C2;
C7 waits for C6.

**C0, answered** (2026-12-06, building C1 to C6):

1. Fonts: the system's. `look` names Inter first, then the system's sans-serif, and a
   monospace stack; nothing is fetched, so neither CSP changes and C7 serves no font.
2. The host's page keeps all of today's below the approvals, under "This space": State,
   Trusted spaces, Passkeys, Minted tokens and Proposer keys, and Decided (closed proposals)
   between. Sign out is in the top bar.
3. The ceremony page stays as it is; a headless space still approves there. Its restyle comes
   with the site variant's next change, not here.
4. No mark yet: `Reply`'s body is text, so the top bar draws a wordmark from the console's host
   name (`View::name`, the part from its first dot in the accent). The gate has no mark and no
   wordmark: it names nothing. A mark the host serves is C7's or later.
5. Not needed yet: the host's page draws the plan's proposals (`ProposalView`) and its trusted
   spaces' waiting ones, not `approvals.cards`, so `web.console` maps no card. The mapping
   comes when the runtime's console replaces the host's page (C5's variant).

**Built** (2026-12-06): C1 `web` 0.3.1 (`look`: `look_css!`, `LOOK_CSS`); C2 `web.blocks`
0.4.0 (the stacked `approval_card` and its states; fixtures for a CLI proposal with a diff, a
landing with one slot filled, a destructive change never delegated, and a delegated decision
held); C3 `web.console` 0.3.0 (`host::page`, `host::js`, `host::STYLE`; `View` gains `space`
and `name`); C4 `web.routes` 0.3.0 (the gate); C5 `site` 0.2.2 (the console variant's CSS and
script; its markup is unchanged); C6 runtime 0.3.8 (`runtime/releases/0.3.8`). C7 done the same day: the three hosts pin runtime 0.3.8 and each
applied it, approved with the owner's passkey; the gate is byte-identical on the lender and its
borrowers.

**Open (from C7), fixed by D1.** A release that moves an inline capability's version (`site` 0.2.1 to 0.2.2
here) cannot be proposed in one step: the live Worker plans the proposal with its own catalogue,
and `UploadWorker`'s `inline` (`site@<version>`, under its module digest) differs from the new
command line's, so the console answers 409. C7 took two proposals per space: the first from the
command line of the Worker's version, with the new pin (the new bundle uploaded), then one from
the new command line (the new `inline` and the site's styles). The fix belongs in the runtime:
the Worker plans the upload with the inline versions of the bundle it uploads, checked against
the pinned digest, so one proposal, still approved as the Worker computes it, is enough.

## D: one proposal per release, figures, and the console on a phone

Decided 2026-12-06 with the owner, after C7. Three fixes, each released as runtime and rolled out
on the owner's passkey.

**D1, one proposal per release.** A space's Worker plans a proposal again before it keeps it,
with its own compiled code. The plan's `UploadWorker` names the capabilities the uploaded Worker
runs inline (`site@0.2.2`) under its module digest, so a release that moves one of them never
plans the same in the old Worker as in the new command line, and the console refuses it (409).
C7 took two proposals per space. The fix: a release says what it carries, in the bundle a host
already pins.

- A release folder may hold a third module, `release.json` (`{"version", "inline": {name:
  version}}`), uploaded as a text module that nothing imports. The pinned digest covers every
  module's name and bytes, so the pin covers it: no new root of trust.
- The Worker, given a proposal: checks the bundle's modules against the host's pin (`bundle` in
  `.pigeon/host.toml`; today only the command line checks it), and, when the bundle carries
  `release.json`, plans the upload with the inline versions it names in place of its own. It
  still computes the digest itself and refuses any other: the passkey approves what it planned.
  A capability whose options changed between the versions still plans by the old Worker's
  rules; such a release says so in its changelog and keeps two proposals.
- `pigeon release-json` prints the file from the command line's own build (it links what the
  Worker links), and a test holds each release folder's `release.json` to it.
- Runtime 0.3.9 brings the Worker's side and ships as two modules, as before: 0.3.8's Workers
  accept nothing else, and it moves no inline version, so it rolls out in one proposal. From
  0.3.10 every release ships `release.json`.

**D2, figures.** One host's blog posts embed 95 images as raw HTML
(`<figure><img><figcaption>`); `prose` shows raw HTML as text (design.md), so the posts show the
tags and no image. The images themselves are built and published. Raw HTML stays text. Instead,
`web`'s Markdown draws a titled image alone in its paragraph as a figure: `![alt](src "caption")`
is `<figure><img src alt loading="lazy"><figcaption>caption</figcaption></figure>`. An untitled
image, or one that shares its paragraph, renders as before, so no page that builds today
changes. The site's base styles draw the figure. The host's posts are converted by a script
(alt, src and caption kept; width and height dropped).

**D3, the console on a phone.** A plan line's text is a bare grid item with no wrap, so a long
word (a trust key, a digest) runs out of its card. Each line's text gets its own element, which
wraps anywhere (`overflow-wrap: anywhere`, `min-width: 0`), and the label column narrows on a
phone. Checked at 390px, light and dark.

| Phase | What | Done when |
|---|---|---|
| D1 | runtime 0.3.9: the Worker checks the pin and reads `release.json`; `pigeon release-json`; the release test | released; the three spaces on 0.3.9 in one proposal each |
| D2, D3 | runtime 0.3.10 (`web` and `site` for figures, `web.console` for the lines), with `release.json` | the three spaces on 0.3.10 in one proposal each: D1 proven |
| D4 | the host's posts as figures | the posts show their images and captions |

**Done** (2026-12-06): D1 runtime 0.3.9 (spaces.plan 0.5.2, spaces.host 0.2.3), each space on it
in one proposal. D2 `web` 0.3.2 and `site` 0.2.3, D3 `web.console` 0.3.1, released as runtime
0.3.10, the first release with `release.json`: each space proposed it in one step, accepted by
its 0.3.9 Worker and applied on the owner's passkey, so a release that moves `site` no longer
takes two. D4: the host's 95 raw `<figure>`s converted by a script to `![alt](src "caption")`
(43 captioned, so figures; 52 images), one caption's link moved to its own line, and applied
with 0.3.10.

## E: a borrower's own zone (N6)

Decided 2026-12-06 with the owner. A space named by a lent name (`home-a.example.test`, borrowed
from a lender) takes a zone of its own (`example-b.test`) in its own account. This is N6 of
Rollout 2, with the owner's choices:

- **Web.** The own zone is primary and serves the space's site in public (the public bucket,
  `face = "site"`); `www` redirects to the apex. The lent name serves only the console, at its
  root: `/` behind the gate, `/console/` redirecting to `/`. The host is unchanged, so the
  passkeys (whose RP ID is the lent name) keep working. The gated site is no longer served; its
  bucket stays, since a plan never deletes.
- **Mail.** One store and one forward. `mail@` the lent name keeps today's path: the lender's
  email event hands it over signed (`POST /_pigeon/mail`) and sends a copy to the owner's
  forward address (`[lend."<name>"] forward_to` in the lender's host settings). Every address at
  the own zone (Email Routing's catch-all, MX, SPF, DKIM) reaches the space's Worker directly; it
  stores the message in the same data bucket (`mail/`), then forwards it to the same address,
  which the owner verifies once as a destination in the space's account.
- **Out of scope.** Freeing the zone where it is served today (another platform's custom domains
  and Email Routing) is the owner's; the space's applies are coordinated after it, domains first,
  then mail.

What blocks it today, each with its fix:

1. **The plan.** A borrower's host refuses an own zone's steps (`unsupported(Carries::Borrower,
   ..)` refuses `AttachDomain`, DNS and Email Routing; `a_borrower_does_not_carry_a_zones_steps`).
   A borrower that owns a zone carries them, as a lender does; one that owns none still refuses
   them.
2. **The Worker.** It chooses one mode per space (`carries`: a `[lender]` makes every request
   need the lender's signature, and the email event rejects every message). It decides per host
   instead: a host in an own zone is served by the route table and its mail is accepted, stored
   and forwarded; the lent name stays signature-only, and its mail arrives only by handover.
3. **The console's page.** The Worker serves it at a fixed `/console/`. On a lent name that no
   route serves a site on (the site being on the space's own zone), the page is at `/` instead,
   and `/console` and `/console/` redirect there; nothing to set, so the console moves when the
   site does.

And the N6 checklist: canonical links, the feed, the sitemap and forwarded mail name the own zone,
never the lent name; nothing served on the own zone links to the console.

| Phase | What | Done when |
|---|---|---|
| E1 | `spaces/plan`: a borrower carries its own zone's steps (domains, DNS, mail) | fixtures: a borrower with a zone plans domains and mail; one without still refuses them |
| E2 | the Worker by host: own-zone web and mail (store, then forward); the lent name unchanged | native tests: an unsigned request on the own zone is served, on the lent name refused; own-zone mail is stored and forwarded |
| E3 | the console's page at `/` on a lent name that serves no site | the console answers at `/` on the lent name; `/console/` redirects there |
| E4 | the N6 checklist, as tests on the built site and on forwarded mail | no output on the own zone names the lent name |
| E5 | runtime release, then the space's record and settings (the zone, the public site, the console's mount, the mail options and forward address) | one proposal per space; applied after the owner frees the zone: domains, then mail |

**E1 built** (2026-12-06): spaces.plan 0.6.0 (`Carries::BorrowerWithZone`), spaces.host 0.3.0
(`carries(record, settings)`). A borrower whose record names a zone plans the zone's domains,
`www`, Email Routing with the catch-all to its Worker and the forward destination, and nothing
in the lender's zone; one without a zone still refuses them. The Worker still answers such a
space as a borrower, signature-only, until E2; nothing is released until E5.

**E2 built** (2026-12-06): the runtime Worker decides per host. A borrower with a zone serves its
own zone's hosts as a lender does (the route table, public caching, the site's 404, no lease
table) and takes their mail by Email Routing (stored, then forwarded); its lent name and its
workers.dev address stay signature-only, and the lent name's mail arrives only by the lender's
handover, stored and never forwarded again (the lender sends the copy). A borrower without a
zone, and a lender, answer as before. Not released until E5.

**E3 built** (2026-12-06): spaces.host 0.3.1 (`Space::console_page`). A borrower's lent name
that no route serves a site on has the console at `/`, the gate there before sign-in, and
`/console` and `/console/` redirecting to it; the passkeys' name is unchanged. A lender's
console, and a borrower's whose lent name serves its site, stay at `/console/`. `pigeon propose`
names the page. Not released until E5.

**E4 built** (2026-12-07): three tests hold the checklist. spaces.host: a borrower with a zone
has its site's canonical base on the zone's apex, and the lent name mounts no site. site: under
a canonical base every absolute link the build writes (canonical links, feeds, the sitemap,
robots.txt) is on that base, the XML namespaces aside. The Worker: mail to the zone is kept
under the catch-all and forwarded with a loop header naming the space's id, not the lent name;
mail to the lent name is not taken by the email event (it arrives only by the lender's
handover). No code changed.

**E5 under way** (2026-12-07): runtime 0.3.12 carries E2 and E3. The space's record and settings
(the zone as primary, the site in the public bucket with the apex and www, mail by catch-all and
forwarded) wait on a branch of the host's repository until the zone is free of its current host;
then the domains, and after them the mail, apply in proposals the owner approves.

**Status read** (2026-12-07, runtime 0.3.13): a proposer key also reads
`/_pigeon/console/status`: the answering Worker's runtime version and route table, when the
account was last read, and the newest proposals with their outcomes. `pigeon status` prints it
against the repository's pins, so a rollout or an apply can be seen through without a session
or a token in the space's account.

## HL: headless spaces

A space federating with another platform whose changes are approved only from there: its owner
signs in on the other platform's console, not on one of its own (design.md, "The console, per
space"). Before, `console` was all or nothing: `false` also took the executor and the
federation endpoints away, and a borrower without a console answered nothing at all, its site
and its lender's mail handover included.

**Built** (2026-12-09; spaces 0.5.0, spaces.host 0.4.0, runtime 0.4.0, not yet released):

- **The setting.** `console` in `.pigeon/host.toml` is `true`, `false` or `"headless"`
  (`ConsoleMode`; anything else is refused). Headless runs the proposal queue, the executor and
  federation's endpoints, and no page: `runs_executor`, `serves_console_page`, `headless`. It
  needs `federation = true` and at least one of `approvers`. A borrower on the runtime with no
  console is refused: it would serve nothing.
- **The record.** Each approver's platform is trusted (`[[trust]]`, as for any approver) and each
  approver is shared `web.console.proposals` (`[[share]]`, person `owner`, app `console`), so
  their console reads what they approve. No site is served behind the gate (a gated face, an
  `[[access]]` row, the gated bucket): a headless console signs nobody in, so nobody could read
  it.
- **The Worker.** No owner's route answers and no session is ever one; the gate's endpoints
  answer as the lender's decoy does for a name never given; a lender's own name answers only
  federation's and a proposer's paths. A proposer's request or a federated call that is answered
  arms the executor's alarm, which no page will. Remote approvals (`/_pigeon/federation/approve`)
  are taken and run as before.
- **The lock-out guard.** A console with a page refuses to approve, with its own passkey, a
  proposal whose settings are headless. Its approvers approve that proposal from their own
  console, so the remote path has worked once before the page goes.
- **The command line.** `plan`, `propose`, `status` and `trust-key` go through a headless console
  as through one with a page; `enrol` is refused (no passkeys of its own).
- **Proposer keys across platforms** (identity.oauth 0.1.2, identity.passkeys 0.1.2,
  spaces.federation 0.1.3, web.console 0.3.3, approvals.audit 0.1.3, runtime.transport 0.1.5).
  A headless space has no page to make a proposer key on, so an approver issues it. `pigeon
  proposer-key new [--label …]` makes the key on the proposer's machine, prints it once (kept as
  `PIGEON_PROPOSE_KEY`) and prints a request, `pigeon-proposer:v1:<space>@<platform>:<key
  hash>:<label>`: only the key's SHA-256 ever leaves. The owner of an approving space pastes it
  into their console under the trusted space and confirms with their passkey
  (`/_pigeon/console/remote/proposer/{begin,finish}`); their Worker signs a
  `pigeon-proposer+jwt` with its trust key and posts it to `/_pigeon/federation/proposer`
  there. The space checks it against its `[[trust]]` rows, takes its id once, and keeps the
  record by the hash only if the owner is one of its `approvers` (else answered as the gate);
  at most 8 keys are live at once, a hash kept already is refused, and each issue or revocation
  is an audit record (`proposer_key`). A revocation is the same ceremony naming the key's id
  (12 hex). The approver's console reads a space's keys by id with `web.console.proposers`,
  where the `[[accept]]` row names it and the `[[share]]` row shares it; a peer that does not
  answer it leaves the other reads as they were.

## Cutover: release, the spaces pin it, the old platform is retired

The spaces already run on the runtime (Rollout 1, Rollout 2, H). What is left is to stop
depending on anything else. Nothing is migrated from the old platform: no record, no run, no
site in an old template. Nothing runs side by side with it, and contract 1 is not spoken.

1. **Release**: tags or a registry (open question 2); the runtime is released with its bundle's
   digest, and the crates with their tags and changelogs.
2. **The spaces pin it**: each space (pigeon-fly, windy-glue, damp-jazz) moves its runtime pin
   in `.pigeon/host.toml` to the release and applies, approved with the owner's passkey.
3. **End to end**: two zones with the redirect, the blog paths, a private path; the console on a
   space's zone and a headless space through it; a lent name; a delegated import; an import from
   a Mac resumed across an upgrade.
4. **The old platform is retired**: once no space needs it, by its owner. Nothing here changes
   for it.

## Independence (2026-12-10)

pigeon-capabilities became a standalone replacement for the old platform. This change:

- **Docs reframed**: README, design.md and this plan describe the runtime as the host and the
  spaces as pinning it; `mapping.md` became [lineage.md](lineage.md), a record of which old
  component each crate supersedes. The code derived from the old platform was relicensed MIT by
  its owners.
- **Compatibility code deleted**: contract 1 (`kit::wire`'s v1), the record migration
  (`spaces.core`'s `migrate`), resuming old runs (`email.import`, `buckets.import`), and the
  old-template converters (`site::convert`, with the CLI's `convert`).
- **Names**: the old platform's domain became `pigeon.fly` (`ci@`, `land@`, `ai-agents@pigeon.fly`).
- **Kept that way**: an `xtask check` rule refuses references to the old platform's crates
  outside `docs/lineage.md`.
- **Released** as runtime 0.5.0.

## B: bucket imports, hosted

Proposed 2026-12-10. `buckets.import` 0.2.0 is pure and tested, but nothing runs it. Runtime
0.5.0 runs only `email.receive` and `site` inline, no space selects it, and the console can't
start, show or stop a run. This plan takes it from a crate to a run that the owner approves,
watches and stops. The Worker leads and the CLI follows, as for `email.import` (design.md,
open question 3).

**Where a run lives.**

- **Stepping:** a second SQLite Durable Object class, `Importer`, one per space
  (`idFromName(<space>)`), bound as `IMPORTER`. Its alarm steps `Run<Import>` for a bounded
  slice, saves the snapshot at each `checkpoint` effect and re-arms. The executor stays free
  for proposals, and one object with alarms that never overlap is the lock, as for `Executor`.
- **The content index:** the `Importer` object's own SQLite holds it: one row per source key
  (ETag, size, SHA-256, BLAKE3, kind, flags) plus the runs and their snapshots. D1 is not a
  resource `cloud.cloudflare` plans, and the index serves one space.
- **The destination:** a fifth bucket role, `CONTENT` (`<space>-content`, `[buckets] content`).
  Superseded by B10: imports go into the data bucket, and `content` is optional.
  It holds `blobs/`, `quarantine/` and `ingest/runs/`, and nothing serves it. `DATA` keeps the
  console's records.
- **Staging:** an object up to 16 MiB (`SINGLE_MAX`) is staged in memory. A larger one is
  streamed from the source through SHA-256 into `ingest/stage/<run>/` in parts
  (`transfer.multipart`), then copied part by part to its blob key and deleted. The source is
  read once; the extra writes stay inside R2. This must be measured against the Worker's
  memory and the alarm's CPU limits in B4.
- **Source keys:** the source's access key is a Worker secret named by the selection's options
  (`${…}`, `spaces.core` record), entered with the passkey (B2). It is never in `job.json`, a
  snapshot or a line.

| Phase | Where | What | Done when |
|---|---|---|---|
| B0: the crate, ready to host (**done**) | `buckets.import`, `email.import`, `content` | The job's space is `space` on the wire, not `instance`, in both imports (breaking: both 0.3.0; no run exists to migrate, and a schema 2 snapshot is migrated to schema 3). A `stop` write (effect `update`, the least a write may declare: it only narrows; the subject is `{space, run}`) and `Import::stop_now`, which ends the run `stopped` after the object in hand, as `stop_at_ms` does. `status.json` recorded at each flush, not only at the start and end. Rule 4 of `content::decide` settled: a stored object with no `x-amz-meta-sha256` is a `conflict` (`unattested`), written to `quarantine/`, never over the blob (`content` 0.1.1). The machine records `job.json` first | the crates' tests and transcripts pass with the new effects; `cargo xtask check` passes |
| B1: settings and the plan | `spaces.core`, `spaces.host`, `spaces.plan`, `cloud.cloudflare` | `[buckets] content`; the `Importer` class on the upload (migration tag `v2`, `new_sqlite_classes = ["Importer"]`, sent once); the offer carries `buckets.import` inline; a selection `[capabilities."buckets.import"]` (pin, `inline`, options with `${SECRET}` names) checked against the offer | a space that selects it plans the bucket, the binding and the migration from an empty account and again once applied; the three spaces plan unchanged without it |
| B2: secrets with the passkey | `web.console`, `runtime/worker`, `runtime/cli` | The console's secret write: a value entered on the ceremony page with the passkey, put as the Worker's secret for the slot a selection names, never shown or stored elsewhere; `pigeon secret set <capability> <slot>` (value on stdin) | the owner sets a source key; `pigeon status` and the console show the slot set, never the value |
| B3: capability writes as proposals | `approvals.core`, `approvals.cards`, `runtime/worker` | A proposal that carries a subject (`<space>:buckets.import.start`, the job typed) beside the host plans: a card from `approvals.cards`, the passkey bound to the subject's digest, the policy deciding the approvers. When approved, the executor checks it again (`approvals.core::executor::check`) and enqueues the run with `Importer`. The budget (writes, bytes, approved minutes) comes from the approval | approving a start enqueues one run, exactly once; a stale, expired or refused subject never runs; tested natively on the console's fakes |
| B4: the Importer host | `runtime/worker`, `runtime/transport` | `Importer`: steps the run in slices, keeps snapshots and the index in SQLite, and resumes with `decide_resume` within the space's pin. Effect handlers: `list` (`buckets.s3` requests sent by `fetch`, signed with the secret), `lookup` (SQLite), `stage` (memory or the parts above), `head`/`put` (the `CONTENT` binding: create-only, multipart, size and SHA-256 checked, `x-amz-meta-sha256` set), `write`/`record`, `checkpoint`, `sleep` (an alarm), `progress` | each `fixtures/runs` transcript replays against the host's fakes; a dry run and a real run of an example bucket give the lines and blobs the transcripts promise; a stopped Worker resumes after the last finished key |
| B5: status and stop in the console | `web.console`, `runtime/worker` | The space's runs: state, counters, rate and ETA from `checkpoint.json` and the progress effects, the report at the end, conflicts and failures listed. **Stop** (a signed-in session is enough: it only narrows) calls `stop_now`. **Restart** or **abandon** a run idle past 30 days. A start form that proposes B3's subject, with `check`'s answer (what it picks up, when it stops) before proposing | the owner starts, watches and stops a run from a phone; the stopped run continues from its checkpoint when started again |
| B6: release and rollout | `runtime/`, the spaces | Runtime 0.6.0 with `buckets.import` in `release.json`'s `inline`, and `compat.json` listing only itself (B1 changes the plan). windy-glue selects it with a `content` bucket and a read-only key to an example source bucket; first a dry run, then a real run; stop it, then resume it | the report's counters match the source listing; a second run over the same source records every object `unchanged`; pigeon-fly and damp-jazz plan unchanged |
| B7: delegated starts | `approvals.grants`, `runtime/worker` | Grants hosted: made, renewed and widened with the passkey; a delegate's approval held (15 minutes by default) and stoppable from the console; revoking with a session; the DigitalOcean preset (1 day, 3 uses, 1000 keys); `approvals.audit` records "decided for you by … under grant …" | a planner proposes and an executor delegate approves a start under a grant; the person stops one in its hold; a revoked grant runs nothing |
| B8: the CLI host | `runtime/cli` | `pigeon import`: a local folder or a bucket from a Mac, the same machine and snapshots, the same pin, writing to the space's `CONTENT` through the console's minted keys | an import from a Mac stops, the runtime is upgraded within the pin, and it resumes |
| B9: what the crate left | `buckets.import`, `content.archive`, `content.browse` | Archive members walked (`content.archive::plan`); `transform_links` acted on; BLAKE3 and SimHash computed by the hosts; a browse view of a run by its source paths | a zip's members are lines of their own, and a zip held whole is reopened |
| B10: imports into the data bucket | `spaces.core`, `spaces.host`, `cloud.cloudflare`, `runtime/worker`, `runtime/cli` | Settled 2026-12-10 by the owner: a space's imports go into its `DATA` bucket (`<space>-data`), not a fifth bucket. `[buckets] content` is no longer needed: without it the content bucket is the data bucket (`content_bucket()` falls back to `data`); naming the data bucket under `content` is still refused (one bucket, one role) and stays unnecessary. The plan adds no bucket and no `CONTENT` binding for it: the `Importer`, the console's runs and `pigeon import` use `DATA`. A selection of `buckets.import` is no longer refused for want of `content`. Mail already keeps its files in `DATA` at `blobs/sha256/…` with `x-amz-meta-sha256` (`pigeon_email::ContentRef::key`, the scheme `content::address` shares), so an imported object identical to a mail part is the same blob and is recorded `unchanged`; `quarantine/` and `ingest/` don't overlap `mail/` or `_pigeon/` | a space selecting `buckets.import` with no `content` plans no new bucket or binding; a run writes `blobs/`, `quarantine/` and `ingest/runs/` in `<space>-data`; a test with a mail blob already there records the import's copy `unchanged` (it has no `x-amz-meta-blake3`: rule 2 compares SHA-256 and size alone); nothing that lists or sweeps `DATA` touches those prefixes. **Cost:** an R2 key is scoped to a bucket, not a prefix, so a key that writes a space's imports also writes its mail and the console's records. This touches only `pigeon import` (B8: the person's own key; the deferred minted keys) and is noted there |

Order: B0 can go first on its own. B1 and B2 come before B3, B3 before B4, and B4 before B5. B6
releases B0 to B5 together. B7, B8 and B9 each follow B6 and are independent of each other.
B10 comes before B6's first run (windy-glue's) and F5; it is released in 0.6.1 if B6 goes
first, else in 0.7.0 with F.

Open, to settle in the phase named:

- **B4:** the alarm's slice size and the staging threshold, measured against the Worker's
  memory and the Durable Object's CPU limits on a real bucket.
- **B4:** how big a space's index may grow in one object's SQLite before it needs to be split
  (about 10 GB per object).
- **B6:** which space imports first, and from which source. windy-glue is written above
  because it holds the only console.
- **B7:** whether a grant's budget is per run or per day (`bytes_per_day`, design.md's example),
  and how the machine's `Budget` reads it. **Settled (B7): both.** The job carries its approved
  budget (`max_bytes`, `max_writes`, `max_minutes`), which `buckets.import`'s `start` declares
  delegable; a grant's limit on one bounds each run, or with `per_day` the grant's UTC day,
  counted from the jobs its approvals took that day (held or run; never stopped, refused or
  expired), reserved when the delegate approves. `RunBudget::of` gives the machine's `Budget`
  the job's values, under a grant no more than the grant's `max` on each.

Found on the way (B1): a job is never a dependency (the layer rule), so `spaces.host` does not
link `buckets.import`: the runtime passes its declaration to `offer`, as it does `site`'s and
`email.receive`'s, and `spaces.host` reads it only in its tests. The declaration has no options
of its own; the hosted selection's (`source`, `endpoint`, `region`, `bucket`, `prefix`, and
`key_id` and `secret` naming Worker secrets as `${NAME}`) are `spaces.host::import_options`,
added in `offer`. `Space::load` fills every `${NAME}` from the host's variables, so those two
are kept out of it. The runtime's own `offer()` does not pass the declaration yet: adding it
puts `buckets.import` in the next `release.json`'s `inline`, which is B6's to do once B4 runs
it. A Worker made from nothing gets both classes in one migration to `v2`.

Found on the way (B4): the staging threshold holds (16 MiB in memory, one object per run), but
the source is read in ranged `GET`s of 16 MiB rather than one stream, so a part is hashed and
put while nothing else is held. The slice is 20 s of wall time or 2000 effect batches, and it
never cuts a batch, so one `stage` or `put` of a multi-GB object can pass the alarm's default
30 s of CPU on its own: a stage resumable across alarms (the SHA-256 state saved) is still to
come, and `skip_over` leaves such objects out until then. The machine's snapshot keeps every
SHA-256 seen in the run (`seen`), so it grows with the run and is saved at every slice; a
SQLite value holds 2 MB, so the `Importer` keeps it in 1 MB pieces, but `buckets.import`
should bound `seen` (the index and the `HEAD` already answer a later duplicate) before runs of
millions of objects. R2's multipart completion takes no condition, so a large blob is
create-only only up to the `HEAD` before it; a single put is conditional and checked against
its SHA-256 by R2. A statement binds at most 100 parameters, so `lookup` reads 90 keys at a
time. `buckets.s3::list_objects` has no `start-after`; the host adds it to the query. The
runtime's `offer()` still leaves `buckets.import` out: passing its declaration changes this
build's `release.json` (`inline`), which then differs from runtime 0.5.0's released one
(`this_release_says_what_it_carries`), so it goes with B6's version, as B1 said. Until then a
Worker does not load a space that selects it.

Found on the way (B8): `pigeon import` steps `Run<Import>` in the CLI (`runtime/cli/src/import`)
with the Worker host's semantics: the same admission (a bucket source the selection names, the
space's content bucket), the same run files under `ingest/runs/<run>/`, create-only blobs
checked by a `HEAD` after, and the index updated from each manifest part. It differs where a
machine with a disk and a person at the terminal allow: a large object is staged in a file of the
run's folder (a folder's file is put from where it is), not in `ingest/stage/`; and a run whose
snapshot the space's pin no longer allows is refused (`decide_resume`'s `Drain`) unless the person
passes `--drain`, where the Worker drains it. The state is kept in the OS's per-user data folder
(`~/Library/Application Support/pigeon` on macOS; `PIGEON_STATE_DIR`), never in the repository,
whose `.pigeon/` is committed: per space an `index.jsonl` (no SQLite crate is a dependency) and per
run its record, job, snapshot and last checkpoint, each replaced whole. A snapshot is saved before
and after every batch that writes to the bucket and at least every second, so a run killed
resumes without writing or recording an object twice. Ctrl-C needs a signal handler, which the
runtime's `unsafe_code = "forbid"` and its dependencies (no `signal-hook`) do not give: `pigeon
import` starts itself again in a process group of its own holding its stdin; Ctrl-C ends the
parent, the pipe closes and the run calls `stop_now` (unix; elsewhere Ctrl-C kills and `--resume`
takes up the snapshot). A stopped run is continued as a new run from its checkpoint, as the
console's restart does.

Found on the way (B10): mail is not at `blobs/sha256/…` in `DATA` but at
`mail/blobs/sha256/…`: the Worker's mail bucket is `DATA` under `mail/` (`mail_prefix`), and
`ContentRef::key` is relative to it. So an imported copy of a mail part is a blob of its own at
`blobs/sha256/…`, not mail's blob (the row above says otherwise); nothing conflicts, the bytes
are kept twice. Deduplicating against mail would mean moving mail's blobs out of `mail/` (or
the importer looking there too), which is left for a later phase. Where a blob with mail's
metadata (`x-amz-meta-sha256`, no BLAKE3) is at the import's own key, rule 2 already compares
SHA-256 and size alone, and the copy is recorded `duplicate` (`in_r2`); `unchanged` is the
index's verdict, given by the next run. `spaces` 0.8.0: `HostSettings::content_bucket` answers
the data bucket without `content`, and `content_role` the binding (`DATA` or `CONTENT`) that
the Worker's `Importer` and console use. Checked that nothing that lists or deletes in `DATA`
reaches `blobs/`, `quarantine/` or `ingest/`: the console's and federation's sweeps list only
under `_pigeon/` (`console/…`, `stage/`, `federation/…`), mail lists and deletes only under
`mail/`, the executor writes and deletes in `DATA` only its own `_pigeon/` keys (a site's
publish deletes only in that site's bucket), no lifecycle rule is planned, and `pigeon import`
lists only its source.

**Deferred: keys minted through the console.** (Since B10 the content bucket is the data bucket, and an R2 token can't be narrowed to a prefix: a minted key would write mail and the console's records too. Settle before building it: a separate bucket for local imports, or a Worker route that takes the bytes instead of a key.) The console mints only Cloudflare API tokens for
its executor (`MINT_KEY`); nothing gives a proposer an R2 key. Until it does, the person supplies
an R2 access key for the content bucket in the environment (`PIGEON_R2_KEY_ID`,
`PIGEON_R2_SECRET`), never an argument, never written. The endpoint would need: a route a proposer
key calls naming an approved local run (a `buckets.import.start` subject approved with the
passkey, so no key is handed out without an approval); the executor minting, on `MINT_KEY`, an API
token with only `Workers R2 Storage Bucket Item Write` on the space's content bucket and an
expiry of the run's approved minutes; its S3 pair (the token's id, and the SHA-256 of its value)
answered once and kept by id only; and the sweep revoking it at expiry, as for the executor's own
tokens.

Left for later: the source's local prefix is not in the job (`SourceSpec::Local` has no prefix,
and `buckets.import` was B9's to change), so it is kept in the run's record and listed by the
host; it belongs in the job. The CLI's `Content` port, the S3 source's `list` and `read`, and the
effect handlers (`stage`, `put`, `write` with its indexing) repeat the Worker's
`runtime/worker/src/import`: they are to be one module in `runtime/transport` once both settle.
Live, unverified: R2 taking `If-None-Match: *` on `PutObject` and on `CompleteMultipartUpload`
(a 501 there is completed without it, create-only then up to the `HEAD`), the signed payload hash
checked, and an import from a Mac stopped, `pigeon` upgraded within the pin, and resumed.

Found on the way (B9): BLAKE3 is a pure port in `content` (no `blake3` crate is vendored),
checked against the official vectors; SimHash hashes shingles of three words with it. The
Importer hashes both while it stages (SimHash only for a text held whole, and only when the
job `fingerprints`) and sets `x-amz-meta-blake3`, so `decide`'s rule 2 compares both. `seen`
is bounded at 4096 values without a schema change: the `HEAD` answers a later duplicate.
Members are walked one level deep, from zips of at most 16 MiB held in the isolate beside one
member (32 MiB in all), at most 2000 members a zip, their lines held in the snapshot until the
zip's own line; this is `buckets.import` 0.4.0, breaking because a host must answer `open`. A
member that does not read is retried as any effect before it is recorded `failed`. Left:
`transform_links` (no crate defines the job's value or how a transform output is found; the
manifest's `Link`, `Strength` and counters are ready for it), nested zips and zips over 16 MiB,
and the console's run view does not show `content.browse::run_view` yet (the Worker would
read the run's manifest parts from `CONTENT` for a folder the page asks for). `pigeon import`
answers 0.4.0 the same way (a space pins `^0.4`; the check is the crate's version): it holds the
zip in the process beside the member in hand and reads it again from the source after a resume,
as the Worker does after a lost isolate; a folder's large file is hashed with BLAKE3 where it is.
It differs only in what a person can ask for: `--fingerprints` and `--reopen-kept-archives`
(not `all`), and archives are always kept (no flag sets `keep_archives` false). The duplicated
handlers grew with it (`Hashes`, `Held`, `open`, `stage_member`): still to be one module in
`runtime/transport`.

## F: imports for a headless space, approved through federation

Proposed 2026-12-10. Runtime 0.6.0 runs `buckets.import` in any space that selects it, but a
headless space (damp-jazz) can't use it: it has no page, so nothing there takes the owner's
passkey. Three things stop a hosted run there today:

1. **The source key can't be set.** The secrets routes are owner routes, and `SECRET_PROPOSE`
   and `SECRET_PUT` are left out when headless (`console/mod.rs`).
2. **The start can't be approved.** Federation refuses a proposal that carries a write
   (`federation.rs`, `approve_in`: 409 "a capability write is approved on its own space's
   console"), and the write path takes only a write "the owner of this space approves alone"
   (`console/writes.rs`). Grants are made with a local passkey.
3. **The runs can't be seen or stopped.** The runs view and stop are owner routes.

This phase lets the space's approvers do all three from their own console, as they already
approve its host plans (HL). The approval stays where it is now: with the passkey on the
approver's console (windy-glue's), over a signed `pigeon-approval+jwt` the headless space checks
against its `[[trust]]` rows. Nothing new reaches the account any other way.

**What stays as it is.**

- **The assertion's claims.** `identity.oauth::approval::Claims` is `deny_unknown_fields`, so a
  new claim would break every Worker that reads it. A write approval uses the same claims:
  `approval` is the proposal's id and `digest` is the write approval's digest (`approvals`'s
  `executor::file`), which already binds the subject, the job and the budget. What the passkey
  binds on the approver's side (`remote_binding`) gains the kind (`plan` or `write`), so a
  ceremony for one can't be used for the other.
- **The value of a secret never leaves the machine that has it.** The command line's two-step
  path (B2) is the one used: the proposer key proposes the value's SHA-256, an approver approves
  that hash with their passkey, and the command line puts the value straight to the headless
  space. The approver's console sees the slot and the hash, never the value.
- **Stop only narrows** (design.md, open question 25). An approver's session is enough to stop
  or abandon a run over federation, as the owner's session is enough locally. A start or
  restart is a write and takes the passkey.
- **Grants stay local.** Delegated starts for a headless space are left out (see Open, below).

| Phase | Where | What | Done when |
|---|---|---|---|
| F0: who approves a write | `pigeon_policy`, `approvals.core`, `runtime/worker` (`console/writes.rs`) | The approvers of a write come from the space's settings, as for a host plan: for a headless space, its `approvers` (`owner:windy-glue@windy-glue.pigeon.fly`), with a floor of one. The write path files such a proposal instead of refusing it; a space with a page keeps the owner alone. Its card lines are shared, as any proposal's are (`proposals_view`) | damp-jazz's tests (on the console's fakes) file a `buckets.import.start` proposal whose approver set names the remote owner; a space with a page files and approves as before |
| F1: a write approved over federation | `runtime/worker` (`federation.rs`, console), `web.console` | `approve_in` takes a write proposal: the assertion checked as now, then `Approval::decide_remote` on the write's approval record (digest, party, not expired or stale), `Via::Remote`, and the executor's `claim` as for a local approval. The approver's console shows a remote write as its card (subject, job, budget) and binds the passkey with kind `write`. A refusal takes only a session, as now | a start proposed on damp-jazz is approved on windy-glue with the passkey and queued exactly once; a plan assertion replayed as a write, a stale digest, a seen `jti` or an expired approval runs nothing |
| F2: secrets for a headless space | `web.console` (`host::secrets`), `runtime/worker`, `runtime/cli` | `SECRET_PROPOSE` and `SECRET_PUT` answer when headless (proposer key only). A new shared read, `web.console.secrets`, lists a space's slots (set or not, when, by whom) and the hashes waiting. The approver approves a waiting hash from their console with the passkey; their Worker signs an approval assertion (`approval` = the waiting id, `digest` = the hash's binding, which names the slot) and posts it to `/_pigeon/federation/secret`. `pigeon secret set --space damp-jazz buckets.import SOURCE_SECRET` (value on stdin) waits for the approval, then puts. The approver may clear a slot with a session | the two source slots are set on damp-jazz; windy-glue's console and `pigeon status` show them set, and the value is in no request to windy-glue, no bucket, record or log line |
| F3: runs across federation | `web.console` (`host::imports`), `runtime/worker`, `spaces.federation` | A shared read, `web.console.imports`: each run's state, counts and number of conflicts (no paths). Two federated calls from an approver: `stop` and `abandon` (session; they only narrow), each checked against the space's `approvers` and recorded in `approvals.audit` with the remote person. A start form for a trusted space on the approver's console, which proposes the subject there as a federated call (the space files it as proposed by that approver) and then shows it for F1's approval | from windy-glue's console, the owner sees damp-jazz's runs (state, counts, conflicts counted), stops one, and starts one again from its checkpoint |
| F4: release and rollout | `runtime/`, the three spaces | Runtime 0.7.0 with F0–F3. `release.json`'s `inline` is 0.6.0's, so no stepping release should be needed, but this is checked first: before proposing, each live 0.6.0 Worker's dry plan of 0.7.0 must answer (0.6.0's lesson). Upgrade windy-glue first (the approving console must show remote writes and secrets before a space asks for them), then pigeon-fly and damp-jazz | the three answer 0.7.0 with routes as pinned; pigeon-fly's and damp-jazz's plans are unchanged except the Worker's version |
| F5: damp-jazz selects it | damp-jazz's and windy-glue's `.pigeon/` | damp-jazz's record and settings: no new bucket (B10: imports go into `damp-jazz-data`), `[capabilities."buckets.import"]` (`^0.4`, inline; options with `${SOURCE_KEY_ID}` and `${SOURCE_SECRET}`), and `[[share]]` rows for `web.console.imports` and `web.console.secrets` to the owner of windy-glue. windy-glue's `[[accept]]` names them. One proposal per space, approved on windy-glue as now | `pigeon check` passes on both; the plan adds nothing on the account but the selection's secrets' names; windy-glue's console lists damp-jazz's slots and an empty runs list |
| F6: live, end to end | damp-jazz, windy-glue, the source | The source key set (F2); a dry run proposed, approved on windy-glue from a phone, watched and stopped (F3); then a real run, stopped and resumed from its checkpoint; then a second run over the same source | the report's counters match the source listing; the second run records every object `unchanged`; the audit shows each approval as the remote owner's, by passkey |

Order: F0 before F1. F1, F2 and F3 are independent of each other once F0 lands (F3's start form
needs F1 to be useful). F4 releases F0–F3 together (and B10, if it isn't out already). F5 follows F4, and F6 follows F5. B6
(windy-glue's own import) is independent of all of these and can run first: it checks the
`Importer` live before a second space depends on it.

Needed from the person before F5 and F6: damp-jazz's source (endpoint, region, bucket,
prefix), and a read-only key for it, entered only at `pigeon secret set`'s prompt. Imports go
into `damp-jazz-data` (B10).

Settled (2026-12-10, by the owner):

- **F0: one approver.** A write needs one approval for now: the floor is one, from the space's
  `approvers`. More than one is for when a space has more than one approver.
- **F1: time in transit doesn't count.** An approval is judged at the moment the approver
  approved, not when it arrives. The headless space checks that the proposal and its approval
  record were open at the assertion's `iat` (within the skew `identity.oauth` already allows);
  the assertion itself must still be in time as now (`MAX_LIFETIME_S`) and its `jti` unseen. A
  proposal that expires while an approval for it is in flight is approved, and the executor's
  `claim` then takes it as it takes one approved locally.
- **F2: the approver may clear a slot.** Clearing only narrows, so a session on the approver's
  console is enough, as for stop; it is audited as the remote person. The secret's approval has
  a path of its own, `/_pigeon/federation/secret`, beside `/approve` and `/proposer`, so an
  assertion for one is never taken at the other.
- **F3: only the run's state, counts and number of conflicts cross.** `web.console.imports`
  shares each run's state, timestamps, counters (objects, bytes, new, unchanged, conflicts,
  failed, skipped), rate and ETA, and the number of conflicts and failures. No source path,
  key, manifest line or conflict listing crosses; the full run view stays on the space's own
  console (a headless space has none). The console is gated, so this is for simplicity more
  than for privacy.

- **Later:** grants across federation (a delegate on the approver's platform starting runs on
  the headless space under a grant its owner made there); `pigeon import` into a headless
  space's content bucket (needs B8's deferred minted keys, approved remotely).

Found on the way (F0, F1):

- **The stand-in.** A headless space's write is filed for its one approver through
  `pigeon_policy::StandIn` (`approvals`' `file_through`); when it runs, `claim_through` reads
  the approver's slot as the person's while the settings still name them. A headless space
  naming more than one approver files no write (refused, 422): "one approval" is settled, but
  not which of several fills it.
- **Remote decisions name their kind.** `RemoteTarget::kind` (`plan` or `write`) is required
  in the console's remote begin/finish/reject bodies; a page older than web.console 0.6.0
  sends none and is refused. `SharedProposal::write` names a write, so F3's start form can
  show what it proposed.
- **Time in transit.** `approve_in` judges every remote decision (plans too) at its `iat`,
  clamped to the last `MAX_LIFETIME_S` and to now; the cron keeps a proposal of a federating
  space pending `IN_FLIGHT_MS` (6 minutes) past its expiry so an approval in flight is not
  lost. F2's `/_pigeon/federation/secret` can reuse `decided_at` in `federation.rs`.

Found on the way (F3):

- **What the calls check.** Each run call (`/_pigeon/federation/run/{stop,abandon,restart,check,start}`)
  is a refusal-shaped `pigeon-approval+jwt` checked as `approve_in` checks one (trust rows,
  `jti` once, this space, the issuer one of its `approvers`) and also needs the space's
  `[[share]]` to give `web.console.imports` to that person (more restrictive than the plan
  asked: an approver that can't read the runs can't act on them). Its digest names the call,
  the space and the run (or the form), so one call's assertion is refused at another's path.
- **The start form is empty on the approver's console.** The selection's options (source
  account, endpoint, bucket, prefix) are source details, which the read never shares, so F6's
  approver types them; Check is a signed call that answers `check` there, without
  `start_after`. Its run id is minted there and differs from the one Start mints: the
  proposal's card shows the job approved.
- **A space with a page** answers the calls too when it shares the read and names the caller
  an approver: stop and abandon as for its owner; a start or restart is filed for its own
  owner (no stand-in), so it waits for them, not the approver.
- **`pigeon status`** has no `--space`: run in the headless space's repository it reads that
  space's status with the proposer key, which already lists its runs (`runs`), so nothing was
  added. F5 needs `web.console.imports` in damp-jazz's `[[share]]` and in windy-glue's
  `[[accept]]` beside `web.console.proposals`.

## G: charts and galleries in posts

Proposed 2026-12-10. A post on `site@1` can show only text, pictures and code: a chart of data
or a few photos drawn together means a screenshot. This plan lets a post write a ```` ```chart ````
fence (TOML, its rows CSV inline or in a file under `content/`) and a ```` ```gallery ````
fence (TOML, photos under `static/`), drawn at build time with no script and no `style`
attribute (windy-glue sets `scripts = false`, and the CSP allows no inline style): what one
chart or gallery needs of its own goes into the page's own `page.<digest>.css`, colours only
through the theme's tokens so dark mode and the accent apply. The look is the approved mock-up's,
with the footer's rows and the header's mark it showed.

| Phase | Where | What | Done when |
|---|---|---|---|
| G1: web.charts (**done**) | `web.charts` (new, layer 2) | A fence's spec parsed and checked against its rows; drawn as a figure (an SVG at a 680-wide viewBox, dots, labels, CSS-only hover cards placed by page rules, a screen-reader table, the caption), a feed form and search text; `Spec::new` and `Chart::new` for rows already read; `STYLESHEET`; the `render` tool with fixtures (0.1.0) | the fixtures snapshot every kind, format and note byte for byte; problems at the body's lines, a CSV's at the CSV's |
| G2: the fence hook (**done**) | `web` | `markdown::Fences`: a template answers a fenced block by language for a page, a feed or text; `render_with_fences`, `render_feed_with_fences`, `plain_with_fences`, `Fenced::problems_in` | `render`, `render_with` and `plain` render as before, byte for byte; fences in lists and quotes are answered |
| G3: chrome, gallery, image facts (**done**) | `web`, `web.blocks`, `site`, `runtime/cli` | `[footer] start`, `end`, `separator`, `credit_short`, the split footer's swap; `[theme] site_mark` and `chrome::header_marked`; `gallery::render` and `gallery::CSS`; `image::facts` and `Repo::images`, filled by `pigeon build` | a site without the new keys builds the same files; a located photo is refused |
| G4: wiring into site@1 (**done**) | `site`, `web.blocks`, `spaces.host` | A `Fences` answering `chart` and `gallery` for entries and prose blocks (`web.blocks::render_with_fences`): page HTML with the fences' rules in the page's stylesheet, feeds with their feed form, summaries and `search.json` with their text; problems at the post's lines; the charts' and galleries' styles in `site.css` only when used. web 0.5.0, web.blocks 0.5.0, site 0.2.6 | pigeon-fly, windy-glue and damp-jazz build byte for byte as before; the real post builds and matches the mock-up at 1100px and 390px, light and dark; a private post's chart and gallery reach no public file |
| G5: runtime 0.7.0 (**done**) | `runtime/` | A release carrying site 0.2.6 inline and `pigeon` filling `Repo::images` (the CLI's changelog: "`pigeon build` reads each static picture's first 64 KiB for its size and GPS flag (`Repo::images`), so galleries size their photos and refuse located ones"); `compat.json` by the release rule | the release test passes; the three spaces plan as before |
| G6: windy-glue, then the post | windy-glue | Upgrade to runtime 0.7.0; add the footer's rows and the site mark to its `site.toml`; publish the post with its charts and galleries | the published post matches the mock-up; `pigeon check` gives no problems |

Found on the way:

- The Worker builds no site from a `Repo` (sites are built by `pigeon build` and published), so
  image facts come only from the CLI: a gallery built anywhere else has no `width` and `height`
  and cannot see a GPS block, and refuses nothing for it.
- `credit_short` must be the credit's opening words: the short credit is a label that shows the
  rest, so anything else would read differently pressed and unpressed (`web.parse`).
- `web.blocks::Context` is built by `runtime/worker` too, so a field for fences there would
  change the runtime: `web.blocks::render_with_fences` takes the `Fences` beside the context
  instead, and `render` is unchanged.
- A chart's problems in its `source` CSV are at the CSV's path and line; G2's `Fenced` first
  moved them into the post, and keeps them where they are since G4.
- Charts and galleries number apart on a page (`ch0-…` from 0, `gf1-…`/`gal1` from 1), counted
  across its prose blocks, so two blocks' fences never share an id.
- `web.blocks::data::chart` (a page's chart block, the console's panels) still draws its own
  SVG: the layer rule allows it to use `web.charts`, but a console panel is drawn live with no
  page stylesheet to place points by, and `web.charts` has no bars. Left for a later step.
- site's declaration names `web.charts ^0.1`, and a space's catalogue checks a capability's
  dependencies against what is on beside it: until `spaces.host::LINKED_PARTS` named
  `web.charts` (spaces.host 0.4.3), `pigeon check` refused every space with a site.
- On a 390px plot a value headline's label (`Avg. heart rate 155`) ran into the points: its
  words drop under 520px (`.ch-refname`), the number stays, and the headline above names it.
- The runtime CLI's `this_release_says_what_it_carries` fails from G4 until G5: this build's
  `release.json` carries site 0.2.6 inline, and the cut 0.6.0 folder says 0.2.5. As B6 found,
  what a build carries inline goes with the release that cuts it.
- `spaces.plan`'s declaration still says `web ^0.3`, as it did through web 0.4: a planning
  crate, left for its own release.
- Runtime 0.7.0 plans from 0.6.0 (`compat.json`). A site's manifest names the version of site
  that built it, so the 0.6.0 and 0.7.0 `pigeon` plan different digests for a space with a site
  even though the files are the same bytes: the comparison gives both the same manifest (the
  0.6.0 `pigeon` built with site's version set to 0.2.6), as a Worker plans the manifest a
  proposal brings, and then they agree.
- A release is reproducible only at `/workspace/pigeon-capabilities`: the Worker's wasm holds
  the absolute paths of the capabilities (outside the runtime's workspace) and Cargo's crate
  hashes follow them, so a build at another path differs (`--remap-path-prefix` does not mend
  the hashes). Rebuilt there at 3a2264b, 0.6.0 is byte for byte the release.

## U: unlisted posts, and place and name pages

Proposed 2026-12-11. A built public post on `site@1` is in every list, and its meta row's place
and name are plain text. This plan adds an `unlisted` front-matter key (built and public at its
permalink, `noindex`, in no list, feed, sitemap or search), redraws the meta row as an optional
stacked block with the collection's own labels, and makes each place and name a link to a page
listing every post from that place or under that name, a redacted name included (its page
shows the bar, never the text; its address is the `slug` the timeline sets). Every key is
opt-in: a site without them builds byte for byte as before. The timeline's merged name lane
also gets the group's line on the card of a stretch with no common name in use.

| Phase | Where | What | Done when |
|---|---|---|---|
| U1: unlisted (**done**) | `web`, `site` | `unlisted` front matter beside `draft` (`web.front_matter`), `Entry::listed`, `Head::follow`; site's `built` (every entry), `all` (listed) and `public` (listed, not private) | an unlisted post builds at its address and is in no list, feed, sitemap, search, tag page or timeline |
| U2: slugs and name cards (**done**) | `web.blocks` | `slug` on a timeline span or group (`web.blocks.timeline`: a slug, one per label); `timeline::value_on`, `values`, `slug`, `Value` (display, plain text, country, slug, redacted); `covering` reads `value_on`; a merged name lane's gap card names its group | the timeline tests cover slugs and the card; every other timeline fixture renders unchanged |
| U3: the meta block (**done**) | `web`, `web.blocks`, `site` | `meta_layout`, `meta_labels`, `meta_pages` on a collection (`MetaPages::path`, `SlugPermalink`); `content::article_with(e, meta, layout, labels)`, `MetaValue`, `META_CSS`/`meta_css` | the stacked block renders with its labels; the row layout's fixtures are unchanged |
| U4: pages and wiring (**done**) | `site`, `web.blocks` | a page per place and name value a public, listed post shows (one per slug), listing its posts as a tag page does, with tag pages' rules for privacy, the sitemap, search and clashes; the meta value linked only to a page built for the entry's audience; a redacted value with no slug refused at its timeline line (`site.source`); `meta_title`, `posts_headed`, `timeline::line_on`. web 0.5.1, web.blocks 0.5.1, site 0.2.7 | a fixture site's every value has exactly its page with exactly its posts; no file holds hidden text; pigeon-fly and windy-glue build byte for byte as before |
| U5: runtime 0.7.1 (**done**) | `runtime/` | cli and worker 0.7.1 carrying site 0.2.7; `compat.json` planning from 0.6.0 and 0.7.0 | the release test passes; the three spaces plan as before |
| U6: windy-glue | windy-glue | `meta_layout = "stacked"`, the labels, `meta_pages`; a `slug` on the redacted group; runtime 0.7.1; then a new post, unlisted | every place and name a public post shows has its page listing exactly its posts; the home timeline's gap cards name the legal name |

Found on the way:

- A label that holds another item's `redact` text is redacted too, so it gets no slug from its
  label: it needs its own `slug` once a public post shows it, like any redacted item.
- A value is the most specific one the meta block shows (a group's span before the group), so a
  post is on exactly one name page; a whole legal name's page (its spans' posts too) would be a
  separate option.
- A private post's value makes only a private page, as tag pages already did, and a private
  post's link to a value's page is drawn only when that page is built (tag pages still link a
  private post to a tag page that only private posts use at a public path, which is not built).
- The three part branches were gated with one `CARGO_TARGET_DIR` shared across worktrees: Cargo
  keyed the path crates' artifacts alike in each, so one worktree's build reused another's, and
  their gates proved nothing about their own sources. U4 cleaned the web crates
  (`cargo clean -p`) and gated from scratch.
- blocks.css gives a link's `aria-hidden` span before a `.sr` a left margin (meant for the
  external-link arrow), which a linked redaction bar matched: `META_CSS` takes it off inside
  the meta block.
- Built with the 0.7.0 `pigeon` and this branch's, pigeon-fly differs only in its manifest's
  site version, and windy-glue only in that and its home page's name cards (the U2 change).
  With windy-glue's own settings for U6 and the slug, every one of its 14 place and name pages
  lists exactly the public posts the timeline puts there (a place's several stints and a name's two
  periods are one page each), and no built file holds a hidden name but in the redacted
  group's own page path.
- Runtime 0.7.1 plans from 0.6.0 and 0.7.0 (`compat.json`). windy-glue at its main (604b636)
  builds one different file with 0.7.1, the home page (the gap card's group line), so the
  0.7.1 `pigeon` plans uploading `index.html` where the 0.7.0 one finds the site published as
  built; every other step is the same, and pigeon-fly and damp-jazz plan the same digest (the
  0.7.0 `pigeon` built with site's version set to 0.2.7). Its modules built twice from clean
  at `/workspace/pigeon-capabilities` are byte for byte the same.

## I: imports in one place, and proposals from an agent

Proposed 2026-12-11. Since 0.8.0, a headless space's imports are run from its approver's
console (F), but they sit in Settings › Trusted spaces, inside the space's card, and the start
form there is empty: the approver types the source's account, endpoint, region and bucket,
because F3 shares none of them. This plan moves imports, for this space and every space it
approves for, to the console's top bar view, `#imports`, with the form filled from the
selection. It also makes an agent (Claude) a named proposer: it proposes starts, and the
owner approves them, as now, with the passkey.

**What stays as it is.** The approval: only the owner, with the passkey, on the console that
approves for the space; an agent proposes and never approves. The selection: it stays in the
space's record (`.pigeon/space.toml`), changed only by a proposal of the record, never by a
form; a start is admitted only for the source the selection names. Keys: set only by
`pigeon secret set` (the value never crosses to the approver's console or to an agent).

| Phase | Where | What | Done when |
|---|---|---|---|
| I0: the selection, shared | `web.console` (`host::imports::shared`), `runtime/worker` | `web.console.imports` also answers the space's selection, without its keys: the pin, the source account, endpoint, region, bucket and prefix, and the bucket it imports into. Not the `${…}` names' values (never held), and still no run's paths or error text. **Needs the owner's OK: it widens what F3 settled.** | the approver's console reads damp-jazz's selection; a key's value or a run's path is in no shared answer (tested as F3's) |
| I1: one Imports view | `web.console` (`host::imports`, the page and its script), `runtime/worker` | `#imports` lists **This space** and each trusted space that shares its imports, each a tab: `#imports` (this space), `#imports/@<space>` (a trusted one), and a run at `#imports/@<space>/<run>`. A trusted space's tab shows its runs (state, counts, conflicts counted), Stop, Restart and Abandon (F3's calls), its keys (set or not, by whom; a waiting hash with Approve, F2's ceremony), and the start form filled from I0 (source fields read-only; prefix, dry run, minutes, skip over, archive limits and why editable), with Check and Propose. Settings › Trusted spaces keeps proposals and proposer keys, and links to the tab. A space that has nothing to import (no selection) has no tab | from `#imports` on a phone, the owner sees damp-jazz's tab, checks and proposes a dry run without typing the source, approves its card, watches it and stops it |
| I2: a start from the command line, without JSON | `runtime/cli` | `pigeon import start [--dry-run] [--prefix P] [--minutes N] [--skip-over-mib N] [--reason R]` in a space's repository: builds the job from the selection and the settings as the console's form does (`job_of`: a new run id, the data bucket, the account's R2 endpoint), runs `check` through the space (`/run/check` or the local route) and prints it, then proposes `buckets.import.start` with the proposer key. `pigeon import restart <run>` proposes its continuation. Both print the proposal's card and who must approve | a start or restart proposed from a repository is the same subject the form proposes for the same fields (tested), and `pigeon status` shows it waiting |
| I3: an agent's own proposer key | `runtime/cli`, the spaces' consoles, docs | An agent proposes with a proposer key of its own, never the owner's: `pigeon proposer-key new --label claude` where the agent runs, issued from the approving console with the passkey (HL), revocable on its own. The card and `pigeon status` show the key's label (`by claude`), so a proposal from an agent is told apart from the owner's. Its scope is a proposer's: it proposes plans and writes and reads status; it never approves, sets a key or stops a delegated hold. Where the agent's environment holds the key (as a credential its proxy injects for the space's host), it is never written to a repository or a log | Claude proposes a dry run for damp-jazz with its own key; the card on windy-glue says "proposed by claude"; revoking the key on the console refuses its next proposal |
| I4: release and rollout | `runtime/`, the three spaces | Runtime 0.9.0 with I0–I2 (I3 is keys and docs, no code unless the label is not yet shown). Before proposing, each live Worker's dry plan of 0.9.0, as for 0.8.0. windy-glue first | all three on 0.9.0, routes as pinned; I1's done-when checked live |

Order: I0 first (I1's form needs it). I1 and I2 are independent after I0. I3 can be done now:
it needs only a key issued on windy-glue's console and the label shown. I4 releases I0–I2.

Open, to settle in the phase named:

- **I0:** whether the selection crosses at all (the owner settled F3 as state, counts and
  conflicts only, for simplicity). Without it, I1's form stays empty for a trusted space, as now.
- **I1:** whether the console offers to change the selection (another source, bucket or
  prefix). The selection is in the space's record, which a proposal of the record changes; the
  console proposes no record changes today, so a form there could only hand the change to a
  proposer (I2/I3: an agent edits the record and proposes it). Until then the view shows the
  selection read-only and says where it is changed.
- **I3:** whether an agent's proposer key should be limited to writes (`buckets.import.start`)
  and kept from proposing host plans. Proposer keys have no scopes today.

Settled (2026-12-11, by the owner): **I0 is approved**: the selection's non-secret options cross
to an approver (pin, source account, endpoint, region, bucket, prefix, and the bucket imported
into); never a key's value, never a run's paths or error text. **I1's selection stays read
only** in the view, which says it is changed in the space's record by a proposal. **I3's keys stay unscoped** for now; the label tells an agent's
proposals apart.

Found on the way (live, damp-jazz's first dry run): every hosted run failed at its first
listing. The Worker built its source requests with `redirect: "error"`, which Workers refuse
when the request is built ("invalid URL or options for Request"); the tests' fake S3 never
builds one. Runtime 0.8.1 asks `manual`, and a 3xx is refused as any status the importer does
not take.

Found on the way (I0, I1):

- **What crosses.** `SharedRuns::selection` (web.console 0.8.0) carries only the options
  `source`, `endpoint`, `region`, `bucket` and `prefix` (`SHARED_OPTIONS`), the pin, and the
  settings' content bucket; an option whose value names a `${…}` is shared empty (more
  restrictive than asked). `SharedRuns` denies unknown fields, so a console before 0.8.0 refuses
  the answer of a space on 0.8.0 that selects `buckets.import`: I4 must upgrade windy-glue first,
  as planned.
- **The form a tab fills** is `StartForm::from_shared` (60 minutes, the selection's prefix);
  with the editable fields set as F3's typed form sets them, it is the same form and files the
  same subject but for the run id each start mints (tested in `federation/pair/runs.rs`). I2's
  `pigeon import start` can build its form the same way (`StartForm::from_options` on the
  record's selection) to file the same subject.
- **Which spaces have a tab.** A trusted space whose `web.console.imports` this console reads,
  and which selects `buckets.import` or has runs kept (or whose read failed: the tab says why).
  Its keys are approved in that tab only; Settings › Trusted spaces links to it. A space whose
  secrets are read but not its imports (or which has nothing to import) keeps its keys in
  Settings, so every waiting hash still has exactly one Approve.
- **The tabs come with the trusted spaces' read** (`/_pigeon/console/view/peers`, `tabs` and
  `imports`), read once per page as before (`PEERS_AT_ONCE` unchanged): a peer tab shows what
  that read answered, and Stop, Restart, Abandon, Check and Propose reload the page to show
  what changed.

Found on the way (I2, I3):

- **One job, two callers.** The start form's job, `check` and subject are
  `runtime.transport::imports` (`start_job`, `check_job`, `start_subject`, `check_start`), which
  the Worker's Check and Propose and `pigeon import start` both call with the same `StartForm`
  (`hosted_form`: the selection's options as the console fills them, then the flags). The
  command line checks locally: `check` is pure, a proposer key has no check route, and
  `/_pigeon/federation/run/check` is an approver's call; the Worker checks the job again when
  it is proposed. The run id is minted where the job is made, so it differs from the one a
  Check on the console showed (as F3's form). `import start` is a subcommand, so a folder named
  `start` is given as `./start`.
- **A proposer proposes a restart.** The command line can't read a run's job or checkpoint,
  so `RUN_RESTART` now answers a proposer key too (`FEATURE_RESTART`), filed as by that key.
  Before, only the owner's session could; it is only a proposal, which `WRITE_PATH` already
  let a key make with any job.
- **The label was already kept** with each key (`web.console::host::Proposer::label`, issued
  locally or through federation), so I3 is display only: the status's `by_label`, the page's
  cards, `SharedProposal::by` (the proposer key that filed it, in words; still no other proposer's name: the shared read named nobody before)
  and a decision's audit line (`…, proposed by claude (dea7f4ebe1e6)`). What a policy and the
  audit's `actor` match stays the id filed. A write's approval records (`approvals.audit`, from
  the approval) carry the id alone; the key's issue record (`proposer_key`) names its label.
- **Unscoped, as settled:** an agent's key proposes host plans and can propose a secret's hash
  as any proposer key can; runtime/cli's README ("Agents") says an agent leaves secrets to the
  person.

## T: faster imports

Proposed 2026-12-11. damp-jazz's second dry run (`…-c904b4`, runtime 0.8.1) read its first
listing page of 1,000 objects, about 2 GB, in 13 minutes: 0.78 s an object, about 2.5 MB/s.
At that pace the bucket (108,641 objects, 222.8 GB) takes about a day of run time, read once
for a dry run and again for the real one. The owner stopped the run after that page.

**Why, from the code.** The time goes on round trips, not on hashing: SHA-256 and BLAKE3 in
WebAssembly are 100 to 300 MB/s, so 222.8 GB is about 15 to 40 minutes of CPU in all.

- One object at a time, per run. `buckets.import`'s machine has one object in hand
  (`Current`): stage it, `HEAD` its blob, put it or not, then the next. Each step waits for
  the last.
- One run at a time, per space. The `Importer` alarm steps the due runs in turn, sharing one
  slice (`SLICE_MS`, 20 s).
- An object up to `SINGLE_MAX` (16 MiB) is read with one ranged `GET` and kept in memory. A
  larger one is read in 16 MiB ranges, and each range is uploaded as a part of a stage in the
  content bucket (`stage_parts`) before the next is read. A dry run stages it too and then
  drops it. A real run's `put` reads the stage back and writes the blob, so a large object
  crosses the network four times.
- A dry run records the same reads as a real run and indexes nothing (`job.dry_run`), so a
  real run after it reads everything again.

What is not known yet: how the 0.78 s splits between B2's `GET`, R2's `HEAD`, the stage and
the manifest writes, and how many of the bucket's bytes are in objects over 16 MiB. T0
measures both, and the gain of T2 and T3 depends on the second. (Correction to what was said
in chat: skipping the stage in a dry run helps only objects over 16 MiB, not every object.)

**What stays as it is.** The approval: a start, a restart, a stop each by the owner's passkey,
as now. The job's limits (`max_minutes`, `max_bytes`, `max_writes`, `skip_over`): the run
stops itself within them. Every write create-only, and a blob's bytes checked against its
SHA-256 before it is kept.

| Phase | Where | What | Done when |
|---|---|---|---|
| T0: measure | `runtime/worker` (`import`), `buckets.import` | The run's record says where its time goes: for each effect (`list`, `lookup`, `stage`, `head`, `put`, `open`, `write`), its count, total milliseconds and bytes. Kept in the run's record beside `progress`, and in the report. Progress is reported at every manifest flush (`PART_LINES`), not only at each listing page, with bytes read and bytes per second. Bytes and timings cross to the approver as counts (F3's rule: state, counts, conflicts; no paths or error text) | a dry run of one page of damp-jazz shows its time split by effect and its share of bytes in objects over 16 MiB |
| T1: no full dry run | procedure, docs | The `…-c904b4` sample (its first 1,000 objects and the part of the next page it read before the stop) stands as the dry run: the owner reads its counts and conflicts in the run's view. If those are as expected, the next proposal is the real run. A dry run indexes nothing, so the real run reads from the start; there is nothing to clean up | the owner has read the sample's counts and approved, or asked for another sample with a prefix |
| T2: a dry run that stages nothing | `runtime/worker` (`import::stage`) | In a dry run, an object over 16 MiB is read in ranges and hashed as it is read, without a multipart stage in the content bucket. It answers the same metrics, so the machine is unchanged. The real run's stage is as now | a dry run writes nothing under `ingest/stage/`, and its manifest lines equal those of a dry run that staged (tested on the fake S3) |
| T3: overlap a large object's reads and writes | `runtime/worker` (`import::stage_parts`, `put`) | While part *n* is uploaded to the stage, range *n+1* is read from the source; at most two 16 MiB buffers per object. Then the blob is written from the stage without reading it back, by copying the stage's parts (`UploadPartCopy` on R2's S3 API) if R2 takes it there; otherwise, as now. To check on a live bucket before building the copy. A large object then crosses the network twice, not four times | a 100 MiB object's stage and put take less wall time than now (measured by T0); the blob and its metadata equal what 0.8.1 writes |
| T4: shards, stepped together | `buckets.import` (`start`), `runtime/worker` (`import`), `web.console`, `runtime/cli` | The start job takes `shards` (1 to `MAX_SHARDS`, 8; default 1). The job's `shard` and `shards()` already split a run's keys by the SHA-256 of each key; nothing uses them yet. An approved start with `shards = n` becomes *n* runs, `<run>-s0` … `<run>-s<n-1>`, each admitted by the parent's approval and listing the whole source, taking only its own keys. The approved budget is split between them (`max_bytes`, `max_writes`; each has the full `max_minutes`). Stop, Restart and Abandon on the parent apply to every shard. The run's view and the shared read show the parent, counts summed, its shards beneath. The alarm steps its due runs together (each its own slice, awaited together) instead of in turn, within one memory budget for the Durable Object: a run waits to stage while the objects in hand would pass 64 MiB, so eight shards at 16 MiB each never hold more than four large objects at once. One index (one Durable Object) for all shards, so `unchanged` and `duplicate` still hold across them. The form and `pigeon import start` take `--shards` | a run of 4 shards over one page reads the same objects as one run of 1, with the same verdicts, in less than half the wall time; stopping the parent stops all four |
| T5: one approval for the whole bucket | `web.console` (the form), docs | No change is needed to approve a long run: `max_minutes` has no upper bound, and the run stops itself checkpointed before it. The proposal for damp-jazz's real run is one start with enough minutes for the whole bucket at T0's measured pace (and `max_bytes` at the bucket's size as a second bound), so the owner approves once. The run's view shows time left and an estimate of when it ends, from T0's rate. A restart after a stop, a deploy or an error continues from the checkpoint (I2's `pigeon import restart`), as now | damp-jazz's real run is approved once, and goes to the end without another approval unless it fails |

Order: T0 first: it decides how much T2 and T3 are worth, and gives T4 and T5 their numbers.
T1 is a decision for the owner, now. T2 and T3 are independent of each other. T4 after T0;
T5's proposal after T4 is live (or after T0 alone, if T4 waits).

Versions: `buckets.import` 0.4.1 (additive: `shards` on the start job, timings and bytes in
the record and report; a host that sets neither runs as now), so damp-jazz's pin, `^0.4`, is
unchanged. `web.console` and the runtime move with them.

Open, to settle in the phase named:

- **Release grouping.** I0–I3 are merged and not released (I4). Either release runtime 0.9.0
  with I0–I3 now and T in 0.10.0, or wait and release them together. Recommended: 0.9.0 now
  with I0–I3, T0 and T2 (small and contained); T3 and T4 in 0.10.0.
- **T4:** how many shards by default for damp-jazz (4, until T0 says what B2 and the memory
  budget allow), and whether Cloudflare's per-invocation subrequest limit is met in one 20 s
  slice with several runs stepped together. Check on the live Worker.
- **T5:** how many minutes to ask for, after T0 and T4.

**Found on the way (T2).** `stage_parts` now takes `into: Option<(stage, upload)>`: with
`None` (a dry run) it reads and hashes each range and uploads nothing; T3's overlap of reads
and part uploads goes in the `Some` arm only. A dry run holds a large object as
`Staged::Read` (metrics only, no bytes, no stage); `put` and `open` refuse it with a clear
problem. The machine never asks either in a dry run (`write_or_settle` and `member_decided`
write only when not dry; `decided` opens a zip only up to `SINGLE_MAX`), so the refusal is a
guard, not a path. A zip between the host's `chunk` and `SINGLE_MAX` (tests only, where
`chunk` is small) is refused at `open` as before, with the reason named.

**Found on the way (T0).** A page is 1,000 keys (`PAGE_KEYS`) and a part 5,000 lines
(`PART_LINES`), so a flush comes at each page's end, not within one: progress at a flush is
still per page. The run's record (`progress`, `timings`) is kept at every slice instead (20 s at
most), from the machine's own figures, so a running run's view and `pigeon status` are at most a
slice old. The figures: `timings.effects.<name>` (`count`, `ms` by the Importer's clock, `bytes`)
for `list` (the listing's answer), `lookup`, `stage` (the object read), `stage_member`, `open`,
`head`, `put` (the bytes written; a `put` that reads its object again from the source after the
isolate lost it counts that read in its own time), `put_member`, `write` and `record`;
`objects`, `bytes_read`, `bytes` (listed), `large_objects` and `large_bytes` (decided objects
over 16 MiB: their share of `bytes` is what T2 and T3 are worth), `objects_per_s` and
`bytes_per_s` (over the run's wall time since it started, as `read_rate`: for T5's estimate).
They are cumulative across slices (kept in the snapshot) and across a restart from a checkpoint
(a run with `job.resume` starts from the continued run's record, as its counters do). Effect
times are serial and sum to less than the wall time: the gap is the alarm's own work and the
waits between alarms, which T4 changes. **A bug found and fixed:** `serde_json` (without
`float_roundtrip`) parses a long decimal only approximately, so a rate kept in a run's state (a
pending `status.json`'s `read_rate`, the report's rates) could read back one bit off, and a run
resumed with its status or report pending failed as `snapshot.corrupt`; `buckets.import` 0.4.1
keeps those rates to a thousandth (`steady`). Any machine keeping a float in its state has the
same risk (T4's shard sums, if they keep rates).

**Measured (2026-12-11, runtime 0.9.0, damp-jazz, dry run `…-869fbb`, 10 minutes).** 768 objects,
686.6 MB in about 9 minutes: 1.4 objects/s, 1.3 MB/s. `stage` (the source's read and hash) is
92% of the effects' time (8 min 9 s for 768), `head` 7% (38 s, 50 ms each), everything else
under 1%. 766 objects are small (about 25 KB each, 19 MB in all); two over 16 MiB hold 97% of
the bytes (667.6 MB). So the time is the source's round trips for the small objects and its
throughput for the large ones; neither is R2 or the index. T4 (shards stepped together) is
next, then T3 (a large object's reads and writes overlapped, and its put without reading the
stage back). T0 does not split `stage`'s time by size; T4 should report `stage` for objects
over and under 16 MiB apart, so the next dry run separates round trips from throughput.

**Found on the way (T3).** Built: in a real run, `stage_parts` uploads part *n* to the stage
while it reads range *n+1* from the source (`join`ed, both awaited to the end before a failure
is answered, so the abort of the stage's multipart comes after the last part); `copy_parts`
(the put of a large object) uploads blob part *n* while it reads stage part *n+1*. Hashing stays
in order (each range is hashed once read, before the next is asked for), the 10,000-part limit
and the aborts are as before, and the blob is completed only when the stage hashes to the
SHA-256 it was staged with, then checked by a `HEAD` as before. Timings are unchanged in
meaning: `stage` counts the bytes read from the source (its time now includes the uploads it
overlaps), `put` the bytes written. **No copy, for now:** the Importer reaches the content
bucket only through the Worker's R2 binding (`worker::Bucket`), which has no copy, and it holds
no R2 S3 keys (its only secrets are the source's, named by the selection's `key_id` and
`secret`). So a large object still crosses the network four times, but in two overlapped pairs:
about the time of the slower side per part, not the sum. A copy (`UploadPartCopy` of the
stage's ranges into a multipart upload at the blob's key, or one `CopyObject` up to 5 GB with
the metadata replaced) would need: an R2 API token with Object Read & Write on the content
bucket only, its access key id and secret as two Worker secrets named in the space's settings
(the owner's step: a record/settings change and a token, each through an approval), the account's
R2 endpoint (`dest.endpoint` has it), `buckets.s3` to sign `PUT`/`POST` (create, part copy with
`x-amz-copy-source-range`, complete, abort; today it signs `GET`, `HEAD` and listings only) and the
runtime's fetch to send them. The Importer would then not see the blob's bytes: the SHA-256 is
the stage's, checked as it was read from the source, so the stage must be trusted between stage
and put (R2's own part checks; to be confirmed on a live bucket that a part copy of an object
written through the binding works, and whether R2 can check a full-object SHA-256 on complete).
**The stage cannot be the blob:** the blob's key is its SHA-256, known only once the object is
read whole, and a multipart upload's key is fixed at its start; R2 has no rename, and a copy is
the second write anyway. **For T4's memory budget:** a large object being staged or put now holds
two 16 MiB parts at once (32 MiB), not one: count 32 MiB per large object in the 64 MiB budget
(two at once), or raise the budget knowing the isolate's 128 MB.

**Found on the way (T4).** Following T3, an object of 16 MiB or more counts 2 × `Host::chunk`
(32 MiB) against the Importer's 64 MiB memory budget, so at most two large objects are in flight
at once; a smaller object counts its size, and one over the budget runs alone. Shards are
admitted only through `admit_shard` (a shard's job and split budget must equal the parent's
`JobSpec::shards(n)` for its index, under the parent's approval), never on their own `shard`
field; a sharded job with keys, a resume, or a budget smaller than its count is refused, and the
parent never runs as a whole. A slice makes at most 800 subrequests across its runs. Two shards
staging the same content at once can both decide `upload`; the second, create-only put finds the
blob with the same bytes and is harmless. `stage_large` (objects of 16 MiB or more) is timed
apart from `stage`, so the next dry run separates the source's round trips from its throughput.
For damp-jazz, 4 shards: its large objects are held two at a time anyway, and 8 spends the
subrequest cap faster for little more.

## M: a space's mail on several zones

Decided 2026-12-11 with the owner. A space already holds any number of zones: the record's
`[[zone]]` is a list with exactly one primary, the route table compiles each, `spaces.plan`
plans each zone's custom domains and DNS, the account read and the ledger keep Email Routing
per zone, a minted key is scoped to the zones its step touches, and the Worker's
`takes_mail_to` accepts a recipient at any own zone. Mail is the one layer that assumes one
domain: `email.receive`'s options name one `domain` and one forward, `decide` takes the
settings' domain rather than the recipient's, and `spaces.plan`'s `mail::wanted` makes one
`Mail`. So a second zone serves a site but never gets Email Routing, and if its mail reached
the Worker it would be filed under the first zone.

**The options.** `email.receive`'s top-level options become the defaults, and a new `domains`
map names the zones that receive mail, each row overriding `addresses`, `catch_all`,
`forward_to` or `forward_scope`:

```toml
[capabilities."email.receive".options]
addresses = ["mail"]
catch_all = true
forward_to = "owner@example.org"
forward_scope = "all"

[capabilities."email.receive".options.domains."example-b.test"]

[capabilities."email.receive".options.domains."example-c.test"]
forward_to = "mail@home-a.example.test"
```

- Without `domains`, nothing changes: one domain, `domain` or the primary zone, read as before.
- With it, exactly the zones listed receive mail (a zone added for a site never gets MX), each
  one of the record's own zones (a borrowed name's mail stays the lender's handover); `domain`
  with `domains` is refused.
- The checks run per domain; a destination on any of the space's mail domains is a
  self-forward. A destination that is the space's own borrowed name is allowed with a warning:
  it comes back by the lender's handover, so the message is stored twice.
- No count limit. One proposal reads at most `MAX_ALSO_ZONES` (4) zones the record does not
  name yet, so more are added four at a time.
- Found on the way: `spaces.plan` read an absent `catch_all` as off and `email.receive` as on;
  both read it as on now.

| Phase | What | Done when |
|---|---|---|
| M1 | `email.receive` 0.1.1: `domains`, `for_domain`, `mail_domains`; `decide` by the recipient's domain; `addresses_set`/`forward_set` per domain; `status` per domain; the console table | fixtures: two domains forward each to their own; a third is refused; flat options unchanged |
| M2 | `spaces.plan` 0.8.0: `wanted` gives a `Mail` per domain; Email Routing, rules and review per zone; destinations shared across them | fixtures: three zones plan three routings and catch-alls and two destinations; a dropped zone loses only its rule |
| M3 | the runtime Worker and CLI: forward by the recipient's domain; `pigeon status` and `forward_set --domain` per domain | native tests: zone A's mail forwards to A's destination, zone B's to B's; the lent name only by handover |
| M4 | runtime release; a space opts in (windy-glue: willowgraysen.com beside noisypigeon.com) | its proposal plans the new zone's mail only; the existing zone's steps read ok |

**M built** (2026-12-11): email.receive 0.1.1 (M1), spaces.plan 0.8.0 and spaces 0.8.1 (M2),
runtime 0.11.0 (M3). **Found on the way, fixed in 0.11.1:** the Worker's email event asked
`lent_recipient(to, primary)` before deciding, which takes every domain but the primary as a
lent name's, so mail to a second mail zone went to the lease table and was refused (5.1.1
address not found). `Served::lent_recipient` now takes a recipient at any own zone's apex as
the space's own. M3's test had called `decide` directly and missed that branch; it now goes
through it. **M4 done:** windy-glue receives mail at willowgraysen.com beside noisypigeon.com
(the old platform's catch-all turned off first, as a rule pigeon did not set stops the plan),
each stored once and forwarded to the owner's address.
## V: imports at terabyte scale

Proposed 2026-12-11. damp-jazz's real run (`…-e0d195`, runtime 0.10.0, 4 shards) is the test
run for a dataset of about 1.5 TB. After about 3 hours it had 32,791 of 108,641 objects and
12.7 GB of 222.8 GB. The run is healthy: no errors, shards within 3% of each other. But it shows
two regimes, and neither is near what 1.5 TB needs: at least 17.4 MB/s sustained to finish in a
day, and about 35 MB/s to finish in 12 hours.

**What the test run taught (from its record and `real.log`).**

- **Small objects (about 25 KB) are round trips.** A shard holds one object at a time: the
  source's `GET` (about 0.5 s), then R2's create-only put (about 0.3 s). So the rate is about
  1 object/s per shard, 4.1/s for 4. It grows with shards and with nothing else.
- **Large objects are memory, then R2 three times.** All shards of a space step in one Durable
  Object, whose 64 MiB budget counts 32 MiB per object of 16 MiB or more (two parts, T3). So at
  most two large objects move at once, whatever the shard count. Each crosses R2 three times:
  written to the stage, read back, written as the blob. In the hour that met them (461 objects,
  about 27 MB each, 99% of the bytes read), the run moved about 3.4 MB/s and objects fell to
  0.7/s. A single read stream from the source measured about 7.2 MB/s in `…-00c44b`.
- **Small objects stall behind large ones.** A shard waiting for memory for a large object reads
  nothing else, so the small-object rate collapses while large objects are in flight.
- **A quarter of shard time is idle.** The effects' times sum to about 8 h 50 min, out of about
  12 shard-hours of wall time (3 hours × 4 shards). The rest is the alarm's own work, records,
  snapshots and the gaps between alarms.
- **Estimates by object count are wrong.** The dry runs read the listing's first few thousand
  keys, nearly all small. The large objects come later in key order. An estimate needs the
  whole bucket's size distribution, which listing alone gives.
- **What held.** Sharding by key hash balances by count; one index across shards (no duplicate
  blobs); create-only writes; no retries in 3 hours; unpacking archives (`keep_archives`) costs
  under a minute so far.

**Hard limits for 1.5 TB (Cloudflare's, as of this writing; V0 checks them on the live Worker).**
An isolate has 128 MB. An alarm has 15 minutes of wall time and 30 s of CPU by default (the
Worker sets no `limits.cpu_ms`). An alarm makes at most about 1,000 subrequests
(`SLICE_SUBREQUESTS` is 800). One `stage` or `put` is never cut across alarms. So an object
over about 6 GB cannot be imported at all today: its 16 MiB parts alone pass the subrequest
cap. `skip_over` (2 GiB in `…-e0d195`) leaves such objects out and counts them `too_large`.

**What stays as it is.** One approval per start, restart and stop, by the owner's passkey. The
job's limits (`max_minutes`, `max_bytes`, `max_writes`, `skip_over`). Every write create-only;
a blob's bytes checked against its SHA-256 before it is kept; one index per space, so
`unchanged` and `duplicate` hold across shards. No change to a space's record or to the planner
unless a phase says so.

| Phase | Where | What | Done when |
|---|---|---|---|
| V0: measure, and scan the bucket | `buckets.import` (start job: `scan`), `runtime/worker` (`import`), `web.console`, `runtime/cli` | **Timings:** `put_large` apart from `put` (as T4 did for `stage_large`). Per-run `idle_ms`: wall time minus effect time. Peak bytes held per alarm. Subrequests per alarm. **Scan:** a start job with `scan = true` lists the source and nothing else: no lookup, stage, head or put. It is approved like any start, because it reads the source with the space's secret. Its record holds the object count, the total bytes, a size histogram (under 1 MiB, 1–16 MiB, 16–256 MiB, 256 MiB–2 GiB, 2–6 GiB, over 6 GiB, each with count and bytes) and the bytes under each top-level prefix. About 1,600 `ListObjectsV2` calls for 1.6 million keys: minutes. **ETA:** the run's view estimates time left from the scan: small objects remaining at the run's objects/s, plus large bytes remaining at its large-object MB/s | a scan of `pigeon-fly-damp-jazz-data` gives 108,641 objects and 222.8 GB with its histogram; a running run shows time left, and `put_large` and `idle_ms` in its record |
| V1: a window of objects per shard, with a lane for large ones | `buckets.import` (`machine`: `current` becomes a window), `runtime/worker` (`import::execute`) | The machine holds up to `WINDOW` objects in hand (8; set by the host, 1 keeps today's behaviour), each in its own phase, and asks for their effects in one batch. The host runs a batch's effects concurrently (`join_all`), each admitted against the memory budget and the subrequest count as now. Small objects keep flowing while a large one waits for memory: a waiting object holds its slot but not the window. **Order and checkpoints:** manifest lines are written in listing order, buffered until the objects before them are decided. The checkpoint's `after_key` is the last key with everything before it decided, so a resume re-asks at most a window's worth (all writes are idempotent). **Snapshot:** a snapshot of 0.4.2 (one `current`) resumes as a window of one; the new field defaults empty, so the change is additive | on the fake S3, a page of small objects with `WINDOW = 8` takes under a fifth of the wall time of `WINDOW = 1`, with identical manifest lines and verdicts; a large object waiting for memory does not stop the small ones behind it |
| V2: smaller parts, sized per object | `runtime/worker` (`import::stage_parts`, `copy_parts`, `together`) | The part size is `max(8 MiB, ceil(size / 10,000))`, rounded up to a MiB: 8 MiB for objects up to about 80 GB, larger only where R2's 10,000-part limit needs it. R2's minimum is 5 MiB, except for the last part. A large object then holds 16 MiB, not 32 MiB, so the 64 MiB budget moves four at once. Raise `MEMORY_BUDGET` only after V0's peak-memory figure shows the room | four large objects are in flight at once in one alarm; the blobs equal 0.10.0's |
| V3: shards on Durable Objects of their own | `runtime/worker` (`import`, `runtime.rs`), `buckets.import` (`MAX_SHARDS`) | Each shard steps in its own instance of the same `Importer` class, by name `<space>/<run>-s<i>`. So each has its own 128 MB, its own subrequests per alarm and its own CPU. **No new class:** the same binding (`IMPORTER`), so no migration and no change to the planner or the space's record. The space's instance (by the space's id, as now) stays the coordinator: it takes and admits starts (`admit_shard` unchanged), keeps run records and the shards' sums, fans out stop, and keeps **the index**. Shards ask it for `lookup` in batches (`LOOKUP_BATCH`, one RPC each), and send it each manifest part's index lines at `write`. A shard's own snapshot is in its own SQLite. Two shards may still both decide `upload` for the same bytes; the second put finds the blob, as now. `MAX_SHARDS` goes from 8 to 32 (a wider range accepted, so additive) | 8 shards on their own objects move at least 4 times the large-object bytes per hour of 4 shards in one object, on the same source; stop on the parent stops every shard object **Done in 0.16.0** (left: the 1.5 TB run's shard count) |
| V4: large objects without the read-back | `buckets.s3` (sign `PUT`/`POST`), `runtime/worker` (`import::put`), settings; the owner's R2 token | T3's open item. With an R2 API token (Object Read & Write on the content bucket only) as two Worker secrets named in the space's settings, the put of a staged object is one server-side `CopyObject` (up to 5 GB) or `UploadPartCopy` per part (above), with the metadata replaced, then a `HEAD` as now. The bytes cross R2 once, not three times. Without the secrets, `put` stays as now. **Trust:** the SHA-256 is the stage's, checked as it was read from the source; the stage is create-only under the run's prefix. To confirm on a live bucket: that a copy works on an object written through the binding, and whether R2 checks a full-object SHA-256 on complete. **The stage cannot be the blob** (T3): its key is the SHA-256, known only after the whole read | with the token set, a 100 MiB object's put sends no part bytes through the Worker; `put_large` falls by the share V0 measures; blob and metadata equal 0.10.0's |
| V5: less idle time | `runtime/worker` (`import`), planner (`limits.cpu_ms`) | Re-arm at once whenever a run has work. Write the run's record every few slices, or when its status changes, instead of every slice. With V3, each shard object's alarm only steps its own run. `SLICE_MS` goes from 20 s to 60 s once V0 shows CPU per alarm. Ask for `limits.cpu_ms` (up to 300,000) in the Worker's upload, since hashing at hundreds of MB per alarm nears 30 s of CPU. This is a planner change (see Versions) | `idle_ms` under 10% of shard wall time in a 1-hour run |
| V6: objects over 2 GiB | `runtime/worker` (`import::stage_parts`, `copy_parts`), `buckets.import` (snapshot) | A stage and a put resumable across alarms. Kept in the run's snapshot: the multipart upload id, the parts done with their ETags, and the hash states. **SHA-256:** the midstate (eight words and the length), advanced with `sha2::compress256`; parts are multiples of 64 bytes, so there is no tail but the last. **BLAKE3:** each part's subtree chaining value (`blake3::hazmat`: parts are a power of two of 1 KiB chunks, aligned), merged at the end. Then `skip_over` may rise to R2's object limit (5 TiB); only V0's scan says whether the dataset needs it | on the fake S3, a 20 GiB object is staged across several alarms (one isolate restart forced between them) and its blob's SHA-256 and BLAKE3 equal a one-pass hash **Done in 0.16.0** (midstates kept in the Importer's SQLite beside the snapshot; BLAKE3 as its chaining stack) |
| V7: balance by bytes | `runtime/worker` (`import`, the coordinator) | Only if V0's scan or V3's run shows a shard left alone with the biggest objects. Instead of the fixed split by key hash, the coordinator lists the source and leases batches of keys still to do (after its index lookup, so `unchanged` keys never leave it) to the shard objects as they finish the last. A resume is the lease table. It replaces T4's split inside V3's objects; the start job and approval are unchanged | in a 1-hour run, no shard object idles while another has more than one batch left |
| V8: the procedure for 1.5 TB | docs, `web.console` (the form) | A scan (V0); a dry run limited to the largest prefix for 30 minutes; then one real start sized from the scan: `max_minutes` for the estimate times 2, `max_bytes` at the scan's total, `skip_over` from the histogram, and shards from V3's measurement. The form shows the scan beside the proposal | the 1.5 TB import is approved once and runs to the end |

**Expected gains (targets, measured by V0 after each release).** V1 takes small objects from
about 1/s to about 6–8/s per shard. V2 doubles the large objects in flight per object. V3
multiplies both by the shard count, bounded by the source. V4 removes two of a large object's
three R2 crossings. Together, the target is at least 40 MB/s on large objects and at least
50 objects/s on small ones. That would put 1.5 TB of mostly large objects at about 10 to
12 hours, against about five days at the test run's 3.4 MB/s.

**Order and releases.**

1. **Release A** (runtime 0.12.0): V0, V1, V2 and V5 without `cpu_ms`. All are in the
   Importer and `buckets.import`'s machine, independent of each other except that V1 uses
   V0's timings.
2. **The owner's step for V4**, in parallel with release A: an R2 token for the content bucket,
   its two secrets through an approval, and the settings naming them.
3. **Release B** (the runtime release after 0.13.0, which plan L took): V3, V4 and V6, then V7 if A's or B's measurements call
   for it.
4. **V8** on the 1.5 TB bucket.

**The test run.** `…-e0d195` runs on as it is. When release B is live on damp-jazz:

- **If `…-e0d195` is still running:** the owner stops it in the console. Then one new start
  is proposed with the new settings (for example, 16 shards). It is a new run, not a resume,
  because its shard count differs: it lists the bucket again, and the index answers
  `unchanged` for every object already copied (same key, ETag and size) without reading it.
  That costs about 110 listings and the lookups: minutes. Its timings over the remaining
  large objects are the measurement for V8.
- **If it has finished** (at its current pace, about 11:30 UTC on 2026-12-12): the
  measurement moves to the 1.5 TB bucket itself, by V8's scan and 30-minute dry run.
  T2's dry run stages nothing, so it measures the source's reads alone.

**Versions.** `buckets.import` stays at `^0.4`, so damp-jazz's pin is unchanged: `scan`,
`WINDOW` (a window of one is today's run), a wider `MAX_SHARDS` and the resumable stage's
snapshot fields are additive, with defaults that read today's snapshots. If a phase cannot
keep a 0.4.2 snapshot resumable, it is breaking (0.5.0 with a migration), and every space
pinning `^0.4` needs a record change. That should be avoided. `buckets.s3` (V4) gains `PUT`
and `POST` signing: additive. `web.console` and the runtime move with them. **V5's
`limits.cpu_ms`** changes what the planner uploads for a Worker. It is a planning change, so
the release README's "plans from" row moves for that release. It is kept out of release A, so
that A plans from 0.11.0 onward, like 0.11.1.

Open, to settle in the phase named:

- **V0:** which bucket the 1.5 TB is in, and which space imports it (damp-jazz's
  `damp-jazz-data`, or another), so that the scan is proposed against the right selection.
- **V0:** whether Cloudflare's per-invocation subrequest limit is still about 1,000 on the
  spaces' plan. If it has been raised, `SLICE_SUBREQUESTS` and the 6 GB ceiling rise with it.
- **V3:** how many shards for the 1.5 TB run (16 to start), and whether B2 throttles above
  some number of parallel ranged `GET`s on one bucket.
- **V4:** the token's scope and lifetime (the owner's), and where its two secret names live in
  the settings.
- **Cost:** R2 storage for 1.5 TB (about 22 USD a month at R2's list price), and B2's
  per-`GET` charge for roughly 200,000 range reads (cents). Data from B2 to Cloudflare carries
  no egress charge. To be confirmed against both providers' current prices before V8.

**Found on the way (V5).** Built without `limits.cpu_ms` (kept out of release A). Re-arming
was already at once: the alarm answers now whenever a running run has no `sleep` pending, and
the Importer sets its alarm 0 ms ahead; only an alarm that fails waits a minute. `SLICE_MS`
(20 s) is read only through `Host::slice_ms`. What went between effects, measured on the
fakes (four shards of 500 small objects, the source at 100 ms a request, the state bucket at
50 ms an operation, 5 s slices): about 21 state-bucket operations an alarm, most in turn
(two listings and five record reads in `pick_up`, a `GET` and `PUT` per run's record, and the
parent's sums: four shard reads, then its own `GET` and `PUT`), 16.6% of shard wall time
idle; 2.6% with a free state bucket (the rest is each slice's tail and the shards' uneven
ends). Reading at once (both listings, the changed records, the shards' records) and summing
from the records the alarm just wrote: 17 operations, 9.1%. Keeping a running run's record
every `KEEP_SLICES` (3) slices or `KEEP_MS` (60 s), whichever is first, and summing a sharded
run only after an alarm that kept a shard's: 9 operations, 6.1%. A status change (taken,
ended, failed, idle) or a `sleep` is kept at once; the snapshot is still saved every slice.
So a running run's figures in its record, its view and `pigeon status` are now at most about
a minute old, not a slice (T0's note). `RunRow` gains `kept_ms` and `unkept`, both defaulted:
a row 0.10.0 wrote keeps its record at its next slice. At 20 s slices these costs are a
quarter of the fakes' share, so they do not explain the test run's quarter idle alone. What
remains, for V0's `idle_ms` to split: memory waits behind large objects (V1, V2), and the
alarm's tail: every run of an alarm waits for the slowest's last batch past the deadline, so
one shard's large `put` idles the others; V3's shard objects end that. V0's `idle_ms` should
be measured per run as its slice's wall time from the alarm's start to its end, so it counts
that tail.

**Found on the way (V2).** Built in `runtime/worker`'s `import`: `part_size(size)` is
`max(PART_MIN, ceil(size / PARTS_MAX))` rounded up to a MiB (8 MiB up to 10,000 × 8 MiB, about
83.9 GB, so 9 MiB from one byte more; 525 MiB at 5 TiB), and `Host::part_of` holds it (tests
set their own). It is derived from the object's listed size each time (`Ask::Stage`'s and
`Ask::Put`'s `size`), never stored: no snapshot or record field changed, and a stage written
by 0.10.0 in 16 MiB parts is put in 8 MiB ones, since `copy_parts` reads the stage by offset
(the two need not agree). The small/large line is still the first read of `SINGLE_MAX`
(16 MiB): a full first read is cut into two 8 MiB parts, and a part larger than it (objects
over about 168 GB) is filled by a further read before it goes up, so every part but the last
has the same size (R2 asks that) and no more than two parts' bytes are in hand. Admission is
`2 × part_size` for a stage or put of a large object, so 64 MiB holds four. **Subrequests per
large object double** (one read and one upload per 8 MiB, not per 16 MiB): an estimate of
about 2 per 8 MiB for a stage and 3 for a put (4 when the isolate lost the stage and the put
stages it again). So, until V6 cuts a stage or put across alarms, the largest object one alarm
can stage and put falls from about 5 GB to about 2 to 3.9 GB: a 2 GiB object's put that must
stage again first makes about 1,030 subrequests, past the about 1,000 that V0 is to confirm.
`skip_over` at 2 GiB stays safe for a put with its stage in hand (about 520); V0's subrequests
per alarm will show whether a lower `skip_over` or V6 is needed first. An object of exactly
16 MiB is staged in parts by the host though the machine's `multipart` is `size > SINGLE_MAX`
(as before V2; its blob is the same).

**Found on the way (V0).** Built: `put_large` (a put of `Host::chunk` bytes or more) is timed
apart from `put`, as `stage_large` is, and shared as a `TIMED` effect. `Timings` gains
`wall_ms` (the run's time since it started, with the runs it continues; summed over shards, so
shard time), `idle_ms` (`wall_ms` less every effect's `ms`, computed when the figures are shown:
`Timings::at`), `peak_bytes` and `subrequests` (maxima over the alarms that stepped the run:
`Import::alarm`, set at the end of each run's slice from `Together::peak` and `Together::sent`,
so a run that ends early in an alarm sees the alarm's count so far, not its total). All four are
left out while 0, so a 0.10.0 snapshot and record read and resume unchanged; a continued run
whose record predates them counts its effects' time as wall time (no idle time made up). A
`subrequests` near 800 means the alarm stopped for the cap, not for its time; with `idle_ms`
that is what V5 needs. **The scan:** `scan = true` on the start job; the machine's listing phase
counts each page into `Import::scan` (`content.manifest::Scan`) and asks the next page, nothing
else. It is checked restrictively: refused as a dry run (a scan writes nothing either way, so
one spelling), with more than one shard (one listing is enough; a sharded scan would list the
bucket n times), with `keys`, `only_keys`, `only_over`, `resume`/`resumes`, `revalidate` or
`reopen_kept_archives`. So a stopped scan is not restarted from its checkpoint: it is started
again (minutes, at about 1,600 listings for 1.6 million keys). Its figures are in the run's
record (`Queued::scan`, kept at each slice) and its report (`Report::scan`). **Prefixes are
paths:** the top-level prefixes (the first segment below the listed prefix, 200 by name in key
order, the rest `other`) stay in the space's own record, report, run view and `pigeon status`;
the federated `imports` read shares `Scan::shared` (count, bytes, sizes, large objects) and never
a prefix. **Time left:** a moving run that is not a scan gets `eta_s` from the most recently
queued scan of the same account, bucket and prefix that ended `done`, among the runs the console
reads (the 20 most recently kept, `RUNS_SHOWN`): small objects left at the run's `objects_per_s`,
plus large bytes left at `stage_large` bytes over `stage_large` + `put_large` ms. Summed over
shards, that large rate is one object in flight's, so the estimate errs long while several large
objects move at once (V2 and V3 make that the common case: the rate should then be divided by
the objects in flight, which V2's accounting can give). Without such a scan, no time left is
shown. A scan older than the 20 runs read is not found: start a new one. Open for the live
check: the 108,641 objects and 222.8 GB of `pigeon-fly-damp-jazz-data`, and whether one alarm's
`subrequests` reaches the cap with 4 shards. **Failed tries** (added after the live run, from about 18:40 UTC on
2026-12-11, asked `stage` about twice per object at 0.8 objects/s, which fits a first try failing
and a 2 s `BACKOFF_MS` pause): each effect's timing counts `retries` and `failed`, the timings
count problem codes (`problems`, codes only, 32 by name, the rest `other`) and the time paused
(`retry_sleep_ms`). Counted in the machine's `failed()` by the batch's first effect, so a
batch of several asks (a flush) is counted as its first. An effect's `count` still includes its
failed tries (the host times every try), so `count - retries - failed` is the tries that
answered. `pigeon status` and the run views say them (`retries: stage 2 (buckets.s3.answer 2)`).
They cross to an approver as counts and codes.

**Found on the way (V1).** Built as `buckets.import` 0.4.3 (additive). The machine keeps
`window` (slots, each with its own phase, the effect it waits on, its pause after a failure,
and its lines once decided) beside `current`; `width` is the host's (`Import::set_width`, set
at every load; the Worker's `WINDOW` is 8, 1 is 0.4.2 effect for effect: every transcript
replays unchanged through the host at width 1, and a 0.4.2 snapshot passes the same
transcript under the old code and the new). A run recorded with `current` finishes that
object alone, then fills its window. **The host does not join a batch whole:** it starts each
window effect as a future of its own and answers the machine with those that end
(`Answer::Each`, each with the effect it answers), starting the next as they come; so an object
being read slowly, or waiting for memory, holds one slot and the others go on (a joined batch
would hold the small objects behind every large read). Listing, lookups, flushes, pauses and
the end are asked only with nothing under way, so each page drains the window once. Lines are
counted (tally, `after`, `seen`) only when everything before them is decided; a decided
object's SHA-256 is `seen` at once, and of two objects of the same bytes the one staged second
waits for the first's decision, so verdicts equal one at a time's unless the second is staged
first (then the labels swap; the bytes kept are the same). **Budget:** writes under way count
against `max_writes`/`max_bytes`, so it is never passed; but objects answered out of order can
spend the last writes after an object that then cannot write: their blobs stay (a later run
finds them `duplicate`) and their lines are not recorded. **Scratch** is keyed by run and
object (`held_key`, `zip_slot(run, key)`), and after every step the host lets go of what the
run holds of objects no longer in hand (`Import::holding`), in place of the drop before each
stage. Zips' members stay serial within their object. **Figures:** each window effect counts
as one of `SLICE_EFFECTS`, and is estimated and admitted alone against `SLICE_SUBREQUESTS`;
at 6 subrequests a small object (stage 1, head 1, put 4), an alarm's 800 move about 130 small
objects whatever the window, so with the window the subrequest cap, not the slice's 20 s, ends
most alarms: V5's prompt re-arm matters more. Effect times are each effect's own and now
overlap: `timings.effects` sums can pass the wall time. **Idle time, merged with V0:**
`idle_ms` (same name and shape) is now the wall time less the time any of the run's effects
was under way, which the slice measures (`Busy`: an interval per run, opened by its first
effect under way and closed by its last) and gives the run before every step
(`Import::busy`, kept in the snapshot as `busy_ms`), so a flush and the report hold it.
`Timings::at(elapsed, busy)` adds it to the idle time carried from continued runs (`carry`
now carries `idle_ms`; `sum` adds each shard's once). A host that measures none, or a run
recorded before it, is taken to have run its effects one at a time (V0's rule, exact for
those runs); the Worker starts a new run's measure at 0. In V5's test of four shards with a
slow state bucket, the shards' effects sum to 117 s over 28 s of shard time: V0's rule would
say no idle time, the measure says 6.8 s. **Failed tries, merged with V0:** a window slot's
failure is counted as the object in hand's (`retries` or `failed` by its effect, its codes,
and the pause, though a slot pauses without asking `sleep`). A scan only lists at any width.
On the fake S3 with 100 ms per request, 42 small objects took 1.9 s at width 8 against
12.5 s at width 1, same lines.

**Found live (runtime 0.12.0, 2026-12-11).** damp-jazz's run `…-b2e15e` (8 shards on 0.12.0,
continuing `…-e0d195`) showed what had slowed the test run since about 18:40 UTC: nearly every
object's first `stage` failed once with `buckets.s3.answer` and its retry succeeded (1,311
retries for 1,247 objects in its first minutes), and the 2 s pause before each retry took 43
of its first 50 minutes of effect time. It began at a point in the bucket's key order, so it
looks like the objects', not load. The code covers any answer from the source outside 2xx and
any `fetch` that failed, and only the code was kept. Runtime 0.12.1 keeps the latest message of
each code in the run's own timings (`Timings::messages`, URL queries left out, never shared) and
pauses a quarter of a second before a first retry (`BACKOFF_MS` 250 ms, then 5 s). The
message decides the fix proper.

## S: import and hydrate, in two stages

**Why.** The test bucket (about 210 GB on Backblaze B2) showed that a hosted import's limit is
the source, not R2: B2 served 1 to 5 MB/s an object, answered `503 SlowDown` and dropped
connections. An alarm has 15 minutes, so one object could be at most about 1 GB. Cloudflare's
own migration service, Super Slurper, copies a bucket from an S3-compatible source into R2
outside any Worker's limits. So the work splits in two:

1. **`buckets.import`** (new): Super Slurper copies the source bucket 1-to-1 into a bucket of the
   space's own, `<space>-temp-<source bucket>[-<date>]`. Same keys, same bytes. It is not the
   data bucket.
2. **`buckets.hydrate`** (today's `buckets.import`, renamed): reads that bucket inside R2 and
   turns its human-readable files into the blob structure the space needs for data analysis
   (`blobs/sha256/…`, manifests under `ingest/runs/<run>/`, the content index). R2 to R2: no
   throttling, and reads in milliseconds.

The 1.5 TB dataset is then one Super Slurper job and one hydrate run, both approved once.

**Names.** The temporary bucket is `<space>-temp-<source bucket>-<YYYY-MM-DD>` (the day the
import is approved, UTC), for example `home-a-temp-photos-a-2026-12-13`. R2 names are lowercase
letters, digits and hyphens, 3 to 63 characters, with no hyphen at either end. The rules, in
`buckets.import::temp_bucket(space, source, day)`:

- The source's name is lowercased, any other character becomes `-`, and runs of `-` collapse.
- With the date, if that fits 63 characters.
- Else without it.
- Else the source part is cut and ends `-<6 hex of its SHA-256>`, so two long sources never
  share a name.
- A name already in the account is refused (create-only). A second import of the same source
  on the same day ends `-2`.

**What does not change.** One approval per start, by the owner's passkey. Every write in the
data bucket is create-only, and a blob's bytes are checked against its SHA-256. One index per
space. Nothing reaches the account except through an approved proposal or the executor's
short-lived minted tokens (`cloud.tokens`). The B2 source key stays two Worker secrets.

| Phase | Where | What | Done when |
|---|---|---|---|
| S1: the engine's fixes | `runtime/worker` (`import`), `buckets.import` | V9 to V12 (0.13.3: a repeatable manifest part, fair turns, a stage within an alarm, a lost alarm seen). Then V6 (a stage and a put resumable across alarms: upload id, parts and hash midstates in the snapshot) and V3 (a Durable Object per shard, `MAX_SHARDS` 32). They hold for any source, so they come first. | V9 to V12 as their rows say; V6's 20 GiB object across alarms with one isolate lost; V3's shards on their own objects **Done in 0.13.3 and 0.15.0** |
| S2: hydrate from R2, tuned for R2 | `runtime/worker` (`import`), `buckets.import` (`SourceSpec::R2`), the planner (`limits.cpu_ms`) | A source of kind `r2`: a bucket of the space read through its binding, with no signing and no `fetch`. **Reads:** ranged `get`s hashed (SHA-256, BLAKE3), resumable (V6). **Writes without a stage:** the source is already in R2 and does not change under the run, so a blob is written by piping the source object's body into the data bucket's `put`, with `sha256` set so R2 checks the bytes. Its bytes never enter WebAssembly. Above 5 GiB the same is done as a multipart upload of piped ranges. The limits below change for an `r2` source only; a `s3` source keeps today's. | On the fake R2, a 6 GiB object becomes a blob without a stage, with metadata equal to a staged one's; small objects reach 30/s per shard on the fake's latency **Done in 0.16.0** (left: the rates measured live) |
| S3: `buckets.import` becomes `buckets.hydrate` | `capabilities/buckets/import` to `capabilities/buckets/hydrate`, `runtime`, `web.console`, `runtime/cli`, the spaces' records | The crate, component and capability id (`buckets.hydrate`, 0.5.0, **breaking**: a space's record names it). Its writes (`buckets.hydrate.start`), the console's labels and routes (`Hydrations`), the CLI (`pigeon hydrate start | restart | status`), and the run ids (`<date>-<account>-<space>-<bucket>-<tail>`, unchanged in form). The Durable Object class stays `Importer` and its binding `IMPORTER`: renaming it needs a Cloudflare class migration for no gain. Its SQLite (the index) is kept. **Migration:** each space that selects the capability changes `[capabilities."buckets.import"]` to `[capabilities."buckets.hydrate"]`, pin `^0.5`, in one proposal. The release that brings it reads only the new name. | `cargo xtask check` with no `buckets.import` left but in changelogs, `lineage.md` and `releases/`; a space's record with `buckets.hydrate` plans and runs as before. **Done in 0.14.0** (left: the record's rollout) |
| S4: the new `buckets.import`, by Super Slurper | `capabilities/buckets/import` (new, 0.1.0), `cloud.tokens`, `runtime/worker` (the executor), `web.console`, `runtime/cli` | **The job:** the selection's source (account, endpoint, region, bucket, prefix) and the temporary bucket's name. **Approved once** (`buckets.import.start`). **The executor then:** (1) mints a token that creates that one bucket, and creates it; (2) mints the job's credentials: an R2 token for Object Read & Write on that bucket alone, lasting the job's approved time at most (a new kind in `cloud.tokens`, revoked when the job ends, swept after its expiry like any other); (3) creates the Super Slurper job (`POST /accounts/{id}/slurper/jobs`, `overwrite: false`, source `vendor: "s3"` with B2's endpoint and the space's source secrets, target `vendor: "r2"`); (4) keeps the job's id in the run's record. **While it runs:** each executor alarm (the 5-minute watch) reads `…/progress` (objects, transferred, skipped, failed), and `…/logs` for each skipped or failed key. **Stop** pauses the job (`…/pause`), **Abandon** aborts it. **At the end:** the run lists both buckets and compares keys and sizes (ETags differ: Super Slurper does not keep them). Its report holds the counts, every key missing, skipped or of another size, and the bucket's name for the hydrate. | On a fake Cloudflare API: an approved import creates the bucket, starts the job with credentials for that bucket only, follows its progress to `completed`, revokes the credentials, and reports a key that the logs said failed; a long name falls back as the rules say **Done in 0.17.0** (left: the live checks, by hand on a small bucket) |
| S5: the temporary bucket's life | the planner (`spaces.host`: `[buckets] imported`), `cloud.cloudflare`, `web.console` | To hydrate from it, the Worker binds the bucket: `[buckets] imported = ["<name>", …]` in `.pigeon/host.toml`, each bound `IMPORTED_<n>`, never served, through a normal proposal (a planning change). The hydrate's form offers each imported bucket as its source. **Removal**, once a hydrate of it is done and the owner chooses: a proposal sets an R2 lifecycle rule that expires every object after a day, then a later proposal unbinds and deletes the empty bucket. Until then it is a 1-to-1 copy of the source, kept at R2's storage price. | A bucket imported, bound, hydrated, emptied and removed, each by its own approval **Done in 0.16.0**; the hydrate form offering an imported bucket in 0.17.0 |
| S6: the 1.5 TB procedure | docs, `web.console` | (1) A V0 scan of the source, for its size histogram. (2) `buckets.import`: one Super Slurper job, followed in the console. (3) The import's report checked: every key there, the same sizes. (4) Bind the bucket (S5). (5) `buckets.hydrate`: 16 to 32 shards (V3), no `skip_over` (V6), a 30-minute dry run first, then the real run. (6) The temporary bucket removed when the owner chooses. | The 1.5 TB dataset hydrated: every source key in a manifest, blobs and index complete |
| S7: the content bucket kept tidy | the planner (`spaces.plan` `Step::TidyBucket`, `spaces.host`), `cloud.cloudflare`, `cloud.tokens` | A run cut off mid-object leaves multipart uploads unfinished (R2 bills them as storage, never lists them as objects) and stages under `ingest/stage/`: at damp-jazz, 253 GB beside 218 GB of blobs. The plan of a space that selects `buckets.hydrate` keeps two lifecycle rules in its content bucket, beside the bucket's others (read and written back as they are, since a write replaces every rule): `pigeon-abort-unfinished-uploads` (every key) and `pigeon-delete-stages` (`ingest/stage/`), each after 3 days (`TIDY_DAYS`). A run's stages are its own and a restart is a new run, so only a run idle mid-object for 3 days loses one, and reads that object again. | A hydrating space's plan sets both rules once, then reads them `ok`; the owner's rules kept **Done in 0.18.0** |

**Pigeon's limits, for an R2 source.** Today's limits were set for a slow S3 source in one
Durable Object. For `r2` (S2, with V3 and V6):

| Limit | Today (B2) | For an R2 source | Why |
|---|---|---|---|
| Largest object (`skip_over`) | 2 GiB (512 MiB in the last run) | none: R2's 5 TiB | V6 resumes across alarms |
| Shards | 8, in one object | 16 to 32, one object each (`MAX_SHARDS` 32) | each its own 128 MB, CPU and subrequests |
| Window per shard (`WINDOW`) | 8 | 32 | R2 answers in milliseconds; small objects are round trips |
| Slice (`SLICE_MS`) | 20 s | 60 s | fewer snapshot saves per object |
| CPU per alarm | 30 s (Cloudflare's default) | 5 minutes (`limits.cpu_ms` 300,000) | hashing is the work now |
| Large objects at once (`LARGE_AT_ONCE`) | 1 per object | 2 per shard object | only the hash read holds memory |
| A large object's write | staged in 8 MiB parts, its bytes through the Worker three times | piped from the source, R2 checking its SHA-256; 64 MiB parts above 5 GiB | no stage |
| Subrequests per GB | about 250 to 400 | about 65 (one 16 MiB read each, and the put) | bigger reads, no stage |
| Memory per object (`MEMORY_BUDGET`) | 64 MiB | 64 MiB (unchanged, now per shard) | the isolate's 128 MB |

`SLICE_SUBREQUESTS` stays 800 unless the account's Worker limit is confirmed higher.
`BACKOFF_MS` stays as it is.

**To confirm live, before S4 is built.** Each could change the design:

- That Super Slurper takes B2 as `vendor: "s3"` with B2's endpoint. The docs list B2 as tested;
  the API's vendors are `s3`, `gcs` and `r2`.
- Which permission groups the slurper endpoints need, and whether the job's target credentials
  must last the whole job.
- Whether the target bucket must exist first.
- Whether `Content-Type` and custom metadata come through unchanged.
- That an R2 binding's `get` body can be `put` into another bucket with `sha256` set, without
  being read into the Worker.
- B2's egress to Cloudflare. The Bandwidth Alliance has made it free; check it on this account.

**Order and releases.**

1. **0.13.3**: V9 to V12, as planned (S1).
2. **0.14.0**: S3, the rename (breaking), alone. Each space's record moves to `buckets.hydrate`
   in the same rollout.
3. **0.16.0** (0.15.0 went to plan W and A): V6 and V3 (S1), S2, and S5's binding (a planning
   change, so it plans from itself only).
4. **0.17.0**: S4, the new `buckets.import`, with the live checks above done first by hand on a
   small bucket.
5. **S6** on the 1.5 TB dataset.

The current hydrate-style runs on damp-jazz go on as they are until 0.14.0.

## L: lent names on a space's own zone, pigeon.fly as the registry

Proposed 2026-12-11 with the owner. windy-glue's zone, willowgraysen.com, lends first-level
names to the owner's spaces as pigeon.fly does today:

- `windy-glue.willowgraysen.com` is windy-glue's, beside `windy-glue.pigeon.fly`: its console,
  its federation identity, and `mail@windy-glue.willowgraysen.com`.
- `damp-jazz.willowgraysen.com` is damp-jazz's, beside `damp-jazz.pigeon.fly`: its headless
  federation endpoints, and `mail@damp-jazz.willowgraysen.com`.

Then the services that know the `mail@…pigeon.fly` addresses move to the new ones, and
pigeon.fly stops serving lent names. **pigeon.fly is not retired: it becomes the registry.**
Every lent label stays registered there, and a registration can hand any of its capabilities to
another zone. pigeon.fly then serves nothing for a name whose capabilities are all handed over,
but keeps the name, so it can never go to anyone else.

**Decided with the owner.**

- **One label, one space, across the federation.** A lent label is its space's id. Every lender
  in the federation may lend a label only to the space pigeon.fly registered it to. So
  `damp-jazz` may be lent by pigeon.fly and by willowgraysen.com, both to damp-jazz, and by no
  lender to anyone else. A label stays registered while its capabilities are handed elsewhere,
  and the 180-day reuse delay starts only when the registration itself ends.
- **pigeon.fly's registration is the anchor; a zone lends by delegation.** pigeon-fly's
  `[[lend]]` row for a label gains a `delegate`: which space may lend the label, under which of
  its zones, for which capabilities. A zone lender's `[[lend]]` row is valid only with a
  matching delegation, signed by pigeon-fly's lending key.
- **Independent control on each side.** Each capability (`site`, `mail`) of each name is turned
  on and off separately: on pigeon.fly by its `[[lend]] for`, on the zone by the zone lender's
  `[[lend]] for` (within the delegation), and the delegation itself by pigeon-fly. Each change is
  one proposal of one space. Each space keeps its own runtime pin.

**What blocks it today** (read from the code, runtime 0.12.0):

1. **A borrower lends nothing.** `spaces.core`'s host check refuses `[leases]`, `[lend_key]` or
   `[lend]` beside a `[lender]` (`host.rs`: "a borrower ([lender]) lends nothing"). windy-glue
   borrows `windy-glue.pigeon.fly`, so it cannot lend. In the Worker, a borrower never consults a
   lease table (`runtime.rs`: `!s.borrower() && serve::lent(..)`).
2. **A space never lends to itself.** Refused by `check_peer` ("a space does not grant
   itself"), by the offer check in `spaces.names` and by "a borrowed name is not in the space's
   own zones". At runtime the lender would forward to its own `workers.dev` address, which it
   serves as its own preview, and the borrower side would check the signature against
   pigeon-fly's pin.
3. **One lender per borrower.** `[lender]` is one table: one name, one key. The Worker refuses a
   forwarded request whose `x-pigeon-lent` is not that one name. damp-jazz cannot take both names
   at once.
4. **The console's name is fixed.** It is `[lender].name` for a borrower, else the primary zone's
   apex (`worker/src/space.rs`, the CLI's `console_name`). That name is also the federation
   identity (the issuer, `https://<name>`, and the `aud` checked on every call) and the passkeys'
   RP ID. There is no alias: a peer's `[[trust]]` row pins one issuer.
5. **No passkey enrolment on a second domain.** `identity.passkeys`' `enrolled(person, rp_id)`
   documents "enrolling one on a new console domain is approved with a passkey they already
   have", but nothing calls it: there is no such ceremony.
6. **No registry.** `Taken` is one lender's view of one zone: its reserved labels, routes and
   leases. Nothing checks a label against another lender's.

### The model

```toml
# pigeon-fly's record: the registration. `for` is what pigeon.fly still serves itself;
# `delegate` is what windy-glue may serve for the label under willowgraysen.com.
[[lend]]
name = "damp-jazz"
to = "damp-jazz"
for = ["site", "mail"]
delegate = [{ lender = "windy-glue", zone = "willowgraysen.com", for = ["site", "mail"] }]

# windy-glue's record: the zone lender. Each row needs pigeon-fly's delegation.
[[lend]]
name = "damp-jazz"
zone = "willowgraysen.com"
to = "damp-jazz"
for = ["site", "mail"]
registry = "pigeon-fly"

# windy-glue's own name on its own zone: a lease to itself (L3), only for its own id.
[[lend]]
name = "windy-glue"
zone = "willowgraysen.com"
to = "windy-glue"
for = ["site", "mail"]
registry = "pigeon-fly"

# damp-jazz's record: two borrowed names, both labelled with its id.
[[borrow]]
name = "damp-jazz.pigeon.fly"
from = "pigeon-fly"

[[borrow]]
name = "damp-jazz.willowgraysen.com"
from = "windy-glue"
```

- **A registration with `for = []`** holds its label and serves nothing on pigeon.fly: no
  route through its lease table, no mail onboarding, no rule. When no row serves anything, the
  lender's plan drops the wildcard record and route, and the wildcard MX and SPF.
- **The delegation statement.** Applying a `delegate` makes pigeon-fly's Worker sign, with
  `LEND_KEY`, `{label, to, lender, zone, for, iat}` for each row. Withdrawing a delegation, or
  narrowing its `for`, signs a new statement that replaces it. windy-glue reads the statements
  through federation (a new shared read, `spaces.names.delegations`, in pigeon-fly's `[[share]]`
  and windy-glue's `[[accept]]`) on the executor's schedule (every ten minutes) and on every
  plan. A label whose statement is gone or narrower is answered as never given, and its mail is
  refused at once, before any plan runs: pigeon-fly alone can stop willowgraysen.com from serving
  a name. The plan then shows windy-glue's row as over its delegation, and the owner removes it.
- **The registry's key** is pinned in the zone lender's host settings, as a borrower pins its
  lender's key today: `[registry] space = "pigeon-fly"`, `key = "<lending key's public half>"`.
- **Uniqueness.** A zone lender with `[registry]` lends only labels the registry delegates to it.
  pigeon.fly's `Taken` stays the one namespace.
- **A new name** is generated by the zone lender and registered in both spaces. windy-glue's
  `create` and `propose` read the registry's `Taken` through the same share (pigeon.fly confirms
  the label is free), generate a label, and write both rows: pigeon-fly's registration
  (`for = []`, with `delegate` to windy-glue) and windy-glue's `[[lend]]`. The two proposals are
  made together and approved together on windy-glue's console. pigeon-fly's applies first and
  checks the label against `Taken` again, so of two racing names the registry refuses the
  second; windy-glue's row is refused until its delegation statement exists. pigeon.fly serves
  nothing for a name registered this way.
- **A host may lend and borrow.** `[lender]` becomes a list (`[[lender]]`; one table is still
  read as a list of one), one entry per borrowed name, each with its own key and `for`. A space
  that owns a zone may hold `[leases]`, `[lend_key]` and `[lend]` beside its `[[lender]]`
  entries. The Worker checks a forwarded request against the entry whose name is in its
  `x-pigeon-lent`.
- **The console's name** becomes a setting, `console_name`, in host settings: one of the
  space's borrowed names or its own lent names, defaulting to today's choice. The console
  answers on every name the space has (each with its own RP ID). The federation identity is
  `https://<console_name>`, and every other console name is an alias the Worker also accepts as
  `aud`.
- **Peers accept aliases.** A `[[trust]]` row gains `aliases = ["https://…"]`: issuers that
  verify against the same keys under the same platform label. A platform is relabelled in two
  proposals: the alias first, then the label.

### Phases

| Phase | Where | What | Done when |
|---|---|---|---|
| L0: the owner's checks | windy-glue's account; the session's environment | No `*.willowgraysen.com` DNS record or Worker route, no subdomain Email Routing on willowgraysen.com that pigeon did not set (the plan stops on them). Confirm that a Worker may fetch another Worker's `workers.dev` address in the same account (the handover to damp-jazz); if not, L4 uses a service binding. Add `windy-glue.willowgraysen.com` and `damp-jazz.willowgraysen.com` to the session's authenticated hosts, as the `pigeon.fly` names are today | the account read shows a clean zone; a session reaches both new hosts |
| L1: the record and settings | `spaces.core`, `spaces.host` | `[[lend]] delegate` and `registry`; `for = []` on a registration; `[[lender]]` as a list, `x-pigeon-lent` matched per entry; a host owning a zone may lend while it borrows; `[registry]`; `console_name`; `[[trust]] aliases`; `[lend."<host>"]` keyed by the full host as well as by label (two zones may lend one label). All additive: today's records and settings read and plan unchanged | fixtures: windy-glue's and damp-jazz's L records check; today's three records check unchanged; a zone lender's row without `registry` under `[registry]` is refused |
| L2: the registry | `spaces.names`, `spaces.federation` | The delegation statement (sign, verify, replace); `check` of a zone lender's row against it (label, `to`, zone, `for` within); `Taken` from the registry's labels; the share `spaces.names.delegations`; the self-lease allowed only where `to` is the lender's own id and `registry` delegates it (every other self-grant still refused) | fixtures: a delegated row checks; a row past its delegation, a label delegated to another space, and a self-lease of another label are refused; a narrowed statement narrows |
| L3: the plan | `spaces.plan` | A borrower with a zone carries a lender's steps: the wildcard AAAA and route on `*.willowgraysen.com`, a mail lease's subdomain onboarding, explicit AAAA, `mail@<host>` rule, and the zone's wildcard MX and SPF beside the apex's catch-all. The self-lease plans its mail and DNS like any lease, and no origin or forward destination of its own. A registration with `for = []` plans nothing; the last one serving removes the wildcard and route | fixtures: windy-glue's L record plans two mail subdomains and the wildcard beside its custom domains and catch-all, which read ok; pigeon-fly with every row `for = []` plans the wildcard's removal |
| L4: the Worker and the command line | `runtime/worker`, `runtime/cli`, `identity.passkeys` | Per host: own zone, own lease (served in-process: console, gate and mail as on a borrowed name, no forward or signature; its mail stored, then forwarded with the space's own `email.receive` forward, as the apex's is), lease to another space (forward and handover, as pigeon-fly does), borrowed name (checked against its `[[lender]]` entry). A delegation fetched on schedule and checked on every lent request and message. The console on each name; `console_name` as issuer; aliases taken as `aud`. **A passkey on a new console domain**: signed in on one name, the owner begins enrolment on another; the new credential is kept only after an assertion from an existing passkey, bound to the new RP ID (`enrolled` used, an audit record). The CLI's `console_name` from settings; `pigeon status` shows, per lease, the last message received | native tests: each kind of host answers as its own; a withdrawn delegation answers as never given within one fetch; the second-domain enrolment refuses without the old passkey |
| L5: release | `runtime/releases/` | One runtime release carrying L1 to L4. Planning crates change, so its `compat.json` lists only itself. Each space upgrades in a proposal of its own before any record change | the three spaces on it; their plans read unchanged |

### Rollout

Each step is one proposal, approved from windy-glue's console (pigeon-fly and damp-jazz are
headless). A step is done only when `/_pigeon/console/status` shows it applied and its check
passes. Until step 7 every old name keeps working, so each step can be undone by the reverse
proposal.

1. **Upgrade** pigeon-fly, damp-jazz, then windy-glue to L5's release, one proposal each.
2. **pigeon-fly delegates.** `delegate` on the `windy-glue` and `damp-jazz` registrations, to
   windy-glue under willowgraysen.com, for `site` and `mail`. The share
   `spaces.names.delegations` to windy-glue. Check: windy-glue's console reads both statements.
3. **windy-glue lends.** `[registry]`, `[leases]`, `[lend_key]`; the two `[[lend]]` rows;
   `[lend."damp-jazz"] origin`, and `forward_to` the owner's address (the one windy-glue's own
   mail forwards to; kept in windy-glue's private settings, never here);
   `[[accept]]` of `spaces.names.delegations`. Check: `windy-glue.willowgraysen.com` shows the
   gate, an unknown `*.willowgraysen.com` answers alike, and a test message to each new
   `mail@` is stored in the right space and reaches the owner's mailbox.
4. **damp-jazz borrows the second name.** `[[borrow]] damp-jazz.willowgraysen.com`, and a
   second `[[lender]]` entry with windy-glue's lending key. Check: `pigeon status` from damp-jazz's
   repository with `--origin https://damp-jazz.willowgraysen.com`.
5. **windy-glue's console on the new name.** The owner enrols a passkey on
   `windy-glue.willowgraysen.com`, approved with the existing one. Check: sign in there and
   approve a no-op proposal.
6. **Federation moves.** In order, so that no step locks the owner out:
   1. pigeon-fly and damp-jazz add `aliases = ["https://windy-glue.willowgraysen.com"]` to
      their `[[trust]]` row for windy-glue. windy-glue adds the damp-jazz alias to its row.
      Approved from the old console.
   2. windy-glue sets `console_name = "windy-glue.willowgraysen.com"`, and damp-jazz sets
      `console_name = "damp-jazz.willowgraysen.com"`. Check: a remote approval from the new
      console reaches each of pigeon-fly and damp-jazz.
   3. Relabel: each `[[trust]]` platform, `[[share]]`/`[[accept]]` peer and `approvers` entry
      moves to the new name. Each headless space's `approvers` lists both names in one proposal
      and drops the old name in the next, so it always has an approver that works.
   4. Issue new proposer keys for damp-jazz and pigeon-fly under the new platform names, and
      revoke the old ones.
7. **The addresses move (the owner).** Every service that knows `mail@windy-glue.pigeon.fly` or
   `mail@damp-jazz.pigeon.fly` changes to the willowgraysen.com address. The records follow:
   the `forward_to` copies that name the old addresses, and pigeon-fly's own `forward_to`, which
   names `mail@windy-glue.pigeon.fly` and so must move before step 8 (the one change to
   pigeon-fly's own mail; otherwise its site and mail are exempt). The
   owner watches `pigeon status`'s last message per lease until the old names are quiet for as
   long as they choose.
8. **pigeon.fly stops mail.** pigeon-fly's registrations drop `mail` from `for`. Its plan removes
   each name's subdomain Email Routing, rule and AAAA, and the wildcard MX and SPF. The
   borrowers' pigeon-fly `[[lender]]` entries drop `mail`. Check: a message to an old address
   is refused, and the new ones still arrive.
9. **pigeon.fly stops serving.** The registrations go to `for = []`. pigeon-fly's plan removes
   the wildcard and route. The borrowers drop their `*.pigeon.fly` `[[borrow]]` row and its
   `[[lender]]` entry. The old names answer as names never given: no redirect, nothing linking
   them to the new names; `damp-jazz.pigeon.fly` stays only as the registry's record. Check:
   an old name answers byte for byte as an unknown `*.pigeon.fly` name; windy-glue's
   `[[lend]]` rows still verify against their registrations, and the status of all three
   spaces reads applied.

**Done when** pigeon.fly serves no lent name and plans no wildcard; both spaces answer only on
willowgraysen.com; both registrations and their delegations remain; and a lease of either label
to any other space is refused.

**Settled with the owner (2026-12-11):**

- **Old names after step 9** answer as names never given, with no redirect. They are no longer
  an external surface; each label stays only as the registry's record of whose it is.
- **New spaces' names** are generated by the zone lender (windy-glue) once pigeon.fly confirms
  the label is free, and registered in both spaces (above, "A new name").
- **Mail at both new names is forwarded** to the owner's address, as the apex's mail is:
  `mail@windy-glue.willowgraysen.com` by windy-glue's own lease, `mail@damp-jazz.willowgraysen.com`
  by its lease's `forward_to`.
- **pigeon-fly's own space is exempt.** Its site at pigeon.fly, `hello@` and its catch-all stay
  as they are. Only its lent names stop being served, and its own `forward_to` moves off the
  old address it names (step 7).

**Found live (runtime 0.12.1).** With failed first reads paused a quarter of a second, the run
copied 146 objects in its first 50 s with 12 retries, then reached a stretch of large objects and
stopped deciding any: for 18 minutes no large object finished (`stage_large` stayed at 21) and
the shards moved a few dozen objects between them, while their records were still kept. V2's
admission counted a large object as two 8 MiB parts, so 64 MiB admitted four at once, but its
first read is still a whole 16 MiB, and the isolate copies each body between JavaScript and
WebAssembly. The likely end is an isolate over its 128 MB, restarted with the large objects lost
in flight. 0.12.2 counts a large object as 0.10.0 did (two chunks, two at once). Raising it again
waits for a measure of the isolate's real memory, not the admitted bytes.

**Found live (runtime 0.12.2 to 0.13.0).** Two at once still stood still: after the upgrade no
shard recorded anything for three and a half hours, and Worker uploads did not move it. An
alarm whose isolate is lost on each try is retried a few times and then not set again, and only
an order (`/start`, `/stop`) set it; the console offers Stop once, so a stopping run whose objects
in hand never end could not be ended. Each order moved the shards a few minutes. The source's
retries were Backblaze's `503 SlowDown` (0.12.1's kept message), so more shards add retries, not
throughput. 0.13.2: the executor orders `/wake` every 5 minutes while a run is under way (an
alarm only when none is set), Stop now ends a stopping run without its objects in hand (the
restart asks them again), and one large object is staged or put at a time in an alarm.

**Found live (runtime 0.13.2).** The restart (`…-b2e15e-2`, 8 shards, `skip_over` 2 GiB) ran
from 04:47 to 17:00 UTC on 2026-12-12. It took the run from 41,941 to 81,486 objects and from
3 GB to 58.8 GB read, with 228 large objects put. Large objects no longer stood still for hours
at a time, but the run ended stuck, three ways:

- **Shard s7 failed at 08:19**, with "the manifest could not be written (runtime.import: another
  part is at …-s7/manifest/00000034.jsonl)". `Host::write` puts a manifest part create-only and
  then indexes its lines. If the isolate is lost after that write and before the slice saves its
  snapshot, the resumed slice decides the same objects again. The index now holds them, so some
  that were `upload` become `unchanged` or `duplicate`. The part comes out with other bytes, and
  "the same bytes again is done" does not hold. A part written once is not repeatable after a
  lost isolate.
- **Shards s1 to s6 kept nothing after 09:10, while s0 went on alone until 15:48.** `step_due`
  steps a run marked `deferred` alone in the next alarm. A run is marked so when its batch's
  subrequest estimate is over half of `SLICE_SUBREQUESTS`: a stage of about 1.6 GB or more, or a
  put of about 1.1 GB or more (8 MiB parts, `subrequests_of`). A shard with a run of such objects
  is deferred again by each lone alarm, so the alarm never steps the others. The watchdog cannot
  see this: the alarm is set and runs.
- **s0 then stood still from 15:48.** One `stage` is never cut across alarms (V6), and an alarm
  has 15 minutes of wall time. Backblaze answered 1 to 5 MB/s per object, with `503 SlowDown`
  and dropped connections ("Network connection lost" on a 1080p `.m4v`). At that pace an object
  of about 1 GB or more cannot be read in one alarm. The isolate is cut off, and the object is
  asked again, without end.

So the next run (`…-f3dd7e`, 8 shards, `skip_over` 512 MiB, a fresh start whose index answers
`unchanged` for what was copied) leaves those objects out, counted `too_large`. 0.13.3 makes the
three faults impossible or visible, and V6 brings the large objects in.

### Release 0.13.3: fixes found live on 0.13.2

Each phase is in the runtime's Importer (`runtime/worker/src/import`) unless it names another
crate. No snapshot, record or planning change: 0.13.3 plans from 0.13.0. `buckets.import` stays
`^0.4`.

| Phase | Where | What | Done when |
|---|---|---|---|
| V9: a manifest part repeatable after a lost isolate | `import::Host::write` | When the part is already there with other bytes, compare the two parts' source keys, in order (`content.manifest::parse`). If they are the same keys, the part there is the one written: index its lines (not the new ones) and answer done. The lines kept are those first decided, and the counters of the resumed slice are corrected from the part there (the machine is told its lines, as for a part it wrote). If the keys differ, it is still `another part is at …`: a real conflict. | On the fake S3, a part written, the isolate then lost before the snapshot (the test drops the scratch and replays the slice from the last snapshot), and the slice resumed: the run ends `done`, each key once in the manifest, and the index and counters equal a run with no loss |
| V10: fair turns between shards | `import::Host::step_due`, `RunRow` | A run stepped alone (`deferred`) gives way. Its row keeps `alone_ms`, and the next alarm after a lone one steps every other due run first, without it. The deferred run goes alone again only after the others have had a slice. With V3 (a Durable Object per shard) this goes away, since each shard has its own alarm and subrequests. | On the fake S3, one shard of 4 with 10 objects whose estimate is over half the subrequests, and 3 shards of small objects: every shard's record is kept at least once in every 3 alarms, and the run ends `done` |
| V11: a stage that fits an alarm | `import::stage_parts`, `copy_parts`, `ports::Fetch`, `buckets.import` (a problem code) | Three parts. **A deadline:** a stage or put of parts checks the time before each part. At `STAGE_MAX_MS` (12 minutes, under the alarm's 15), it aborts the multipart upload and answers a problem `import.too_slow` with `Next::AskPerson`, which the machine does not retry and counts as `failed` with the object's key and size. **Ranges retried in place:** a ranged read that fails (`503 SlowDown`, a connection lost) is tried again up to 3 times, 250 ms then 5 s apart, without starting the object again. **A guide for `skip_over`:** the run's record gains the large-object read rate (`stage_large` bytes over its time), and the console's start form suggests a `skip_over` that fits 10 minutes at that rate. | A source answering 1 MB/s: a 2 GiB object fails `too_slow` within 12 minutes, the alarm goes on, the run ends with it listed among failures; a range failing twice then answering is staged without starting again; the form suggests a `skip_over` |
| V12: a lost alarm seen | `runtime.rs` (`Importer::alarm`), `import` (`Timings::note`) | The Importer keeps `began_ms` and `ended_ms` of its last alarm in SQLite. An alarm that finds the last one began and never ended notes `import.alarm_lost` on each run it steps, with the time ("an alarm begun at 15:48:20 never ended"), kept as the problem's message (0.12.1). The run's record and the console then show it. The executor's watch logs each `/wake` that found no alarm. | A test that begins an alarm, drops it, and runs the next: the run's record carries `import.alarm_lost` with its time |

**Built for 0.13.3** (not yet released; buckets.import 0.4.5, web.console 0.10.4): V9 to V12
as above. The codes are `buckets.import.too_slow` and `buckets.import.alarm_lost`. The
large-object read rate is taken from the record's timings (`stage_large`), not a field of its
own; the console says it with each run's timings and its start form suggests the `skip_over`
from the newest run that staged a large object. A range is tried again up to 3 times after its
first try (pauses 250 ms, 5 s, 5 s), and only ranges after an object's first read.

**Order.** V9 and V10 first: each stops a run outright. Then V11, then V12. All four go in one
release, 0.13.3, rolled out to damp-jazz alone (the other spaces run no import). windy-glue's
console needs no change: `import.too_slow` and `import.alarm_lost` show as problem codes, and
the console already shows those.

**Then V6** (in release B) is how the objects over `skip_over` come in. A stage and a put
resumable across alarms make the alarm's 15 minutes a limit on a part, not on an object. Until
then, the objects left out are listed in each run's report (`skipped` / `too_large`, or
`failed` / `too_slow`), and a run limited to them (`--key`, or a prefix) brings them in once V6
is live.

**For the 1.5 TB dataset.** The test bucket says that with Backblaze's pace and 8 shards in one
Durable Object, large objects are the limit. Before V8: a V0 scan of the real bucket for its
size histogram, then V3 (shards on their own objects) and V6, then V4 if the owner gives the R2
token.

**L1 built** (spaces 0.9.0, spaces.host 0.5.0): `[[lend]] registry` and `delegate` (`for = []` a
registration), the own lease (`to` and `name` the space's id, under a registry; every other
self-grant still refused), `[[trust]] aliases` (`Trust::issues_as`), `[lender]` one table or a list
(`lenders`, `lender_for`, `is_borrower`; one entry still written as the table), `[registry]`,
`console_name`, `[lend."<label>.<zone>"]` (`lease_host`). spaces.host lets a borrower that owns a
zone lend; checks each `[lender]` entry against a `[[borrow]]` labelled with the id, and each
`[[borrow]]` against an entry; requires every `[[lend]]` row under `[registry]` to name it; and
holds `console_name` to the space's names (`Space::console_name`, `console_names`). The Worker
and the CLI read the console's name through `Space::console_name`; a single lender behaves as
before.

**L2 built** (spaces.names 0.4.0, spaces.federation 0.1.4, spaces.host 0.5.1): `delegation`, the
registry's signed statement (`Delegation`, `pigeon-delegation:v1` and sorted JSON, signed with
the lending key; `Statements` served by the shared read `spaces.names.delegations`, verified all
or nothing against `[registry] key`; the newest per label, lender and zone wins, so a narrower
one narrows and a registration that drops a `delegate` withdraws it). `check_delegated` holds a
zone lender's row to it (label, `to`, lender, zone, `for` within), and
`LeaseTable::delegated` drops a row it no longer covers, so the name answers as never given.
`Taken::with_registry` refuses a label the registry holds; `register_pair` writes a new name's
registration (`for = []`, `delegate`) and the zone lender's row. The own lease is whole by
itself and answers `Forwarding::Own` / `MailForwarding::Own` (served in process); a `for = []`
row plans and forwards nothing. spaces.federation takes a `[[trust]]` row's aliases as its
issuer. spaces.host reads each lease's origin by its own label and zone.

**L4a built** (the runtime's first half: the console on several names, the federation identity;
no runtime version moved, nothing released). The console's `Config` holds a relying party per
`Space::console_names()` name (`parties`, the console name's first and still `rp`); the issuer is
the console name's origin. Each request is answered with its host's relying party
(`Console::on(host)`, decided in `console_answer` for a borrower's signed host and a lender's
own names), so each name has its own passkeys, sign-in, challenges and origin check; sessions stay
host-only cookies. Every console name's origin is taken as an incoming assertion's `aud`
(`Config::answers_to`). A passkey on another name: `DOMAIN_BEGIN` and `DOMAIN_FINISH` on the name
signed in on, the grant kept in the console's state; on the other name the gate's enrolment form
takes the grant where it takes the first passkey's code, keeps the passkey `approved by` the old
one, audits it and signs in there; a spent grant is the one refusal. Settings › Passkeys offers
the other names. `pigeon trust-key` issues as the console name and, with `--aliases`, lists the
other console names as `aliases`; `pigeon status` names the console it reached. A space with one
name answers as before. Left for the second half: a lent request verified against the
`[[lender]]` entry its `x-pigeon-lent` names (the Worker still pins the first), the own lease
served in-process, the delegation fetch and the zone lender's mail.

**L3 built** (spaces.plan 0.8.1, spaces.names 0.4.0): a borrower with a zone that lends carries a
lender's steps for its own zone: the wildcard record and route to its own Worker, each mail
lease's Email Routing, records and `mail@` rule, the zone's wildcard MX and SPF, the lease table
and the lending key, while its custom domains, Email Routing and catch-all read as before. The
own lease plans like any lease, ruled to the space's own Worker, with no origin and no forward
destination of its own. A registration (`for = []`) plans nothing; once no row serves a zone, its
wildcard, route and wildcard MX and SPF are removed, and a name that drops `mail` loses its rule
and records (only what pigeon's ledger holds) and its Email Routing: `disable_email_routing`
turns it off, and the provider removes the MX and SPF it wrote at the name, so the old name
answers no mail lookup (spaces.plan 0.8.1, cloud.cloudflare 0.4.2: `DELETE
/zones/{zone}/email/routing/dns` with the name, then any of those records left; cloud.tokens
0.1.5). Only a name the ledger holds, never a zone's apex, whose Email Routing and catch-all stay.
A borrower without a zone still lends nothing. Today's three shapes plan to the same
digests as before (`spaces/plan/tests/zone_lender.rs`).

**L4b built** (the runtime's second half: lending beside borrowing; no runtime version moved,
nothing released). A space that owns a zone and lends (a lender, or a borrower with `[leases]`
or `[[lend]]` rows) answers a name under its zone that no route serves from its lease table, as
the space may serve it now: its own lease is served in process (the console and the gate on
that name with its own relying party, the page at `/`, everything else the one refusal after
the floor); another space's lease is forwarded and its mail handed over, signed with
`LEND_KEY`, its `forward_to` copy sent; anything else answers as a name never given. A borrower
with a zone that lends nothing, a plain lender and a plain borrower answer as before. Mail to
`mail@` (and `mail+tag@`) the own lease is kept in the space's own store and forwarded with the
apex's forward, its loop header naming the space. A forwarded request and a handover are
checked against the `[[lender]]` entry their `x-pigeon-lent` names. The registry answers
`spaces.names.delegations` (where its `[[share]]` row shares it with the caller) with its
record's statements signed now with `LEND_KEY`, only the caller's. A space with `[registry]`
fetches them with its trust key every ten minutes on the executor's alarm (which then wakes at
least that often), on the cron, and before a plan when the last try is a minute old; verifies
them all or nothing against `[registry] key`; keeps the last good set at
`_pigeon/delegations.json` (a fetch that fails or does not verify keeps it and says why); and
answers every lent request and message from `LeaseTable::delegated`, so a withdrawn or narrowed
delegation answers as never given within one fetch (and within the isolate's 30 seconds);
before the first fetch nothing a registry names is served. Each handover and own-lease message
marks `_pigeon/lease-mail/<host>.json`; the status read and `pigeon status` show, per `[[lend]]`
row, its last message, and under `[registry]` when the delegations were fetched and how many
are in force. Not built: `pigeon names new` (the registry shares no read of its taken labels
yet). Untested against Cloudflare: the fetch, the handover and Email Routing paths, the
alarm's cadence.

**L5: released as runtime 0.13.0** (2026-12-11; bundle `sha256:61e0eff4a043ea0350b3187460b8aa6e520082ae9a56683b02d3aac57db6d5c6`). It carries L1 to L4b. Planning crates changed
(spaces 0.9.0, spaces.host 0.5.1, spaces.names 0.4.0, spaces.plan 0.8.1, cloud.cloudflare
0.4.2), so its `compat.json` lists only itself: each space upgrades in a proposal of its own
before any record change (rollout step 1). V's release B takes the next version. Untested on
Workers until the rollout: the own lease's in-process serving and mail, the signed forward and
handover from a borrower with a zone, the delegation fetch on the executor's alarm, R2 writes of
`_pigeon/delegations.json` and `_pigeon/lease-mail/`, a token exchange between two live Workers,
and the Email Routing disable call (`DELETE /zones/{zone}/email/routing/dns` with a subdomain's
name; at step 8 one name is dropped first and the registry's apex mail checked before the next).

**Rollout, found live (2026-12-12).**

- Steps 1 to 4 applied (pigeon-fly `71e7124a`, damp-jazz `6f240fa3`, windy-glue `d4788171`;
  `b718f20e`; `f2c8ca67`; `b60df4f9`).
- **The Email Routing disable call is subdomain-scoped.** Tried on the retired
  `windy-bay.pigeon.fly` (`2a25a9b6`): its records and ledger entry went, and pigeon.fly's
  apex and the two lent names kept routing on with their records; test messages to
  `hello@pigeon.fly` and `mail@windy-glue.pigeon.fly` arrived. Step 8 can drop both names in
  one proposal.
- **The delegation fetch and a token exchange between two live Workers work.** windy-glue read
  pigeon-fly's statements over federation and kept them (2 in force).
- **The first fetch after `[registry]` is applied waits for the alarm.** The executor's alarm was
  armed hourly before the apply, so nothing was tried for 17 minutes and both names answered
  as never given. A dry plan (`POST /_pigeon/console/plan`, any body, with the proposer key)
  fetches at once. To fix in the next release: fetch when an apply adds or changes
  `[registry]`, or rearm the alarm for it.
- **Wording:** the plan line "make the lending key: … its public half to the site bucket" names
  the site bucket even when `[lend_key]` is in the data bucket; the step writes where
  `[lend_key]` says.

**Rollout 5 to 6.3, found live (2026-12-12).**

- Step 5: the owner enrolled a passkey on `windy-glue.willowgraysen.com` with a grant from the
  old name. Step 3's test messages reached the owner's mailbox and both leases recorded them
  (a few minutes after sending).
- Step 6.2: with `console_name` set, `pigeon` reaches the console at the new name, where a
  proposer key the session's proxy holds for the old name is not sent; `--origin
  https://<old name>` plans and proposes until 6.4's keys.
- Step 6.3: `approvers` cannot list both names: an approver must name a `[[trust]]` platform,
  and after the relabel only the new one exists. One proposal moves the trust row, the peer
  and the approvers together; its approval is checked by the Worker still running the old
  record, and later approvals arrive signed as the new console name. Each record keeps the
  old issuer as an alias until step 9.
- **A Worker cannot call its own lent names.** Cloudflare: "Routes cannot be the target of a
  same-zone `fetch()` call". windy-glue calling damp-jazz at `damp-jazz.willowgraysen.com`
  (its own route) would reach the placeholder address, so its trust row for damp-jazz keeps
  `issuer = "https://damp-jazz.pigeon.fly"` with the new name an alias until runtime 0.13.1,
  which answers a federation call to a name the space lends in-process, through the lease
  table, as any request to that name. Before step 9, windy-glue runs 0.13.1 and its row's
  issuer moves to the new name. 0.13.1 also fetches the delegations on the first signed-in or
  proposer request when they were never fetched.

## W: one site bucket, the gate as a setting, private access

Decided 2026-12-12 with the owner. Each space serves its site from one bucket, `<space>-site`,
in place of `<space>-public-site` and `<space>-gated-site`. Privacy comes from object keys,
not from which bucket holds an object: private files live under `_private/` in the same
bucket, and the Worker reads them only for a signed-in owner. The site template decides what
is private from front matter and the site's own settings, as well as from the record's
`[[access]]` paths.

**Decided with the owner.**

- **The gate is a host setting.** `[gate]` in `.pigeon/host.toml` gives its path (under
  `/_pigeon/`, by default `/_pigeon/gate/`) and what an unsigned request gets.
  - `unsigned = "refuse"` (the default) is today's obscure gate: an empty 404, never a
    redirect. pigeon-fly and damp-jazz keep it.
  - `unsigned = "redirect"` sends a request that needs a session to the gate and back.
    windy-glue uses it.
  - Names a lender answers but hasn't leased stay `refuse`, so "unknown" and "refused" still
    can't be told apart.
- **A private page without a session.** On a `redirect` space it goes to the gate. On a
  `refuse` space it gets the site's 404 page with a sign-in link. Every 404 carries the link,
  so a visitor can't tell whether the page exists.
- **Private categories leak nothing.** A private tag makes its entries private. Without a
  session, no public file names the tag.
- **Private axes are set in config.** A whole timeline track or one value on it can be
  private. Its value never reaches a public file. The entry stays public unless it is marked,
  and `public_view` chooses between leaving the value out (`omit`, the default) and the
  redaction bar (`redact`).
- **The owner sees the whole site.** A signed-in owner reads `_private/<key>` first, then
  `<key>`. Pages that list entries are also built in a private view that includes the private
  entries.
- **Sign-in on the apex.** The passkeys' RP ID is the console's name, so the apex can't run the
  ceremony itself. The console's gate signs the owner in and hands the site host a one-use
  ticket (60 s), which the site host exchanges for its own 12-hour cookie.

| Phase | Where | What |
|---|---|---|
| W1: one bucket | `spaces.host`, `cloud.cloudflare`, `runtime/worker` (serve), `runtime/cli` (staging) | `[buckets] site` replaces `public` and `gated` (**breaking** for host settings). The `SITE` binding is the one site bucket, and `GATED` is gone. Every site read goes through one function that refuses `_pigeon/` always, and `_private/` without a session. The old buckets are deleted later, by a separate proposal. |
| W2: the gate and private reading | `web.routes` (gate), `spaces.names` (lend), `runtime/worker` (gate, serve, console) | `[gate] path, unsigned, site_link`. The site session handoff (`/_pigeon/site/sign-in`, `…/ticket`, `…/session`, `…/sign-out`), with each session in the audit. `_private/` responses are `private, no-store` and skip the cache. |
| W3: access in the template | `web` (front matter, `site.toml`), `web.templates.site`, `web.blocks` (timeline) | `access` in front matter, `tag_access` and `public_view` per collection, `access` on timeline tracks and values. The owner overlay, private assets (`site.private_asset`), the `site.access` conflict, and leak tests over every public file. |
| W4: a flip to public is shown | `web::publish`, `runtime/cli`, `web.console` | The audience changes between the published manifest and the new one. `pigeon check` and `propose` print the pages that become public. |

**Built (2026-12-12).**

- web.routes 0.5.0: the gate's prefix, and site tickets and sessions.
- spaces 0.10.0 and spaces.host 0.6.0: `[buckets] site` and `[gate]`, plus a plan note naming
  the paths a publish makes public.
- spaces.names 0.4.1, cloud.cloudflare 0.4.3, web.console 0.10.4.
- web 0.5.2, web.blocks 0.5.2 and site 0.2.8: the access model.
- In the runtime: `site_object` is the only way the site bucket is read, plus
  `/_pigeon/site/*`.

**Found while building.**

- Old `[buckets] public` and `gated` are refused when settings are read, with a message that
  says what to write. They are not accepted for a release.
- On a site host that isn't a console name, sign-in goes through `/_pigeon/site/sign-in`,
  because the passkey belongs to the console's name.
- In `redirect` mode, every unsigned miss on a site redirects, since a private page might be
  there. In `refuse` mode, every 404 carries the link.
- A lender still refuses an unsigned request to a lent name rather than forwarding it. So a
  borrower's `redirect` applies only on its own lease, its own zones, or with a session.
- Site sessions are for the owner (a console session) only. `[[access]]` members are not
  admitted yet.
- Site tickets need the Worker secret `MINT_KEY`. Expired tickets that were never used are not
  swept yet.
- A headless console (damp-jazz) signs nobody in, so nobody reads its private pages.
- A public page the browser cached before sign-in may still show after it, until the cache
  expires.
- A gate path moves for a lender and all its borrowers together (each borrower's
  `[lender] gate`).
- `omit` shows what the timeline shows without the private item (for example the public group
  around a private span). Public timeline lists and charts drop private items.
- Before this work, the timeline list hid only each item's own `redact` text, while the chart
  hid every `redact` text in the file.
- A static file is private when only private files name it (found by a text scan).
  `site.private_asset` warns when a private entry names a static file a public one also names.

**Released in 0.15.0**, with plan A, which plans from itself only.

**Found rolling out 0.15.0 (2026-12-12): 0.17.1.** A proposal is planned by the Worker that
answers, so a space steps onto a release that plans differently with the pigeon of its old
Worker and settings that Worker reads. The old Worker refuses `[buckets] site` and `[gate]`,
and 0.15.0 refused `public`/`gated`, so no step existed. 0.17.1 reads the old pair without
`site` as `site` = `public`, with a note. The rollout is two proposals per space:

1. Pin 0.17.1 with the old settings, proposed by the pigeon built at the Worker's runtime.
2. Once 0.17.1 answers: `[buckets] site`, `[gate]`, and the record's `[[site]] bucket`,
   proposed with this pigeon.

0.15.0, 0.16.0 and 0.17.0 are never pinned for this step: they refuse the pair.

**Found at windy-glue's step 2 (2026-12-12): 0.17.2.** Step 2 failed after creating
`windy-glue-site`: "the Worker has no binding for bucket windy-glue-site", 0 of 236 objects
put. The executor writes a publish through the running Worker's bindings, and the Worker that
binds the new bucket is uploaded last. 0.17.2 has the executor name the buckets its Worker
binds; a publish to another goes through the R2 object API on the run's write token, which
then carries R2 write. The site is in the new bucket before the Worker serving from it is
uploaded. The step is the same with 0.17.2 in place of 0.17.1; 0.17.2 plans as 0.17.1 does, so
step 1 from a 0.17.1 Worker is proposed with this pigeon.

**Then (2026-12-12): 0.17.3.** The step to 0.17.2 was refused at its run, "the plan changed
since it was made": the failed step 2 had made `windy-glue-site`, and a failed run did not read
the account again, so proposals were planned against the read from before it until the hourly
read. 0.17.3 reads the account after a failed run as after an applied one. Step through 0.17.3.

**Rolled out (2026-12-12 and 13).** windy-glue, pigeon-fly and damp-jazz answer 0.17.3. windy-glue
and damp-jazz took both steps: windy-glue serves `windy-glue-site` with `[gate] unsigned =
"redirect"`, and damp-jazz has `damp-jazz-site` (empty) with the default `refuse` and
`buckets.hydrate` back on. pigeon-fly had no `[buckets]` (its site was in `pigeon-fly-site`
already), so it took one step. Left: on or after 2026-12-19, one proposal per space deletes
`<space>-public-site` and `<space>-gated-site`.

**Rollout** (as amended by 0.17.1 above).

1. Release the runtime.
2. In each space's `host.toml`, set `[buckets] site = "<space>-site"` and remove `public` and
   `gated`. Set `[gate]` (windy-glue `redirect`; the others keep the default).
3. Propose, and the owner approves. windy-glue goes first, because `web.console` changed.
4. Check the live site against the old bucket, object by object.
5. A week later, a proposal deletes `<space>-public-site` and `<space>-gated-site`.

## A: Cloudflare Artifacts as the git host of windy-glue and damp-jazz

Decided 2026-12-12 with the owner. windy-glue's and damp-jazz's repositories move from GitHub
to Artifacts in the spaces' Cloudflare account. Artifacts becomes their only git host.
pigeon-capabilities and pigeon-fly stay on GitHub.

- One namespace per space, named by its id, holds the canonical repo `<id>/<id>` and a work
  fork `<id>/<id>-work`. The record says `repo = { kind = "artifacts", namespace = "<id>",
  repo = "<id>" }`.
- **Only the Worker moves the canonical main**, by fast-forward from the work fork when an
  agent asks it to land a branch (`pigeon land <branch>`). Landing needs no passkey: it runs
  under a standing grant. An agent fixes conflicts by merging or rebasing on the fork and
  landing again. The owner's passkey still approves every deploy.
- Agents get git tokens from the console with their proposer key:
  - read tokens for either repo, up to 24 h;
  - write tokens for the fork only, up to 1 h.
  A canonical write token needs a proposal the owner approves; it's used once, to seed the
  repo.
- Every push arrives as `cf.artifacts.repo.pushed` on a Queue the Worker consumes, and becomes
  an audit record. A main move with no landing raises a notice in the console. It is a flag,
  not an approval.

**Found while planning.**

- Artifacts' REST `import` takes public HTTPS remotes only, and both repos are private on
  GitHub. Seeding is a `git push --mirror` with a canonical write token.
- Artifacts has no branch protection, so a write token can move any ref. That is why canonical
  writes belong to the Worker alone.
- Artifacts refuses a file over 32 MiB on push. windy-glue's largest blob is 1.4 MB and its
  whole pack is 28 MiB.
- The record type `Repo::Artifacts`, `git.core`'s packs and bundles, and
  `git.changelog::wants_event` existed before this plan, unused.

| Phase | Where | What |
|---|---|---|
| A1: namespaces, repos, events | `spaces.core`, `cloud.cloudflare`, `cloud.tokens` | `namespace == repo == id`. Plan the namespace, the repo, the work fork, the Queue and the event subscription, create-only. The minted token kinds the executor needs. |
| A2: git through the console | `runtime/worker` (console), `runtime/cli` | `/_pigeon/console/git/token`, plus `pigeon git token`, `git clone` and `git credential` (a credential helper, so no token sits in `.git/config`). |
| A3: seed and cut over | rollout | Freeze GitHub, mirror-push with a canonical write token, compare refs and trees, flip the record, archive the GitHub repo. damp-jazz first. |
| A4: push events | `runtime/worker` (queue, scheduled) | An audit record per push; a notice for an unexplained main move; reconcile by `log`. |
| A5: landing | `git.core` (`protocol`), `runtime/worker`, `runtime/cli` | Smart HTTP v1: upload-pack from the fork, then receive-pack to canonical with the old-value check. Fast-forward only; otherwise it answers `behind`. |

**Built (2026-12-12), released in 0.15.0.**

- spaces 0.10.0: the repository rule.
- spaces.plan 0.9.0: the namespace, repos, fork, Queue and subscriptions, all create-only.
- cloud.cloudflare 0.5.0: the REST client; repo tokens as an effect, never in an outcome.
- cloud.tokens 0.1.7: the Artifacts and Queues groups, and the canonical write-token proposal.
- git.core 0.1.1: `protocol`, tested against `git http-backend` captures.
- transport 0.1.12.
- The runtime's `console/git.rs`, `land.rs` and `pushes.rs`, plus the `queue` handler.
- The CLI's `git` and `land`.

**Found while building.**

- The event subscription's `artifacts.repo` source shape is not in the API reference. The body
  (`{type, namespace, repo_name}`) follows the guide's wording; check it live in A3.
- Repo create, fork and import answers carry a token. It is scrubbed before anything is kept.
- A token revoke can 404 for about a second after create.
- Repo tokens are left to expire; the account tokens that mint them are revoked.
- git reports a stale old value as `ng … failed to update ref`, and "cannot lock ref" on side
  band 2. Both answer `behind`.
- The plan puts the Artifacts steps after the Worker upload, so the queue consumer is
  registered against a Worker that has the handler.
- A landing holds the upload-pack answer and the pack together, so the cap is 32 MiB (the
  isolate has 128 MB).
- Not yet: the push notice is in the status read (`git`) and the audit, but not drawn on the
  console page. Landings are issued to any proposer key, with no standing-grant check yet.
- The executor's mint key and the owner's bootstrap key need the Artifacts Read and Edit and
  Queues Read and Write permission groups. This applies only to a space whose record names
  Artifacts, because only then are they asked for.

**Found starting A3 (2026-12-13): 0.17.4.** The first proposal naming Artifacts could not be
planned: the plan stops when the record names Artifacts and the read holds none, and the
executor's snapshot read Artifacts only for the record its Worker serves, which still names
GitHub. 0.17.4 lets the command line ask for the read (`READ_PATH` with `artifacts`), as it
asks for a zone not yet read. So the cutover is: pin 0.17.4 with the record unchanged, then flip
the record.

**A3, with the owner.**

1. Flip the record and apply the plan. It makes the namespace, both repos, the Queue and the
   subscriptions.
2. Run `pigeon git token --repo canonical --scope write --ttl 3600`. The owner approves it
   with a passkey, and the CLI claims the token.
3. `git push --mirror` from GitHub to canonical with that token. Then push main to the work
   fork with a work write token.
4. Compare refs and trees on both hosts, then archive the GitHub repo.

**Later: immutable history.** This keeps what changed, not every whole
version, in a locked bucket `<space>-history`:

- Each approved site build writes its manifest and only the objects not held yet, by content
  address.
- Each push writes an incremental git bundle.
- An R2 bucket lock holds everything, with old site objects thinned by a policy in the style of
  `content.retention`.

It builds on W1 and A4.

## DH: dehydrate a space

A space keeps its files in B2 and only its mail and catalogue in R2: file blobs leave the data
bucket once their bytes are proven (read back and hashed) in a B2 copy the space can read,
locked there (Object Lock, governance, at least 90 days), and never a blob mail references.

- `content.dehydrate` 0.1.0 (part): the source map, the rules (`judge`), tombstones of reason
  `dehydrated`, purge after a 7-day grace on equal fresh evidence, restore. Built.
- `buckets.dehydrate` 0.1.0 (job): the run over a space, by mode (`inventory`, `verify`,
  `lock`, `tombstone`, `purge`, `restore`), sharded by SHA-256. Built; its README holds the host
  contract. `kit.declare` 0.1.2 makes `buckets/dehydrate` a job folder.
- Built since (0.21.12): the Worker host, the console view and `pigeon dehydrate`.
- **Only with a lighter copy** (`content.dehydrate` 0.1.3, `buckets.dehydrate` 0.1.4, runtime
  0.23.4): with `require_rendition = true` an original leaves the bucket only while the bucket
  holds its checked rendition, looked for in every mode and again just before the delete. Every
  other file stays. A rendition stored in parts has no SHA-256 in R2, so it is read back.
- **The copy where the original is gone** (runtime 0.23.4): a bucket read
  of a dehydrated original names its rendition in the `410`, and gives it when asked (`lighter`),
  said to be the copy and under the grant that reads the original. `pigeon bucket head`, `read` and
  `get` (the whole object into a file) ask for it.
- **From an exported copy** (`content.dehydrate` 0.1.4, `buckets.dehydrate` 0.1.5,
  `buckets.export` 0.1.4, runtime 0.23.5): the data bucket is exported into a B2 bucket of its
  own (`include` keeps mail and the platform's own files out), and `exported` makes a dehydrate
  look for every blob there at its own key. A restore reads that copy with the dehydrate's read
  key, whatever the hydrate selection reads, and reads a key again though the index knows it:
  before, one seen already was taken for unchanged and its purged bytes never came back.
- **A large copy's read outlasts B2's slow-downs** (`buckets.dehydrate` 0.1.6,
  runtime 0.23.6): a read refused
  part way keeps what it hashed and goes on from there, and its tries start anew whenever it came
  further. Before, a refusal lost the slice's reading and the refusals of one copy added up, so
  the largest files were counted failed in the first full check.
- **A dehydrate B2 slows goes on sooner** (`buckets.dehydrate` 0.1.7, runtime 0.23.7): at most
  2 s between blobs, let go within a hundred answers. The first full check, refused about once in
  six blobs, sat at the old 10 s and went at 1.5 blobs a second over 16 shards.
- **A dehydrate of many named blobs runs** (`buckets.dehydrate` 0.1.8, runtime 0.23.8): the index
  is asked in batches (more than about a thousand failed the run), named blobs are spread evenly
  over the shards, and each shard keeps its own mail references. Shards that start together wrote
  one shared object, and R2 refused one of them in the full check, which failed it.
- **A dehydrate locks files never locked** (`buckets.s3` 0.1.6, `buckets.dehydrate` 0.1.9,
  runtime 0.23.9): B2 says `ObjectLockConfigurationNotFoundError` of them, which the first lock run
  took for an error. It locked nothing and did not give up either: files passed over reset its
  count of failures in a row, and no longer do.
- Left: a page that shows files in a browser; nothing does yet, originals included.

## IO: a space's own iOS app

A space can have an app of its own, generic code here and data in the space
([apps.md](apps.md) is the design, [apps-rollout.md](apps-rollout.md) the owner's checklist).
Built, all phases, in runtime 0.22.0; not yet run live.

1. The shell: `apps` 0.1.0, `ios@1` 0.1.0, and its check on a Mac (`ios.yml`).
2. The signing identity: `apps.apple` 0.1.0, `apps.publish.identity`, the key made by the Worker.
3. Releases: `apps.publish.start`, `ci.buildkite` 0.1.1 (the build and its job's token), the
   upload by the Worker.
4. The contract: `web.console` 0.12.0, its Swift types and colours from `cargo xtask swift`.
5. Signing in: OAuth hosted by the console, the association file, panels in the app.
6. Cards answered in the app, and a push when one waits (`cloud.apns` 0.1.1).

- **Decided**: Buildkite's hosted Macs are the builder, behind the `builder` option; the archive
  is built unsigned before the key is handed out; App Store Connect's key never reaches the Mac;
  the app answers cards and never proposes.
- **Left**: the rollout; other spaces' panels in one app (`manifest` lists only its own space);
  signing in to a console on a borrowed name; releases in the console's own views.
