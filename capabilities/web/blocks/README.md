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
- Data blocks: `stat`, `table`, `list`, `status`, `keyvalue`, `diff`, `chart`. On a public site
  their data is written in the page (`data = …`); in the console it is a read tool's answer:
  `data::render_console(&kit::console::Block, &answer, now)`.
- Forms for the console's passkey-bound writes: `forms::secret_form(SecretForm)` and
  `forms::approval_card(ApprovalCard)`, script-free, found by the console's runtime script
  through `data-pigeon-form`.
- `check(&Block)` (`web.blocks.link`, `web.blocks.empty`), `render(&Block, &Context)`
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
- `branding`'s per-tile pictures (`visual`) are not drawn.
- Revoking a delegation (the console's third write) comes with delegation (P6).
