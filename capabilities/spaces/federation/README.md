# pigeon-spaces-federation

Calls across spaces: who may reach which tool.

Component `spaces.federation`, layer 2 (Part). Depends on `spaces` (the record's `share` and
`accept`) and `identity.membership` (roles).

The platform's `mcp-federation` decision (`federation.rs`: `permitted`, `Available::load`) with
the I/O removed. The host reads both records and the person's memberships on every call; this
crate decides; the host dispatches in the destination's scope and logs the `Permit`.

- `permitted(call, caller, source, destination, access, tool, rules) -> Result<Permit, Problems>`:
  one addressed call. A local call needs the role for the tool's access. A call into a peer
  needs a read-and-shareable tool, the same person with an exact role (viewer or above) on both
  sides, the destination's `[[share]]` and the source's `[[accept]]` naming the person, the app
  (`*`: apps the person registered) and the tool, and the direction `Rules` allow.
- `reach(caller, source, peers, access, offers, rules) -> Reach`: every space and tool the
  connection may call (replaces `federated_instances`).
- `Rules { direction }`: `home_to_linked` (default, today's rule) or `any` (open question 9).

Refusals use kit's `federation.*` codes: `not_granted`, `not_member`, `not_shareable`, `app`,
`unknown_space`, `platform`.

Fixtures (`fixtures/tools`) port the platform's canary (`tests/smoke/federation.rs`): a missing
grant on either side, a revoke on either side, an app outside the grant, all-apps grants and
unregistered apps, another person, a demoted member, an admin without an exact role, the
reverse direction, writes never shared.

## Deferred

- Calls to another platform (`SpaceRef` with a platform) are refused with `federation.platform`
  until open question 10 is settled.
- The audit record's home is `approvals.audit`; `Permit` carries its fields.
