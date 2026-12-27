# pigeon-content-renditions

Ties a source blob to its lighter rendition, both ways: record, addresses, and when a source is
replaced.

Component `content.renditions`, layer 2 (Part), depending on `content`.

- **Bytes** at `renditions/sha256/<2>/<2>/<sha256>`. A dehydrate deletes only under
  `blobs/sha256/`, so it cannot name one.
- **Records** at `renditions/links/<2>/<source sha256>/<recipe>.v<version>.json`: the source, the
  recipe with its digest, the container image's digest, and the outcome. The outcome is
  `rendered` (the output, and what checking it found) or `passthrough` (it saved too little, so
  the source stays). Canonical JSON in whole numbers, checked whenever it is made or read.
- **Both ways.** The records are the truth. An index's `Row`s are rebuilt from them, with no path
  and no name, and looked up by source or by output.
- `next`: the first record stands, whichever image made it, so a run repeated makes nothing
  again. A recipe changed without a new version is refused (`content.renditions.recipe`).
- `replaced`: the record is the source's own, and the bucket holds that very rendition, by size
  and SHA-256. It says nothing of the original's backup, which a dehydrate proves apart.
- Tools, with fixtures: `record`, `next`, `replaced`.

## Deferred

- The index's table, and writing records: with `media.transcode`.
- `content.dehydrate` keeping a source that is not `replaced`: with the archive phase.
