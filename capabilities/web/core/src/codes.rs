//! `web`'s problem codes. Every problem about a site's repository names its file and, where
//! known, its line.

use pigeon_kit::problem::Code;

/// A TOML file does not parse, or has a key it should not.
pub const PARSE: Code = Code::new("web.parse");
/// `template` does not name a template this build carries, or a variant it has.
pub const TEMPLATE: Code = Code::new("web.template");
/// A link or image is not a site path, a `#fragment`, or an `http(s)` or `mailto` URL.
pub const LINK: Code = Code::new("web.link");
/// A page's `+++` front matter is missing or wrong.
pub const FRONT_MATTER: Code = Code::new("web.front_matter");
/// A date is not one, or a file's date prefix differs from its `date`.
pub const DATE: Code = Code::new("web.date");
/// A file name or slug is not lowercase letters, digits and dashes.
pub const SLUG: Code = Code::new("web.slug");
/// A collection's permalink pattern is not one.
pub const PERMALINK: Code = Code::new("web.permalink");
/// Required text is empty.
pub const EMPTY: Code = Code::new("web.empty");
/// A file is not UTF-8 text.
pub const TEXT: Code = Code::new("web.text");
/// A publish would write a key it may not, or lacks a file's bytes.
pub const PUBLISH: Code = Code::new("web.publish");

/// `[analytics]` is wrong: no service, a token that is not one, or on the console variant.
pub const ANALYTICS: Code = Code::new("web.analytics");

/// Every code, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (
        PARSE,
        "A TOML file does not parse, or has a key it should not.",
    ),
    (TEMPLATE, "`template` names no carried template or variant."),
    (
        LINK,
        "A link is not a site path, a fragment, or an http(s) or mailto URL.",
    ),
    (FRONT_MATTER, "A page's front matter is missing or wrong."),
    (
        DATE,
        "A date is not one, or differs from the file's date prefix.",
    ),
    (
        SLUG,
        "A file name or slug is not lowercase letters, digits and dashes.",
    ),
    (PERMALINK, "A collection's permalink pattern is not one."),
    (
        PUBLISH,
        "A publish would write a key it may not, or lacks a file's bytes.",
    ),
    (EMPTY, "Required text is empty."),
    (TEXT, "A file is not UTF-8 text."),
    (
        ANALYTICS,
        "Analytics names no service, a bad token, or is on the console.",
    ),
];
