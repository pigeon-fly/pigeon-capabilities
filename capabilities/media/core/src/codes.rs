//! `media`'s own problem codes.

use pigeon_kit::problem::Code;

/// A probe does not hold together (no size, an odd rotation, a rate of zero).
pub const PROBE: Code = Code::new("media.probe");
/// A rendition does not show what its source shows.
pub const UNVERIFIED: Code = Code::new("media.unverified");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (PROBE, "A probe does not hold together."),
    (
        UNVERIFIED,
        "A rendition does not show what its source shows.",
    ),
];
