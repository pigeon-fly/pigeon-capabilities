# pigeon-media-ffmpeg

The FFmpeg commands that probe, encode, join and check media, and what their answers say.

Component `media.ffmpeg`, layer 2 (Provider), depending on `media` and `content`. It runs nothing: a
host does, in the image of `containers/media`.

- **Commands are argument lists**, never a shell's text. They name only absolute paths and
  `http://` addresses, and a source may lead to no other protocol.
- **A source is read where it is**; what is made is a file in the container, and the host stores
  it from there. ffmpeg ends before a `PUT` of its own is answered.
- **A video**: its pieces (no sound), its sound whole, then a join that encodes nothing. HDR is
  mapped to standard colour, and the picture is upright with square pixels.
- **Checks**: a whole decode that must say nothing, and the likeness of 30 frames of each piece to
  the source's, brought to the same size, rate and colour.
- `read`: a cover picture is not a picture, and pixels that are not square count by the width
  they show. The host keeps ffprobe's whole answer: a rendition carries no tag.
- Tools, with fixtures: `read`, `commands`.

Run in the image on 2026-12-27, end to end: a turned HDR HEVC video at 59.94, one with a varying
rate, one with wide pixels, and a memo with a cover. Each verified, at a likeness of 993 or more. A
file cut short and one with a broken middle were both refused.

## Deferred

- Interlaced video is not deinterlaced.
- Only the first sound track is kept.
- Dolby Vision without an HLG or PQ layer is read as standard colour.
