# pigeon-buckets-read

Reads of a space's bound buckets for a proposer key, under a grant its owner approved: list,
head, a zip's directory, and bytes when named; never the runtime's own keys, mail or private
pages.

Component **`buckets.read`** 0.1.0 (plan.md Q), layer 2 (Part), depending on `kit`,
`content.archive` and `transfer`. The runtime half (the console's routes under
`/_pigeon/console/buckets/`, `pigeon bucket`) is the runtime's.

- **The grant** (`Terms`, the write `grant`, effect `create`): a proposer key, by key id; the
  buckets it may read, by role (`imported`, `content`, `site`) or by name; prefixes (none is
  every key); actions (`list`, `head`, `zip`, and `bytes`, at most 1 MiB a read, only when
  named); `minutes` (a day unless set, at most 7 days); per-day (UTC) `limits`, at most 2,000
  list pages, 20,000 heads, 5,000 zip directories and 1 GiB read. Proposed as any capability
  write and approved with the owner's passkey, so a headless space's approver approves it
  from their own console.
- **Revoking** (`Revoke`, the write `revoke`, effect `update`): it only narrows, so a host
  takes it from the owner's session or any of the space's proposer keys, at once.
- **Never read** (`deny`): the runtime's own keys (`_pigeon/`: the ledger, the console's
  records, staged artifacts), mail (under the bucket's mail prefix) and a site's private pages
  (`_private/`), whatever a grant says; a listing leaves them out. A bucket the Worker does not
  bind is never read: the host reads through its own bindings.
- **Each read** (`check`): refused when denied, then when no grant stands for the key, then
  when no standing grant names the bucket, the action and the prefix. `Usage` counts what a
  grant read today (UTC) against its limits, and each hour's reads by bucket for the record
  (`Hour::words`: "… listed 12 pages, opened 40 zip directories and read 3 MiB from …").
- **A zip's directory** (`zip`): its last 64 KiB give its end record (`tail`), and a ZIP64
  end record when it has one (`end64`); its central directory, at most 8 MiB, is counted
  (`census`): files, directories, encrypted members, symlinks, nested zips, members needing
  ZIP64 fields, the largest member, methods by name (`stored`, `deflate`, `deflate64`,
  `bzip2`, `lzma`, `zstd`, …), the first 1,000 members listed, and the verdict hydrate would
  give it (`verdict::hydrate`). Its constants (`SINGLE_MAX`, `ARCHIVE_SCRATCH`, `MEMBERS_MAX`)
  are hydrate's own, kept in this part since a job is never a dependency; hydrate's tests
  check that the two agree.
