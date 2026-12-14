//! `site`'s problem codes. Problems of the shared model (`web.*`) and of blocks
//! (`web.blocks.*`) come through as they are.

use pigeon_kit::problem::Code;

/// A page file (`content/*.toml`) is not a page: bad TOML, or an unknown key or block.
pub const PAGE: Code = Code::new("site.page");
/// A collection entry is wrong: its name, its date, its slug or its permalink.
pub const ENTRY: Code = Code::new("site.entry");
/// A block's `source` names a file the repository does not have, or cannot be read.
pub const SOURCE: Code = Code::new("site.source");
/// Two things write the same file: pages, entries, aliases, generated files or statics.
pub const CLASH: Code = Code::new("site.clash");
/// A public page links into a private path (a warning: the link is kept).
pub const PRIVATE_LINK: Code = Code::new("site.private_link");
/// A note: something the build left out, and why.
pub const SKIPPED: Code = Code::new("site.skipped");
/// The console variant cannot be built: no catalogue was given.
pub const CONSOLE: Code = Code::new("site.console");
/// An entry says `access = "public"` but one of its tags is private.
pub const ACCESS: Code = Code::new("site.access");
/// A static file a private page names is public, as a public page names it too (a warning).
pub const PRIVATE_ASSET: Code = Code::new("site.private_asset");
/// A note: the public pages load analytics from outside the site, and what the host's csp
/// must allow for it.
pub const ANALYTICS: Code = Code::new("site.analytics");

/// Every code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (PAGE, "A page file is not a page."),
    (
        ENTRY,
        "A collection entry's name, date, slug or permalink is wrong.",
    ),
    (SOURCE, "A block's source is missing."),
    (CLASH, "Two things write the same file."),
    (PRIVATE_LINK, "A public page links into a private path."),
    (SKIPPED, "Something the build left out, and why."),
    (
        CONSOLE,
        "The console variant has no catalogue to build from.",
    ),
    (
        ACCESS,
        "An entry says access = \"public\" but has a private tag.",
    ),
    (
        PRIVATE_ASSET,
        "A static file a private page names is public, as a public page names it too.",
    ),
    (
        ANALYTICS,
        "The public pages load analytics, which the host's csp must allow.",
    ),
];
