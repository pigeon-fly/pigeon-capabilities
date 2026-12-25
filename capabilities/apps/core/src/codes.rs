//! The problem codes `apps` answers with.

use pigeon_kit::Code;

/// `.pigeon/app.toml` does not read, or a value in it is not one the app takes.
pub const TOML: Code = Code::new("apps.toml");
/// The icon is not a 1024x1024 PNG without alpha.
pub const ICON: Code = Code::new("apps.icon");
/// A step out of turn: the release is not in a state that takes it.
pub const STATE: Code = Code::new("apps.state");
/// The step comes from another job than the one the release belongs to.
pub const JOB: Code = Code::new("apps.job");
/// The archive is not one the release takes: its size, its hash or its first bytes.
pub const IPA: Code = Code::new("apps.ipa");

/// Every code, with what it says.
pub const ALL: &[(Code, &str)] = &[
    (
        TOML,
        ".pigeon/app.toml does not read, or holds a value the app does not take",
    ),
    (ICON, "the icon is not a 1024x1024 PNG without alpha"),
    (STATE, "the release is not in a state that takes this step"),
    (JOB, "the step comes from another job than the release's"),
    (
        IPA,
        "the archive is too large, not the bytes promised, or not an IPA",
    ),
];
