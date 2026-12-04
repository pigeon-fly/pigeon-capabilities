//! `email`'s own problem codes.

use pigeon_kit::problem::Code;

/// The message has no bytes.
pub const EMPTY: Code = Code::new("email.empty");
/// The bytes have no header section: not a MIME message.
pub const NOT_MIME: Code = Code::new("email.not_mime");
/// A source kind with no place in a mailbox (only IMAP and Proton exports have one).
pub const SOURCE: Code = Code::new("email.source");
/// An account name is not 1 to 254 printable ASCII characters without a slash.
pub const ACCOUNT: Code = Code::new("email.account");
/// The raw bytes given to a tool do not decode (base64).
pub const RAW: Code = Code::new("email.raw");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (EMPTY, "The message has no bytes."),
    (
        NOT_MIME,
        "The bytes have no header section: not a MIME message.",
    ),
    (SOURCE, "A source kind with no place in a mailbox."),
    (ACCOUNT, "An account name is not well formed."),
    (RAW, "The raw bytes given do not decode."),
];
