//! The problem codes `apps.apple` answers with.

use pigeon_kit::{Code, Problem, Problems};

/// A key does not read: the App Store Connect key, or the distribution key.
pub const KEY: Code = Code::new("apps.apple.key");
/// App Store Connect refused a request.
pub const REFUSED: Code = Code::new("apps.apple.refused");
/// App Store Connect's answer does not read, or lacks what was asked.
pub const ANSWER: Code = Code::new("apps.apple.answer");
/// The upload it asks for is not one to send.
pub const UPLOAD: Code = Code::new("apps.apple.upload");

/// Every code, with what it says.
pub const ALL: &[(Code, &str)] = &[
    (KEY, "a key does not read: it is never shown"),
    (REFUSED, "App Store Connect refused a request"),
    (
        ANSWER,
        "App Store Connect's answer does not read, or lacks what was asked",
    ),
    (
        UPLOAD,
        "the parts App Store Connect asks for do not make up the archive",
    ),
];

pub(crate) fn no(code: Code, why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(code, why))
}
