# pigeon-runtime-transport

Cloudflare's API over fetch or reqwest, buckets through bindings or the API, and the clock and randomness that become Env.

Runs the account machine's jobs (`pigeon-cloud-cloudflare::machine`): it answers each effect
(a call, an object read or written, a staged module, a minted token, a lender's key) through the
host's own `Http`, `Objects` and `Staged`, so the Worker and the command line run the same
replay scripts. `Keys` holds the run's token, the parent key and the tokens minted on it, by id.

`console` holds what both sides of the console agree on: the snapshot the cron keeps, the
proposer key's variable and prefixes, and the bundle digest with the space's texts (`PIGEON_SPACE`,
`FORWARD_TO`).
