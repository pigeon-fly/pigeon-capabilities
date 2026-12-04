//! `buckets.s3`'s own problem codes.

use pigeon_kit::problem::Code;

/// A provider's answer that does not read as the call's answer.
pub const ANSWER: Code = Code::new("buckets.s3.answer");
/// A presigned link's life out of range.
pub const EXPIRY: Code = Code::new("buckets.s3.expiry");
/// An endpoint that is not `https://` with no trailing `/`, or an empty region.
pub const ENDPOINT: Code = Code::new("buckets.s3.endpoint");

/// A prefix or listing outside the approved source scope.
pub const SCOPE: Code = Code::new("buckets.s3.scope");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (ANSWER, "A provider's answer that does not read."),
    (EXPIRY, "A presigned link's life out of range."),
    (ENDPOINT, "An endpoint or region that is not well formed."),
    (
        SCOPE,
        "A prefix or listing outside the approved source scope.",
    ),
];
