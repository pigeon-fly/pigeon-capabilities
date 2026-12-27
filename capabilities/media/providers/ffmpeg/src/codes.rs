//! `media.ffmpeg`'s own problem codes.

use pigeon_kit::problem::Code;

/// A tool's answer does not read.
pub const ANSWER: Code = Code::new("media.ffmpeg.answer");
/// A command was asked for something it cannot do: a path it may not name, another recipe.
pub const COMMAND: Code = Code::new("media.ffmpeg.command");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (ANSWER, "A tool's answer does not read."),
    (COMMAND, "A command was asked for something it cannot do."),
];
