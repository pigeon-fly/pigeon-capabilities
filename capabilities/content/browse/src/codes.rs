//! `content.browse`'s own problem codes.

use pigeon_kit::problem::Code;

/// A history query that is not well formed: a run id, cursor, verdict, reason or limit.
pub const QUERY: Code = Code::new("content.browse.query");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[(QUERY, "A history query that is not well formed.")];
