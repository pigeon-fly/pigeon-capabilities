//! `buckets.hydrate`'s own problem codes.

use pigeon_kit::problem::Code;

/// A job is not well formed: its run id, space, source, destination, shard, keys or limits.
pub const JOB: Code = Code::new("buckets.hydrate.job");
/// The source could not be listed, after retries: the run fails.
pub const LIST: Code = Code::new("buckets.hydrate.list");
/// A recorded state this version cannot read.
pub const STATE: Code = Code::new("buckets.hydrate.state");
/// An object's stage or put of parts did not end within the host's time for one (its alarm's):
/// asked with `Next::AskPerson`, never again by the run, and counted `failed` (0.13.3).
pub const TOO_SLOW: Code = Code::new("buckets.hydrate.too_slow");
/// The host's last alarm began and never ended (its isolate lost): noted on each run it
/// steps next, with when it began (0.13.3).
pub const ALARM_LOST: Code = Code::new("buckets.hydrate.alarm_lost");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (JOB, "A job is not well formed."),
    (LIST, "The source could not be listed, after retries."),
    (STATE, "A recorded state this version cannot read."),
    (
        TOO_SLOW,
        "An object was not staged or put within the time an alarm has for one.",
    ),
    (ALARM_LOST, "The host's last alarm began and never ended."),
];
