Fixtures for this crate: see kit/fixtures for the formats. Every transcript is made up.

- `tools/`: `render`, `exchange`, `presets`, `plan` (gmail, fastmail, chosen, unknown) and
  `name`.
- `sessions/`: IMAP transcripts replayed through `Session`, a few bytes at a time
  (`tests/sessions.rs`): a login and logout, a refused and a throttled login, PREAUTH, a
  listing with literal and UTF-7 names, a bad name, EXAMINE / SEARCH / SIZE / FETCH ranges, a
  mailbox without UIDVALIDITY, fetch refusals (incomplete, disappeared, throttled, oversized
  literal), BYE, an out-of-range search and STARTTLS.
