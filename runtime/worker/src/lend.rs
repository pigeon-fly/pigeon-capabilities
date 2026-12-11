//! The lender's signature (docs/lend.md, protocol v1): the check is `spaces.names::lend`'s.

pub use pigeon_spaces_names::lend::{
    H_LENT, MAIL_PATH, Pinned, Verified, bare, has_headers, verify,
};
