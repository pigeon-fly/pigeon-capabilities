# pigeon-git-changelog

The changelog of main, made after the fact from git history.

Component `git.changelog`, layer 2 (Part). Ported from the platform's `pigeon_core::changelog`
and the pure parts of its `changelog` capability: `walk` (main's first-parent line to entries),
`render` (Markdown by UTC date), `plan` (what the host fetches), `advance` (the new state from
what it fetched), `landings` (commit to landing id from `refs/notes/land`), `wants_event`.

Tools: `render` (read, shareable), `plan` (read), `update` (a host write: the stored state and
Markdown, effect `Update`).
