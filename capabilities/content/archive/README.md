# pigeon-content-archive

Archives opened safely: limits, flags, member paths, document containers and each file's fate.

Component `content.archive`, layer 2 (Part), depending on `content`. The host reads the zip;
this crate decides, before a byte is inflated, what to open, what to keep whole and why.
Ported from the platform's `ingest/archive.rs` and the archive parts of `ingest/engine.rs`
(decision 13.2).

- `Limits` (depth 3, 100,000 entries, 8 GiB a member, ratio 200 over a 1 MiB floor, 32 GiB in
  all) and `Limits::for_archive(compressed, capacity)`: the total may reach four times the
  archive's own size (`EXPANSION_FACTOR`).
- `Budget`: shared by an archive and those nested in it; `take_entry`, `admit(&Entry)`
  (`encrypted`, `symlink`, `member_too_large`, `bomb_suspect`).
- `Flag`: why a file or member was treated specially; `reopens()`, `breaks()`,
  `parse_list()` for an index column.
- `safe_path(raw) -> (path, unsafe)`, `escape_name`: member names never become host paths.
- `classify(name, names, first_mimetype) -> Option<Classified>`: Office, OpenDocument,
  iWork, Java, Android, iOS, wheel and browser packages, by content first.
- `plan(own, raws, capacity, &mut Budget, hides, keep_archives) -> Walk`: each member read or
  skipped, and the zip's own flags (`over_scratch`, `duplicate_names`, `too_many_entries`,
  `bomb_suspect`); `Walk::complete()`.
- `fate`, `zip_fate`, `holds`: whether a decided file is opened, kept whole, or waits on its
  members.
- Tools, with fixtures: `safe_path`, `classify`, `walk`, `fate`.

## Left to the host

Reading the zip's central directory (names, sizes, the encrypted and symlink bits, whether a
repeated name hides an entry) and inflating a member while counting bytes against the budget
(`crc_mismatch` when it cannot).
