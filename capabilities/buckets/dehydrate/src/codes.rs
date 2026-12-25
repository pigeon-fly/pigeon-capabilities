//! `buckets.dehydrate`'s own problem codes. The rules keep theirs (`content.dehydrate.*`).

use pigeon_kit::problem::Code;

/// A job is not well formed: its space, run, mode, sources, policy, budget, time, shards or
/// blobs.
pub const JOB: Code = Code::new("buckets.dehydrate.job");
/// The content index, or the mail references, could not be read: the run cannot judge safely.
pub const INDEX: Code = Code::new("buckets.dehydrate.index");
/// Blobs could not be judged or acted on: each is kept with its reason.
pub const FAILED: Code = Code::new("buckets.dehydrate.failed");
/// The approved time ran out: the run stopped, checkpointed.
pub const TIME: Code = Code::new("buckets.dehydrate.time");
/// The approved reads or bytes ran out: the run stopped, checkpointed.
pub const BUDGET: Code = Code::new("buckets.dehydrate.budget");
/// The host answered what the run did not ask, or cannot read.
pub const ANSWER: Code = Code::new("buckets.dehydrate.answer");
/// A recorded state this version cannot read.
pub const STATE: Code = Code::new("buckets.dehydrate.state");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (JOB, "A job is not well formed."),
    (
        INDEX,
        "The content index or the mail references could not be read.",
    ),
    (FAILED, "Blobs could not be judged or acted on."),
    (
        TIME,
        "The approved time ran out: the run stopped, checkpointed.",
    ),
    (
        BUDGET,
        "The approved reads or bytes ran out: the run stopped, checkpointed.",
    ),
    (
        ANSWER,
        "The host answered what the run did not ask, or cannot read.",
    ),
    (STATE, "A recorded state this version cannot read."),
];
