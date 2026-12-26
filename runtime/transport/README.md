# pigeon-runtime-transport

Cloudflare's API over fetch or reqwest, buckets through bindings or the API, and the clock and randomness that become Env.

Runs the account machine's jobs (`pigeon-cloud-cloudflare::machine`): it answers each effect
(a call, an object read or written, a staged module, a minted token, a lender's key) through the
host's own `Http`, `Objects` and `Staged`, so the Worker and the command line run the same
replay scripts. `Keys` holds the run's token, the parent key and the tokens minted on it, by id.

`console` holds what both sides of the console agree on: the snapshot the cron keeps, the
proposer key's variable and prefixes, and the bundle digest with the space's texts (`PIGEON_SPACE`,
`FORWARD_TO`); what a proposal sends (`Submission`, with the read it was planned against where
the status lists it) and the dry plan takes (`PlanAsked`, `PLAN_PATH`); a plan as the two show
it to each other (`PlanView`, each step by kind, digest and line); and a release's
`compat.json` (`Compat`), the Workers whose planning it shares.
Its features (`FEATURES`) say what the Worker answers: from 0.1.23 `FEATURE_HYDRATE_RETRY`
(`hydrate_retry`), an ended hydrate run's failures read and their retry proposed.
