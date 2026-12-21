//! `buckets.import`'s own problem codes. The codes of the former `buckets.import` (0.4 and
//! before) are `buckets.hydrate`'s now.

use pigeon_kit::problem::Code;

/// A job is not well formed: its space, run, source, bucket or time.
pub const JOB: Code = Code::new("buckets.import.job");
/// No temporary bucket's name can be made: the space or source leaves no room, or every
/// repeat is taken.
pub const NAME: Code = Code::new("buckets.import.name");
/// The temporary bucket already exists: it is created, never reused.
pub const EXISTS: Code = Code::new("buckets.import.exists");
/// A retry's temporary bucket is not there (deleted since its run).
pub const MISSING: Code = Code::new("buckets.import.missing");
/// A retry's temporary bucket is not one an earlier import of this space created: the host
/// keeps no ended run `retry_of` of the space with that bucket.
pub const RETRY: Code = Code::new("buckets.import.retry");
/// Super Slurper refused or answered what this version cannot read.
pub const SLURPER: Code = Code::new("buckets.import.slurper");
/// The job's approved time ran out before it completed.
pub const TIME: Code = Code::new("buckets.import.time");
/// The job was aborted, but not by this run.
pub const ABORTED: Code = Code::new("buckets.import.aborted");
/// A bucket could not be listed, or listed out of order, to compare.
pub const LIST: Code = Code::new("buckets.import.list");
/// The bucket token could not be revoked: the sweep revokes it after its expiry.
pub const REVOKE: Code = Code::new("buckets.import.revoke");
/// A recorded state this version cannot read.
pub const STATE: Code = Code::new("buckets.import.state");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (JOB, "A job is not well formed."),
    (NAME, "No temporary bucket's name can be made."),
    (EXISTS, "The temporary bucket already exists."),
    (MISSING, "A retry's temporary bucket is not there."),
    (
        RETRY,
        "A retry's bucket is not one an earlier import of the space created.",
    ),
    (
        SLURPER,
        "Super Slurper refused, or answered what this version cannot read.",
    ),
    (TIME, "The job's approved time ran out before it completed."),
    (ABORTED, "The job was aborted, but not by this run."),
    (
        LIST,
        "A bucket could not be listed, or listed out of order, to compare.",
    ),
    (
        REVOKE,
        "The bucket token could not be revoked; the sweep revokes it after its expiry.",
    ),
    (STATE, "A recorded state this version cannot read."),
];
