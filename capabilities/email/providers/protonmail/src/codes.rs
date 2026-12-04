//! `email.protonmail`'s own problem codes.

use pigeon_kit::problem::Code;

/// The certificate Bridge presented is not the one pinned, or the pin does not read.
pub const PIN: Code = Code::new("email.protonmail.pin");
/// Bridge is reached only on this machine (a loopback address).
pub const HOST: Code = Code::new("email.protonmail.host");
/// An export's listing, manifest or path is not one this reads.
pub const EXPORT: Code = Code::new("email.protonmail.export");
/// A message's metadata (`<id>.metadata.json`) or the labels file does not read.
pub const METADATA: Code = Code::new("email.protonmail.metadata");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (PIN, "The certificate presented is not the one pinned."),
    (HOST, "Bridge is reached only on this machine."),
    (
        EXPORT,
        "An export's listing, manifest or path does not read.",
    ),
    (
        METADATA,
        "A message's metadata or the labels file does not read.",
    ),
];
