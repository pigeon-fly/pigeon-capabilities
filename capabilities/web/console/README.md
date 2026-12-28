# pigeon-web-console

The console as a capability: its mount, its three passkey-bound writes, its plan inputs, every
space it shows, and the CLI's commands from declarations.

Component `web.console`, layer 2 (Part). The static bundle is `site`'s `console` variant.

```toml
[capabilities."web.console"]
pin     = "^1"
options = { mount = "subdomain", subdomain = "console" }   # console.example.test (the default)
# or
options = { mount = "path", path = "/console/" }            # example.test/console/
```

- `mount`: `options()` (the declared options), `from_options`, `place(&Table, scripted) ->
  Option<Placed>` (host, path, origin, zone, borrowed, own origin). The checks are
  `web.routes`': `console.zone`, `console.path_taken`, `console.shared_origin_scripts`.
- `plan`: `plan_inputs(space, &Table, scripted, pin) -> Served`: `On(PlanInputs)` (the bundle
  `site`/`console` at the pin, the OAuth `ConsoleClient` for its origin, the passkey
  `RelyingParty` for its zone, the cookie, `api`, the DNS name) or `Headless { space }`.
- `writes`: `Write::{Secret, Answer, Revoke}` and `bind(&Write, Step, person, catalogue) ->
  Bound { target, change, digest, purpose }`; a secret binds only its value's hash, and only
  into a slot its capability declares and its console shows. `then(&Write)` says what the
  host does once the passkey verifies.
- `spaces`: `choices(caller, source, records, access, offers, rules) -> Vec<Choice>`: the
  console's own space, the spaces the person is a member of (as far as their role allows),
  and peers sharing with it; `panels(&Choice, catalogue)` and `approvals(cards, …)`.
- `reads`: `read_list` (the browser may call exactly the reads some schema references),
  `allowed`, `"$name"` context arguments (`CONTEXT`, `check_sources`, `bind_args`),
  `render(block, answer, now)`, `check_catalogue`.
- `cli`: `commands(&[Declaration]) -> Vec<Command>`: a read command per read tool
  (`pigeon email import runs`), a proposal per write (`pigeon propose email import start`),
  `space set <capability>`, `secret set <capability> <slot>` (stdin), `approvals`,
  `approve <id>`; `propose_hint` for a panel's "propose a change".
- `ceremony`: a headless space's `approve` and `secret set` on the platform's fixed page
  (`/_pigeon/ceremony/card|slot`), back only to the CLI's loopback address.
- `render`: the space switcher, the cards waiting, and the revoke form, as HTML the runtime
  script places.
- `host`: the console a host serves on its own name until the runtime's (moved from the hosts
  at H1): its paths (`PAGE`, `JS`, `CSS`) and `CSP`, where its objects are kept (`at`, under
  `_pigeon/console/`), the records it keeps (`SessionRecord`, `Stored`, `Proposer`, `State`),
  `Who` a request is from, its `Reply` with its headers (never cached, never framed), and its
  `page(&View)`, `js()` and `css()`: one script and one style sheet, nothing inline, every
  value escaped. The page is centred in a site's column (1076px, 1036px of content), its top bar the wordmark with the
  two views (Proposals, Settings), the switcher and Sign out. Proposals is one timeline
  (`host::timeline`): Waiting for you, Running now (proposals being applied, hydrations and
  imports that move, each run in numbers: checked so far, time left, problems, what it found,
  its shards in a line and a table; Stop after this batch and Stop now) with New run (a
  hydration or an import of a space, its source the selection's, read only; Check and
  Propose), and Past activity (decided proposals and ended runs merged by time, by day, each a
  `<details>`; `PAST_PAGE` to a page, Show older reads the next). Filters by space and kind are
  the script's. Settings is about access, one page of sections (This space, Passkeys, Proposer
  keys in one table across spaces, Secrets, Grants, Trusted spaces: what each shares and when
  its account was last read), all read when it is first opened. Every time is said in words
  (`host::times`: one pure helper, `words(moment, now)`), drawn as `<time>` with its moment in
  `datetime` and the exact time in `title`: in UTC, labelled so, without the script; in the
  viewer's zone with it, said again each minute. No ISO time is shown. Old links
  `#hydrations`, `#hydrations/<run>` and `#imports/<run>` open Proposals (and that run). The
  rest is read when opened from the views under `VIEW`, each a `GET` answered as JSON with HTML
  rendered here: `timeline::past_view` (`PAST`, `?page=N`), `peers_view` (`PEERS`: the trusted
  spaces' waiting cards, their running and past items, their runs' views, New run's forms, their
  proposer keys and secrets for Settings, the switcher's entries and Settings' Trusted spaces;
  a trusted space's runs only where it shares `web.console.imports`, never a path or an error's
  text), a run's view (`imports::RUN_VIEW`, `copies::COPY_VIEW`), and Settings' `space_section`,
  `passkeys_section`, `proposers_section`, `secrets_section` and `grants_section`
  (`tokens_section` still answers, unshown). `at::PROPOSALS_INDEX`, `at::TOKENS_INDEX` and
  `at::READ_AT` name what the host keeps so the first load reads a fixed
  number of objects. Reading and writing the objects stays the host's until the machines (H2).
- `host::federation`: what the console reads and sends across platforms. The shareable reads
  `proposals`, `account` and `proposers` (`SHARED`; `proposers_view`: each key's 12-character
  id, label, dates and revoked, never its hash); an `[[accept]]` row listing no reads reads
  `DEFAULT_READS` (`proposals`, `account`), so `proposers` only where it is named. Proposer
  keys cross by hash only: the command line makes a key and prints a `ProposerRequest`, one
  line, `pigeon-proposer:v1:<space>@<platform>:<key hash>:<label base64url>`; the owner pastes it
  under the trusted space and confirms with their passkey (`REMOTE_PROPOSER_BEGIN` and
  `REMOTE_PROPOSER_FINISH`, sent a `RemoteProposer`: the request, or an id to revoke); their
  host signs `identity.oauth::proposer` and sends it to `PROPOSER` there, whose host checks it
  (`spaces.federation::proposer_in`), requires the owner among its approvers, and keeps
  (`proposer_record`) or revokes (`revoked_hash`: exactly one key with that id) the record.
  A shared proposal that is a capability write names it (`SharedProposal::write`); the
  owner approves it as one (`RemoteTarget::kind`, `RemoteKind::Write`, which their passkey
  binds), so a ceremony for a plan is never taken for a write (plan.md F1).
- `host::domains` (plan.md L4): a passkey on another of the space's console names, in two
  steps on two origins. Signed in on one name, the owner's passkey there approves a passkey on
  another (`DOMAIN_BEGIN`, `DOMAIN_FINISH` with a `DomainBody`; `begin` and `finish`, the
  names allowed given by the caller): the answer is a one-time grant, bound to the owner and
  the other name, kept in `State::domain_grants` by its hash for five minutes. On the other
  name, the gate's enrolment form takes the grant as it takes the first passkey's code
  (`grant_open`, `grant_options`, `grant_enrol`): the passkey is kept `approved by` the one
  that approved the grant, the grant is spent, and `added_record` is its audit record.
  `passkeys_section_on` lists each passkey's name and offers the other names.
- `host::imports::shared` (plan.md F3): the shareable read `imports` (`SharedRuns`: a space's
  latest runs by id, state, timestamps, counters, rate and time left, and how many conflicts
  and failures; never a source, a key or an error's text), read only where an `[[accept]]`
  row names it, and what an approver asks of those runs from their console, signed in
  (`RunCall`: stop, abandon, restart, check, start), each sent there as a refusal-shaped
  approval assertion at its own path (`/_pigeon/federation/run/<call>`), its digest naming
  the call. A start or restart is only proposed there; it is approved as a write (F1).
- Hydrate failures and retry (0.12.1, runtime 0.22.1): `host::imports`' `RUN_FAILURES`
  (`/_pigeon/console/imports/failures`, a `RunAsk`, answered as `Failures`: an ended run's
  failed keys with their sizes and problems, how many it counted and listed, and whether the
  list is `complete`) and `RUN_RETRY` (`/_pigeon/console/runs/retry`, a `RetryAsk`), both for
  the owner's session and a proposer key. A run's view offers Retry failed when the run ended
  with failures, and a missing scan's Pull missing with its missing count; each proposes runs
  of exactly those keys.
- `host::transcodes` (0.12.4, runtime 0.23.0): the Transcodes view (`#transcodes`,
  `/_pigeon/console/view/transcodes` and `…/view/transcode?run=`): each run's status and counts, the
  copies it made with their sizes, the files with no copy and why, Stop and Resume. A start is
  `pigeon transcode start`'s.
- `host::dehydrate` (0.11.6, runtime 0.21.12): the Dehydrate view (`#dehydrate`,
  `/_pigeon/console/view/dehydrates` and `…/view/dehydrate?run=`) beside Exports: each run's
  mode, status, counts, kept blobs by reason, throttles and failures, its machines, a start
  form (mode, dry run, shards, minutes; `DehydrateForm`), Stop and Resume, the next mode
  proposed after a run that ended, and Restore, which proposes a `buckets.hydrate` keys run per
  B2 bucket a restore lists (or says what the hydrate selection must add). Its routes
  (`DEHYDRATE_START`, `_STOP`, `_RESUME`, `_RESTORE`, `_STATUS`) answer a proposer key too. A
  listing of the content bucket badges a dehydrated blob (`ObjectView::dehydrated`).
- `contract` (0.12.0, docs/apps.md): what an app is sent, as data. `Manifest` (areas and the
  panels in them), `PanelRead` (`draw(block, answer, now)` for each block: `Drawn`, its values
  already in words by `web.blocks`' own functions, so the app and the page say the same),
  `Cards`, `ApprovalBegin`, `Decided`, `Registered`, each in an `Answer` (`{"ok"}` or
  `{"problems"}`); `html(&Drawn)` is the page's drawing of it. `contract.toml` says the same
  shapes and the look's colours as data, held to the types and the style sheet by
  `tests/shapes.rs`; `cargo xtask swift` writes the app's Swift from it. `fixtures/contract/`
  has one answer of each. Hrefs are `http(s)` or a path of the site; anything else is dropped.
- `host::apps` (0.12.0): the paths an app calls (`API`, `OAUTH`, `ASSOCIATION`), the consent
  page (nothing inline; `CONSENT_CSP` lets its one form go to its own origin), the callback's
  plain page, the association file, and Settings' Apps with Revoke. The runtime keeps the
  clients and tokens (`runtime/worker`, "Apps").
- Tools, with fixtures: `plan`, `spaces`, `commands`, `check`, `ceremony`; the writes `secret`
  and `revoke`; `answer` (approve). `proposals`, `account`, `proposers`, `secrets` and
  `imports` are read and shareable, answered by the host.

## Decided here

- **The default mount is a subdomain** (open question 17): its own origin, its own `__Host-`
  cookie and CSP. A path mount needs every site on its host script-free.
- **Passkeys per console domain** (open question 18): `identity.passkeys`.
- **Secrets, one passkey each** (open question 13): each slot binds its own value's hash.
- **Proposals come from the CLI and MCP** (open question 12); the iOS app answers cards.

## Context arguments

A source's argument written `"$name"` is filled by the host from the space a panel shows:
`space`, `person`, `record`, `records`, `table`, `site_toml`, `access`, `caller`, `source`,
`offer`, `offers`, `current`, `proposal`, `approval`, `options` (the record's, for the
capability whose panel it is), `primary_zone`, `destinations`. Every required input of a source's tool
is given, literally or so (`web.console.context`).

## Deferred

- Under today's federation rules a peer is reached only by a person with a role in it, so a
  space is shown as a member before it is shown as shared: the `shared` rows appear when
  federation reaches a space the person's own role does not (across platforms, phase 8).
- Running anything (the bundle's install, the OAuth registration, the enrolment, the Worker's
  `/api/` forwarding and cookie) is the host's at the stand-up.
