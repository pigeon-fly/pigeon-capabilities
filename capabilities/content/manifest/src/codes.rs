//! `content.manifest`'s own problem codes.

use pigeon_kit::problem::Code;

/// A run id that is not 1 to 96 characters of `a-z0-9-`.
pub const RUN: Code = Code::new("content.manifest.run");
/// A manifest line or part that does not read.
pub const LINE: Code = Code::new("content.manifest.line");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (RUN, "A run id that is not well formed."),
    (LINE, "A manifest line or part that does not read."),
];
