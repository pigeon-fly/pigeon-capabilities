//! `buckets.s3`'s own problem codes.

use pigeon_kit::problem::Code;

/// A provider's answer that does not read as the call's answer.
pub const ANSWER: Code = Code::new("buckets.s3.answer");
/// The provider asks for fewer requests (0.1.4): `503 SlowDown` (Backblaze B2's "Your account
/// has made too many requests"), any `503` or `429`, or a code such as `TooManyRequests`. Not a
/// failure: try again later, no sooner than its retry hint (the answer's `Retry-After`, 0 when
/// none was sent). See [`crate::throttle`].
pub const SLOW_DOWN: Code = Code::new("buckets.s3.slow_down");
/// A presigned link's life out of range.
pub const EXPIRY: Code = Code::new("buckets.s3.expiry");
/// An endpoint that is not `https://` with no trailing `/`, or an empty region.
pub const ENDPOINT: Code = Code::new("buckets.s3.endpoint");

/// A write's header that cannot be sent as it is: a metadata name or value, a payload hash, or
/// a length that does not match its payload.
pub const HEADER: Code = Code::new("buckets.s3.header");
/// A part number out of 1 to 10000, or a part list that is empty or out of order.
pub const PART: Code = Code::new("buckets.s3.part");
/// An object key or upload id that is empty or too long.
pub const KEY: Code = Code::new("buckets.s3.key");

/// A retention that cannot be asked (0.1.5): a retain-until time not after now, or a lock
/// that would have to be shortened or weakened to meet it (see [`crate::never_shortens`]).
pub const RETENTION: Code = Code::new("buckets.s3.retention");

/// A prefix or listing outside the approved source scope.
pub const SCOPE: Code = Code::new("buckets.s3.scope");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (ANSWER, "A provider's answer that does not read."),
    (
        SLOW_DOWN,
        "The provider asks for fewer requests: try again later.",
    ),
    (EXPIRY, "A presigned link's life out of range."),
    (ENDPOINT, "An endpoint or region that is not well formed."),
    (HEADER, "A write's header that cannot be sent as it is."),
    (PART, "A part number or part list out of range or order."),
    (KEY, "An object key or upload id that is empty or too long."),
    (
        RETENTION,
        "A retention that cannot be asked: in the past, or one that would shorten a lock.",
    ),
    (
        SCOPE,
        "A prefix or listing outside the approved source scope.",
    ),
];
