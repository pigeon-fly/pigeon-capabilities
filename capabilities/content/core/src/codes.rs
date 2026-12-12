//! `content`'s own problem codes.

use pigeon_kit::problem::Code;

/// A digest is not 64 lowercase hex digits.
pub const DIGEST: Code = Code::new("content.digest");
/// A key is not a blob key (`blobs/sha256/<2>/<2>/<64>`).
pub const KEY: Code = Code::new("content.key");
/// A tombstone does not fit what it covers (another blob, already closed, purged).
pub const TOMBSTONE: Code = Code::new("content.tombstone");
/// A purge was asked before its tombstone's grace ended, or without a tombstone.
pub const NOT_YET: Code = Code::new("content.not_yet");

/// A hash's saved state does not read (plan.md V6).
pub const STATE: Code = Code::new("content.state");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (DIGEST, "A digest is not 64 lowercase hex digits."),
    (KEY, "A key is not a blob key."),
    (TOMBSTONE, "A tombstone does not fit what it covers."),
    (
        NOT_YET,
        "A purge was asked before its tombstone's grace ended.",
    ),
    (STATE, "A hash's saved state does not read."),
];
