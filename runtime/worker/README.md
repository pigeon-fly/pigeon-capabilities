# pigeon-runtime-worker

The Worker every space runs, reading the space's record and settings as data; released once per version.

It reads the space from its `PIGEON_SPACE` binding (`{"record": …, "settings": …}`), or from
the space baked in at build time (`PIGEON_BAKED_RECORD`, `PIGEON_BAKED_SETTINGS`), and serves as
what the space is: a lender (its names, sites and mail, names lent to borrowers) or a borrower
(answering only its lender's signed requests). With `console = true` and a lender pin it also
runs the console: passkeys, proposals, approvals, and the executor on the `MINT_KEY` secret,
with a cron that sweeps tokens and keeps a snapshot of the account.

Build with `worker-build --release`; the release's modules are `index.js` and `index_bg.wasm`,
pinned by their digest in each host's `bundle`.
