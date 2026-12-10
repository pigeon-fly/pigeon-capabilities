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

Everything never given is one answer (`serve::refused`, `web.routes::gate::refused_page`):
`404`, an empty body, `cache-control: no-store`, `referrer-policy: no-referrer`,
`x-content-type-options: nosniff`, `x-robots-tag: noindex`, for `GET` and `HEAD` alike, never
a redirect. A lender sends it for a name under its zone it never gave, unknown or expired, for
a gate lease without a session (or with a cookie or key of the wrong shape), for its own
headless console's paths, and in place of a borrower's own refusal; a borrower sends it for
anything unsigned and anything without a session; a refused federation call is the same. A
lender's refusals and gate endpoint answers wait for `MIN_REFUSAL_MS` (250 ms,
`spaces.names::lend`) from the request's arrival, and it reads a request's body whatever the
answer, so neither time nor an upload's progress tells a lease from a name never given. The
sign-in page has one path, `/_pigeon/gate/`, answered alike on every name; after a passkey it
goes to the console's page.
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

The owner's page reads a fixed number of objects on its first load, whatever the history: the
session, one listing of the proposals and their index (each entry's key, etag, order and
status, checked against the listing's etags and mended where they differ, so no writer keeps it;
a console from before builds it on its first load), the proposals that wait and the first five
decided. Older pages of Decided and the trusted spaces are read when opened, and Settings' sections
(one page) when Settings is first opened (`GET /_pigeon/console/view/{decided,peers,space,passkeys,tokens,proposers}`). Reads run
six at a time; peers two at a time, each one's reads at once, its exchanged token kept in the
isolate until 30 seconds before its end and exchanged again when every read with it is
refused. Stored mail is counted to one page of a listing (`1000+`), and when the account was
read is kept apart from the snapshot (`_pigeon/console/read-at.json`). The executor's alarm is
armed after the answer (`wait_until`), and only when none is set. Every answer of the console's
routes carries a `server-timing` header: each phase (`session`, `peers`, `index`, `proposals`,
`render`, `view`) and the bucket operations it took (`r2;desc="N ops"`).

Delegated starts (plan.md B7, `console::grants`): the owner makes, renews or widens a
delegation grant with the passkey (`/_pigeon/console/grants/begin`, `finish`; the grant as
`approvals.grants` keeps it, or its `digitalocean_import` preset, and the proposer keys it
names as its delegate or proposers), kept at `_pigeon/console/grants/<id>.json`, and revokes it
signed in (`/_pigeon/console/grants/revoke`). A key a standing grant names acts as that name.
The delegate's key approves a write proposal for the owner
(`POST /_pigeon/console/proposals/<id>/approve-delegated`, `{grant, reason}`), checked by
`approvals.grants`; the approval is held (15 minutes unless the grant says otherwise), shown on
its card with Stop (`/_pigeon/console/proposals/stop`, signed in), and the executor's alarm
wakes when the hold ends to check the grant, its limits, the floor, the policy and the basis
again before it dispatches it once. `GET /_pigeon/console/grants` lists them; the status lists
each proposal's `held` and the `grants`.

Build with `worker-build --release`; the release's modules are `index.js` and `index_bg.wasm`,
pinned by their digest in each host's `bundle`.
