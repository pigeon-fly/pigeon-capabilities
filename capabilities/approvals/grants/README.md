# pigeon-approvals-grants

Delegation grants (design.md, "Delegation, generally"; "Delegation: agents deciding for you").
Component `approvals.grants`, layer 2. A DigitalOcean import grant is a preset
(`presets::digitalocean`); `presets::digitalocean_import` is the same grant over the hosted
`buckets.hydrate.start`'s job (its Spaces endpoint, bucket and account, the exact keys, a per-run
`max_bytes`), as the console offers it (plan.md B7).

- `Grant { id, person, space, delegate, allow: [Allow { address, limits, expose }],
  created_ms, expires_ms, uses_left, used, used_ms, revoked_ms, revoked_by, rules:
  Delegation }`. `Allow.address` is a `pigeon_policy::AddressPattern`; `limits` bound fields
  the write declares `delegable`, by dotted path: `Limit { max (a number or a size), equals
  (lists as sets), one_of, per_day }`; `expose` names publishing or sharing (otherwise never
  delegated). `Delegation { proposers (name patterns; empty: anyone but the delegate),
  self_approve (off), approvals_per_hour, hold (`15m` by default, 1 minute to 1 day), notify
  (each | daily | none) }`.
- `Grant::validate(now)` (a delegate, something allowed, each limit bounding something, at
  most 30 days, 1 to 1000 uses, a hold of 1 minute to 1 day, never an address covering the
  policy, grants, identity or trust between spaces), `validate_against(&Current)`, `usable`,
  `stands` (revoked, expired, delegate: what is checked again at run time), `now()` (its
  `GrantNow` for the executor), `covers`, `rules_refuse`.
- `check(grant, approver_id, &Approval, &Current, &Usage, &dyn Rules, now) -> Approver`: the
  owner's slot, `via` the grant, its `hold_ms` and the bars it lifts (`waives`: `expose`
  where an allow names it). Refusals: `approval.revoked`; `approval.grant` with `why`
  (expired, used_up, delegate, space, address, undeclared, limit, unbounded_spend,
  self_approve, proposer, rate); `approval.floor` (the fixed floor of `approvals/core`, more
  than the person alone, the policy's `[[floor]]`, nothing delegable). `Rules` is the host's
  own hook; it only adds refusals.
- `recheck(grant, approver_id, &Approval, &Current, &Usage, now)`: after the hold, the grant
  still stands and still covers it, within today's limits.
- `proposal(grant, proposer)`: the grant as a subject of the `grant` write (a trust change:
  the floor keeps it from every delegate; the default policy asks for the person's passkey).
  `take` (one use, after the decision), `revoke(grant, by, now)` (at once, by the person, who
  may be signed in without a passkey: it only narrows), `spend` (today's `per_day` totals),
  `lines` (the grant in words: allowed, how it runs, and apart, what is never allowed).
- Writes: `grant` (`create`, `update`, trust) and `revoke` (`revoke`, trust).
- As a `Pure` capability (`Grants`): `validate`, `check`, `recheck`, `describe`, `propose`,
  `preset`, `grant`, `revoke`.

Fixtures (`fixtures/tools`): today's DigitalOcean grant (`check-digitalocean`,
`preset-digitalocean`, `preset-digitalocean-refused`, `preset-digitalocean-import`), a delegated approve within limits
(`check-within-limits`), over limits (`check-over-cost`, `check-per-day`,
`check-unbounded-spend`), the floor (`check-floor-*`, `check-expose-*`,
`check-policy-floor`), the rules (`check-self-approve`, `check-proposer`, `check-rate`),
expiry, revocation and uses (`check-expired`, `check-revoked`, `check-used-up`,
`recheck-*`, `revoke*`), and the grant's own approval (`propose`, `validate-*`).
`tests/delegated.rs` runs it end to end through the record.

## Deferred

- Notices (`notify`) are the host's to send; the grant only keeps the choice.
- One delegate and one space per grant: a person delegating to several agents or spaces
  makes several grants.
