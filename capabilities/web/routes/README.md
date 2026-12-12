# pigeon-web-routes

Zones and routes: what answers at each host and path, and who may enter (design.md, "Zones
and routes: several domains, one table").

Component `web.routes`, layer 2 (Part).

- `compile(&Table) -> Result<Compiled, Problems>`: checks the table and compiles it per host
  (the data the plan installs with the space's Worker); `Compiled::notes` holds notes that
  refuse nothing (`web.routes.zone_unrouted`).
- `resolve(&Compiled, host, path) -> Resolved { answer, access }`: `Answer::Serve { site,
  mount, path }`, `Redirect { location, status, cache }`, `Console { path }`, `Forward { name,
  to, path }`, `Reserved { prefix }`, `NotFound`; `Access::Public`, `Access::Gate { rp_id }` or `Access::Passkey {
  private, allow, rp_id }`.
- `private_paths(&Compiled, site)` and `canonical(&Compiled, site)`: what a site's build needs
  (its private paths relative to its mount; its base URL on the primary zone).
- `shared_origin(&Compiled, scripted)`: `console.shared_origin_scripts`.
- Tools, with fixtures: `check`, `resolve`, `site_paths`, `shared_origin`.

Rules: the longest path wins; one host and path, one route (`routes.overlap`); a host
redirects or is served (`routes.redirect_and_serve`); `/.well-known/`, `/_pigeon/`, and the
console's path and `/api/` when it is mounted on a path, are reserved (`routes.reserved`,
`console.path_taken`); a redirect at `/` takes a whole host, one on a path takes that path
(and what is under it) of a host a site serves, before its mounts; either goes to an
`https://` URL, 301/302/307/308, never to a redirecting host or under itself; a private path sits on a served host (one host, one RP ID).

**The gate (breaking default).** Each zone, own or borrowed, has a `face`: `gate` (the
default) or `site`. Behind the gate, every path of the zone's hosts (served, redirected or
unrouted) resolves with `Access::Gate { rp_id }`: until the visitor has a session the Worker
refuses every path with the one empty 404 but the sign-in page, which lives at one fixed path,
`gate::PATH` (`/_pigeon/gate/`), on every name; private paths (`Access::Passkey`) and the
console stay as they are, and the gate's endpoints sit under the reserved `/_pigeon/`
(`gate::CHALLENGE`, `gate::VERIFY`, and for the first passkey `gate::ENROL_OPTIONS` and
`gate::ENROL`). A zone that serves its site publicly writes `face = "site"`. `gate` holds what
both a lender and a borrower answer, from no per-space input: `refused_page()` (the one
refusal: `404`, an empty body and the fixed `REFUSED_HEADERS`, `cache-control: no-store`,
`referrer-policy: no-referrer`, `x-content-type-options: nosniff`, `x-robots-tag: noindex`;
never a redirect, never `403` or `421`), `page()` (status 200, fixed headers, one HTML with no
inline script or style), its assets `script()` at `gate::JS` and `style()` at `gate::CSS`,
`page_for(method, path)` (`GET`/`HEAD` of `gate::PATH` the page, of an asset the asset,
anything else `refused_page()`), `is_page(method, path)`, `endpoint(method, path)`,
`challenge_options(host, bytes)` / `challenge(env, host)` (a fresh challenge, no
`allowCredentials`, so discoverable passkeys are used), `json_page(body)` (an endpoint's
answer), `refused()` (every failed verify or enrolment, a wrong, expired or used code
included), `SESSION_COOKIE`, `SESSION_ID_LEN`, `is_session_id` and `has_session` (a session
cookie whose value has a session id's shape: 43 base64url characters; a lender forwards on
nothing less); `session_cookie`, `cleared_cookie` and `session_value` set, end and read a
session. Every gate answer carries the fixed `gate::CSP` (`script-src 'self'`, `style-src
'self'`, nothing inline); a host sends it with exactly the crate's headers.

**Signing in.** Bookmark `https://<name>/_pigeon/gate/`. After a passkey verifies, the page
goes to the verification's `next` (the console's page, e.g. `/console/`), and the session
cookie lets the host's paths through. Every other sessionless request, on a lent name or a
name never given, is the same empty 404, which a browser shows as its own error page.

The page signs in with a passkey; behind "Have an enrolment code?" it takes a one-time code,
asks `ENROL_OPTIONS` for creation options, creates the passkey and posts it with the code to
`ENROL`, then reloads with the session set. Every failure shows the same "Not signed in.".

**The gate elsewhere.** A space may put its gate at another prefix under `/_pigeon/`
(`[gate] path` in its host settings): `gate::Paths` answers the page, its assets and endpoints
there (`Paths::default()` is `gate::PATH`, and the free functions are its). `prefix_problem`
refuses a prefix outside `/_pigeon/`, over 64 characters, without its trailing slash, with words
of anything but `a-z`, `0-9` and `-`, or under one of the Worker's own (`RESERVED`). The page
and its script name everything relative to the page, so they are the same bytes at every
prefix. `Paths::sign_in(next)` is the page with `?next=`; the script carries it to the
verification and the enrolment, and the host goes there after (`next_param`, checked by
`safe_next`: a path on this host, one leading `/`, no backslash, whitespace or control
character, at most 2048 characters; anything else is `/`).

**The owner on a public site (`handoff`).** A site host that is not one of the console's names
has no gate session (the passkey's relying party is the console's name). Its owner signs in
through the console: `handoff::SIGN_IN` (`/_pigeon/site/sign-in?next=`) sends to the console's
gate, going on to the console's `TICKET` for the site's host (`to_console`); signed in there, the
console sends back to the site's `SESSION` with a ticket (`to_site`), which the site trades once
for its own session (`SESSION_COOKIE`, `__Host-pigeon-site`, `SameSite=Lax`, 12 hours) and goes
to `next`. A ticket (`issue`, `open`) is signed with HMAC-SHA256 under a key the host derives from
its secret (`ticket_key`), and names a random id (the host spends it once), the site's host, the
person, `next` and its expiry (`TICKET_TTL_MS`, 60 s); `open` refuses it malformed, signed wrong,
late or for another host. `with_link` puts the 404 page's sign-in link at `MARKER` (a hidden
`<a data-pigeon-sign-in>`) or before `</body>`.

`Compiled::digest()`: the compiled table's digest, taken as `web.routes.compiled`: what a
plan's `upload_worker` names as `routes` and a Worker built with the table carries.

A space whose only zones are borrowed names (its id a lent name, `spaces.names::create`) is
planned with a borrowed primary: the one marked, else the first. Once it owns a zone, that zone
is primary (a borrowed name marked primary beside it is `web.routes.primary`) and the borrowed
name stays served as the space chooses: its site, or a redirect route.

Decided here: a second zone answers 404 until a route says otherwise (question 21); a private
path admits `members`, `visitor:<id>` and `group:<name>`, and people of a federated space are
invited as visitors (question 22).

## From the space's record (`spaces/core`)

`Table` deserializes from the record's own rows, so the mapping is one to one:

| Record | `Table` |
|---|---|
| `[[zone]] name, primary` | `zones: Vec<Zone { name, primary }>` |
| `[[borrow]] name` (a lease accepted) | `Zone { name, borrowed_for: Some(lease.for) }` |
| `[[route]] hosts, path, site` / `redirect = { to, keep_path, status }` | `routes: Vec<Route>` |
| `[[access]] hosts, path, allow` | `access: Vec<AccessRule>` |
| `[[lend]] name, to, for` (and optional `zone`, `until`) | `lends: Vec<Lend>` |
| `[capabilities."web.console"] options = { mount, subdomain \| path }` | `console: Option<ConsoleMount>` (absent: headless) |


## Deferred

- Mail (`Use::Mail`) routes nothing in the table: a lent name's mail (`<local>@<name>.<zone>`,
  its listed addresses) is routed by the lender's Email Routing to the lender's Worker, which
  hands it over (`spaces.names::LeaseTable::forward_mail`). A borrowed name lent for mail only
  is not noted as unrouted.
- Lease lookups beyond the table (the lender's lease store) are the host's; `Forward` names
  the borrower only.
