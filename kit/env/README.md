# pigeon-kit-env

Time and randomness are inputs (design.md, "`kit::env`"). Layer 0.

- `Env { now_ms, entropy }`: what a host gives every call. `Env::new`, `Env::test()`
  (2026-12-04T10:00:00Z, seed `00…01`), `Env::at(now_ms)`, `Env::from_fixture(now, seed)`,
  `with_now`, `after(Duration)`, `not_before(seen_ms)` (time never goes backwards in a run).
- `env.rng(label) -> ChaCha20Rng`: seeded with HMAC-SHA256(entropy, label), so labels never
  share a stream. `env.bytes::<N>(label)`, `env.below(label, bound)`.
- `Day` (UTC), `env.day_utc()`, `parse_date`, `parse_time` / `format_time` (RFC 3339),
  `parse_at("+16m", base)` for fixtures.
- `Duration` (`15m`, `30d`, `1h30m`; serialized as text, whole milliseconds also read),
  `parse_duration`; `later_of(a, b)`.

This crate alone may depend on `rand_chacha` and `rand_core` (without `getrandom`); deny.toml
and `cargo xtask check` hold that. The `Env`'s `Debug` never prints the entropy.

Fixture: `fixtures/rng-kit.env.test.txt` pins the RNG's output, so a change of scheme shows.

## Deferred

- Time zones per grant (design: "can come later if wanted").
