//! `ios`'s problem codes.

use pigeon_kit::problem::Code;

/// The app's name cannot be shown, or could change a file it is written in.
pub const NAME: Code = Code::new("ios.name");
/// An id is not one Apple or a space's record accepts: the space, the bundle, the team.
pub const ID: Code = Code::new("ios.id");
/// The version, the build number or the source commit is wrong.
pub const VERSION: Code = Code::new("ios.version");
/// The origin is not `https://` and a host name, or signing in has none.
pub const ORIGIN: Code = Code::new("ios.origin");
/// Pushes are on without signing in: a device is registered by its signed-in person.
pub const PUSH: Code = Code::new("ios.push");
/// The accent is not a colour such as `#3366ff`.
pub const ACCENT: Code = Code::new("ios.accent");
/// The icon is not a 1024x1024 PNG without transparency.
pub const ICON: Code = Code::new("ios.icon");

/// Every code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (NAME, "The app's name cannot be used."),
    (ID, "The space's id, the bundle id or the team id is wrong."),
    (
        VERSION,
        "The version, the build number or the source commit is wrong.",
    ),
    (
        ORIGIN,
        "The origin is not https:// and a host name, or signing in has none.",
    ),
    (PUSH, "Pushes are on without signing in."),
    (ACCENT, "The accent is not a colour such as #3366ff."),
    (
        ICON,
        "The icon is not a 1024x1024 PNG without transparency.",
    ),
];
