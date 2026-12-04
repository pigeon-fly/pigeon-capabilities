# pigeon-spaces

A space's record: what it runs, where, and whom it trusts. Ported from the platform's
`instances/record.rs` and `layout.rs`, reshaped as design.md says.

Component `spaces`, layer 1 (Core).

- `record`: `Record` with generic `capabilities` (`Selection { pin, placement, options }`),
  `[[zone]]`, `[[site]]`, `[[route]]` (a site or a redirect), `[[access]]` (`Who`: `members`,
  `visitors`, `visitor:<id>`, `group:<name>`), `[[share]]` and `[[accept]]`, `[[lend]]` and
  `[[borrow]]`. The console is `capabilities."web.console"` with `options.mount` (`Mount`).
  A share's or accept's `peer` is a space here or `id@platform`.
- `trust`: `[[trust]]` (`Trust { platform, owner, issuer, keys: [TrustKey { kid, public }] }`),
  the other platforms the home space trusts (only it holds rows): their issuer and ES256 keys.
  `trust_changed`, `trust_peers`; `Record::trusts(platform)`.
- `parse` / `to_toml`: the record as a person writes it.
- `check::validate(record, others, rules)`: every problem, alone and against the other spaces'
  records (one home space; Workers, buckets, hosts and borrowed names claimed once; the
  console's mount); `change_problems(current, next)` (an account's kind never changes).
- `meaning::digest` over meaning (version left out, order-free lists sorted, defaults equal),
  `diff`, `federation_changed`, `leases_changed`; `writes_for` and `propose` give the subjects
  a change is approved as (`set`, or the two-party `share`, `lease` and `trust`, whose subject
  names the other space as `peer` when the change concerns one: `share_peers`, `lease_peers`,
  `trust_peers`). `trust` is declared a trust write (never delegable); its subject's `peer` is the
  other platform's home space (`home-b@platform-b.example.test`), so both platforms' owners
  approve.
- `migrate`: today's stored instance records, in the flat or the reshaped layout, to the new
  form (`migrate`, `migrate_all`), and the one bundle that approves it all (`proposal`).
- Tools: `parse`, `validate`, `digest`, `diff`, `migration` (reads); `set`, `share`, `lease`,
  `trust`, `migrate` (writes, answering the subjects to propose).

## Deferred

- The route table's own rules (overlaps, longest prefix, reserved paths) are `web.routes`'; a
  lent name's words are `spaces.names`'; capabilities' pins, placements and options are checked
  against declarations by `spaces.catalogue::resolve`.
- Capability-specific record checks the platform made (mail claims between tenants, the data
  store's name, CI ownership, publishing's repository rules) move with those capabilities.
- Today's provider fields (`backblaze`, `team_id`, `spaces`, ...) migrate as each capability's
  `options` unchanged; splitting them into `buckets.<provider>` waits for those crates.
