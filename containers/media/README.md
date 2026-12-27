# The media container

The image that holds ffmpeg and libvips for transcoding (`docs/plan.md`). It has the tools and
nothing else: no server, no keys. A Durable Object starts it with no internet and runs each
tool with `exec`.

Build it, on any machine with Docker:

```sh
docker build --platform linux/amd64 -t pigeon-media containers/media
```

Not deployed yet. What a local trial showed (2026-12-27, two CPUs, no network, every Linux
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

Not shown yet, and only a deployed container can: that Cloudflare's outbound handler passes
`Range` and streams bodies (its documentation does not say), its speed, and what a stopped host
looks like to the Durable Object. One request body to the handler is at most 100 MiB, so a
piece's output must stay below that. `trial/` is the Worker that finds out.
