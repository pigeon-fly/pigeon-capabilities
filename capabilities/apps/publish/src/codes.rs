//! The problem codes `apps.publish` answers with.

use pigeon_kit::Code;

/// The selection's options do not make an app.
pub const OPTIONS: Code = Code::new("apps.publish.options");
/// What was proposed does not read, or is not this space's app.
pub const JOB: Code = Code::new("apps.publish.job");
/// The signing identity is missing, or not one this release can use.
pub const IDENTITY: Code = Code::new("apps.publish.identity");
/// Something else is under way: one release, or one identity, at a time.
pub const BUSY: Code = Code::new("apps.publish.busy");

/// Every code, with what it says.
pub const ALL: &[(Code, &str)] = &[
    (OPTIONS, "the selection's options do not make an app"),
    (
        JOB,
        "what was proposed does not read, or is not this space's app",
    ),
    (
        IDENTITY,
        "the signing identity is missing, or not one this release can use",
    ),
    (BUSY, "a release or an identity is under way: one at a time"),
];
