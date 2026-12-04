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
- `exchange`: the token exchange between platforms (RFC 8693). `Claims::new` (the assertion
  a source platform signs: `iss`, `aud`, `sub` the person, `act.sub` the app, `space`,
  `target`, `scope`, `iat`/`exp` from the `Env`, at most 5 minutes, a `jti` from the `Env`),
  `signing_input`, `sign(secret, kid, claims)` (ES256, RFC 6979, so no randomness; the host
  holds the secret), `public_key`, `read`; `check(request, Expect { audience, trusted, seen,
  shared }, now_ms) -> Verified`: a trusted issuer, a listed key, ES256, the signature, this
  platform as audience, in time, an unseen `jti`, a subject and an actor, the scope asked
  within the assertion's (never wider: `invalid_scope`) and narrowed to the tools shared;
  `issue` answers a 5-minute access token (`Exchanged`, kept by hash; no refresh token).
  With no trusted platform the exchange is refused as `unsupported_grant_type`: off by
  default, and off until the stand-up (open question 10).
- Randomness (`Pkce::new`, `new_state`, `token`, `ports`, a `jti`) comes from the `Env`.
- Tools, with fixtures: `metadata`, `register`, `console_client`, `authorize`, `token` (with
  `exchange` for the token exchange; refusals for the wrong audience, expiry, a replayed `jti`,
  an untrusted platform, scope widening, an unknown key, no actor), `callback`.

Ported from the platform's `pigeon_core::oauth` and `oauth` capability (its routes' checks
without their storage) and `pigeon-cli`'s `auth.rs` (its pure parts; the listener, the
browser and HTTP stay in the CLI).

## Deferred

- The token exchange is not advertised in `server_metadata` while it is off; the HTTP,
  keeping seen `jti`s and the signing key are the host's.
- Linking a client's service user to the person who allowed it, and the passkey sign-in on the
  authorize page, are the host's (with `identity.passkeys`).
