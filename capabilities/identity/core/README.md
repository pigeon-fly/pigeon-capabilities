# pigeon-identity

People and users (mapping.md, `users`: the user and link rules of `users.rs`; `console`: the
session rules of `session.rs`). Identity is platform-level: one sign-in and one set of
passkeys per person. The host keeps users, passkeys, links and sessions; this crate decides.

Component `identity`, layer 1 (Core). Depends on `kit` only; space roles are
`identity.membership`'s.

- `user`: `Kind` (`standard`, `service`, `site:<host>`, as text), `User`, `Caller`,
  `person_of` (a person, or the person a linked service user acts for); `name` (trimmed, 1 to
  64 characters, no control characters); `create` (only the platform's first person is an
  admin from the start; only a site user has a site binding); `admin_only`,
  `passkey_removal` (never the last), `role_change` (the last admin stays), `person_removal`
  (an admin's, never oneself, never the last admin); `initials`.
- `issue`: from `Env`'s randomness, an `Enrolment` (15 minutes, a site user's bound to its
  site) and `take` (one answer, `identity.expired`, whatever is wrong); a `LinkRequest`
  (15 minutes) and `approve_link` (only the person it names); `session_token`.
- `people`: the people list (persons oldest first, admins, passkeys, apps acting for them,
  unlinked service users counted); `Removal` and `removal_lines`.
- `session`: the console's session cookie (`__Host-pigeon_session`, `pgn_ss_` tokens), `fresh`
  (30 minutes idle, 8 hours at most, no future times), `sign_out`, `same_origin`,
  `json_content`, `bearer`, `admitted`.
- `propose`: the writes as subjects in the home space: `invite`, `bootstrap`, `link`,
  `unlink`, `remove`, `set_admin`, `remove_passkey` (each declared `trust`), and `rename`.
  None is delegable; the floor keeps every `identity` write the person's.
- Tools, with fixtures: `person_of`, `check_name`, `people`, `removal_lines`, `enrolment`,
  `enrol`, `link_request`, `session`, `session_token`, and the eight writes.
  `tests/trust.rs` runs the floor on them.

## Deferred

- The Directory's storage (its schema and the statements that delete a user's rows), the
  passkey ceremonies (`identity.passkeys`) and the OAuth token exchange (`identity.oauth`) are
  not here.
- The people list does not yet roll apps up by delegation grant (`approvals.grants`).
