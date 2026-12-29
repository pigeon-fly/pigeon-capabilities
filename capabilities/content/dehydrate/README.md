# pigeon-content-dehydrate

Removes file blobs from the space's bucket once their bytes are proven in a locked Backblaze B2
copy: the rules, tombstones, purge and restore.

Component `content.dehydrate`, layer 2 (Part), depending on `content` and `content.manifest`.
`buckets.dehydrate` runs these rules over a whole space; the tools here do the same for a
handful of blobs.

A space's data bucket holds file blobs at `blobs/sha256/<2>/<2>/<64>` and mail (whose message
bytes are blobs too). A dehydrate removes a file blob's bytes from that bucket only once they are
proven to be in a B2 bucket the space can read back, locked there, and never a blob mail
references. It keeps the catalogue (`ingest/runs/…`, `trees/…`), the ledger, `_pigeon/`, the
content index and its sightings, `quarantine/` and `derived/`.

- **Where** (`SourceMap`): rules `{ from_account, from_bucket, from_prefix, to: { account,
  bucket, prefix } }`, the copy's account `backblaze:<label>`. A sighting's key goes to
  `to.prefix` plus the key less `from_prefix` (the longest matching `from_prefix` wins), as
  `buckets.export` copies keys. A zip member (`<zip key>!/<path>`, or a sighting with
  `MemberOf`) is at its zip's location: proven only with the zip's size and SHA-256 and a
  stored manifest member line (`member_proven`). `target` picks a whole object's sighting
  first, then a proven member, then any. With `exported` (`{ account, bucket, prefix }`,
  0.1.4), the space's own bucket was copied into B2 key for key: every blob, a zip's member
  too, is at `prefix` plus its own key (`blobs/sha256/…`), before any rule, and the map may
  have no rules. The tool `map` answers by the rules alone: it is given no blob's SHA-256.
- **Evidence**: `{ level: hashed | sized, size, sha256?, retain_until_ms?, mode?, at_ms,
  by_run? }`. `hashed` is the bytes read back by this space and hashed; `sized` a HEAD's size
  and a claimed SHA-256 (metadata or the export's record). `evidence_digest` is the SHA-256 of
  the blob, the location, the level, size and SHA-256: not when it was seen, nor the lock.
- **Policy**: `require` (`hashed`), `min_lock_days` (90; 1 to 3650), `grace_days` (7; 0 to
  365), `require_rendition` (false): only a blob whose checked lighter copy the space's bucket
  holds (`Blob::rendition`, set by the host once `content.renditions::replaced` passed) may
  leave it. A lock run sets `min_lock_days + grace_days + 7` days (`lock_until`), so a purge after
  the grace still finds the lock long enough.
- **`judge(blob, map, mail_refs, facts, policy, now_ms)`**: `dehydratable { location,
  evidence, digest }` or `kept { reason, detail }`, the first rule that fails: `tombstoned_other`
  (another tombstone hides it), `mail`, `quarantined`, `no_rendition` (the policy asks for a
  lighter copy and none is there), `no_copy` (no sighting maps, or B2 holds
  nothing there), `size_differs`, `hash_differs`, `unverified` (not to the level required),
  `unlocked` (Object Lock governance or compliance, retained less than `min_lock_days` from now).
- **Tombstone** (write `tombstone`, effect `Delete`): `review` → `tombstone_change` → a
  subject observing each blob's evidence digest; `tombstones(env, change, approval, fresh)`
  writes `content::Tombstone`s of reason `dehydrated` carrying the digest, refusing
  (`content.dehydrate.stale`) if a fresh review no longer matches. The bytes stay.
- **Purge** (write `purge`, effect `Purge`, destructive): `purge_change(tombstones, fresh,
  now)`: a dehydrate's tombstone (`content.dehydrate.not_dehydrated`), open and past its grace
  (`content.tombstone`, `content.not_yet`), on a fresh review whose evidence digest equals the
  tombstone's and with no mail referencing the blob (`content.dehydrate.stale`). Each item is the
  blob's key, always under `blobs/sha256/`, and its B2 location. `purged` closes the tombstones.
  The index row stays.
- **Restore** (write `restore`, effect `Update`): `restore(change, dehydrated, now)` reopens
  tombstones not purged, and names the B2 keys of purged ones, by account and bucket
  (`HydrateKeys`): a `buckets.hydrate` run with those `keys` reads them back.
- **Verify** (effect `Spend`, B2 reads) and **lock** (effect `Update`, sets a retention in B2,
  never shortens one): only a run's writes; `run_subject(space, RunChange)` makes the subject
  `buckets.dehydrate`'s `start` files beside its job.
- `Mark` (`kept`, `verified`, `locked`, `tombstoned`, `purged`, `restored`): the row a run keeps
  of each blob in the index, with its location, evidence and digest.
- Tools, with fixtures: `map`, `judge`, `review`, `tombstones` (read); `verify`, `lock`,
  `tombstone`, `purge`, `restore` (writes).

Codes: `content.dehydrate.map`, `.policy`, `.none`, `.items`, `.stale`, `.not_dehydrated`.
