# pigeon-web-charts

Charts drawn from rows at build time: a fenced spec checked and rendered to HTML, an SVG and
the page's own rules.

Component `web.charts`, layer 2 (Part). It depends on `kit` and on `web` (escaping,
`markdown::line_of`), never on `web.blocks` or a template.

A post writes a chart as a ```` ```chart ```` fence: TOML, its rows CSV, inline or in a file
under `content/`.

````markdown
```chart
title = "Visits per month, change since January"
kind = "line"                      # or "dots"
x = "month"                        # the column the rows are named by
y = "change"                       # the column of values
format = "signed"                  # "count" (the default), "signed" or "percent"
unit = "visits"
headline = { delta = ["Aug", "Dec"], note = "after the new index page went up" }
markers = [{ at = "Aug", label = "New index page" }]
ticks = ["Jan", "Apr", "Jul", "Oct", "Dec"]
caption = "Made-up numbers · values approximate"
source = "charts/visits.csv"       # under content/; or data = """<csv>"""
```
````

- Keys: `title`, `kind` (`line`, `dots`), `x`, `y` (required); `format`, `unit`, `range = [min,
  max]` (the y axis; unset, from zero, or the lowest value if below, to the highest, out to a
  round step), `headline` (`{ delta = ["<x from>", "<x to>"], note }`: the change, signed, and
  an arrow beside the plot; or `{ label, value }`: a number and a dotted line across the plot at
  it), `markers = [{ at, label }]` (a dashed line, its label above the plot), `zones` (up to
  four ascending thresholds: five steps of the accent, `ch-z1` the faintest, the top zone
  always `ch-z5`), `peak = true` (the highest point labelled), `ticks` (the rows named under
  the plot; every other one inside the ends is `.alt` and drops under 520px), `caption`, and
  exactly one of `source` and `data`. `percent` values are percentages already (`12.5` is
  12.5%). A `signed` chart's hover cards read "since" the first row.
- `parse(body) -> Result<Spec, Problems>`; `check(&Spec, file) -> Result<Chart, Problems>`,
  where `file` gives a source's text by its repository path (`content/` + `source`);
  `render(&Chart, index) -> Rendered { html, css, feed, plain, problems }`; `fence(body, index,
  file)` does all three, its problems in `Rendered.problems` (and nothing else then). `index`
  is the chart's place among the page's charts: its ids and classes are `ch<index>-…`.
- A caller with rows already (a page block): `Spec::new(title, kind, x, y)`, its fields set as
  wanted, then `Chart::new(spec, points)` and `render`.
- `feed(&Chart)`: a `<figure>` holding a `<table>` of the values (its caption the title) and the
  chart's caption, for feeds, which drop SVG. `plain(&Chart)`: the title and caption, for
  search.
- `STYLESHEET`: the crate's CSS, theme tokens only (`--accent`, `--card`, `--line`, …), so dark
  mode and the theme's accent apply; a site appends it once.
- Tool, with fixtures: `render` (`body`, `index`, `files` by repository path) answers `html`,
  `css`, `feed` and `plain`, or the problems.

What `render` draws: `<figure class="chart">` with the headline; the plot, an SVG at a 680 ×
200 viewBox stretched to its box (gridlines, tick and marker lines, the reference line, the
line; classes only, `role="img"` and the title as its `aria-label`); over it, as HTML placed by
the page's rules (`.ch<index>-p<i>{left:…%;top:…%}`), the axis labels, marker labels, the
delta's arrow, the dots, the peak's label, and per point a focusable hit target
(`tabindex="0"`) whose card (`role="tooltip"`) shows on `:hover` and `:focus-visible`; then a
`<table class="sr">` of every value and the `<figcaption>`. No script and no `style`
attribute; numbers are written to two decimals at most, so a chart always draws the same
bytes.

Problems are at a line of the fence's body (a file location with an empty path), or at a line
of a source file (its repository path); `relocate(problems, path, first_line)` moves the
fence's into the post.

| Code | When |
| --- | --- |
| `web.charts.parse` | Not TOML; an unknown key or kind; `range` not `[min, max]`; a `headline` of neither shape. |
| `web.charts.source` | `source` not a `.csv` path under `content/`, or no such file; both `source` and `data`, or neither. |
| `web.charts.field` | `x` or `y` names no column; a row with the wrong number of cells; a `y` cell not a number. |
| `web.charts.note` | A marker, tick or delta names an `x` the rows lack; zones not ascending, or more than four. |
| `web.charts.empty` | No rows, or more than 400 (`MAX_ROWS`). |

## Deferred

- `bars`, `step` and `area` kinds; more than one series.
- `web.blocks`' `data::chart` (a page's chart block and the console's panels) still draws its
  own SVG: a console panel is drawn live with no page stylesheet to place the points by, and
  there are no `bars` here yet. `site@1` draws posts' and prose blocks' fences (site 0.2.6).
