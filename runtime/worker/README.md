# pigeon-runtime-worker

The Worker every space runs, reading the space's record and settings as data; released once per version.

It reads the space from its `PIGEON_SPACE` binding (`{"record": …, "settings": …}`; over 5,000 bytes, it goes on in `PIGEON_SPACE_2`…), or from
the space baked in at build time (`PIGEON_BAKED_RECORD`, `PIGEON_BAKED_SETTINGS`), and serves as
what the space is: a lender (its names, sites and mail, names lent to borrowers) or a borrower
(answering only its lender's signed requests). With `console = true` it also runs the
console: passkeys, the owner's page, proposals, approvals, and the executor on the `MINT_KEY`
secret, which sweeps tokens and keeps a snapshot of the account. With `console = "headless"`
it runs the proposal queue, the executor and federation's endpoints, and no page: no sign-in,
no passkeys, no owner's routes, the gate's endpoints answered as for a name never given.

Everything never given is one answer (`serve::refused`, `web.routes::gate::refused_page`):
`404`, an empty body, `cache-control: no-store`, `referrer-policy: no-referrer`,
`x-content-type-options: nosniff`, `x-robots-tag: noindex`, for `GET` and `HEAD` alike, never
a redirect. A lender sends it for a name under its zone it never gave, unknown or expired, for
a gate lease without a session (or with a cookie or key of the wrong shape), for its own
headless console's paths, and in place of a borrower's own refusal; a borrower sends it for
anything unsigned and anything without a session; a refused federation call is the same. A
lender's refusals and gate endpoint answers wait for `MIN_REFUSAL_MS` (250 ms,
`spaces.names::lend`) from the request's arrival, and it reads a request's body whatever the
answer, so neither time nor an upload's progress tells a lease from a name never given. The
sign-in page has one path, `/_pigeon/gate/` unless the settings' `[gate] path` puts it
elsewhere under `/_pigeon/` (a borrower's is its lender's), answered alike on every name; after
a passkey it goes to the page's `?next=` (a path on this host), else the console's page. Under
`[gate] unsigned = "redirect"` a read that needs a session is sent there (`302`, with `next`)
instead of refused; a lender still refuses a lent name it is not signed in for.

The site is one bucket (`SITE`, `[buckets] site`): public files at their path, private ones
under `_private/`, the runtime's own under `_pigeon/` (never served). Every read goes through
`serve::site_keys`: without a session the public key alone, so `_private/` is never read; with
one `_private/<key>` first, then `<key>`, answered `cache-control: private, no-store`. A miss,
or an `[[access]]` path, without a session is the site's 404 page with a sign-in link (`refuse`,
`[gate] site_link`) or a redirect to sign in (`redirect`), the same whether or not a private
page is there. On a console's name the session is the gate's. On another site host the owner
signs in through the console (`web.routes::handoff`, `console::site`): `/_pigeon/site/sign-in`
sends to the console's gate, the console (its owner only, for the space's own site hosts) sends
back a ticket signed with a key derived from `MINT_KEY`, good for 60 seconds, for that host,
and spent once; `/_pigeon/site/session` trades it for a site session (`__Host-pigeon-site`, 12
hours, kept under `_pigeon/console/site-sessions/`) and records it in the audit log;
`/_pigeon/site/sign-out` ends it. Without `MINT_KEY` no ticket is issued.
Proposals are approved only by the remote `approvers`, from their own platforms' consoles;
a proposer's request or a federated call arms the executor's alarm. A console with a page
refuses to approve, with a passkey here, a proposal that would make it headless: its
approvers approve that one, so their path has worked before the page goes.

Proposer keys cross platforms by their hash. An approver's console issues or revokes one for a
trusted space after its owner's passkey (`/_pigeon/console/remote/proposer/begin`, `finish`),
signs a proposer assertion with `TRUST_KEY` and posts it to the space's
`/_pigeon/federation/proposer`. There the assertion is checked against the trust rows and taken
once, its owner must be one of the `approvers`, at most 8 keys are live, and the record is kept
(or revoked) by the hash, with an audit record. `web.console.proposers` is the shared read of a
space's keys, by id only.

A proposal is planned again here, with this build's planning crates and the inline versions of
the bundle's `release.json`, and refused (409) unless its digest is the one planned here. The
refusal carries the plan made here (the Worker's version, the read, the inline versions, each
step's kind, digest and line, the publishes' counts, the approval's bundle, the routes) and
says "the snapshot moved" only when the proposal names a `read_at_ms` that is not the
executor's; otherwise the planning differs. `POST /_pigeon/console/plan` (a proposal's
`inputs`, no digest) answers the same plan without keeping anything, for a proposer's key or
the owner's session, so a newer command line can propose what this Worker plans. The status
lists both under `features`.

A space whose record keeps its repository in Artifacts (plan.md A) has a git host here, for a
proposer key: `POST /_pigeon/console/git/token` makes a read token (either repository, up to a
day) or a work-fork write token (up to an hour), each audited by id, never its value; a write
token for the canonical repository is a proposal the owner approves with the passkey, claimed
once by its proposer. `POST /_pigeon/console/git/land` lands a work-fork branch on canonical
`main` by fast-forward over smart HTTP (`git.core::protocol`, the Worker's `fetch`), or answers
`behind` with `main`'s tip. The Worker consumes the space's Queue of push events (`queue`):
each push is audited, and a move of `main` that no landing explains is a notice in the status
(`git`); the tend reads `main`'s tip by the REST log at most hourly for an event lost.

## Apps

A person's app (docs/apps.md) signs in to a console with a page where the record's
`apps.publish` has `sign_in` on (`console::oauth`): `/_pigeon/oauth/{register,authorize,token,
revoke,callback}` and `/.well-known/apple-app-site-association`, on the console's names. Anywhere
else, and on a headless console, each is refused as any path never given is.

- Registering takes no sign-in, so it is bounded: 4 KiB, the one redirect
  `<origin>/_pigeon/oauth/callback`, 32 clients nobody has allowed, each gone after 10 minutes.
  Someone may fill those 32, which holds up new sign-ins until they go and nothing else.
- `authorize` takes the owner's session (the gate, with `next`), then the consent page's form,
  from the console's origin, with a ticket used once by that session within 5 minutes. A client
  is then that person's; at most 20 are kept.
- A code is used once within 5 minutes with its PKCE verifier; an access token is good for an
  hour and is the client's only one; a refresh token is used once within 30 days, and used again
  it ends the client. All are kept by hash under `_pigeon/apps/oauth/`.
- Settings' Apps lists them with Revoke. Ending a client deletes its record first (no token is
  good without it), then its tokens and its device.

`/_pigeon/app/v1/*` (`console::contract`) answers that app, and the owner's own page: the panels
whose every block this console can answer from what it holds (the pure reads of `spaces`,
`spaces.catalogue`, `web.routes` and `email.receive`), and the cards that wait. A card is approved
as on the page, with a passkey over a challenge made for that proposal, its digest and that
client; its audit line says it came from the app. An app's token reaches no other route, and
beside a cookie it is still only the app's. Without a token the contract answers `401` where
apps sign in.

A console on a borrowed name has no app sign-in: its lender refuses a request that is neither
signed in nor a proposer key's before it is forwarded, and `register` and `token` are such.

A space whose `apps.publish` selection has `push` on tells the owner's devices that a card waits
(docs/apps.md, "Push"; `console::push`): a proposal filed is noted, and sent to APNs once its
answer has gone (`wait_until`), each digest once a day, each device tried three times in 19
seconds at most, so a push never fails or delays the proposal. Devices are kept by client under
`_pigeon/apps/devices/`; one APNs no longer knows is dropped. No device token or key is answered,
logged or audited: a log line names the card, how many took it and APNs's reasons.

## The owner's page

The owner's page is one timeline (`web.console::host::timeline`): Waiting for you, Running now
(proposals being applied, hydrations and imports that move, in numbers) and Past activity
(decided proposals and ended runs by day), with New run. It reads a fixed number of objects on
its first load, whatever the proposals' history: the session, one listing of the proposals and
their index (each entry's key, etag, order and status, checked against the listing's etags and
mended where they differ, so no writer keeps it; a console from before builds it on its first
load), the proposals that wait or are being applied, the kept runs (one listing, the newest
twenty) with each moving run's status file and shards, the kept imports, and the first ten items
of Past activity. Older pages of Past activity and the trusted spaces are read when opened, and
Settings' sections (one page) when Settings is first opened (`GET
/_pigeon/console/view/{past,peers,space,passkeys,proposers,secrets,grants}`). Reads run
six at a time; peers two at a time, each one's reads at once, its exchanged token kept in the
isolate until 30 seconds before its end and exchanged again when every read with it is
refused. Stored mail is counted to one page of a listing (`1000+`), and when the account was
read is kept apart from the snapshot (`_pigeon/console/read-at.json`). The executor's alarm is
armed after the answer (`wait_until`), and only when none is set. Every answer of the console's
routes carries a `server-timing` header: each phase (`session`, `peers`, `index`, `proposals`,
`render`, `view`) and the bucket operations it took (`r2;desc="N ops"`).

Delegated starts (plan.md B7, `console::grants`): the owner makes, renews or widens a
delegation grant with the passkey (`/_pigeon/console/grants/begin`, `finish`; the grant as
`approvals.grants` keeps it, or its `digitalocean_import` preset, and the proposer keys it
names as its delegate or proposers), kept at `_pigeon/console/grants/<id>.json`, and revokes it
signed in (`/_pigeon/console/grants/revoke`). A key a standing grant names acts as that name.
The delegate's key approves a write proposal for the owner
(`POST /_pigeon/console/proposals/<id>/approve-delegated`, `{grant, reason}`), checked by
`approvals.grants`; the approval is held (15 minutes unless the grant says otherwise), shown on
its card with Stop (`/_pigeon/console/proposals/stop`, signed in), and the executor's alarm
wakes when the hold ends to check the grant, its limits, the floor, the policy and the basis
again before it dispatches it once. `GET /_pigeon/console/grants` lists them; the status lists
each proposal's `held` and the `grants`.

## The Importer

A space that selects `buckets.hydrate` runs approved imports in its `Importer` Durable Object
(`IMPORTER`, one per space by its id, and from 0.16.0 one more per shard of a split run,
named `<space>/<shard run>`; `src/import/`, written against small traits and tested
natively on fakes). An approved `buckets.hydrate.start` is kept by the executor at
`_pigeon/console/runs/<run>.json` (`queued`), and the console orders the object to `/start`
it (or `/stop` it) once its request or alarm is done; the object's alarm also takes every run
kept `queued` or `stopping`, and looks again hourly, so a lost order loses nothing.
The offer carries `buckets.hydrate` from runtime 0.14.0 (`release.json`'s `inline`; from 0.6.0
to 0.13 it was `buckets.import`): a space selects it with a pin such as `^0.5`. The object keeps
its class and binding (`Importer`, `IMPORTER`) and its index across the rename, and a run's
snapshot written as `buckets.import` resumes as `buckets.hydrate`'s. Its imports go into the space's data bucket (`DATA`,
`<space>-data`; plan.md B10): `blobs/`, `quarantine/` and `ingest/` beside mail's `mail/` and
the host's `_pigeon/`, which nothing that lists or sweeps `DATA` reaches past. A space whose
settings still name `[buckets] content` uses that bucket, bound as `CONTENT`, instead.

From 0.22.1 a run of named keys asks the source for each (a listing of one under the key,
`buckets.hydrate`'s `probe`, a subrequest a key) before it reads it, and every failure and
missing key is written to the run's `failures/` and `missing/` parts. The console answers
`/_pigeon/console/imports/failures` (an ended run's failed keys, sizes and problems, its
shards' together) and `/_pigeon/console/runs/retry` (runs of exactly those keys, or a missing
scan's missing keys, proposed for the passkey; `src/console/retry.rs`) for the owner's session
and a proposer key. A proposal's card lists a long list's first 20 items, then counts the rest.

From 0.21.0 each manifest part written has its tree beside it, `trees/<run>/<seq>.csv`
(content.browse's `tree_part`; from the lines kept when another part was there first). An
approved `buckets.hydrate.tree` is kept at `_pigeon/console/trees/<run>.json` and ordered to
`/tree`; the alarm, when that order is pending or nothing else is due, writes a past run's tree
from its manifest parts, 8 parts a step, and marks it `done` (or `failed` with no parts).
From 0.21.1 the console's status lists them (`trees`), a part not read or written is kept as
the task's error and tried again, and the executor orders `/tree` again for a tree unmoved ten
minutes. **Approve all** (`approve-all/begin`, `approve-all/finish`, `federation::approve_all`)
approves every proposal the owner's page lists with one passkey, each its own way.
From 0.21.2 the executor's watch orders `/tree` every 5 minutes while a tree is under way and
the Importer steps the trees in that request, not only from its alarm; the Importer notes its
last alarm, order and error at `_pigeon/console/importer.json`, shown in the status as `importer`.
From 0.21.3 the executor wakes the Importer on every pass and a wake sets again an alarm
overdue 15 minutes; each alarm is noted begun before any work and keeps the stage it reaches,
so one whose isolate is lost is reported with its last stage.

- **Admission.** A job is run only if it writes to this space's content bucket (its data
  bucket, or `[buckets] content`)
  and reads the bucket the selection names (`source`, `endpoint`, `region`, `bucket`, within
  `prefix`; or `imported`, one of `[buckets] imported`); otherwise the record says `failed` and why. The rest of the job is the machine's
  to check: one that does not is recorded failed in its run files.
- **Slices.** The alarm steps each running run for at most 20 s of wall time or 2000 effect
  batches (`SLICE_MS`, `SLICE_EFFECTS`), never cutting a batch, saves the snapshot (and at
  every `checkpoint` effect), and re-arms: at once while work remains, at a `sleep`'s end, or
  in an hour. The record's `status`, `progress`, `timings`, `updated_ms` and `error` are kept
  at once when the status changes or the run sleeps, and while it runs every 3 slices or
  every minute, whichever is first (`KEEP_SLICES`, `KEEP_MS`): a running run's figures are
  at most about a minute old. A sharded run's sums are made after each alarm that kept a
  shard's record.
- **Shards** (0.16.0, plan.md V3). Up to 32. Each shard of a run split from 0.16.0 steps in a
  Durable Object of its own, `<space>/<shard run>` of the same class; the space's object keeps
  the run's row and the content index, which the shards read and add to (`/lookup`,
  `/index`), and forwards Stop and Stop now to each shard's object. While the run is not over
  it orders each shard again every minute, so the executor's 5-minute `/wake` reaches them
  all. A run split before 0.16.0 keeps stepping in the space's object; its restart is a new
  run, split apart. 0.21.11: a running shard whose record has not been kept for 15 minutes
  (`STALE_MS`) is poked (`/poke`): its alarm set for now whatever is set, and a row that has
  ended while its record still says `running` (its isolate lost between the two writes) has
  its record kept again, so the run ends.
- **Lost alarms** (0.21.11). Every alarm of an `Importer` object sets a watchdog alarm 5
  minutes on (`WATCHDOG_MS`) before any work and replaces it with its next wake when it ends
  (`import::watched`): an alarm whose isolate is lost mid-slice (out of memory or CPU, or
  evicted, and Cloudflare's retries spent) leaves the watchdog, so the object wakes again
  rather than standing with no alarm (seen live: five shards of sixteen stood `running` for
  fourteen hours). One alarm at a time within an isolate (`AlarmGuard`, an alarm begun under
  15 minutes ago). An alarm that finds the last one lost steps the object's runs narrow for 30
  minutes (`NARROW_MS`): one object in hand, one large object at a time, half the 64 MiB
  memory budget.
- **Resuming.** A
  snapshot is resumed by `decide_resume` within the selection's pin; one idle past 30 days is
  `idle` until the owner starts it again. A run that ends is `done`, `stopped` or `failed`, as
  its report says.
- **SQLite.** `runs` (each run's row, its status and stop flag), `snapshots` (in pieces of
  1 MB: a value holds at most 2 MB) and `sightings`, the content index: a source key's ETag,
  size, SHA-256, BLAKE3, media type, kind and flags, from each manifest part's lines that hold
  bytes (`upload`, `duplicate`, `unchanged`, `not_kept`; none in a dry run). `lookup` reads it
  90 keys to a statement (100 bound parameters at most).
- **The source.** `buckets.s3`'s signed `ListObjectsV2` and ranged `GET`s, sent by `fetch`,
  signed with the Worker secrets the selection names (`${SOURCE_KEY_ID}`, `${SOURCE_SECRET}`):
  read for each event, never written, logged or kept in a snapshot. Or (0.16.0, plan.md S2)
  an imported bucket, bound `IMPORTED_<n>`, listed and read through its binding: its objects
  are hashed once and their bodies piped into the content bucket's put with `sha256` set,
  never staged (above 5 GiB a multipart upload of piped parts of 64 MiB or more), with a
  window of 32, slices of 60 s and two large objects at once per shard.
- **Staging.** An object is read in 16 MiB ranges (`SINGLE_MAX`). One that fits in one is
  held in memory until it is put; a larger one is streamed into a multipart upload at
  `ingest/stage/<run>/<digest of its key>` in the content bucket while it is hashed, then copied part
  by part to its blob key, hashed again, and completed only if it hashes to its SHA-256. The
  stage is deleted after the put, at the next stage, or when the run ends. An object lost with
  its isolate between `stage` and `put` is read again, and refused if it changed. From 0.16.0
  (plan.md V6) a stage and a put of parts go on across alarms: the upload id, each part's ETag
  and the SHA-256 and BLAKE3 midstates of the bytes before the next part are kept in SQLite
  (`partials`, `parts`), and a turn hands over after 48 parts or the slice's time.
- **Writes.** Blobs and quarantined copies are create-only (a `HEAD`, then a put with
  `onlyIf: {etagDoesNotMatch: "*"}`), carry `sha256` metadata (`x-amz-meta-sha256`), and a
  single put is checked by R2 against that SHA-256; each is verified by a `HEAD` after. An
  object already at the key with the same size and SHA-256 is done (a batch asked again after a
  resume); anything else there fails the effect, and the machine retries and records it
  failed. Mail keeps its parts as blobs too, but under `mail/` (`mail/blobs/sha256/…`), so an
  imported copy of a mail part is a blob of its own, not mail's. A blob at the import's key
  with a SHA-256 and no BLAKE3 (as mail writes them) and the same size is a `duplicate`
  (`content::decide`'s rule 2 compares BLAKE3 only when both sides have one). Manifest parts are create-only the same way; run files are replaced.

Limits (check them on a live Worker): an isolate has 128 MB of memory, and a run holds at most
one 16 MiB object and one 16 MiB part in flight; an alarm has 15 minutes of wall time and by
default 30 s of CPU (`limits.cpu_ms`, up to 5 minutes, raises it: a Worker with an importer
asks it from 0.16.0). A slice stays under both, and a `stage` or `put` of parts hands over
between parts, so an object has no size ceiling. A run's snapshot grows with the SHA-256 values it has
seen; a run of millions of objects makes a snapshot of tens of MB, saved at every slice.

Build with `worker-build --release`; the release's modules are `index.js` and `index_bg.wasm`,
pinned by their digest in each host's `bundle`.

## Transcodes

`transcode/` runs `media.transcode` (`pigeon transcode`), and `transcoder.rs` binds it to Cloudflare:

- **The run** is a write approved with the passkey, kept at `_pigeon/console/transcodes/<run>.json`.
  The space's `Importer` object takes it, gives each of its machines to a `Transcoder` object
  (binding `TRANSCODER`, named `<space>/<machine>`), sums their counts and writes the summary.
- **A machine** is stepped by its object's alarm, a minute at a time. It is kept in the object's own
  SQLite before every effect on the container, and in the state bucket at the end of a slice. So an
  isolate lost at any point asks the same again, and the container knows it for the same.
- **The container** (`containers/media`) is the image the settings' `[media] image` names by digest:
  the job must name the same one, both when it is proposed and when it is taken. It has no internet
  and no key. A command goes on apart from the request that began it, one at a time, and is asked
  after every 15 s. An effect of a container that has gone is answered `lost`, and the file is taken
  up again after its last stored piece.
- **Its one read**, `GET http://media.internal/<sha256>`, is answered by this Worker, with ranges,
  for the source that is in the machine's hand and no other. A request from outside cannot ask it:
  only the binding given to the container carries the `props` it is known by.
- **A copy** goes from the container to R2 with its SHA-256, which R2 checks. Above 4.9 GB it goes in
  parts and is read back, and deleted when the bytes are not the same.
- **Deletes** are only of pieces, under `renditions/work/<source sha256>/`.
- **The index** has a table `renditions`: the source, the recipe, and the copy or none.

The binding, the class and the container application are made by the plan of a space that selects
`media.transcode` (`containers/media/README.md`, "Putting it on Cloudflare"). Without the
`TRANSCODER` binding a run fails at once and says so.

## The space's own app

`apps/` runs `apps.publish`'s two writes (docs/apps.md) once approved, each kept under
`_pigeon/apps/` and stepped by the executor's alarm, one at a time:

- **identity**: makes an RSA key with Web Crypto and gives it to the Worker as its secret
  `APPLE_DIST_KEY`; once the Worker has it (a secret restarts it), registers the bundle id, turns on
  what the app needs, and gets the key's certificate and a new profile. Run again, it keeps the key
  and certificate while they hold.
- **start**: takes the next build number, asks Buildkite for one build of the commit, waits for its
  job, then sends the archive to App Store Connect and watches it until it is in TestFlight. Each ask
  is kept before it is made or looked up after, so a restart builds and sends nothing twice.

The build's job calls `POST /_pigeon/apps/job/{start,identity,upload,fail}` on the console's name,
before any session, with the builder's identity token for exactly that build. Anything not proven gets
the one refusal, after the floor, and the reason is logged alone. The key is answered once in a
release, marked so before it is sent; it is in no bucket, record, log or other answer.
`GET /_pigeon/console/apps/status` answers `pigeon app status`.

## Bucket imports

A space that selects `buckets.import` (pin `^0.1`, runtime 0.17.0; plan.md S4) copies a source
bucket into a temporary R2 bucket with Super Slurper (`src/copy/`, tested natively on a fake
Cloudflare API). An approved `buckets.import.start` is kept by the executor at
`_pigeon/console/copies/<run>.json` (`queued`), and the request wakes the executor (`/wake`).
The executor's alarm steps each run that is due or asked (`Console::copies`): it creates the
bucket, mints its bucket token from `MINT_KEY` (its value in memory only), starts the job with
the source's keys (the Worker secrets the selection's `key_id` and `secret` name, else `buckets.hydrate`'s), and polls
it, re-arming at least every 5 minutes (`IMPORT_WATCH_MS`) while a run is under way; at the end
it revokes the token, lists both buckets and writes the report
(`_pigeon/console/copy-reports/<run>.json`). Its own API calls use a 15-minute account token
minted and revoked each alarm. The machine's state is saved before each effect
(`_pigeon/console/copy-states/<run>.json`), so a lost isolate goes on from there: a bucket it
had created is taken as its own, a bucket token whose value was lost is minted again. Stop
pauses the job, Resume resumes it, Abandon aborts it; the console's timeline and
`pigeon import` ask them, kept on the run for the next alarm. A done run says what follows: add its bucket to `[buckets] imported`, then hydrate from it (New run's hydration form offers the space's imported buckets as its source). Every token minted is recorded at
`_pigeon/tokens/` and revoked; one lost with an isolate expires and is swept.

