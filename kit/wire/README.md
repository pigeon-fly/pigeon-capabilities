# pigeon-kit-wire

The contract between Workers (design.md, "`kit::wire`"). Layer 0.

Contract 2 (`CONTRACT = 2`; `accepts(v)` is true for 1 and 2):

- `Manifest { contract, worker, commit, declarations: Vec<Declaration> }`: a Worker's offer;
  the host adds it with `Offer::with_remote`.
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
- `AnyManifest::{V1, V2}`: `parse(&Value)`, `worker()`.
- `wants(pattern, event)`: event subscription matching, ported.

Contract 1 (`v1`), ported from the platform's `caller.rs` and `wire.rs`:

- `v1::sign`, `sign_with_context` (with `Env`), `sign_at` (the platform's exact output),
  `verify`, `verify_for`: the `X-Pigeon-Caller` header, `wc1.` for a Worker context. Refusals
  are the same `wire.*` problems with the old reason (`token_expired`, …) in `data.reason`.
- `v1::Manifest`, `CapabilityManifest`, `ToolSpec`, `CallRequest`, `Answer`, `Failure`,
  `FailureKind`; `v1::into_answer` reads a contract 1 answer as a contract 2 one.

Fixtures: `fixtures/v2/*.json` (call, propose, manifest, both answers) are what this crate
writes, byte for byte; their tags were checked independently. `fixtures/v1/headers.json` holds
headers computed independently with the platform's algorithm; `sign_at` must reproduce them and
`verify_for` accept them.

## Deviations

- Contract 2 moves the signed caller from a header into the message and signs the whole
  canonical message rather than a body hash, so a host need not keep raw bytes.
- `WorkerContext.instance` is `space` in contract 2 (the v1 type keeps `instance`).
- Contract 1 sections, secrets and wants in a manifest are read as data (`Value`), not typed.

## Deferred

- `fetch`, `events` and `secret` ops in contract 2 (P1, with the host).
- Replay defence beyond the one-minute window (none planned: bindings are private).
