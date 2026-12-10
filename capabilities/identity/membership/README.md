# pigeon-identity-membership

Who belongs to a space, and with which role: the roles `spaces.federation::permitted` and
`reach` ask.

Component `identity.membership`, layer 2 (Part).

- `Role` (`viewer` < `operator` < `owner`), `Role::needed_for(access)`.
- `Access { person, admin, roles, home, spaces }`: `check`, `role`, `exact_role` (an admin's
  implied role left out, for calls across spaces), `visible`, `may_manage`, `concerned`.
- `member_change` (the last owner stays one unless the platform has an admin), `parse_setting`.
- Tools: `check`, `visible`, `member_change` (fixtures in `fixtures/tools`).

## Deferred

- `write_need` and `tool_need` (which console write or tool needs which role) go with the
  console and the policy, from declarations' access.
