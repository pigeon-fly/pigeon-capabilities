# pigeon-email-imap

IMAP, sans-I/O: read-only requests as bytes, responses as replies, mailbox names, and the
gmail, fastmail, icloud and generic presets.

Component `email.imap`, layer 2 (Provider, protocol), depending on `email`. One parser where
there were three: `pigeon-cli`'s `mail-sync` (`proto.rs`, the driver of `session.rs`), the
platform's `ingest/mail_backfill/imap.rs` and the Data Worker's `mail_backfill_imap.rs`. The
host owns the socket and TLS; nothing here does I/O.

- `Request` (`start_tls`, `capability`, `login`, `list`, `examine`, `search`, `size`,
  `fetch`, `logout`) and `render(request, tag, password)`: read-only by construction
  (`EXAMINE`, `BODY.PEEK`; nothing stores, copies, moves, expunges or deletes). A UID search
  is at most `UID_WINDOW` (1,024) UIDs; a fetch at most `CHUNK_BYTES` (1 MiB). The password
  is the host's secret, never in a request, a reply or a snapshot.
- `ResponseReader` (bounded lines and literals, a literal refused from its `{n}` before it is
  read), `parse` (status codes, `LIST`, `SEARCH`, `FETCH` with literals before or after `UID`,
  `CAPABILITY`).
- `Session`: `greeting(bytes)`, `send(request, password) -> bytes`, `receive(bytes) ->
  Option<Reply>`. Replies: `Greeted`, `Done`, `Capabilities`, `Listed { mailboxes }`,
  `Examined { exists, uid_validity, uid_next }`, `Found { uids }`, `Sized`, `Fetched`.
  Bounds: a `LIST` answer 4 MiB and 16,384 responses, any other 16 MiB.
- Problems (`codes`), each with its next step: `transient` and `closed` (a new connection),
  `throttled` (`[LIMIT]`, `[UNAVAILABLE]`, "too many": retry in 2 minutes), `auth` and `tls`
  (the person), `not_selected` (examine again), `mailbox`, `disappeared` (that message only),
  `protocol` (stop), `request`, `preset`. `needs_reconnect`, `for_the_person`.
- `names`: `decode_name` / `encode_name` (modified UTF-7), `mailbox(entry)` (the platform's
  rules: printable ASCII within 1 KiB, `INBOX` canonical, `\Noselect` and `\NonExistent` kept
  as the skip reason), `rejection(text, fallback)`.
- `presets/*.toml` and `Preset`: host, port, TLS (`implicit` or `starttls`), login and
  password hints (app passwords), the special-use names for servers that do not advertise
  them, `skip_special_use` (junk and trash), and `all_mail` (Gmail: `[Gmail]/All Mail` is
  `\All` and holds every labelled message once). `Preset::plan(listing, selection)` marks
  what is not read: `excluded`, `covered` (by All Mail), `not_chosen`; chosen names the
  listing lacks come back as `missing`. `parse_preset` reads a provider crate's own (Bridge).
- Tools, with fixtures: `render`, `exchange`, `presets`, `plan`, `name`; transcripts in
  `fixtures/sessions`.

## Deferred

- `IDLE`, `CONDSTORE`/`QRESYNC` and Gmail's `X-GM-*` extensions: an import reads by UID
  windows, which every server supports.
- `UTF8=ACCEPT`: names are modified UTF-7, as every preset's server sends them by default.
