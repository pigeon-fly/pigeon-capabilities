# pigeon-site

The one site template: pages from blocks, collections, permalinks, feeds and the sitemap, with private pages kept out.

Component `site`, layer 3 (Template). Depends on `web`, `web.blocks` and `web.routes`.

## A site

`.pigeon/site.toml` (parsed by `web`):

```toml
template = "site@1"
title = "Example"
nav = [{ label = "Blog", href = "/blog/posts/" }]

[collections.posts]
path = "content/blog/posts"
permalink = "/blog/posts/:slug/"
feed = true
tag_pages = true                               # a page per tag its entries use, at:
tag_permalink = "/blog/tags/:tag/"             # literal segments and :tag once
meta = ["tags", "place", "name"]               # a row at the end of each entry, in this order
meta_tracks = { place = "places", name = "names" }   # the timeline tracks place and name read

[collections.pages]
path = "content/blog/pages"
permalink = "/blog/pages/:slug/"
dated = false

[theme]
font_family = "Inter, system-ui, sans-serif"   # or font = "sans" | "serif" | "mono"

width = "1072px"                               # the page's widest; default 64rem
text_size = "13px"                             # the body text; default the browser's
line_height = "1.5"                            # default 1.55
radius = "6px"                                 # cards and frames; default 10px
radius_small = "3px"                           # buttons and tags; default radius
density = "compact"                            # sections 64px apart, 11px labels, 24px headings,
                                               # 32px buttons; default "comfortable"
external_arrow = true                          # links that leave the site end in ↗; default false
backdrop = "dots"                              # dots behind the page; default "none"
backdrop_end = "posts"                         # only pages with a posts block, down to it
article = "centred"                            # posts in the middle; default "left"
site_name = "link"                             # the name a link off the home page; default "plain"

[theme.light]                                  # any of web's TOKENS, as #rgb or #rrggbb
accent = "#b03a6a"
bg = "#ffffff"

[theme.dark]
accent = "#e07fa8"
bg = "#141418"

[icons]                                        # files under static/
favicon = "/favicon-32.png"
touch = "/apple-touch-icon.png"

[[mark_links]]                                 # a picture before every link to href
href = "https://brand.example.test"
image = "/marks/brand.webp"                    # a file under static/

[footer]
text = "© Person A"
links = [{ label = "Source", href = "https://example.test/source" }]
powered_by = { label = "Powered by Brand", href = "https://brand.example.test" }
layout = "split"                               # two columns; default "stacked"
powered_text = "Powered by"                    # before powered_by's link, in the split layout
credit = "Icons by [Example](https://icons.example.test)"   # inline Markdown, links only
```

The theme's `bg` is also the browser's colour around the page (`theme-color`, light and
dark). Each look option is checked strictly (a length, a number) and only what is set is
written; an unset one keeps today's look. `header = false` (top level) drops the header bar and
keeps the skip link, for a page whose hero names the site. `[footer] style = "swap"` draws the
footer as one line whose wording swaps for its `alternate` when pressed, without script.

Links, without script: `[theme] external_arrow = true` ends every link that leaves the site
(an `http(s)` URL) in the header's nav, the footer and Markdown (a hero's `lede`, `prose`,
entries) with a `↗` that is not underlined and words for screen readers; feeds keep their
links plain. Each `[[mark_links]]` entry draws its `image` (a file under `static/`, else
`site.source`; its `href` is checked as a nav link's) in a small rounded tile, cropped as the
hero's mark, before the text of every link whose address is exactly its `href`. `[footer]
powered_by` is a link after the footer's line (with its mark and arrow like any other);
`credit` is a line of Markdown of which only links are kept, small and to the right. Both work
with either footer style; the feeds' links are as they were. `[footer] layout = "split"` draws
the footer in two columns: at the left the feeds and then the line (`text`, plain: no
`alternate`, no swap); at the right `powered_text` and the `powered_by` link on one line, the
links, then the credit. Under 640px it is one column, left-aligned.

`[theme] article = "centred"` sets each entry's article (`<article class="block article
centred">`) in the middle of the page, as wide as the text's measure; the header and footer
stay full width. `[theme] site_name = "link"` draws the header's site name as a link (the
accent colour, underlined) on every page but the home page (the 404 too); on the home page it
is marked `aria-current="page"` and drawn as before.

`[theme] backdrop = "dots"` draws a full-width field of dots behind the page from its very top
(the hero's own `style = "dots"` is apart). With `backdrop_end` set to a block type (`posts`),
only pages holding such a block get it, and it stops just above the first one: that block and
everything after it (wrapped in `<div class="backdrop-end">`), the footer too, sit on the plain
background under a 1px line. Without
`backdrop_end` every page (the 404 too) is on the dots whole. `backdrop_end` must name a block
type and needs a `backdrop`.

- **Pages** are TOML files of blocks: `content/index.toml` is `/`, `content/abc.toml` and
  `content/abc/index.toml` are `/abc/`. A file a block reads as its `source` (a prose block's
  Markdown, a timeline file) is not a page. A timeline file's `[flags]` must each name a file
  under `static/` (`site.source`); a timeline block with `style = "chart"` draws the file as a
  chart (`web.blocks`' README) with no script.
- **Entries** are `content/<folder>/<slug>.md` or `YYYY-MM-DD-<slug>.md` (the prefix must be the
  `date`), with TOML front matter (`title`, `description`, `date`, `updated`, `tags`,
  `aliases`, `image`, `draft`). Drafts are not built. A collection with a literal prefix
  (`/blog/posts/`) gets a list there unless a page takes the path.
- **Tag pages**: a collection with `tag_pages = true` gets a page per tag its entries use, at
  `tag_permalink` with `:tag` the tag as written (`tag_permalink` is required with
  `tag_pages` and refused without it, `web.permalink`; a tag that is not a slug is refused,
  `site.entry`). Each lists the tag's entries; it is in the sitemap and `search.json`, has no
  feed, and clashes like any page (`site.clash`). It is private when its path is (then listing
  private entries too); a public tag page is made only for a tag a public entry uses, and a
  public page's menu names only public tag pages.
- **The meta row**: a collection's `meta` lists what a row after each entry's text shows, in
  order: `tags` (`Category`: each tag named as the tag menu names it, linked to its tag page
  when it has one; the row then holds the tags in place of the plain list), `place` and `name`
  (the span of the timeline track `meta_tracks` names for each that covers the entry's date,
  by the chart's rules: months, `to` the month the next began, no `to` now; in a `groups` track
  a group's span before the group). A place shows its flag from `[flags]`; a redacted name
  shows the timeline's bar, never the hidden text. An item with nothing is left out, and with
  none there is no row. The timeline is the file of the first `timeline` block (pages in file
  order) with `collection` set to the collection. Unset (the default): no row, the tags as
  before. An unknown item, or `place` or `name` without its track id, is refused
  (`web.parse`); no such timeline block, or a track it lacks or that is not of kind `spans` or
  `groups`, too (`site.source`); each names the collection.
- **The list's look**: the generated list page and the tag pages draw their `posts` block like
  the first `posts` block for that collection on the page at the list's path (when a page takes
  it), else on the home page, when that block sets `group`, `date_format` or `filter` (its
  `summaries` then too); otherwise they keep today's list. A `posts` block with
  `filter = "tags"` needs `tag_pages = true` on its collection and a list page (`site.page`).
  On a tag page the block's title is the collection's with a filter, else the tag's name.
- **Generated**: `assets/site.css`; each page's own rules (the hero's typing and its walks' colour, a timeline chart's positions, redaction bars' widths) beside it as
  `page.<digest>.css`, private with a private page; the blocks' scripts when a page uses them
  (only the timeline has one, and none with `scripts = false`), Atom
  `<prefix>feed.xml` and RSS `<prefix>rss.xml` per collection with `feed = true`,
  `sitemap.xml`, `robots.txt`, `404.html`, `search.json`, and a `noindex` page at each alias
  that links on. A static file at a generated path is refused (`site.clash`).

## Seeds

`Options.commit`, the commit being built, seeds what a page draws at random: a page's seed is
sha256 over its file, a zero byte and the commit (`seed`). The same content at the same commit
renders the same bytes; the host passes its commit.

## Private pages

`build`'s options are what `web.routes`' `site_paths` answers: the canonical base URL and the
site's private paths (from the space's `[[access]]`, never from the repository). A page or
entry under a private path:

- is written to `Output.private` (the host stores it under `_private/` and serves it after the
  passkey check), `Cache-Control: private, no-store`, `noindex`, with no canonical link;
- is never named in a public file: public pages list only public entries, and the feeds, the
  sitemap, `search.json` and `robots.txt` hold only public pages (`robots.txt` names no
  private path, not even to disallow it);
- may list private entries itself (a private page is given every entry).

A public page that links into a private path keeps the link, with a `site.private_link`
warning. `tests/site.rs` checks that no public file holds a private post's title, slug or
text, nor the private page's.

A site mounted below the root (`https://example.test/notes`) has its root links written under
the mount.

## Variants

`public` is the site above. `console` (`variant = "console"`) is the console page of every
capability the space runs (`src/console.rs`), built from each one's `console.toml` and
declaration, given as `options.console.catalogue`. Without one, `build` refuses with
`site.console`; a schema its capability cannot answer is refused with `console.*` or
`web.console.*` (`web.console::reads::check_catalogue`).

The build writes `index.html` (the switcher's and the approvals' places, then each area in
`kit::console::AREAS`' order with its panels: a place per data block, the proposal command, the
secret slots), `ceremony/index.html` (served by the platform at `/_pigeon/ceremony/` for a
headless space), `assets/console.css`, `assets/console.js` and `console.json` (the catalogue,
the read list, the script's integrity and the CSP).

`assets/console.js` is the console's **one** runtime script; capabilities ship none. It talks
only to its own origin: `api/spaces`, `api/read`, `api/approvals`, and
`api/write/<secret|answer|revoke>/<begin|finish>` (on the ceremony page `api/page` and
`api/finish`). The host draws every block (`web.console::reads::render`) and every card
(`web.blocks::forms`); the script places that HTML and runs the passkey ceremony. A secret's
value goes only to `finish`; `begin` binds its SHA-256. The console is read-only but for those
three writes.

Pages carry no inline script or style; the script is pinned by its integrity, and the host
sends `console::CSP` with every console response. Where it is served, which spaces it shows and
what it may read and write are `web.console`'s.

## Convert

`convert` turns an old template's repository into `site@1`'s, keeping its URLs, and notes what
it leaves out (`site.dropped`). The files an old template served itself (branding's and fly's
icons and mark) cannot be written by `convert`: a `site.static` note names those missing from
`static/`, and the site does not build until they are there. `cargo run -p pigeon-site --example
convert -- <repo> <out>` converts a repository on disk.

| Old | Becomes |
| --- | --- |
| `blog@1` | collections `posts` (`/posts/:slug/`, feeds) and `pages` (`/pages/:slug/`); home: a hero (avatar, intro) and the posts. Front matter: `taxonomies.tags` as `tags`, `extra.og_image` as `image`, aliases as site paths |
| `blog@2` | the same collections; home: the hero (picture, headline, typed words, bio, links) and a timeline of the posts, with `content/timeline.toml`'s tracks |
| `landing@1` | the hero (pill, lede and fine print, actions); sections as steps, tiles (status rows), prose and links; `content/pages/*.md` at `/:slug/`; the console button in the nav |
| `branding@1`, `fly@1` | the whole page, in the old order and layout, with nothing dropped. `.pigeon/site.toml`: the old look (every colour token light and dark, Inter and JetBrains Mono stacks, `width = "1072px"`, `text_size = "13px"`, `line_height = "1.5"`, `radius` 6px and `radius_small` 3px, `density = "compact"`), `header = false`, `scripts = false`, `[icons]` (`/favicon-32.png`, `/apple-touch-icon.png`) and the footer (`style = "swap"`). `content/index.toml`: the hero (`walks`: `both` for branding, `wandering` in the accent for fly) with the mark `/mark/head.webp`, wordmark and accent, lines, typed words shuffled with the last kept last, intro, status and contact; `familiar` as `quotes`; `outcomes` as `columns` (`wide-right`) of `steps` (`style = "list"`) and `events` (its timeline), or the list alone; `before` as a `checklist`; `steps` as `connected` steps with their `number`, `wide` and `visual`; `features` as tiles with their pictures (the vault's with the mark); `story` beside `closing` (with its contact and note) as `columns` (`halves`), or whichever there is |
| `timeline@1` | a hero (title, intro) and a timeline block reading `content/timeline.toml`, unchanged |

## Deferred

- Tag pages (`/tags/<tag>/`): tags show on entries and in feeds and search only.
- The blog's `math`, `banner`, `changelog` and `icons`, and the landing's sample panel: noted
  by `convert`, not carried.
- `blog@1`'s feed moves from `/posts/posts_feed.xml` to `/posts/feed.xml`; a per-path redirect
  for the old address waits for redirects inside a site.
- The commit in the footer and the web manifest.
