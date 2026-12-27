# pigeon-media

How media is made lighter: which recipe a file gets, its size and pieces, and when the result is
verified.

Component `media`, layer 1 (Core), depending on `content`. It runs no tool: a provider probes
and encodes, and a job drives it.

| Recipe | Makes | For |
|---|---|---|
| `video-h264-1080` | MP4, H.264 up to 1080p and 30 frames a second, AAC | Video |
| `audio-opus` | Opus, 96 kbps stereo | Sound of two channels or more |
| `audio-opus-mono` | Opus, 48 kbps | Sound of one channel |
| `image-webp-2560` | WebP, the long edge at most 2560 | Pictures that do not move |

- **A recipe is data**, with a digest over all of it. `tests/recipes.rs` pins each digest: a
  recipe that changes needs a new version.
- `choose` goes by the streams, not the sniffed type: a voice memo in an MP4 is sound.
- `frame` never enlarges, keeps a video's way up, and halves a high rate (59.94 to 29.97), so
  every frame is one of the source's. The rate is then the usual one it is nearest to, or 30 when
  it varies, as a phone's does.
- `pieces` start on keyframes and are **counted in frames**: at 29.97 no whole second ends on
  one. Joined pieces gave, frame for frame, what one whole encode gave (FFmpeg 6.1, at 25, 29.97
  and 59.94). A piece is about a minute, and its most bytes fit one request from a container.
- `verify`: it decodes to its end, its length is within 500 ms, sound and size are as planned,
  and sampled frames are alike (900 of 1000 at least).
- `worth`: it saves a fifth, or the source is not easy to read.
- Tools, with fixtures: `plan`, `verify`.

## Deferred

- The likeness that counts as verified is a first guess, HDR above all: the pilot settles it.
- Probing and the tools' arguments: `media.ffmpeg` and `media.images`.
