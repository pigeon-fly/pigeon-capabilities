# pigeon-media-transcode

Makes a lighter copy of each video, sound and picture the space holds, checks it, and records what
it was made from.

Component `media.transcode`, layer 4 (Job), depending on `media` (recipes, checks), `media.ffmpeg`
and `media.images` (the commands), `content` (file types) and `content.renditions` (records). It
does no I/O: its host does, by the contract below, in the image of `containers/media`.

**It never changes or deletes a source.** It adds renditions and records. All it deletes is a
finished video's own pieces.

- **Job** (`JobSpec`, approved by `start`): `space`, `run`, `image` (the container's digest, in every
  record), `kinds`, `dry_run`, `max_minutes` (to 10080), and optionally `max_files`, `max_bytes`,
  `max_size` and `shards` (to 16, a container each). `split_up` makes the shards' jobs.
- **Walk**: the index by SHA-256, so a run of `max_files` takes a fair sample. Each file that may be
  media is looked at: its first bytes say its type, whatever the index says, and one with a record
  of a recipe in use is passed over.
- **A file**: probe, keep what the tool told (every tag: a rendition has none), make, weigh, check,
  store, record. One that saves too little gets a record and no copy. One that moves (a GIF) or
  that no tool reads is left as it is.
- **A long video** is made in pieces of a minute. Each is stored as it is made, under a key that the
  source, the recipe and the image give, so a run stopped inside a video is continued from there,
  by any later run.
- **What a file needs next follows from what is known of it** (`work.rs`). A lost container takes
  away only what was in it.
- **Failures**: an effect the host cannot do is tried 3 times, a tool that does not go through
  twice, and a file that loses 3 containers is given up on. Each is counted with its reason, and a
  later run tries it again. 25 files in a row end the run: something else is wrong.
- **Time**: nothing new is begun in the last ten minutes (or tenth) of the approved time. A long
  video's joining or checking, once begun, may run past it.
- **Report**: counts, the first 500 files made and not made (by SHA-256, no name), and `after`, where
  a run that continues it starts (`resume`).

Tools: `check`. Writes: `start` (create, spend; `DELEGABLE`), `stop` (update).

## Host contract

One effect at a time, answered once. A host that lost its isolate resumes the snapshot, and the run
asks the same again: every effect may be done twice. `failed` is for what the host could not do.
**`lost`** is for a container that is gone, or was started anew: its files are gone too.

| Effect | What the host does | It answers |
| --- | --- | --- |
| `list_sources` `{after?, limit}` | The index's distinct sources, by SHA-256 ascending, after `after`. | `{"answer": "sources", "sources": [{sha256, size, mime}], "more"}` |
| `look` `{sha256s}` | For each: the blob's first 512 bytes as hex (no `head` if the bucket has none), and every object under `links_prefix`. | `{"answer": "looked", "seen": [{sha256, head?, records: [{key, text}]}]}`, in the order asked |
| `begin` `{image}` | Starts the container of exactly `image`, with no internet, unless it is up. | `done` |
| `fetch` `{sha256, size, to, fresh}` | Copies the blob to `to`. | `done`, `lost` |
| `run` `{files?, commands, limit_ms, fresh}` | Writes `files`, then runs `commands` in order, with no shell, up to the first that does not end with 0. A long one outlasts an alarm, so it is started apart and asked after. | `{"answer": "ran", "results": [{exit?, stdout, stderr}]}`, one for each begun; no `exit` for one stopped at the limit. `lost` |
| `list_work` `{prefix}` | The objects under `prefix`, with the SHA-256 R2 checked them by. | `{"answer": "work", "objects": [{key, size, sha256?}]}` |
| `store` `{path, key, size, sha256, mime}` | Copies the file to `key`, R2 checking it against `sha256` (over 5 GB, in parts, the host hashing). It is done only once R2 has answered. | `done`, `lost` |
| `load` `{key, path, size, fresh}` | Copies the object into the container. | `done`, `lost` |
| `tell` `{key, text}` | Writes the object. | `done` |
| `record` `{key, text, row}` | Writes the object only if there is none, then the index's row. | `done`, `{"answer": "exists"}` |
| `drop` `{prefix}` | Deletes the objects under `prefix`. The host refuses any that is not `renditions/work/<64 hex>/`. | `done` |

- `fresh` means: empty `/tmp/work` first. The host makes the folder.
- The container reads a source at `http://media.internal/<sha256>`: `GET` and `HEAD`, with ranges, and
  only the source in hand. Nothing else answers it.
- `stdout` is kept to its first 1 MiB and `stderr` to its last 16 KiB.
- The host stops the container when the run ends, and by an inactivity limit in any case.

## Tried with the real tools

On 2026-12-27, in the image, with made files (four videos, a sound file, a HEIC, a JPEG, a TIFF, a
GIF and a broken file) and a folder as the bucket. Runs whose container was killed inside a piece of
a long video ended with the same bytes as one left alone.

## Deferred

- Deployment: `pigeon` does not yet put the container, its image and the `Transcoder` class on
  Cloudflare. The runtime that runs the job is there (`runtime/worker/README.md`, "Transcodes").
- Pictures are made one at a time. At about 3 s each, a hundred thousand want several shards.
- A file no tool reads has no record, so each run tries it again.
- The pieces of a video that never finishes stay under `renditions/work/`: a lifecycle rule on that
  prefix is to delete them after 30 days.
