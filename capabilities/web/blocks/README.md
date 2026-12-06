# pigeon-web-blocks

The blocks a page is built from, each a typed shape, a renderer and its CSS.

Component `web.blocks`, layer 2 (Part).

- Content blocks (`Block`, a page's `[[block]]`): `hero` (`plain`, `dots`, `walks`; typed
  words), `prose`, `tiles`, `steps`, `posts`, `timeline`, `links`; `article` for one entry;
  `chrome::header`, `chrome::footer`. Every content block but the hero takes a `label`, a small
  line above its title.
- `fly`'s sections (`sections`): `quotes` (quote cards three to a row, then a note with its
  `note_lead` in bold), `checklist` (points `{ lead, text, link = { title, url } }` in a card
  with a green edge), `story` (`paragraphs`, a `photo = { src, alt, paragraph }` floated at
  128×160 in paragraph N counting from one, a `signature`), `closing` (a soft accent card:
  `text`, a `contact = { label, email, subject }` button showing the address, and a `note` after
  it past a `•`, on its own line when the card is narrow), `events` (a sample timeline card:
  `caption`, `tag`, `events = [{ date, text, source, flag }]`), and `columns` (`layout =
  "halves"` or `"wide-right"`, 5 to 6; `[[block.blocks]]` of any block but `hero` and
  `columns`, two to four, stacked below 860px). A block in columns renders as itself, with
  `Context.index` `(parent + 1) * 1000 + k`; its links, checks, sources, collection, script and
  CSS are its columns' (`Block::parts`). `steps` takes `style = "list"`: `fly`'s outcomes, the
  numbers in soft accent circles.
- The hero's typed words are CSS alone (`typing`): per-letter spans and per-word keyframes, in
  a cycle, with a caret; the slot keeps the longest word's width; reduced motion and screen
  readers get the first word. Pages carry no inline style, so `css(&Block, &Context)` gives the
  rules a block needs on its page and the site writes them to the page's own stylesheet.
  `Context.index` (the block's place on its page) names them; `Context.seed` is the page's
  seed for what is drawn at random.
- The hero (`hero`) is `fly@1`'s masthead: `style = "dots"` or `"walks"` draws the field of dots
  (a 16px grid in `--dot`, masked at the top and bottom, anchored to the bottom centre);
  `walks` adds `walks::svg`, `branding`'s walks ported draw for draw (SVG and SMIL, no script,
  hidden under reduced motion), configured by `[block.walks]`: `kind` (`wandering`, `calm`,
  `both`), `count` (rounds, 1 to 6, 3), `colour` (a theme token for the wandering walks; the
  `doubt_1`/`doubt_2` tokens when unset), `start_ms`, `gap_ms`. The brand row frames `mark` as
  an app icon beside `wordmark` and its `wordmark_accent` (in the accent). The headline is
  `headline` or `lines` (the first kept whole, the typed words on their own line on narrow
  screens); `shuffle` (`none`, `all`, `keep_last`) orders the typed words once per build. Under
  it, `lede` (Markdown) or `intro` (paragraphs; a newline is a break wide screens keep), then a
  row with `status` (a chip), a `•` and `contact` (`label`, `email`, `subject`: a button that
  shows its address), then `actions`. What is random comes from `rng::Rng` (SplitMix64) on
  `Context.seed`, the shuffle first, then the walks: the same seed draws what `fly@1` and
  `branding@1` drew.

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

  [block.walks]          # fly@1's; branding@1's is kind = "both" with no colour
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
  comes last, small and to the right. `chrome::header_with` and `chrome::footer_with` draw
  their links (not the feeds') as a `LinkStyle` says: a mark link's tile (`.pfmark`) before the
  text, `↗` after a link that leaves the site; `Context.links` carries the same style to the
  Markdown of `prose` and the hero's `lede`, and the `render` tool takes `external_arrow` and
  `mark_links`. The hero's `mark_fit = "cover"` fills the mark's tile with the picture (`crop`,
  the default, is the app icon's crop). `Block::TYPES` names every block type. `chrome::skip` is the skip link alone,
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
- Data blocks: `stat`, `table`, `list`, `status`, `keyvalue`, `diff`, `chart`. On a public site
  their data is written in the page (`data = …`); in the console it is a read tool's answer:
  `data::render_console(&kit::console::Block, &answer, now)`.
- Forms for the console's passkey-bound writes: `forms::secret_form(SecretForm)` and
  `forms::approval_card(ApprovalCard)`, script-free, found by the console's runtime script
  through `data-pigeon-form`.
- `check(&Block)` (`web.blocks.link`, `web.blocks.empty`, `web.blocks.visual`), `render(&Block, &Context)`
  (`web.blocks.missing`), `timeline::parse` (`web.blocks.timeline`).
- `assets`: the stylesheet and the one script (the timeline's switches), linked only when
  `scripts` is on.
- Tools, with fixtures: `render` (its answer: `html`, `css`, `script`; its input may give
  `tag_pages`, by collection, for `filter = "tags"`), `render_data`, `secret_form`, `approval_card`, `timeline`.

Ported from the platform's `branding` and `fly` (hero, tiles, steps, the sections), `landing` (prose, links, its
example panel as a `table`), `blog` (posts, article) and `timeline` (its file format, checks,
dates and redactions).

## Deferred

- A `<select>` beside the `posts` tag menu that navigates when `scripts` is on: the `<details>`
  menu works without script, so it is not drawn yet.
- `timeline` draws a list on one spine, newest first, not the platform's year grid with side
  columns and bars (`layout.rs`); `inside`, `group_label`, `child_label` and `gap_label` are
  read and checked but not drawn. The redaction leak check over a whole page
  (`timeline/redact.rs`) is not ported: a `redact` text is never written by the block itself.
- Revoking a delegation (the console's third write) comes with delegation (P6).
