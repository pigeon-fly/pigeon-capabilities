# pigeon-web

The web's shared model: `.pigeon/site.toml` and its collections, Markdown, safe links,
escaping, front matter, dates, the document shell and theme tokens, and a built site as data
(`Output`), with its digest.

Component `web`, layer 1 (Core).

- `config`: `SiteConfig` (`template = "site@1"`, `variant`, `title`, `theme` (`accent`,
  `font` or `font_family`, `mono_family`, `[theme.light]` and `[theme.dark]` of `TOKENS` (among them `doubt_1` to `doubt_3`, the hero's wandering walks' muted colours), and
  the look: `width`, `text_size`, `radius`, `radius_small` (lengths in `px`, `rem` or `em`),
  `line_height` (1 to 3) and `density` (`comfortable` or `compact`), `external_arrow`,
  `backdrop` (`none` or `dots`) and `backdrop_end` (a block type; needs a backdrop), `article`
  (`left` or `centred`), `site_name` (`plain` or `link`) and `site_mark` (a site path: a
  picture in a tile before the site's name)), `icons`,
  `nav`, `header` (default `true`), `footer` (with `style`: `details` or `swap`, `layout`:
  `stacked` or `split`, `credit` (Markdown, links only), `powered_by` (a link) and
  `powered_text` (the words before it, in the split layout); in the split layout `start` and
  `end` (each column's items, in order, of `FOOTER_ITEMS`: `powered`, `line`, `feeds`,
  `links`, `credit`) and `separator` (each column one line, joined by it); `credit_short`
  (the credit's first words, pressed to show the rest)), `mark_links` (`[[mark_links]]` of `href`
  and `image`, a site path), `scripts`, `analytics` (`Analytics`: `cloudflare = { token }`,
  `Cloudflare`, the token 16 to 64 letters and digits (`is_beacon_token`), `tag()` the
  beacon's escaped `<script>`; no service, a bad token, or on the console variant is
  `web.analytics`; `SiteConfig::outside_origins()` is an `OutsideOrigins` (`script`,
  `connect`) a host's csp must allow: `CLOUDFLARE_SCRIPT_ORIGIN` and
  `CLOUDFLARE_CONNECT_ORIGIN` with the beacon, both empty without), `[collections.*]` (with `tag_pages` and
  `tag_permalink`, and `meta`, of `tags`, `place` and `name`, with `meta_tracks`
  (`MetaTracks`: `place` and `name`, each a timeline track's id), `meta_layout` (`MetaLayout`:
  `row`, the default, or `stacked`), `meta_labels` (`MetaLabels`: `tags`, `place`, `name`;
  `of(item)` the label, `Category`, `Place` or `Name` when unset) and `meta_pages`
  (`MetaPages`: `place` and `name`, each a `SlugPermalink`; `path(item, slug)` a value's page,
  such as `/places/example-city/`), `tag_access` (each tag's `Access`, `public` or `private`;
  a key that is not a slug is `web.parse`) and `public_view` (`PublicView`: `omit`, the
  default, or `redact`: how a public entry's meta row shows a private timeline value)),
  `parse_site`, `Permalink` (`/blog/posts/:slug/`),
  `TagPermalink` (`/blog/tags/:tag/`), `SlugPermalink` (`/places/:slug/`).
- `markdown`: `render(text, path)` (raw HTML shown as text, unsafe links dropped),
  `render_with(text, path, &LinkStyle)` (the same, a mark link's tile before a link's text and
  `↗` after one that leaves the site), `render_links` (one line, only links kept: a footer's
  credit), `unsafe_links`, `slugify`, `plain`. Fences a template renders itself (a chart, a
  gallery): the `Fences` trait answers a `Fence` (`lang`, `info`, `body`, `index` among the
  answered fences, opening `line`, `Target`: `Page`, `Feed` or `Text`) with a `FenceOutput`
  (`html`, `css`, `text`, `problems` at body lines) or `None` (code, as before);
  `render_with_fences`, `render_feed_with_fences` (a `Fenced`: `html`, `css`, `problems` at
  lines of the text, `problems_in(file, body_line)` at the file's; a problem in a file the
  fence reads, such as a chart's CSV, keeps its own path and line) and `plain_with_fences`.
  `NoFences` renders as `render_with`, `render` and `plain`, byte for byte.
- `html`: `esc`, `esc_xml`, `href`, `safe_link`, `anchor`; `LinkStyle` (`external_arrow`,
  `marks`), `styled_anchor`, `mark_tile`, `LEAVES_SITE` (the `↗` and its screen-reader words).
- `front`: `+++` TOML front matter (`draft`: not built; `unlisted`: built and public, but in no
  list; either set to anything but `true` or `false`, or both set, is `web.front_matter`;
  `access`: `public` or `private` (`Access`), unset public; another value, or `access` with
  `draft`, is `web.front_matter`; with `unlisted`, private wins);
  `date`: `Date` (`long()`: `2 January 2025`, `short()`:
  `2025 Jan 2`).
- `model`: `Repo` in (with `images`: what the host read from the pictures under `static/`),
  `Entry` (`listed()`: false for an `unlisted` entry, the one test every list applies),
  `File`, `Output` out (public and private files apart; `PRIVATE_PREFIX`; `private_statics`,
  the static files only private pages name, stored under the prefix too).
- `image`: `facts(bytes) -> Option<ImageFacts>` (`width`, `height`, `gps`) from the first
  bytes (`HEAD`, 64 KiB) of a JPEG, PNG or WebP; `is_picture(path)`.
- `shell`: `document(head, body)` (icons and theme colours in the head; `noindex` is
  `noindex, nofollow`, or `noindex` alone with `follow`), `theme_css`,
  `theme_colours`, `BASE_CSS`.
- `publish`: a built site as a bucket holds it: `lay_out(output, statics, static_cache)`
  (the `Manifest` of every object by key and SHA-256, and their bytes), `Manifest::check`
  (no key under the host's `_pigeon/`, none escaping), `diff` (what a publish puts and
  deletes; `diff_to` for a bucket), `put_order` (pages after what they name, the home page
  last), `landed` (the manifest kept while a publish is under way, so a stopped run resumes
  by diff) with its progress `Landed` at `landed_key`, `static_content_type`. Moved from the
  two hosts (H1). `audiences(manifest)` gives each site path's `Audience` (`public` when its
  key is there, a private copy under `_private/` or not; `private` when only that is), and
  `audience_changes(old, new)` the paths a publish moves (`AudienceChanges`: `made_public`,
  `made_private`, `new_public`, `removed`; a new private path is in none), for the CLI and the
  console to show before a publish.
- `serve`: the inverse, a served path as the object it reads: `object(rel)` (a page at its
  file, anything else at its path; a path that may be a directory, with its redirect; nothing
  private, reserved or outside the site), `decode`, `content_type` (the fallback),
  `NOT_FOUND_PAGE`. Moved from the two hosts (H1).

## Deferred

- Non-ASCII letters are dropped from slugs, not transliterated.
