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
meta_layout = "stacked"                        # label then value, one row each; default "row"
meta_labels = { place = "Published from", name = "Published as" }   # default Category, Place, Name
meta_pages = { place = "/places/:slug/", name = "/names/:slug/" }   # a page per place and name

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
site_mark = "/marks/site.png"                  # a picture before the name; a file under static/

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
credit_short = "Icons"                         # the credit's first words, pressed to show the rest
start = ["line", "feeds"]                      # split: the left column's items, in order
end = ["powered", "credit"]                    # split: the right column's (powered, line,
                                               # feeds, links, credit)
separator = "•"                                # split: each column one line, joined by it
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
the footer in two columns: at the left the feeds and then the line (`text`; its `alternate`
only with `style = "swap"`); at the right `powered_text` and the `powered_by` link on one line, the
links, then the credit. Under 640px it is one column, left-aligned.

The split footer's columns can be chosen: `start` and `end` list what each holds, in order, of
`powered`, `line`, `feeds`, `links` and `credit`; an unset one keeps its default above. An item
goes in one column, once; a chosen column may not name what the site does not set (`credit`
without a credit, `feeds` without a collection with `feed = true`); each is refused
(`web.parse`), as are these keys outside the split layout. With `separator` (such as `•`) each
column is one line, its items joined by it, all at one text size. The split footer takes
`style = "swap"` too: its line's `alternate` swaps in when pressed. `credit_short` (either
layout) draws the credit's first words as a label that shows the rest of the credit when
pressed (`credit` must begin with them, plain). Both swaps are a hidden checkbox and its label,
no script, each with its own id. `[theme] site_mark` draws a picture (a file under `static/`,
else `site.source`) in a 30px rounded tile, cropped to fill and ringed as a mark link's tile,
before the site's name in the header on every page; for the eye only (`alt=""`). These styles
are added to `assets/site.css` only when a site uses them: a site that sets none of these keys
builds as before, byte for byte.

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
  chart (`web.blocks`' README) with no script. A span or group may set `slug` (its value's
  slug; without one, its label's, as a tag's; a redacted one has none), checked as
  `web.blocks`' README says (`web.blocks.timeline`).
- **Entries** are `content/<folder>/<slug>.md` or `YYYY-MM-DD-<slug>.md` (the prefix must be the
  `date`), with TOML front matter (`title`, `description`, `date`, `updated`, `tags`,
  `aliases`, `image`, `draft`, `unlisted`, `access`). Drafts are not built. A collection with a literal
  prefix (`/blog/posts/`) gets a list there unless a page takes the path.
- **Unlisted entries** (`unlisted = true`, not with `draft`: `web.front_matter`) are built at
  their permalink with `<meta name="robots" content="noindex">` and their canonical link, and
  their page draws its meta row as usual. No list names them: not the collection's list, a
  `posts` block or its year groups, tag pages (a tag only unlisted entries use has no page), a
  timeline's posts, the feeds, the sitemap or `search.json` (`Entry::listed`). Unlisted is not
  private: the page is public and anyone with its link can read it and pass it on, so other
  pages may link to it with no warning. For a page only you may read, use `access = "private"`
  (below). Both may be set: private wins.
  Taking the key off lists the entry everywhere at the same address.
- **Charts and galleries**: an entry's Markdown, and a `prose` block's (a column's too, inline
  or read from its `source`), may hold ```` ```chart ```` and ```` ```gallery ```` fences, whose
  bodies are TOML. Any other fenced block is code.

  ````markdown
  ```chart
  title = "Visits per week"           # required, with kind, x and y
  kind = "line"                       # or "dots"
  x = "week"                          # the column the rows are named by
  y = "visits"                        # the column of values
  format = "count"                    # or "signed", "percent"
  unit = "visits"
  headline = { delta = ["W1", "W8"], note = "since the new page" }   # or { label, value }
  markers = [{ at = "W4", label = "New page" }]
  zones = [10, 20]                    # up to four ascending thresholds
  peak = true                         # label the highest point
  range = [0, 40]                     # the y axis; unset, from the rows
  ticks = ["W1", "W4", "W8"]
  caption = "Made-up numbers"
  source = "charts/visits.csv"        # a CSV under content/; or data = """<csv>"""
  ```

  ```gallery
  layout = "feature"                  # the only layout, and the default
  caption = "A day at the pier."

  [[photo]]
  src = "/photos/a.jpg"               # a file under static/
  alt = "A gull on a post"            # required
  focus = "50% 30%"                   # where the crop centres; default the middle

  [[photo]]
  src = "/photos/b.jpg"
  alt = "The pier at dusk"
  size = 2                            # a stacked photo's share of the column (3 or 4 photos)
  ```
  ````

  `web.charts`' README and `web.blocks`' (`gallery`) say what each key draws. A page draws each
  as a figure with no script and no `style` attribute; the rules that place its points or crop
  its photos join the page's own `page.<digest>.css`. Charts are numbered from 0 and galleries
  from 1 on each page (`ch0-…`, `gf1-…`), across its prose blocks. A feed carries a chart as a
  table of its values and its caption, and a gallery as its photos and caption; a summary and
  `search.json` take a chart's title and caption and a gallery's caption, never the TOML. A CSV
  a chart reads is not a page. A gallery photo's size, when the host read the picture's header
  (`Repo::images`), is its `width` and `height`; a photo whose EXIF holds a GPS location is
  refused (`web.blocks.gallery`). A fence's problems (`web.charts.*`, `web.blocks.gallery`,
  `web.blocks.missing`) are at the post's lines; a prose block's at its `source` file's lines,
  or, written in the page file, at that file with the Markdown's line as `line`; a CSV's at the
  CSV's own line.
- **Tag pages**: a collection with `tag_pages = true` gets a page per tag its entries use, at
  `tag_permalink` with `:tag` the tag as written (`tag_permalink` is required with
  `tag_pages` and refused without it, `web.permalink`; a tag that is not a slug is refused,
  `site.entry`). Each lists the tag's entries; it is in the sitemap and `search.json`, has no
  feed, and clashes like any page (`site.clash`). A public tag page is made only for a tag a
  public entry uses at a public path, and lists only public entries; a public page's menu
  names only public tag pages. Every tag also has its page in the private view (below),
  listing every entry; a private tag's page is only there.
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
  - `meta_layout`: `row` (the default: one line, the items separated by `·`, one a line on a
    phone) or `stacked` (two columns, label then value, one row per item; under 520px each
    label above its value). Its styles join `site.css` only when a collection uses them.
  - `meta_labels`: each item's label (`tags`, `place`, `name`), for items `meta` lists; the
    others keep `Category`, `Place` and `Name`. A label for an item `meta` doesn't list, or an
    empty one, is refused (`web.parse`).
  - `meta_pages`: the page pattern of each `place` and `name` value, literal segments and
    `:slug` once, such as `/places/:slug/`; the value then links to its page, its flag and its
    redaction bar inside the link. Not for `tags` (that is `tag_permalink`), nor for an item
    `meta` doesn't list (`web.parse`); a pattern without `:slug` or not a site path is refused
    (`web.permalink`).
- **Place and name pages**: with `meta_pages`, each value with a slug that a listed entry
  shows (`timeline::value_on`, as the meta block shows it: in a `groups` track the most
  specific, so an entry sits on exactly one name page) gets one page at the pattern, one per
  slug, not per stint: spans that share a label share a page. It lists those entries newest
  first, as a tag page does (the list's look, without the tag menu), under the heading
  "`{label} {value}`" from `meta_labels` (Place Example City, Published from Example City), a
  place with its flag, a redacted value as its bar with "redacted" for screen readers. Its
  `<title>` and `search.json` entry read the value in plain words, each hidden text
  `(redacted)`, never the text. Like a tag page it is in the sitemap and `search.json`, has no
  feed and clashes like any page (`site.clash`); it is private when its path is (then listing
  private entries too). A value only private entries show, or a private value, has its page in
  the private view only (below). Unlisted entries are on no page, but their meta block links
  as usual. A value links to its page only when the view drawing the entry has that page: in
  the public view only to a public page. A redacted value
  needs a `slug` once a public, listed entry shows it, as its visible label is not its name;
  without one it is refused (`site.source`, at its line in the timeline file, never naming its
  hidden text). Any other value with no slug (a label with no letter or digit) has no page and
  no link (a `site.skipped` note).
- **The list's look**: the generated list page and the tag pages draw their `posts` block like
  the first `posts` block for that collection on the page at the list's path (when a page takes
  it), else on the home page, when that block sets `group`, `date_format` or `filter` (its
  `summaries` then too); otherwise they keep today's list. A `posts` block with
  `filter = "tags"` needs `tag_pages = true` on its collection and a list page (`site.page`).
  On a tag page the block's title is the collection's with a filter, else the tag's name.
- **Generated**: `assets/site.css` (`web.charts`' and the galleries' styles, and the chrome's
  extra styles, only when some page uses them: a site with none builds as before, byte for
  byte; the public one only when a public page does); each page's own rules (the hero's typing and its walks' colour, a timeline chart's positions, redaction bars' widths, a chart's or gallery's placing) beside it as
  `page.<digest>.css`, private with a private page; the blocks' scripts when a page uses them
  (only the timeline has one, and none with `scripts = false`), Atom
  `<prefix>feed.xml` and RSS `<prefix>rss.xml` per collection with `feed = true`,
  `sitemap.xml`, `robots.txt`, `404.html`, `search.json`, and a `noindex` page at each alias
  that links on. A static file at a generated path is refused (`site.clash`).

## Analytics

```toml
[analytics]
cloudflare = { token = "0123456789abcdef0123456789abcdef" }   # Cloudflare Web Analytics
```

With `[analytics] cloudflare`, every public page (pages, entries, collection lists, tag, place
and name pages, the home page) ends its body with Cloudflare's beacon:

```html
<script defer src="https://static.cloudflareinsights.com/beacon.min.js" data-cf-beacon='{"token": "…"}'></script>
```

Never a private file (the private view's pages and its overlays of public ones), an alias's
`noindex` page, the 404 page or the console variant (where `[analytics]` is refused). The token
is 16 to 64 letters and digits, and is escaped all the same; another, a missing service or a
service other than `cloudflare` is refused (`web.analytics`, `web.parse`). A site without
`[analytics]` builds the same files, byte for byte.

The beacon loads a script from `https://static.cloudflareinsights.com` and reports to
`https://cloudflareinsights.com`, so the host's `csp` must allow the first in `script-src` and
the second in `connect-src`. The build says so: its answer carries `origins` (`script` and
`connect`, each a list of origins; left out without analytics, as is `Built::origins` empty),
with a `site.analytics` note. `web`'s `SiteConfig::outside_origins()` gives the same from
`.pigeon/site.toml` alone, for a check that does not build the site.

## Seeds

`Options.commit`, the commit being built, seeds what a page draws at random: a page's seed is
sha256 over its file, a zero byte and the commit (`seed`). The same content at the same commit
renders the same bytes; the host passes its commit.

## Access

`build`'s options are what `web.routes`' `site_paths` answers: the canonical base URL and the
site's private paths (from the space's `[[access]]`, never from the repository). An entry is
private when any of these holds:

- its front matter says `access = "private"` (`web.front_matter`: `public` or `private`, not
  with `draft`; with `unlisted`, private wins);
- one of its tags is private in its collection's `tag_access`;
- its path is under a private path.

```toml
[collections.posts]
public_view = "omit"            # or "redact": how a public entry shows a private value

[collections.posts.tag_access]
foobar = "private"              # every entry tagged foobar is private
```

An entry that says `access = "public"` but has a private tag is refused (`site.access`, naming
the entry and the tag). A page file under a private path is private. In the timeline a
collection's meta row reads, a track, an event, a span or a group may say `access =
"private"` (`web.blocks`' README).

The site is drawn twice. **The public view** has only public pages: they list only public
entries, name only tags a public entry uses (the tag menu, the meta row, feeds, `search.json`,
the sitemap), and draw each timeline without its private tracks and values
(`timeline::public_view`, the chart and the list alike). A public entry's meta row leaves a
private value out, showing what the timeline shows without it (a public group whose private
span it was, or nothing), or with `public_view = "redact"` draws the redaction bar alone, with
no text, flag or link. Its files are `Output::files`, with `Cache-Control: public`.

**The private view** is what a signed-in reader sees: every page, listing every entry, tag
and value. Each of its files that is not byte for byte the public one goes to
`Output::private` at the same path (`private, no-store`; the host stores it under `_private/`
and serves it first after sign-in): the pages only it has (a private entry, a private tag's
page, a private value's page; `noindex`, no canonical link), and the owner's overlay of each
public page that lists more (the home page, collection lists, tag, place and name pages, the
feeds, `search.json`, a public entry whose meta row shows a private value) with its own
`page.<digest>.css`. `sitemap.xml` and `robots.txt` are the public view's alone (`robots.txt`
names no private path, not even to disallow it); the feeds exist in both views or neither. The
private view's `assets/site.css` holds the charts' and galleries' styles when a private page
draws one.

A static file (under `static/`) that only private files name goes to `Output::private_statics`
(stored under `_private/`); one a public file names stays public, with a `site.private_asset`
warning when a private entry or page names it in its own source. A static file nothing names
stays public, as before: its path is not in any public file, but anyone who guesses it can
fetch it. A public page that links into a private path, or to a private entry, keeps the
link, with a `site.private_link` warning.

`tests/site.rs` checks, with a fixture of a private tag `foobar`, a private post, a post private
by its tag, a private image, a private chart, a private place, a private name in a public
group and a private track, that no public file holds (in any letter case, in its body or its
name, nor at any public bucket key) a private tag's name or slug, a private value or track, or
a private post's title, slug, text, image path or chart values; that every post a public file
links is a public page; and that, with `public_view = "omit"`, every public file is byte for
byte that of the same site with its private parts taken out of the repository.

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

## Deferred

- Tag pages (`/tags/<tag>/`): tags show on entries and in feeds and search only.
- The commit in the footer and the web manifest.
