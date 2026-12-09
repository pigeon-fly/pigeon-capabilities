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

A proposal is planned again here, with this build's planning crates and the inline versions of
the bundle's `release.json`, and refused (409) unless its digest is the one planned here. The
refusal carries the plan made here (the Worker's version, the read, the inline versions, each
step's kind, digest and line, the publishes' counts, the approval's bundle, the routes) and
says "the snapshot moved" only when the proposal names a `read_at_ms` that is not the
executor's; otherwise the planning differs. `POST /_pigeon/console/plan` (a proposal's
`inputs`, no digest) answers the same plan without keeping anything, for a proposer's key or
the owner's session, so a newer command line can propose what this Worker plans. The status
lists both under `features`.

Build with `worker-build --release`; the release's modules are `index.js` and `index_bg.wasm`,
pinned by their digest in each host's `bundle`.
