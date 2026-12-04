# pigeon-approvals-grants

Delegation grants, generally (design.md, "Delegation, generally"). Component
`approvals.grants`, layer 2. Ported from the platform's `pigeon_core::approval_grant`, which
allowed one hard-coded DigitalOcean shape; that grant is now a fixture
(`fixtures/tools/check-digitalocean.toml`).

- `Grant { id, person, space, delegate, allow: [Allow { address, limits }], created_ms,
  expires_ms, uses_left, used, revoked_ms, revoked_by, rules }`. `Allow.address` is a
  `pigeon_policy::AddressPattern`; `limits` bound fields the write declares `delegable`, by
  dotted path: `Limit { max (a number or a size), equals (lists as sets), one_of, per_day }`.
- `Grant::validate(now)` (a delegate, something allowed, each limit bounding something, at
  most 30 days, 1 to 1000 uses), `validate_against(&Current)` (each allow matches a delegable
  write; each limit names a declared delegable field), `usable`, `covers`.
- `check(grant, approver_id, &Approval, &Current, &Usage, &dyn Rules, now) -> Approver`: the
  owner's slot, `via` the grant; refusals `approval.revoked`, `approval.grant` (with `why`:
  expired, used_up, delegate, space, address, undeclared, limit) and `approval.floor`
  (destructive, sensitive, more than the person, nothing delegable).
- `take` (one use, after the decision), `revoke` (at once), `spend` (today's `per_day` totals),
  `lines` (the grant in words, with what is never allowed apart).
- As a `Pure` capability (`Grants`): `validate`, `check`, `describe`.

## Deferred

- Delegation's own rules (P6): proposers, `self_approve`, the hold, rates, notices, presets.
  They plug in through the `Rules` trait (`NoRules` today) and are kept in `Grant::rules`.
- The fixed floor as code in `approvals/core` (P6); here a write that is not
  `delegable_at_all()` is refused, which covers destructive, sensitive and multi-party writes.
