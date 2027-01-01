# pigeon-buckets-dehydrate

Walks a space's content index and removes file blobs from its bucket once their bytes are
proven in a locked Backblaze B2 copy: inventory, verify, lock, tombstone, purge and restore,
resumable and sharded.

Component **`buckets.dehydrate`** 0.1.4, layer 4 (Job: `dehydrate` is a job folder in `buckets/`
only, `kit.declare::DOMAIN_JOBS`), depending on `kit`, `buckets.s3` (throttles), `content`,
`content.dehydrate` (the rules) and `content.manifest` (run ids). The machine is sans I/O; the
Worker host that performs its effects is the runtime's (0.21.12: `runtime/worker/src/dehydrate`,
the console's Dehydrate view and `pigeon dehydrate`; see [Host contract](#host-contract)).

**What it never touches.** Only keys under `blobs/sha256/` are ever deleted, only by `purge`,
only after the grace, only on fresh evidence (the copy read back and hashed again) whose digest
equals the tombstone's, and never a blob a mail line references. The catalogue
(`ingest/runs/…`, `trees/…`, reports), the ledger, `_pigeon/`, the content index and its
sightings, `quarantine/`, `derived/` and every blob mail references stay.

- **Job** (`JobSpec`, approved by `start`): `space`, `run` (`new_run`:
  `<YYYYMMDD>-dehydrate-<space>-<6 hex>`, at most 80), `mode` (`inventory`, `verify`, `lock`,
  `tombstone`, `purge`, `restore`), `sources` (`content.dehydrate::SourceMap`), `policy`
  (default: `hashed`, 90 days' lock, 7 days' grace), `dry_run`, `max_minutes` (1 to 10080),
  `max_reads` and `max_bytes` (optional, not 0), `shards` (1 to 32), `resume` (`run`, `after`:
  the last SHA-256 decided) or `resumes` (one per shard), `only` (SHA-256s, sorted, at most
  10,000, no fewer than the shards). A shard's job (`JobSpec::shards`) carries `shard`, its even
  part of `only` and its split of the reads and bytes; without `only` it takes the blobs whose
  SHA-256 is in its part of the space (`range`: contiguous by the first eight hex digits).
- **Approval**: `start` files the job (effects create, spend) and, for every mode but
  `inventory`, `content.dehydrate`'s write of the mode's name with a `RunChange` (`run`,
  `mode`, `sources`, `policy`, `only`): `verify` spend, `lock` update, `tombstone` delete,
  `purge` purge (destructive: a delegate never approves it), `restore` update. The host runs a
  start only with both approved.
- **Walk**: the mail references once (the run's part), then the index a page at a time (100
  blobs, SHA-256 order, after the last answered, or `resume.after` first). Each blob, in order:
  - a blob a dehydrate purged is passed over (`gone`); in a purge, one with no open dehydrate
    tombstone (`not_tombstoned`) or in its grace (`not_yet`) too; in a verify or a tombstone, one
    already tombstoned (`already_tombstoned`);
  - the rules that need no B2 request: another tombstone, mail, quarantine, a sighting the map
    takes; a verify marks such a blob `kept`; in a purge, a blob mail now references has its
    tombstone restored (`restored`) and is not purged;
  - lock and tombstone take only blobs a verify marked `verified` (or `locked`, or, for a
    lock lengthening a worn lock, `tombstoned`) at the same location and evidence (else
    `unverified`);
  - with the policy's `require_rendition`, its lighter copy is looked for in the space's own
    bucket (`rendition`), by the records the page names: none named or none there, it is kept
    (`no_rendition`) with no B2 request, and a purge restores its tombstone (`restored`);
  - its copy is HEADed, then by mode: **inventory** asks the export's record when the HEAD
    claims no SHA-256, and judges a `sized` evidence (`candidates`: would pass once read back
    and locked); **verify** reads the copy back (`read`) and marks it `verified` (every rule,
    or all but the lock: reason `unlocked`) or `kept`; **lock** locks a verified copy until
    `Policy::lock_until`, unless already locked to `Policy::locked_from` (`already_locked`), then
    marks it `locked`; **tombstone** writes a tombstone of reason `dehydrated` (approval: the
    run, or a shard's parent), the verify's digest as its evidence, grace from the policy, and
    marks it `tombstoned`; **purge** reads the copy back again and, on a digest equal to the
    tombstone's, asks `delete` of the blob's key, closes the tombstone `purged` and marks it
    `purged` (a copy that reads otherwise is `stale`, its tombstone left open); **restore**
    asks B2 nothing: an open dehydrate tombstone is restored; a purged one's B2 location goes to
    `Report::hydrate`, and once the index says the bytes are back (`stored`) its tombstone is
    closed `restored`.
- **Dry run**: reads and judges as the mode says; no `lock`, `mark`, `tombstone` or `delete`.
- **Failures**: each effect is tried 3 times (`ATTEMPTS`, 1 s then 10 s apart). A throttle
  (`buckets.s3.slow_down`: B2's `503 SlowDown`, any `503` or `429`) is not a failed try: it is
  waited out (`buckets.s3::throttle_wait`, up to `THROTTLE_TRIES`, 12, in a row) and slows the
  run (`Pace`, per machine: 250 ms between blobs doubled per throttle to 2 s, eased by a third after
  10 answers in a row; 10 s, a tenth and 50 before 0.1.7), counted in `counts.throttled` and `throttle_ms`. A read that came further
  since its last failure (`reading`, 0.1.6) has its tries anew. A blob whose effect keeps
  failing is counted `failed` with its reason, and the walk goes on; `FAILS_MAX` (5) in a row
  fail the run. The mail references or a page that cannot be read fail the run
  (`buckets.dehydrate.index`): nothing is judged without them.
- **Budgets and time**: before each read, the approved reads and bytes; between blobs, the
  approved time less five minutes or a tenth. Past any, the run stops `stopped`
  (`buckets.dehydrate.budget`, `.time`) with the last SHA-256 decided (`Report::after`;
  `Report::resume`). Shards split the reads and bytes and each has the full time.
- **Report**: `counts` (`blobs`, `bytes`, `gone`, `dehydratable(_bytes)`, `candidates(_bytes)`,
  `kept(_bytes)`, `heads`, `reads`, `bytes_read`, `verified(_bytes)`, `locked`,
  `already_locked`, `tombstoned(_bytes)`, `already_tombstoned`, `not_yet`, `not_tombstoned`,
  `purged(_bytes)`, `stale`, `restored`, `to_hydrate(_bytes)`, `not_dehydrated`, `would_lock`,
  `would_tombstone`, `would_purge`, `would_restore`, `failed`, `throttled`, `throttle_ms`; each
  left out while 0), `kept` by reason, `rules` (per source map rule: `blobs`, `bytes`, `found`,
  `missing`, `candidates`, `dehydratable`, with bytes), `kept_list` and `failures` (the first
  1,000 each), `hydrate` (by B2 account and bucket, the first 10,000 keys), `after`, `notes`,
  `problems`.
- Snapshot schema 1 (`RESUMES` 1); every field past the job defaults, so a snapshot from before
  a field reads.

Tools (read): `check` (what is wrong, what it would do in a line, its shards and when its time
ends), `shards` (each shard's run id, range and job). Writes: `start` (create, spend), `stop`
(update).

## Host contract

The host holds the job, the space's data bucket, the content index (D1), and a B2 key that can
read, and for `lock` set retention on, the B2 buckets the source map names (`backblaze:<label>`
accounts; never `deleteFiles`). The run's effects never carry a secret. Every answer is the JSON
below, or the kit's `{"reply": "done"}` / `{"reply": "failed", "problems": […]}` (a failure is
tried again by the run; a B2 throttle is answered `buckets.s3.slow_down` with its
`Retry-After`, as `buckets.s3::answer_problem` makes it). Common effects: `checkpoint` (save
the snapshot; before each page), `progress`, `sleep`.

| Effect (`{"effect": …}`) | What the host does | It answers |
| --- | --- | --- |
| `mail_refs` `{from, below?}` | The SHA-256 of every blob a mail record references (`email.receive`'s `index/records/…`, `index/lines/…`, `index/deliveries/…` and their `derived/…`), within `from` (inclusive) and `below` (exclusive) as strings. Built once per run (a host that caches it keeps one per shard, or writes a shared one once: shards start together). Must be complete: if it cannot be, fail. | `{"answer": "mail_refs", "sha256s": [..]}` |
| `page` `{from, after?, below?, limit, only?}` | The content index's blobs with `sha256 >= from`, `> after`, `< below`, in SHA-256 order, at most `limit`, only those in `only` when given. Each with all its sightings (`{account, bucket, key, member?}`; a member's `member: {zip_sha256, zip_size, path, in_manifest}`, `in_manifest` by `content.dehydrate::member_proven` over the stored manifest lines), `quarantined`, every tombstone of the blob, its dehydrate row (`mark`, the last `mark` written) and `stored` (whether the data bucket holds `blobs/sha256/…` of it now) and `renditions` (the keys of the records of its lighter copies, as the index names them: where to look, never proof). | `{"answer": "page", "blobs": [{"blob": {sha256, size, sightings, quarantined?, tombstones?}, "mark"?, "stored"?}], "more": bool}` |
| `rendition` `{sha256, records}` | Reads each record (`renditions/links/…`) from the space's bucket and answers the first whose rendition the bucket holds now, by `content.renditions::replaced`: the size, and the SHA-256 the bucket checked the bytes by, or, where it holds none (an object put in parts), the bytes read back and hashed. None, and why, otherwise. | `{"answer": "rendition", "rendition": {"sha256", "size"}}` or `{"answer": "rendition", "why"?}` |
| `head` `{location: {account, bucket, key}}` | `buckets.s3::head_object` of the key in that B2 bucket with the account's key. `404` is none. | `{"answer": "head", "object": {"size", "sha256"? (x-amz-meta-sha256), "retain_until_ms"? (x-amz-object-lock-retain-until-date), "mode"? (x-amz-object-lock-mode, lowercased)}}` or `{"answer": "head", "object": null}` |
| `export_record` `{location}` | What an earlier `buckets.export` run recorded of that key (a report's `multipart` line, its SHA-256 and size), if any. | `{"answer": "export_record", "size"?, "sha256"?}` |
| `read` `{location, size}` | Reads the object (by ranges, e.g. 16 MiB) and hashes the bytes (SHA-256, `content::Sha256Hash` to carry the state across requests). | `{"answer": "read", "size": <bytes read>, "sha256": <hex>}`; or, failed part way, `{"answer": "reading", "read": <bytes hashed so far>, "problems": […]}`, the state kept: asked again, it goes on from there |
| `lock` `{location, until_ms}` | `PUT ?retention` (governance, `RetainUntilDate` `until_ms`) on the key, **never shortening** a retention already later (it reads it first and keeps the later). Reads it back. | `{"answer": "locked", "retain_until_ms", "mode": "governance"}` |
| `mark` `{mark}` | Upserts the blob's dehydrate row (`content.dehydrate::Mark`: `sha256` key, `state`, `reason`, `location`, `evidence`, `digest`, `run`, `at_ms`) in a table of its own. | `{"reply": "done"}` |
| `tombstone` `{tombstone}` | Upserts the `content::Tombstone` by `sha256` and `approval` (open: the blob is hidden from reads; `restored`: shown again; `purged`: closed). Never deletes the index row or its sightings. | `{"reply": "done"}` |
| `delete` `{key}` | Refuses unless `key` starts `blobs/sha256/` and is the content-addressed key of a 64-hex SHA-256; deletes that object of the space's data bucket. Absent is done. The index row stays. | `{"reply": "done"}` |

A host answers each effect once; if its isolate is lost, it resumes the snapshot and the run asks
the same effect again (each is idempotent: a second `delete`, `mark` or `tombstone` changes
nothing).

**Restore after a purge.** The report's `hydrate` lists, by B2 account and bucket, the keys to
read back: the host proposes a `buckets.hydrate` run of an S3 source (that B2 bucket and
account) with `keys` set to them, read again though the index has seen them before
(`revalidate`: their bytes are gone). Once it has put the blobs back, a restore run closes their
tombstones (`stored` true).

## Limits

- One effect at a time: a HEAD and a read per blob verified, a HEAD per blob inventoried or
  locked; a page per 100 blobs.
- The mail references of a run's part are kept in its snapshot (65 bytes each).
- A tombstone's grace is the policy's; a lock run sets 90 + 7 + 7 days by default.

## Options

A space selects it beside `buckets.hydrate` (what a restore proposes), with a content bucket
and a console (`spaces.host` refuses it otherwise). Every option is optional; secrets are
named, never held (`${NAME}`, set with the passkey; none reserved or `PIGEON_`/`IMPORTED_`):

```toml
[capabilities."buckets.dehydrate"]
pin = "^0.1"

[capabilities."buckets.dehydrate".options]
require = "hashed"   # or "sized"
min_lock_days = 90   # 1 to 3650
grace_days = 7       # 0 to 365; 0 only for a shorten
require_rendition = false  # true: only files with a checked lighter copy leave the bucket
max_minutes = 600    # a run's approved minutes by default

[[capabilities."buckets.dehydrate".options.sources]]
from_account = "r2:home-a"
from_bucket = "home-a-temp-photos-a"
from_prefix = ""     # optional
to_account = "backblaze:home-a"
to_bucket = "photos-copy-a"
to_prefix = "from-r2/"
region = "us-west-004"

# Or, in place of sources: where buckets.export copied the data bucket, key for key.
[[capabilities."buckets.dehydrate".options.exported]]
account = "backblaze:home-a"
bucket = "home-a-copy"
prefix = ""          # optional: the export's
region = "us-west-004"

[[capabilities."buckets.dehydrate".options.keys]]
account = "backblaze:home-a"
read_key_id = "${DEHYDRATE_READ_KEY_ID}"
read_secret = "${DEHYDRATE_READ_SECRET}"
lock_key_id = "${DEHYDRATE_LOCK_KEY_ID}"   # with lock_secret, or neither
lock_secret = "${DEHYDRATE_LOCK_SECRET}"
```

`exported` is one row at most, and goes before every source: each blob is looked for there at
its own key (`blobs/sha256/…`), whatever it was seen as.

`selected` reads them (`Selected`: the `SourceMap`, each account's region and keys, the
`Policy`), refusing a secret named twice, half a lock key, an account the map names with no
`keys` row, or two regions for one account. The host checks the read key at every start as
read-only (every capability one `buckets.backblaze` counts as reading, `readFiles` among them,
its bucket and prefix the copy's), the lock key at a lock's start with
`buckets.backblaze::check_lock_authorization`, and each bucket's default retention with
`check_default_retention(min_lock_days)`: a note in an inventory, required before a purge.
