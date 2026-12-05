# pigeon-email-receive

Receives the space's mail from Email Routing: listed addresses and the catch-all, forwarding,
storing each message as content, large messages and reparsing.

Component `email.receive`, layer 2 (Part), depending on `email`, `content`,
`content.manifest` and `transfer`. Ported from the Data Worker's `mail.rs`, `mail_large.rs`,
`mail_large_mime.rs` and `mail_reparse.rs`, and the platform's `capabilities/email.rs` and
`datastore::EmailConfig`. Nothing here does I/O: the space's Worker (the catch-all rule's
target) reads the envelope and bytes, and runs the writes and effects. Placement: inline.

- Options (`capabilities."email.receive".options`), each a plain `OptionSpec`
  (`option_specs()`): `domain` (optional; the space's primary zone), `addresses` (local
  parts), `catch_all` (default on), `forward_to` (optional, one destination), `forward_scope`
  (`listed` or `all`, default `listed`). `Settings::from_options(&Value) -> Result<Settings,
  Problems>` checks them, then the rules across them: `email.receive.address` (invalid,
  twice, `catch-all`), `.destination`, `.self_forward` (a destination on the receiving
  domain), `.forward_nothing` (scope `listed`, nothing listed), `.receives_nothing` (nothing
  listed, catch-all off), `.domain`. `Settings::problems(primary_zone)` checks
  self-forwarding against the primary zone too; `domain_or`, `destinations`, `to_options`.
- `decide(Option<&Settings>, &Context { space, primary_zone, verified }, &Envelope { from,
  to, size, loop_marks }) -> Decision`: `reject { code, reason }` (`not_set_up`, `empty`,
  `too_large` over 25 MiB, `unknown_address` with the catch-all off; reasons safe to send),
  or `accept { domain, mailbox, to, path, forward, looped, why }`. The mailbox is the listed
  local part (any case, `+tag` dropped) or `catch-all`. No forward when there is no
  destination, the message carries this space's `X-Pigeon-Data` (a loop), the destination is
  the recipient or on the receiving domain, the mail is the catch-all's with scope `listed`,
  or Email Routing has not verified the destination. A forward carries `X-Pigeon-Data:
  <space>`. `path` is `buffered` up to 8 MiB, else `large`.
- `handover(Option<&Settings>, &Context, &Handover { from, to, domain }, raw) -> Decision`: a
  message a lender's Worker handed over for a lent name (`spaces.names`), raw, over HTTPS with
  the borrower's origin key, which the host checks first. It takes the same path as one from
  Email Routing (`decide`): the domain is the lent name's, the size the raw bytes', the loop
  marks read from its header section (`loop_marks`). Only `mail@` and `mail+tag@` the lent name
  (`LENT_LOCAL`) is received, in the `mail` mailbox; any other recipient is
  `unknown_address`, the words for a name never given. Then `store` as for any message.
- `store::store(&Arrival, raw, &Held) -> (Plan, Vec<Blob>)` (and `plan`/`plan_with` for a
  parse put together elsewhere): the raw bytes at `blobs/sha256/…` create-only, the HTML and
  files by their own SHA-256, `derived/<id>/text.txt` and `derived/<id>/message.json`; one
  `content.manifest` line for the message (account: the domain; bucket
  `mail:email_routing:<mailbox>`; key `<recipient>/<sha256>`, so a duplicate delivery to one
  address is one sighting) and a member line per file; the index's `Record` (fingerprint,
  Message-ID key, Email Routing's SPF/DKIM/DMARC, parse warnings). Dedupe is `content`'s
  decision on the SHA-256 against what the space holds (`Held`, from `HEAD`s). A message that
  does not parse is kept, never bounced: its line and record carry `email.not_mime` or
  `email.empty`. `delivery` and `forward_error` record the forward's outcome without the
  address; `log_line`. Where a host keeps the index: `record_key`, `line_key`,
  `delivery_key`; each object's `What::content_type`, its SHA-256 under `SHA256_META`.
- `Large`, a `kit::machine::Machine` (snapshot schema 1): effects `stage` (stream into
  scratch chunks, hashing), `checkpoint`, `head`, `publish` (create-only, in 16 MiB parts),
  `read` (range reads for `email`'s `MimeWalk` and the text), `extract` (the host decodes a
  part's range and publishes it by SHA-256), `write` (derived objects, lines, record),
  `cleanup`. Started with `held`, it is a large message's reparse. A failure cleans the
  scratch and rejects for now (`not_stored`), so Email Routing tries again. `chunk_key` and
  `staged_reads` name the scratch chunks and the reads a range of them takes.
- `reparse::page(after, items) -> PagePlan` (four a page: parse, buffered or large, or skip
  as `missing`, `mismatched`, `over_limit`; `next`) and `reparse(item_id, raw, source, held)`
  (the derived writes only; no line, no forward).
- Tools, with fixtures: read `status`, `addresses`, `decide`, `handover`, `store`, `reparse_plan`;
  writes `addresses_set` and `forward_set` (update), `destination_add` (create, expose: it
  sends mail outward), `reparse` (update). `console.toml`: the receiving panel and the
  addresses table.

## Deviations

- The record's nested `data.email.forward` (`to`, `scope`, per-address forwards) is flat
  here: one destination, `forward_to` and `forward_scope`. Per-address destinations and
  recipient mailboxes (`recipient_mailboxes`, `forward.skip`) are not carried.
- With the catch-all off, mail to an address that is not listed is rejected; the platform
  always stored it in `catch-all`.
- The platform's D1 rows (`items`, `emails`, `sightings`, `email_deliveries`) are a
  manifest line per message and file and one `Record`; the message's parsed form is a
  derived object.

## Deferred

- `content.manifest`'s `MailLocation` has no variant for a routed message: a received
  message's line has no `mail` origin; its mailbox is in the bucket name.
- BLAKE3 (`blake3` in lines) waits for a pure BLAKE3 in the workspace.
- Email Routing's settings, MX, SPF, DKIM, the catch-all rule and destination verification
  are `spaces.plan`'s steps; this crate's options are what they read.
