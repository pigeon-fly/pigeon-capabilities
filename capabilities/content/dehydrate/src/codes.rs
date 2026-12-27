//! `content.dehydrate`'s own problem codes. The tombstone's keep theirs: `content.not_yet`
//! (a purge before the grace ends) and `content.tombstone` (a tombstone not open, or none).

use pigeon_kit::problem::Code;

/// A source map is not well formed: 1 to 64 rules, each from an account and bucket to a
/// Backblaze B2 account, bucket and prefix.
pub const MAP: Code = Code::new("content.dehydrate.map");
/// A policy outside its bounds: a lock of 1 to 3650 days, a grace of 0 to 365 (a tombstone's at
/// least 1).
pub const POLICY: Code = Code::new("content.dehydrate.policy");
/// No blob may be dehydrated.
pub const NONE: Code = Code::new("content.dehydrate.none");
/// A plan's items are not 1 to 1000 blobs, sorted, each once, with evidence digests.
pub const ITEMS: Code = Code::new("content.dehydrate.items");
/// A blob's evidence changed since it was approved, or mail now references it.
pub const STALE: Code = Code::new("content.dehydrate.stale");
/// A blob was not dehydrated: no tombstone of this capability names it.
pub const NOT_DEHYDRATED: Code = Code::new("content.dehydrate.not_dehydrated");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (MAP, "A source map is not well formed."),
    (POLICY, "A policy outside its bounds."),
    (NONE, "No blob may be dehydrated."),
    (ITEMS, "A plan's items are not well formed."),
    (
        STALE,
        "A blob's evidence changed since it was approved, or mail now references it.",
    ),
    (NOT_DEHYDRATED, "A blob was not dehydrated."),
];
