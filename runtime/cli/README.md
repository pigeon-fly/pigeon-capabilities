# pigeon-runtime-cli

pigeon: build, plan, propose, bootstrap and apply any space's repository.

## Commands

| Command | What |
|---|---|
| `pigeon check` | Reads `.pigeon/space.toml` and `.pigeon/host.toml` and reports their problems. |
| `pigeon build [--out DIR]` | Builds the site from `.pigeon/site.toml`. |
| `pigeon plan [--direct] [--out plan.json]` | Plans the space against what its console (headless or not) last read, or against the account itself (`--direct`). |
| `pigeon propose [--yes]` | Stages the site and the released Worker in the console and proposes the plan (`PIGEON_PROPOSE_KEY`). When another runtime's Worker answers, its dry plan is shown beside this one's and, once confirmed (`--yes` without a terminal), proposed as it planned it; a Worker without a dry plan whose planning this release does not share (`compat.json`, `runtime/releases/README.md`) stops it before staging, with the step to take. |
| `pigeon apply --plan plan.json` | Applies a plan on the account's token: the bootstrap, for a space with no console. |
| `pigeon enrol` | The one-time code for a console's first passkey (`console = true`); a headless console has none, its approvals coming from the approvers' consoles. |
| `pigeon status` | The Worker's version and the proposals' outcomes, from the console (headless or not). |
| `pigeon proposer-key new [--label TEXT]` | Makes a proposer key for a federating space (headless, typically), prints it once and the request an approver pastes into their console under this space; only the key's hash is in it. |
| `pigeon lend-key` | Makes a lender's key and keeps its public half. |
| `pigeon hydrate start [--dry-run] [--prefix P] [--minutes N] [--skip-over-mib N] [--only-over-mib N] [--max-depth N] [--max-entries N] [--shards N] [--scan] [--missing] [--key K]… [--keys FILE] [--drop-archives] [--reason R] [--yes]` | Proposes a hosted run (`buckets.hydrate.start`) with the proposer key: the job the console's start form makes from the selection's source, the data bucket and the account's R2, checked here and printed; asked to confirm at a terminal (not with `--yes`, nor without a terminal). The space's Worker runs it once its approver approves it with the passkey. Prints the card and who approves it. `--only-over-mib N` (0.21.11) takes only objects larger than N MiB (the job's `only_over`, in every shard; the rest are passed over unlisted): the large objects a run with `--skip-over-mib` left out, read again from the start. A new run's id is at most 80 characters (`content.manifest` 0.1.7), so it is continued and split. `--key K` (repeated) and `--keys FILE` (0.22.1; one a line, blank and `#` lines left out) read exactly those keys, each under the selection's prefix and looked for at the source first (one not there is counted missing); refused with `--prefix`, `--only-over-mib`, `--skip-over-mib`, `--scan` or `--missing`, sharded with `--shards`; the printed job lists the first 20, and over 10,000 are several proposals, `<run>-p1` …. `--missing` (0.22.1) lists the source, looks each key up in the index, reads nothing and writes the keys with no sighting, for `hydrate retry` to pull. |
| `pigeon hydrate failures RUN [--out FILE]` | An ended hosted run's failed keys (0.22.1), its shards' together, read with the proposer key: each key once (a zip member's is its zip's), its size and problem, never bytes. Says when the list is not every failure (a run from before 0.22.1 kept only its report's first 200). `--out` writes the keys one a line, for `--keys`. |
| `pigeon hydrate retry RUN [--minutes M] [--shards N] [--reason R] [--yes]` | Proposes runs reading exactly an ended run's failed keys again (0.22.1), as the console's Retry failed; a missing scan's: its missing keys, as Pull missing. Each keeps the run's source and archive settings, for M minutes (60) in N shards (none); over 10,000 keys are several proposals. Warns when the run listed fewer failures than it counted. |
| `pigeon hydrate restart RUN` | Proposes a hosted run's continuation from its checkpoint, as the console's Restart (a stopped or idle run). |
| `pigeon bucket head B KEY` / `read B KEY --offset O --length N [--out F] [--original]` / `get B KEY --out F [--original]` | One object of a bound bucket, under a read grant (`pigeon bucket grant --role content --prefix blobs/ --bytes`): its metadata, a range, or the whole of it into a new file (0.23.4), checked by its SHA-256 where that is known. A dehydrated original's lighter copy is given in its place, said on stderr, under the same grant; `--original` refuses it. A grant reads at most 1 GiB a day. |
| `pigeon hydrate tree RUN [--against B] [--map OLD=NEW]... [--out DIR] [--bucket B]` | Reads the run's tree (`trees/RUN/` in the content bucket, one CSV part beside each manifest part) under a read grant with bytes (`pigeon bucket grant --role content --prefix trees/ --bytes`), 1 MiB a read, and prints its files, bytes, verdicts, top-level folders and duplicate groups: no path list. `--against` looks each path (mapped by the first `--map` prefix that matches) up among another bucket's keys and counts new, the same size, a different size; `--out` writes `tree.csv` and `against.csv`. `--write` proposes `buckets.hydrate.tree` instead, for a run from before trees were written; `--status` shows the approved tree writes of the run and its shards (0.21.1). |
| `pigeon hydrate <FOLDER \| s3://BUCKET/PREFIX> [--dry-run] [--prefix P] [--key K]… [--only-key K]… [--fingerprints] [--reopen-kept-archives]` | Runs a `buckets.hydrate` job here: a folder on this machine, or an S3-compatible bucket, into the space's data bucket (or `[buckets] content`, when the settings still name one) over R2's S3 API, as the Worker's importer would. Ctrl-C (or `pigeon hydrate stop RUN`) stops it after the object in hand. |
| `pigeon hydrate --resume RUN [--restart] [--drain]` | Continues a run kept here: one cut off from its last snapshot, within the space's pin of `buckets.hydrate`; one stopped as a new run from its checkpoint. |
| `pigeon hydrate status [RUN]` | The runs kept on this machine for the space, with their counters. |
| `pigeon import start [--prefix P] [--minutes N] [--reason R] [--yes]` | Proposes a bucket import (`buckets.import.start`, plan.md S4) with the proposer key: Super Slurper copies the source the record's `buckets.import` (or `buckets.hydrate`) options name into a new temporary R2 bucket, `<space>-temp-<source>-<date>`, for the approved minutes; checked here, printed and confirmed as `hydrate start` is. The space's executor runs it once approved with the passkey. |
| `pigeon import status [RUN]` | The space's newest import runs, or one run with its counts, failed and skipped keys and comparison, read from the console. |
| `pigeon import stop RUN` / `resume RUN` / `abandon RUN` | Pauses the run's job, resumes it within its approved time, or aborts it (its tokens revoked; the temporary bucket is kept). |
| `pigeon export start [--dry-run] [--source BUCKET] [--prefix P] [--dest-prefix P] [--shards N] [--minutes M] [--max-bytes B] [--accept-retention] --reason R [--yes]` | Proposes a bucket export (`buckets.export.start`) with the proposer key: one of the space's bound buckets (the content bucket by default) copied, adding only, into the Backblaze B2 bucket the record's `buckets.export` options name, under their prefix (narrowed with `--dest-prefix`, never moved); checked here, printed and confirmed as `import start` is. A dry run is approved too. The space's `Importer` takes it once approved with the passkey, and since 0.21.7 steps each shard in an `Importer` object of its own. |
| `pigeon export status [RUN]` / `compare RUN` | The space's newest export runs, or one with each shard (the object stepping it, its counts or ending: 0.21.7), its conflicts, failures and multipart copies, or its comparison of the source with B2. |
| `pigeon transcode start [--dry-run] [--kind video\|audio\|image]… [--shards N] [--minutes M] [--max-files N] [--max-bytes B] [--max-size B] --reason R [--yes]` | Proposes a transcode (`media.transcode.start`) with the proposer key: lighter, checked copies of the space's videos, sounds and pictures that have none yet, in the container image `[media] image` names; no source is changed or deleted. Checked here, printed and confirmed as `import start` is. A dry run is approved too. |
| `pigeon transcode status [RUN]` / `stop RUN` / `resume RUN` | The newest runs, or one with its machines, counts and the files with no copy; stops a run at its next step; proposes a stopped run's continuation for the passkey. |
| `pigeon export stop RUN` / `resume RUN` | Stops the run at its next step; proposes a stopped run's continuation (a new run going on after the last key each shard decided) for the passkey. |
| `pigeon app check` | Reads the space's own app (docs/apps.md): the options of `apps.publish`, `.pigeon/app.toml` and its icon. Nothing is sent. |
| `pigeon app identity [--reason R] [--yes]` | Proposes the app's signing identity (`apps.publish.identity`), made or renewed: run it again after `sign_in` or `push` is turned on, or when the certificate is about to end. |
| `pigeon app propose --source COMMIT [--reason R] [--yes]` | Stages the icon and proposes one release to TestFlight (`apps.publish.start`), built from the app's source at that commit of this repository. |
| `pigeon app status` | The signing identity (its certificate and profile, never its key) and the newest releases. |
| `pigeon git token --repo canonical\|work --scope read\|write [--ttl S]` | A git token for the space's repository in Artifacts, from its console with the proposer key, printed once: a read token (up to a day) or a work-fork write token (up to an hour) at once; a canonical write token is proposed, waited for until the owner approves it with the passkey, and claimed once (for seeding). |
| `pigeon git clone [DIR]` | Clones the canonical repository, adds the work fork as the remote `work`, and sets `pigeon git credential` as the clone's credential helper. |
| `pigeon land BRANCH` | Lands the work fork's BRANCH on the canonical repository's `main` by fast-forward, through the console with the proposer key; `behind` names `main`'s tip to rebase on. |
| `pigeon git credential get` | git's credential helper (with `credential.useHttpPath`): a read token for the canonical repository, a write token for the work fork. |

The Worker comes from the release named by `runtime` in `.pigeon/host.toml`, checked against
its pin (`bundle`); `--bundle DIR` (or `PIGEON_BUNDLE`) uses a local build, `--unpinned` allows
one that does not match.

Environment: `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID`, `FORWARD_TO` (the lender's forward
destination, never committed), `SITE_COMMIT`, `PIGEON_PROPOSE_KEY`.

`hydrate start` and `hydrate restart` propose a run the space's Worker makes; every other
`hydrate` form runs one on this machine (a folder named `start` is given as `./start`). Before
0.14.0 the command was `pigeon import` and the capability `buckets.import`: a record that still
selects `[capabilities."buckets.import"]` is refused with the migration (rename it to
`[capabilities."buckets.hydrate"]`, pin `^0.5`). From 0.17.0 `pigeon import` is the bucket
import again (`buckets.import` 0.1, pin `^0.1`); given a folder or an `s3://` bucket as before,
it says to use `pigeon hydrate`.

### Hydrating from this machine

`pigeon hydrate` reads the record's selection of `buckets.hydrate` (its pin and, for a bucket, the
source it names) and the settings' content bucket: the data bucket (`<space>-data`), or
`[buckets] content` when the settings still name one (plan.md B10). It refuses a space that does not select it,
a pin this pigeon's `buckets.hydrate` does not meet (it carries 0.5: a space pins `^0.5`), and
a bucket other than the selection's.

- **Keys**, only from the environment and held in memory, never written: `PIGEON_R2_KEY_ID` and
  `PIGEON_R2_SECRET`, an R2 access key for the content bucket (Object Read & Write on that bucket,
  made in Cloudflare's dashboard: the console does not mint one yet). An R2 key is scoped to a
  bucket, not a prefix, so a key for the data bucket also writes the space's mail and the
  console's records: make it for the run and delete it after; `PIGEON_SOURCE_KEY_ID` and
  `PIGEON_SOURCE_SECRET` for a bucket source. The endpoint is
  `https://<account>.r2.cloudflarestorage.com` (the settings' `account` or
  `CLOUDFLARE_ACCOUNT_ID`), or `--dest-endpoint`.
- **State**, never in the repository: `--state-dir` or `PIGEON_STATE_DIR`, else
  `~/Library/Application Support/pigeon` (macOS), `%LOCALAPPDATA%\pigeon` (Windows),
  `$XDG_DATA_HOME/pigeon` or `~/.local/share/pigeon`. Under `imports/<space>/`: `index.jsonl`
  (what the space holds of each source key, so a second run over an unchanged source records
  every object `unchanged`) and `runs/<run>/` (its record, job, snapshot and last checkpoint).
- **A folder** is listed as a bucket: the key is the path relative to the folder with `/`, the
  ETag `<mtime ns>-<size>` in hex (a file with the same time and size is unchanged;
  `--revalidate` reads every file), `--prefix` narrows it.
- **Hashes**: every object is hashed with SHA-256 and BLAKE3 as it is read (in memory, from a
  folder's file, or into a bucket object's stage on disk); with `--fingerprints`, a text held in
  memory (under 16 MiB) gets its SimHash too.
- **Zips** (`buckets.hydrate`, since 0.4): a zip held whole (under 16 MiB) is opened in memory and its
  members are walked one level deep, each a line and a blob of its own; the zip is kept beside
  the member in hand, and read again from the source when a resumed run lost it.
  `--reopen-kept-archives` walks a zip the space holds whole that was not opened completely.
- **Writes**: blobs under `blobs/sha256/…` create-only (`If-None-Match: *`), with
  `x-amz-meta-sha256` and `x-amz-meta-blake3` (on a multipart upload, given when it is
  created), each checked by a `HEAD` after (size, SHA-256 and BLAKE3: a blob there with
  another BLAKE3 is a conflict); objects of 16 MiB or more in parts; the run's files under
  `ingest/runs/<run>/`, as the Worker writes them.

## Agents

An agent (Claude, a script) proposes as a proposer of its own, never with the owner's key, so
its proposals are told apart and it can be cut off alone.

- **Its own key, made where it runs.** In the space's repository, on the agent's machine:
  `pigeon proposer-key new --label claude`. The key is printed once, with a request that holds
  only its hash. The key stays in the agent's environment: `PIGEON_PROPOSE_KEY`, or a credential
  the agent's network proxy puts on requests to the console's host (`Authorization: Bearer`).
  It is never written to the repository, committed, logged or pasted into a conversation.
- **Issued and revoked on the approving console**, with the owner's passkey: for a headless
  space, the owner pastes the request into their own console under that space (Settings ›
  Proposer keys, its row's Issue proposer key); for a space with a page, the owner makes a labelled key
  in Settings › Proposer keys and hands it over the same way. It lasts 90 days; Revoke
  on the same console refuses its next request.
- **What it can do.** Read `pigeon status`, `plan`, propose host plans (`propose`) and capability
  writes (`propose-write`, `import start`, `import restart`). Each proposal waits for the
  owner's passkey, and its card, `pigeon status`, the approver's Trusted spaces and the audit
  line say who proposed it: `by claude (dea7f4ebe1e6)`, the key's label and id.
- **What it can't.** Approve anything (only the owner, with a passkey); stop, abandon or clear
  anything (a signed-in session); change the selection or the settings except by proposing the
  record; reach the Cloudflare account. Proposer keys have no scopes yet (plan.md I3, settled
  for now): an agent's key can propose what any proposer key can, so the owner reads each card;
  the label is what tells its proposals apart. Source keys are set by the person at `pigeon
  secret set`'s prompt, never by an agent, whose environment never holds their values.

The site is built with the commit that last changed `.pigeon/site.toml`, `content/` or
`static/` (`SITE_COMMIT` when set): it seeds what the pages draw, so the same site builds the
same bytes in every clone. A shallow clone whose history ends before that commit cannot find
it and is refused; fetch the history (`git fetch --unshallow`) or set `SITE_COMMIT`.
