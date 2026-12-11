//! `web.blocks`' problem codes.

use pigeon_kit::problem::Code;

/// A block links somewhere that is not a site path, a `#fragment`, or an `http(s)` or `mailto`
/// URL.
pub const LINK: Code = Code::new("web.blocks.link");
/// A block lacks what it must have (a headline, tiles, columns), or has a style it cannot draw.
pub const EMPTY: Code = Code::new("web.blocks.empty");
/// A block names a collection or file the site does not have.
pub const MISSING: Code = Code::new("web.blocks.missing");
/// A timeline file does not parse or does not check.
pub const TIMELINE: Code = Code::new("web.blocks.timeline");

/// A tile's or step's picture has a kind it cannot draw or fields that do not check, or a wide
/// step follows a narrow one.
pub const VISUAL: Code = Code::new("web.blocks.visual");
/// A gallery does not parse or does not check: its layout, its number of photos, a photo
/// without `alt`, a bad `focus` or `size`, a photo that carries a GPS location.
pub const GALLERY: Code = Code::new("web.blocks.gallery");

/// Every code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (LINK, "A block links to something that is not safe."),
    (EMPTY, "A block lacks what it must have."),
    (
        MISSING,
        "A block names a collection or file the site does not have.",
    ),
    (
        TIMELINE,
        "A timeline file does not parse or does not check.",
    ),
    (VISUAL, "A tile's or step's picture does not check."),
    (GALLERY, "A gallery does not parse or does not check."),
];
