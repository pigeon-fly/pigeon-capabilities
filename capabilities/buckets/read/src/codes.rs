//! `buckets.read`'s problem codes.

use pigeon_kit::problem::Code;

/// A grant's terms are not well formed: its space, id, key, buckets, prefixes, actions, time
/// or limits.
pub const TERMS: Code = Code::new("buckets.read.terms");
/// No grant stands for this key: none was approved, it ended, or it was revoked.
pub const NO_GRANT: Code = Code::new("buckets.read.no_grant");
/// The grant does not name this bucket, prefix or action.
pub const NOT_GRANTED: Code = Code::new("buckets.read.not_granted");
/// The key is one no grant may read: the runtime's own, mail, or a site's private pages.
pub const DENIED: Code = Code::new("buckets.read.denied");
/// The bucket is not one the Worker binds.
pub const UNBOUND: Code = Code::new("buckets.read.unbound");
/// A per-day limit (UTC) is reached: list pages, heads, zip directories or bytes.
pub const LIMIT: Code = Code::new("buckets.read.limit");
/// A read asked for more than one read may take: a range over 1 MiB, a directory over 8 MiB.
pub const TOO_LARGE: Code = Code::new("buckets.read.too_large");
/// The object is not a zip this version can find the directory of.
pub const NOT_A_ZIP: Code = Code::new("buckets.read.not_a_zip");

/// Every code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (TERMS, "A grant's terms are not well formed."),
    (NO_GRANT, "No grant stands for this key."),
    (
        NOT_GRANTED,
        "The grant does not name this bucket, prefix or action.",
    ),
    (
        DENIED,
        "The key is one no grant may read: the runtime's own, mail, or private pages.",
    ),
    (UNBOUND, "The bucket is not one the Worker binds."),
    (LIMIT, "A per-day limit is reached."),
    (TOO_LARGE, "A read asked for more than one read may take."),
    (
        NOT_A_ZIP,
        "The object is not a zip whose directory can be found.",
    ),
];
