//! `transfer.multipart`'s own problem codes.

use pigeon_kit::problem::Code;

/// A write is not one multipart publishes: its key is not the blob of its digest, its size is
/// not above one part and within the limit, or its write id is not a digest.
pub const WRITE: Code = Code::new("transfer.multipart.write");
/// Bytes cannot be that part of this object (length, order, or the chain does not hold).
pub const PART: Code = Code::new("transfer.multipart.part");
/// An ETag is not 32 hex digits.
pub const ETAG: Code = Code::new("transfer.multipart.etag");
/// A completion was asked before every part was verified.
pub const INCOMPLETE: Code = Code::new("transfer.multipart.incomplete");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (WRITE, "A write is not one multipart publishes."),
    (PART, "Bytes cannot be that part of this object."),
    (ETAG, "An ETag is not 32 hex digits."),
    (
        INCOMPLETE,
        "A completion was asked before every part was verified.",
    ),
];
