//! `email.backfill`'s own problem codes.

use pigeon_kit::problem::Code;

/// A job is not well formed: its run id, space, account, source or limits.
pub const JOB: Code = Code::new("email.backfill.job");
/// A recorded state this version cannot read.
pub const STATE: Code = Code::new("email.backfill.state");
/// A mailbox's UIDVALIDITY changed: its cursor starts again (a notice, not a failure).
pub const UIDVALIDITY_CHANGED: Code = Code::new("email.backfill.uidvalidity_changed");
/// A mailbox the person chose is not in the listing (a notice).
pub const MISSING_MAILBOX: Code = Code::new("email.backfill.missing_mailbox");
/// The server or the export could not be listed or read, after retries: the run fails.
pub const SOURCE: Code = Code::new("email.backfill.source");
/// A message's bytes are not those its export's manifest names.
pub const CHECKSUM: Code = Code::new("email.backfill.checksum");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (JOB, "A job is not well formed."),
    (STATE, "A recorded state this version cannot read."),
    (
        UIDVALIDITY_CHANGED,
        "A mailbox's UIDVALIDITY changed: it is read again from its start.",
    ),
    (MISSING_MAILBOX, "A mailbox chosen is not on the server."),
    (
        SOURCE,
        "The server or the export could not be listed or read, after retries.",
    ),
    (
        CHECKSUM,
        "A message's bytes are not those the export's manifest names.",
    ),
];
