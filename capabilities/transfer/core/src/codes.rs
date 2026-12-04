//! `transfer`'s own problem codes.

use pigeon_kit::problem::Code;

/// A digest is not 64 lowercase hex digits.
pub const DIGEST: Code = Code::new("transfer.digest");
/// A size is out of range for the plan (zero parts, too many parts, a part size not allowed).
pub const SIZE: Code = Code::new("transfer.size");
/// Bytes arrived out of order: not at the offset the transfer has reached.
pub const ORDER: Code = Code::new("transfer.order");
/// A chunk that is not the last does not end on a 64-byte block boundary.
pub const BLOCK: Code = Code::new("transfer.block");
/// The bytes are not as long as expected.
pub const SIZE_MISMATCH: Code = Code::new("transfer.size_mismatch");
/// The bytes do not hash to the expected SHA-256.
pub const DIGEST_MISMATCH: Code = Code::new("transfer.digest_mismatch");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (DIGEST, "A digest is not 64 lowercase hex digits."),
    (SIZE, "A size is out of range for the plan."),
    (ORDER, "Bytes arrived out of order."),
    (
        BLOCK,
        "A chunk that is not the last does not end on a 64-byte block.",
    ),
    (SIZE_MISMATCH, "The bytes are not as long as expected."),
    (
        DIGEST_MISMATCH,
        "The bytes do not hash to the expected SHA-256.",
    ),
];
