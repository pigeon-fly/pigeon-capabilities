# Releases

One folder per version of the runtime Worker (`runtime/worker`), built with
`worker-build --release` from the commit that adds it, and never changed after. A host names the
version in `.pigeon/host.toml` (`runtime`) and pins its modules' digest (`bundle`); `pigeon`
downloads the folder and refuses modules that do not match the pin.

From 0.4.0 a folder also holds `compat.json`, beside the bundle and not in it (`release.json`
takes no other key, so an older Worker would refuse a bundle that carried it, and the pin covers
only the bundle): `{"plans_from": [...]}`, the Worker versions that plan a proposal as this
release's `pigeon` does, the release itself among them. `pigeon propose` reads it from its own
version's folder and, when the Worker that answers is not listed and has no dry plan
(`/_pigeon/console/plan`, worker 0.4.1 on), stops before staging with the step to take.
A version is listed only when no planning crate the two link (spaces, spaces.plan, spaces.host,
spaces.names, web, web.routes, cloud.cloudflare) changed a plan between them; check by planning
the same inputs with both `pigeon`s against one snapshot. Releases before 0.4.0 hold none:
`propose` then cannot tell, and goes ahead as before. The release test holds the rule.

- 0.4.0 plans from 0.3.18 and 0.3.19: spaces.plan 0.6.1 and web 0.3.3 (`publish::diff_to`)
  came in 0.3.18, and no planning crate changed a plan since; 0.3.17 and before publish a kept
  manifest with no `bucket` by diff, not whole.
- 0.4.1 plans from 0.3.18, 0.3.19 and 0.4.0: its changes to spaces.names, web.routes, web and
  cloud.cloudflare are in serving, refusing and the executor's order of puts, not in a plan; the
  same inputs planned with the 0.4.0 and the 0.4.1 `pigeon` against one snapshot gave the same
  digest for a lender, a borrower and a space with a site of its own.
- 0.4.2 plans from 0.3.18 to 0.4.1: it changes only the console's page (web.console 0.4.1), and
  the 0.4.1 and 0.4.2 `pigeon` planned the same digest for the same three spaces.
- 0.4.3 plans from 0.3.18 to 0.4.2: it changes only the console's column (web.console 0.4.2), and
  the 0.4.2 and 0.4.3 `pigeon` planned the same digest for the same three spaces.
- 0.5.0 plans from 0.3.18 to 0.4.3: it removes the old platform's compatibility (spaces 0.6.0
  drops the record migration and `host::convert`, site 0.2.5 drops `convert`) and changes no planning
  crate's plan: spaces.plan, spaces.host, spaces.names, web, web.routes and cloud.cloudflare are
  unchanged but for comments, and spaces' and site's changes are deletions of code no plan calls.
- 0.5.1 plans from itself only. It is the step from 0.5.0 to 0.6.0, cut after 0.6.0: a 0.5.0
  Worker refuses to plan a release whose release.json names a capability it does not carry
  inline, so it cannot plan 0.6.0 (buckets.import). 0.5.1 is 0.6.0's code with buckets.import
  left out of the offer, so its release.json names only what 0.5.0 carries and a 0.5.0 Worker
  plans it; and spaces.host 0.4.2 passes such a name over, so a 0.5.1 Worker plans 0.6.0. Its
  planning crates are 0.6.0's (spaces.plan 0.7.0, cloud.cloudflare 0.4.0), hence no version
  before it.
- 0.6.0 plans from itself only: spaces.plan 0.7.0 and cloud.cloudflare 0.4.0 add the
  `IMPORTER` Durable Object (its binding and migration tag v2) and Worker secrets to a plan, and
  spaces 0.7.0 the `[buckets] content` role. A space that selects none of them plans the same
  digest as before (spaces.host's test pins a lender's, a borrower's and a headless space's), but
  the rule lists a version only when no planning crate changed a plan, so 0.6.0 lists none
  before it: `propose` with the 0.6.0 `pigeon` plans through a 0.5.0 Worker's dry plan.
- 0.7.0 plans from 0.6.0: it carries site 0.2.6 (charts and galleries in posts) and changes no
  planning crate's plan: web 0.5.0's changes are in Markdown, config and image facts, not in
  `publish`, and spaces.host 0.4.3 only adds `web.charts` to `LINKED_PARTS`; spaces, spaces.plan,
  spaces.names, web.routes and cloud.cloudflare are unchanged. The 0.6.0 (0ac1167) and 0.7.0
  `pigeon` planned the same digest against one snapshot for windy-glue (at its last commit before
  the new site keys), pigeon-fly and damp-jazz, with their pinned bundles and with 0.7.0's. A
  site's manifest names the version of site that built it, so the two `pigeon`s' own builds
  differ in that one field (the files are the same bytes) and so do their plans; with site's
  version set to 0.2.6 in the 0.6.0 `pigeon` for the comparison both planned the same manifest,
  as a 0.6.0 Worker plans the manifest a proposal brings, and the same digest.
- 0.7.1 plans from 0.6.0 and 0.7.0: it carries site 0.2.7 (unlisted posts, the stacked meta
  block, place and name pages, timeline slugs, the merged name lane's gap cards) and changes no
  planning crate's plan: web 0.5.1's changes are in front matter, a collection's config and the
  page head, not in `publish`, and spaces, spaces.plan, spaces.host, spaces.names, web.routes and
  cloud.cloudflare are unchanged. The 0.7.0 (294fc34) and 0.7.1 `pigeon` planned against one
  snapshot for windy-glue (at 604b636, which pins 0.7.0, before its new site keys), pigeon-fly
  and damp-jazz, with their pinned bundles and with 0.7.1's. damp-jazz (no site) planned the same
  digest; pigeon-fly the same once the 0.7.0 `pigeon` was built with site's version set to 0.2.7
  (as for 0.7.0, the manifest names it). windy-glue's build differs in one file, its home page,
  whose name lane gets the gap card's group line (web.blocks 0.5.1, a page change, not a plan
  change): with that version set, the 0.7.0 `pigeon` finds the site published as built and the
  0.7.1 `pigeon` plans one upload, `index.html`, and every other step, line and approval subject
  of the two plans is the same. 0.6.0 stays listed: 0.7.0 plans from it, and nothing that plans
  changed since.
- 0.8.0 plans from 0.6.0, 0.7.0 and 0.7.1: imports for a headless space through federation
  (plan.md F) and imports into the data bucket (B10). It carries what 0.7.1 carries inline. B10
  changes spaces 0.8.0, spaces.host 0.4.4 and cloud.cloudflare 0.4.1, but only for a space that
  selects `buckets.import` without `[buckets] content`, which none of the three does; F changes
  the console's routes and federation, not a plan. The 0.8.0 `pigeon` planned each of the three
  against its live Worker's account read (0.6.0 for pigeon-fly and damp-jazz, 0.7.1 for
  windy-glue): routes as pinned, every step unchanged but the Worker's new version, and
  pigeon-fly's site published as built (its manifest names site 0.2.7; the files are the same).
- 0.8.1 plans from 0.6.0 to 0.8.0: it changes only how the Worker's bucket import sends its
  source's requests (`redirect: "manual"`, where `"error"` made every request fail to build), a
  Worker change and no planning crate's.
- 0.9.0 plans from 0.6.0 to 0.8.1: imports in one place, proposals from an agent and an import's
  timings (plan.md I0 to I3, T0, T2). It changes web.console 0.8.0, buckets.import 0.4.1 (carried
  inline), content.manifest 0.1.1 and runtime.transport 0.1.8, none of them a planning crate:
  spaces, spaces.plan, spaces.host, spaces.names, web, web.routes and cloud.cloudflare are
  unchanged since 0.8.1.
- 0.10.0 plans from 0.6.0 to 0.9.0: faster imports (plan.md T3, T4: shards stepped together, a
  large object's reads and writes overlapped). It changes buckets.import 0.4.2 (carried inline),
  web.console 0.9.0, content.manifest 0.1.2 and runtime.transport 0.1.9, none of them a planning
  crate: spaces, spaces.plan, spaces.host, spaces.names, web, web.routes and cloud.cloudflare are
  unchanged since 0.9.0.
- 0.11.0 plans from itself only: a space's mail on several zones (plan.md M). spaces.plan 0.8.0
  makes a `Mail` per zone `email.receive`'s `domains` names (Email Routing, rules and review per
  zone, destinations shared) and aligns an absent `catch_all` with email.receive's default (on),
  and spaces 0.8.1 counts each such zone's apex in its mail domains. A space without `domains`
  plans the same steps as before (spaces.plan's 31 earlier fixtures give the same output, digests
  included), but the rule lists a version only when no planning crate changed a plan, so 0.11.0
  lists none before it: `propose` with the 0.11.0 `pigeon` plans through an older Worker's dry
  plan. Carries email.receive 0.1.1 inline (`domains`, decided by the recipient's domain).
- 0.11.1 plans from 0.11.0: mail at every own zone is the space's own. The 0.11.0 Worker's
  email event took every recipient not at the primary zone as a lent name's and refused mail to
  a second mail zone before deciding it; the fix is in the Worker only (`Served::lent_recipient`),
  and no planning crate changed since 0.11.0.
- 0.12.0 plans from 0.11.0 and 0.11.1: imports at terabyte scale, release A (plan.md V0, V1, V2,
  V5): a window of objects per shard, parts sized per object, a scan, idle time and retries in a
  run's figures, and a run's record kept every few slices. It changes buckets.import 0.4.3
  (carried inline), content.manifest 0.1.3, web.console 0.10.0 and runtime.transport 0.1.10, none
  of them a planning crate: spaces, spaces.plan, spaces.host, spaces.names, web, web.routes and
  cloud.cloudflare are as in 0.11.1.
- 0.12.1 plans from 0.11.0 to 0.12.0: a failed import effect is asked again after a quarter of
  a second, then five (buckets.import 0.4.4, carried inline), and a run keeps the latest message
  of each problem code for the space's own view (content.manifest 0.1.4, web.console 0.10.1). No
  planning crate changed.
- 0.12.2 plans from 0.11.0 to 0.12.1: the Importer admits a large object for two chunks (32 MiB)
  again, as 0.10.0 did, so two move at once; 0.12.1 admitted four and the isolate ran out of
  memory live. The Worker only; no planning crate changed.
- 0.13.0 plans from 0.13.0 only: lent names on a space's own zone, with pigeon.fly as the
  registry (plan.md L). A space that owns a zone lends from it while it borrows, its own lease
  served in-process; a zone lender serves only what the registry's signed delegations cover; a
  borrower takes several lenders; the console answers on every console name; a passkey on another
  console name; a name off mail has its Email Routing turned off. spaces 0.9.0, spaces.host
  0.5.1, spaces.names 0.4.0, spaces.plan 0.8.1 and cloud.cloudflare 0.4.2 changed a plan.
- 0.13.1 plans from 0.13.0: a federation call to a name the space lends under its own zone is
  answered in-process through the lease table, as any request to that name, since a Worker's
  `fetch()` to its own route on its own zone does not reach it; and a space with `[registry]`
  fetches its delegations on the first signed-in or proposer request when they were never
  fetched. The Worker only; no planning crate changed.
- 0.13.2 plans from 0.13.0: the executor wakes the importer every 5 minutes while a run is under
  way (an alarm only when none is set, the one Cloudflare gives up after an isolate is lost on
  each try); Stop now ends a stopping run without its objects in hand, here and across
  federation (web.console 0.10.3); one large object is staged or put at a time in an alarm.
  The Worker only; no planning crate changed.
- 0.13.3 plans from 0.13.0: fixes found live on 0.13.2. A manifest part already written by a
  lost isolate is indexed when it holds the same keys; a run stepped alone lets the others go
  first in the next alarm; one object's copy past 12 minutes stops with `buckets.import.too_slow` for a
  person to decide, and failed ranges are retried in place; an alarm that never ended is noted
  (buckets.import 0.4.5, web.console 0.10.4). The Worker only; no planning crate changed.
- 0.14.0 plans from itself only: `buckets.import` is renamed `buckets.hydrate` 0.5.0
  (breaking). A record still naming `buckets.import` with a former pin is refused with
  `spaces.host.renamed`; move it in two proposals: on 0.13.x, this runtime with the
  `buckets.import` tables removed (no run under way), then on 0.14.0 the record with
  `[capabilities."buckets.hydrate"]` and `pin = "^0.5"`, options unchanged. The Importer class,
  its binding and its content index stay. Console "Hydrations", CLI `pigeon hydrate`
  (spaces.host 0.6.0, web.console 0.10.5, kit.machine 0.1.1).
- 0.15.0 plans from itself only: one site bucket, the gate as a setting, private pages, and
  Artifacts as a space's git host (plan.md W and A; breaking host settings). `[buckets] site`
  replaces `public` and `gated`, which are refused with what to write; the record's `[[site]]
  bucket` names it in the same proposal. `[gate] path, unsigned, site_link`; a signed-in owner
  reads `_private/` first through a one-use ticket from the console (needs `MINT_KEY`). site
  0.2.8's private entries, tags, timeline values and statics; a plan names the paths a publish
  makes public. A record whose repository is in Artifacts plans its namespace, repositories,
  Queue and push subscription; `pigeon git` and `pigeon land` (spaces 0.10.0, spaces.plan
  0.9.0, spaces.host 0.7.0, cloud.cloudflare 0.5.0, cloud.tokens 0.1.7, web.routes 0.5.0,
  web.console 0.10.6, git.core 0.1.1).

- 0.16.0 plans from itself only (spaces 0.11.0, spaces.plan 0.10.0, cloud.cloudflare 0.6.0):
  `[buckets] imported` binds each named bucket as `IMPORTED_<n>`, never served, and removes one
  in two proposals (`expiring`: a one-day lifecycle rule, then unbound and deleted); the Worker
  is uploaded with `limits.cpu_ms` 300000. buckets.hydrate 0.5.1 reads an imported bucket
  (option `imported`) through its binding, hashing each object once and piping its body into
  the content bucket with `sha256` set, no stage, multipart above 5 GiB; an object's copy
  resumes across alarms (its upload, parts and hash states kept in SQLite); a run split from
  this release steps each shard in its own Durable Object, up to 32. Runs split before keep
  stepping in the space's object (content 0.1.3).
- 0.17.0 plans from itself only (spaces.host 0.7.2 keeps a new selection's secret slots named):
  carries `buckets.import` 0.1.0 inline, a new capability under the former name: an approved
  `buckets.import.start` has the executor create `<space>-temp-<source>-<date>`, mint a token
  for that bucket alone (cloud.tokens 0.1.9), start a Cloudflare Super Slurper job copying the
  source 1-to-1 with overwrite off, follow it every 5 minutes, revoke the token and compare
  both listings into a report. Stop pauses the job, Abandon aborts it. Console "Imports"
  (web.console 0.10.7), CLI `pigeon import`. The hydrate form offers an imported bucket.
- 0.17.1 plans from itself only (spaces 0.12.0 reads the old bucket pair): the step onto one
  site bucket. A `host.toml` that still names `[buckets] public` and `gated` now reads, the site
  kept and served from `public`, with a plan note that `gated` is no longer bound; the next
  proposal names `site`. 0.15.0, 0.16.0 and 0.17.0 refuse the pair, so a space on 0.14.0 or
  before steps through 0.17.1. Proposals run with the `pigeon` built at the live Worker's
  version. `git.core` 0.1.1 caps a landing's pack at 32 MiB, Artifacts' own file limit.
- 0.17.2 plans from 0.17.1 and itself (no planning crate changed): a site moves to a new bucket
  in one proposal. The executor names the buckets its Worker binds; a publish to another (a
  new `[buckets] site`, bound only by the Worker the plan uploads last) is written through the
  R2 object API on the run's write token, which then carries R2 write (cloud.cloudflare 0.7.0,
  transport 0.1.15). 0.17.1's step 2 failed with "the Worker has no binding for bucket": step
  through 0.17.2 instead.
- 0.17.3 plans from 0.17.1 and itself (no planning crate changed): a failed run reads the
  account again, as an applied one does. 0.17.2's step was refused at its run ("the plan changed
  since it was made") because the failed step 2 had made a bucket the snapshot did not hold
  until the hourly read. Carries 0.17.2's publish through the R2 API.
- 0.17.4 plans from 0.17.1 and itself (no planning crate changed): a proposal moving a space's
  repository to Artifacts can be planned. `pigeon plan` and `propose` ask the Worker to read
  the space's Artifacts (`READ_PATH` with `artifacts`, feature `read_artifacts`) when the record
  names them and the read holds none, as for a zone not yet read (cloud.cloudflare 0.8.0,
  transport 0.1.16). Step through it: pin 0.17.4 with the record unchanged, then flip `repo`.
- 0.17.5 plans from 0.17.1 and itself (no planning crate changed): a failed read of the account
  says why in the status (`read_failed`), and `pigeon status` prints it; before, the reason was
  only in the Worker's log. Queues' write group is minted as `Queues Edit` too (cloud.tokens
  0.1.10).
- 0.17.6 plans from 0.17.1 and itself (no planning crate changed): the executor tries an
  Artifacts request refused with HTTP 401 again for about 30 s with the token it just minted
  (transport 0.1.17); Artifacts, in beta, refused such a token used at once.
- 0.17.7 plans from 0.17.1 and itself (no planning crate changed): Artifacts' write group is
  minted as `Artifacts Write` too, as the account names it (cloud.tokens 0.1.11).
- 0.17.8 plans from 0.17.1 and itself (no planning crate changed): carries buckets.import
  0.1.1, whose run tries a failed Super Slurper job start again with a new token and then fails
  with the start's own error; before, it reported `the job's credentials were lost 3 times`.
- 0.17.9 plans from 0.17.1 and itself (no planning crate changed): the executor prechecks a
  Super Slurper job's target credentials (again for about 30 s, as they are new) and then its
  source's before creating the job, and quotes Super Slurper's answer when it refuses
  (buckets.import 0.1.2).
- 0.17.10 plans from 0.17.1 and itself (no planning crate changed): a Super Slurper source
  refused with its endpoint as named is prechecked again with its bucket in the endpoint's
  host, as Backblaze B2 needs, and the job is created with the form taken (buckets.import 0.1.3).
- 0.17.11 plans from 0.17.1 and itself (no planning crate changed): the temporary bucket's
  listing token, refused by R2 before it has listed once, is asked again for about 30 s; an
  import that ended after its job completed may be compared again (`pigeon import compare`,
  the console's Compare again), copying nothing (buckets.import 0.1.4).
- 0.17.12 plans from 0.17.1 and itself (no planning crate changed): an import's comparison is
  saved before every 20 listing pages and listed at most 50 pages an alarm, so an alarm cut
  short goes on from the last page saved.
- 0.17.13 plans from 0.17.1 and itself (no planning crate changed): an import's comparison
  reads keys a listing answers again at a page's start once, and counts them; a key that goes
  back within a page is refused naming both (buckets.import 0.1.5).
- 0.17.14 plans from 0.17.1 and itself (no planning crate changed): an import's comparison
  places a key R2 lists after a longer one it begins, or compares it against the keys counted
  missing; one it cannot place is counted unplaced (buckets.import 0.1.6).
- 0.17.15 plans from 0.17.1 and itself (no planning crate changed): a split hydrate run is
  summed on the executor's watch too, so it ends `done` once its shards have, whether or not
  the space object's alarm comes.
- 0.18.0 plans from itself only (spaces.plan 0.11.0, cloud.cloudflare 0.9.0): a hydrating
  space's plan keeps its content bucket tidy, with two lifecycle rules beside the bucket's
  others (kept as they are) that abort unfinished multipart uploads and delete `ingest/stage/`
  after 3 days.
- 0.18.1 plans from 0.18.0 and itself: the console on the zone's apex (`console_path`,
  `[[moved]]`, every console name a passkey relying party), Proposals as one timeline with
  human-readable times (web.console 0.11.0), and site 0.2.9 (`[analytics]`, Cloudflare Web
  Analytics on public pages only). spaces 0.13.0 and spaces.host 0.8.0 add settings that reach
  no plan step, and web 0.5.3 changes `publish` only for a site with `[analytics]`. The 0.18.0
  and 0.18.1 `pigeon` planned windy-glue (f5bd3f9, pinning 0.17.10), pigeon-fly and damp-jazz
  (94a7398) against one snapshot each: no changes and the same digest, pigeon-fly's once the
  0.18.0 `pigeon` was built with site's version set to 0.2.9 (as for 0.7.1, the manifest names
  it; the files are the same).
- 0.18.2 plans from itself only (spaces.plan 0.11.1): a proposal that stops lending a name for
  mail runs. Its plan, made on a snapshot read with the record the Worker served, named the
  name's Email Routing `on`; the executor reads again with the proposal's record, which names
  none, so it digested otherwise and refused the run as changed. Found at windy-glue retiring
  its old name (approved v1:10afb73c…2235, the executor's v1:5ce88987…1fe8; the 0.18.2 `pigeon`
  plans the latter). A plan that retires no lent name's mail is the same: the 0.18.1 and 0.18.2
  `pigeon` planned windy-glue (5d1f5f8), pigeon-fly (72859f8) and damp-jazz (759374a) against
  one snapshot each, no changes and the same digest.
- 0.18.3 plans from 0.18.2 and itself (cloud.cloudflare 0.9.1 changes how a step applies, not a
  plan): a DNS removal without a type deletes the name's web record alone, leaving its MX and TXT
  records to their own steps, and a DNS record gone already is removed. windy-glue's retirement of
  its old name failed twice on it: at the wildcard, the web removal took the MX that the next
  step named (404); at the name, it reached Email Routing's MX, which the provider refuses to
  delete while routing is on (1046). The 0.18.2 and 0.18.3 `pigeon` planned windy-glue
  (9cf744e), pigeon-fly (72859f8) and damp-jazz (759374a) against one snapshot each: no changes
  and the same digest.
- 0.19.0 plans from itself only (spaces 0.14.0, spaces.plan 0.12.0, cloud.cloudflare 0.9.2):
  `[buckets] retiring` deletes buckets the space made and no longer binds, for plan.md W's
  rollout step 5 (each space's old `<space>-public-site` and `<space>-gated-site`). As an
  imported bucket is removed, in two proposals: a lifecycle rule that expires every object, then,
  once the rule is read, the delete. A bucket the ledger does not hold is blocked, never expired;
  a deleted one leaves the ledger. A space without `retiring` plans as before: the 0.18.3 and
  0.19.0 `pigeon` planned windy-glue (9cf744e), pigeon-fly (72859f8) and damp-jazz (759374a)
  against one snapshot each, no changes and the same digest.
- 0.20.0 plans from 0.19.0 and itself (no planning crate changed): plan.md Q and X. Q, reads of
  a space's bound buckets for a proposer key under a grant the owner approves with the passkey
  (buckets.read 0.1.0, web.console 0.11.1, transport 0.1.19): list, head and a zip's census,
  bytes only when the grant names them, never the runtime's own keys, mail or `_private/`,
  within per-day limits, revocable at once, each hour's reads on the record. X, every zip
  expanded (buckets.hydrate 0.5.2, content.archive 0.1.2): one over 16 MiB, over 2,000 members
  or too large to hold beside its largest member is read by ranges, its members inflated as a
  stream (stored, deflate, Deflate64; ZIP64 read), nested zips walked from their blob. The
  0.19.0 and 0.20.0 `pigeon` planned windy-glue (9cf744e), pigeon-fly (72859f8) and damp-jazz
  (596a4a4) against one snapshot each: no changes and the same digest.
- 0.20.1 plans from 0.19.0, 0.20.0 and itself (no planning crate changed). Hydrate's ratio
  check starts at 64 MiB (content.archive 0.1.3, buckets.hydrate 0.5.3): a member of 64 MiB or
  less is no longer `bomb_suspect` for its ratio alone, so a zip holding a mostly-empty
  database is opened, not kept whole. The census (buckets.read 0.1.1) follows, and reads a
  ZIP64 zip over one part as hydrate walks it, by ranges.
- 0.21.0 plans from 0.19.0, 0.20.0, 0.20.1 and itself (no planning crate changed). A run's
  tree: hydrate writes `trees/{run}/{seq:08}.csv` beside each manifest part in the content
  bucket (path, a member as `zip!/member`; size, SHA-256, blob key, verdict, reason, flags,
  depth, parent; content.browse 0.1.2), in a dry run too. `buckets.hydrate.tree` (buckets.hydrate
  0.5.4), approved with the passkey, writes a past run's tree from its manifest parts, a few
  parts an alarm, never a blob or a manifest part. `pigeon hydrate tree RUN` reads it back
  under a read grant (`--role content --prefix trees/ --bytes`): totals by verdict and top
  folder, duplicate groups, `--against` an imported bucket, `--out` for local copies;
  `--write RUN` proposes the tree. The 0.20.1 and 0.21.0 `pigeon` planned windy-glue,
  pigeon-fly and damp-jazz to the same plan, byte for byte, with no changes.
- 0.21.1 plans from 0.19.0 through 0.21.0 and itself (no planning crate changed). Approve
  all (web.console 0.11.2): one passkey approves every proposal the owner's page lists
  waiting, each its own way (this space's as Approve with passkey, a trusted space's as its
  signed decision), bound to exactly that list for 5 minutes and used once; one changed,
  decided or expired meanwhile is skipped with why. Trees: the status lists each approved
  tree write; the executor orders it again when unmoved ten minutes; a part not read or
  written is kept as the task's error and tried again.
- 0.21.2 plans from 0.19.0 through 0.21.1 and itself (no planning crate changed). Approved
  trees no longer wait on the Importer's alarm: the executor's watch orders `/tree` every 5
  minutes while one is under way, and the Importer steps them in that request. The Importer
  notes its last alarm, order and error, shown in the status as `importer`.
- 0.21.3 plans from 0.19.0 through 0.21.2 and itself (no planning crate changed). The
  Importer's alarm recovers and says where it stops: the executor wakes it on every pass, a
  wake sets an alarm overdue 15 minutes again, and each alarm is noted begun and keeps the
  stage it reaches, so one whose isolate is lost is reported with its last stage.
- 0.21.4 plans from 0.19.0 through 0.21.3 and itself (no planning crate changed). The Worker
  is unchanged; `pigeon hydrate start --drop-archives` proposes a run with `keep_archives`
  false, so a zip whose every member is kept is `not_kept` and its own bytes are left out.
- 0.21.5 plans from 0.19.0 through 0.21.4 and itself (a space that selects neither new part
  plans as before). An import can be retried into its own temporary bucket (`pigeon import
  retry`), and a space selecting `buckets.export` copies a bound R2 bucket into Backblaze B2
  on the Importer object's alarm (`pigeon export`), only adding.
- 0.21.6 plans from 0.19.0 through 0.21.5 and itself (no planning crate changed). Exports
  write to B2 without `if-none-match: *`, which B2's S3 API answers `501 NotImplemented`.
- 0.21.7 plans from 0.19.0 through 0.21.6 and itself (no planning crate changed: the same
  `IMPORTER` binding and class, no migration). Each export shard steps in an `Importer` object
  of its own (`<space>/export/<machine>`), ordered and watched by the space's object; a run
  taken before keeps stepping in the space's object until it ends.
- 0.21.8 plans from 0.19.0 through 0.21.7 and itself (a plan's steps are unchanged: only the
  call the Email Routing step makes differs, cloud.cloudflare 0.10.0). Email Routing is turned on
  for a zone's own name by naming nothing: Cloudflare refuses that name in the call.
- 0.21.9 plans from 0.19.0 through 0.21.8 and itself (no planning crate changed since 0.21.8:
  no binding, class or migration). A hydrate's ranged GET sends `range` unsigned (`buckets.s3`
  0.1.3), and every request to a bucket provider goes `cache: 'no-store'`, so B2 no longer
  refuses reads whose `Range` Cloudflare dropped; an export's HEAD batch that keeps failing
  counts its keys failed and the shard goes on (`buckets.export` 0.1.2), 5 in a row failing it.
- 0.21.10 plans from 0.19.0 through 0.21.9 and itself (no planning crate changed since 0.21.9:
  no binding, class or migration). A source's throttling (B2's `503 SlowDown`, any `503` or
  `429`) is a `buckets.s3.slow_down` problem with its `Retry-After` (`buckets.s3` 0.1.4), waited
  out patiently by alarms and slowing the shard instead of failing objects (`buckets.hydrate`
  0.5.5: jittered backoff 2 s to 2 min, 12 throttles before a try counts; `buckets.export`
  0.1.3 likewise for B2), and counted apart in a run's timings (`content.manifest` 0.1.6).
- 0.21.11 plans from 0.19.0 through 0.21.10 and itself (no planning crate changed since 0.21.10:
  no binding, class or migration). A hydrate shard whose alarm is lost is woken again: every
  `Importer` alarm sets a 5-minute watchdog before its work and its next wake after, the space's
  object pokes a shard whose record stood still for 15 minutes (and keeps again the record of
  one whose row ended), and an object whose alarm was lost steps its runs narrow for 30 minutes.
  `pigeon hydrate start --only-over-mib N` takes only objects over N MiB. New run ids are at most
  80 characters (`content.manifest` 0.1.7), and a sharded run of a longer id is continued within
  88 (`web.console` 0.11.5).
- 0.21.12 plans from 0.19.0 through 0.21.11 and itself (a space that selects no
  `buckets.dehydrate` plans as before, and one that does plans the same: no binding, class or
  migration; spaces.host 0.8.4 only refuses a selection without a content bucket, a console or
  `buckets.hydrate`). The space's `Importer` object runs `buckets.dehydrate` (`pigeon
  dehydrate`, the console's Dehydrate view): a space's file blobs proven in a locked Backblaze
  B2 copy are inventoried, verified, locked, tombstoned, purged after their grace and restored,
  a mode at a time, each approved with its `content.dehydrate.<mode>` write; mail's blobs are
  never removed, and a dehydrated blob is answered `410` with its B2 location. Additive SQL
  only (`dehydrate_marks`, `dehydrate_tombstones`, `dehydrate_shards`, an index on
  `sightings (sha256)`).
- 0.21.13 plans from 0.19.0 through 0.21.12 and itself (only the read changes: it reads the
  content bucket's lifecycle whether or not the record selects `buckets.hydrate`, and only hydrate
  plans pigeon's tidy rules). A proposal selecting hydrate again planned the tidy rules as
  missing on the running record's read and was refused at apply, whose read on the proposed
  record found them (`cloud.cloudflare` 0.10.1).
- 0.21.14 plans from 0.19.0 through 0.21.13 and itself (no planning change). A secret slot is
  a `${NAME}` anywhere in a selection's options, a table or an array too, so `buckets.dehydrate`'s
  keys in `[[options.keys]]` rows are set with `pigeon secret set` (`web.console` 0.11.7).
- 0.22.0 plans from 0.19.0 through 0.21.14 and itself (a space that selects no `apps.publish`
  plans as before; no binding, class or migration; spaces.host 0.8.5 only refuses a selection of
  it that lacks a console or names a secret the Worker holds, and cloud.cloudflare 0.10.2 only
  reserves `APPLE_DIST_KEY`). Pin this release first, and select `apps.publish` in a proposal
  after it answers. A space's own iOS app (docs/apps.md): its signing identity and releases
  through App Store Connect and Buildkite (`pigeon app`), the contract the app and the console
  read, an app's sign-in, its approvals with a passkey, and a push when a card waits.
- 0.22.1 plans from 0.19.0 through 0.22.0 and itself (no planning change: no binding, class or
  migration). Hydrating single keys (`buckets.hydrate` 0.5.6, `web.console` 0.12.1): a run of
  named keys (`pigeon hydrate start --key K` / `--keys FILE`) looks each key up at the source
  first, may be sharded and names at most 10,000; every failure is written to the run's
  failures parts; `pigeon hydrate failures RUN` and `retry RUN` (and the run view's Retry
  failed) read an ended run's failed keys and propose runs of exactly them; `--missing` lists
  the source and writes the keys the index has no sighting of, which Pull missing proposes.
- 0.22.2 plans from 0.19.0 through 0.22.1 and itself (no planning change). A retry proposes one
  part of at most 10,000 keys a request (`part`), and `pigeon hydrate retry` and the run view ask
  for each part in turn: every part in one request passed the Worker's limits after the first
  (`web.console` 0.12.2).
- 0.22.3 plans from 0.19.0 through 0.22.2 and itself (no planning change). A missing scan also
  counts the sightings of the buckets its job's `seen_in` names, which `pigeon hydrate start
  --missing` fills with the space's imported buckets: a space hydrated from Super Slurper's copy
  holds its sightings there, none at the source (`buckets.hydrate` 0.5.7).
- 0.22.4 plans from 0.19.0 through 0.22.3 and itself (no planning change). A dehydrate
  `shorten` run brings open dehydrate tombstones' purge forward to the selection's `grace_days`
  after each was written, never later, asking B2 nothing; its write `content.dehydrate.shorten`
  is destructive (`buckets.dehydrate` 0.1.2, `content.dehydrate` 0.1.1).
- 0.22.5 plans from 0.19.0 through 0.22.4 and itself (no planning change). A dehydrate's
  `grace_days` may be 0, for a shorten only: a tombstone run still keeps at least a day
  (`buckets.dehydrate` 0.1.3, `content.dehydrate` 0.1.2).
- 0.23.0 plans from 0.19.0 through 0.22.5 and itself: a space that does not select
  `media.transcode` plans as before (three spaces, each with no Worker yet, at `v1` and at `v2`,
  planned the same digests with the 0.22.5 and the 0.23.0 code). It runs `media.transcode`: lighter copies of the space's
  media made in a container a `Transcoder` Durable Object starts (`pigeon transcode`). Its executor
  puts that class (migration `v3`), its binding, the image and the container application on
  Cloudflare. **Go to 0.23.0 first, on its own:** an older Worker refuses `[media]` settings. A
  second proposal then selects `media.transcode` with `[media] image`
  (`containers/media/README.md`). Once the class is made, no release below 0.23.0 can be uploaded.
  A hydrate also tells more file types by their first bytes.
- 0.23.1 plans from 0.19.0 through 0.23.0 and itself (no planning change). The executor finds the
  permission to put a container by the name the account gives it, `Workers Containers Write`:
  0.23.0 refuses, at minting and with nothing changed, a run that puts one (`cloud.tokens`
  0.1.14). **Select `media.transcode` from 0.23.1, not 0.23.0.**
- 0.23.2 plans from 0.19.0 through 0.23.1 and itself (no planning change). `media.transcode`
  makes videos by version 2 of `video-h264-1080` (`media` 0.1.1): about half the encoding time,
  less gained for HDR, as like the source and somewhat larger. A video made by version 1 is made
  again; pictures and sounds are not. Go to it when no transcode is running: a new Worker restarts
  the objects that step one.
- 0.23.3 plans from 0.19.0 through 0.23.2 and itself (no planning change). A space whose record
  and settings take over 5,000 bytes without their comments goes up in several text bindings
  (`cloud.cloudflare` 0.11.1); Cloudflare refused its Worker before (error 10054). **Step to
  0.23.3 with a record that still fits in one, then add to it**: the Worker that answers uploads
  the next, and an earlier runtime reads only the first, so `pigeon` refuses several for it. A
  space over the limit cannot go back below 0.23.3.
- 0.23.4 plans from 0.19.0 through 0.23.3 and itself (no planning change). A dehydrate may let only
  files with a checked lighter copy leave the bucket (`buckets.dehydrate` 0.1.4,
  `require_rendition`), and a read of a dehydrated original gives that copy (`pigeon bucket get`).
  **Step to 0.23.4 first, then set `require_rendition`**: an earlier Worker does not know the
  option. Go to it when no transcode is running, as for 0.23.2.
- 0.23.5 plans from 0.19.0 through 0.23.4 and itself (no planning change). A dehydrate may go by a
  copy `buckets.export` made of the data bucket (`buckets.dehydrate` 0.1.5, `exported`), an export
  keeps to the prefixes its selection names (`buckets.export` 0.1.4, `include`), and a restore
  reads such a copy, and a key the index has seen before, whose purged bytes 0.23.4 and earlier do
  not put back. **Step to 0.23.5 first, then set `exported` or `include`**: an earlier Worker does
  not know them. Go to it when no run is in hand, as for 0.23.2.
- 0.23.6 plans from 0.19.0 through 0.23.5 and itself (no planning change). A dehydrate reads a
  large copy back from B2 through its slow-downs (`buckets.dehydrate` 0.1.6): before, it lost what
  it had read since its last save at each, and counted the largest files failed. Nothing to set.
  Go to it when no run is in hand, as for 0.23.2; then verify again, for the files an earlier
  run counted failed.
- 0.23.7 plans from 0.19.0 through 0.23.6 and itself (no planning change). A dehydrate B2 slows
  goes on sooner (`buckets.dehydrate` 0.1.7): at most 2 s between blobs, where it stayed at 10 s.
  Nothing to set. Go to it when no run is in hand: stop a run under way first
  (`pigeon dehydrate stop`), and continue it after (`pigeon dehydrate resume`).
- 0.23.8 plans from 0.19.0 through 0.23.7 and itself (no planning change). A dehydrate of many
  named blobs runs (`buckets.dehydrate` 0.1.8): a list of more than about a thousand failed it at
  its first page. Named blobs are spread evenly over the shards, and shards that start together no
  longer write one shared object. Nothing to set. Go to it when no run is in hand; a sharded run
  with a list stopped before it is started again, not resumed.
- 0.23.9 plans from 0.19.0 through 0.23.8 and itself (no planning change). A dehydrate locks B2
  copies never locked before (`buckets.s3` 0.1.6): 0.23.8 and earlier take B2's answer for one as an
  error and lock nothing. A run whose every request fails ends after five (`buckets.dehydrate`
  0.1.9). Nothing to set.

| Version | Bundle digest (modules only) |
|---|---|
| 0.1.0 | `sha256:490d41ef98cc91967fae113fe2960c0ba43d481c27b8b4a6bb483be0fc76a440` |
| 0.1.1 | `sha256:a437b34c0b32c99f2aef7319898b8ca203937a6c3396fac2c7614bfa1eaf923b` |
| 0.2.0 | `sha256:85871ef3d4d7dafe111f7becfa533f98d809606fbc33eb4e73e69a180649e21f` |
| 0.2.1 | `sha256:0b991886916b75b3bcbba12e0757e12b79f2e772df939ea8f5f446a0e8055878` |
| 0.3.0 | `sha256:35ec26d982a79875f488bfa287a42e8c1262d7ea5edb5ec63fd5dbf5da0ac1b3` |
| 0.3.1 | `sha256:a7f13d89efa80f93bb6885e49afdf0161380bcb0ca47cb0ea5a87c6e0373735d` |
| 0.3.2 | `sha256:0db4b485a2d16a01064f17b4c0a6396c1c4f994daabbd56399ef64e4ad507c51` |
| 0.3.3 | `sha256:43a6fedcd4ee99a8807201d9a57fe26a6a9e5d34b71c6c4061ae628a445d6e0e` |
| 0.3.4 | `sha256:955aaa67c933fc1fde5ca7e5aca756acfd35852a2a21a0469d8096b104740611` |
| 0.3.5 | `sha256:189226b2152f29f0bcb951ee2a002f16ef297ad51588ca52db2d547a78243824` |
| 0.3.6 | `sha256:f5b52ae528b95f4146598d0ecd81412cff8dc889e37e8f8a58025eb38a659704` |
| 0.3.7 | `sha256:37ff298b546f6688e38f04f8ad3d1988fb68624adfe813d481630500813095b3` |
| 0.3.8 | `sha256:29c8162a13eec3e5d853e0fee77c70bbd870adc1e598d77560e0c5126d38c95c` |
| 0.3.9 | `sha256:868a0b4d56f189de79d126c002506ca4884cfdd85fe56942a2d3d9f806061feb` |
| 0.3.10 | `sha256:65033c8cdcb03c85551b38d08779fc0712a8856778cb75b140b3706f853eeb94` |
| 0.3.11 | `sha256:a3c08aca20fda7b9e92061c44fd8caf36bcf0772dcffd9a0ef13e667841800b4` |
| 0.3.12 | `sha256:766b67b3a9875045f244a9bf9e8c6691c57377fe6a94912c72b190abcee01497` |
| 0.3.13 | `sha256:ca41cb06dd56efb039e796f35a8960743c38c0f4982a4ac8ae44d1abe5894906` |
| 0.3.14 | `sha256:9a965c715413d9218aff79e94ea1a1a6be097f87a673b228a002ef34d464fb41` |
| 0.3.15 | `sha256:202c42eab0e3d754a4fd03535424ee03e67afb6d0cab684a98f5300e07d065d1` |
| 0.3.16 | `sha256:b88c75c66b10777c8f6ab5f3a930cb20b805662da92c417d105023a0f236ff65` |
| 0.3.17 | `sha256:7d3fa25aa5d54beeef6db36b78772750d7283996a7f75ab650bf30adc6a3a602` |
| 0.3.18 | `sha256:20c818470c101addb27791e151018d4a2858d876ee558f7d5fadd09069db1399` |
| 0.3.19 | `sha256:72084f1f500e8114dbeb677ce9af53953ed5d1935dc99406ab9af2f6abde196f` |
| 0.4.0 | `sha256:32b3c9c0428338e82aac34181d9b422629a474d99e86b7b89c11e9e4015aed79` |
| 0.4.1 | `sha256:a725d1da9e56cd95f064a7863be4d41abf2a58942d64f49b90a420f52168a03b` |
| 0.4.2 | `sha256:1157545e8e8a9d8b32d119ae90cd5fd22a735a8d473158745c782274e0a88038` |
| 0.4.3 | `sha256:93684e54399782a6e205d72b4bedd6e52b97f172aaf5734e7ab1334aa569d164` |
| 0.5.0 | `sha256:8e8cd6f3c6ccc8269e7a76470cde9e0d05cd3c7c8c461dd3d135481240ba0e5e` |
| 0.5.1 | `sha256:4ae01fa1547de3315c1db7bd8a2a8cabfb845d5ab11eb890657a4b39ec202a36` |
| 0.6.0 | `sha256:ae21e77378edf68546dc3b6d463029814a795e45d5d501f08e7e0ea0a2ea6df4` |
| 0.7.0 | `sha256:0b2391bf7eaa2b3be808f9334808cd39cec741c0c0f23867b57d0c59e056580f` |
| 0.7.1 | `sha256:3e686dafc1adfaa77fa5a5a2adc1acc28eb962d0e25a2510e602f12e1dcd8b4b` |
| 0.8.0 | `sha256:ca4da2c0ca8e4d9229d458fabc8ebd46ef54d4c042f463a8f44ffc292ffe118e` |
| 0.8.1 | `sha256:277cf702aff4a8d9d856f9c1a8ac3f7e44ccb5cbbbf2bd0c17b8a367cb1454df` |
| 0.9.0 | `sha256:cf5eb73bf34fcf173446d3513de0a2fb5cc23fad1ab9684b1b09e8e244ad2ba3` |
| 0.10.0 | `sha256:47a57cc83dac29bfd27af4cfb09f5553e7c1c6f7adb867b776980ebc810b61c4` |
| 0.11.0 | `sha256:bd1d63890a81ff215c46b8f8fbeb78c21b8fb8a2412cb0c6f310843cb28658a9` |
| 0.11.1 | `sha256:8637dadf60ac66e837d188fa30584b621f29ed28a1f8beb55f4d75ee64ddeed0` |
| 0.12.0 | `sha256:5898a4c41aca1f394f88a388aa6ab487f47ec198382690589d48caf8451d0f47` |
| 0.12.1 | `sha256:1e97db465cfb6ed9c183da885ed714a81bb23b3b027a5f819027173cc7331c6a` |
| 0.12.2 | `sha256:097a28b825bc6ba8d806507687a758894b847ab3530edee222640df61895d981` |
| 0.13.0 | `sha256:61e0eff4a043ea0350b3187460b8aa6e520082ae9a56683b02d3aac57db6d5c6` |
| 0.13.1 | `sha256:f89bb58c444b6939486833f82a8abd65da6b4640ad3326a5ac38b85a71055c00` |
| 0.13.2 | `sha256:80dc8dcfc1fec98369e9f789743d1468ca55fcd0fa939ca0398e8592147d2453` |
| 0.13.3 | `sha256:ab0b0999bb1acb81b9548cc897b4101610c05fbedae92cc369afcb7077d7e145` |
| 0.14.0 | `sha256:faf1921f07c7d7e3e4953e4f7234d02707e392b21fb27af4b4c023c28241571e` |
| 0.15.0 | `sha256:dbd735ff8679a538ec8c1e295db835b5b46186af6f5ab064bcf3bea8f9319814` |
| 0.16.0 | `sha256:a90f37baa8af75756c67f35b6f5b271360fb0225102a65d73e65c94480f5ddd0` |
| 0.17.0 | `sha256:9f3259a6ebb749eb3cda19e673440e992f6483cdf98cbceb643b43ae36a6da38` |
| 0.17.1 | `sha256:a644dde4b223dfaf6ab18b6e074967aaac56e029c3d5a9ffa247c388bd9e4bc8` |
| 0.17.2 | `sha256:e68f757eb8d1a2cf9a0a8389df61778e4cac523d22b4ec2452caf0b0e471c3c9` |
| 0.17.3 | `sha256:0006da121bc2e34140626a07b0594b32ace30d92b9a528aee72b2b2b2ea3a7e2` |
| 0.17.4 | `sha256:f80b7cf200affbd2733a160f0c58a715cc05393cb5ded91cf11a4ef53ea5adc9` |
| 0.17.5 | `sha256:3ed849fe56d91afcd5811e18ad94b2a0d99ea929793b2e558c4cfa1b8f3a83d9` |
| 0.17.6 | `sha256:f6293a154bbbc457d37b58f31eb0462c08f6bac87ab19cb124ea5ac77052a7d9` |
| 0.17.7 | `sha256:e68e6f5985697daeac8ba1ccfaa31bd72381f0dd0e6837065e69c36cec0de79e` |
| 0.17.8 | `sha256:72d23effbdab55d20883435844670a65f37ec29706e6cb1d69679eb6c61e1658` |
| 0.17.9 | `sha256:43ab50ed0e1122a151058bc156b114975c41c7f3db87591444ddb15f0a00ec66` |
| 0.17.10 | `sha256:650d7f33a20dd4590ad3eb79e154c07d613c7c4922b6572ffa34e8d3f1b16c54` |
| 0.17.11 | `sha256:aeb2c843d04bbf5ed719ce21eb80179104488751748f20493a5d72e93ca0dc54` |
| 0.17.12 | `sha256:4698e7ae60126df187a8c745e45ede8b21f7f30657f6884573eb54af636b5d34` |
| 0.17.13 | `sha256:1377fe05fd18f260c6fe5fe601735f2254f82256bcccaa88adf792a8eace4f1c` |
| 0.17.14 | `sha256:b95da9e823a3dedc50382fee1d112bb9f7636d27cc906774985e2e27376c13e7` |
| 0.17.15 | `sha256:94566be08ef60d4c09f77802c7e2afb30eec28a69de029c6cbad4ed121b66b44` |
| 0.18.0 | `sha256:8d883c6fb97fdea5b2634bf6239071cbf52bd4f7cd4fff6e77cbe0253eb2c748` |
| 0.18.1 | `sha256:beb4f47fe4e4c550e50d02e0336dbe8bf8e77d610e3b8751c565271d9f242648` |
| 0.18.2 | `sha256:3471757189818dee18ac9a7e9fc7f2ba562fce4f85330e48dde0cf785a4c732a` |
| 0.18.3 | `sha256:a2b86e89274315b2c1a36cdf4c7eb098ce8055cad2dc4a08a406d451fa4f8336` |
| 0.19.0 | `sha256:5a32d5027725afdd171d9252b82031b3398470ed9dc04b2b81de2bda2b2a86b3` |
| 0.20.0 | `sha256:0f3597cc23c5d36aebab9b1c63b8f769c616ba15dba98daf0d7bb709da971414` |
| 0.20.1 | `sha256:73a828ed8f1b7c546552abc3b7600fc4297dfe45c9c0c803af3f0f51051d13cb` |
| 0.21.0 | `sha256:42ae2da66aff237bea682feb08a00280ed46c2a899e964bf90940ca4f0c79a28` |
| 0.21.1 | `sha256:29d582ca1f145b9da1b4d7f61a0c8aca094eeeea46a9479156d592f0f82385cf` |
| 0.21.2 | `sha256:05498519f76623a49e3bfa0bd6ac3f21542e608c634f9a528bb0b226d12eada9` |
| 0.21.3 | `sha256:03415355976580f847c0f6803a771b7769682fb0971d8bb136aecd449b61644e` |
| 0.21.4 | `sha256:b95204c79c2832e4ce0a9ad5827ab581d02824cac182d4882bff5ebd1e86dc33` |
| 0.21.5 | `sha256:86adf3d3627609925b6e8b024d17568c9d9d88063479cc6598271c37fd55ac26` |
| 0.21.6 | `sha256:4e50571ff876612a767a7c60694dd05670c6342ce5192ca6e5c829b332ad255f` |
| 0.21.7 | `sha256:995e55b3905dae2aa77374ec5c228a898bb4cc95502ba5df71152b26600b59a7` |
| 0.21.8 | `sha256:4b8e00a9f5dce41f7f4aff68ccedf630e4770b610e2b1692f58cc93df9b650ef` |
| 0.21.9 | `sha256:2d952d0fb3a4b27ac13cdd83325c51398d9f01d847ae393154bebe475feb33f2` |
| 0.21.10 | `sha256:64c60793f0be5fada4aca1c7e0715eb4e51ba2454c56bb90ce2dde96750b1e23` |
| 0.21.11 | `sha256:073bfcff623ba73cc067c1b240069fd685c37974b45f2da65d595fd12d915905` |
| 0.21.12 | `sha256:681b82e208c89b6b8cad9ba382780211ae562596a21e5df7d356114d479a20df` |
| 0.21.13 | `sha256:c80fda3c82613710b5de161275b6e47fa7ffb7280a2c15547cfe4b23012421db` |
| 0.21.14 | `sha256:2df1ea789e5d9438a5c27874786d6bdb94ff410f3d3eb7e4abc81f85ccc66d55` |
| 0.22.0 | `sha256:6ebe78450b71fe3862ffdaa5bc457c4fe82811493979a2cddbd599fa6b71860f` |
| 0.22.1 | `sha256:cf1076622c7f91ee98437fbee043c3d02da22830081068e686ca357a2d83d7e0` |
| 0.22.2 | `sha256:c18e46553a9ca65970b1eb0306974adc55d62a7660f5c7909c080e4e75bc90b2` |
| 0.22.3 | `sha256:59ef8640dbc9e0e1610d08b01f42345ee0d5dc834b0993d723c8ee74d067c332` |
| 0.22.4 | `sha256:f06ad87febed121b0cdea14294712d508b35f45188c06f6647d21f2ff40a1ca7` |
| 0.22.5 | `sha256:c9d5420c397f288ea16b904921b16c23e39a6aeb380d996468ceece0865cbdad` |
| 0.23.0 | `sha256:c14846cd0af53959ba3e1becf7367cad6f102987ec0047697228f934f2516b69` |
| 0.23.1 | `sha256:7287da9da81e8b19a38fb6a4b9de6c857525df3260f83a1527c415a650faea6a` |
| 0.23.2 | `sha256:9f39477fb1c4f643515c93612f13f56b49a8ab091766937ae51d36e40dfe0e92` |
| 0.23.3 | `sha256:3fe32a1f4d21e093f334f4bbcf55b9bffa407e9ab64e4b410a570dba134b197a` |
| 0.23.4 | `sha256:2ee9c23b533aadfe7849ffc0b9cf02e60c8b2c81311840884160f47beb0de840` |
| 0.23.5 | `sha256:679062c5a5b53bb8419320377ce3fee1eb86dda5fdbaa673b45c1c75a3d97c2c` |
| 0.23.6 | `sha256:acae2004b67238ef7eb90e3c6ea978dcd9dbad7dc29baf2e3f67f3dccee9f1a0` |
| 0.23.7 | `sha256:99c7457b0396753641a36ddb8a94482117140fc285cc237d4806bd593c929507` |
| 0.23.8 | `sha256:73531a1b6911a36bed1f933fd8ccc4b4e52bd652d15b759c53bc7d5c684d94b1` |
| 0.23.9 | `sha256:8c9ff902c59632590150d7e5a22a01350a982aaee534aa63b0bce9739eb0546e` |
