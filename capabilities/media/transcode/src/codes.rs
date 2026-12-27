//! `media.transcode`'s own problem codes.

use pigeon_kit::problem::Code;

/// The job is not one a person could approve.
pub const JOB: Code = Code::new("media.transcode.job");
/// The run's state does not read.
pub const STATE: Code = Code::new("media.transcode.state");
/// The host's answer is not one to what was asked.
pub const ANSWER: Code = Code::new("media.transcode.answer");
/// The index could not be walked.
pub const LIST: Code = Code::new("media.transcode.list");
/// The container could not be started.
pub const CONTAINER: Code = Code::new("media.transcode.container");
/// Files, or the run, did not go through.
pub const FAILED: Code = Code::new("media.transcode.failed");
/// The approved time ran out.
pub const TIME: Code = Code::new("media.transcode.time");
/// The approved files or bytes ran out.
pub const BUDGET: Code = Code::new("media.transcode.budget");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (JOB, "The job is not one a person could approve."),
    (STATE, "The run's state does not read."),
    (ANSWER, "The host's answer is not one to what was asked."),
    (LIST, "The index could not be walked."),
    (CONTAINER, "The container could not be started."),
    (FAILED, "Files, or the run, did not go through."),
    (TIME, "The approved time ran out."),
    (BUDGET, "The approved files or bytes ran out."),
];
