# pigeon-cloud-cloudflare

Cloudflare's API as a space's host uses it, as data: zones and DNS, Workers routes, Workers
(scripts, workers.dev, custom domains, uploads, secrets, cron triggers), R2 buckets and
objects, Email Routing (settings, rules, forward destinations) and the account's API tokens
(permission groups, list, mint, revoke).

Component `cloud.cloudflare`, layer 2 (Provider). Moved from the two hosts' copies of the same
client (docs/plan.md, H1). Depends on `spaces`, `spaces.names` and `spaces.plan` for `seen`.

- `Account::<endpoint>` answers a `Call` (one request and how its answer reads) or a `List`
  (a paged request, by page number or cursor, and how each page reads). A host sends the
  request with its token and hands the answer back; nothing here does I/O.
- `seen::Reading`: the answers, as a space's plan reads the account (`spaces.plan`'s
  `Account`), and the `Ids` behind them (custom domains, DNS records, routes, literal mail
  rules, destinations) for the steps that change or remove them. A host makes the calls and
  folds each answer in: `zone`, `worker`, `buckets`, `domains` (only the record's zones'),
  `dns`, `routes`, `routing` (a token refused Email Routing's settings reads it from the
  zone's DNS: Cloudflare's three MX, the SPF include and a DKIM key; it answers a note to
  show), `rules` (with the catch-all), `destinations` and `lent_mail` (a name the record lends
  for mail is a mail domain of its zone, on when its MX and SPF are there).
- `apply::calls(account, seen, ids, step)`: the calls a space's plan step makes, with the ids
  `seen` read for what it changes or removes (none for a step only the ledger takes; refused
  for an id not read, an adopted bucket gone, or a step not carried). A Worker's upload needs
  its modules: the host uploads it with `apply::worker_bindings` (`MAIL`, `SITE`,
  `FORWARD_TO`), or with `[buckets]` `apply::bindings_for` (each bucket by its role: `SITE`
  (the one site bucket), `DATA`, `AUDIT`, and `CONTENT` when named; `FORWARD_TO`; the Durable Objects
  `EXECUTOR` and, for a space importing buckets, `IMPORTER`; each imported bucket as
  `IMPORTED_<n>`). A Worker with an importer is uploaded with `limits.cpu_ms` 300000
  (`apply::cpu_ms_for`). `expire_bucket` sets a lifecycle rule expiring every object after a
  day and `delete_bucket` deletes a bucket (`ExpireBucket`, `DeleteBucket`, 0.6.0).
  `tidy_bucket` writes a hydrating space's content bucket's lifecycle: its other rules as read
  (`bucket_lifecycle_raw`, every field kept) and pigeon's two tidy rules (`tidy_rules`,
  `TidyBucket`, 0.9.0); the read reads that bucket's lifecycle (`Reading::tidy_lifecycle`). `apply::migration_for` makes
  each class once, in one migration to the last tag not reached yet (`v1`: `Executor`; `v2`:
  `Importer`; `v3`: `Transcoder`), from the `migration_tag` the account read keeps.
- `containers`: a container a Durable Object starts by itself (`durable_object` scheduling),
  with the calls `wrangler` 4.177.0 makes: `prepare_image`, `namespaces`,
  `container_application`, `create_container_application`, and the upload metadata's
  `containers` (`apply::container_for`). A run waits for the image first, so one the registry
  does not hold changes nothing. The application is made before the upload when the class is
  there already, else right after it: the upload may restart the executor, and a run cut short
  between the two is mended by the next proposal. An application is never changed or deleted.
  Unconfirmed live: that a token with Workers Scripts Write may list the namespaces, and which
  of its two documented names the account gives the Containers permission.
- `artifacts` (plan.md A1, A2, A4): Artifacts' namespaces, repositories, forks, git tokens
  (`create_repo_token`, its value a `Token`) and `main`'s tip by the REST log (`tip`); Queues,
  their consumers and the `pushed` event subscription (`push_subscription_body`: its source,
  `{type: "artifacts.repo", namespace, repo_name}`, is read from the Artifacts guide and not
  yet in the API reference). `scrub_tokens` drops the git token a create or fork answers
  with. The read reads a space's parts (`read::read_artifacts`); a run makes each
  `HostStep::Artifacts`. `machine::git`: `RepoTokens` (git tokens, `Effect::RepoToken`, their
  values kept by the runtime by id and never in an outcome) and `MainTip`, each on an account
  token minted for it and revoked.
- Absence is an answer where it is one: a 404 reads as none for the workers.dev subdomain,
  Email Routing, objects, and a token already revoked.
- Messages name the call as `METHOD path` with the account id replaced (`redact`).
- `Token` and `Secret` never print; a secret leaves only in a request's body.
- `multipart` encodes an upload for a transport that sends bytes, with a boundary made from
  the parts, never a fixed string (a Worker that uploads itself would hold it).

## Deferred

- The requests as effects of `spaces.plan`'s machines (H2); the transports themselves are
  `runtime/transport`'s.
