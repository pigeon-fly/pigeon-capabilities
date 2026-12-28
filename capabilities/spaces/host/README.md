# pigeon-spaces-host

A space's host as data: its record (`.pigeon/space.toml`) and host settings
(`.pigeon/host.toml`, `spaces.core::host::HostSettings`) checked together, the runtime's offer,
the route table its Worker compiles, a lender's lease table, and the host's plan against what
was read of the account (`Space::plan`).

Component `spaces.host`, layer 2 (Part). Merged from the first two hosts' own `space` crates
(docs/plan.md, "H: hosts as data"): a borrower (`[lender]` in its settings, a lent name, no
zone) and a lender (zones of its own, `[[lend]]` rows with their origins in `[lend]`) are the
same code, told apart by data.

- `Space::load`: the record, `${NAME}` placeholders filled from the host's variables, and the
  settings; `validate` (a borrower against its lender's side of the lease, a lender's
  `[[lend]]` rows each with an origin).
- A headless console (`console = "headless"`, `headless_problems`): each approver's platform
  trusted, each approver sharing `web.console.proposals` with the space (`[[share]]`, person
  `owner`, app `console`), and no site served behind the gate (a gated face, an `[[access]]`
  row), since a headless console signs nobody in. `Space::console_page` is
  the page's path when the settings serve it.
- One site bucket (`site_buckets`, `spaces.host.bucket`): every `[[site]]` is published to
  `[buckets] site`, one site per bucket, its private pages under `_private/`.
- The gate (`gate_problems`, `spaces.host.gate`): `[gate] path` is a prefix
  `web.routes::gate::prefix_problem` allows; a borrower's is its lender's (each `[lender]`
  entry's `gate`, else `/_pigeon/gate/`), since the lender answers the sign-in page for the
  name. A headless console with `unsigned = "redirect"` is noted: it signs nobody in.
- The console on the zone's apex: `console_name` may be the apex of a `[[zone]]` row
  (`spaces.host.console_name`). `console_path` (`console_path_problems`,
  `spaces.host.console_path`) is `/_pigeon/` or a path outside it, `/` only where no console
  name serves the site; a site route on a console host (`console_hosts`: a console name that
  serves the site) stays out of `/_pigeon/` and a `console_path` outside it. On a console host
  the `csp` lets in only `'self'` and the script origins `console_host_scripts` names, and in
  `connect-src` also each one's reporting origin (`SCRIPT_CONNECTS`); each is noted
  (`console_host_problems`, or `console_host_csp_problems` with the origins the site's build
  loads; `spaces.host.console_host`). `[[moved]]` (`moved_problems`, `spaces.host.moved`):
  `from` the own lease's host or a host in the space's zones, `to` the console's name or a zone.
- `offer`, `resolve`: what the runtime carries (`site` and `email.receive`, inline; and
  `buckets.hydrate`, inline, once the runtime passes its declaration: `LINKED_PARTS` meets its
  `buckets` and `buckets.s3`, as it meets site's `web`, `web.blocks` and `web.charts`).
- **`apps.publish`** (0.8.5): `LINKED_PARTS` meets `apps` and `apps.apple`; `APPS_SECRETS` are
  the options that name Worker secrets, never filled; `apps_problems` (`spaces.host.apps`)
  refuses a space without a console's executor, a secret that is the Worker's own (with
  `APPLE_DIST_KEY`, which it makes itself) and one name for two.
- **`buckets.dehydrate`** (0.8.4): `LINKED_PARTS` meets `content.dehydrate` (its rules, linked
  into the runtime); `dehydrate_problems` (`spaces.host.dehydrate`) refuses a space that selects
  it with no content bucket, no console, no `buckets.hydrate` selection (a restore proposes
  one), or a `keys` secret that is reserved or `PIGEON_`/`IMPORTED_`. It plans nothing new: the
  Importer and its bindings are the hydrate's.
- **`buckets.hydrate`, hosted** (plan.md, B1). The offer carries it with the host's options
  (`hydrate_options`), added to its own declaration whatever its version:

  ```toml
  [capabilities."buckets.hydrate"]
  pin = "^0.5"
  placement = "inline"

  [capabilities."buckets.hydrate".options]
  source = "backblaze:home-a"          # the source's account, as its lines record it
  endpoint = "https://s3.example.test" # its S3 endpoint: https:// and a host
  region = "us-west-004"               # the region requests are signed for
  bucket = "home-a-photos"             # the bucket copied from
  prefix = "2024/"                     # optional: only keys under it
  key_id = "${SOURCE_KEY_ID}"          # the Worker secret holding the access key id
  secret = "${SOURCE_SECRET}"          # the Worker secret holding the secret access key
  ```

  `key_id` and `secret` (`HYDRATE_SECRETS`) name Worker secrets as `${NAME}` (`SECRET_PATTERN`;
  a value is refused, and never shown): `Space::load` never fills them from the host's
  variables, and `hydrate_secrets` gives the names. `hydrate_problems` (`spaces.host.hydrate`):
  the selection needs `[buckets]` (it copies into the data bucket, or `[buckets] content`
  when the settings still name one: plan.md, B10), a console on runtime 0.2 or later (the
  executor runs approved starts; the `Importer` object, `IMPORTER_CLASS`, rides beside its
  `Executor`), and two secret names of its own, none the Worker's (`RESERVED_SECRETS`,
  `PIGEON_*`). Its plan binds the object as `IMPORTER`, migration `v2` sent once, and adds no
  bucket and no binding. A selection may read one of `[buckets] imported` instead of an S3
  source (`imported`, 0.6.1: no S3 options and no secrets beside it); a legacy `[buckets] content` is made and bound as `CONTENT`. Without the selection a space plans
  exactly as before (the digests of a lender, a borrower and a headless space are tested).
- A selection of `media.transcode` (`transcode_problems`, `spaces.host.transcode`) needs
  `[buckets]`, a console's executor and `[media] image`. Its plan binds the class that starts the
  container as `TRANSCODER` (`TRANSCODER_CLASS`, migration `v3` sent once, after the importer's)
  with the image `pigeon-media@<digest>` (`MEDIA_REPOSITORY`) of the account's own registry.
- `Space::routes`, `Space::leases`, `Space::plan`; `Read`, what was read before a plan.

## Deferred

- A stage other than a lender's every stage (`mail`): the hosts' `--stage` flag is gone.
