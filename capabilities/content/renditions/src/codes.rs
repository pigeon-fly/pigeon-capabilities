//! `content.renditions`' own problem codes.

use pigeon_kit::problem::Code;

/// A record does not hold together: a field is malformed, or its id or key is not its own.
pub const RECORD: Code = Code::new("content.renditions.record");
/// A key is not a rendition's or a record's.
pub const KEY: Code = Code::new("content.renditions.key");
/// The record held at a key is of another recipe by the same name and version.
pub const RECIPE: Code = Code::new("content.renditions.recipe");
/// A source is not replaced by a rendition the space holds.
pub const NOT_REPLACED: Code = Code::new("content.renditions.not_replaced");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (RECORD, "A rendition's record does not hold together."),
    (KEY, "A key is not a rendition's or a record's."),
    (
        RECIPE,
        "A recipe changed without a new version: the record held is of another one.",
    ),
    (
        NOT_REPLACED,
        "A source is not replaced by a rendition the space holds.",
    ),
];
