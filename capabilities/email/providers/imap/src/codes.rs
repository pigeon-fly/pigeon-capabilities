//! `email.imap`'s own problem codes. Each says what a host or the import does next: a
//! transient failure is retried on a new connection, a throttled one later, an auth failure
//! asks the person, and a protocol failure stops.

use pigeon_kit::problem::Code;
use pigeon_kit::{Next, Problem, Problems};

/// The connection dropped, timed out or answered `BYE`: a new connection may get past it.
pub const TRANSIENT: Code = Code::new("email.imap.transient");
/// The server asked to slow down (`[LIMIT]`, `[UNAVAILABLE]`, "too many"): retry later.
pub const THROTTLED: Code = Code::new("email.imap.throttled");
/// The server refused the login.
pub const AUTH: Code = Code::new("email.imap.auth");
/// The server answered something this client will not accept: stop.
pub const PROTOCOL: Code = Code::new("email.imap.protocol");
/// The session is closed or out of step: open a new one.
pub const CLOSED: Code = Code::new("email.imap.closed");
/// No mailbox is open: `EXAMINE` one first (after a new connection, again).
pub const NOT_SELECTED: Code = Code::new("email.imap.not_selected");
/// The mailbox could not be opened (gone, or not now).
pub const MAILBOX: Code = Code::new("email.imap.mailbox");
/// The message was listed and is gone.
pub const DISAPPEARED: Code = Code::new("email.imap.disappeared");
/// A request cannot be sent as asked (a name not ASCII, a range out of bounds).
pub const REQUEST: Code = Code::new("email.imap.request");
/// No preset of that name, or a preset that does not read.
pub const PRESET: Code = Code::new("email.imap.preset");
/// TLS setup failed, or the server's certificate is not the one pinned.
pub const TLS: Code = Code::new("email.imap.tls");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (
        TRANSIENT,
        "The connection failed in a way a new one may get past.",
    ),
    (THROTTLED, "The server asked to slow down."),
    (AUTH, "The server refused the login."),
    (
        PROTOCOL,
        "The server answered something this client will not accept.",
    ),
    (CLOSED, "The session is closed or out of step."),
    (NOT_SELECTED, "No mailbox is open."),
    (MAILBOX, "The mailbox could not be opened."),
    (DISAPPEARED, "The message was listed and is gone."),
    (REQUEST, "A request cannot be sent as asked."),
    (PRESET, "No preset of that name, or one that does not read."),
    (
        TLS,
        "TLS setup failed, or the certificate is not the one pinned.",
    ),
];

/// How long to wait before trying again after a throttle (the Data Worker's base).
pub const THROTTLE_MS: u64 = 120_000;
/// How long to wait before a new connection after a transient failure.
pub const TRANSIENT_MS: u64 = 5_000;

/// One problem of `code`, with the next step its code implies.
pub fn problem(code: Code, message: impl Into<String>) -> Problems {
    let p = Problem::error(code.clone(), message);
    let p = match code.as_str() {
        "email.imap.transient" | "email.imap.closed" | "email.imap.mailbox" => {
            p.next(Next::Retry {
                after_ms: TRANSIENT_MS,
            })
        }
        "email.imap.throttled" => p.next(Next::Retry {
            after_ms: THROTTLE_MS,
        }),
        "email.imap.auth" | "email.imap.tls" => p.next(Next::AskPerson),
        _ => p,
    };
    Problems::one(p)
}

/// Whether `problems` say the session must be opened again (and the mailbox examined again).
pub fn needs_reconnect(problems: &Problems) -> bool {
    problems.iter().any(|p| {
        matches!(
            p.code.as_str(),
            "email.imap.transient"
                | "email.imap.throttled"
                | "email.imap.closed"
                | "email.imap.not_selected"
        )
    })
}

/// Whether `problems` can only be answered by the person (credentials, the certificate).
pub fn for_the_person(problems: &Problems) -> bool {
    problems
        .iter()
        .any(|p| matches!(p.code.as_str(), "email.imap.auth" | "email.imap.tls"))
}
