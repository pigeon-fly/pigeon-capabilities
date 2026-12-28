# pigeon-spaces-plan

Set a space up and keep it in step: from its record and resolved catalogue, the steps in its
account, diffed against what the account holds (design.md, "A space's life", "The space serves
it", "Zones", "How a lent name is served").

Component `spaces.plan`, layer 2 (Part). Depends on `spaces` (the record), `spaces.catalogue`
(`Resolved`), `spaces.names` (`lender_plan`, `borrower_plan`, `check_change`, `check_borrower`),
`web.routes` (the table, compiled), `web.console` (`plan_inputs`), `web` (`publish`: a built
site's manifest) and `identity.passkeys`.

- `table(record, borrowed, resolved) -> Table`: the space's route table from its record: own
  zones, borrowed names (whole, unexpired leases), enabled routes, private paths, lends, and
  the console's mount from the resolved `web.console` options (none: headless).
- `host::make(&Made) -> HostPlan`: a host of one space's plan (plan.md, "H: hosts as data").
  `plan` with what the host adds: its mail bucket (made like a site's bucket), the site's
  publish (`web`'s `publish::diff` of the build against the last manifest: `publish` or
  `published`), placed before the Worker; the Worker uploaded again when its built bundle
  differs from the one it was last uploaded with; a lender's lease table (`leases`, or
  `leases_written` when it is the record's) and lending key (`lend_key`, `lend_key_made`).
  The Worker's upload carries its Durable Objects (`ExecutorObject`): the executor's
  (`Made::executor`, `Executor`, migration tag `EXECUTOR_TAG` `v1`) and, for a space that
  selects `buckets.hydrate`, the importer's (`Made::importer`, `Importer`, `IMPORTER_TAG` `v2`;
  only beside an executor) and, for one that selects `media.transcode`, the class that starts
  the media container with its image (`Made::transcoder`, `ContainerObject`, `Transcoder`,
  `TRANSCODER_TAG` `v3`; only beside an importer). `[buckets] imported` (`Made::imports`, 0.9.0) are bound on the
  upload (`UploadWorker::imported`) and never made: one the account lacks stops the plan. One
  being removed goes in two proposals: `ExpireBucket` (a lifecycle rule expiring every object
  after a day) while it is still bound, then, once unbound, `DeleteBucket` after the upload.
  A space that hydrates (`Made::tidy`, 0.11.0) keeps its content bucket tidy: `TidyBucket`
  sets two lifecycle rules there beside the bucket's others (unfinished multipart uploads
  aborted, `ingest/stage/` deleted, after `TIDY_DAYS`), `ok` once `Account::tidy` shows them. Tags are made in order, each holding the classes before it
  (`at_least`), so each class is made once, read back from the Worker's `migration_tag`.
  Cut to a `Stage` (`preview`, `domains`, `mail`; none is every step). A step the host does
  not carry stops it (`Carries::Lender`: no capability Worker, OAuth client or relying party;
  `Carries::Borrower`: nothing of a zone's either). Its digest is taken as
  `<host>.host.plan`; its approval is `apply`'s subjects for the space steps, `site.publish`
  for the publish and `spaces.names` `leases` and `lend-key`. A site with no build, or a
  record that lends with no Worker, is `spaces.plan.host`.
- `host::run`: running it, the parts with no I/O. `Authorization` (`bootstrap`, or `approved`:
  a passkey's approval of one plan digest, checked); `check_approved` (the plan made again
  has the approved digest and is not stopped); `in_order` (the steps that change something,
  the running Worker's own upload last); the Worker bundle (`BUNDLE_FILES`, `BundleRef` by
  module hash with its digest when staged, `bundle_digest` over names, bytes and the forward
  destination, `check_staged`). Refusals are `spaces.plan.run`.
- `host::proposal`: what a host's plan is made from but the account. `Inputs` (the record and
  host settings as text, the site's manifest and the Worker bundle by hash; `check`) and
  `Submitted` (with the digest the command line planned); `account_id` (the host's own for a
  `home` record, else the record's linked account: 32 lowercase hex, else `spaces.plan.host`);
  `space_changes` (the space steps that change something: what a token is minted for).
- `plan(&Inputs, today) -> Plan`: `Inputs { record, resolved, peers, account, ledger, rules,
  scripted, lender_cookies }`. Steps: each own zone in the account and live; a bucket per
  site; the one Worker, uploaded with the compiled route table, the lease table, the console's
  bundle and the inline capabilities (its `module` digest kept in the ledger); a Worker per
  capability placed in its own; workers.dev for a borrower's protected origin or a preview; a
  custom domain per host an own zone serves; a lending zone's wildcard `AAAA 100::` record and
  `*.zone/*` route; the console's OAuth client and passkey relying party; mail (below). Each
  is `ok`, a change, `adopt`, a `conflict` (pigeon's name, not in the ledger, and different
  or not adoptable: never touched, the plan stops), `blocked` (a zone not in the account or
  not live, no account linked), `pending` or `keep`.
- **Adopting what exists** (`Inputs::adopt: Adoptable { workers, buckets }`): what is there,
  not in this space's ledger and just as the plan wants it becomes `Step::Adopt { what: Held,
  name }`, which changes nothing in the account and writes the ledger (effect `update`, so a
  delegate may approve it): a custom domain the Worker serves, a wildcard's DNS record or
  route of the same content, Email Routing on with every record it needs, a mail rule to the
  Worker, a forward destination. A Worker or bucket is adopted only when another of pigeon's
  ledgers holds it (`adopt`, the old instance's rows at a cutover): its content cannot be
  compared, so by name alone it stays a conflict. An adopted Worker's digest is kept as
  `adopted`, so the plan then uploads a new version (`replaces`). What is there and differs is
  a conflict with the reason, never an overwrite; what the ledger holds is unchanged.
- **Mail** (`mail`), from `capabilities."email.receive".options` read as data, as
  `email.receive` reads them: `domain`, default the primary zone, one of the space's zones;
  `addresses`; `catch_all` (on unless set); `forward_to`; `forward_scope` `listed` or `all`.
  With `domains` (zone name → its own `addresses`, `catch_all`, `forward_to`,
  `forward_scope`, each unset one the top level's), mail is received on exactly those zones,
  each one of the space's own (`domain` beside it, or a borrowed name, is refused); without
  it, on the one `domain`. Checked as `spaces.plan.mail`, per domain; a destination on any of
  the space's mail domains is refused (it would loop), and one at `mail@` a name the space
  borrows is a warning (the lender hands it back: stored twice). `mail::wanted` gives one
  `Mail` per domain, the primary zone first. Each zone's mail DNS is reviewed first: a live
  MX that is not the provider's, or an SPF or DKIM record of the same name with other
  content than Email Routing needs, is a conflict, which stops that zone's Email Routing,
  not another's. Then per zone `enable_email_routing` (listing the MX, SPF and DKIM records
  the provider writes, as the account names them, and observing `mail_dns:<zone>`);
  `set_mail_rule` for the catch-all (`*@zone`) or each listed address to the Worker that
  receives mail (the space's, or `email.receive`'s own); then each forward destination once,
  whichever zones forward to it: `add_destination` and a `pending` notice until it is
  verified. Removals (a rule or destination the ledger holds and the record no longer wants,
  a zone dropped from `domains` losing its rules: `remove_mail_rule`, `remove_destination`)
  are deletes, the person's; a zone's Email Routing stays on and its records stay (`keep`).
  A name pigeon turned Email Routing on for (a name lent for mail) that nothing wants mail at
  any more gets `disable_email_routing` (a delete): Email Routing off, and the provider removes
  the MX and SPF it wrote there (`removes`). Never a zone's apex, and only what the ledger
  holds. Mail
  inline makes the space's Worker wanted even with no
  site. What the
  ledger holds and the record no longer wants (a custom domain, a wildcard, a console's client
  or relying party) is removed; Workers and buckets stay until `spaces.retire`. The home space
  needs the platform's `rules`: its own Workers and hosts are kept, and it uploads no Worker.
  Problems with the record refuse the plan: its table (`web.routes.*`), the console's mount
  (`console.*`), a borrowed name used beyond its lease (`spaces.names.limit`), a name lent
  onward or moved (`spaces.names.onward`, `.transfer`).
- **A space named by its lent name** (`spaces.names::create`) is planned in its own account
  with the borrowed name as its only zone (`web.routes` makes it the primary): its steps name
  no zone (its Worker, at workers.dev as the protected origin, its buckets, a forward
  destination). Its mail (`email.receive` on, no zone of its own, or `domain` the borrowed
  name) is `mail@<name>.<zone>` and `Mail::lent_by` the lender: no Email Routing step and no
  rule in its plan. The lender's plan, in the lender's account, carries what serves the name:
  the web wildcard, and for a name lent for mail (`lender_plan`'s `mail` and `mirrors`) the
  name's own `AAAA 100::`, the `*.<zone>` MX and SPF mirrors, Email Routing on for the name
  and its one rule to the lender's Worker. Creates may be delegated; removals stay with the
  person. Each side's ledger keeps its own. The ledger names a web DNS record by its name, an
  MX or TXT record as `<name> <TYPE> <content>` (`account::dns_key`); `RemoveDns` then carries
  its `type` and `content`, `AddDns` an MX's `priority`. When the space later adopts a zone,
  that zone is primary, the borrowed name stays served, and the id, Worker and bucket stay
  (`tests/lent_name.rs`).
- **A git host in Artifacts** (`artifacts`, plan.md A1): a record whose `repo` is
  `{ kind = "artifacts", namespace = <id>, repo = <id> }` plans, after its Worker, the
  namespace, the canonical repository (default branch `main`), the work fork `<id>-work`, the
  Queue `<id>-artifacts-events`, the space's Worker as its consumer, and a `pushed` event
  subscription for each repository: each a `HostStep::Artifacts(ArtifactsStep)`, approved as
  `<space>:cloud.cloudflare.artifacts` and observed absent. Create-only: what the read found
  (`Account::artifacts`, `SeenArtifacts`) is `ok`, never replaced, and no plan removes any of
  it. A record in Artifacts with nothing read stops the plan.
- `Step::effects` (create, update, delete, revoke), `Step::observes` (the observation keys its
  basis names: `worker:`, `workers_dev:`, `bucket:`, `domain:`, `dns:`, `route:`, `client:`,
  `party:`, `zone:`, and for mail `routing:<zone>`, `mail_dns:<zone>`, `rule:<matcher>`,
  `destination:<address>`), `Step::line`; `Account::state` / `observe` answer the keys from what the
  host reads; `Ledger::after(step)` is the ledger once a step is done.
- `subjects(plan, record, account)`: the `apply` write, declared `computed` with each step
  listing its effects, as at most two subjects: what only makes or updates (delegable within
  the `space` and `kinds` a grant bounds), and what removes or revokes (destructive: the
  person's, by the floor). Each observes the record's digest and exactly what its steps touch.
  A plan a step stops is refused (`spaces.plan.stopped`).
- `check(current, next, peers, resolved, today)`: what a plan would refuse in a record edit,
  before it is proposed.
- Tools, with fixtures: `plan`, `table`, `check`, `observe`, `ledger`; the write `apply`.
  `tests/delegated.rs` runs the floor on both subjects.

## Deferred

- The data store waits for the `content` capability's steps. Mail on a subdomain of a zone,
  an old provider's leftover records listed as stale (beyond the MX, SPF and DKIM conflicts),
  and the OAuth client and relying party being adopted into the ledger are not done yet.
- `spaces.retire` and `spaces.tenancy::fates` do not yet read the ledger's mail rows
  (`email_routing`, `mail_rules`, `destinations`).
- Visitor sign-in relying parties for private paths are `site_passkeys`' at run time; the plan
  makes only the console's.
- Uploading the Worker, the tables' bytes, the origin key and every API call are the host's.
