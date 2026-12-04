//! `transfer.signing`'s own problem codes. Messages never name a key or a signature.

use pigeon_kit::problem::Code;

/// The signature header is not `t=<ms>,v1=<hex>`.
pub const MALFORMED: Code = Code::new("transfer.signing.malformed");
/// The signature's time is too far from now.
pub const STALE: Code = Code::new("transfer.signing.stale");
/// The signature does not match.
pub const MISMATCH: Code = Code::new("transfer.signing.mismatch");
/// No key, or a body digest that is not 64 lowercase hex digits.
pub const KEY: Code = Code::new("transfer.signing.key");
/// A grant is not valid: for another space, expired, too long, or out of its bounds.
pub const GRANT: Code = Code::new("transfer.signing.grant");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (MALFORMED, "The signature header is not t=<ms>,v1=<hex>."),
    (STALE, "The signature's time is too far from now."),
    (MISMATCH, "The signature does not match."),
    (KEY, "No key, or a malformed body digest."),
    (GRANT, "A grant is not valid here and now."),
];
