# pigeon-spaces-catalogue

What a space runs, resolved, and one view across the spaces a caller reaches.

Component `spaces.catalogue`, layer 2 (Part). Depends on `spaces` (the record's selection) and
`spaces.federation` (`reach`).

- `resolve(offer, record) -> Result<Resolved, Problems>`: for each capability the record turns
  on, the newest version the host carries that its pin allows (a build may serve older
  versions), its placement (the record's, else the first the offer and the declaration both
  allow; a capability a remote Worker declared runs there and takes no placement), the Worker
  it runs in, and its settings checked by `kit::options` with defaults filled. Every problem
  at once: `version.unknown` (not carried), `version.requirement` (pin),
  `spaces.catalogue.no_version`, `.placement`, `.home_only`, `.needs` (a dependency not on, or
  at a version it does not accept), `options.*` at `capabilities.<name>.options.<key>`. This
  is the platform's `catalogue::problems`, made generic.
- `offers(&[Resolved]) -> spaces.federation::Offers`: the tools each space runs, for `reach`.
- `view(&[Resolved], &Reach) -> View`: one catalogue across the spaces a caller reaches, tools
  addressed as `space:capability.tool` (replaces `federated_instances` and the patched
  `instance` argument).
- `listing(&Offer) -> Vec<Row>`: the offer, linked crates and remote declarations, for
  `capabilities_versions`.
- `own_worker_name(space, capability)`: `<space>-<capability>`, `/` and `.` as `-`.
- `inline(declarations, met)`: a host of one space's offer, every declaration inline in the
  space's Worker, with the dependencies the host meets itself (the parts it links in for every
  space, what it does not serve) dropped.

## Deferred

- A dependency must be turned on in the record beside the capability needing it. Parts a host
  runs for every space without a selection are not told apart yet; a declaration's `depends`
  should name capabilities a space turns on.
- Today's per-capability rules (`catalogue::needs` profiles, `defaults` that follow another
  part) belong to those capabilities' own declarations as they move (later phases).
