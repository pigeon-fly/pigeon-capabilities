# pigeon-media-images

The libvips commands that read and shrink pictures, and what their answers say.

Component `media.images`, layer 2 (Provider), depending on `media` and `content`. It runs nothing: a
host does, in the image of `containers/media`, on a file it has put there.

- `header_command` and `read`: size, turn, depth, and whether it has several frames. A HEIC's
  other images (a burst, a depth map) do not count as frames. The host keeps the whole answer.
- `shrink_command`: WebP by `media`'s recipe, upright, sRGB, never enlarged, no tags.
- `reference_command`: the same picture without loss, for `media.ffmpeg` to compare with.
- Tools, with fixtures: `read`, `commands`.

Run in the image on 2026-12-27 for a HEIC, a JPEG, a PNG and a TIFF: each verified, at a likeness
of 996 or more.

## Deferred

- Camera raw (CR3 and the like): this build of libvips does not open it, so it stays as it is.
- HDR pictures and gain maps are read as standard colour.
