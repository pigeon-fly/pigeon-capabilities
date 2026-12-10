# pigeon-kit-wire

The contract between Workers (design.md, "`kit::wire`"). Layer 0.

Contract 2 (`CONTRACT = 2`; `accepts(v)` is true for 2 only):

- `Manifest { contract, worker, commit, declarations: Vec<Declaration> }`: a Worker's offer;
  the host adds it with `Offer::with_remote`. `Manifest::parse(&Value)` refuses any other
  contract (`wire.contract`).
- `Call { to: Address, args, caller: Signed }` and `Propose { subjects: Vec<Subject>, caller }`,
  both `Message`s (`OP` = `call`, `propose`).
- `Signed { caller, iat, exp, nonce, context: Option<WorkerContext>, tag }` travels inside the
  message. `WorkerContext { version, recipient, space }`; `space()`, `check_space`,
  `require_space`.
- `seal(key, &Env, caller, context, &mut msg)`: tag = base64url-no-pad of HMAC-SHA256(key,
  `"pigeon-wire-v2\n" + OP + "\n" + canonical(msg with caller.tag = "")`), good for
  `MAX_AGE_MS` (one minute), `SKEW_MS` allowed. The nonce comes from `Env`.
- `open(key, &msg, now_ms, recipient)`: refusals are `wire.missing`, `wire.malformed`,
  `wire.bad_signature`, `wire.expired`, `wire.from_the_future`, `wire.bad_context`,
  `wire.wrong_recipient` (also: a context this receiver cannot check).
- `Answer { result: Result<Value, Problems> }`: `{"ok": v}` or `{"problems": [...]}`; `ok`,
  `refused`, `decode::<T>()`.
- `wants(pattern, event)`: event subscription matching.

Fixtures: `fixtures/v2/*.json` (call, propose, manifest, both answers) are what this crate
writes, byte for byte; their tags were checked independently.

## Design

- The signed caller travels inside the message, and the tag covers the whole canonical message
  rather than a body hash, so a host need not keep raw bytes.

## Deferred

- `fetch`, `events` and `secret` ops in contract 2 (P1, with the host).
- Replay defence beyond the one-minute window (none planned: bindings are private).
