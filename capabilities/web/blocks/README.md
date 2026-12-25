# pigeon-web-blocks

The blocks a page is built from, each a typed shape, a renderer and its CSS.

Component `web.blocks`, layer 2 (Part).

- Content blocks (`Block`, a page's `[[block]]`): `hero` (`plain`, `dots`, `walks`; typed
  words), `prose`, `tiles`, `steps`, `posts`, `timeline`, `links`; `article` for one entry;
  `chrome::header`, `chrome::footer`. Every content block but the hero takes a `label`, a small
  line above its title.
- The chrome's later additions: `chrome::header_marked` (the site's mark, `SiteMark`, in a
  30px rounded tile before its name), the split footer's chosen columns (`[footer] start`,
  `end`; class `rows`) and `separator` (each column one line; class `inline`), its line's
  `swap`, and the short credit (`credit_short`: a label that shows the rest of the credit, a
  hidden checkbox with its own id). Their styles are `chrome::EXTRA_CSS`, which the site adds
  only when it uses them (`chrome::extra_css`), so a site that does not is served the same
  bytes.
- A gallery (`gallery::render(body, n, &Repo)`): a ```` ```gallery ```` fence's TOML body
  (`layout = "feature"`, `caption`, one to four `[[photo]]` of `src`, `alt`, `focus`, `size`)
  drawn as a `<figure class="gallery feature">` of photos cropped to fill, with its own rules
  for the page's stylesheet, a feed form and its plain text; problems at lines of the body.
  Photos must be files under `static/` (`web.blocks.missing`), have `alt`, and carry no GPS
  location by the host's `Repo::images` (`web.blocks.gallery`). Styles: `gallery::CSS`.
- `render_with_fences(block, ctx, &dyn Fences)`: `render`, with the fences a template answers
  in a `prose` block's Markdown (a column's too) drawn in their place, as `FencedBlock` (`html`,
  the fences' rules each once, and their problems by the prose part's index in
  `Block::parts`, at lines of its Markdown). With no answered fence it is `render`'s HTML.
- A landing page's sections (`sections`): `quotes` (quote cards three to a row, then a note with its
  `note_lead` in bold), `checklist` (points `{ lead, text, link = { title, url } }` in a card with a
  green edge), `story` (`paragraphs`, a `photo = { src, alt, paragraph }` floated at 128×160 in
  paragraph N counting from one, a `signature`), `closing` (a soft accent card: `text`, a
  `contact = { label, email, subject }` button showing the address, and a `note` after it past a
  `•`, on its own line when the card is narrow), `events` (a sample timeline card: `caption`, `tag`,
  `events = [{ date, text, source, flag }]`), and `columns` (`layout = "halves"` or `"wide-right"`,
  5 to 6; `[[block.blocks]]` of any block but `hero` and `columns`, two to four, stacked below
  860px). A block in columns renders as itself, with `Context.index` `(parent + 1) * 1000 + k`; its
  links, checks, sources, collection, script and CSS are its columns' (`Block::parts`). `steps`
  takes `style = "list"`: outcomes, the numbers in soft accent circles.
- The hero's typed words are CSS alone (`typing`): per-letter spans and per-word keyframes, in
  a cycle, with a caret; the slot keeps the longest word's width; reduced motion and screen
  readers get the first word. Pages carry no inline style, so `css(&Block, &Context)` gives the
  rules a block needs on its page and the site writes them to the page's own stylesheet.
  `Context.index` (the block's place on its page) names them; `Context.seed` is the page's
  seed for what is drawn at random.
- The hero (`hero`) is a page's masthead: `style = "dots"` or `"walks"` draws the field of dots (a
  16px grid in `--dot`, masked at the top and bottom, anchored to the bottom centre); `walks` adds
  `walks::svg` (SVG and SMIL, no script, hidden under reduced motion), configured by
  `[block.walks]`: `kind` (`wandering`, `calm`, `both`), `count` (rounds, 1 to 6, 3), `colour` (a
  theme token for the wandering walks; the `doubt_1`/`doubt_2` tokens when unset), `start_ms`,
  `gap_ms`. The brand row frames `mark` as an app icon beside `wordmark` and its `wordmark_accent`
  (in the accent). The headline is `headline` or `lines` (the first kept whole, the typed words on
  their own line on narrow screens); `shuffle` (`none`, `all`, `keep_last`) orders the typed words
  once per build. Under it, `lede` (Markdown) or `intro` (paragraphs; a newline is a break wide
  screens keep), then a row with `status` (a chip), a `•` and `contact` (`label`, `email`,
  `subject`: a button that shows its address), then `actions`. What is random comes from `rng::Rng`
  (SplitMix64) on `Context.seed`, the shuffle first, then the walks: the same seed always draws the
  same.

  ```toml
  [[block]]
  type = "hero"
  style = "walks"
  mark = "/mark/head.webp"
  wordmark = "example"
  wordmark_accent = ".test"
  lines = ["It happened.", "Proof is in the"]
  typed = ["emails.", "photos.", "uncertainty."]
  shuffle = "keep_last"
  intro = ["It felt normal at the time —\nanswers that always changed.", "Take back what is yours."]
  status = "In development"
  contact = { label = "Email", email = "user@example.test", subject = "Learn more" }

  [block.walks]          # or kind = "both" with no colour: calm and wandering in turn
  kind = "wandering"
  count = 3
  colour = "accent"
  start_ms = 1000
  gap_ms = 1000
  ```
- Pictures (`visuals`): a tile or a full step takes `visual = { kind = "…", … }`, drawn in a
  132px frame as inline SVG or HTML, script-free and with no `style` attribute, its colours the
  theme's tokens (`--orange`, `--green`, `--ex1..3` beside the usual ones). Tiles: `merge`,
  `search`, `anomaly`, `layering`, `log`, `vault` (with an optional `mark` image), `excuses`;
  steps: `setup`, `files`, `chat`, `report`. An unknown kind, a field its kind does not take or
  counts out of range are `web.blocks.visual`. Tiles with pictures lay out three across, the
  picture above the title.

  ```toml
  [[block.tiles]]
  title = "Reads everything"
  body = "By what it says."
  visual = { kind = "search", query = "March", matches = "12 matches", types = [{ label = "PDF", count = "8" }] }
  ```
- Steps: a full step takes `number` (its own label for its count), `wide` (on a row of its own,
  its text beside its picture; wide steps first, else `web.blocks.visual`) and `visual`. The
  block's `style = "connected"` sets the steps side by side, their numbers in accent circles on
  a line joining them (one column, the line down the side, on a phone); `list` is the default.
- `chrome::footer`: `[footer] style = "swap"` writes one line whose wording a hidden checkbox's
  label swaps for the `alternate` and back, then the `powered_by` link and the links (`↗` on
  those that leave the site); the default keeps the alternate behind a `<details>`, then
  `powered_by` on its own line, then the links. Either way a `credit` (Markdown, links only)
  comes last, small and to the right. `[footer] layout = "split"` instead writes two columns,
  `.footer-start` (the feeds, then the line) and `.footer-end` (`powered_text` and the
  `powered_by` link, then the links, then the credit), one column under 640px.
  `chrome::header_at` takes whether the page is current (the site's name gets
  `aria-current="page"`) and whether the name is drawn as a link (`site-name link`,
  `[theme] site_name = "link"`); the CSS draws `.article.centred` (`[theme] article`) in the
  middle, as wide as the measure. `chrome::header_with` and `chrome::footer_with` draw
  their links (not the feeds') as a `LinkStyle` says: a mark link's tile (`.pfmark`) before the
  text, `↗` after a link that leaves the site; `Context.links` carries the same style to the
  Markdown of `prose` and the hero's `lede`, and the `render` tool takes `external_arrow` and
  `mark_links`. The hero's `mark_fit = "cover"` fills the mark's tile with the picture (`crop`,
  the default, is the app icon's crop); `lede_wide = true` lets the lede run the column's full
  width. `Block::TYPES` names every block type. `chrome::skip` is the skip link alone,
  for a site with `header = false`.
- `posts` takes, besides `collection`, `label`, `title`, `limit`, `tag`, `empty` and
  `summaries`, three options; unset, the list is as before:
  - `group = "year"`: the entries, still newest first, under a `<section class="pyear">` per
    year with an `<h3>` (undated ones last, under `Undated`);
  - `date_format = "YYYY Mon D"`: each row `<li class="prow">` is the date (`2026 Sep 10`,
    `Date::short`, in a `<time datetime>`) then the title, in two columns;
  - `filter = "tags"`: the title and, beside it in a `<div class="phead">`, a menu of the
    collection's tag pages (`Context.tags`, `TagPages`): a `<details class="tagmenu">` whose
    summary is the current choice (`All categories` or the tag's name) and whose list links the
    list page and each tag's page, this page's marked `aria-current="page"`. No script, with or
    without `scripts`. Without tag pages for the collection, `web.blocks.missing`.

  A tag's name is `tag_name`: its words split at `-`, each capitalised, but `and` after the
  first kept lowercase (`press-and-interviews` is `Press and Interviews`).

- **`article`**'s meta row (`article_with(entry, &[Meta], layout, &labels)`; `article(entry)`
  draws none): after the text, `<dl class="post-meta">` (`<dl class="post-meta stacked">` with
  `MetaLayout::Stacked`) holding, in the order given, `<div><dt>Category</dt><dd>` the entry's
  tags (each named by `tag_name`, linked to its page in `TagPages` when it has one), `Place`
  (the span with its flag, `<img class="tflag" alt="">`) and `Name`, each `<dt>` the item's
  label in `MetaLabels`. A place or name is a `MetaValue`: its `Covered` and an optional
  `href`; with one, the value is an `<a>` holding its flag and its redaction bars. An item with
  nothing is left out, and with none there is no row; with `Meta::Tags` the row takes the place
  of the plain `<ul class="tags">`. The stacked layout's rules and a linked bar's colour are
  `META_CSS`, which `meta_css(collections)` gives only when a collection is stacked or has
  `meta_pages`. A place's or a name's page (`meta_pages`) is a `posts` block drawn by
  `posts_headed(block, ctx, heading)` under `meta_title(label, &Covered)`:
  `<h2 class="meta-title">`, the label, then the value with its flag and its bars (their
  rules in `META_CSS`, their widths by `bar_css` with the scope `.meta-title`).
  `timeline::covering(timeline, track, date)` gives a track's
  span on a date by the chart's rules (months: from the month of `from`, or the start, up to
  the month of `to`, the month the next began, or now; in a `groups` track a group's span
  before the group) as `Covered`: its label with every redaction drawn as the timeline's bar
  (never the hidden text), its flag, and its bars' widths (`timeline::bar_css`).

  ```toml
  [[block]]
  type = "posts"
  collection = "posts"
  title = "Posts"
  group = "year"
  date_format = "YYYY Mon D"
  filter = "tags"
  summaries = false
  ```

- The timeline (`timeline`, `timeline_chart`) reads `content/timeline.toml` (`timeline::parse`):
  `[[track]]` with `id`, `label`, `kind` (`events`, `spans`, `groups`), `colour`, `toggle`,
  `inside`, `group_label`, `child_label` and `lane`; `[[track.event]]`, `[[track.span]]`,
  `[[track.group]]` and `[[track.group.span]]` with `label`, `sublabel`, `from`, `to`,
  `hide_month` and `redact`. A `redact` text is never written: it is drawn as a bar, with
  "redacted" for screen readers. The block's `style` is `list` (the default: every item on one
  spine, newest first) or `chart` (`timeline_chart`): rows of bands on one time axis in a panel,
  no script, its positions in the page's own stylesheet. For the chart:
  - a span (also a group's) takes `country` (ISO 3166-1 alpha-2, in capitals; its flag must be
    in `[flags]`), `area` (back-to-back spans of one area are one band named after the area;
    an area may come back later, as a band of its own) and `prominent` (its
    band shows its flag, then its name, where both fit);
  - the top-level `[flags]` maps a country code to a site path of an image (`AA =
    "/flags/aa.png"`); `site` refuses one that is not a file under `static/`;
  - a `groups` track takes `lane = "merged"` (only a groups track): each group's spans are
    drawn over it, the group's label shows in the gaps between them, and a child's card reads
    its label, then `{group_label}: {group}`; with `group_label` set, a gap's card reads the
    group's label, then `{group_label}: {group}` too (redactions drawn as bars, as everywhere);
  - a span or group takes `redacted_width` (a whole number of characters, 1 to 40): the width
    of its redaction bar; set without `redact`, a bar of that width, a space, then the
    `label`. So a file need not hold the hidden text at all: `label = "Name B"` and
    `redacted_width = 6` draw a six-character bar before `Name B`, in the list and the chart.
    The list writes `.tl-rw-N` widths to the page's stylesheet.

  A span or group (in any track) may take `slug`: lowercase letters and digits with single
  hyphens between them (`web.blocks.timeline` refuses another). Without it, its slug is its
  label made a slug as a tag's is (`web::markdown::slugify`: `Example City` is
  `example-city`); a redacted item (`redact`, or `redacted_width`, or a label that holds
  another item's `redact` text) gets none, so a slug never carries hidden text unless the file
  sets it. Items of a track with one label share a slug (one value, however many stints);
  two with different labels that would share one are refused: give one its own `slug`. A
  label with no ASCII letter or digit makes no slug.

  ```toml
  [[track.group]]
  label = "Name B"
  redacted_width = 6
  slug = "person-name-b"
  to = "2012"
  ```

  `timeline::value_on(&Timeline, track, When)` gives the value a track shows on a date (an
  entry's meta row reads it): the span that holds the date's month, in a `groups` track a
  group's span before the group; with its display (`Covered`: HTML label with bars, flag,
  bar widths), a plain-text label (`(redacted)` for each hidden text), its country, its slug
  and whether it is redacted. `timeline::values(&Timeline, track)` gives every value of a
  track that has a slug, by slug (the first in the file names it). `timeline::line_on(file,
  text, track, When)` gives the line of the item `value_on` answers, for a problem about it.

  Access: a track, an event, a span or a group takes `access = "public"` (the default) or
  `"private"` (another value is `web.blocks.timeline`). An item is private when it, its group
  or its track says so: private wins, so a span inside a private group is private whatever it
  says. `timeline::public_view(&Timeline)` is the timeline a public page draws: without the
  private tracks and items (a private group with its spans; a public group keeps its public
  spans) and without the flags only they used; their `redact` texts stay hidden
  (`Timeline::withheld`), so a public label that holds one still draws a bar where every
  `redact` text is drawn as one (the chart, a value). Nothing else of a private item is in it,
  so a public list or chart cannot draw it. `Value::private` says a value is private;
  `withheld_value()` is the bar alone (no text, flag or width of its own) a public entry's
  meta row draws for one with `public_view = "redact"`; `has_private` whether a timeline has
  anything private.

  The chart's rows, top to bottom: each `groups` track, each `spans` track (places: back-to-back
  spans of one area merged, the flag centred), the years (a year with no posts muted), and a
  2px tick per post of the block's `collection`. Events tracks and `off` tracks are not drawn.
  The axis starts with the first post's year (no posts: the first dated start) and ends with
  the year after the newest date drawn; it reads no clock. Every year is as wide as every other
  (`chart_layout`): the smallest whole width from 1036px over the years up at which each place
  band gets 30px and each named name band (12 months or longer) `chars × 6.4 + 28` px, months
  under a band growing and the year's other months giving way. Each band has a hover card
  (`role="tooltip"`, shown on `:hover` and `:focus-visible`, above the band; below it at 1100px
  and narrower, where the rows scroll sideways, opening at the newest end). Under the chart,
  the block's `title` and an (i) whose card lists the rows top to bottom; the block's
  `years_label` and `posts_label` name the last two (`Years`, `Posts`). Every text the chart
  writes is redacted with every `redact` in the file.

  ```toml
  [[block]]
  type = "timeline"
  style = "chart"
  title = "Timeline"
  source = "content/timeline.toml"
  collection = "posts"
  ```
- Data blocks: `stat`, `table`, `list`, `status`, `keyvalue`, `diff`, `chart`. On a public site
  their data is written in the page (`data = …`); in the console it is a read tool's answer:
  `data::render_console(&kit::console::Block, &answer, now)`. The values are put into words
  first, once: `data::shown(value, format, now) -> Shown` and `data::resolve(block, answer,
  now) -> Resolved`, whose `html()` is what the page draws and which a console's contract sends
  to a client that draws its own (`web.console::contract`); `timeline::events` is a live
  timeline's items in words.
- Forms for the console's passkey-bound writes: `forms::secret_form(SecretForm)` and
  `forms::approval_card(ApprovalCard)`, script-free, found by the console's runtime script
  through `data-pigeon-form`.
- `check(&Block)` (`web.blocks.link`, `web.blocks.empty`, `web.blocks.visual`), `render(&Block, &Context)`
  (`web.blocks.missing`), `timeline::parse` (`web.blocks.timeline`).
- `assets`: the stylesheet and the one script (the timeline's switches), linked only when
  `scripts` is on.
- Tools, with fixtures: `render` (its answer: `html`, `css`, `script`; its input may give
  `tag_pages`, by collection, for `filter = "tags"`), `render_data`, `secret_form`, `approval_card`, `timeline`.

Lineage: `docs/lineage.md`.

## Deferred

- A `<select>` beside the `posts` tag menu that navigates when `scripts` is on: the `<details>`
  menu works without script, so it is not drawn yet.
- `timeline`'s list draws one spine, newest first; its chart is not yet a year grid with side
  columns. `inside`, `child_label` and `gap_label` are read and checked but not drawn; `country`,
  `area` and `prominent` on a group's spans are read and checked but not drawn. There is no
  redaction leak check over a whole page yet: a `redact` text is never written by the block itself
  (the list redacts each item's own text, the chart every text with every `redact`).
- Revoking a delegation (the console's third write) comes with delegation (P6).
