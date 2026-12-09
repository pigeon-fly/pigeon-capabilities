# pigeon-spaces-host

A space's host as data: its record (`.pigeon/space.toml`) and host settings
(`.pigeon/host.toml`, `spaces.core::host::HostSettings`) checked together, the runtime's offer,
the route table its Worker compiles, a lender's lease table, and the host's plan against what
was read of the account (`Space::plan`).

Component `spaces.host`, layer 2 (Part). Merged from the first two hosts' own `space` crates
(docs/plan.md, "H: hosts as data"): a borrower (`[lender]` in its settings, a lent name, no
zone) and a lender (zones of its own, `[[lend]]` rows with their origins in `[lend]`) are the
same code, told apart by data.

- `Space::load`: the record, `${NAME}` placeholders filled from the host's variables, and the
  settings; `validate` (a borrower against its lender's side of the lease, a lender's
  `[[lend]]` rows each with an origin).
- A headless console (`console = "headless"`, `headless_problems`): each approver's platform
  trusted, each approver sharing `web.console.proposals` with the space (`[[share]]`, person
  `owner`, app `console`), and no site served behind the gate (a gated face, an `[[access]]`
  row, the gated bucket), since a headless console signs nobody in. `Space::console_page` is
  the page's path when the settings serve it.
- `offer`, `resolve`: what the runtime carries (`site` and `email.receive`, inline).
- `Space::routes`, `Space::leases`, `Space::plan`; `Read`, what was read before a plan.

## Deferred

- A stage other than a lender's every stage (`mail`): the hosts' `--stage` flag is gone.
