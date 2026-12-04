# pigeon-email-protonmail

Proton Mail: Bridge as an IMAP preset with a pinned certificate, Proton's labels, and the .eml
export.

Component `email.protonmail`, layer 2 (Provider), depending on `email` and `email.imap`.
Nothing here does I/O: the host owns Bridge's socket and TLS, and lists and reads an export's
files.

- `bridge`: `presets/bridge.toml` (read by `email.imap`'s `parse_preset`): STARTTLS on
  127.0.0.1:1143, All Mail as `\All`, Spam and Trash left out, Proton's mailbox names given
  their special use. `endpoint(host, port)` refuses any host but loopback
  (`email.protonmail.host`). `Pin` (`of_pem`, `check(der)`) accepts exactly the pinned
  certificate by SHA-256 (`email.protonmail.pin`, which asks the person); `fingerprint` shows
  it as Bridge does. Ported from `pigeon-cli`'s `mail-sync` and `mail-import.py`.
- `labels`: Proton's system label IDs (0 Inbox … 16 Snoozed), `labels.json` (type 1 labels,
  type 3 folders), the mailbox Bridge shows for each (`Folders/…`, `Labels/…`), and
  `Labels::place(ids)`: a message's folder (a custom one before a system one; All Mail when
  it has none), its special use and its labels.
- `export`: `plan(files)` reads a listing (a directory, or a zip's entries, a single top
  directory allowed) as one of three shapes: `proton` (`<id>.eml` with
  `<id>.metadata.json`, and `labels.json`), `tree` (the directory is the mailbox; `INBOX` at
  the top) or `manifest` (the platform's `manifest.jsonl`). Every path is checked first
  (`safe_path`: relative, at most 512 bytes, no control characters, backslashes, or empty,
  `.` or `..` parts). `Metadata::parse`, `manifest_entries(text, offset, previous)` (whole
  lines only, sorted, the Data Worker's `valid_export_entry`), `export_id(prefix)`.
- Tools, with fixtures: `bridge`, `pin`, `labels`, `plan`, `metadata`, `manifest`.

## Deferred

- A zip is listed and read by the host; this crate does not open one.
- Proton's encrypted export (PGP) is not read: the export must be the decrypted `.eml` one.
