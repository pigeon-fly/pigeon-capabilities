# pigeon-web

The web's shared model: `.pigeon/site.toml` and its collections, Markdown, safe links,
escaping, front matter, dates, the document shell and theme tokens, and a built site as data
(`Output`), with its digest.

Component `web`, layer 1 (Core).

- `config`: `SiteConfig` (`template = "site@1"`, `variant`, `title`, `theme` (`accent`,
  `font` or `font_family`, `mono_family`, `[theme.light]` and `[theme.dark]` of `TOKENS` (among them `doubt_1` to `doubt_3`, the hero's wandering walks' muted colours), and
  the look: `width`, `text_size`, `radius`, `radius_small` (lengths in `px`, `rem` or `em`),
  `line_height` (1 to 3) and `density` (`comfortable` or `compact`)), `icons`, `nav`, `header`
  (default `true`), `footer` (with `style`: `details` or `swap`), `scripts`, `[collections.*]`), `parse_site`, `Permalink` (`/blog/posts/:slug/`).
- `markdown`: `render(text, path)` (raw HTML shown as text, unsafe links dropped),
  `unsafe_links`, `slugify`, `plain`.
- `html`: `esc`, `esc_xml`, `href`, `safe_link`, `anchor`.
- `front`: `+++` TOML front matter; `date`: `Date`.
- `model`: `Repo` in, `Entry`, `File`, `Output` out (public and private files apart;
  `PRIVATE_PREFIX`).
- `shell`: `document(head, body)` (icons and theme colours in the head), `theme_css`,
  `theme_colours`, `BASE_CSS`.

Ported from the platform's `blog` (`markdown.rs`, `content.rs`, `site.rs`, `Date`), and
`landing`'s and `timeline`'s `safe_link`.

## Deferred

- Non-ASCII letters are dropped from slugs, not transliterated (as `blog@1` documents).
