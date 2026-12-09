# pigeon-runtime-worker

The Worker every space runs, reading the space's record and settings as data; released once per version.

It reads the space from its `PIGEON_SPACE` binding (`{"record": …, "settings": …}`), or from
the space baked in at build time (`PIGEON_BAKED_RECORD`, `PIGEON_BAKED_SETTINGS`), and serves as
what the space is: a lender (its names, sites and mail, names lent to borrowers) or a borrower
(answering only its lender's signed requests). With `console = true` it also runs the
console: passkeys, the owner's page, proposals, approvals, and the executor on the `MINT_KEY`
secret, which sweeps tokens and keeps a snapshot of the account. With `console = "headless"`
it runs the proposal queue, the executor and federation's endpoints, and no page: no sign-in,
no passkeys, no owner's routes, the gate's endpoints answered as for a name never given.
Proposals are approved only by the remote `approvers`, from their own platforms' consoles;
a proposer's request or a federated call arms the executor's alarm. A console with a page
refuses to approve, with a passkey here, a proposal that would make it headless: its
approvers approve that one, so their path has worked before the page goes.

Proposer keys cross platforms by their hash. An approver's console issues or revokes one for a
trusted space after its owner's passkey (`/_pigeon/console/remote/proposer/begin`, `finish`),
signs a proposer assertion with `TRUST_KEY` and posts it to the space's
`/_pigeon/federation/proposer`. There the assertion is checked against the trust rows and taken
once, its owner must be one of the `approvers`, at most 8 keys are live, and the record is kept
(or revoked) by the hash, with an audit record. `web.console.proposers` is the shared read of a
space's keys, by id only.

The owner's page reads a fixed number of objects on its first load, whatever the history: the
session, one listing of the proposals and their index (each entry's key, etag, order and
status, checked against the listing's etags and mended where they differ, so no writer keeps it;
a console from before builds it on its first load), the proposals that wait and the first five
decided. Older pages of Decided, the trusted spaces and each section of Settings are read when
opened (`GET /_pigeon/console/view/{decided,peers,space,passkeys,tokens,proposers}`). Reads run
six at a time; peers two at a time, each one's reads at once, its exchanged token kept in the
isolate until 30 seconds before its end and exchanged again when every read with it is
refused. Stored mail is counted to one page of a listing (`1000+`), and when the account was
read is kept apart from the snapshot (`_pigeon/console/read-at.json`). The executor's alarm is
armed after the answer (`wait_until`), and only when none is set. Every answer of the console's
routes carries a `server-timing` header: each phase (`session`, `peers`, `index`, `proposals`,
`render`, `view`) and the bucket operations it took (`r2;desc="N ops"`).

Build with `worker-build --release`; the release's modules are `index.js` and `index_bg.wasm`,
pinned by their digest in each host's `bundle`.
