//! `buckets.export`'s own problem codes. The checks it reuses keep their own:
//! `buckets.backblaze.write_key` (the destination key's scope) and `buckets.backblaze.lock`
//! (an Object Lock answer that does not read).

use pigeon_kit::problem::Code;

/// A job is not well formed: its space, run, source, destination, budget, time or shards.
pub const JOB: Code = Code::new("buckets.export.job");
/// The destination's key could not be checked, or is not an export's key.
pub const KEY: Code = Code::new("buckets.export.key");
/// The destination bucket sets a default retention, and the job does not accept it.
pub const RETENTION: Code = Code::new("buckets.export.retention");
/// A destination key already holds an object of another size: reported, never replaced.
pub const CONFLICT: Code = Code::new("buckets.export.conflict");
/// Objects could not be copied: each is kept with its reason.
pub const FAILED: Code = Code::new("buckets.export.failed");
/// A copy did not verify: the destination does not hold the size, or the SHA-256, sent.
pub const VERIFY: Code = Code::new("buckets.export.verify");
/// A multipart upload could not be aborted: B2 keeps its parts until a lifecycle rule or a
/// person cancels it.
pub const ABORT: Code = Code::new("buckets.export.abort");
/// A bucket could not be listed, or its listing does not read.
pub const LIST: Code = Code::new("buckets.export.list");
/// The approved time ran out: the run stopped, checkpointed.
pub const TIME: Code = Code::new("buckets.export.time");
/// The approved bytes or writes ran out: the run stopped, checkpointed.
pub const BUDGET: Code = Code::new("buckets.export.budget");
/// The host answered what the run did not ask, or cannot read.
pub const ANSWER: Code = Code::new("buckets.export.answer");
/// A recorded state this version cannot read.
pub const STATE: Code = Code::new("buckets.export.state");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (JOB, "A job is not well formed."),
    (
        KEY,
        "The destination's key could not be checked, or is not an export's key.",
    ),
    (
        RETENTION,
        "The destination bucket sets a default retention the job does not accept.",
    ),
    (
        CONFLICT,
        "A destination key holds an object of another size: reported, never replaced.",
    ),
    (FAILED, "Objects could not be copied."),
    (
        VERIFY,
        "A copy did not verify: the destination does not hold the size or SHA-256 sent.",
    ),
    (ABORT, "A multipart upload could not be aborted."),
    (
        LIST,
        "A bucket could not be listed, or its listing does not read.",
    ),
    (
        TIME,
        "The approved time ran out: the run stopped, checkpointed.",
    ),
    (
        BUDGET,
        "The approved bytes or writes ran out: the run stopped, checkpointed.",
    ),
    (
        ANSWER,
        "The host answered what the run did not ask, or cannot read.",
    ),
    (STATE, "A recorded state this version cannot read."),
];
