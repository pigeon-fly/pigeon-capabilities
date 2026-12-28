//! cloud.cloudflare: Cloudflare's API as a space's host uses it, as data: each endpoint's
//! request ([`Account`]), how its answer reads ([`Call`], [`List`]), and the bodies a transport
//! sends ([`multipart`]). A host's transport adds the token and sends; nothing here does I/O.
#![forbid(unsafe_code)]

pub mod account;
pub mod answer;
pub mod apply;
pub mod artifacts;
pub mod containers;
pub mod http;
pub mod machine;
pub mod seen;
pub mod types;

pub use account::{Account, KEEP_SECRETS, zone_named};
pub use answer::{At, Call, List, ResultInfo, envelope};
pub use http::{
    BASE, Body, Method, Part, Request, Response, Secret, Token, boundary_for, key, multipart,
    redact, seg,
};
pub use types::*;

use pigeon_kit::declare::code;
use pigeon_kit::{Declaration, Problem, Problems};

/// The problem codes of `cloud.cloudflare`.
pub mod codes {
    use pigeon_kit::Code;

    /// Cloudflare's answer says the call failed, or does not read.
    pub const ANSWER: Code = Code::new("cloud.cloudflare.answer");
    /// A request cannot be made from what was given.
    pub const INVALID: Code = Code::new("cloud.cloudflare.invalid");
}

pub(crate) fn answer(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::ANSWER, message))
}

pub(crate) fn invalid(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::INVALID, message))
}

/// What `cloud.cloudflare` is: its problems. It has no tools: a host calls it as a library.
pub fn declaration() -> Declaration {
    Declaration::new(
        "cloud.cloudflare",
        "Cloudflare's API as a space's host uses it: requests and how their answers read.",
        pigeon_kit::version!(),
    )
    .depends("spaces", "^0.1")
    .depends("spaces.names", "^0.1")
    .depends("spaces.plan", "^0.1")
    .problem(
        code(codes::ANSWER).summary("Cloudflare's answer says the call failed, or does not read"),
    )
    .problem(code(codes::INVALID).summary("a request cannot be made from what was given"))
}

#[cfg(test)]
mod tests;
