# pigeon-web-blocks

The blocks a page is built from, each a typed shape, a renderer and its CSS.

Component `web.blocks`, layer 2 (Part).

- Content blocks (`Block`, a page's `[[block]]`): `hero` (`plain`, `dots`, `walks`; typed
  words), `prose`, `tiles`, `steps`, `posts`, `timeline`, `links`; `article` for one entry;
  `chrome::header`, `chrome::footer`. Every content block but the hero takes a `label`, a small
  line above its title.
- The hero's typed words are CSS alone (`typing`): per-letter spans and per-word keyframes, in
  a cycle, with a caret; the slot keeps the longest word's width; reduced motion and screen
  readers get the first word. Pages carry no inline style, so `css(&Block, &Context)` gives the
  rules a block needs on its page and the site writes them to the page's own stylesheet.
  `Context.index` (the block's place on its page) names them; `Context.seed` is the page's
  seed for what is drawn at random.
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
  label swaps for the `alternate` and back, then the links (`↗` on those that leave the site);
  the default keeps the alternate behind a `<details>`. `chrome::skip` is the skip link alone,
  for a site with `header = false`.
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
- Tools, with fixtures: `render` (its answer: `html`, `css`, `script`), `render_data`, `secret_form`, `approval_card`, `timeline`.

Ported from the platform's `branding` (hero, tiles, steps), `landing` (prose, links, its
example panel as a `table`), `blog` (posts, article) and `timeline` (its file format, checks,
dates and redactions).

## Deferred

- `hero`'s `dots` and `walks` are drawn with CSS patterns, not `branding`'s generated dot field
  (`dots.rs`) or `fly`'s walking paths: same intent, not the same pixels.
- `timeline` draws a list on one spine, newest first, not the platform's year grid with side
  columns and bars (`layout.rs`); `inside`, `group_label`, `child_label` and `gap_label` are
  read and checked but not drawn. The redaction leak check over a whole page
  (`timeline/redact.rs`) is not ported: a `redact` text is never written by the block itself.
- Revoking a delegation (the console's third write) comes with delegation (P6).
