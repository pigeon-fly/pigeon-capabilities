//! `content.archive`'s own problem codes.

use pigeon_kit::problem::Code;

/// Limits that would open nothing: zero entries, zero bytes or a zero ratio.
pub const LIMITS: Code = Code::new("content.archive.limits");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[(LIMITS, "Limits that would open nothing.")];
