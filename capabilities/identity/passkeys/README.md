# pigeon-identity-passkeys

Passkeys per domain: credentials by RP ID, exact origin checks and WebAuthn verification
(ES256).

Component `identity.passkeys`, layer 2 (Part).

- `RelyingParty { id, name, origins }`: one per console domain (`RelyingParty::for_console(
  "example.test", "https://console.example.test")`); `check_origin` matches **exactly**.
- `Known { parties, credentials }`: every relying party and every person's credentials across
  them. `for_assertion(id, origin, person)` finds the credential and requires its relying party
  to list the origin; `allow(person, rp_id)` and `enrolled(person, rp_id)`.
- `register(&Registration, challenge, &RelyingParty, person) -> Credential` and
  `assert(&Assertion, &Credential, challenge, &RelyingParty) -> Verified`: ES256 only, user
  present and verified, the RP ID's hash, the counter (a clone is refused), the signature
  (`p256`).
- `issue(&Env, purpose) -> Challenge` and `redeem(&mut Option<Challenge>, purpose, now)`: a
  challenge for one purpose, used once within `CHALLENGE_TTL_MS` (5 minutes).
- `write_digest(action, person, target, change, anchor)` and `purpose(action, &digest)`: what a
  passkey-bound write binds (`console:write:<action>:v1:…`); `value_hash` for a secret's value.
- `approve_remote_purpose(person, platform, space, proposal, plan)` and
  `proposer_purpose(person, &ProposerBinding)`: the owner's ceremonies across platforms, an
  approval (`approve-remote`) and a proposer key (`proposer-remote`: the platform, space, key
  hash, label, expiry and revoke), so neither's challenge answers the other.
- `request_options` and `creation_options`: the browser's ceremony options.
- `enrol`: a space's first passkey is enrolled with a one-time code (`enrol_code(random, now)`:
  160 bits in base32, shown in groups of four; only `<sha256>:<expiry>` is kept, read back by
  `enrol_secret`; `code_hash` of what is typed; `ENROL_TTL_MS`, 30 minutes).
- `domain`: a passkey on another console name (plan.md L4). `domain_purpose(person, space,
  rp_id)` binds the approval on the name signed in on; `approve` checks it (the name one of
  those allowed and not this one, the assertion by one of the person's passkeys); `grant`
  turns it into a one-time code bound to the person and the name, kept by its hash for
  `DOMAIN_GRANT_TTL_MS` (5 minutes); `open_grant`, `grant_purpose`, `enrol_with` and `spend`
  enrol the new passkey on that name, once.
- Tools, with fixtures: `relying_party`, `challenge`, `redeem`, `register`, `verify`, `bind`.

## Rules

- **One RP ID per console domain** (open question 18, decided): turning a console on enrols a
  passkey for its domain, approved with one the person already has. No Related Origin
  Requests list.
- **Approvals are bound to the person and the digest, not a domain**: any of the person's
  credentials answers, on its own domain's console.
- **Origins are exact**: a page on a lent subdomain (`rough-pear.example.test`) cannot answer
  for its parent's RP ID (`example.test`), though WebAuthn would let a browser try.

The fixtures' keys and signatures were made with a fixed test key. Lineage: `docs/lineage.md`.

## Deferred

- Storing credentials and challenges, and the ceremony pages' I/O, are the host's.
- Attestation is not read: the browser's `getPublicKey()` gives the key.
