# pigeon-email-backfill

Imports a mailbox into the space: IMAP (gmail, fastmail, icloud, generic, Proton Mail Bridge)
or a Proton Mail export, message by message, resumable across versions.

Component `email.backfill`, layer 4 (Job), depending on `email`, `email.imap`,
`email.protonmail`, `content`, `content.archive`, `content.manifest` and `transfer`. One
importer where there were two: the Data Worker's `mail_backfill*` (the platform's run) and
`pigeon-cli`'s `mail-sync`. Nothing here does I/O; the host runs the effects.

- `JobSpec` (`job.json`, never a secret): `run`, `instance` (the space), `account`, `source`
  (`imap`: a preset, an optional host and port, the `selection` of mailboxes, and for Bridge
  the certificate's `pin`; or `export`: `export_id`, `root`, `shape`), `dry_run`,
  `max_message` (50 MiB unless set, at most 150 MiB), `max_minutes` and `max_messages`.
  `check`, `provider` (the platform's words: the preset, `proton`, or `imap` for generic),
  `endpoint`, `stop_at_ms`.
- `Backfill`, a `kit::machine::Machine` (snapshot schema 2; resumes 1 and 2; may idle 30 days).
  Effects: `connect` (the host logs in with the secret `password`, accepting only the pinned
  certificate for Bridge), `mail` (an `email.imap` request: `list`, `examine`, `search`,
  `size`), `files` and `read` (an export's listing pages and text files), `stage` (the host
  fetches the message in chunks, or reads the file, and hashes it), `head`, `put`
  (create-only, by SHA-256), `write` (a manifest part), `record` (status, checkpoint,
  report), and the kit's `checkpoint`, `sleep` and `progress`.
  - Each mailbox has a cursor (`Folder`: UIDVALIDITY, high-water UID, last UID, counts),
    ported from the platform's `FolderCursor` and `refresh_folders`. A changed UIDVALIDITY
    starts the mailbox again, with a notice (`email.backfill.uidvalidity_changed`); the space
    keeps one copy of each message by its SHA-256.
  - A mailbox left out (by the preset: junk, trash, labels covered by All Mail; by the
    person's choice; `\Noselect`; gone) gets one manifest line saying why, as the platform's.
  - A message: `size`, then `stage` (or a `too_large` line), `head`, `put` and its line
    (`message/rfc822`, kind `email`, its place: `mail:<provider>:<mailbox>`,
    `<uidvalidity>/<uid>` or `<export id>/<sha256 of the entry>`).
  - Retries: three tries, 2 s then 10 s apart, or the problem's own pause (2 minutes when
    throttled). A dropped session is opened again and the mailbox examined again before the
    retry. A refused password or certificate stops the run for the person; a message gone
    fails that message only; a mailbox that no longer opens is left out.
  - Stops, checkpointed: before the approved time ends, when the write budget would be
    spent (`budget_spent`), after `max_messages`.
  - Receipt: the content report, the provider, each mailbox's summary, the notices.
- Schema 1 (`migrate`): `{"from": "platform", "job", "run"}`, the Data Worker's run record
  (cursors, counts, manifest sequence, export offset; the sealed password is never read), or
  `{"from": "cli", "job", "cursors"}`, the CLI's `cursors` rows.
- Tools, with fixtures: `check`, `plan`, `runs` and `status` (read, for `console.toml`), and
  the write `start` (effects `create` and `spend`). Transcripts in `fixtures/runs` (the main
  path, a UIDVALIDITY change, retries, a refusal, a dry run of an export, a time stop, a
  budget stop) and `fixtures/snapshots` (the platform's and the CLI's state, and a run of
  this version).

## Deferred

- Attachments are not yet lines of their own: the platform's attachment lines and parse
  flags (`parse_failed`, `oversize_streamed`) wait for the host's parse (`email`'s `parse`
  and `stream`) to report them with `staged`.
- The platform's run-level checks at the end (a mailbox's expected count not reached marks
  the run incomplete) are not ported: the receipt shows expected and read per mailbox.
- Gmail's API, JMAP and Email Routing sources.
