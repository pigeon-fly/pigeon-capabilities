//! `buckets.hydrate`'s own problem codes.

use pigeon_kit::problem::Code;

/// A job is not well formed: its run id, space, source, destination, shard, keys or limits.
pub const JOB: Code = Code::new("buckets.hydrate.job");
/// The source could not be listed, after retries: the run fails.
pub const LIST: Code = Code::new("buckets.hydrate.list");
/// A recorded state this version cannot read.
pub const STATE: Code = Code::new("buckets.hydrate.state");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (JOB, "A job is not well formed."),
    (LIST, "The source could not be listed, after retries."),
    (STATE, "A recorded state this version cannot read."),
];
