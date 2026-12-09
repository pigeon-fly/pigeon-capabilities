# pigeon-runtime-cli

pigeon: build, plan, propose, bootstrap and apply any space's repository.

## Commands

| Command | What |
|---|---|
| `pigeon check` | Reads `.pigeon/space.toml` and `.pigeon/host.toml` and reports their problems. |
| `pigeon build [--out DIR]` | Builds the site from `.pigeon/site.toml`. |
| `pigeon plan [--direct] [--out plan.json]` | Plans the space against what its console (headless or not) last read, or against the account itself (`--direct`). |
| `pigeon propose [--yes]` | Stages the site and the released Worker in the console and proposes the plan (`PIGEON_PROPOSE_KEY`). When another runtime's Worker answers, its dry plan is shown beside this one's and, once confirmed (`--yes` without a terminal), proposed as it planned it; a Worker without a dry plan whose planning this release does not share (`compat.json`, `runtime/releases/README.md`) stops it before staging, with the step to take. |
| `pigeon apply --plan plan.json` | Applies a plan on the account's token: the bootstrap, for a space with no console. |
| `pigeon enrol` | The one-time code for a console's first passkey (`console = true`); a headless console has none, its approvals coming from the approvers' consoles. |
| `pigeon status` | The Worker's version and the proposals' outcomes, from the console (headless or not). |
| `pigeon proposer-key new [--label TEXT]` | Makes a proposer key for a federating space (headless, typically), prints it once and the request an approver pastes into their console under this space; only the key's hash is in it. |
| `pigeon lend-key` | Makes a lender's key and keeps its public half. |
| `pigeon convert-host` | Writes `.pigeon/host.toml` from a host's old settings. |

The Worker comes from the release named by `runtime` in `.pigeon/host.toml`, checked against
its pin (`bundle`); `--bundle DIR` (or `PIGEON_BUNDLE`) uses a local build, `--unpinned` allows
one that does not match.

Environment: `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID`, `FORWARD_TO` (the lender's forward
destination, never committed), `SITE_COMMIT`, `PIGEON_PROPOSE_KEY`.

The site is built with the commit that last changed `.pigeon/site.toml`, `content/` or
`static/` (`SITE_COMMIT` when set): it seeds what the pages draw, so the same site builds the
same bytes in every clone. A shallow clone whose history ends before that commit cannot find
it and is refused; fetch the history (`git fetch --unshallow`) or set `SITE_COMMIT`.
