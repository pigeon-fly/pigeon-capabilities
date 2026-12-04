//! The blocks' stylesheet and their two scripts, served by the site as they are. Only `hero`'s
//! typing and `timeline`'s switches have a script; with `scripts = false` neither is linked and
//! both blocks render their static form.

use pigeon_web::File;

/// Every block's styles.
pub const CSS: &str = include_str!("../assets/blocks.css");
/// The hero's typing.
pub const HERO_JS: &str = include_str!("../assets/hero.js");
/// The timeline's switches.
pub const TIMELINE_JS: &str = include_str!("../assets/timeline.js");

/// Where the site serves them.
pub const CSS_PATH: &str = "/assets/blocks.css";
pub const HERO_JS_PATH: &str = "/assets/hero.js";
pub const TIMELINE_JS_PATH: &str = "/assets/timeline.js";

/// The files: site path, body, content type.
pub const FILES: [(&str, &str, &str); 3] = [
    (CSS_PATH, CSS, File::CSS),
    (HERO_JS_PATH, HERO_JS, File::JS),
    (TIMELINE_JS_PATH, TIMELINE_JS, File::JS),
];
