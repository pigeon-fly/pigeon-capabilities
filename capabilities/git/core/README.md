# pigeon-git

Git objects, packs, bundles and tarballs, read and written without a git binary.

Component `git`, layer 1 (Core).

- `object`: blobs, trees of files and commits, their ids, and an undeltified v2 pack of them.
- `pack`: a pack's objects with deltas resolved (thin packs against what the receiver has),
  commits and parents, `walk` (does one commit descend from another), reading a path or a
  directory at a commit, with limits.
- `bundle`: `git bundle` v2/v3 parsed far enough to push one: prerequisites, refs, the pack
  (checksum checked), its one tip.
- `tarball`: a `.tar.gz` repository archive into its files.
- `protocol`: smart HTTP, protocol v1, as a landing needs it (plan.md A5): pkt-lines, a ref
  advertisement, an upload-pack request for one tip with another as had (never a thin pack),
  the side band taken apart into the pack (over `PACK_MAX`, 64 MiB, refused), a receive-pack
  request moving one ref from its old value, the report-status read, and `forward` (does the
  tip descend from the had commit, by the pack's commits).

Tools: `bundle_inspect`, `object_id`, `walk` (all reads). Problems: `git.malformed`,
`git.too_large`, `git.ambiguous_tip`, `git.missing`.

The bundles in `fixtures/bundles` were made with `git bundle create` from a two-commit
repository authored as `Person B <user@example.test>`.

The exchanges in `fixtures/protocol` were captured from local git's `git http-backend` by
`fixtures/protocol/capture.sh` (Person B's commits at fixed times; `ids.txt` names them).
