//! `content.retention`'s own problem codes.

use pigeon_kit::problem::Code;

/// The run proves nothing redundant: not this space's, a dry run, not done, its evidence
/// incomplete. The reason is in the problem's data.
pub const RUN: Code = Code::new("content.retention.run");
/// No blob of the run may be deleted.
pub const NONE: Code = Code::new("content.retention.none");
/// A plan's items are not 1 to 25 blobs, sorted, each once, with evidence digests.
pub const ITEMS: Code = Code::new("content.retention.items");
/// A blob's evidence changed since the delete was approved.
pub const STALE: Code = Code::new("content.retention.stale");
/// A grace outside a day to a year.
pub const GRACE: Code = Code::new("content.retention.grace");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (RUN, "The run proves nothing redundant."),
    (NONE, "No blob of the run may be deleted."),
    (ITEMS, "A plan's items are not well formed."),
    (
        STALE,
        "A blob's evidence changed since the delete was approved.",
    ),
    (GRACE, "A grace outside a day to a year."),
];
