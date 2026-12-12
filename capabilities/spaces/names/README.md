# pigeon-spaces-names

Lent subdomains: generated names, two-party leases, reserved labels (design.md, "Names: lending
a subdomain to another space").

Component `spaces.names`, layer 2 (Part). Depends on `spaces` (the record's `[[lend]]` and
`[[borrow]]` rows) and `web.routes` (labels, reserved labels, `Use`, borrowed zones).

- **Words** (`words/first.txt`, `words/second.txt`, `words/refused.txt`): 211 first words and
  171 second words of three to five letters, no names of people, places or brands, nothing
  offensive, no `rn`/`vv`; common compounds (`short-bread`, `blue-moon`) refused.
  `Words::check` holds the lists to it.
- **Generation**: `generate(&Env, &Taken, &Words) -> Result<String, Problems>`: `first-second`
  from `Env::rng("spaces.names.generate")`, one seed one name, retried on a clash; a zone with
  half its two-word names taken, or 64 clashes, gets `first-first-second`.
- **Taken**: `Taken::of(zone, lender, ledger, extra, today)`: reserved labels (`web.routes`'
  and `reserved::RESERVED`), `extra` (the platform's own, in its zone), every first-level label
  the lender's routes, private paths and console use, names it lends, and names in its
  `Ledger` kept aside for `REUSE_DAYS` (180). `check(label, &taken)` says why not.
- **Leases**: `propose(env, lender, borrower, ledger, offer, extra, words)` answers one
  `<lender>:spaces.names:lease` subject (`Approvers::BothSpaces`, `peer` the borrower, basis
  both records' digests and the ledger's) carrying the lease and its card's words. `grant`
  writes the lender's `[[lend]]` and the borrower's `[[borrow]]` (a rename puts the old name
  aside). `propose_end(End | Release, …)` answers the lender's `end` or the borrower's
  `release` (one passkey); `finish` removes both rows and puts the name aside; `expired` lists
  leases past their `until`, which the host finishes without a new approval.
- **A space named by its lent name**: `create(env, lender, &NewSpace { title, account },
  ledger, offer, extra, ids, words) -> Created { lease, terms, lender, borrower, subject }`
  generates a name against the lender's `Taken` (and no space's id, `ids`), and writes, in one
  step with the grant, the lender's `[[lend]]` and a new record whose `id` is the name, whose
  account is linked (its own) and whose only zone is the name it borrows (`[[borrow]]`). One
  `<lender>:spaces.names:create` subject (`Approvers::Person`, the lender's owner; at the
  stand-up the first one is applied like the initial set-up). The space adds a zone of its own
  later without its id changing (`spaces`' `change_problems`).
- **Mail on a lent name** (`for = ["mail"]`): one address at the name itself,
  `mail@<name>.<zone>` (and its `+tag` forms). Email Routing onboards the name as a mail domain
  of the lender's zone, which holds at most 30, its apex included when the lender receives
  mail there (`spaces.names.mail`). `lender_plan`'s `mail` (per name: Email Routing on for
  `<name>.<zone>`, the MX `route1..3.mx.cloudflare.net` and SPF it writes there, an explicit
  proxied `AAAA 100::` at the name, since an explicit record stops the wildcard covering it,
  and one literal rule, `mail@<name>.<zone>`, to the lender's Worker) and `mirrors` (per zone
  with a mail lease: `*.<zone>` MX and SPF equal to a lent name's, so a guessed name's MX and
  SPF answer alike). `LeaseTable::forward_mail(recipient, now_ms)` answers
  `Forward { to, domain, address, recipient }` only for `mail@` or `mail+tag@` a name lent for
  mail and unexpired; anything else, `NotFound`, as for a name never given. The lender's
  Worker then hands the raw message to the borrower's origin with its origin key
  (`email.receive::handover`). The borrower's `Limits` carry `mail` and its `address`;
  `check_borrower` refuses listing another local part on the name (`spaces.names.limit`).
- **Refusals**: a lent name never moves to another space (`spaces.names.transfer`) nor is lent
  onward (`spaces.names.onward`): `check_change(current, next)` for record edits.
- **No enumeration**: `lookup` and `leases_for` answer only a lease's lender and borrower;
  anyone else, and any name never given, expired or returned, gets the same
  `spaces.names.unknown`. The lender's Worker answers an unknown or expired name exactly as a
  gate lease without a session: the one refusal (below).
- **Plan inputs**: `lender_plan` (per lending zone a wildcard `AAAA 100::` proxied record and a
  `*.zone/*` route on the lender's Worker; the `LeaseTable`), `borrower_plan` (each borrowed
  name as a `web.routes::Zone` with `borrowed_for`, and its `Limits`), `check_borrower`.
  `LeaseTable::forward(host, method, path, now_ms)` is what the lender's Worker does
  (`forward_at` and `lend::answer_at` for a lender whose gate is at other `gate::Paths`);
  `plan::request_cookies` and `plan::set_cookie_passes` keep cookies apart.
- **The gate**: a lease's `face` is the borrower's `[[borrow]]`'s, `gate` by default.
  `LeaseTable::forward(host, method, path, session, now_ms)` answers `Refused` (the lender
  sends `web.routes::gate::refused_page()`: `404`, an empty body, fixed headers, for `GET` and
  `HEAD` alike) for a gate lease without a session and for every unknown, expired or
  never-given name, with or without one. `Gate` (the lender serves
  `web.routes::gate::page_for(method, path)`) is only `GET` or `HEAD` of the sign-in page at
  its one path, `gate::PATH` (`/_pigeon/gate/`), and its assets (`gate::JS`, `gate::CSS`), on
  every name under the zone, unknown ones included, with or without a session. `POST` to the
  gate's endpoints (`CHALLENGE`, `VERIFY`, `ENROL_OPTIONS`, `ENROL`) is `GateEndpoint`
  (forwarded to the borrower) for a gate lease and `GateDecoy` (the lender's fresh challenge,
  or its one refusal for `verify`, `enrol_options` and `enrol`) otherwise. With a session
  cookie of a session id's shape (`gate::has_session`) a gate lease is `Forward`ed, and the
  borrower checks it. Only a `site` lease shows that it exists (and answers `Refused` for a
  method it does not carry). No redirect anywhere; DNS keeps its wildcard, so a name never
  given resolves as a lent one.
- `stand_in::borrowers(lender, held)` and `stand_in::lender(borrower, lender, name, uses)`:
  the other side of a lease when a host of one space cannot read the other record, each
  stand-in holding only its half (a `[[borrow]]` of the lent host with the lease's face; the
  lender's primary zone and one `[[lend]]` row). Refused as `spaces.names.peer`.
- **The lending protocol, v1** (`lend`): `leases(lender, borrowers, today, origin)` is the
  lease table the lender's Worker reads (`lender_plan`'s table and each lease's origin);
  `answer`/`answer_for` and `mail` are what that Worker does for a request or a message under a
  lending zone; `Lender` signs the forwarded request with Ed25519 (`Signed`: method, lent host,
  path, time, the body's SHA-256, and a handover's envelope) and the borrower checks it against
  the name and key it pins (`Pinned`, `verify`: one refusal for every failure); cookies and
  `X-Pigeon-*` headers are kept apart both ways (`request_headers`, `response_headers`);
  `answer_for` forwards a gate lease only with a session cookie of a session id's shape or a
  `Bearer` proposer key of its shape (`is_proposer_key`: `pgp_` or `wbp_` and 43 base64url
  characters), so nothing else is answered differently for a lease than for a name never
  given; `Proxy::back` reads what the origin answers (a gate lease's empty `404` or failure becomes
  the lender's own refusal, an endpoint's `401` its own `gate::refused()`); every refusal and
  gate endpoint answer waits for `MIN_REFUSAL_MS` (250 ms) from the request's arrival
  (`refusal_wait_ms`), so its time does not tell a forwarded refusal from a local one;
  `lent_recipient` tells mail for a lent name from the zone's own, `copy_to` fills a lease's copy.
- Tools, with fixtures: `generate`, `check`, `lookup`, `leases`, `lender_plan`,
  `borrower_plan`, `forward`, `forward_mail`, `check_change`; writes `create`, `lease`, `end`,
  `release`.

Decided here: forwarded traffic (question 19) and the words (question 20); see design.md.

## Deferred

- **What mail on a lent name still leaks** (not fixable with the provider alone): the
  provider's SMTP answers for an onboarded subdomain and an unknown one likely differ, so a
  name lent for mail can be found by guessing, where a name lent for the web only cannot. The
  DNS does not tell them apart: the name's MX and SPF equal the zone's `*.<zone>` mirrors, the
  provider writes no DKIM key for a subdomain, and `*.<name>.<zone>` mirrors the zone's
  wildcard (AAAA, MX, SPF), so a child of a lent name answers as a child of a guess. The later
  fix: an MX of the lender's own behind the wildcard, receiving every name's mail alike.
- Leases across platforms stay refused (`spaces.names.peer`), even to a platform the home
  space trusts: a lent name would be served by another platform's Worker, which the
  forwarding here cannot reach. Revisit with open question 10 at the stand-up.
- Running the ledger, the expiry sweep and the Workers is the host's, at the stand-up.
