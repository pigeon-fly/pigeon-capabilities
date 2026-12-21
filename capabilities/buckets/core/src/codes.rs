//! `buckets`' own problem codes.

use pigeon_kit::problem::Code;

/// A declared account is not well formed: its name, id, region, endpoint, buckets or mode.
pub const ACCOUNT: Code = Code::new("buckets.account");
/// No account has that id (or none is set up).
pub const UNKNOWN_ACCOUNT: Code = Code::new("buckets.unknown_account");
/// The account may not be used on that bucket.
pub const BUCKET: Code = Code::new("buckets.bucket");
/// Object storage is off for the space, or its profile is not well formed.
pub const PROFILE: Code = Code::new("buckets.profile");
/// A path that is not relative, holds a dot segment, or is too long.
pub const PATH: Code = Code::new("buckets.path");
/// A continuation token not made for this space and listing.
pub const CURSOR: Code = Code::new("buckets.cursor");
/// Keys not in the form `ACCESS_KEY_ID:SECRET_ACCESS_KEY`.
pub const KEYS: Code = Code::new("buckets.keys");
/// A connection name that is not 1 to 48 of `a-z0-9-`, starting with a letter.
pub const CONNECTION: Code = Code::new("buckets.connection");
/// A listing that would never go on: a page answered again with the continuation it was asked
/// with ([`Merge::page`](crate::compare::Merge::page) under no job's own code).
pub const LIST: Code = Code::new("buckets.list");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (ACCOUNT, "A declared storage account is not well formed."),
    (UNKNOWN_ACCOUNT, "No storage account has that id."),
    (BUCKET, "The account may not be used on that bucket."),
    (
        PROFILE,
        "Object storage is off, or its profile is not well formed.",
    ),
    (PATH, "A path that is not a plain relative object path."),
    (CURSOR, "A continuation token not made for this listing."),
    (
        KEYS,
        "Keys not in the form ACCESS_KEY_ID:SECRET_ACCESS_KEY.",
    ),
    (CONNECTION, "A connection name that is not well formed."),
    (LIST, "A listing that would never go on, to compare."),
];
