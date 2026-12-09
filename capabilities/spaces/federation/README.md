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
- `Rules { direction, across_platforms }`: `home_to_linked` (default, today's rule) or `any`
  (open question 9); `across_platforms` is false by default and stays so until the stand-up
  (open question 10).
- `platform`: calls across platforms, built pure and off. `permitted_out(call, caller, source,
  home, access, rules) -> Outbound` (the home space's `[[trust]]` for the platform, an exact
  role in the source, its `[[accept]]` naming `id@platform`, the person, the app by name and
  the tool; `Outbound::claims(env, issuer)` is what the host signs). `exchange(request, home,
  destination, incoming, rules, now_ms) -> Verified` (the assertion checked in full by
  `identity.oauth::exchange::check` against the home space's trusted platforms, then the
  destination's `[[share]]` for `space@platform`, the person as that platform names them and
  the app by name; scope narrowed to what is shared). `permitted_in(call, token, home,
  destination, tool, rules, now_ms) -> Permit { via: platform }` on every call: the token
  live, the trust still there, the tool read and shareable, in the token's scope and still
  shared. `*` grants never cross platforms; the direction rule is within one platform.
  `approval_out(home, platform, rules)` and `approval_in(jwt, home, incoming, rules, now_ms)`:
  an approval across platforms. `proposer_out(home, platform, rules)` (the trusted platform's
  issuer a proposer key is signed for) and `proposer_in(jwt, home, incoming, rules, now_ms) ->
  identity.oauth::proposer::Verified`: a proposer key (its hash) issued or revoked across
  platforms, checked against the home space's trust. Whether the person may issue keys is the
  host's, as for approvals: the owner of `space@platform` among its approvers
  (`HostSettings::approves`).
- Tools: `permitted`, `permitted_out`, `exchange`, `permitted_in`, `reach`.

Peers are addressed by a space's id, never by a zone: a space whose id is its lent name
(`spaces.names::create`) is called and permitted as `rough-pear` before and after it adopts a
zone of its own, and nothing here derives an address, a permit or an audience from a zone
(`lent-name-peer`, `lent-name-by-zone`).

Refusals use kit's `federation.*` codes: `not_granted`, `not_member`, `not_shareable`, `app`,
`unknown_space`, `platform`.

Fixtures (`fixtures/tools`) port the platform's canary (`tests/smoke/federation.rs`): a missing
grant on either side, a revoke on either side, an app outside the grant, all-apps grants and
unregistered apps, another person, a demoted member, an admin without an exact role, the
reverse direction, writes never shared. Across platforms (`platform-*`): off, untrusted, no
trust at all, the wrong audience, expired, a replayed `jti`, scope widening, `*` grants, another
space, a revoked trust or share, a tool outside the token's scope, writes; and
`tests/platform.rs` runs both sides end to end with a fixture key.

## Deferred

- Calls across platforms are off (`federation.platform`) until the stand-up decides open
  question 10. `reach` lists this platform's spaces only; another platform's offers would come
  over the network. Revocation is by re-reading records on every call and five-minute tokens;
  telling the other platform of a revoke is the host's.
- The audit record's home is `approvals.audit`; `Permit` carries its fields.
