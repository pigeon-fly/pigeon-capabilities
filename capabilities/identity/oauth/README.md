# pigeon-identity-oauth

OAuth for the platform and its clients: metadata, PKCE, redirect checks, codes and tokens, and
a client per console origin.

Component `identity.oauth`, layer 2 (Part).

- `server`: `server_metadata`, `resource_metadata`, `www_authenticate`; `register(body)`
  (RFC 7591: HTTPS or loopback redirects, a cleaned name); `authorize(client, query)` (the
  redirect matched **exactly**, the code response type, PKCE S256 only); `grant_code`;
  `grant(form)` and `check_code` / `check_refresh` (one use, in time, same client and redirect,
  the verifier); `issue_pair`; tokens and codes kept as `hash`es; `issued_days`;
  `error_body` (the RFC 6749 word is the code's last part).
- `client`: `parse_metadata` (S256 required, HTTPS endpoints), the CLI's loopback
  `callback`, `ports` and `loopback_redirect`, `registration_body`; `ConsoleClient::new(origin,
  mount)`: one client per console origin, with one redirect, `<origin><mount>callback`.
- `urls`: `url_allowed`, `normalize_host`, `origin_of`, `encode`, `decode`, `parse_query`,
  `authorize_url`.
- Randomness (`Pkce::new`, `new_state`, `token`, `ports`) comes from the `Env`.
- Tools, with fixtures: `metadata`, `register`, `console_client`, `authorize`, `token`,
  `callback`.

Ported from the platform's `pigeon_core::oauth` and `oauth` capability (its routes' checks
without their storage) and `pigeon-cli`'s `auth.rs` (its pure parts; the listener, the
browser and HTTP stay in the CLI).

## Deferred

- The token exchange between platforms (RFC 8693) is phase 8's: `grant` refuses its grant
  type with `identity.oauth.unsupported_grant_type`.
- Linking a client's service user to the person who allowed it, and the passkey sign-in on the
  authorize page, are the host's (with `identity.passkeys`).
