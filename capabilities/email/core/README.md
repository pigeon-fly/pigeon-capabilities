# pigeon-email

Mail as pigeon keeps it: messages, sources, mailboxes, addresses, MIME parsing and dedupe keys.

Component `email`, layer 1 (Core), depending on `content`. Ported whole from the platform's
`pigeon-email` (`src/email`: `lib.rs`, `parse.rs`, `stream.rs`), wire names kept, so a
message the platform stored reads.

- `message`: `Message` (schema 1), `Source` (Email Routing, IMAP, Proton export, Gmail, JMAP,
  upload), `Address::new`, `Header`, `Attachment`, `Signals`, `Taxonomy`, `ContentRef`,
  `participants()`.
- `mime::parse(raw, source) -> Parsed { message, blobs, warnings }` on mail-parser 1;
  refusals are `email.empty` and `email.not_mime`. Warnings are stable damage classes, never
  header values or text.
- `stream`: `MimeWalk` (the range walk for a message too large to parse whole; saves as JSON
  between reads) and `Decode` (base64 and quoted-printable across reads).
- `mailbox`: `Mailbox { raw, name, special_use, skip }`, `special_use(flag)`, `Skip`
  (`noselect`, `nonexistent`, `disappeared`, `excluded`, `covered`, `not_chosen`),
  `valid_mailbox_name`, `INBOX`.
- `keys`: `place(provider, source) -> Place` (the sighting `mail:<provider>:<raw mailbox>` at
  `<uid_validity>/<uid>` or `<export id>/<sha256 of entry>`, as the Data Worker's manifest
  writes it), `folder_place`, `message_id_key` (a hint; dedupe is by the raw bytes' SHA-256,
  `content`'s blob), `valid_account`, `check_account`.
- Tools, with fixtures: `parse`, `address`, `place`.

## Deferred

- The manifest line for a message is `email.backfill`'s: a core may not depend on
  `content.manifest` (a part). `Place` carries every field the line's origin needs.
- Receiving (Email Routing, `data-worker/mail.rs`) is `email/receive`, a later phase.
- `ingest/mail_digest.rs` (BLAKE3 over a stream) waits for a pure BLAKE3 in the workspace.
