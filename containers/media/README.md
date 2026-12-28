# The media container

The image that holds ffmpeg and libvips for transcoding (`docs/plan.md`). It has the tools and
nothing else: no server, no keys. A Durable Object starts it with no internet and runs each
tool with `exec`.

Build it, on any machine with Docker:

```sh
docker build --platform linux/amd64 -t pigeon-media containers/media
```

`media.transcode` runs its tools in it (`runtime/worker/README.md`, "Transcodes").

## Putting it on Cloudflare

1. The space's Worker runs runtime 0.23.0 or later: an older one refuses the settings below.
2. Push the image from a machine with Docker, Node and your `wrangler` login. It prints the
   digest:

   ```sh
   containers/media/push.sh
   ```

3. In one proposal, select `media.transcode` in the record and give the settings the digest:

   ```toml
   [media]
   image = "sha256:…"
   ```

The plan then says it makes the `Transcoder` Durable Object, which starts that image. Applying it
needs a token with Workers Containers Write beside Workers Scripts Write, minted from the space's parent
key; when that key cannot mint it, the run stops before it changes anything.

- **A run may be cut short** by the upload itself, which restarts the executor. Propose the same
  again: it makes what is missing first.
- **A new image** is a new digest in the settings, and so a new recipe: copies made with the old
  one stay as they are.
- **No way back below 0.23.0** once the class is made: Cloudflare refuses a Worker that no longer
  exports a class its objects belong to. Taking the selection out again is fine.
- An image left over is removed with `wrangler containers images delete`.

## What the trials showed

What a local trial showed (2026-12-27, two CPUs, no network, every Linux
capability dropped):

- **The same input gives the same bytes** for H.264, Opus and WebP, run twice, with
  `+bitexact` flags and a **fixed `-threads`**: x264 with 1, 2 and 4 threads gave three
  different files. The recipe names the thread count and the image's digest.
- **HEIC reads**, and HDR (HLG) video maps to standard colour.
- **A 33 GB video needs no local copy.** With its index at the end, ffmpeg (6.1, outside this
  image) read it over HTTP ranges: 3 requests and 15 MB to probe, and 53 to 79 MB for a 4 s
  piece at the start, middle or end. No standard instance's disk (20 GB at most) holds it.
- **A piece is the unit of resuming.** Pieces cut at fixed times and joined gave the frame
  count of one whole encode. A piece killed part way was run again from its start, and two
  whole runs of it gave the same bytes. The piece length is part of the recipe too.
- It stops at once on `SIGTERM`.

- **An exit is not a stored output.** ffmpeg can end before its `PUT` is answered. The Worker
  must wait for its own record of the put. A put cut short, by killing the tool or the
  container, was never kept as whole.

`trial/` ran it on Cloudflare the same day (a `standard-4`: 4 vCPU, 12 GiB, 20 GB), with a
made 6 GB video in 4K at 60 frames and 40 Mbps:

- **`Range` works through the outbound handler**, past 4 GB offsets, and it streams. With no
  internet, the container reached the Worker and nothing else.
- **The first command ran 5.5 s after the start.** 30 s of video took 20 to 22 s, read, scaled
  to 1080p, encoded and stored.
- **The bytes repeat.** Three runs of one piece, one of them in a new container, were the same.
  The first piece and the WebP also equalled those made on another machine; Opus repeated on
  one machine but differed from the other's, so compare a rendition with its own record, and
  do not expect another machine to make it again bit for bit.
- **Copying with no encoding moved 82 MB in and out in 8 s**, about 10 MB/s. A source far above
  80 Mbps may wait on reading, not on encoding.
- **A dead container is seen in 0.14 s**, leaves no part behind, and its piece runs again. A
  container works on while its Durable Object restarts.

Not shown: a real camera's files (HEVC, HDR, variable frame rate), many containers at once, and
Cloudflare stopping a host by itself. One request body to the handler is at most 100 MiB, so a
piece's output must stay below that.
