//! `email.receive`'s own problem codes.

use pigeon_kit::problem::Code;

/// A listed address is not a local part pigeon can keep mail for.
pub const ADDRESS: Code = Code::new("email.receive.address");
/// A forward destination is not an address Email Routing can verify.
pub const DESTINATION: Code = Code::new("email.receive.destination");
/// The forward destination is on the domain mail is received on: it would come back.
pub const SELF_FORWARD: Code = Code::new("email.receive.self_forward");
/// Forwarding listed addresses only, with no address listed: nothing would be forwarded.
pub const FORWARD_NOTHING: Code = Code::new("email.receive.forward_nothing");
/// No address listed and the catch-all off: nothing would be received.
pub const RECEIVES_NOTHING: Code = Code::new("email.receive.receives_nothing");
/// The domain is not a DNS name.
pub const DOMAIN: Code = Code::new("email.receive.domain");
/// `domain` and `domains` both set, or a mail domain named twice.
pub const DOMAINS: Code = Code::new("email.receive.domains");
/// A change to the settings does not apply (an address already listed, one not listed).
pub const CHANGE: Code = Code::new("email.receive.change");

/// Rejected: the space does not receive mail (no settings, or no domain).
pub const NOT_SET_UP: Code = Code::new("email.receive.not_set_up");
/// Rejected: larger than Email Routing delivers.
pub const TOO_LARGE: Code = Code::new("email.receive.too_large");
/// Rejected: the address is not listed and the catch-all is off.
pub const UNKNOWN_ADDRESS: Code = Code::new("email.receive.unknown_address");
/// Rejected: the message has no bytes.
pub const EMPTY: Code = Code::new("email.receive.empty");
/// Rejected for now: storing failed; the sender tries again.
pub const NOT_STORED: Code = Code::new("email.receive.not_stored");

/// The raw bytes given to a tool do not decode, or do not match their stated identity.
pub const RAW: Code = Code::new("email.receive.raw");
/// A recorded state this version cannot read.
pub const STATE: Code = Code::new("email.receive.state");
/// A reparse cursor or item id is not a SHA-256.
pub const CURSOR: Code = Code::new("email.receive.cursor");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (ADDRESS, "A listed address is not a valid local part."),
    (
        DESTINATION,
        "A forward destination is not an address Email Routing can verify.",
    ),
    (
        SELF_FORWARD,
        "The forward destination is on the receiving domain: the mail would loop.",
    ),
    (
        FORWARD_NOTHING,
        "Forwarding listed addresses only, with none listed.",
    ),
    (
        RECEIVES_NOTHING,
        "No address listed and the catch-all off: nothing is received.",
    ),
    (DOMAIN, "The domain is not a DNS name."),
    (
        DOMAINS,
        "`domain` and `domains` are both set, or a mail domain is named twice.",
    ),
    (CHANGE, "A change to the settings does not apply."),
    (NOT_SET_UP, "The space does not receive mail."),
    (
        TOO_LARGE,
        "The message is larger than Email Routing delivers.",
    ),
    (
        UNKNOWN_ADDRESS,
        "The address is not listed and the catch-all is off.",
    ),
    (EMPTY, "The message has no bytes."),
    (
        NOT_STORED,
        "The message could not be stored; the sender tries again later.",
    ),
    (
        RAW,
        "The raw bytes given do not decode or do not match their identity.",
    ),
    (STATE, "A recorded state this version cannot read."),
    (CURSOR, "A reparse cursor or item id is not a SHA-256."),
];
